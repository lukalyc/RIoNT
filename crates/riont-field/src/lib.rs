//! Field geometry for the pose field card.
//!
//! Coordinates are meters, blue-alliance origin (blue driver-station wall
//! at x = 0, +x into the field, +y to the left), matching Limelight
//! `botpose_wpiblue` and WPILib odometry frames.
//!
//! Maps come from three sources, in priority order:
//!   1. `config.field.walls_file` — external JSON (PathPlanner format),
//!      THE path for new seasons: drop in the official file, no rebuild.
//!   2. `fields/<map>.json` next to the launch directory — overrides built-ins.
//!   3. `config.field.map` — a built-in map embedded from `fields/*.json`
//!      (default `2026-rebuilt`), so standalone binaries render full geometry
//!      from any working directory.
//!
//! Official geometry arrives via `scripts/fetch_field.py` + `walls_file`;
//! a season swap should never require editing this file.
//!
//! Alliance flip is RENDERING-ONLY and USER-DRIVEN: the app never infers
//! an alliance. When the user sets `config.field.alliance = "red"` via
//! the palette, the card mirrors x -> length - x before drawing; stored
//! values are untouched.

use riont_store::pose::PoseReading;
use riont_store::pose::PoseSource;
use riont_store::store::NtValue;
use serde::Deserialize;

/// A field map: extents + wall polylines (meters, blue origin).
#[derive(Debug, Clone)]
pub struct FieldMap {
    /// Map KEY (BUILTIN_MAPS entry / file stem) — used by Cycle Map.
    pub name: String,
    /// Display title from the JSON's "game" field (may equal name).
    pub game: String,
    pub length_m: f64,
    pub width_m: f64,
    pub walls: Vec<Vec<(f64, f64)>>,
    /// Game-line/tape marks — same geometry, drawn dimmer than walls.
    pub marks: Vec<Vec<(f64, f64)>>,
    /// Precomputed padded union bbox `(x0, y0, x1, y1)` across walls and marks.
    pub union_bounds: (f64, f64, f64, f64),
    /// Precomputed classification parallel to `walls`.
    pub wall_kinds: Vec<WallKind>,
}

/// Built-in maps, in cycle order (palette `Field: Cycle Map`).
pub const BUILTIN_MAPS: [&str; 3] = ["2024-crescendo", "2025-reefscape", "2026-rebuilt"];

const BUILTIN_2024_JSON: &str = include_str!("../../../fields/2024-crescendo.json");
const BUILTIN_2025_JSON: &str = include_str!("../../../fields/2025-reefscape.json");
const BUILTIN_2026_JSON: &str = include_str!("../../../fields/2026-rebuilt.json");

/// PathPlanner-style field JSON:
/// `{ "game": "...", "fieldLength": m, "fieldWidth": m,
///    "walls": [ [[x,y],[x,y],...], ... ] }` — meters, blue origin.
/// Snake-case aliases accepted for hand-written files.
#[derive(Debug, Deserialize)]
#[allow(non_snake_case)] // PathPlanner field JSON uses camelCase keys
struct FieldJson {
    #[serde(default, alias = "game_name")]
    game: Option<String>,
    #[serde(alias = "field_length")]
    fieldLength: f64,
    #[serde(alias = "field_width")]
    fieldWidth: f64,
    #[serde(default)]
    walls: Vec<Vec<[f64; 2]>>,
    #[serde(default)]
    marks: Vec<Vec<[f64; 2]>>,
}

impl FieldMap {
    pub fn builtin(name: &str) -> Option<FieldMap> {
        let json = match name {
            "2024-crescendo" => BUILTIN_2024_JSON,
            "2025-reefscape" => BUILTIN_2025_JSON,
            "2026-rebuilt" => BUILTIN_2026_JSON,
            _ => return None,
        };
        Some(FieldMap::from_json(json, name).expect("embedded field map JSON is valid"))
    }

    /// Parse a field JSON (PathPlanner format). Rejects garbage rather
    /// than guessing: extents must be positive, walls must be non-empty
    /// polylines with finite coordinates.
    pub fn from_json(text: &str, name: &str) -> Result<FieldMap, String> {
        let f: FieldJson = serde_json::from_str(text).map_err(|e| format!("field json: {}", e))?;
        if !(f.fieldLength.is_finite() && f.fieldLength > 1.0)
            || !(f.fieldWidth.is_finite() && f.fieldWidth > 1.0)
        {
            return Err("field json: implausible extents".into());
        }
        if f.walls.is_empty() {
            return Err("field json: no walls".into());
        }
        let walls: Vec<Vec<(f64, f64)>> = f
            .walls
            .into_iter()
            .map(|poly| poly.into_iter().map(|p| (p[0], p[1])).collect())
            .collect();
        let marks: Vec<Vec<(f64, f64)>> = f
            .marks
            .into_iter()
            .map(|poly| poly.into_iter().map(|p| (p[0], p[1])).collect())
            .collect();
        if walls
            .iter()
            .chain(marks.iter())
            .any(|p| p.is_empty() || p.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()))
        {
            return Err("field json: non-finite wall coordinates".into());
        }
        let mut ux0 = f64::MAX;
        let mut uy0 = f64::MAX;
        let mut ux1 = f64::MIN;
        let mut uy1 = f64::MIN;
        for poly in walls.iter().chain(marks.iter()) {
            for (x, y) in poly {
                ux0 = ux0.min(*x);
                uy0 = uy0.min(*y);
                ux1 = ux1.max(*x);
                uy1 = uy1.max(*y);
            }
        }
        if ux0 > ux1 || uy0 > uy1 {
            ux0 = 0.0;
            uy0 = 0.0;
            ux1 = f.fieldLength;
            uy1 = f.fieldWidth;
        }
        let pad_x = (ux1 - ux0).max(1.0) * 0.02;
        let pad_y = (uy1 - uy0).max(1.0) * 0.02;
        let union_bounds = (ux0 - pad_x, uy0 - pad_y, ux1 + pad_x, uy1 + pad_y);

        let wall_kinds = walls
            .iter()
            .map(|wall| {
                let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                for (x, y) in wall {
                    b.0 = b.0.min(*x);
                    b.1 = b.1.min(*y);
                    b.2 = b.2.max(*x);
                    b.3 = b.3.max(*y);
                }
                wall_kind(b, f.fieldLength, f.fieldWidth)
            })
            .collect();

        Ok(FieldMap {
            name: name.to_string(),
            game: f.game.unwrap_or_else(|| name.to_string()),
            length_m: f.fieldLength,
            width_m: f.fieldWidth,
            walls,
            marks,
            union_bounds,
            wall_kinds,
        })
    }
}

/// The subset of app settings the field resolver needs — deliberately
/// decoupled from any one application's config types.
pub struct FieldSettingsRef<'a> {
    /// External JSON (PathPlanner format); overrides built-ins while set.
    pub walls_file: Option<&'a str>,
    /// Built-in map name (BUILTIN_MAPS entry).
    pub map: &'a str,
}

/// Resolve the active field map from settings. Returns the map plus an
/// optional warning (walls_file failed to read/parse) for the caller to
/// toast — the built-in fallback always succeeds. Priority:
///
/// 1. `walls_file` (explicit external JSON)
/// 2. `fields/<map>.json` next to the launch directory — the drop-in slot
///    for generated maps (scripts/fetch_field.py)
/// 3. the embedded map JSON for that name (from `fields/*.json`)
pub fn resolve(settings: FieldSettingsRef) -> (FieldMap, Option<String>) {
    let walls_file = settings.walls_file.unwrap_or("");
    if !walls_file.is_empty() {
        let path = walls_file;
        return match std::fs::read_to_string(path) {
            Ok(text) => match FieldMap::from_json(&text, path) {
                Ok(m) => (m, None),
                Err(e) => (builtin_map(settings.map), Some(e)),
            },
            Err(e) => (
                builtin_map(settings.map),
                Some(format!("walls_file {}: {}", path, e)),
            ),
        };
    }
    if let Ok(text) = std::fs::read_to_string(format!("fields/{}.json", settings.map)) {
        if let Ok(m) = FieldMap::from_json(&text, settings.map) {
            return (m, None);
        }
    }
    (builtin_map(settings.map), None)
}

/// The built-in map selected by `config.field.map` (default `2026-rebuilt`
/// when the name is unknown). Does NOT consider `walls_file` — that is
/// `resolve()`'s job.
fn builtin_map(map: &str) -> FieldMap {
    // Unknown names fall back to the engine default (2026-rebuilt); the
    // default is built in, so this cannot fail.
    FieldMap::builtin(map)
        .or_else(|| FieldMap::builtin("2026-rebuilt"))
        .expect("default map name is built in")
}

/// Force-pose reading for topics the user explicitly opted in via
/// `Field: Toggle Pose View on Active Card`. Interpretation is
/// Limelight-style for double arrays (x, y, ..., yaw_deg) and native for
/// decoded `Pose2d` values; everything else is refused rather than guessed.
pub fn forced_reading(value: &NtValue) -> Option<PoseReading> {
    match value {
        NtValue::DoubleArray(v) if v.len() >= 6 => Some(PoseReading {
            x: v[0],
            y: v[1],
            radians: v[5].to_radians(),
            source: PoseSource::Limelight,
        }),
        NtValue::Pose2d { x, y, radians } => Some(PoseReading {
            x: *x,
            y: *y,
            radians: *radians,
            source: PoseSource::Pose2dStruct,
        }),
        _ => None,
    }
}

/// Visual role of a converted wall polyline: the field perimeter, an
/// obstacle on one alliance half, or nothing (filtered upstream).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallKind {
    Perimeter,
    BlueHalf,
    RedHalf,
}

/// Classify a polyline by its bbox. A shape spanning ~the whole field is
/// the perimeter; anything else belongs to whichever half its centroid
/// sits in (field maps are blue-origin, so left = blue).
pub fn wall_kind(bbox: (f64, f64, f64, f64), length: f64, width: f64) -> WallKind {
    let (x0, y0, x1, y1) = bbox;
    if x1 - x0 > 0.9 * length && y1 - y0 > 0.9 * width {
        return WallKind::Perimeter;
    }
    if (x0 + x1) / 2.0 < length / 2.0 {
        WallKind::BlueHalf
    } else {
        WallKind::RedHalf
    }
}

/// Canvas bounds (x, y) that contain the WHOLE field with letterboxing,
/// preserving field aspect on the braille dot grid. On standard 1:2
/// character cells the braille grid is square in dot-space, so the drawn
/// x-span/y-span ratio must equal `cols / (2 * rows)`.
pub fn fit_bounds(cols: usize, rows: usize, length: f64, width: f64) -> ((f64, f64), (f64, f64)) {
    let grid_aspect = (cols.max(1) as f64) / (2.0 * rows.max(1) as f64);
    let mut x_span = length;
    let mut y_span = length / grid_aspect;
    if y_span < width {
        // Wide card: letterbox x instead of cropping the field.
        y_span = width;
        x_span = width * grid_aspect;
    }
    let cx = length / 2.0;
    let cy = width / 2.0;
    (
        (cx - x_span / 2.0, cx + x_span / 2.0),
        (cy - y_span / 2.0, cy + y_span / 2.0),
    )
}

/// Convert a WPILib 2027+ field-centered pose (`[-L/2, L/2] × [-W/2, W/2]`,
/// `+X` toward Blue wall, `0 rad` facing Blue) into RIONT's blue-corner
/// canvas frame (`[0, L] × [0, W]`, `+X` toward Red wall, `0 rad` facing Red).
pub fn wpilib2027_to_blue(x: f64, y: f64, rad: f64, length: f64, width: f64) -> (f64, f64, f64) {
    (
        length / 2.0 - x,
        width / 2.0 - y,
        rad + std::f64::consts::PI,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forced_reading_accepts_double6_and_pose2d() {
        let p = forced_reading(&NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 90.0])).unwrap();
        assert!((p.radians - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        let p = forced_reading(&NtValue::Pose2d {
            x: 3.0,
            y: 4.0,
            radians: 0.5,
        })
        .unwrap();
        assert_eq!((p.x, p.y), (3.0, 4.0));
    }

    #[test]
    fn forced_reading_refuses_short_arrays_and_scalars() {
        // A double[3] (Field2d-style object or odometry scalar) is NOT enough.
        assert!(forced_reading(&NtValue::DoubleArray(vec![1.0, 2.0, 3.0])).is_none());
        assert!(forced_reading(&NtValue::Double(1.0)).is_none());
        assert!(forced_reading(&NtValue::Str("1,2".into())).is_none());
    }

    #[test]
    fn fit_bounds_contain_field_with_letterbox() {
        for (cols, rows) in [(30usize, 14usize), (60, 10), (20, 20), (10, 5)] {
            let ((x0, x1), (y0, y1)) = fit_bounds(cols, rows, 16.54, 8.21);
            // Whole field always visible.
            assert!(x0 <= 0.0 && x1 >= 16.54, "{cols}x{rows}");
            assert!(y0 <= 0.0 && y1 >= 8.21, "{cols}x{rows}");
            // Aspect preserved: x_span/y_span == cols/(2*rows).
            let span_ratio = (x1 - x0) / (y1 - y0);
            let want = cols as f64 / (2.0 * rows as f64);
            assert!((span_ratio - want).abs() < 1e-9, "{cols}x{rows}");
        }
    }

    #[test]
    fn builtins_resolve() {
        for name in BUILTIN_MAPS {
            let m = FieldMap::builtin(name).unwrap_or_else(|| panic!("{}", name));
            assert_eq!(m.name, name);
            assert!(!m.walls.is_empty());
            assert!(m.length_m > 1.0 && m.width_m > 1.0);
        }
        assert!(FieldMap::builtin("1992-maize-maze").is_none());
    }

    #[test]
    fn builtin_2026_embeds_full_official_geometry() {
        let m = FieldMap::builtin("2026-rebuilt").expect("2026-rebuilt is built in");
        assert!(
            m.walls.len() > 10,
            "expected full embedded obstacles, got {} walls",
            m.walls.len()
        );
        assert!(!m.marks.is_empty(), "expected embedded field marks");
    }

    #[test]
    fn parses_pathplanner_style_json() {
        let text = r#"{
            "game": "NextSeason",
            "fieldLength": 16.54,
            "fieldWidth": 8.21,
            "walls": [[[0,0],[16.54,0],[16.54,8.21],[0,8.21],[0,0]]]
        }"#;
        let m = FieldMap::from_json(text, "file.json").unwrap();
        // The map KEY stays the file/builtin name; "game" is display-only.
        assert_eq!(m.name, "file.json");
        assert_eq!(m.game, "NextSeason");
        assert_eq!((m.length_m, m.width_m), (16.54, 8.21));
        assert_eq!(m.walls[0].len(), 5);
    }

    #[test]
    fn json_rejects_garbage() {
        assert!(FieldMap::from_json("not json", "f").is_err());
        assert!(FieldMap::from_json(
            r#"{"fieldLength": 0.0, "fieldWidth": 8.21, "walls": [[[0,0],[1,1]]]}"#,
            "f"
        )
        .is_err());
        assert!(FieldMap::from_json(r#"{"fieldLength": 16.54, "fieldWidth": 8.21}"#, "f").is_err());
        assert!(FieldMap::from_json(
            r#"{"fieldLength": 16.54, "fieldWidth": 8.21, "walls": [[[0,0],[NaN,1]]]}"#,
            "f"
        )
        .is_err());
    }

    #[test]
    fn resolve_falls_back_to_builtin_on_bad_file() {
        let settings = FieldSettingsRef {
            walls_file: Some("definitely/missing.json"),
            map: "2026-rebuilt",
        };
        let (m, warn) = resolve(settings);
        assert!(warn.is_some());
        assert!(!m.walls.is_empty());
    }

    #[test]
    fn wall_kind_classifies_perimeter_and_halves() {
        let (l, w) = (16.54, 8.21);
        // Full-span polyline = perimeter.
        assert_eq!(wall_kind((0.0, 0.0, l, w), l, w), WallKind::Perimeter);
        // Blue-origin: centroid left of center = blue half.
        assert_eq!(wall_kind((3.0, 2.0, 6.0, 6.0), l, w), WallKind::BlueHalf);
        assert_eq!(wall_kind((11.0, 2.0, 14.0, 6.0), l, w), WallKind::RedHalf);
        // A shape crossing the center line is classified by its centroid.
        assert_eq!(wall_kind((7.0, 2.0, 10.0, 6.0), l, w), WallKind::RedHalf);
    }

    #[test]
    fn union_bounds_and_wall_kinds_match_computed_geometry() {
        let compute = |m: &FieldMap| {
            let mut ux0 = f64::MAX;
            let mut uy0 = f64::MAX;
            let mut ux1 = f64::MIN;
            let mut uy1 = f64::MIN;
            for poly in m.walls.iter().chain(m.marks.iter()) {
                for &(x, y) in poly {
                    ux0 = ux0.min(x);
                    uy0 = uy0.min(y);
                    ux1 = ux1.max(x);
                    uy1 = uy1.max(y);
                }
            }
            let pad_x = (ux1 - ux0).max(1.0) * 0.02;
            let pad_y = (uy1 - uy0).max(1.0) * 0.02;
            let bounds = (ux0 - pad_x, uy0 - pad_y, ux1 + pad_x, uy1 + pad_y);
            let kinds: Vec<WallKind> = m
                .walls
                .iter()
                .map(|wall| {
                    let mut b = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
                    for &(x, y) in wall {
                        b.0 = b.0.min(x);
                        b.1 = b.1.min(y);
                        b.2 = b.2.max(x);
                        b.3 = b.3.max(y);
                    }
                    wall_kind(b, m.length_m, m.width_m)
                })
                .collect();
            (bounds, kinds)
        };

        let text = r#"{
            "game": "BoundsTest",
            "fieldLength": 16.0,
            "fieldWidth": 8.0,
            "walls": [
                [[0,0],[16,0],[16,8],[0,8],[0,0]],
                [[2,2],[4,2],[4,6],[2,6],[2,2]],
                [[12,2],[14,2],[14,6],[12,6],[12,2]]
            ],
            "marks": [
                [[-0.5, 1.0], [16.5, 7.0]]
            ]
        }"#;
        let custom = FieldMap::from_json(text, "bounds-test").unwrap();
        let (want_bounds, want_kinds) = compute(&custom);
        assert_eq!(custom.union_bounds, want_bounds);
        assert_eq!(
            custom.wall_kinds,
            vec![WallKind::Perimeter, WallKind::BlueHalf, WallKind::RedHalf]
        );
        assert_eq!(custom.wall_kinds, want_kinds);

        for name in BUILTIN_MAPS {
            let m = FieldMap::builtin(name).unwrap();
            let (want_bounds, want_kinds) = compute(&m);
            assert_eq!(m.union_bounds, want_bounds, "{name} union_bounds");
            assert_eq!(m.wall_kinds, want_kinds, "{name} wall_kinds");
        }
    }

    #[test]
    fn wpilib2027_to_blue_maps_walls_center_and_is_involution_on_xy() {
        let l = 16.54;
        let w = 8.21;
        let pi = std::f64::consts::PI;

        // Blue wall: (+L/2, 0, 0) -> (0, W/2, PI)
        let (x, y, rad) = wpilib2027_to_blue(l / 2.0, 0.0, 0.0, l, w);
        assert!(x.abs() < 1e-9);
        assert!((y - w / 2.0).abs() < 1e-9);
        assert!((rad - pi).abs() < 1e-9);

        // Red wall: (-L/2, 0, PI) -> (L, W/2, 2*PI)
        let (x, y, rad) = wpilib2027_to_blue(-l / 2.0, 0.0, pi, l, w);
        assert!((x - l).abs() < 1e-9);
        assert!((y - w / 2.0).abs() < 1e-9);
        assert!((rad - 2.0 * pi).abs() < 1e-9);

        // Center: (0, 0, 0) -> (L/2, W/2, PI)
        let (x, y, rad) = wpilib2027_to_blue(0.0, 0.0, 0.0, l, w);
        assert!((x - l / 2.0).abs() < 1e-9);
        assert!((y - w / 2.0).abs() < 1e-9);
        assert!((rad - pi).abs() < 1e-9);

        // Involution on (x, y): applying twice returns original (x, y).
        let (x0, y0, r0) = (3.25, -1.75, 0.4);
        let (x1, y1, r1) = wpilib2027_to_blue(x0, y0, r0, l, w);
        let (x2, y2, _) = wpilib2027_to_blue(x1, y1, r1, l, w);
        assert!((x2 - x0).abs() < 1e-9);
        assert!((y2 - y0).abs() < 1e-9);
    }
}

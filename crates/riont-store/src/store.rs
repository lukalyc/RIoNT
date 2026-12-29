//! In-memory topic store: names, metadata, live values, timing/Hz.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as FmtWrite;
use std::time::{Duration, Instant};

/// Type of a topic's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtType {
    Boolean,
    Double,
    Int,
    Str,
    BooleanArray,
    DoubleArray,
    IntArray,
    StringArray,
    Json,
    Raw,
    /// Decoded WPILib `struct:Pose2d` (see pose::decode_pose2d).
    Pose2d,
    /// Decoded WPILib `struct:Pose3d` (see pose::decode_pose3d).
    Pose3d,
    /// Decoded WPILib `struct:Pose2d[]` (see pose::decode_pose2d_array).
    Pose2dArray,
    /// Decoded WPILib `struct:ChassisSpeeds` (see pose::decode_chassis_speeds).
    ChassisSpeeds,
    /// Decoded WPILib `struct:Twist2d` (see pose::decode_twist2d).
    Twist2d,
    /// Decoded WPILib `struct:SwerveModuleStates` / `struct:SwerveModuleState[]`
    /// (see pose::decode_swerve_module_states*).
    SwerveModuleStates,
    Unknown,
}

impl NtType {
    pub fn parse(s: &str) -> NtType {
        match s {
            "boolean" => NtType::Boolean,
            "double" => NtType::Double,
            "int" => NtType::Int,
            "string" => NtType::Str,
            "boolean[]" => NtType::BooleanArray,
            "double[]" => NtType::DoubleArray,
            "int[]" => NtType::IntArray,
            "string[]" => NtType::StringArray,
            "json" => NtType::Json,
            "raw" | "msgpack" => NtType::Raw,
            "struct:Pose2d" | "pose2d" => NtType::Pose2d,
            "struct:Pose3d" | "pose3d" => NtType::Pose3d,
            "struct:Pose2d[]" | "pose2d[]" => NtType::Pose2dArray,
            "struct:ChassisSpeeds" | "struct:ChassisVelocities" | "chassis_speeds" => {
                NtType::ChassisSpeeds
            }
            "struct:Twist2d" | "twist2d" => NtType::Twist2d,
            "struct:SwerveModuleStates"
            | "struct:SwerveModuleState[]"
            | "struct:SwerveModuleVelocity[]"
            | "swerve_modules" => NtType::SwerveModuleStates,
            _ => NtType::Unknown,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            NtType::Boolean => "boolean",
            NtType::Double => "double",
            NtType::Int => "int",
            NtType::Str => "string",
            NtType::BooleanArray => "boolean[]",
            NtType::DoubleArray => "double[]",
            NtType::IntArray => "int[]",
            NtType::StringArray => "string[]",
            NtType::Json => "json",
            NtType::Raw => "raw",
            NtType::Pose2d => "pose2d",
            NtType::Pose3d => "pose3d",
            NtType::Pose2dArray => "pose2d[]",
            NtType::ChassisSpeeds => "chassis_speeds",
            NtType::Twist2d => "twist2d",
            NtType::SwerveModuleStates => "swerve_modules",
            NtType::Unknown => "?",
        }
    }

    /// Human readable scalar type a user could type into the edit prompt.
    pub fn is_writable(&self) -> bool {
        matches!(
            self,
            NtType::Boolean | NtType::Double | NtType::Int | NtType::Str
        )
    }
}

/// A live NetworkTables value.
#[derive(Clone, Debug, PartialEq)]
pub enum NtValue {
    Boolean(bool),
    Double(f64),
    Int(i64),
    Str(String),
    BooleanArray(Vec<bool>),
    DoubleArray(Vec<f64>),
    IntArray(Vec<i64>),
    StringArray(Vec<String>),
    Json(String),
    Raw(Vec<u8>),
    /// Decoded WPILib Pose2d: meters + radians, blue-alliance origin.
    Pose2d {
        x: f64,
        y: f64,
        radians: f64,
    },
    /// Decoded WPILib Pose3d: meters + quaternion `(w, x, y, z)`.
    Pose3d {
        x: f64,
        y: f64,
        z: f64,
        qw: f64,
        qx: f64,
        qy: f64,
        qz: f64,
    },
    /// Decoded WPILib Pose2d[]: `(x, y, radians)` per pose.
    Pose2dArray(Vec<(f64, f64, f64)>),
    /// Decoded WPILib ChassisSpeeds: m/s body-frame velocities + rad/s.
    ChassisSpeeds {
        vx: f64,
        vy: f64,
        omega: f64,
    },
    /// Decoded WPILib Twist2d: m + m + radians.
    Twist2d {
        dx: f64,
        dy: f64,
        dtheta: f64,
    },
    /// Decoded WPILib SwerveModuleStates / SwerveModuleState[]:
    /// speed (m/s) + angle (radians) per module, in WPILib module order
    /// (FL, FR, RL, RR), capped at 8.
    SwerveModuleStates(Vec<crate::pose::SwerveModuleState>),
}

impl NtValue {
    pub fn nt_type(&self) -> NtType {
        match self {
            NtValue::Boolean(_) => NtType::Boolean,
            NtValue::Double(_) => NtType::Double,
            NtValue::Int(_) => NtType::Int,
            NtValue::Str(_) => NtType::Str,
            NtValue::BooleanArray(_) => NtType::BooleanArray,
            NtValue::DoubleArray(_) => NtType::DoubleArray,
            NtValue::IntArray(_) => NtType::IntArray,
            NtValue::StringArray(_) => NtType::StringArray,
            NtValue::Json(_) => NtType::Json,
            NtValue::Raw(_) => NtType::Raw,
            NtValue::Pose2d { .. } => NtType::Pose2d,
            NtValue::Pose3d { .. } => NtType::Pose3d,
            NtValue::Pose2dArray(_) => NtType::Pose2dArray,
            NtValue::ChassisSpeeds { .. } => NtType::ChassisSpeeds,
            NtValue::Twist2d { .. } => NtType::Twist2d,
            NtValue::SwerveModuleStates(_) => NtType::SwerveModuleStates,
        }
    }

    pub fn type_name(&self) -> &'static str {
        self.nt_type().as_str()
    }

    /// Numeric-tolerant equality for publish verification (read-back):
    /// doubles compare with a small relative epsilon (a server may round a
    /// written value through f32 on its way back); everything else compares
    /// exactly.
    pub fn approx_eq(&self, other: &NtValue) -> bool {
        const REL_EPS: f64 = 1e-6;
        match (self, other) {
            (NtValue::Double(a), NtValue::Double(b)) => {
                (a - b).abs() <= REL_EPS * a.abs().max(b.abs()).max(1.0)
            }
            (NtValue::DoubleArray(a), NtValue::DoubleArray(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(x, y)| (x - y).abs() <= REL_EPS * x.abs().max(y.abs()).max(1.0))
            }
            (a, b) => a == b,
        }
    }

    /// Compact single-line rendering for the tree/inspector.
    pub fn format(&self) -> String {
        match self {
            NtValue::Boolean(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            NtValue::Double(f) => {
                if f.abs() >= 1_000_000.0 || (*f != 0.0 && f.abs() < 0.001) {
                    format!("{:.3e}", f)
                } else {
                    format!("{:.4}", f)
                }
            }
            NtValue::Int(i) => i.to_string(),
            NtValue::Str(s) => s.clone(),
            NtValue::BooleanArray(v) => {
                let shown = v.len().min(8);
                let mut out = String::with_capacity(shown + 12);
                out.push('[');
                for b in v.iter().take(shown) {
                    out.push(if *b { 'T' } else { 'F' });
                }
                if v.len() > shown {
                    let _ = write!(out, " \u{2026} (+{})", v.len() - shown);
                }
                out.push(']');
                out
            }
            NtValue::DoubleArray(v) => {
                let shown = v.len().min(8);
                let mut out = String::with_capacity(shown * 9 + 12);
                out.push('[');
                for (i, f) in v.iter().take(shown).enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{:.3}", f);
                }
                if v.len() > shown {
                    let _ = write!(out, " \u{2026} (+{})", v.len() - shown);
                }
                out.push(']');
                out
            }
            NtValue::IntArray(v) => {
                let shown = v.len().min(8);
                let mut out = String::with_capacity(shown * 6 + 12);
                out.push('[');
                for (i, n) in v.iter().take(shown).enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{}", n);
                }
                if v.len() > shown {
                    let _ = write!(out, " \u{2026} (+{})", v.len() - shown);
                }
                out.push(']');
                out
            }
            NtValue::StringArray(v) => {
                let shown = v.len().min(8);
                let mut out = String::with_capacity(shown * 8 + 12);
                out.push('[');
                for (i, s) in v.iter().take(shown).enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(s);
                }
                if v.len() > shown {
                    let _ = write!(out, " \u{2026} (+{})", v.len() - shown);
                }
                out.push(']');
                out
            }
            NtValue::Json(s) => s.clone(),
            NtValue::Raw(b) => format!("<{} bytes>", b.len()),
            NtValue::Pose2d { x, y, radians } => format!(
                "({:.2} m, {:.2} m, {:.1}\u{00b0})",
                x,
                y,
                radians.to_degrees()
            ),
            NtValue::Pose3d {
                x,
                y,
                z,
                qw,
                qx,
                qy,
                qz,
            } => {
                let yaw_deg = crate::pose::quaternion_to_yaw(*qw, *qx, *qy, *qz).to_degrees();
                format!("({x:.2} m, {y:.2} m, z {z:.2} m, {yaw_deg:.1}\u{00b0})")
            }
            NtValue::Pose2dArray(poses) => match poses.as_slice() {
                [] => "[]".into(),
                [(x, y, r)] => {
                    format!("[({x:.2} m, {y:.2} m, {:.1}\u{00b0})]", r.to_degrees())
                }
                [(x0, y0, r0), (x1, y1, r1)] => format!(
                    "[({x0:.2} m, {y0:.2} m, {:.1}\u{00b0}), ({x1:.2} m, {y1:.2} m, {:.1}\u{00b0})]",
                    r0.to_degrees(),
                    r1.to_degrees()
                ),
                [(x0, y0, r0), (x1, y1, r1), ..] => format!(
                    "[({x0:.2} m, {y0:.2} m, {:.1}\u{00b0}), ({x1:.2} m, {y1:.2} m, {:.1}\u{00b0}), \u{2026} {} poses]",
                    r0.to_degrees(),
                    r1.to_degrees(),
                    poses.len()
                ),
            },
            NtValue::ChassisSpeeds { vx, vy, omega } => format!(
                "vx {:.2} m/s  vy {:.2} m/s  \u{03c9} {:.2} rad/s",
                vx, vy, omega
            ),
            NtValue::Twist2d { dx, dy, dtheta } => format!(
                "dx {:.2} m  dy {:.2} m  d\u{03b8} {:.2} rad",
                dx, dy, dtheta
            ),
            NtValue::SwerveModuleStates(states) => {
                let mut out = String::with_capacity(states.len() * 18 + 2);
                out.push('[');
                for (i, st) in states.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(out, "{:.2}rad {:.2}m/s", st.angle_rad, st.speed_mps);
                }
                out.push(']');
                out
            }
        }
    }

    /// Borrow-friendly bounded formatting for single-line UI display: avoids
    /// cloning multi-kilobyte `Str`/`Json` payloads (e.g. `limelight/json`)
    /// when only a prefix will be shown.
    pub fn format_bounded(&self, max_chars: usize) -> Cow<'_, str> {
        match self {
            NtValue::Str(s) | NtValue::Json(s) => {
                if max_chars == 0 {
                    return Cow::Borrowed("");
                }
                match s.char_indices().nth(max_chars) {
                    Some((byte_idx, _)) => Cow::Borrowed(&s[..byte_idx]),
                    None => Cow::Borrowed(s.as_str()),
                }
            }
            NtValue::Boolean(true) => Cow::Borrowed("true"),
            NtValue::Boolean(false) => Cow::Borrowed("false"),
            other => Cow::Owned(other.format()),
        }
    }

    /// Uncapped rendering for inspection and clipboard copy. Scalars, arrays,
    /// strings, JSON, and raw bytes use full precision/length; `Pose2dArray`
    /// and other struct variants use fixed display precision (uncapped).
    pub fn format_full(&self) -> String {
        match self {
            NtValue::Boolean(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            NtValue::Double(f) => f.to_string(),
            NtValue::Int(i) => i.to_string(),
            NtValue::Str(s) | NtValue::Json(s) => s.clone(),
            NtValue::BooleanArray(v) => {
                let mut out = String::with_capacity(v.len() + 2);
                out.push('[');
                for b in v {
                    out.push(if *b { 'T' } else { 'F' });
                }
                out.push(']');
                out
            }
            NtValue::DoubleArray(v) => {
                let mut out = String::with_capacity(v.len() * 12 + 2);
                out.push('[');
                for (i, f) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{}", f);
                }
                out.push(']');
                out
            }
            NtValue::IntArray(v) => {
                let mut out = String::with_capacity(v.len() * 6 + 2);
                out.push('[');
                for (i, n) in v.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{}", n);
                }
                out.push(']');
                out
            }
            NtValue::StringArray(v) => {
                let mut out = String::with_capacity(v.len() * 8 + 2);
                out.push('[');
                for (i, s) in v.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(s);
                }
                out.push(']');
                out
            }
            NtValue::Raw(b) => {
                let mut out = String::with_capacity(b.len().saturating_mul(3));
                for (i, byte) in b.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{:02x}", byte);
                }
                out
            }
            NtValue::Pose2dArray(poses) => {
                let mut out = String::with_capacity(poses.len() * 24 + 2);
                out.push('[');
                for (i, (x, y, r)) in poses.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(
                        out,
                        "({:.2} m, {:.2} m, {:.1}\u{00b0})",
                        x,
                        y,
                        r.to_degrees()
                    );
                }
                out.push(']');
                out
            }
            NtValue::SwerveModuleStates(_)
            | NtValue::Pose2d { .. }
            | NtValue::Pose3d { .. }
            | NtValue::ChassisSpeeds { .. }
            | NtValue::Twist2d { .. } => self.format(),
        }
    }

    /// Full-precision representation suitable for pre-filling the edit input.
    pub fn format_editable(&self) -> String {
        match self {
            NtValue::Boolean(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            NtValue::Int(i) => i.to_string(),
            NtValue::Double(f) => f.to_string(),
            NtValue::Str(s) => s.clone(),
            _ => self.format(),
        }
    }
}

/// One topic + its live stream metadata.
#[derive(Debug)]
pub struct TopicData {
    pub name: String,
    /// Server-assigned topic id (from SetTopic), 0 until known.
    pub id: u64,
    pub data_type: NtType,
    pub type_str: Option<String>,
    /// Advertised `structSchema` announce property (needed to decode
    /// struct-typed raw payloads; see pose::decode_pose2d).
    pub struct_schema: Option<String>,
    /// Pre-parsed leaf fields for `struct_schema`, populated by `set_struct_schema`.
    pub parsed_schema: Option<Vec<crate::schema::SchemaLeaf>>,
    /// Cached `(fnv1a_sig, valid)` result of checking `struct_schema` against
    /// `type_str`'s canonical layout; invalidated automatically if either field
    /// is mutated directly.
    schema_valid_sig: Option<(u64, bool)>,
    pub persistent: bool,
    pub retained: bool,
    /// WPILib 2027 NT4 `mutable` property (`None` when omitted by legacy servers).
    pub mutable: Option<bool>,
    /// WPILib 2027 NT4 `robust` property (defaults to `false`).
    pub robust: bool,
    pub current: Option<NtValue>,
    pub last_update: Option<Instant>,
    pub last_server_ts: Option<u64>,
    /// Recent updates `(local_receipt_instant, server_ts_us)` for Hz estimation.
    hz_samples: VecDeque<(Instant, u64)>,
    /// Last arrival instant where `server_ts` decreased relative to the previous sample.
    last_non_monotonic: Option<Instant>,
    /// Pose trail for field rendering: (x_m, y_m, server_ts_us). Only
    /// populated for topics that classify as a robot pose (pose::classify).
    pose_trail: VecDeque<(f64, f64, u64)>,
    /// Sticky pose marker: set the first time this topic classifies as a
    /// robot pose and never cleared while the topic exists. Pose sources
    /// legitimately publish NON-pose values between estimates (Limelight
    /// sends an empty array with no target) — without stickiness the field
    /// card would flicker on/off every update cycle.
    pose_sticky: bool,
    /// Separate sticky marker for `Field2d` `<prefix>/Robot` topics so revoking
    /// `<prefix>/.type == "Field2d"` clears field classification without
    /// disturbing true pose topics.
    field2d_sticky: bool,
}

/// Active sliding window for fast/normal streams (>= 0.5 Hz).
const HZ_WINDOW: Duration = Duration::from_secs(2);
/// Maximum retained interval for slow topics (0.1–0.5 Hz).
const HZ_SLOW_WINDOW: Duration = Duration::from_secs(10);
/// Hard cap on buffered Hz samples per topic (absorbs >1 kHz bursts without
/// unbounded heap growth).
const HZ_SAMPLE_CAP: usize = 2048;
/// Minimum silence grace before decaying (absorbs 50 ms NT4 flush batching + jitter).
const HZ_GRACE_MIN: f64 = 0.25;
/// Minimum span required to divide by an interval (guards against micro-burst spikes).
const HZ_MIN_SPAN: f64 = 0.001;
/// Max allowed delta between server-timestamp span and local span before falling back
/// to local time (guards against stale initial-value timestamps, clock jumps, or local echoes).
const HZ_SERVER_TOLERANCE: f64 = 0.15;
/// Pose trail caps: 300 points or 10 s of server time, whichever first.
const POSE_TRAIL_CAP: usize = 300;
const POSE_TRAIL_WINDOW_US: u64 = 10_000_000;
/// Backward server timestamp jump threshold treated as a robot clock reboot.
const CLOCK_REBOOT_BACKWARD_US: u64 = 5_000_000;

impl TopicData {
    fn new(name: String) -> Self {
        TopicData {
            name,
            id: 0,
            data_type: NtType::Unknown,
            type_str: None,
            struct_schema: None,
            parsed_schema: None,
            schema_valid_sig: None,
            persistent: false,
            retained: false,
            mutable: None,
            robust: false,
            current: None,
            last_update: None,
            last_server_ts: None,
            hz_samples: VecDeque::new(),
            last_non_monotonic: None,
            pose_trail: VecDeque::new(),
            pose_sticky: false,
            field2d_sticky: false,
        }
    }

    /// Whether this topic accepts scalar edits from the user.
    /// Legacy topics that omit `mutable` (`None`) stay editable.
    pub fn is_editable(&self) -> bool {
        self.data_type.is_writable() && self.mutable != Some(false)
    }

    /// Set `type_str` and invalidate the cached schema validity flag.
    pub fn set_type_str(&mut self, type_str: Option<String>) {
        if self.type_str != type_str {
            self.type_str = type_str;
            self.recompute_schema_validity();
        }
    }

    /// Set `struct_schema`, pre-parsing its flattened leaves once and caching
    /// canonical layout validation for hot-path struct decoding.
    pub fn set_struct_schema(&mut self, schema: String) {
        if self.struct_schema.as_deref() == Some(schema.as_str()) {
            return;
        }
        let leaves = crate::schema::parse_struct_schema(&schema);
        self.parsed_schema = if leaves.is_empty() {
            None
        } else {
            Some(leaves)
        };
        self.struct_schema = Some(schema);
        self.recompute_schema_validity();
    }

    /// Clear `struct_schema` and its cached parse/validation state (e.g. on
    /// NT4 property deletion `{"structSchema": null}`).
    pub fn clear_struct_schema(&mut self) {
        self.struct_schema = None;
        self.parsed_schema = None;
        self.schema_valid_sig = None;
    }

    /// Returns whether an undecoded `NtValue::Raw` struct topic may fall back
    /// to the dynamic `Store::schemas` registry. Rejects legacy brace-format
    /// `structSchema` overrides and built-in struct types whose advertised
    /// `structSchema` already failed canonical validation.
    pub fn allows_dynamic_registry_decode(&self) -> bool {
        if let Some(s) = self.struct_schema.as_deref() {
            if s.contains('{') {
                return false;
            }
            if matches!(
                self.type_str.as_deref(),
                Some(
                    "struct:Pose2d"
                        | "struct:Pose3d"
                        | "struct:ChassisSpeeds"
                        | "struct:ChassisVelocities"
                        | "struct:Twist2d"
                )
            ) {
                return false;
            }
        }
        true
    }

    fn recompute_schema_validity(&mut self) {
        self.schema_valid_sig = match (self.type_str.as_deref(), self.struct_schema.as_deref()) {
            (Some(t @ "struct:Pose2d"), Some(s)) => {
                Some((schema_sig(t, s), crate::pose::schema_matches_canonical(s)))
            }
            (Some(t @ "struct:Pose3d"), Some(s)) => {
                Some((schema_sig(t, s), crate::pose::schema_matches_pose3d(s)))
            }
            (Some(t @ ("struct:ChassisSpeeds" | "struct:ChassisVelocities")), Some(s)) => Some((
                schema_sig(t, s),
                crate::pose::schema_matches_chassis_speeds(s),
            )),
            (Some(t @ "struct:Twist2d"), Some(s)) => {
                Some((schema_sig(t, s), crate::pose::schema_matches_twist2d(s)))
            }
            _ => None,
        };
    }

    /// Returns whether the topic's cached `struct_schema` matches its `type_str`,
    /// falling back to on-the-fly validation if fields were mutated directly.
    fn schema_ok_for(&self, type_str: &str) -> bool {
        let Some(s) = self.struct_schema.as_deref() else {
            return true;
        };
        if let Some((sig, valid)) = self.schema_valid_sig {
            if sig == schema_sig(type_str, s) {
                return valid;
            }
        }
        match type_str {
            "struct:Pose2d" => crate::pose::schema_matches_canonical(s),
            "struct:Pose3d" => crate::pose::schema_matches_pose3d(s),
            "struct:ChassisSpeeds" | "struct:ChassisVelocities" => {
                crate::pose::schema_matches_chassis_speeds(s)
            }
            "struct:Twist2d" => crate::pose::schema_matches_twist2d(s),
            _ => true,
        }
    }

    /// Apply a value update, returning `true` if `pose_sticky` transitioned from
    /// `false` to `true` (so callers can invalidate watchlist/card caches).
    fn apply(&mut self, v: NtValue, server_ts: u64, now: Instant) -> bool {
        // Struct-aware decode: known WPILib struct topics' binary
        // payloads become real typed values; unknown struct types stay
        // raw — never guess a schema we were not told about.
        let decoded = match (&v, self.type_str.as_deref()) {
            (NtValue::Raw(bytes), Some("struct:Pose2d")) if self.schema_ok_for("struct:Pose2d") => {
                crate::pose::decode_pose2d(bytes, None)
            }
            (NtValue::Raw(bytes), Some("struct:Pose3d")) if self.schema_ok_for("struct:Pose3d") => {
                crate::pose::decode_pose3d(bytes, None)
            }
            (NtValue::Raw(bytes), Some("struct:Pose2d[]")) => {
                crate::pose::decode_pose2d_array(bytes)
            }
            (
                NtValue::Raw(bytes),
                Some(t @ ("struct:ChassisSpeeds" | "struct:ChassisVelocities")),
            ) if self.schema_ok_for(t) => crate::pose::decode_chassis_speeds(bytes, None),
            (NtValue::Raw(bytes), Some("struct:Twist2d"))
                if self.schema_ok_for("struct:Twist2d") =>
            {
                crate::pose::decode_twist2d(bytes, None)
            }
            (
                NtValue::Raw(bytes),
                Some("struct:SwerveModuleState[]" | "struct:SwerveModuleVelocity[]"),
            ) => crate::pose::decode_swerve_module_states_wpilib(bytes),
            (NtValue::Raw(bytes), Some("struct:SwerveModuleStates")) => {
                crate::pose::decode_swerve_module_states(bytes)
            }
            _ => None,
        };
        let v = decoded.unwrap_or(v);
        // Classify BEFORE moving `v` into `self.current` (avoids cloning large values).
        let pose_reading = crate::pose::classify(&self.name, self.type_str.as_deref(), &v);
        let nt_type = v.nt_type();
        self.current = Some(v);
        self.last_update = Some(now);
        self.last_server_ts = Some(server_ts);
        if nt_type != NtType::Unknown {
            self.data_type = nt_type;
        }
        if let Some((_, prev_s)) = self.hz_samples.back() {
            if server_ts < *prev_s {
                self.last_non_monotonic = Some(now);
            }
        }
        self.hz_samples.push_back((now, server_ts));
        let fast_cutoff = now.checked_sub(HZ_WINDOW);
        let slow_cutoff = now.checked_sub(HZ_SLOW_WINDOW);
        while self.hz_samples.len() > 2
            && fast_cutoff.is_some_and(|fc| self.hz_samples.front().is_some_and(|(t, _)| *t < fc))
        {
            self.hz_samples.pop_front();
        }
        if let Some(sc) = slow_cutoff {
            while self.hz_samples.len() > 1 && self.hz_samples.front().is_some_and(|(t, _)| *t < sc)
            {
                self.hz_samples.pop_front();
            }
        }
        while self.hz_samples.len() > HZ_SAMPLE_CAP {
            self.hz_samples.pop_front();
        }
        if self.hz_samples.capacity() > 256
            && self.hz_samples.capacity() > self.hz_samples.len() * 4
        {
            self.hz_samples.shrink_to_fit();
        }
        // Pose trail: only for values that classify (cheap exact-name/type
        // check); non-pose topics never allocate trail entries. The FIRST
        // classified value marks the topic as a pose source for good — see
        // pose_sticky.
        let mut became_pose = false;
        if self.type_str.as_deref() == Some("struct:Pose2d[]")
            && matches!(self.current, Some(NtValue::Pose2dArray(_)))
            && !self.pose_sticky
        {
            let became = !self.is_pose_source();
            self.pose_sticky = true;
            if became {
                became_pose = true;
            }
        }
        if let Some(p) = pose_reading {
            if self.record_pose(p, server_ts) {
                became_pose = true;
            }
        }
        became_pose
    }

    fn record_pose(&mut self, p: crate::pose::PoseReading, server_ts: u64) -> bool {
        let became_pose = !self.is_pose_source();
        self.pose_sticky = true;
        self.push_pose_trail(p.x, p.y, server_ts);
        became_pose
    }

    fn push_pose_trail(&mut self, x: f64, y: f64, server_ts: u64) {
        if let Some((_, _, last_ts)) = self.pose_trail.back() {
            if server_ts.saturating_add(CLOCK_REBOOT_BACKWARD_US) < *last_ts {
                self.pose_trail.clear();
            }
        }
        self.pose_trail.push_back((x, y, server_ts));
        while self.pose_trail.len() > POSE_TRAIL_CAP {
            self.pose_trail.pop_front();
        }
        while self
            .pose_trail
            .front()
            .is_some_and(|(_, _, ts)| ts.saturating_add(POSE_TRAIL_WINDOW_US) <= server_ts)
        {
            self.pose_trail.pop_front();
        }
    }

    /// Retroactively mark a `Field2d` `<prefix>/Robot` topic as sticky and
    /// record its current pose reading when `<prefix>/.type == "Field2d"`.
    pub(crate) fn mark_pose_from_field2d(&mut self, server_ts: u64, _now: Instant) -> bool {
        let Some(p) = self.current.as_ref().and_then(field2d_pose_from_value) else {
            return false;
        };
        let became = !self.is_pose_source();
        self.field2d_sticky = true;
        // Avoid duplicating the trailing point when `pose::classify` already
        // recorded this exact update or when `.type` arrives retroactively.
        if self.pose_trail.back() != Some(&(p.x, p.y, server_ts)) {
            self.push_pose_trail(p.x, p.y, server_ts);
        }
        became
    }

    /// Clear `field2d_sticky` (and `pose_trail` unless `pose_sticky` is also
    /// set). Returns `true` if `field2d_sticky` transitioned from `true` to `false`.
    pub(crate) fn clear_field2d_sticky(&mut self) -> bool {
        if !self.field2d_sticky {
            return false;
        }
        self.field2d_sticky = false;
        if !self.pose_sticky {
            self.pose_trail.clear();
        }
        true
    }

    /// Pose trail for field rendering (may be empty).
    pub fn pose_trail(&self) -> &VecDeque<(f64, f64, u64)> {
        &self.pose_trail
    }

    /// True once this topic has EVER classified as a robot pose (or is an
    /// active `Field2d` `<prefix>/Robot` source). See pose_sticky:
    /// empty/no-estimate updates must not un-field a card.
    pub fn is_pose_source(&self) -> bool {
        self.pose_sticky || self.field2d_sticky
    }

    /// Continuous interval-based publish rate in Hz (uses a 2 s active
    /// window for normal/fast streams and retains the last pair up to 10 s
    /// for slow topics down to 0.1 Hz). Returns `None` if never updated, and
    /// `Some(0.0)` for single-sample topics or once updates stop.
    pub fn hz(&self) -> Option<f64> {
        self.hz_at(Instant::now())
    }

    /// Publish rate in Hz ending at `now`.
    /// Uses an $O(1)$ fast path for live streams whose samples all fall inside
    /// the active 2 s window, and $O(\log n)$ binary search otherwise.
    pub fn hz_at(&self, now: Instant) -> Option<f64> {
        self.last_update?;
        let n = self.hz_samples.len();
        if n == 0 {
            return Some(0.0);
        }
        let fast_cutoff = now.checked_sub(HZ_WINDOW);

        // O(1) fast path: all samples are <= now and >= fast_cutoff.
        let (first_t, _) = *self.hz_samples.front()?;
        let (last_t, _) = *self.hz_samples.back()?;
        if last_t <= now && fast_cutoff.is_none_or(|fc| first_t >= fc) {
            if n >= 2 {
                let (t0, s0) = *self.hz_samples.front()?;
                let (t1, s1) = *self.hz_samples.back()?;
                let mono = self.last_non_monotonic.is_none_or(|nm| nm < t0);
                return Some(fast_rate(t0, s0, t1, s1, n, mono, now));
            }
            return Some(0.0);
        }

        // General O(log n) path over the deque slices (supports historical `now`).
        let end_idx = self.sample_partition_point(|&(t, _)| t <= now);
        if end_idx == 0 {
            return Some(0.0);
        }
        let start_idx = match fast_cutoff {
            Some(fc) => self.sample_partition_point(|&(t, _)| t < fc).min(end_idx),
            None => 0,
        };
        let fast_count = end_idx - start_idx;
        if fast_count >= 2 {
            let (t0, s0) = self.hz_samples[start_idx];
            let (t1, s1) = self.hz_samples[end_idx - 1];
            let mono = if self.last_non_monotonic.is_none_or(|nm| nm < t0) {
                true
            } else {
                // Only check slice monotonicity if a backward jump happened inside it.
                let mut ok = true;
                for i in (start_idx + 1)..end_idx {
                    if self.hz_samples[i].1 < self.hz_samples[i - 1].1 {
                        ok = false;
                        break;
                    }
                }
                ok
            };
            return Some(fast_rate(t0, s0, t1, s1, fast_count, mono, now));
        }

        // Fewer than 2 samples in the 2 s fast window: use the last pair for
        // genuinely slow topics (0.1–1.0 Hz), decaying and timing out once overdue.
        if end_idx < 2 {
            return Some(0.0);
        }
        let (t0, s0) = self.hz_samples[end_idx - 2];
        let (t1, s1) = self.hz_samples[end_idx - 1];
        let local_period = t1.duration_since(t0).as_secs_f64();
        let period = best_span(local_period, s0, s1, s1 >= s0);
        if period < HZ_MIN_SPAN || period > HZ_SLOW_WINDOW.as_secs_f64() {
            return Some(0.0);
        }
        let age = now.duration_since(t1).as_secs_f64();
        let timeout = (period * 2.0)
            .max(HZ_WINDOW.as_secs_f64())
            .min(HZ_SLOW_WINDOW.as_secs_f64());
        if age > timeout {
            return Some(0.0);
        }
        let grace = (period * 1.5).max(HZ_GRACE_MIN);
        let denom = if age <= grace {
            period
        } else {
            period + (age - grace)
        };
        Some(1.0 / denom)
    }

    fn sample_partition_point(&self, mut pred: impl FnMut(&(Instant, u64)) -> bool) -> usize {
        let (s1, s2) = self.hz_samples.as_slices();
        let p1 = s1.partition_point(&mut pred);
        if p1 < s1.len() {
            p1
        } else {
            s1.len() + s2.partition_point(pred)
        }
    }

    /// Seconds since last update (or None).
    pub fn age_secs(&self) -> Option<f64> {
        self.age_secs_at(Instant::now())
    }

    /// Seconds since last update evaluated at a shared frame timestamp `now`.
    pub fn age_secs_at(&self, now: Instant) -> Option<f64> {
        self.last_update
            .map(|t| now.saturating_duration_since(t).as_secs_f64())
    }
}

fn fast_rate(
    t0: Instant,
    s0: u64,
    t1: Instant,
    s1: u64,
    fast_count: usize,
    server_monotonic: bool,
    now: Instant,
) -> f64 {
    let local_span = t1.duration_since(t0).as_secs_f64();
    let span = best_span(local_span, s0, s1, server_monotonic);
    if span < HZ_MIN_SPAN {
        return fast_count as f64 / HZ_WINDOW.as_secs_f64();
    }
    let intervals = (fast_count - 1) as f64;
    let period = span / intervals;
    let age = now.duration_since(t1).as_secs_f64();
    let grace = (period * 1.5).max(HZ_GRACE_MIN);
    let denom = if age <= grace {
        span
    } else {
        span + (age - grace)
    };
    intervals / denom
}

fn best_span(local_span: f64, s0: u64, s1: u64, server_monotonic: bool) -> f64 {
    if server_monotonic && s1 > s0 {
        let server_span = (s1 - s0) as f64 / 1_000_000.0;
        if (server_span - local_span).abs() <= HZ_SERVER_TOLERANCE {
            return server_span;
        }
    }
    local_span
}

fn schema_sig(type_str: &str, schema: &str) -> u64 {
    // FNV-1a 64-bit hash with a separator byte and length mix to bind (type_str, schema).
    const OFFSET: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut h = OFFSET;
    for b in type_str.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h ^= 0xff;
    h = h.wrapping_mul(PRIME);
    for b in schema.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h ^= (type_str.len() as u64).rotate_left(17) ^ (schema.len() as u64);
    h = h.wrapping_mul(PRIME);
    h
}

fn schema_struct_name(name: &str) -> Option<&str> {
    name.strip_prefix('/')
        .unwrap_or(name)
        .strip_prefix(".schema/struct:")
        .filter(|s| !s.is_empty())
}

fn normalize_topic_name(name: &str) -> &str {
    name.trim_start_matches('/')
}

fn parse_wpilib_major(version: &str) -> Option<u32> {
    let head = version.trim().split(['.', '-']).next()?;
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse().ok()
}

fn field2d_pose_from_value(v: &NtValue) -> Option<crate::pose::PoseReading> {
    match v {
        NtValue::DoubleArray(a) if a.len() >= 3 && a.iter().all(|x| x.is_finite()) => {
            Some(crate::pose::PoseReading {
                x: a[0],
                y: a[1],
                radians: a[2].to_radians(),
                source: crate::pose::PoseSource::Field2d,
            })
        }
        NtValue::Pose2d { x, y, radians }
            if x.is_finite() && y.is_finite() && radians.is_finite() =>
        {
            Some(crate::pose::PoseReading {
                x: *x,
                y: *y,
                radians: *radians,
                source: crate::pose::PoseSource::Field2d,
            })
        }
        NtValue::Pose2dArray(poses) => poses.first().and_then(|&(x, y, radians)| {
            if x.is_finite() && y.is_finite() && radians.is_finite() {
                Some(crate::pose::PoseReading {
                    x,
                    y,
                    radians,
                    source: crate::pose::PoseSource::Field2d,
                })
            } else {
                None
            }
        }),
        _ => None,
    }
}

/// Detected WPILib generation of the connected robot based on live NT4 signals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WpilibGeneration {
    #[default]
    Unknown,
    Wpilib2026,
    Wpilib2027,
}

/// Full topic store owned by the UI side; mutated from client updates.
///
/// Backed by `BTreeMap` so topic names are always sorted and glob prefix
/// scans run in `O(log T + K)` via `range`.
#[derive(Debug)]
pub struct Store {
    pub topics: BTreeMap<String, TopicData>,
    /// Candidate topic names that have held `NtValue::SwerveModuleStates`.
    /// Enables `O(1)` lookup in `single_swerve_states` while still validating
    /// against `self.topics` in case a caller removes from `topics` directly.
    swerve_candidates: BTreeSet<String>,
    /// Prefixes whose `<prefix>/.type` topic currently equals `"Field2d"`.
    field2d_prefixes: BTreeSet<String>,
    /// Normalized prefixes whose `<prefix>/.type` topic currently equals `"Selectable"`.
    selectable_prefixes: BTreeSet<String>,
    /// Normalized topic names carrying `mutable` or `robust` NT4 properties.
    tunable_prop_topics: BTreeSet<String>,
    /// WPILib semicolon-delimited struct schemas (pre-seeded with built-ins
    /// and updated dynamically from `/.schema/struct:<Name>` topics).
    pub schemas: BTreeMap<String, Vec<crate::schema::WpilibField>>,
    /// Monotonic counter incremented on topic-set, schema, or pose-source transitions.
    pub topology_gen: u64,
}

impl Default for Store {
    fn default() -> Self {
        Store {
            topics: BTreeMap::new(),
            swerve_candidates: BTreeSet::new(),
            field2d_prefixes: BTreeSet::new(),
            selectable_prefixes: BTreeSet::new(),
            tunable_prop_topics: BTreeSet::new(),
            schemas: crate::schema::builtin_wpilib_schemas(),
            topology_gen: 0,
        }
    }
}

impl Store {
    pub fn new() -> Self {
        Store::default()
    }

    /// Zero-allocation lookup on hit; inserts only when `name` is new.
    pub fn ensure(&mut self, name: &str) -> &mut TopicData {
        if !self.topics.contains_key(name) {
            self.topics
                .insert(name.to_string(), TopicData::new(name.to_string()));
            self.topology_gen = self.topology_gen.wrapping_add(1);
        }
        self.topics.get_mut(name).expect("just inserted")
    }

    /// Returns `(is_new_topic, became_pose_source)`.
    pub fn apply_value(
        &mut self,
        name: &str,
        v: NtValue,
        server_ts: u64,
        now: Instant,
    ) -> (bool, bool) {
        let is_new = !self.topics.contains_key(name);
        if is_new {
            self.topics
                .insert(name.to_string(), TopicData::new(name.to_string()));
        }
        let mut became_pose = {
            let td = self.topics.get_mut(name).expect("just inserted");
            let became = td.apply(v, server_ts, now);
            if matches!(td.current, Some(NtValue::SwerveModuleStates(_))) {
                if !self.swerve_candidates.contains(name) {
                    self.swerve_candidates.insert(name.to_string());
                }
            } else {
                self.swerve_candidates.remove(name);
            }
            became
        };
        let mut meta_changed = false;
        if let Some(struct_name) = schema_struct_name(name) {
            let text = match self.topics.get(name).and_then(|t| t.current.as_ref()) {
                Some(NtValue::Raw(b)) => std::str::from_utf8(b).ok(),
                Some(NtValue::Str(s)) => Some(s.as_str()),
                _ => None,
            };
            if let Some(fields) = text.and_then(crate::schema::parse_wpilib_schema) {
                if self.schemas.get(struct_name) != Some(&fields) {
                    self.schemas.insert(struct_name.to_string(), fields);
                    meta_changed = true;
                }
            }
        }
        if let Some(prefix) = name.strip_suffix("/.type") {
            let (is_field2d, is_selectable) =
                match self.topics.get(name).and_then(|t| t.current.as_ref()) {
                    Some(NtValue::Str(s)) => (s == "Field2d", s == "Selectable"),
                    _ => (false, false),
                };
            if is_field2d {
                if self.field2d_prefixes.insert(prefix.to_string()) {
                    meta_changed = true;
                }
                let robot_topic = format!("{prefix}/Robot");
                if let Some(robot_td) = self.topics.get_mut(&robot_topic) {
                    let ts = robot_td.last_server_ts.unwrap_or(server_ts);
                    if robot_td.mark_pose_from_field2d(ts, now) {
                        became_pose = true;
                    }
                }
            } else if self.field2d_prefixes.remove(prefix) {
                meta_changed = true;
                let robot_topic = format!("{prefix}/Robot");
                if let Some(robot_td) = self.topics.get_mut(&robot_topic) {
                    robot_td.clear_field2d_sticky();
                }
            }

            let canonical_prefix = normalize_topic_name(prefix);
            if !canonical_prefix.is_empty() {
                if is_selectable {
                    if self
                        .selectable_prefixes
                        .insert(canonical_prefix.to_string())
                    {
                        meta_changed = true;
                    }
                } else if self.selectable_prefixes.contains(canonical_prefix)
                    && !self.any_variant_is_selectable(canonical_prefix)
                {
                    self.selectable_prefixes.remove(canonical_prefix);
                    meta_changed = true;
                }
            }
        } else if let Some(prefix) = name.strip_suffix("/Robot") {
            if self.field2d_prefixes.contains(prefix) {
                if let Some(td) = self.topics.get_mut(name) {
                    if td.mark_pose_from_field2d(server_ts, now) {
                        became_pose = true;
                    }
                }
            } else if let Some(td) = self.topics.get_mut(name) {
                if td.clear_field2d_sticky() {
                    meta_changed = true;
                }
            }
        }
        if is_new || became_pose || meta_changed {
            self.topology_gen = self.topology_gen.wrapping_add(1);
        }
        (is_new, became_pose)
    }

    /// Update a topic's WPILib 2027 `mutable` / `robust` NT4 properties.
    ///
    /// Leading `/` characters are normalized; if an existing slash or slashless
    /// entry is already stored, it is updated in place without creating a
    /// duplicate. Outer `None` leaves a field unchanged, `Some(None)` resets
    /// `mutable` to `None` / `robust` to `false`, and `Some(Some(b))` sets it.
    /// Returns `true` iff `mutable` or `robust` actually changed.
    pub fn set_topic_tunable_flags(
        &mut self,
        topic: &str,
        mutable: Option<Option<bool>>,
        robust: Option<Option<bool>>,
    ) -> bool {
        if mutable.is_none() && robust.is_none() {
            return false;
        }
        let canonical = normalize_topic_name(topic);
        let existing_key: Option<Cow<'_, str>> = if self.topics.contains_key(canonical) {
            Some(Cow::Borrowed(canonical))
        } else if topic != canonical && self.topics.contains_key(topic) {
            Some(Cow::Borrowed(topic))
        } else if !topic.starts_with('/') {
            let slashed = format!("/{canonical}");
            if self.topics.contains_key(&slashed) {
                Some(Cow::Owned(slashed))
            } else {
                None
            }
        } else {
            None
        };
        let sets_non_default =
            matches!(mutable, Some(Some(_))) || matches!(robust, Some(Some(true)));
        let target_key = match existing_key {
            Some(key) => key,
            None if sets_non_default => Cow::Borrowed(canonical),
            None => return false,
        };
        let (changed, has_tunable) = {
            let td = self.ensure(target_key.as_ref());
            let mut changed = false;
            if let Some(m) = mutable {
                if td.mutable != m {
                    td.mutable = m;
                    changed = true;
                }
            }
            if let Some(r) = robust {
                let next = r.unwrap_or(false);
                if td.robust != next {
                    td.robust = next;
                    changed = true;
                }
            }
            (changed, td.mutable.is_some() || td.robust)
        };
        let index_changed = if has_tunable {
            self.tunable_prop_topics.insert(canonical.to_string())
        } else if self.tunable_prop_topics.contains(canonical)
            && !self.any_variant_has_tunable_props(canonical)
        {
            self.tunable_prop_topics.remove(canonical)
        } else {
            false
        };
        if changed || index_changed {
            self.topology_gen = self.topology_gen.wrapping_add(1);
        }
        changed
    }

    /// Value of `Robot/WPILibVersion` (or `/Robot/WPILibVersion`) when present as a string.
    pub fn wpilib_version(&self) -> Option<&str> {
        let val = self
            .topics
            .get("Robot/WPILibVersion")
            .and_then(|t| t.current.as_ref())
            .or_else(|| {
                self.topics
                    .get("/Robot/WPILibVersion")
                    .and_then(|t| t.current.as_ref())
            });
        match val {
            Some(NtValue::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Detect the WPILib generation of the connected robot from live NT4 signals.
    ///
    /// Tier 1 (authoritative): leading major version of `Robot/WPILibVersion`
    /// (`>= 2027` -> `Wpilib2027`, `2020..=2026` -> `Wpilib2026`).
    /// Tier 2 (fallback): unambiguous 2027 signals (`DriverStation/ControlWord`,
    /// `DriverStation/AllianceStationID`, `Selectable` chooser, `mutable`/`robust`
    /// properties, or live server-advertised 2027 struct schema topics), else
    /// 2026 signals (`FMSInfo/FMSControlData`, `FMSInfo/IsRedAlliance`).
    pub fn wpilib_generation(&self) -> WpilibGeneration {
        if let Some(major) = self.wpilib_version().and_then(parse_wpilib_major) {
            if major >= 2027 {
                return WpilibGeneration::Wpilib2027;
            }
            if (2020..=2026).contains(&major) {
                return WpilibGeneration::Wpilib2026;
            }
        }

        if self.has_topic_pair("DriverStation/ControlWord", "/DriverStation/ControlWord")
            || self.has_topic_pair(
                "DriverStation/AllianceStationID",
                "/DriverStation/AllianceStationID",
            )
            || !self.selectable_prefixes.is_empty()
            || !self.tunable_prop_topics.is_empty()
            || self.has_topic_pair(".schema/struct:ControlWord", "/.schema/struct:ControlWord")
            || self.has_topic_pair(
                ".schema/struct:ChassisVelocities",
                "/.schema/struct:ChassisVelocities",
            )
            || self.has_topic_pair(
                ".schema/struct:SwerveModuleVelocity",
                "/.schema/struct:SwerveModuleVelocity",
            )
        {
            return WpilibGeneration::Wpilib2027;
        }

        if self.has_topic_pair("FMSInfo/FMSControlData", "/FMSInfo/FMSControlData")
            || self.has_topic_pair("FMSInfo/IsRedAlliance", "/FMSInfo/IsRedAlliance")
        {
            return WpilibGeneration::Wpilib2026;
        }

        WpilibGeneration::Unknown
    }

    fn has_topic_pair(&self, slashless: &str, slashed: &str) -> bool {
        self.topics.contains_key(slashless) || self.topics.contains_key(slashed)
    }

    fn any_variant_is_selectable(&self, canonical_prefix: &str) -> bool {
        let slashless = format!("{canonical_prefix}/.type");
        if matches!(
            self.topics.get(&slashless).and_then(|t| t.current.as_ref()),
            Some(NtValue::Str(s)) if s == "Selectable"
        ) {
            return true;
        }
        let slashed = format!("/{slashless}");
        matches!(
            self.topics.get(&slashed).and_then(|t| t.current.as_ref()),
            Some(NtValue::Str(s)) if s == "Selectable"
        )
    }

    fn any_variant_has_tunable_props(&self, canonical: &str) -> bool {
        if self
            .topics
            .get(canonical)
            .is_some_and(|t| t.mutable.is_some() || t.robust)
        {
            return true;
        }
        let slashed = format!("/{canonical}");
        self.topics
            .get(&slashed)
            .is_some_and(|t| t.mutable.is_some() || t.robust)
    }

    /// Remove a topic and clean up secondary indices.
    pub fn remove_topic(&mut self, name: &str) -> Option<TopicData> {
        self.swerve_candidates.remove(name);
        let mut index_changed = false;
        if let Some(struct_name) = schema_struct_name(name) {
            if let Some(builtin) = crate::schema::builtin_wpilib_schemas().remove(struct_name) {
                if self.schemas.get(struct_name) != Some(&builtin) {
                    self.schemas.insert(struct_name.to_string(), builtin);
                    index_changed = true;
                }
            } else if self.schemas.remove(struct_name).is_some() {
                index_changed = true;
            }
        }
        let removed = self.topics.remove(name);
        if let Some(prefix) = name.strip_suffix("/.type") {
            if self.field2d_prefixes.remove(prefix) {
                index_changed = true;
                let robot_topic = format!("{prefix}/Robot");
                if let Some(robot_td) = self.topics.get_mut(&robot_topic) {
                    robot_td.clear_field2d_sticky();
                }
            }
            let canonical_prefix = normalize_topic_name(prefix);
            if self.selectable_prefixes.contains(canonical_prefix)
                && !self.any_variant_is_selectable(canonical_prefix)
            {
                self.selectable_prefixes.remove(canonical_prefix);
                index_changed = true;
            }
        }
        let canonical = normalize_topic_name(name);
        if self.tunable_prop_topics.contains(canonical)
            && !self.any_variant_has_tunable_props(canonical)
        {
            self.tunable_prop_topics.remove(canonical);
            index_changed = true;
        }
        if removed.is_some() || index_changed {
            self.topology_gen = self.topology_gen.wrapping_add(1);
        }
        removed
    }

    /// Clear all topics and secondary indices, resetting schemas to built-ins.
    pub fn clear(&mut self) {
        self.topics.clear();
        self.swerve_candidates.clear();
        self.field2d_prefixes.clear();
        self.selectable_prefixes.clear();
        self.tunable_prop_topics.clear();
        self.schemas = crate::schema::builtin_wpilib_schemas();
        self.topology_gen = self.topology_gen.wrapping_add(1);
    }

    /// Return a conservative `Field2d` robot pose when `topic` is
    /// `<prefix>/Robot`, `<prefix>/.type` equals `"Field2d"`, and its value
    /// is a finite `DoubleArray` with at least 3 elements `[x, y, deg]`, a
    /// finite `Pose2d`, or a non-empty `Pose2dArray` (first pose).
    /// Optional leading `/` on `topic` (and in stored keys) is normalized.
    pub fn field2d_pose(&self, topic: &str) -> Option<crate::pose::PoseReading> {
        let canonical = topic.strip_prefix('/').unwrap_or(topic);
        let prefix = canonical.strip_suffix("/Robot")?;
        if self.field2d_prefixes.contains(prefix) {
            if let Some(val) = self.topics.get(canonical).and_then(|t| t.current.as_ref()) {
                return field2d_pose_from_value(val);
            }
        }
        if !prefix.starts_with('/') {
            let slash_prefix = format!("/{prefix}");
            if self.field2d_prefixes.contains(&slash_prefix) {
                let slash_topic = format!("/{canonical}");
                if let Some(val) = self
                    .topics
                    .get(&slash_topic)
                    .and_then(|t| t.current.as_ref())
                {
                    return field2d_pose_from_value(val);
                }
            }
        }
        None
    }

    /// Returns the decoded `SwerveModuleStates` slice when **exact** one live
    /// topic in the store currently holds one; `None` when zero or multiple.
    pub fn single_swerve_states(&self) -> Option<&[crate::pose::SwerveModuleState]> {
        let mut found: Option<&[crate::pose::SwerveModuleState]> = None;
        let mut count = 0usize;
        for name in &self.swerve_candidates {
            if let Some(NtValue::SwerveModuleStates(states)) =
                self.topics.get(name).and_then(|t| t.current.as_ref())
            {
                count += 1;
                if count > 1 {
                    return None;
                }
                found = Some(states.as_slice());
            }
        }
        found
    }

    /// Iterate topics strictly under `prefix/` in sorted order in `O(log T + K)`.
    /// Leading `/` characters on `prefix` (and an optional leading `/` on stored
    /// topic keys) are normalized so `Field`, `/Field`, and `//Field` match topics
    /// under either spelling.
    pub fn topics_with_prefix<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = (&'a String, &'a TopicData)> + 'a {
        let canonical = prefix.trim_start_matches('/');
        let slashless_bounds = prefix_bounds(canonical);
        let (first_bounds, second_bounds) = if canonical.is_empty() {
            (slashless_bounds, None)
        } else {
            let mut prefixed = String::with_capacity(canonical.len() + 1);
            prefixed.push('/');
            prefixed.push_str(canonical);
            let with_slash_bounds = prefix_bounds(&prefixed);
            if with_slash_bounds.start < slashless_bounds.start {
                (with_slash_bounds, Some(slashless_bounds))
            } else {
                (slashless_bounds, Some(with_slash_bounds))
            }
        };
        self.topics.range(first_bounds).chain(
            second_bounds
                .into_iter()
                .flat_map(move |b| self.topics.range(b)),
        )
    }

    /// Pose trail samples for `name` (None if the topic was never seen or
    /// never classified as a pose).
    pub fn pose_trail(&self, name: &str) -> Option<&VecDeque<(f64, f64, u64)>> {
        self.topics.get(name).map(|t| t.pose_trail())
    }

    pub fn sorted_names(&self) -> Vec<String> {
        self.topics.keys().cloned().collect()
    }
}

fn prefix_bounds(prefix: &str) -> std::ops::Range<String> {
    // ASCII '/' is 0x2f; the next byte 0x30 ('0') forms an exclusive upper bound.
    let mut start = String::with_capacity(prefix.len() + 1);
    start.push_str(prefix);
    start.push('/');
    let mut end = String::with_capacity(prefix.len() + 1);
    end.push_str(prefix);
    end.push('0');
    start..end
}

/// Discovered chooser topic group kind (WPILib 2026 `String Chooser` or 2027 `Selectable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChooserKind {
    StringChooser,
    Selectable,
}

/// Discovered WPILib `String Chooser` or `Selectable` topic group.
///
/// `effective` follows `active -> selected -> default` (robot truth) and
/// empty-option choosers are retained, whereas the TUI `chooser_for_dir` uses
/// `selected -> active -> default` and skips empty-option choosers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChooserInfo {
    pub path: String,
    pub kind: ChooserKind,
    pub options: Vec<String>,
    pub selected: Option<String>,
    pub active: Option<String>,
    pub default: Option<String>,
    pub effective: Option<String>,
    pub mismatch: bool,
}

/// Discover every `*/.type == "String Chooser"` and `*/.type == "Selectable"`
/// group in `store`, sorted by canonical slashless `path` and deduplicated
/// across leading `/` spellings.
///
/// Uses `active -> selected -> default` (robot truth) for `effective` and
/// keeps empty-option choosers, whereas the TUI `chooser_for_dir` uses
/// `selected -> active -> default` and skips empty-option choosers.
pub fn discover_choosers(store: &Store) -> Vec<ChooserInfo> {
    let mut paths: BTreeMap<String, ChooserKind> = BTreeMap::new();
    for (name, td) in &store.topics {
        let kind = match td.current.as_ref() {
            Some(NtValue::Str(s)) if s == "String Chooser" => ChooserKind::StringChooser,
            Some(NtValue::Str(s)) if s == "Selectable" => ChooserKind::Selectable,
            _ => continue,
        };
        if let Some(raw_prefix) = name.strip_suffix("/.type") {
            let canonical = normalize_topic_name(raw_prefix);
            if !canonical.is_empty() {
                paths
                    .entry(canonical.to_string())
                    .and_modify(|existing| {
                        if !name.starts_with('/') {
                            *existing = kind;
                        }
                    })
                    .or_insert(kind);
            }
        }
    }

    paths
        .into_iter()
        .map(|(path, kind)| {
            let options = lookup_topic_value(store, &path, "options")
                .and_then(|v| match v {
                    NtValue::StringArray(items) => Some(items.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let (selected, active) = match kind {
                ChooserKind::StringChooser => (
                    lookup_topic_str(store, &path, "selected"),
                    lookup_topic_str(store, &path, "active"),
                ),
                ChooserKind::Selectable => (
                    lookup_topic_str(store, &path, "selected/tune"),
                    lookup_topic_str(store, &path, "selected/value"),
                ),
            };
            let default = lookup_topic_str(store, &path, "default");
            let effective = active
                .clone()
                .or_else(|| selected.clone())
                .or_else(|| default.clone());
            let mismatch = matches!((&active, &selected), (Some(a), Some(s)) if a != s);
            ChooserInfo {
                path,
                kind,
                options,
                selected,
                active,
                default,
                effective,
                mismatch,
            }
        })
        .collect()
}

fn lookup_topic_value<'a>(
    store: &'a Store,
    canonical_path: &str,
    leaf: &str,
) -> Option<&'a NtValue> {
    let slashless = format!("{canonical_path}/{leaf}");
    if let Some(val) = store
        .topics
        .get(&slashless)
        .and_then(|t| t.current.as_ref())
    {
        return Some(val);
    }
    let with_slash = format!("/{slashless}");
    store
        .topics
        .get(&with_slash)
        .and_then(|t| t.current.as_ref())
}

fn lookup_topic_str(store: &Store, canonical_path: &str, leaf: &str) -> Option<String> {
    match lookup_topic_value(store, canonical_path, leaf) {
        Some(NtValue::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

/// Decoded WPILib `FMSInfo/FMSControlData` control word bitmask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmsControlState {
    pub control_word: i64,
    pub enabled: bool,
    pub autonomous: bool,
    pub test: bool,
    pub e_stop: bool,
    pub fms_attached: bool,
    pub ds_attached: bool,
    pub mode: &'static str,
}

/// Decode a WPILib FMS control word bitmask into boolean flags and mode label.
pub fn decode_fms_control_word(word: i64) -> FmsControlState {
    let enabled = (word & 0x01) != 0;
    let autonomous = (word & 0x02) != 0;
    let test = (word & 0x04) != 0;
    let e_stop = (word & 0x08) != 0;
    let fms_attached = (word & 0x10) != 0;
    let ds_attached = (word & 0x20) != 0;
    let mode = if e_stop {
        "estop"
    } else if !enabled {
        "disabled"
    } else if autonomous {
        "auto"
    } else if test {
        "test"
    } else {
        "teleop"
    };
    FmsControlState {
        control_word: word,
        enabled,
        autonomous,
        test,
        e_stop,
        fms_attached,
        ds_attached,
        mode,
    }
}

/// Decoded WPILib 2027 `struct:ControlWord` (8-byte little-endian `u64`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlWord2027State {
    pub control: FmsControlState,
    pub op_mode_hash: u64,
    pub robot_mode: u8,
}

/// Decode a WPILib 2027 8-byte little-endian `ControlWord` struct payload.
///
/// WPILib 2027 renamed Test mode to Utility (`robot_mode == 3`): `control.test`
/// is set to `robot_mode == 3` for compatibility with [`FmsControlState`],
/// while `control.mode` reports `"utility"`.
pub fn decode_wpilib2027_control_word(bytes: &[u8]) -> Option<ControlWord2027State> {
    let raw: [u8; 8] = bytes.try_into().ok()?;
    let word = u64::from_le_bytes(raw);
    let op_mode_hash = word & 0x00FF_FFFF_FFFF_FFFF;
    let robot_mode = ((word >> 56) & 0x3) as u8;
    let enabled = ((word >> 58) & 1) != 0;
    let e_stop = ((word >> 59) & 1) != 0;
    let fms_attached = ((word >> 60) & 1) != 0;
    let ds_attached = ((word >> 61) & 1) != 0;
    let mode = if e_stop {
        "estop"
    } else if !enabled {
        "disabled"
    } else {
        match robot_mode {
            1 => "auto",
            2 => "teleop",
            3 => "utility",
            _ => "unknown",
        }
    };
    let autonomous = robot_mode == 1;
    let test = robot_mode == 3;
    Some(ControlWord2027State {
        control: FmsControlState {
            control_word: word as i64,
            enabled,
            autonomous,
            test,
            e_stop,
            fms_attached,
            ds_attached,
            mode,
        },
        op_mode_hash,
        robot_mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_sticky_survives_empty_updates() {
        let now = std::time::Instant::now();
        let mut td = TopicData::new("SmartDashboard/botpose_wpiblue".into());
        td.apply(
            NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 90.0]),
            1_000,
            now,
        );
        assert!(td.is_pose_source());
        // Camera loses its estimate: Limelight publishes an empty array.
        // The topic must REMAIN a pose source (no card flicker).
        td.apply(NtValue::DoubleArray(vec![]), 2_000, now);
        assert!(td.is_pose_source());
        // A topic that never classified is not sticky.
        let mut other = TopicData::new("SmartDashboard/Battery Voltage".into());
        other.apply(NtValue::Double(12.6), 3_000, now);
        assert!(!other.is_pose_source());
        // A lookalike name with a valid shape IS sticky (conservative
        // classifier still refuses it — this is the exact-name path).
        let mut lookalike = TopicData::new("SmartDashboard/targetpose".into());
        lookalike.apply(
            NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 45.0]),
            4_000,
            now,
        );
        assert!(!lookalike.is_pose_source());
    }

    #[test]
    fn struct_decoding_expansion_dispatches_on_type_str() {
        let now = std::time::Instant::now();

        // ChassisSpeeds: raw payload decodes into the named-field value.
        let mut td = TopicData::new("Odometry/ChassisSpeeds".into());
        td.type_str = Some("struct:ChassisSpeeds".into());
        let mut b = Vec::new();
        b.extend_from_slice(&1.25f64.to_le_bytes());
        b.extend_from_slice(&0.0f64.to_le_bytes());
        b.extend_from_slice(&0.5f64.to_le_bytes());
        td.apply(NtValue::Raw(b), 1_000, now);
        assert_eq!(
            td.current,
            Some(NtValue::ChassisSpeeds {
                vx: 1.25,
                vy: 0.0,
                omega: 0.5
            })
        );
        assert_eq!(td.data_type, NtType::ChassisSpeeds);

        // Malformed payload degrades to raw bytes (never a guess).
        let mut bad = TopicData::new("Odometry/Bad".into());
        bad.type_str = Some("struct:ChassisSpeeds".into());
        bad.apply(NtValue::Raw(vec![0u8; 23]), 2_000, now);
        assert_eq!(bad.current, Some(NtValue::Raw(vec![0u8; 23])));
        assert_eq!(bad.data_type, NtType::Raw);

        // SwerveModuleStates decode for the field-card vectors.
        let mut td = TopicData::new("Swerve/ModuleStates".into());
        td.type_str = Some("struct:SwerveModuleStates".into());
        let mut b = Vec::new();
        for (a, s) in [(0.1f64, 2.0f64), (0.2, 2.0), (0.3, 2.0), (0.4, 2.0)] {
            b.extend_from_slice(&a.to_le_bytes());
            b.extend_from_slice(&s.to_le_bytes());
        }
        td.apply(NtValue::Raw(b), 3_000, now);
        assert_eq!(
            td.current,
            Some(NtValue::SwerveModuleStates(vec![
                crate::pose::SwerveModuleState {
                    speed_mps: 2.0,
                    angle_rad: 0.1,
                },
                crate::pose::SwerveModuleState {
                    speed_mps: 2.0,
                    angle_rad: 0.2,
                },
                crate::pose::SwerveModuleState {
                    speed_mps: 2.0,
                    angle_rad: 0.3,
                },
                crate::pose::SwerveModuleState {
                    speed_mps: 2.0,
                    angle_rad: 0.4,
                },
            ]))
        );
    }

    #[test]
    fn unknown_struct_type_stays_raw() {
        let now = std::time::Instant::now();
        let mut td = TopicData::new("Struct/Unknown".into());
        td.type_str = Some("struct:SomethingElse".into());
        td.apply(NtValue::Raw(vec![1u8, 2, 3]), 1_000, now);
        assert_eq!(td.current, Some(NtValue::Raw(vec![1u8, 2, 3])));
    }

    #[test]
    fn hz_is_none_before_first_update() {
        let base = Instant::now();
        let td = TopicData::new("SmartDashboard/Unseen".into());
        assert_eq!(td.hz_at(base), None);
    }

    #[test]
    fn hz_single_update_is_zero_and_decays_after_burst() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Static".into());
        td.apply(NtValue::Boolean(false), 1_000, base);

        assert_eq!(td.hz_at(base), Some(0.0));

        // Second update 700 ms later gives ~1.4286 Hz (not snapped to 0.5 Hz steps).
        td.apply(
            NtValue::Boolean(true),
            701_000,
            base + Duration::from_millis(700),
        );
        let rate = td
            .hz_at(base + Duration::from_millis(700))
            .expect("rate present");
        assert!(
            (rate - 1.0 / 0.7).abs() < 1e-6,
            "expected ~1.4286 Hz, got {rate}"
        );

        // Stays steady within grace (1.05s), decays past grace, hits 0.0 past 2.0s.
        let steady = td
            .hz_at(base + Duration::from_millis(1400))
            .expect("steady rate");
        assert!((steady - 1.0 / 0.7).abs() < 1e-6, "got {steady}");

        let decaying = td
            .hz_at(base + Duration::from_millis(2200))
            .expect("decaying rate");
        assert!(
            decaying > 0.0 && decaying < 1.0,
            "expected decay below 1.0 Hz, got {decaying}"
        );

        assert_eq!(td.hz_at(base + Duration::from_millis(2800)), Some(0.0));
    }

    #[test]
    fn hz_resolves_non_half_hz_rates() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Custom".into());
        for i in 0..6u64 {
            let t = base + Duration::from_millis(i * 300);
            td.apply(NtValue::Double(i as f64), (i + 1) * 300_000, t);
        }
        let rate = td
            .hz_at(base + Duration::from_millis(1500))
            .expect("rate present");
        assert!(
            (rate - 1.0 / 0.3).abs() < 1e-6,
            "expected ~3.3333 Hz, got {rate}"
        );
    }

    #[test]
    fn hz_tracks_stream_rate_and_decays_when_stream_stops() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Stream".into());
        for i in 0..40u64 {
            let t = base + Duration::from_millis(i * 50);
            td.apply(NtValue::Double(i as f64), (i + 1) * 50_000, t);
        }

        // 40 samples over 1.95s -> 20.0 Hz.
        let active = td
            .hz_at(base + Duration::from_millis(1950))
            .expect("rate present");
        assert!(
            (active - 20.0).abs() < 1e-6,
            "expected 20.0 Hz, got {active}"
        );

        // 1s after stream stops: decays smoothly.
        let mid = td
            .hz_at(base + Duration::from_millis(2950))
            .expect("rate present");
        assert!(mid > 5.0 && mid < 15.0, "expected ~10 Hz, got {mid}");

        // >2s after the last sample: fully decayed to 0.0 Hz.
        assert_eq!(td.hz_at(base + Duration::from_millis(4050)), Some(0.0));
    }

    #[test]
    fn hz_tracks_slow_topics_below_half_hz_and_expires() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Slow".into());
        td.apply(NtValue::Double(1.0), 1_000_000, base);
        td.apply(
            NtValue::Double(2.0),
            4_000_000,
            base + Duration::from_secs(3),
        );

        let r1 = td.hz_at(base + Duration::from_secs(3)).expect("rate");
        assert!((r1 - 1.0 / 3.0).abs() < 1e-6, "got {r1}");

        // 2.5s after last sample: outside 2s fast window, still within 4.5s grace.
        let r2 = td.hz_at(base + Duration::from_millis(5500)).expect("rate");
        assert!((r2 - 1.0 / 3.0).abs() < 1e-6, "got {r2}");

        // Past 2 * period (6.0s after last sample -> 9.1s): expires to 0.0 Hz.
        assert_eq!(td.hz_at(base + Duration::from_millis(9100)), Some(0.0));
    }

    #[test]
    fn hz_uses_server_timestamps_for_batched_fast_streams() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Fast50".into());
        // 50 Hz source arriving in 50 ms UI flush batches (2 or 3 items sharing `batch_t`).
        for i in 0..100u64 {
            let batch_idx = (i * 20) / 50;
            let batch_t = base + Duration::from_millis(batch_idx * 50);
            td.apply(NtValue::Double(i as f64), 10_000_000 + i * 20_000, batch_t);
        }
        let rate = td
            .hz_at(base + Duration::from_millis(1950))
            .expect("rate present");
        assert!(
            (rate - 50.0).abs() < 0.1,
            "expected ~50.0 Hz from server timestamps, got {rate}"
        );
    }

    #[test]
    fn hz_ignores_stale_initial_server_timestamp() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/Jump".into());
        td.apply(NtValue::Double(1.0), 10_000_000, base);
        td.apply(
            NtValue::Double(2.0),
            300_800_000,
            base + Duration::from_millis(800),
        );
        let rate = td
            .hz_at(base + Duration::from_millis(800))
            .expect("rate present");
        assert!(
            (rate - 1.25).abs() < 1e-6,
            "expected 1.25 Hz from local span, got {rate}"
        );
    }

    #[test]
    fn hz_sample_buffer_is_capped_and_supports_historical_queries() {
        let base = Instant::now();
        let mut td = TopicData::new("Swerve/Burst".into());
        for i in 0..4000u64 {
            let t = base + Duration::from_micros(i * 200); // 5 kHz burst over 0.8s
            td.apply(NtValue::Double(i as f64), i * 200, t);
        }
        assert!(td.hz_samples.len() <= HZ_SAMPLE_CAP);
        // Historical query before the end of the burst stays valid via binary search.
        let mid = td
            .hz_at(base + Duration::from_millis(600))
            .expect("rate at historical time");
        assert!(mid > 100.0, "expected high rate, got {mid}");
    }

    #[test]
    fn store_prefix_range_and_single_swerve_states() {
        let now = Instant::now();
        let mut store = Store::new();
        store.apply_value("Swerve/FrontLeft/Vel", NtValue::Double(1.0), 1, now);
        store.apply_value("Swerve/FrontRight/Vel", NtValue::Double(2.0), 2, now);
        store.apply_value("Swerve2/Other", NtValue::Double(3.0), 3, now);
        let names: Vec<&str> = store
            .topics_with_prefix("Swerve")
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(names, vec!["Swerve/FrontLeft/Vel", "Swerve/FrontRight/Vel"]);

        assert_eq!(store.single_swerve_states(), None);
        let s_a = crate::pose::SwerveModuleState {
            speed_mps: 1.0,
            angle_rad: 0.1,
        };
        let s_b = crate::pose::SwerveModuleState {
            speed_mps: 2.0,
            angle_rad: 0.2,
        };
        store.apply_value(
            "Swerve/StatesA",
            NtValue::SwerveModuleStates(vec![s_a]),
            4,
            now,
        );
        assert_eq!(store.single_swerve_states(), Some([s_a].as_slice()));
        store.apply_value(
            "Swerve/StatesB",
            NtValue::SwerveModuleStates(vec![s_b]),
            5,
            now,
        );
        assert_eq!(store.single_swerve_states(), None);
        // Direct removal from `store.topics` (as tests do) stays accurate.
        store.topics.remove("Swerve/StatesB");
        assert_eq!(store.single_swerve_states(), Some([s_a].as_slice()));
    }

    #[test]
    fn format_bounded_borrows_large_strings_without_cloning() {
        let v = NtValue::Json("x".repeat(10_000));
        let b = v.format_bounded(32);
        assert!(matches!(b, Cow::Borrowed(_)));
        assert_eq!(b.chars().count(), 32);
    }

    #[test]
    fn pose_trail_clears_on_backward_clock_reboot() {
        let base = Instant::now();
        let mut td = TopicData::new("SmartDashboard/botpose_wpiblue".into());
        td.apply(
            NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 0.0]),
            10_000_000,
            base,
        );
        assert_eq!(td.pose_trail().len(), 1);
        td.apply(
            NtValue::DoubleArray(vec![3.0, 4.0, 0.0, 0.0, 0.0, 0.0]),
            1_000_000,
            base + Duration::from_millis(50),
        );
        assert_eq!(td.pose_trail().len(), 1);
        assert_eq!(td.pose_trail()[0].0, 3.0);
    }

    #[test]
    fn store_dispatches_pose3d_pose2d_array_chassis_velocities_and_wpilib_swerve() {
        let now = Instant::now();

        // Pose3d
        let mut td = TopicData::new("Odometry/Pose3d".into());
        td.set_type_str(Some("struct:Pose3d".into()));
        let mut b = Vec::new();
        for v in [1.0f64, 2.0, 0.5, 1.0, 0.0, 0.0, 0.0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        assert!(td.apply(NtValue::Raw(b), 100, now));
        assert!(td.is_pose_source());
        assert_eq!(td.data_type, NtType::Pose3d);

        // Pose2d[] empty payload is still sticky without pushing a trail point.
        let mut arr = TopicData::new("Path/Poses".into());
        arr.set_type_str(Some("struct:Pose2d[]".into()));
        assert!(arr.apply(NtValue::Raw(Vec::new()), 200, now));
        assert!(arr.is_pose_source());
        assert!(arr.pose_trail().is_empty());
        assert_eq!(arr.current, Some(NtValue::Pose2dArray(Vec::new())));
        assert_eq!(arr.data_type, NtType::Pose2dArray);

        // ChassisVelocities dispatches through ChassisSpeeds decoder.
        let mut vel = TopicData::new("Drive/ChassisVelocities".into());
        vel.set_type_str(Some("struct:ChassisVelocities".into()));
        let mut vb = Vec::new();
        for v in [2.0f64, -1.0, 0.25] {
            vb.extend_from_slice(&v.to_le_bytes());
        }
        vel.apply(NtValue::Raw(vb), 300, now);
        assert_eq!(
            vel.current,
            Some(NtValue::ChassisSpeeds {
                vx: 2.0,
                vy: -1.0,
                omega: 0.25,
            })
        );

        // SwerveModuleState[] uses canonical (speed, angle) order.
        let mut sw = TopicData::new("Swerve/States".into());
        sw.set_type_str(Some("struct:SwerveModuleState[]".into()));
        let mut sb = Vec::new();
        sb.extend_from_slice(&3.5f64.to_le_bytes());
        sb.extend_from_slice(&0.5f64.to_le_bytes());
        sw.apply(NtValue::Raw(sb), 400, now);
        assert_eq!(
            sw.current,
            Some(NtValue::SwerveModuleStates(vec![
                crate::pose::SwerveModuleState {
                    speed_mps: 3.5,
                    angle_rad: 0.5,
                }
            ]))
        );
    }

    #[test]
    fn store_ingests_schema_topics_and_resets_on_clear() {
        let now = Instant::now();
        let mut store = Store::new();
        assert!(store.schemas.contains_key("Pose2d"));
        assert!(store.schemas.contains_key("SwerveModuleState"));

        let gen0 = store.topology_gen;
        store.apply_value(
            ".schema/struct:Custom",
            NtValue::Raw(b"double a;int32 b".to_vec()),
            1,
            now,
        );
        assert!(store.schemas.contains_key("Custom"));
        assert!(store.topology_gen > gen0);

        store.apply_value(
            "/.schema/struct:CustomStr",
            NtValue::Str("bool ok".into()),
            2,
            now,
        );
        assert!(store.schemas.contains_key("CustomStr"));

        store.clear();
        assert!(!store.schemas.contains_key("Custom"));
        assert!(store.schemas.contains_key("Pose2d"));
    }

    #[test]
    fn field2d_gates_on_type_in_both_arrival_orders_and_rejects_bare_double3() {
        let now = Instant::now();
        let mut store = Store::new();

        // Bare double[3] without Field2d .type is NOT a pose.
        store.apply_value(
            "SmartDashboard/Bare/Robot",
            NtValue::DoubleArray(vec![1.0, 2.0, 90.0]),
            10,
            now,
        );
        assert_eq!(store.field2d_pose("SmartDashboard/Bare/Robot"), None);
        assert!(!store.topics["SmartDashboard/Bare/Robot"].is_pose_source());

        // Order 1: .type arrives before Robot.
        store.apply_value(
            "SmartDashboard/Field1/.type",
            NtValue::Str("Field2d".into()),
            20,
            now,
        );
        let (_, became) = store.apply_value(
            "SmartDashboard/Field1/Robot",
            NtValue::DoubleArray(vec![3.0, 4.0, 90.0]),
            21,
            now,
        );
        assert!(became);
        let p = store
            .field2d_pose("SmartDashboard/Field1/Robot")
            .expect("field1 pose");
        assert_eq!(p.x, 3.0);
        assert_eq!(p.y, 4.0);
        assert!((p.radians - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert_eq!(p.source, crate::pose::PoseSource::Field2d);
        assert!(store.topics["SmartDashboard/Field1/Robot"].is_pose_source());

        // Order 2: Robot arrives before .type (retroactive marking).
        store.apply_value(
            "SmartDashboard/Field2/Robot",
            NtValue::DoubleArray(vec![5.0, 6.0, 180.0]),
            30,
            now,
        );
        assert_eq!(store.field2d_pose("SmartDashboard/Field2/Robot"), None);
        assert!(!store.topics["SmartDashboard/Field2/Robot"].is_pose_source());
        let gen_before = store.topology_gen;
        let (_, became) = store.apply_value(
            "SmartDashboard/Field2/.type",
            NtValue::Str("Field2d".into()),
            31,
            now,
        );
        assert!(became);
        assert!(store.topology_gen > gen_before);
        assert!(store.topics["SmartDashboard/Field2/Robot"].is_pose_source());
        assert_eq!(
            store.topics["SmartDashboard/Field2/Robot"]
                .pose_trail()
                .len(),
            1
        );
        let p2 = store
            .field2d_pose("SmartDashboard/Field2/Robot")
            .expect("field2 pose");
        assert_eq!(p2.x, 5.0);

        // Changing or removing .type revokes Field2d classification and clears sticky state.
        store.apply_value(
            "SmartDashboard/Field1/.type",
            NtValue::Str("Other".into()),
            40,
            now,
        );
        assert_eq!(store.field2d_pose("SmartDashboard/Field1/Robot"), None);
        assert!(!store.topics["SmartDashboard/Field1/Robot"].is_pose_source());
        assert!(store.topics["SmartDashboard/Field1/Robot"]
            .pose_trail()
            .is_empty());

        store.remove_topic("SmartDashboard/Field2/.type");
        assert_eq!(store.field2d_pose("SmartDashboard/Field2/Robot"), None);
        assert!(!store.topics["SmartDashboard/Field2/Robot"].is_pose_source());
        assert!(store.topics["SmartDashboard/Field2/Robot"]
            .pose_trail()
            .is_empty());
    }

    #[test]
    fn schema_helpers_and_removal_cleanup() {
        let now = Instant::now();
        let mut td = TopicData::new("Robot/Pose".into());
        td.set_type_str(Some("struct:Pose2d".into()));
        assert!(td.allows_dynamic_registry_decode());

        // Legacy brace schema blocks dynamic registry fallback.
        td.set_struct_schema("Pose2d{x:double}".into());
        assert!(!td.allows_dynamic_registry_decode());
        // Repeating the identical schema is a no-op and preserves parsed_schema.
        td.set_struct_schema("Pose2d{x:double}".into());
        assert!(td.parsed_schema.is_some());

        // Known built-in struct with non-brace schema also blocks dynamic fallback.
        td.set_struct_schema("double a;double b".into());
        assert!(!td.allows_dynamic_registry_decode());

        // Clearing struct_schema resets cached state and re-allows fallback.
        td.clear_struct_schema();
        assert!(td.struct_schema.is_none());
        assert!(td.parsed_schema.is_none());
        assert!(td.schema_valid_sig.is_none());
        assert!(td.allows_dynamic_registry_decode());

        // Custom struct types with semicolon schemas remain eligible.
        let mut custom = TopicData::new("Robot/Custom".into());
        custom.set_type_str(Some("struct:Custom".into()));
        custom.set_struct_schema("double a;int32 b".into());
        assert!(custom.allows_dynamic_registry_decode());

        // Removing custom schema drops it; removing overridden built-in restores canonical.
        let mut store = Store::new();
        let canonical_pose2d = store.schemas["Pose2d"].clone();
        store.apply_value(
            ".schema/struct:Custom",
            NtValue::Raw(b"double a".to_vec()),
            1,
            now,
        );
        store.apply_value(
            "/.schema/struct:Pose2d",
            NtValue::Str("double x".into()),
            2,
            now,
        );
        assert!(store.schemas.contains_key("Custom"));
        assert_ne!(store.schemas["Pose2d"], canonical_pose2d);

        store.remove_topic(".schema/struct:Custom");
        assert!(!store.schemas.contains_key("Custom"));
        store.remove_topic("/.schema/struct:Pose2d");
        assert_eq!(store.schemas["Pose2d"], canonical_pose2d);
    }

    #[test]
    fn array_format_caps_and_full_editable_helpers() {
        let bools = NtValue::BooleanArray(vec![
            true, false, true, false, true, false, true, false, true, true,
        ]);
        assert_eq!(bools.format(), "[TFTFTFTF \u{2026} (+2)]");
        assert_eq!(bools.format_full(), "[TFTFTFTFTT]");

        let bools_exact = NtValue::BooleanArray(vec![true; 8]);
        assert_eq!(bools_exact.format(), "[TTTTTTTT]");

        let strs = NtValue::StringArray((0..10).map(|i| format!("s{i}")).collect());
        assert_eq!(
            strs.format(),
            "[s0, s1, s2, s3, s4, s5, s6, s7 \u{2026} (+2)]"
        );
        assert_eq!(
            strs.format_full(),
            "[s0, s1, s2, s3, s4, s5, s6, s7, s8, s9]"
        );

        let doubles = NtValue::DoubleArray((0..10).map(|i| i as f64 + 0.125).collect());
        assert_eq!(
            doubles.format(),
            "[0.125 1.125 2.125 3.125 4.125 5.125 6.125 7.125 \u{2026} (+2)]"
        );
        assert_eq!(
            doubles.format_full(),
            "[0.125 1.125 2.125 3.125 4.125 5.125 6.125 7.125 8.125 9.125]"
        );
        let doubles_exact = NtValue::DoubleArray(vec![1.0; 8]);
        assert_eq!(
            doubles_exact.format(),
            "[1.000 1.000 1.000 1.000 1.000 1.000 1.000 1.000]"
        );

        let ints = NtValue::IntArray((0..10).collect());
        assert_eq!(ints.format(), "[0 1 2 3 4 5 6 7 \u{2026} (+2)]");
        assert_eq!(ints.format_full(), "[0 1 2 3 4 5 6 7 8 9]");
        let ints_exact = NtValue::IntArray((0..8).collect());
        assert_eq!(ints_exact.format(), "[0 1 2 3 4 5 6 7]");

        assert_eq!(
            NtValue::Raw(vec![0x00, 0x0a, 0xff]).format_full(),
            "00 0a ff"
        );
        assert_eq!(NtValue::Raw(Vec::new()).format_full(), "");

        let poses = NtValue::Pose2dArray(vec![(1.0, 2.0, 0.0), (3.0, 4.0, 0.0), (5.0, 6.0, 0.0)]);
        assert_eq!(
            poses.format_full(),
            "[(1.00 m, 2.00 m, 0.0\u{00b0}), (3.00 m, 4.00 m, 0.0\u{00b0}), (5.00 m, 6.00 m, 0.0\u{00b0})]"
        );

        let d = NtValue::Double(1.23456789);
        assert_eq!(d.format_full(), "1.23456789");
        assert_eq!(d.format_editable(), "1.23456789");
        assert_eq!(NtValue::Boolean(true).format_editable(), "true");
        assert_eq!(NtValue::Boolean(false).format_editable(), "false");
        assert_eq!(NtValue::Int(-42).format_editable(), "-42");
        assert_eq!(NtValue::Str("auto".into()).format_editable(), "auto");
        assert_eq!(bools_exact.format_editable(), bools_exact.format());
    }

    #[test]
    fn discover_choosers_handles_mismatch_empty_options_and_leading_slash() {
        let now = Instant::now();
        let mut store = Store::new();

        // Normal chooser with default fallback (no active/selected).
        store.apply_value(
            "SmartDashboard/DriveMode/.type",
            NtValue::Str("String Chooser".into()),
            1,
            now,
        );
        store.apply_value(
            "SmartDashboard/DriveMode/options",
            NtValue::StringArray(vec!["Arcade".into(), "Tank".into()]),
            2,
            now,
        );
        store.apply_value(
            "SmartDashboard/DriveMode/default",
            NtValue::Str("Arcade".into()),
            3,
            now,
        );

        // Chooser with leading '/' on .type and active vs selected mismatch.
        store.apply_value(
            "/SmartDashboard/AutoMode/.type",
            NtValue::Str("String Chooser".into()),
            4,
            now,
        );
        // Duplicate slashless .type must deduplicate cleanly.
        store.apply_value(
            "SmartDashboard/AutoMode/.type",
            NtValue::Str("String Chooser".into()),
            5,
            now,
        );
        store.apply_value(
            "/SmartDashboard/AutoMode/options",
            NtValue::StringArray(vec!["Left".into(), "Right".into()]),
            6,
            now,
        );
        store.apply_value(
            "SmartDashboard/AutoMode/default",
            NtValue::Str("Left".into()),
            7,
            now,
        );
        store.apply_value(
            "SmartDashboard/AutoMode/selected",
            NtValue::Str("Right".into()),
            8,
            now,
        );
        store.apply_value(
            "/SmartDashboard/AutoMode/active",
            NtValue::Str("Left".into()),
            9,
            now,
        );

        // Chooser with empty/absent options is still returned.
        store.apply_value(
            "SmartDashboard/EmptyChooser/.type",
            NtValue::Str("String Chooser".into()),
            10,
            now,
        );

        // Non-chooser .type is ignored.
        store.apply_value(
            "SmartDashboard/Field/.type",
            NtValue::Str("Field2d".into()),
            11,
            now,
        );

        let choosers = discover_choosers(&store);
        assert_eq!(
            choosers,
            vec![
                ChooserInfo {
                    path: "SmartDashboard/AutoMode".into(),
                    kind: ChooserKind::StringChooser,
                    options: vec!["Left".into(), "Right".into()],
                    selected: Some("Right".into()),
                    active: Some("Left".into()),
                    default: Some("Left".into()),
                    effective: Some("Left".into()),
                    mismatch: true,
                },
                ChooserInfo {
                    path: "SmartDashboard/DriveMode".into(),
                    kind: ChooserKind::StringChooser,
                    options: vec!["Arcade".into(), "Tank".into()],
                    selected: None,
                    active: None,
                    default: Some("Arcade".into()),
                    effective: Some("Arcade".into()),
                    mismatch: false,
                },
                ChooserInfo {
                    path: "SmartDashboard/EmptyChooser".into(),
                    kind: ChooserKind::StringChooser,
                    options: vec![],
                    selected: None,
                    active: None,
                    default: None,
                    effective: None,
                    mismatch: false,
                },
            ]
        );
    }

    #[test]
    fn decode_fms_control_word_covers_all_modes_and_flags() {
        assert_eq!(
            decode_fms_control_word(0x00),
            FmsControlState {
                control_word: 0x00,
                enabled: false,
                autonomous: false,
                test: false,
                e_stop: false,
                fms_attached: false,
                ds_attached: false,
                mode: "disabled",
            }
        );
        assert_eq!(
            decode_fms_control_word(0x01 | 0x20),
            FmsControlState {
                control_word: 0x21,
                enabled: true,
                autonomous: false,
                test: false,
                e_stop: false,
                fms_attached: false,
                ds_attached: true,
                mode: "teleop",
            }
        );
        assert_eq!(
            decode_fms_control_word(0x01 | 0x02 | 0x10 | 0x20),
            FmsControlState {
                control_word: 0x33,
                enabled: true,
                autonomous: true,
                test: false,
                e_stop: false,
                fms_attached: true,
                ds_attached: true,
                mode: "auto",
            }
        );
        assert_eq!(
            decode_fms_control_word(0x01 | 0x04),
            FmsControlState {
                control_word: 0x05,
                enabled: true,
                autonomous: false,
                test: true,
                e_stop: false,
                fms_attached: false,
                ds_attached: false,
                mode: "test",
            }
        );
        // E-stop overrides enabled + autonomous + test.
        assert_eq!(
            decode_fms_control_word(0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20),
            FmsControlState {
                control_word: 0x3f,
                enabled: true,
                autonomous: true,
                test: true,
                e_stop: true,
                fms_attached: true,
                ds_attached: true,
                mode: "estop",
            }
        );
        // Disabled overrides autonomous/test when not e-stopped.
        assert_eq!(decode_fms_control_word(0x02).mode, "disabled");
        assert_eq!(decode_fms_control_word(0x04).mode, "disabled");
    }

    #[test]
    fn field2d_pose_and_topics_with_prefix_normalize_leading_slash() {
        let now = Instant::now();
        let mut store = Store::new();
        store.apply_value("Field/.type", NtValue::Str("Field2d".into()), 1, now);
        store.apply_value(
            "Field/Robot",
            NtValue::DoubleArray(vec![1.0, 2.0, 90.0]),
            2,
            now,
        );
        store.apply_value(
            "/SlashedField/.type",
            NtValue::Str("Field2d".into()),
            3,
            now,
        );
        store.apply_value(
            "/SlashedField/Robot",
            NtValue::DoubleArray(vec![3.0, 4.0, 0.0]),
            4,
            now,
        );

        assert_eq!(
            store.field2d_pose("Field/Robot"),
            store.field2d_pose("/Field/Robot")
        );
        assert_eq!(
            store.field2d_pose("SlashedField/Robot"),
            store.field2d_pose("/SlashedField/Robot")
        );
        assert_eq!(store.field2d_pose("Field/Robot").expect("pose").x, 1.0);
        assert_eq!(
            store.field2d_pose("SlashedField/Robot").expect("pose").x,
            3.0
        );

        store.apply_value("/Swerve/FL", NtValue::Double(1.0), 5, now);
        store.apply_value("Swerve/FR", NtValue::Double(2.0), 6, now);
        let from_slashless: Vec<&str> = store
            .topics_with_prefix("Swerve")
            .map(|(k, _)| k.as_str())
            .collect();
        let from_slashed: Vec<&str> = store
            .topics_with_prefix("/Swerve")
            .map(|(k, _)| k.as_str())
            .collect();
        let from_double_slashed: Vec<&str> = store
            .topics_with_prefix("//Swerve")
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(from_slashless, vec!["/Swerve/FL", "Swerve/FR"]);
        assert_eq!(from_slashed, from_slashless);
        assert_eq!(from_double_slashed, from_slashless);

        store.apply_value(".schema/struct:A", NtValue::Str("double x".into()), 7, now);
        store.apply_value("/.schema/struct:B", NtValue::Str("double y".into()), 8, now);
        let schemas: Vec<&str> = store
            .topics_with_prefix(".schema")
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(schemas, vec![".schema/struct:A", "/.schema/struct:B"]);
    }

    #[test]
    fn wpilib_generation_detection_tiers_and_cleanup() {
        let now = Instant::now();
        let mut store = Store::new();
        // Pre-seeded builtin schemas must not trigger 2027 detection.
        assert!(store.schemas.contains_key("ChassisVelocities"));
        assert_eq!(store.wpilib_version(), None);
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Unknown);

        // Bare Telemetry/* + FMSInfo/IsRedAlliance stays 2026 (no false 2027 trigger).
        store.apply_value(
            "Telemetry/Pose",
            NtValue::Pose2d {
                x: 1.0,
                y: 2.0,
                radians: 0.0,
            },
            1,
            now,
        );
        store.apply_value("Tunables/kP", NtValue::Double(1.0), 2, now);
        store.apply_value("FMSInfo/IsRedAlliance", NtValue::Boolean(true), 3, now);
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Tier 1 version overrides Tier 2 signals in both directions.
        store.apply_value(
            "Robot/WPILibVersion",
            NtValue::Str("2027.1-1.0-beta".into()),
            4,
            now,
        );
        assert_eq!(store.wpilib_version(), Some("2027.1-1.0-beta"));
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);

        store.apply_value(
            "DriverStation/ControlWord",
            NtValue::Raw(vec![0; 8]),
            5,
            now,
        );
        store.apply_value(
            "Robot/WPILibVersion",
            NtValue::Str("2026.2.2".into()),
            6,
            now,
        );
        assert_eq!(store.wpilib_version(), Some("2026.2.2"));
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Removing Tier 1 reveals Tier 2 2027 signal (DriverStation/ControlWord).
        store.remove_topic("Robot/WPILibVersion");
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);

        // Removing ControlWord reverts to 2026.
        store.remove_topic("DriverStation/ControlWord");
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Tier 2: DriverStation/AllianceStationID.
        store.apply_value("/DriverStation/AllianceStationID", NtValue::Int(1), 7, now);
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);
        store.remove_topic("/DriverStation/AllianceStationID");
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Tier 2: Selectable chooser (.type).
        store.apply_value(
            "/Auto/Mode/.type",
            NtValue::Str("Selectable".into()),
            8,
            now,
        );
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);
        store.remove_topic("/Auto/Mode/.type");
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Tier 2: mutable / robust tunable properties.
        assert!(store.set_topic_tunable_flags("Tunables/kP", Some(Some(true)), None));
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);
        assert!(store.set_topic_tunable_flags("Tunables/kP", Some(None), None));
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        assert!(store.set_topic_tunable_flags("/Tunables/kD", None, Some(Some(true))));
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);
        store.remove_topic("Tunables/kD");
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2026);

        // Tier 2: live server-advertised 2027 schema topics.
        for schema in [
            ".schema/struct:ControlWord",
            "/.schema/struct:ChassisVelocities",
            ".schema/struct:SwerveModuleVelocity",
        ] {
            store.apply_value(schema, NtValue::Str("double x".into()), 9, now);
            assert_eq!(
                store.wpilib_generation(),
                WpilibGeneration::Wpilib2027,
                "schema {schema} should trigger 2027"
            );
            store.remove_topic(schema);
            assert_eq!(
                store.wpilib_generation(),
                WpilibGeneration::Wpilib2026,
                "removing {schema} should revert to 2026"
            );
        }

        // Clear resets generation to Unknown.
        store.apply_value("Auto/.type", NtValue::Str("Selectable".into()), 10, now);
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Wpilib2027);
        store.clear();
        assert_eq!(store.wpilib_generation(), WpilibGeneration::Unknown);
    }

    #[test]
    fn decode_wpilib2027_control_word_covers_lengths_modes_and_flags() {
        assert_eq!(decode_wpilib2027_control_word(&[]), None);
        assert_eq!(decode_wpilib2027_control_word(&[0; 7]), None);
        assert_eq!(decode_wpilib2027_control_word(&[0; 9]), None);

        let pack = |hash: u64, robot_mode: u64, enabled: bool, estop: bool, fms: bool, ds: bool| {
            let word = (hash & 0x00FF_FFFF_FFFF_FFFF)
                | ((robot_mode & 0x3) << 56)
                | (u64::from(enabled) << 58)
                | (u64::from(estop) << 59)
                | (u64::from(fms) << 60)
                | (u64::from(ds) << 61);
            word.to_le_bytes()
        };

        let sample_hash = 0x0012_3456_789A_BCDE;
        let disabled =
            decode_wpilib2027_control_word(&pack(sample_hash, 1, false, false, true, true))
                .expect("valid");
        assert_eq!(disabled.op_mode_hash, sample_hash);
        assert_eq!(disabled.robot_mode, 1);
        assert_eq!(disabled.control.mode, "disabled");
        assert!(disabled.control.autonomous);
        assert!(!disabled.control.test);
        assert!(!disabled.control.enabled);
        assert!(!disabled.control.e_stop);
        assert!(disabled.control.fms_attached);
        assert!(disabled.control.ds_attached);

        let unknown =
            decode_wpilib2027_control_word(&pack(0, 0, true, false, false, false)).expect("valid");
        assert_eq!(unknown.robot_mode, 0);
        assert_eq!(unknown.control.mode, "unknown");
        assert!(!unknown.control.autonomous);
        assert!(!unknown.control.test);

        let auto =
            decode_wpilib2027_control_word(&pack(42, 1, true, false, true, true)).expect("valid");
        assert_eq!(auto.control.mode, "auto");
        assert!(auto.control.autonomous);
        assert!(!auto.control.test);

        let teleop =
            decode_wpilib2027_control_word(&pack(99, 2, true, false, false, true)).expect("valid");
        assert_eq!(teleop.control.mode, "teleop");
        assert!(!teleop.control.autonomous);
        assert!(!teleop.control.test);
        assert!(!teleop.control.fms_attached);
        assert!(teleop.control.ds_attached);

        let utility =
            decode_wpilib2027_control_word(&pack(7, 3, true, false, false, true)).expect("valid");
        assert_eq!(utility.robot_mode, 3);
        assert_eq!(utility.control.mode, "utility");
        assert!(!utility.control.autonomous);
        assert!(utility.control.test);

        let estop = decode_wpilib2027_control_word(&pack(sample_hash, 2, true, true, true, true))
            .expect("valid");
        assert_eq!(estop.control.mode, "estop");
        assert!(estop.control.e_stop);
        assert!(estop.control.enabled);
        assert_eq!(estop.op_mode_hash, sample_hash);
    }

    #[test]
    fn discover_choosers_supports_selectable_variant() {
        let now = Instant::now();
        let mut store = Store::new();

        // Selectable with mismatch and leading slash.
        store.apply_value(
            "/Tunables/Auto/.type",
            NtValue::Str("Selectable".into()),
            1,
            now,
        );
        store.apply_value(
            "/Tunables/Auto/options",
            NtValue::StringArray(vec!["A".into(), "B".into()]),
            2,
            now,
        );
        store.apply_value("Tunables/Auto/default", NtValue::Str("A".into()), 3, now);
        store.apply_value(
            "/Tunables/Auto/selected/value",
            NtValue::Str("A".into()),
            4,
            now,
        );
        store.apply_value(
            "Tunables/Auto/selected/tune",
            NtValue::Str("B".into()),
            5,
            now,
        );

        // Selectable missing /tune and options.
        store.apply_value(
            "Tunables/Mode/.type",
            NtValue::Str("Selectable".into()),
            6,
            now,
        );
        store.apply_value(
            "Tunables/Mode/default",
            NtValue::Str("Arcade".into()),
            7,
            now,
        );
        store.apply_value(
            "Tunables/Mode/selected/value",
            NtValue::Str("Tank".into()),
            8,
            now,
        );

        let choosers = discover_choosers(&store);
        assert_eq!(
            choosers,
            vec![
                ChooserInfo {
                    path: "Tunables/Auto".into(),
                    kind: ChooserKind::Selectable,
                    options: vec!["A".into(), "B".into()],
                    selected: Some("B".into()),
                    active: Some("A".into()),
                    default: Some("A".into()),
                    effective: Some("A".into()),
                    mismatch: true,
                },
                ChooserInfo {
                    path: "Tunables/Mode".into(),
                    kind: ChooserKind::Selectable,
                    options: vec![],
                    selected: None,
                    active: Some("Tank".into()),
                    default: Some("Arcade".into()),
                    effective: Some("Tank".into()),
                    mismatch: false,
                },
            ]
        );
    }

    #[test]
    fn topic_is_editable_and_set_topic_tunable_flags() {
        let mut scalar = TopicData::new("Tunables/kP".into());
        scalar.data_type = NtType::Double;
        assert!(scalar.is_editable()); // mutable: None stays editable
        scalar.mutable = Some(true);
        assert!(scalar.is_editable());
        scalar.mutable = Some(false);
        assert!(!scalar.is_editable());

        let mut array = TopicData::new("Tunables/Arr".into());
        array.data_type = NtType::DoubleArray;
        array.mutable = Some(true);
        assert!(!array.is_editable()); // non-scalar is never editable

        let mut store = Store::new();
        let now = Instant::now();
        store.apply_value("/Tunables/kI", NtValue::Double(0.1), 1, now);

        assert!(store.set_topic_tunable_flags("Tunables/kI", Some(Some(false)), Some(Some(true))));
        // Unchanged call returns false.
        assert!(!store.set_topic_tunable_flags(
            "/Tunables/kI",
            Some(Some(false)),
            Some(Some(true))
        ));
        assert!(!store.set_topic_tunable_flags("Tunables/kI", None, None));
        let td = &store.topics["/Tunables/kI"];
        assert_eq!(td.mutable, Some(false));
        assert!(td.robust);
        assert!(!td.is_editable());

        // Some(None) deletes properties and removes from tunable tracking set.
        assert!(store.set_topic_tunable_flags("/Tunables/kI", Some(None), None));
        assert!(store.topics["/Tunables/kI"].mutable.is_none());
        assert!(store.topics["/Tunables/kI"].robust);
        assert!(store.topics["/Tunables/kI"].is_editable());
        assert!(!store.tunable_prop_topics.is_empty());

        assert!(store.set_topic_tunable_flags("/Tunables/kI", None, Some(None)));
        assert!(!store.topics["/Tunables/kI"].robust);
        assert!(store.tunable_prop_topics.is_empty());
        assert!(!store.set_topic_tunable_flags("/Tunables/kI", Some(None), Some(None)));

        // No-op and default-only updates on absent topics must not create ghost entries
        // or bump topology_gen.
        let gen_before = store.topology_gen;
        assert!(!store.set_topic_tunable_flags("/Tunables/Ghost", None, None));
        assert!(!store.set_topic_tunable_flags("/Tunables/Ghost", Some(None), Some(Some(false))));
        assert!(!store.topics.contains_key("Tunables/Ghost"));
        assert!(!store.topics.contains_key("/Tunables/Ghost"));
        assert!(!store.tunable_prop_topics.contains("Tunables/Ghost"));
        assert_eq!(store.topology_gen, gen_before);

        // Setting flags on a missing leading-slash topic normalizes to slashless key.
        assert!(store.set_topic_tunable_flags("/Tunables/NewParam", Some(Some(true)), None));
        assert_eq!(store.topics["Tunables/NewParam"].mutable, Some(true));
        assert!(store.tunable_prop_topics.contains("Tunables/NewParam"));
    }

    #[test]
    fn field2d_accepts_pose2d_and_pose2d_array() {
        let now = Instant::now();
        let mut store = Store::new();
        store.apply_value("Field/.type", NtValue::Str("Field2d".into()), 1, now);

        store.apply_value(
            "Field/Robot",
            NtValue::Pose2d {
                x: 2.5,
                y: 3.5,
                radians: std::f64::consts::FRAC_PI_4,
            },
            2,
            now,
        );
        let p = store.field2d_pose("Field/Robot").expect("pose2d");
        assert_eq!(p.x, 2.5);
        assert_eq!(p.y, 3.5);
        assert!((p.radians - std::f64::consts::FRAC_PI_4).abs() < 1e-12);
        assert_eq!(p.source, crate::pose::PoseSource::Field2d);
        assert!(store.topics["Field/Robot"].is_pose_source());

        store.apply_value(
            "Field/Robot",
            NtValue::Pose2dArray(vec![(4.0, 5.0, 1.0), (9.0, 9.0, 2.0)]),
            3,
            now,
        );
        let p_arr = store.field2d_pose("Field/Robot").expect("pose2d array");
        assert_eq!(p_arr.x, 4.0);
        assert_eq!(p_arr.y, 5.0);
        assert_eq!(p_arr.radians, 1.0);
        assert_eq!(p_arr.source, crate::pose::PoseSource::Field2d);

        // Empty Pose2dArray yields None.
        store.apply_value("Field/Robot", NtValue::Pose2dArray(vec![]), 4, now);
        assert_eq!(store.field2d_pose("Field/Robot"), None);
    }
}

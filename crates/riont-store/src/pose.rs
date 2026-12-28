//! Conservative pose-topic classification + WPILib struct decoding.
//!
//! Deliberately paranoid: only exact Limelight pose leaf names and the
//! exact `struct:Pose2d` type string classify as a robot pose. Lookalikes
//! (`targetpose`, odometry scalars, Field2d object lists, other double[6]
//! arrays) stay ordinary topics — a false positive would draw a phantom
//! robot on the field, so there is no fuzzy matching, ever.
//!
//! Struct decoding (`decode_*`): WPILib packs known struct types as
//! little-endian binary payloads on wire type DT_BINARY with a
//! `struct:<Name>` type string. Only the exact, well-known layouts below
//! are decoded — malformed or unknown payloads stay raw bytes and render
//! as `<N bytes>` rather than being guessed at.

use crate::schema::{parse_wpilib_schema, WpilibField, WpilibType};
use crate::store::NtValue;

/// Decoded WPILib swerve module state: linear speed (m/s) + wheel angle (rad).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwerveModuleState {
    pub speed_mps: f64,
    pub angle_rad: f64,
}

/// Where a pose reading came from (drives later rendering decisions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoseSource {
    /// Limelight `botpose*` double[6] (x, y, z, roll, pitch, yaw_deg),
    /// meters/degrees, blue-alliance origin.
    Limelight,
    /// WPILib `struct:Pose2d`: 24-byte packed little-endian x, y, radians.
    Pose2dStruct,
    /// WPILib `struct:Pose3d`: 56-byte packed little-endian x, y, z, qw, qx, qy, qz.
    Pose3dStruct,
    /// WPILib `struct:Pose2d[]`: packed sequence of 24-byte Pose2d values.
    Pose2dArray,
    /// WPILib `Field2d` widget `<prefix>/Robot` double[>=3] (x, y, deg) gated by
    /// `<prefix>/.type == "Field2d"`.
    Field2d,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoseReading {
    pub x: f64,
    pub y: f64,
    pub radians: f64,
    pub source: PoseSource,
}

/// Exact Limelight pose leaf names (any camera/namespace prefix allowed —
/// suffix match on the leaf only).
const LIMELIGHT_LEAVES: [&str; 5] = [
    "botpose",
    "botpose_wpiblue",
    "botpose_wpired",
    "botpose_orb_wpiblue",
    "botpose_orb_wpired",
];

/// Classify a topic's latest value as a robot pose. Returns `None` for
/// everything that is not an exact, well-known pose topic.
pub fn classify(topic_name: &str, type_str: Option<&str>, value: &NtValue) -> Option<PoseReading> {
    let leaf = topic_name.rsplit('/').next().unwrap_or(topic_name);
    if LIMELIGHT_LEAVES.contains(&leaf) {
        // Limelight: [x, y, z, roll, pitch, yaw_deg]. An exact name with a
        // wrong-shaped value is NOT a reading — refuse rather than guess.
        if let NtValue::DoubleArray(v) = value {
            if v.len() >= 6 {
                return Some(PoseReading {
                    x: v[0],
                    y: v[1],
                    radians: v[5].to_radians(),
                    source: PoseSource::Limelight,
                });
            }
        }
        return None;
    }
    if type_str == Some("struct:Pose2d") {
        if let NtValue::Pose2d { x, y, radians } = value {
            return Some(PoseReading {
                x: *x,
                y: *y,
                radians: *radians,
                source: PoseSource::Pose2dStruct,
            });
        }
    }
    if type_str == Some("struct:Pose3d") {
        if let NtValue::Pose3d {
            x,
            y,
            qw,
            qx,
            qy,
            qz,
            ..
        } = value
        {
            return Some(PoseReading {
                x: *x,
                y: *y,
                radians: quaternion_to_yaw(*qw, *qx, *qy, *qz),
                source: PoseSource::Pose3dStruct,
            });
        }
    }
    if type_str == Some("struct:Pose2d[]") {
        if let NtValue::Pose2dArray(poses) = value {
            if let Some(&(x, y, radians)) = poses.first() {
                return Some(PoseReading {
                    x,
                    y,
                    radians,
                    source: PoseSource::Pose2dArray,
                });
            }
        }
    }
    None
}

/// Convert a quaternion `(w, x, y, z)` to planar yaw in radians (rotation about +Z).
pub fn quaternion_to_yaw(qw: f64, qx: f64, qy: f64, qz: f64) -> f64 {
    (2.0 * (qw * qz + qx * qy)).atan2(qw * qw + qx * qx - qy * qy - qz * qz)
}

/// Decode a WPILib `struct:Pose2d` binary payload (exact 24-byte little-endian
/// x, y, radians) into an `NtValue::Pose2d`. When a `structSchema` property
/// was advertised it must declare the three fields in the canonical order
/// we know how to read — otherwise the payload is left as raw bytes rather
/// than guessed at. Wrong byte length or any non-finite field rejects the
/// payload as corrupt.
pub fn decode_pose2d(bytes: &[u8], struct_schema: Option<&str>) -> Option<NtValue> {
    if let Some(schema) = struct_schema {
        if !schema_matches_canonical(schema) {
            return None;
        }
    }
    if bytes.len() != 24 {
        return None;
    }
    let x = f64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let y = f64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let radians = f64::from_le_bytes(bytes[16..24].try_into().ok()?);
    if !x.is_finite() || !y.is_finite() || !radians.is_finite() {
        return None;
    }
    Some(NtValue::Pose2d { x, y, radians })
}

/// Decode a WPILib `struct:Pose3d` binary payload (56-byte little-endian
/// x, y, z, qw, qx, qy, qz) into an `NtValue::Pose3d`. Exact 56-byte length is
/// required and any non-finite field rejects the payload.
pub fn decode_pose3d(bytes: &[u8], struct_schema: Option<&str>) -> Option<NtValue> {
    if let Some(schema) = struct_schema {
        if !schema_matches_pose3d(schema) {
            return None;
        }
    }
    if bytes.len() != 56 {
        return None;
    }
    let x = f64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let y = f64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let z = f64::from_le_bytes(bytes[16..24].try_into().ok()?);
    let qw = f64::from_le_bytes(bytes[24..32].try_into().ok()?);
    let qx = f64::from_le_bytes(bytes[32..40].try_into().ok()?);
    let qy = f64::from_le_bytes(bytes[40..48].try_into().ok()?);
    let qz = f64::from_le_bytes(bytes[48..56].try_into().ok()?);
    if ![x, y, z, qw, qx, qy, qz].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(NtValue::Pose3d {
        x,
        y,
        z,
        qw,
        qx,
        qy,
        qz,
    })
}

/// Upper bound on decoded `struct:Pose2d[]` entries.
const MAX_POSE2D_ARRAY: usize = 1024;

/// Decode a WPILib `struct:Pose2d[]` binary payload: zero or more 24-byte
/// little-endian `(x, y, radians)` entries, capped at `MAX_POSE2D_ARRAY`.
/// Empty payload (0 bytes) is a valid empty array; non-finite values reject
/// the entire payload.
pub fn decode_pose2d_array(bytes: &[u8]) -> Option<NtValue> {
    if bytes.is_empty() {
        return Some(NtValue::Pose2dArray(Vec::new()));
    }
    if !bytes.len().is_multiple_of(24) || bytes.len() / 24 > MAX_POSE2D_ARRAY {
        return None;
    }
    let mut poses = Vec::with_capacity(bytes.len() / 24);
    for chunk in bytes.as_chunks::<24>().0 {
        let x = f64::from_le_bytes(chunk[0..8].try_into().ok()?);
        let y = f64::from_le_bytes(chunk[8..16].try_into().ok()?);
        let radians = f64::from_le_bytes(chunk[16..24].try_into().ok()?);
        if !x.is_finite() || !y.is_finite() || !radians.is_finite() {
            return None;
        }
        poses.push((x, y, radians));
    }
    Some(NtValue::Pose2dArray(poses))
}

/// WPILib's own Pose2d schema reads either legacy
/// `Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}` or
/// WPILib semicolon IDL `Translation2d translation;Rotation2d rotation`.
pub(crate) fn schema_matches_canonical(schema: &str) -> bool {
    if schema_declares_in_order(schema, &["x:double", "y:double", "radians:double"]) {
        return true;
    }
    parse_wpilib_schema(schema)
        .is_some_and(|fields| fields_match_struct_types(&fields, &["Translation2d", "Rotation2d"]))
}

pub(crate) fn schema_matches_pose3d(schema: &str) -> bool {
    if schema_declares_in_order(
        schema,
        &[
            "x:double", "y:double", "z:double", "w:double", "x:double", "y:double", "z:double",
        ],
    ) {
        return true;
    }
    parse_wpilib_schema(schema)
        .is_some_and(|fields| fields_match_struct_types(&fields, &["Translation3d", "Rotation3d"]))
}

pub(crate) fn schema_matches_chassis_speeds(schema: &str) -> bool {
    if schema_declares_in_order(schema, &["vx:double", "vy:double", "omega:double"]) {
        return true;
    }
    parse_wpilib_schema(schema)
        .is_some_and(|fields| fields_match_double_names(&fields, &["vx", "vy", "omega"]))
}

pub(crate) fn schema_matches_twist2d(schema: &str) -> bool {
    if schema_declares_in_order(schema, &["dx:double", "dy:double", "dtheta:double"]) {
        return true;
    }
    parse_wpilib_schema(schema)
        .is_some_and(|fields| fields_match_double_names(&fields, &["dx", "dy", "dtheta"]))
}

fn fields_match_struct_types(fields: &[WpilibField], expected: &[&str]) -> bool {
    fields.len() == expected.len()
        && fields.iter().zip(expected).all(|(f, want)| {
            f.array_len.is_none()
                && f.bit_width.is_none()
                && matches!(&f.ty, WpilibType::Struct(name) if name == want)
        })
}

fn fields_match_double_names(fields: &[WpilibField], expected: &[&str]) -> bool {
    fields.len() == expected.len()
        && fields.iter().zip(expected).all(|(f, want)| {
            f.array_len.is_none()
                && f.bit_width.is_none()
                && f.ty == WpilibType::Float64
                && f.name == *want
        })
}

/// True when every named field appears in `schema` in the given order
/// (each field's first occurrence). A missing field fails; extra or
/// nested content around them is tolerated — we only need the reading
/// ORDER of the fields we decode.
fn schema_declares_in_order(schema: &str, fields: &[&str]) -> bool {
    let mut pos = 0;
    for f in fields {
        match schema[pos..].find(f) {
            Some(i) => pos += i + f.len(),
            None => return false,
        }
    }
    true
}

/// Decode a WPILib `struct:ChassisSpeeds` binary payload (exact 24-byte
/// little-endian vx, vy, omega — m/s body-frame + rad/s) into an
/// `NtValue::ChassisSpeeds`. Same paranoia as [`decode_pose2d`]: an
/// advertised schema must declare the three fields in canonical order,
/// and non-finite payloads are rejected as corrupt.
pub fn decode_chassis_speeds(bytes: &[u8], struct_schema: Option<&str>) -> Option<NtValue> {
    if let Some(schema) = struct_schema {
        if !schema_matches_chassis_speeds(schema) {
            return None;
        }
    }
    let (vx, vy, omega) = decode_3_f64(bytes)?;
    Some(NtValue::ChassisSpeeds { vx, vy, omega })
}

/// Decode a WPILib `struct:Twist2d` binary payload (24-byte little-endian
/// dx, dy, dtheta — meters + radians) into an `NtValue::Twist2d`. Same
/// paranoia as [`decode_pose2d`].
pub fn decode_twist2d(bytes: &[u8], struct_schema: Option<&str>) -> Option<NtValue> {
    if let Some(schema) = struct_schema {
        if !schema_matches_twist2d(schema) {
            return None;
        }
    }
    let (dx, dy, dtheta) = decode_3_f64(bytes)?;
    Some(NtValue::Twist2d { dx, dy, dtheta })
}

/// Shared body of the 24-byte three-f64 struct decoders: exact length,
/// little-endian fields, non-finite values rejected as corrupt.
fn decode_3_f64(bytes: &[u8]) -> Option<(f64, f64, f64)> {
    if bytes.len() != 24 {
        return None;
    }
    let a = f64::from_le_bytes(bytes[0..8].try_into().ok()?);
    let b = f64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let c = f64::from_le_bytes(bytes[16..24].try_into().ok()?);
    if !a.is_finite() || !b.is_finite() || !c.is_finite() {
        return None;
    }
    Some((a, b, c))
}

/// Decode a WPILib canonical `struct:SwerveModuleState[]` /
/// `struct:SwerveModuleVelocity[]` binary payload: N modules of 16 bytes each,
/// little-endian **`(speed_mps: f64, angle_rad: f64)`** (speed first per
/// WPILib struct layout). Non-empty multiple of 16 capped at 8; non-finite
/// payloads are rejected as corrupt.
pub fn decode_swerve_module_states_wpilib(bytes: &[u8]) -> Option<NtValue> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(16) || bytes.len() / 16 > MAX_SWERVE_MODULES
    {
        return None;
    }
    let mut states = Vec::with_capacity(bytes.len() / 16);
    for pair in bytes.as_chunks::<16>().0 {
        let speed_mps = f64::from_le_bytes(pair[0..8].try_into().ok()?);
        let angle_rad = f64::from_le_bytes(pair[8..16].try_into().ok()?);
        if !speed_mps.is_finite() || !angle_rad.is_finite() {
            return None;
        }
        states.push(SwerveModuleState {
            speed_mps,
            angle_rad,
        });
    }
    Some(NtValue::SwerveModuleStates(states))
}

/// Decode a legacy `struct:SwerveModuleStates` binary payload: N modules
/// of 16 bytes each, little-endian `(angle: f64 radians, speed: f64 m/s)`.
/// N is the payload length / 16 — non-zero, a multiple of 16 and capped
/// at 8 (a real swerve drive has 4; anything else is corrupt, refused
/// rather than guessed at). No schema gate: the payload length alone
/// fully determines N, and WPILib's per-module schema varies by season.
/// Non-finite payloads are rejected as corrupt.
pub fn decode_swerve_module_states(bytes: &[u8]) -> Option<NtValue> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(16) || bytes.len() / 16 > MAX_SWERVE_MODULES
    {
        return None;
    }
    let mut states = Vec::with_capacity(bytes.len() / 16);
    for pair in bytes.as_chunks::<16>().0 {
        let angle_rad = f64::from_le_bytes(pair[0..8].try_into().ok()?);
        let speed_mps = f64::from_le_bytes(pair[8..16].try_into().ok()?);
        if !angle_rad.is_finite() || !speed_mps.is_finite() {
            return None;
        }
        states.push(SwerveModuleState {
            speed_mps,
            angle_rad,
        });
    }
    Some(NtValue::SwerveModuleStates(states))
}

/// Upper bound on decoded swerve modules (see
/// [`decode_swerve_module_states`]).
const MAX_SWERVE_MODULES: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    fn da(v: &[f64]) -> NtValue {
        NtValue::DoubleArray(v.to_vec())
    }

    #[test]
    fn limelight_botpose_classifies() {
        let p = classify(
            "limelight-front/botpose_wpiblue",
            Some("double[]"),
            &da(&[2.0, 3.0, 0.0, 0.0, 0.0, 90.0]),
        )
        .unwrap();
        assert_eq!(p.x, 2.0);
        assert_eq!(p.y, 3.0);
        assert!((p.radians - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert_eq!(p.source, PoseSource::Limelight);
    }

    #[test]
    fn limelight_orb_classifies() {
        let p = classify(
            "limelight-rear/botpose_orb_wpired",
            Some("double[]"),
            &da(&[1.0, 2.0, 0.0, 0.0, 0.0, 0.0]),
        )
        .unwrap();
        assert_eq!(p.source, PoseSource::Limelight);
    }

    #[test]
    fn lookalikes_do_not_classify() {
        // Megatag2 target pose: exact "pose-ish" name, wrong leaf.
        assert!(classify(
            "limelight-front/targetpose",
            Some("double[]"),
            &da(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0])
        )
        .is_none());
        // Exact name but wrong shape (double[3] Field2d-style).
        assert!(classify("botpose", Some("double[]"), &da(&[1.0, 2.0, 3.0])).is_none());
        // Odometry scalar: right values, unrelated name.
        assert!(classify("Swerve/odometry_x", Some("double"), &NtValue::Double(1.0)).is_none());
        // Generic "pose" leaf is NOT a known Limelight name.
        assert!(classify("pose", Some("double[]"), &da(&[1.0, 2.0, 3.0])).is_none());
        // Wrong type string entirely.
        assert!(classify(
            "odometry/pose",
            Some("struct:Pose3d"),
            &NtValue::Pose2d {
                x: 1.0,
                y: 2.0,
                radians: 0.0
            }
        )
        .is_none());
    }

    #[test]
    fn struct_pose2d_classifies() {
        let mut b = Vec::new();
        b.extend_from_slice(&1.5f64.to_le_bytes());
        b.extend_from_slice(&(-2.5f64).to_le_bytes());
        b.extend_from_slice(&0.25f64.to_le_bytes());
        let v = decode_pose2d(&b, None).unwrap();
        let p = classify("odometry/pose", Some("struct:Pose2d"), &v).unwrap();
        assert_eq!(p.x, 1.5);
        assert_eq!(p.y, -2.5);
        assert_eq!(p.radians, 0.25);
        assert_eq!(p.source, PoseSource::Pose2dStruct);
    }

    #[test]
    fn struct_decode_accepts_canonical_schema() {
        let b = vec![0u8; 24];
        let schema = "Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}";
        assert!(decode_pose2d(&b, Some(schema)).is_some());
    }

    #[test]
    fn struct_decode_refuses_unknown_schema() {
        let b = vec![0u8; 24];
        assert!(decode_pose2d(
            &b,
            Some(
                "SwerveModuleState{angle:Rotation2d{radians:double}, speedMetersPerSecond:double}"
            )
        )
        .is_none());
    }

    #[test]
    fn struct_decode_refuses_short_payload() {
        assert!(decode_pose2d(&[0u8; 23], None).is_none());
    }

    #[test]
    fn struct_decode_refuses_nan_payload() {
        let mut b = Vec::new();
        b.extend_from_slice(&f64::NAN.to_le_bytes());
        b.extend_from_slice(&0.0f64.to_le_bytes());
        b.extend_from_slice(&0.0f64.to_le_bytes());
        assert!(decode_pose2d(&b, None).is_none());
    }

    // ---- struct decoding expansion (ROADMAP 6) -----------------------

    fn pack3(a: f64, b: f64, c: f64) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&a.to_le_bytes());
        v.extend_from_slice(&b.to_le_bytes());
        v.extend_from_slice(&c.to_le_bytes());
        v
    }

    #[test]
    fn chassis_speeds_decodes() {
        let b = pack3(1.5, -0.5, 0.25);
        let v = decode_chassis_speeds(&b, None).unwrap();
        assert_eq!(
            v,
            NtValue::ChassisSpeeds {
                vx: 1.5,
                vy: -0.5,
                omega: 0.25
            }
        );
    }

    #[test]
    fn chassis_speeds_accepts_canonical_schema_and_refuses_unknown() {
        let b = pack3(0.0, 0.0, 0.0);
        assert!(decode_chassis_speeds(
            &b,
            Some("ChassisSpeeds{vx:double, vy:double, omega:double}")
        )
        .is_some());
        assert!(
            decode_chassis_speeds(&b, Some("Pose2d{Translation2d{x:double, y:double}}")).is_none()
        );
    }

    #[test]
    fn chassis_speeds_refuses_short_and_nan() {
        assert!(decode_chassis_speeds(&[0u8; 23], None).is_none());
        let b = pack3(f64::NAN, 0.0, 0.0);
        assert!(decode_chassis_speeds(&b, None).is_none());
    }

    #[test]
    fn twist2d_decodes() {
        let b = pack3(0.4, -1.25, 3.5);
        let v = decode_twist2d(&b, None).unwrap();
        assert_eq!(
            v,
            NtValue::Twist2d {
                dx: 0.4,
                dy: -1.25,
                dtheta: 3.5
            }
        );
        // Short payload / NaN / wrong schema degrade to raw bytes.
        assert!(decode_twist2d(&[0u8; 16], None).is_none());
        assert!(decode_twist2d(&pack3(0.0, f64::NAN, 0.0), None).is_none());
        assert!(decode_twist2d(
            &pack3(0.0, 0.0, 0.0),
            Some("Twist2d{dx:double, other:double}")
        )
        .is_none());
    }

    #[test]
    fn swerve_module_states_decode() {
        // Legacy format: two modules as (angle, speed) pairs.
        let mut b = Vec::new();
        for (a, s) in [(0.25f64, 2.5f64), (-1.0, 4.0)] {
            b.extend_from_slice(&a.to_le_bytes());
            b.extend_from_slice(&s.to_le_bytes());
        }
        let v = decode_swerve_module_states(&b).unwrap();
        assert_eq!(
            v,
            NtValue::SwerveModuleStates(vec![
                SwerveModuleState {
                    speed_mps: 2.5,
                    angle_rad: 0.25,
                },
                SwerveModuleState {
                    speed_mps: 4.0,
                    angle_rad: -1.0,
                },
            ])
        );
    }

    #[test]
    fn swerve_module_states_wpilib_decodes_speed_first() {
        let mut b = Vec::new();
        for (speed, angle) in [(3.5f64, 0.75f64), (-1.25, 1.5)] {
            b.extend_from_slice(&speed.to_le_bytes());
            b.extend_from_slice(&angle.to_le_bytes());
        }
        let v = decode_swerve_module_states_wpilib(&b).unwrap();
        assert_eq!(
            v,
            NtValue::SwerveModuleStates(vec![
                SwerveModuleState {
                    speed_mps: 3.5,
                    angle_rad: 0.75,
                },
                SwerveModuleState {
                    speed_mps: -1.25,
                    angle_rad: 1.5,
                },
            ])
        );
        // Rejects empty, bad size, over 8 modules, NaN, and Inf.
        assert!(decode_swerve_module_states_wpilib(&[]).is_none());
        assert!(decode_swerve_module_states_wpilib(&[0u8; 24]).is_none());
        assert!(decode_swerve_module_states_wpilib(&[0u8; 9 * 16]).is_none());
        let mut inf_buf = vec![0u8; 16];
        inf_buf[0..8].copy_from_slice(&f64::INFINITY.to_le_bytes());
        assert!(decode_swerve_module_states_wpilib(&inf_buf).is_none());
    }

    #[test]
    fn swerve_module_states_refuse_malformed_payloads() {
        // Not a multiple of 16.
        assert!(decode_swerve_module_states(&[0u8; 24]).is_none());
        // Zero modules (empty).
        assert!(decode_swerve_module_states(&[]).is_none());
        // Over the 8-module cap: a real swerve drive has 4.
        assert!(decode_swerve_module_states(&[0u8; 9 * 16]).is_none());
        // NaN anywhere in the payload refuses the WHOLE value.
        let mut b = vec![0u8; 4 * 16];
        b[40..48].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(decode_swerve_module_states(&b).is_none());
        // Exactly 8 modules (128 bytes) is the accepted maximum.
        assert!(decode_swerve_module_states(&[0u8; 8 * 16]).is_some());
    }

    #[test]
    fn pose3d_decodes_classifies_and_rejects_bad_payloads() {
        // 90 deg yaw about Z: q = (cos(pi/4), 0, 0, sin(pi/4)).
        let s = std::f64::consts::FRAC_1_SQRT_2;
        let mut b = Vec::new();
        for v in [2.0f64, 3.0, 0.5, s, 0.0, 0.0, s] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let val = decode_pose3d(&b, Some("Translation3d translation;Rotation3d rotation"))
            .expect("decode pose3d");
        let p = classify("odometry/pose3d", Some("struct:Pose3d"), &val).expect("classify");
        assert_eq!(p.x, 2.0);
        assert_eq!(p.y, 3.0);
        assert!((p.radians - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert_eq!(p.source, PoseSource::Pose3dStruct);

        // Wrong schema, wrong length, NaN, and Inf are all rejected.
        assert!(decode_pose3d(&b, Some("Translation2d translation;Rotation2d rotation")).is_none());
        assert!(decode_pose3d(&b[..55], None).is_none());
        let mut extra = b.clone();
        extra.push(0);
        assert!(decode_pose3d(&extra, None).is_none());
        let mut bad = b.clone();
        bad[24..32].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(decode_pose3d(&bad, None).is_none());
        bad[24..32].copy_from_slice(&f64::NEG_INFINITY.to_le_bytes());
        assert!(decode_pose3d(&bad, None).is_none());

        // quaternion_to_yaw is scale-invariant and returns 0.0 for the zero quaternion.
        assert!(
            (quaternion_to_yaw(2.5 * s, 0.0, 0.0, 2.5 * s) - std::f64::consts::FRAC_PI_2).abs()
                < 1e-9
        );
        assert_eq!(quaternion_to_yaw(0.0, 0.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn pose2d_array_decodes_empty_and_multi_pose() {
        let empty = decode_pose2d_array(&[]).expect("empty array valid");
        assert_eq!(empty, NtValue::Pose2dArray(Vec::new()));
        assert!(classify("path/poses", Some("struct:Pose2d[]"), &empty).is_none());

        let mut b = pack3(1.0, 2.0, 0.5);
        b.extend_from_slice(&pack3(3.0, 4.0, -0.5));
        let val = decode_pose2d_array(&b).expect("two poses");
        assert_eq!(
            val,
            NtValue::Pose2dArray(vec![(1.0, 2.0, 0.5), (3.0, 4.0, -0.5)])
        );
        let p = classify("path/poses", Some("struct:Pose2d[]"), &val).expect("classify");
        assert_eq!(p.x, 1.0);
        assert_eq!(p.y, 2.0);
        assert_eq!(p.radians, 0.5);
        assert_eq!(p.source, PoseSource::Pose2dArray);

        // Non-multiple of 24, over cap, or non-finite rejected.
        assert!(decode_pose2d_array(&[0u8; 25]).is_none());
        assert!(decode_pose2d_array(&vec![0u8; (MAX_POSE2D_ARRAY + 1) * 24]).is_none());
        assert!(decode_pose2d_array(&pack3(1.0, f64::NAN, 0.0)).is_none());
        assert!(decode_pose2d_array(&pack3(1.0, f64::INFINITY, 0.0)).is_none());
    }

    #[test]
    fn schema_matchers_accept_wpilib_semicolon_idl() {
        assert!(schema_matches_canonical(
            "Translation2d translation;Rotation2d rotation"
        ));
        assert!(schema_matches_pose3d(
            "Translation3d translation;Rotation3d rotation"
        ));
        assert!(schema_matches_chassis_speeds(
            "double vx;double vy;double omega"
        ));
        assert!(schema_matches_twist2d("double dx;double dy;double dtheta"));
        assert!(!schema_matches_canonical("double x;double y"));
        assert!(!schema_matches_chassis_speeds(
            "double vx;double vy;double dtheta"
        ));
        assert!(!schema_matches_twist2d("double dx;double dy;double omega"));
    }

    #[test]
    fn pose2d_chassis_speeds_and_twist2d_reject_infinity_and_extra_bytes() {
        assert!(decode_pose2d(&[0u8; 25], None).is_none());
        assert!(decode_pose2d(&pack3(f64::INFINITY, 0.0, 0.0), None).is_none());
        assert!(decode_pose2d(&pack3(0.0, f64::NEG_INFINITY, 0.0), None).is_none());
        assert!(decode_pose2d(&pack3(0.0, 0.0, f64::INFINITY), None).is_none());

        assert!(decode_chassis_speeds(&[0u8; 25], None).is_none());
        assert!(decode_chassis_speeds(&pack3(f64::INFINITY, 0.0, 0.0), None).is_none());
        assert!(decode_chassis_speeds(&pack3(0.0, 0.0, f64::NEG_INFINITY), None).is_none());

        assert!(decode_twist2d(&[0u8; 25], None).is_none());
        assert!(decode_twist2d(&pack3(0.0, f64::INFINITY, 0.0), None).is_none());
        assert!(decode_twist2d(&pack3(f64::NEG_INFINITY, 0.0, 0.0), None).is_none());
    }
}

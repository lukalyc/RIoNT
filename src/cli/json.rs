//! Pure JSON and NDJSON serialization helpers for RIONT's headless CLI.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::time::Instant;

use riont_store::pose::quaternion_to_yaw;
use riont_store::schema::{decode_dynamic_struct_typed, DecodedValue};
use riont_store::store::{decode_fms_control_word, ChooserInfo, NtValue, Store, TopicData};
use serde_json::{json, Map, Number, Value};

/// Maximum raw payload byte count emitted in hex objects unless `max_array == 0`.
const DEFAULT_RAW_HEX_CAP: usize = 256;

/// Encode an `f64` as JSON, representing non-finite IEEE-754 values as strings
/// (`"NaN"`, `"Infinity"`, `"-Infinity"`) so payloads stay valid JSON.
pub fn json_f64(v: f64) -> Value {
    if v.is_nan() {
        Value::String("NaN".into())
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            Value::String("Infinity".into())
        } else {
            Value::String("-Infinity".into())
        }
    } else {
        Number::from_f64(v).map_or_else(|| Value::String("NaN".into()), Value::Number)
    }
}

/// Convert a dynamically decoded WPILib struct value tree into JSON.
pub fn encode_decoded_value(v: &DecodedValue) -> Value {
    match v {
        DecodedValue::Bool(b) => Value::Bool(*b),
        DecodedValue::Int(i) => json!(i),
        DecodedValue::Uint(u) => json!(u),
        DecodedValue::Float(f) => json_f64(*f),
        DecodedValue::Str(s) => Value::String(s.clone()),
        DecodedValue::Enum { raw, variant } => json!({
            "raw": raw,
            "variant": variant,
        }),
        DecodedValue::Array {
            items,
            total_len,
            truncated,
        } => json!({
            "items": items.iter().map(encode_decoded_value).collect::<Vec<_>>(),
            "total_len": total_len,
            "truncated": truncated,
        }),
        DecodedValue::Struct(fields) => {
            let mut map = Map::with_capacity(fields.len());
            for (name, val) in fields {
                map.insert(name.clone(), encode_decoded_value(val));
            }
            Value::Object(map)
        }
    }
}

/// Serialize a single topic snapshot as a predictable JSON object.
///
/// `max_array == 0` disables truncation for arrays and raw hex previews.
/// The `"hz"` key is omitted entirely when `include_hz` is `false` so one-shot
/// commands never emit a misleading `0.0 Hz` reading.
pub fn encode_topic_json(
    td: &TopicData,
    store: &Store,
    max_array: usize,
    include_raw: bool,
    include_hz: bool,
    now: Instant,
) -> Value {
    let mut map = Map::new();
    let canonical_name = td.name.trim_start_matches('/');
    let type_label = td
        .type_str
        .as_deref()
        .unwrap_or_else(|| td.data_type.as_str());

    map.insert("name".into(), Value::String(canonical_name.to_string()));
    map.insert("type".into(), Value::String(type_label.to_string()));
    map.insert(
        "nt_type".into(),
        Value::String(td.data_type.as_str().to_string()),
    );
    map.insert("has_value".into(), Value::Bool(td.current.is_some()));
    map.insert("persistent".into(), Value::Bool(td.persistent));
    map.insert("retained".into(), Value::Bool(td.retained));
    map.insert("server_ts_us".into(), json!(td.last_server_ts));

    if include_hz {
        let hz = td.hz_at(now).map_or(Value::Null, json_f64);
        map.insert("hz".into(), hz);
    }

    match td.current.as_ref() {
        None => {
            map.insert("value".into(), Value::Null);
        }
        Some(NtValue::Boolean(b)) => {
            map.insert("value".into(), Value::Bool(*b));
        }
        Some(NtValue::Double(f)) => {
            map.insert("value".into(), json_f64(*f));
        }
        Some(NtValue::Int(i)) => {
            map.insert("value".into(), json!(i));
        }
        Some(NtValue::Str(s) | NtValue::Json(s)) => {
            map.insert("value".into(), Value::String(s.clone()));
        }
        Some(NtValue::BooleanArray(v)) => {
            let (limit, truncated) = array_cap(v.len(), max_array);
            let items = v.iter().take(limit).copied().map(Value::Bool).collect();
            insert_array(&mut map, items, v.len(), truncated);
        }
        Some(NtValue::DoubleArray(v)) => {
            let (limit, truncated) = array_cap(v.len(), max_array);
            let items = v.iter().take(limit).copied().map(json_f64).collect();
            insert_array(&mut map, items, v.len(), truncated);
            if let Some(pose) = store.field2d_pose(&td.name) {
                map.insert(
                    "decoded_pose".into(),
                    json!({
                        "x_m": json_f64(pose.x),
                        "y_m": json_f64(pose.y),
                        "heading_deg": json_f64(pose.radians.to_degrees()),
                        "heading_rad": json_f64(pose.radians),
                        "source": "field2d",
                    }),
                );
            }
        }
        Some(NtValue::IntArray(v)) => {
            let (limit, truncated) = array_cap(v.len(), max_array);
            let items = v.iter().take(limit).copied().map(Value::from).collect();
            insert_array(&mut map, items, v.len(), truncated);
        }
        Some(NtValue::StringArray(v)) => {
            let (limit, truncated) = array_cap(v.len(), max_array);
            let items = v.iter().take(limit).cloned().map(Value::String).collect();
            insert_array(&mut map, items, v.len(), truncated);
        }
        Some(NtValue::Pose2d { x, y, radians }) => {
            map.insert(
                "value".into(),
                json!({
                    "x_m": json_f64(*x),
                    "y_m": json_f64(*y),
                    "heading_rad": json_f64(*radians),
                    "heading_deg": json_f64(radians.to_degrees()),
                    "source": "struct:Pose2d",
                }),
            );
        }
        Some(NtValue::Pose3d {
            x,
            y,
            z,
            qw,
            qx,
            qy,
            qz,
        }) => {
            let yaw_rad = quaternion_to_yaw(*qw, *qx, *qy, *qz);
            map.insert(
                "value".into(),
                json!({
                    "x_m": json_f64(*x),
                    "y_m": json_f64(*y),
                    "z_m": json_f64(*z),
                    "qw": json_f64(*qw),
                    "qx": json_f64(*qx),
                    "qy": json_f64(*qy),
                    "qz": json_f64(*qz),
                    "yaw_rad": json_f64(yaw_rad),
                    "yaw_deg": json_f64(yaw_rad.to_degrees()),
                    "source": "struct:Pose3d",
                }),
            );
        }
        Some(NtValue::Pose2dArray(poses)) => {
            let (limit, truncated) = array_cap(poses.len(), max_array);
            let items = poses
                .iter()
                .take(limit)
                .map(|(x, y, radians)| {
                    json!({
                        "x_m": json_f64(*x),
                        "y_m": json_f64(*y),
                        "heading_rad": json_f64(*radians),
                        "heading_deg": json_f64(radians.to_degrees()),
                    })
                })
                .collect();
            insert_array(&mut map, items, poses.len(), truncated);
        }
        Some(NtValue::ChassisSpeeds { vx, vy, omega }) => {
            map.insert(
                "value".into(),
                json!({
                    "vx_mps": json_f64(*vx),
                    "vy_mps": json_f64(*vy),
                    "omega_radps": json_f64(*omega),
                }),
            );
        }
        Some(NtValue::Twist2d { dx, dy, dtheta }) => {
            map.insert(
                "value".into(),
                json!({
                    "dx_m": json_f64(*dx),
                    "dy_m": json_f64(*dy),
                    "dtheta_rad": json_f64(*dtheta),
                }),
            );
        }
        Some(NtValue::SwerveModuleStates(mods)) => {
            let (limit, truncated) = array_cap(mods.len(), max_array);
            let items = mods
                .iter()
                .take(limit)
                .map(|m| {
                    json!({
                        "speed_mps": json_f64(m.speed_mps),
                        "angle_rad": json_f64(m.angle_rad),
                        "angle_deg": json_f64(m.angle_rad.to_degrees()),
                    })
                })
                .collect();
            insert_array(&mut map, items, mods.len(), truncated);
        }
        Some(NtValue::Raw(bytes)) => {
            let decoded = if td.allows_dynamic_registry_decode() {
                td.type_str
                    .as_deref()
                    .filter(|ts| ts.starts_with("struct:"))
                    .and_then(|ts| {
                        decode_dynamic_struct_typed(ts, bytes, &store.schemas, max_array)
                    })
            } else {
                None
            };

            if let Some(ds) = decoded {
                let decoded_val = encode_decoded_value(&ds.value);
                map.insert(
                    "decoded".into(),
                    json!({
                        "struct_name": ds.struct_name,
                        "is_array": ds.is_array,
                        "byte_len": ds.byte_len,
                        "value": decoded_val.clone(),
                    }),
                );
                map.insert("value".into(), decoded_val);
                if include_raw {
                    map.insert("raw_hex".into(), encode_raw_hex(bytes, max_array));
                }
            } else {
                map.insert("value".into(), encode_raw_hex(bytes, max_array));
            }
        }
    }

    Value::Object(map)
}

/// Serialize a discovered WPILib `String Chooser` entry as JSON.
pub fn encode_chooser_json(c: &ChooserInfo) -> Value {
    json!({
        "path": c.path,
        "options": c.options,
        "active": c.active,
        "selected": c.selected,
        "default": c.default,
        "effective": c.effective,
        "mismatch": c.mismatch,
    })
}

/// Serialize `FMSInfo/*` robot state from `store`, accepting both slashless
/// and leading-`/` topic spellings.
pub fn encode_fms_json(store: &Store) -> Value {
    let is_red_alliance = match lookup_fms_value(store, "FMSInfo/IsRedAlliance") {
        Some(NtValue::Boolean(b)) => Value::Bool(*b),
        _ => Value::Null,
    };
    let control = match lookup_fms_value(store, "FMSInfo/FMSControlData") {
        Some(NtValue::Int(word)) => Some(decode_fms_control_word(*word)),
        _ => None,
    };
    let mode = control.as_ref().map_or("unknown", |state| state.mode);
    let control_json = match control {
        Some(state) => json!({
            "control_word": state.control_word,
            "enabled": state.enabled,
            "autonomous": state.autonomous,
            "test": state.test,
            "e_stop": state.e_stop,
            "fms_attached": state.fms_attached,
            "ds_attached": state.ds_attached,
            "mode": state.mode,
        }),
        None => Value::Null,
    };
    let event_name = match lookup_fms_value(store, "FMSInfo/EventName") {
        Some(NtValue::Str(s)) => Value::String(s.clone()),
        _ => Value::Null,
    };
    let match_type = match lookup_fms_value(store, "FMSInfo/MatchType") {
        Some(NtValue::Int(i)) => json!(i),
        _ => Value::Null,
    };
    let match_number = match lookup_fms_value(store, "FMSInfo/MatchNumber") {
        Some(NtValue::Int(i)) => json!(i),
        _ => Value::Null,
    };
    let station_number = match lookup_fms_value(store, "FMSInfo/StationNumber") {
        Some(NtValue::Int(i)) => json!(i),
        _ => Value::Null,
    };
    let match_time_s = match lookup_fms_value(store, "FMSInfo/MatchTime") {
        Some(NtValue::Double(t)) => json_f64(*t),
        _ => Value::Null,
    };

    json!({
        "is_red_alliance": is_red_alliance,
        "control": control_json,
        "mode": mode,
        "event_name": event_name,
        "match_type": match_type,
        "match_number": match_number,
        "station_number": station_number,
        "match_time_s": match_time_s,
    })
}

/// Write a JSON value followed by a newline and flush `out`.
///
/// Returns `Ok(false)` when writing or flushing hits `BrokenPipe` so streaming
/// callers can terminate cleanly when piped into tools like `head`.
pub fn write_json_line(out: &mut impl Write, val: &Value, pretty: bool) -> io::Result<bool> {
    let mut buf = if pretty {
        serde_json::to_vec_pretty(val)?
    } else {
        serde_json::to_vec(val)?
    };
    buf.push(b'\n');
    match out.write_all(&buf).and_then(|()| out.flush()) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(err) => Err(err),
    }
}

/// Emit a single-line structured error JSON object to `stderr`.
///
/// Write and flush errors (including `BrokenPipe`) are intentionally ignored.
pub fn write_error_json(
    code: &str,
    target: Option<&str>,
    target_source: Option<&str>,
    message: &str,
    hint: Option<&str>,
) {
    let payload = json!({
        "error": {
            "code": code,
            "target": target,
            "target_source": target_source,
            "message": message,
            "hint": hint,
        }
    });
    let mut stderr = io::stderr().lock();
    let _ = write_json_line(&mut stderr, &payload, false);
}

fn array_cap(len: usize, max_array: usize) -> (usize, bool) {
    if max_array == 0 || len <= max_array {
        (len, false)
    } else {
        (max_array, true)
    }
}

fn insert_array(
    map: &mut Map<String, Value>,
    items: Vec<Value>,
    total_len: usize,
    truncated: bool,
) {
    map.insert("value".into(), Value::Array(items));
    map.insert("value_len".into(), json!(total_len));
    map.insert("value_truncated".into(), Value::Bool(truncated));
}

fn encode_raw_hex(bytes: &[u8], max_array: usize) -> Value {
    let (cap, truncated) = array_cap(
        bytes.len(),
        if max_array == 0 {
            0
        } else {
            DEFAULT_RAW_HEX_CAP
        },
    );
    let mut hex = String::with_capacity(cap * 2);
    for b in &bytes[..cap] {
        let _ = write!(hex, "{b:02x}");
    }
    json!({
        "encoding": "hex",
        "byte_len": bytes.len(),
        "hex": hex,
        "truncated": truncated,
    })
}

fn lookup_fms_value<'a>(store: &'a Store, key: &str) -> Option<&'a NtValue> {
    if let Some(val) = store.topics.get(key).and_then(|t| t.current.as_ref()) {
        return Some(val);
    }
    let with_slash = format!("/{key}");
    store
        .topics
        .get(&with_slash)
        .and_then(|t| t.current.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use riont_store::pose::SwerveModuleState;
    use riont_store::store::NtType;
    use std::time::Duration;

    fn make_topic(
        store: &mut Store,
        name: &str,
        data_type: NtType,
        type_str: Option<&str>,
        value: Option<NtValue>,
        ts_us: u64,
        now: Instant,
    ) {
        {
            let td = store.ensure(name);
            td.data_type = data_type;
            td.set_type_str(type_str.map(str::to_string));
        }
        if let Some(v) = value {
            store.apply_value(name, v, ts_us, now);
        }
    }

    #[test]
    fn json_f64_handles_special_and_finite_values() {
        assert_eq!(json_f64(f64::NAN), json!("NaN"));
        assert_eq!(json_f64(f64::INFINITY), json!("Infinity"));
        assert_eq!(json_f64(f64::NEG_INFINITY), json!("-Infinity"));
        assert_eq!(json_f64(3.25), json!(3.25));

        let neg_zero = json_f64(-0.0);
        assert!(neg_zero.is_number());
        assert_eq!(neg_zero.as_f64().unwrap().to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn encode_decoded_value_covers_all_variants() {
        let tree = DecodedValue::Struct(vec![
            ("flag".into(), DecodedValue::Bool(true)),
            ("signed".into(), DecodedValue::Int(-7)),
            ("unsigned".into(), DecodedValue::Uint(42)),
            ("nan".into(), DecodedValue::Float(f64::NAN)),
            ("inf".into(), DecodedValue::Float(f64::INFINITY)),
            ("ninf".into(), DecodedValue::Float(f64::NEG_INFINITY)),
            ("label".into(), DecodedValue::Str("ok".into())),
            (
                "mode".into(),
                DecodedValue::Enum {
                    raw: 2,
                    variant: Some("AUTO".into()),
                },
            ),
            (
                "arr".into(),
                DecodedValue::Array {
                    items: vec![DecodedValue::Int(1), DecodedValue::Int(2)],
                    total_len: 5,
                    truncated: true,
                },
            ),
        ]);

        assert_eq!(
            encode_decoded_value(&tree),
            json!({
                "flag": true,
                "signed": -7,
                "unsigned": 42,
                "nan": "NaN",
                "inf": "Infinity",
                "ninf": "-Infinity",
                "label": "ok",
                "mode": { "raw": 2, "variant": "AUTO" },
                "arr": { "items": [1, 2], "total_len": 5, "truncated": true },
            })
        );
    }

    #[test]
    fn encode_topic_json_covers_all_nt_value_variants_and_metadata() {
        let now = Instant::now();
        let mut store = Store::new();

        make_topic(
            &mut store,
            "/Empty/Topic",
            NtType::Double,
            None,
            None,
            0,
            now,
        );
        {
            let td = store.topics.get_mut("/Empty/Topic").unwrap();
            td.persistent = true;
            td.retained = true;
        }
        let empty = encode_topic_json(
            store.topics.get("/Empty/Topic").unwrap(),
            &store,
            8,
            false,
            false,
            now,
        );
        assert_eq!(empty["name"], "Empty/Topic");
        assert_eq!(empty["type"], "double");
        assert_eq!(empty["nt_type"], "double");
        assert_eq!(empty["has_value"], false);
        assert_eq!(empty["persistent"], true);
        assert_eq!(empty["retained"], true);
        assert_eq!(empty["server_ts_us"], Value::Null);
        assert_eq!(empty["value"], Value::Null);
        assert!(empty.get("hz").is_none());

        let scalar_cases = vec![
            (
                "/T/Bool",
                NtType::Boolean,
                None,
                NtValue::Boolean(true),
                json!(true),
            ),
            (
                "/T/Dbl",
                NtType::Double,
                None,
                NtValue::Double(f64::NAN),
                json!("NaN"),
            ),
            ("/T/Int", NtType::Int, None, NtValue::Int(-12), json!(-12)),
            (
                "/T/Str",
                NtType::Str,
                None,
                NtValue::Str("abc".into()),
                json!("abc"),
            ),
            (
                "/T/Json",
                NtType::Json,
                Some("json"),
                NtValue::Json(r#"{"k":1}"#.into()),
                json!(r#"{"k":1}"#),
            ),
            (
                "/T/Pose2d",
                NtType::Pose2d,
                Some("struct:Pose2d"),
                NtValue::Pose2d {
                    x: 1.5,
                    y: 2.5,
                    radians: std::f64::consts::FRAC_PI_2,
                },
                json!({
                    "x_m": 1.5,
                    "y_m": 2.5,
                    "heading_rad": std::f64::consts::FRAC_PI_2,
                    "heading_deg": 90.0,
                    "source": "struct:Pose2d",
                }),
            ),
            (
                "/T/Chassis",
                NtType::ChassisSpeeds,
                Some("struct:ChassisSpeeds"),
                NtValue::ChassisSpeeds {
                    vx: 1.0,
                    vy: f64::INFINITY,
                    omega: -0.5,
                },
                json!({
                    "vx_mps": 1.0,
                    "vy_mps": "Infinity",
                    "omega_radps": -0.5,
                }),
            ),
            (
                "/T/Twist",
                NtType::Twist2d,
                Some("struct:Twist2d"),
                NtValue::Twist2d {
                    dx: 0.25,
                    dy: -0.25,
                    dtheta: f64::NEG_INFINITY,
                },
                json!({
                    "dx_m": 0.25,
                    "dy_m": -0.25,
                    "dtheta_rad": "-Infinity",
                }),
            ),
        ];

        for (name, ty, type_str, val, expected_val) in scalar_cases {
            make_topic(&mut store, name, ty, type_str, Some(val), 100, now);
            let encoded = encode_topic_json(
                store.topics.get(name).unwrap(),
                &store,
                8,
                false,
                false,
                now,
            );
            assert_eq!(encoded["value"], expected_val, "mismatch for {name}");
            assert_eq!(encoded["has_value"], true);
            assert_eq!(encoded["server_ts_us"], 100);
            assert!(encoded.get("hz").is_none());
        }

        // Pose3d rotated +90 deg about +Z.
        let half = std::f64::consts::FRAC_PI_4;
        make_topic(
            &mut store,
            "/T/Pose3d",
            NtType::Pose3d,
            Some("struct:Pose3d"),
            Some(NtValue::Pose3d {
                x: 1.0,
                y: 2.0,
                z: 3.0,
                qw: half.cos(),
                qx: 0.0,
                qy: 0.0,
                qz: half.sin(),
            }),
            200,
            now,
        );
        let p3 = encode_topic_json(
            store.topics.get("/T/Pose3d").unwrap(),
            &store,
            8,
            false,
            false,
            now,
        );
        assert_eq!(p3["value"]["x_m"], 1.0);
        assert_eq!(p3["value"]["z_m"], 3.0);
        assert!(
            (p3["value"]["yaw_rad"].as_f64().unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-9
        );
        assert!((p3["value"]["yaw_deg"].as_f64().unwrap() - 90.0).abs() < 1e-9);
        assert_eq!(p3["value"]["source"], "struct:Pose3d");

        // Arrays: truncation vs unlimited (max_array == 0) plus NaN/Inf in DoubleArray.
        make_topic(
            &mut store,
            "/T/BoolArr",
            NtType::BooleanArray,
            None,
            Some(NtValue::BooleanArray(vec![true, false, true])),
            300,
            now,
        );
        make_topic(
            &mut store,
            "/T/DblArr",
            NtType::DoubleArray,
            None,
            Some(NtValue::DoubleArray(vec![
                1.0,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ])),
            300,
            now,
        );
        make_topic(
            &mut store,
            "/T/IntArr",
            NtType::IntArray,
            None,
            Some(NtValue::IntArray(vec![10, 20, 30])),
            300,
            now,
        );
        make_topic(
            &mut store,
            "/T/StrArr",
            NtType::StringArray,
            None,
            Some(NtValue::StringArray(vec![
                "a".into(),
                "b".into(),
                "c".into(),
            ])),
            300,
            now,
        );
        make_topic(
            &mut store,
            "/T/PoseArr",
            NtType::Pose2dArray,
            Some("struct:Pose2d[]"),
            Some(NtValue::Pose2dArray(vec![
                (1.0, 2.0, 0.0),
                (3.0, 4.0, std::f64::consts::PI),
                (5.0, 6.0, 0.5),
            ])),
            300,
            now,
        );
        make_topic(
            &mut store,
            "/T/Swerve",
            NtType::SwerveModuleStates,
            Some("struct:SwerveModuleState[]"),
            Some(NtValue::SwerveModuleStates(vec![
                SwerveModuleState {
                    speed_mps: 2.0,
                    angle_rad: 0.0,
                },
                SwerveModuleState {
                    speed_mps: 3.0,
                    angle_rad: std::f64::consts::FRAC_PI_2,
                },
                SwerveModuleState {
                    speed_mps: 4.0,
                    angle_rad: std::f64::consts::PI,
                },
            ])),
            300,
            now,
        );

        let ba_trunc = encode_topic_json(
            store.topics.get("/T/BoolArr").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(ba_trunc["value"], json!([true, false]));
        assert_eq!(ba_trunc["value_len"], 3);
        assert_eq!(ba_trunc["value_truncated"], true);

        let ba_full = encode_topic_json(
            store.topics.get("/T/BoolArr").unwrap(),
            &store,
            0,
            false,
            false,
            now,
        );
        assert_eq!(ba_full["value"], json!([true, false, true]));
        assert_eq!(ba_full["value_len"], 3);
        assert_eq!(ba_full["value_truncated"], false);

        let da_trunc = encode_topic_json(
            store.topics.get("/T/DblArr").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(da_trunc["value"], json!([1.0, "NaN"]));
        assert_eq!(da_trunc["value_len"], 4);
        assert_eq!(da_trunc["value_truncated"], true);

        let da_full = encode_topic_json(
            store.topics.get("/T/DblArr").unwrap(),
            &store,
            0,
            false,
            false,
            now,
        );
        assert_eq!(
            da_full["value"],
            json!([1.0, "NaN", "Infinity", "-Infinity"])
        );
        assert_eq!(da_full["value_truncated"], false);

        let ia = encode_topic_json(
            store.topics.get("/T/IntArr").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(ia["value"], json!([10, 20]));
        assert_eq!(ia["value_len"], 3);
        assert_eq!(ia["value_truncated"], true);

        let sa = encode_topic_json(
            store.topics.get("/T/StrArr").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(sa["value"], json!(["a", "b"]));
        assert_eq!(sa["value_len"], 3);
        assert_eq!(sa["value_truncated"], true);

        let pa = encode_topic_json(
            store.topics.get("/T/PoseArr").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(pa["value"].as_array().unwrap().len(), 2);
        assert_eq!(pa["value_len"], 3);
        assert_eq!(pa["value_truncated"], true);
        assert_eq!(pa["value"][1]["heading_deg"], 180.0);

        let sw = encode_topic_json(
            store.topics.get("/T/Swerve").unwrap(),
            &store,
            2,
            false,
            false,
            now,
        );
        assert_eq!(sw["value"].as_array().unwrap().len(), 2);
        assert_eq!(sw["value_len"], 3);
        assert_eq!(sw["value_truncated"], true);
        assert_eq!(sw["value"][1]["speed_mps"], 3.0);
        assert_eq!(sw["value"][1]["angle_deg"], 90.0);

        // include_hz == true adds the key even when never updated (null), reports 0.0 for one sample, and measures Hz once sampled twice.
        let empty_hz = encode_topic_json(
            store.topics.get("/Empty/Topic").unwrap(),
            &store,
            8,
            false,
            true,
            now,
        );
        assert_eq!(empty_hz["hz"], Value::Null);
        let one_sample = encode_topic_json(
            store.topics.get("/T/Int").unwrap(),
            &store,
            8,
            false,
            true,
            now,
        );
        assert_eq!(one_sample["hz"], json!(0.0));
        store.apply_value(
            "/T/Int",
            NtValue::Int(-11),
            100_100,
            now + Duration::from_millis(100),
        );
        let two_samples = encode_topic_json(
            store.topics.get("/T/Int").unwrap(),
            &store,
            8,
            false,
            true,
            now + Duration::from_millis(100),
        );
        assert!((two_samples["hz"].as_f64().unwrap() - 10.0).abs() < 0.5);
    }

    #[test]
    fn encode_topic_json_raw_hex_cap_and_dynamic_struct() {
        let now = Instant::now();
        let mut store = Store::new();

        // Non-struct raw bytes > 256 bytes: capped unless max_array == 0.
        let big: Vec<u8> = (0u8..=255).chain([0xaa, 0xbb]).collect();
        make_topic(
            &mut store,
            "/Raw/Big",
            NtType::Raw,
            Some("raw"),
            Some(NtValue::Raw(big)),
            10,
            now,
        );
        let capped = encode_topic_json(
            store.topics.get("/Raw/Big").unwrap(),
            &store,
            8,
            false,
            false,
            now,
        );
        assert_eq!(capped["value"]["encoding"], "hex");
        assert_eq!(capped["value"]["byte_len"], 258);
        assert_eq!(capped["value"]["hex"].as_str().unwrap().len(), 512);
        assert_eq!(capped["value"]["truncated"], true);

        let full = encode_topic_json(
            store.topics.get("/Raw/Big").unwrap(),
            &store,
            0,
            false,
            false,
            now,
        );
        assert_eq!(full["value"]["byte_len"], 258);
        assert_eq!(full["value"]["hex"].as_str().unwrap().len(), 516);
        assert_eq!(full["value"]["truncated"], false);
        assert!(full["value"]["hex"].as_str().unwrap().ends_with("aabb"));

        // Unknown struct falls back to hex object.
        make_topic(
            &mut store,
            "/Raw/Unknown",
            NtType::Raw,
            Some("struct:MissingType"),
            Some(NtValue::Raw(vec![0xde, 0xad])),
            11,
            now,
        );
        let unk = encode_topic_json(
            store.topics.get("/Raw/Unknown").unwrap(),
            &store,
            8,
            false,
            false,
            now,
        );
        assert!(unk.get("decoded").is_none());
        assert_eq!(unk["value"]["hex"], "dead");
        assert_eq!(unk["value"]["truncated"], false);

        // Dynamic struct schema with non-finite floats.
        store.apply_value(
            "/.schema/struct:CustomTelemetry",
            NtValue::Raw(b"double temp;double limit;int32 code".to_vec()),
            12,
            now,
        );
        let mut payload = Vec::with_capacity(20);
        payload.extend_from_slice(&f64::NAN.to_le_bytes());
        payload.extend_from_slice(&f64::NEG_INFINITY.to_le_bytes());
        payload.extend_from_slice(&7i32.to_le_bytes());
        make_topic(
            &mut store,
            "/Raw/Custom",
            NtType::Raw,
            Some("struct:CustomTelemetry"),
            Some(NtValue::Raw(payload)),
            13,
            now,
        );

        let no_raw = encode_topic_json(
            store.topics.get("/Raw/Custom").unwrap(),
            &store,
            8,
            false,
            false,
            now,
        );
        assert_eq!(no_raw["decoded"]["struct_name"], "CustomTelemetry");
        assert_eq!(no_raw["decoded"]["is_array"], false);
        assert_eq!(no_raw["decoded"]["byte_len"], 20);
        assert_eq!(
            no_raw["value"],
            json!({ "temp": "NaN", "limit": "-Infinity", "code": 7 })
        );
        assert_eq!(no_raw["decoded"]["value"], no_raw["value"]);
        assert!(no_raw.get("raw_hex").is_none());

        let with_raw = encode_topic_json(
            store.topics.get("/Raw/Custom").unwrap(),
            &store,
            8,
            true,
            false,
            now,
        );
        assert_eq!(with_raw["raw_hex"]["encoding"], "hex");
        assert_eq!(with_raw["raw_hex"]["byte_len"], 20);
        assert_eq!(with_raw["raw_hex"]["truncated"], false);
    }

    #[test]
    fn encode_topic_json_includes_field2d_decoded_pose() {
        let now = Instant::now();
        let mut store = Store::new();
        store.apply_value(
            "SmartDashboard/Field/.type",
            NtValue::Str("Field2d".into()),
            1,
            now,
        );
        store.apply_value(
            "SmartDashboard/Field/Robot",
            NtValue::DoubleArray(vec![3.5, 4.25, 90.0]),
            2,
            now,
        );

        let td = store.topics.get("SmartDashboard/Field/Robot").unwrap();
        let encoded = encode_topic_json(td, &store, 8, false, false, now);
        assert_eq!(
            encoded["decoded_pose"],
            json!({
                "x_m": 3.5,
                "y_m": 4.25,
                "heading_deg": 90.0,
                "heading_rad": std::f64::consts::FRAC_PI_2,
                "source": "field2d",
            })
        );
    }

    #[test]
    fn encode_chooser_json_preserves_fields() {
        let info = ChooserInfo {
            path: "SmartDashboard/Auto".into(),
            options: vec!["A".into(), "B".into()],
            selected: Some("B".into()),
            active: Some("A".into()),
            default: Some("A".into()),
            effective: Some("A".into()),
            mismatch: true,
            kind: riont_store::store::ChooserKind::StringChooser,
        };
        assert_eq!(
            encode_chooser_json(&info),
            json!({
                "path": "SmartDashboard/Auto",
                "options": ["A", "B"],
                "active": "A",
                "selected": "B",
                "default": "A",
                "effective": "A",
                "mismatch": true,
            })
        );
    }

    #[test]
    fn encode_fms_json_handles_all_fields_and_missing_store() {
        let now = Instant::now();
        let empty = Store::new();
        assert_eq!(
            encode_fms_json(&empty),
            json!({
                "is_red_alliance": null,
                "control": null,
                "mode": "unknown",
                "event_name": null,
                "match_type": null,
                "match_number": null,
                "station_number": null,
                "match_time_s": null,
            })
        );

        let mut store = Store::new();
        // Mix slashless and leading-'/' spellings.
        store.apply_value("FMSInfo/IsRedAlliance", NtValue::Boolean(true), 1, now);
        store.apply_value("/FMSInfo/FMSControlData", NtValue::Int(0x33), 2, now);
        store.apply_value("FMSInfo/EventName", NtValue::Str("CURIE".into()), 3, now);
        store.apply_value("/FMSInfo/MatchType", NtValue::Int(2), 4, now);
        store.apply_value("FMSInfo/MatchNumber", NtValue::Int(42), 5, now);
        store.apply_value("/FMSInfo/StationNumber", NtValue::Int(1), 6, now);
        store.apply_value("FMSInfo/MatchTime", NtValue::Double(13.5), 7, now);

        assert_eq!(
            encode_fms_json(&store),
            json!({
                "is_red_alliance": true,
                "control": {
                    "control_word": 0x33,
                    "enabled": true,
                    "autonomous": true,
                    "test": false,
                    "e_stop": false,
                    "fms_attached": true,
                    "ds_attached": true,
                    "mode": "auto",
                },
                "mode": "auto",
                "event_name": "CURIE",
                "match_type": 2,
                "match_number": 42,
                "station_number": 1,
                "match_time_s": 13.5,
            })
        );
    }

    #[test]
    fn write_json_line_handles_normal_pretty_broken_pipe_and_errors() {
        let val = json!({ "a": 1 });

        let mut compact = Vec::new();
        assert!(write_json_line(&mut compact, &val, false).unwrap());
        assert_eq!(String::from_utf8(compact).unwrap(), "{\"a\":1}\n");

        let mut pretty = Vec::new();
        assert!(write_json_line(&mut pretty, &val, true).unwrap());
        let pretty_str = String::from_utf8(pretty).unwrap();
        assert!(pretty_str.contains('\n'));
        assert!(pretty_str.ends_with("}\n"));

        struct FailingWriter {
            fail_on_flush: bool,
            kind: io::ErrorKind,
        }
        impl Write for FailingWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.fail_on_flush {
                    Ok(buf.len())
                } else {
                    Err(io::Error::new(self.kind, "write failed"))
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                if self.fail_on_flush {
                    Err(io::Error::new(self.kind, "flush failed"))
                } else {
                    Ok(())
                }
            }
        }

        let mut bp_write = FailingWriter {
            fail_on_flush: false,
            kind: io::ErrorKind::BrokenPipe,
        };
        assert!(!write_json_line(&mut bp_write, &val, false).unwrap());

        let mut bp_flush = FailingWriter {
            fail_on_flush: true,
            kind: io::ErrorKind::BrokenPipe,
        };
        assert!(!write_json_line(&mut bp_flush, &val, false).unwrap());

        let mut other_err = FailingWriter {
            fail_on_flush: false,
            kind: io::ErrorKind::PermissionDenied,
        };
        assert_eq!(
            write_json_line(&mut other_err, &val, false)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}

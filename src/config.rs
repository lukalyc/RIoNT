//! Persistent configuration: `~/.config/riont/config.json`.
//!
//! Single source of truth for saved robot targets (the Connection Picker's
//! list), workspace presets, last-connected target, and the SSH settings
//! used by `System: Restart Robot Code`. Edited in-app via the Settings
//! Table (`,`), Settings palette commands, or directly with `$EDITOR`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Test-only config redirect: THREAD-LOCAL, so every test thread gets its
// own scratch file — parallel `cargo test` threads never share (and never
// race on) a config file. Set per-thread by `tests_tui::hermetic_config`.
#[cfg(test)]
thread_local! {
    static TEST_PATH: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_test_path(p: std::path::PathBuf) {
    TEST_PATH.with(|slot| *slot.borrow_mut() = Some(p));
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedTarget {
    pub name: String,
    pub ip: String,
}

pub const ROBORIO_SSH_USER: &str = "admin";
pub const ROBORIO_RESTART_CMD: &str = "/usr/local/frc/bin/frcRunRobot.sh restart";
pub const SYSTEMCORE_SSH_USER: &str = "systemcore";
pub const SYSTEMCORE_RESTART_CMD: &str = "sudo systemctl restart robot";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SystemSettings {
    pub ssh_user: String,
    pub restart_cmd: String,
    #[serde(default)]
    pub editor: Option<String>,
}

impl Default for SystemSettings {
    fn default() -> Self {
        SystemSettings {
            ssh_user: ROBORIO_SSH_USER.into(),
            restart_cmd: ROBORIO_RESTART_CMD.into(),
            editor: None,
        }
    }
}

/// Field geometry + user-chosen rendering options for pose visualization.
/// `alliance` flips the rendered field mirror ONLY when the user sets it
/// explicitly — the app never infers an alliance from topic names.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FieldSettings {
    #[serde(default = "default_length_m")]
    pub length_m: f64,
    #[serde(default = "default_width_m")]
    pub width_m: f64,
    pub alliance: String,
    /// Built-in field map name (see field::BUILTIN_MAPS). Cycled by the
    /// Settings Table (`,`) and palette `Field: Cycle Map` command.
    #[serde(default = "default_map")]
    pub map: String,
    /// External field JSON (PathPlanner format: fieldLength/fieldWidth/
    /// walls, meters, blue origin). When set and parseable it OVERRIDES
    /// the built-in map — THE path for new seasons (scripts/fetch_field.py
    /// writes this). Relative paths resolve against the launch directory.
    #[serde(default)]
    pub walls_file: Option<String>,
    /// Topics the user explicitly marked as robot pose (rendered as a
    /// field card even though the conservative auto-classifier passes on
    /// them). Managed by later user commands; persisted here only.
    #[serde(default)]
    pub force_pose_topics: Vec<String>,
    /// Auto-detected pose topics explicitly collapsed to compact numeric cards
    /// (`v` in the watchlist or `Field: Toggle Pose View on Active Card`).
    #[serde(default)]
    pub disable_pose_topics: Vec<String>,
    /// Field-card topics joined into ONE composite field card (overlay
    /// groups). Toggled per topic with `o` on a hovered field card;
    /// individual cards remain the default.
    #[serde(default)]
    pub overlay_topics: Vec<String>,
    /// Robot footprint in meters (length along the heading, width
    /// across), drawn as a rectangle with a center orientation arrow on
    /// field cards. Bumpers included if you want the true footprint.
    #[serde(default = "default_robot_length_m")]
    pub robot_length_m: f64,
    #[serde(default = "default_robot_width_m")]
    pub robot_width_m: f64,
}

fn default_length_m() -> f64 {
    16.54
}

fn default_width_m() -> f64 {
    8.21
}

fn default_map() -> String {
    "2026-rebuilt".into()
}

fn default_robot_length_m() -> f64 {
    0.9
}

fn default_robot_width_m() -> f64 {
    0.9
}

impl Default for FieldSettings {
    fn default() -> Self {
        FieldSettings {
            // 2025 REEFSCAPE: 16.54 m x 8.21 m, blue origin at the blue
            // driver-station wall, +x into the field.
            length_m: 16.54,
            width_m: 8.21,
            alliance: "blue".into(),
            map: default_map(),
            walls_file: None,
            force_pose_topics: Vec::new(),
            disable_pose_topics: Vec::new(),
            overlay_topics: Vec::new(),
            robot_length_m: default_robot_length_m(),
            robot_width_m: default_robot_width_m(),
        }
    }
}

/// One numbered workspace preset slot (`1..=9`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetSlot {
    /// Optional short label shown when loaded or hovered (`[1:bringup]`).
    #[serde(default)]
    pub name: String,
    /// Pinned topics (`prefix/*` for subtree globs).
    #[serde(default)]
    pub topics: Vec<String>,
}

/// UI split, theme, and mouse settings. Theme presets, pane splits, and
/// mouse capture are editable in-app via the Settings Table (`,`,
/// `Settings: Open Settings Table`) and Theme Picker, while `ui.colors`
/// `"#RRGGBB"` hex overrides live in `config.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiSettings {
    #[serde(default = "default_tree_width_pct")]
    pub tree_width_pct: u16,
    #[serde(default = "default_tree_height_pct")]
    pub tree_height_pct: u16,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub colors: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_mouse")]
    pub mouse: bool,
}

fn default_tree_width_pct() -> u16 {
    35
}

fn default_tree_height_pct() -> u16 {
    70
}

fn default_theme() -> String {
    "default".into()
}

fn default_mouse() -> bool {
    true
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings {
            tree_width_pct: default_tree_width_pct(),
            tree_height_pct: default_tree_height_pct(),
            theme: default_theme(),
            colors: std::collections::BTreeMap::new(),
            mouse: default_mouse(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub last_target: Option<String>,
    /// The last live watchlist, persisted after every mutation so a
    /// restart/quit never loses the operator's view. Same format as
    /// presets: plain topic path, or `prefix/*` for a subtree (glob) pin.
    #[serde(default)]
    pub last_view: Vec<String>,
    #[serde(default)]
    pub saved_targets: Vec<SavedTarget>,
    /// Legacy name-keyed workspace presets (`name -> topic list`), retained for
    /// backward compatibility with existing config files and migrated on write.
    #[serde(default)]
    pub presets: std::collections::BTreeMap<String, Vec<String>>,
    /// Numbered workspace preset slots (`1..=9`).
    #[serde(default)]
    pub preset_slots: std::collections::BTreeMap<u8, PresetSlot>,
    #[serde(default)]
    pub system: SystemSettings,
    #[serde(default)]
    pub field: FieldSettings,
    #[serde(default)]
    pub ui: UiSettings,
    /// Set by `load()` when the on-disk file failed to parse: the in-memory
    /// contents are then DEFAULTS, and a later `save()` must not silently
    /// overwrite the user's (fixable) file with them — see `save()`.
    #[serde(skip)]
    pub was_corrupt: bool,
}

impl Config {
    /// Default config when no file exists: common simulation, Systemcore, and roboRIO bench targets.
    pub fn with_defaults() -> Self {
        Config {
            last_target: None,
            last_view: Vec::new(),
            saved_targets: vec![
                SavedTarget {
                    name: "Simulation".into(),
                    ip: "127.0.0.1:5810".into(),
                },
                SavedTarget {
                    name: "Systemcore".into(),
                    ip: "robot.local:5810".into(),
                },
                SavedTarget {
                    name: "Systemcore USB".into(),
                    ip: if cfg!(target_os = "windows") {
                        "172.26.0.1:5810"
                    } else {
                        "172.27.0.1:5810"
                    }
                    .into(),
                },
                SavedTarget {
                    name: "Systemcore Wi-Fi".into(),
                    ip: "172.30.0.1:5810".into(),
                },
                SavedTarget {
                    name: "roboRIO USB".into(),
                    ip: "172.22.11.2:5810".into(),
                },
            ],
            presets: std::collections::BTreeMap::new(),
            preset_slots: std::collections::BTreeMap::new(),
            system: SystemSettings::default(),
            field: FieldSettings::default(),
            ui: UiSettings::default(),
            was_corrupt: false,
        }
    }

    /// `~/.config/riont/config.json`, or the path in `RIONT_CONFIG` when
    /// set (hermetic runs, portable installs). Under `cfg(test)` the
    /// thread-local scratch path wins over everything (see
    /// `Config::set_test_path`).
    pub fn path() -> PathBuf {
        #[cfg(test)]
        {
            let override_path = TEST_PATH.with(|slot| slot.borrow().clone());
            if let Some(p) = override_path {
                return p;
            }
        }
        if let Ok(p) = std::env::var("RIONT_CONFIG") {
            if !p.is_empty() {
                return PathBuf::from(p);
            }
        }
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        std::path::Path::new(&home)
            .join(".config")
            .join("riont")
            .join("config.json")
    }

    /// Load the config; missing file -> defaults. A malformed file also
    /// yields defaults (the caller warns) so a typo can never brick the UI —
    /// but it is flagged `was_corrupt` so `save()` protects the file.
    pub fn load() -> (Config, Option<String>) {
        match std::fs::read_to_string(Self::path()) {
            Ok(txt) => match serde_json::from_str(&txt) {
                Ok(c) => (c, None),
                Err(e) => {
                    let mut c = Config::with_defaults();
                    c.was_corrupt = true;
                    (c, Some(e.to_string()))
                }
            },
            Err(_) => (Config::with_defaults(), None),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        // Data-loss guard: if this in-memory config came from the
        // defaults-on-parse-error path, writing it would replace the
        // user's (fixable) file with defaults. Back the original up to
        // config.json.bak first; if it parses now the user already fixed
        // it in $EDITOR, and a plain overwrite of a valid file is fine.
        if self.was_corrupt {
            if let Ok(txt) = std::fs::read_to_string(path) {
                if serde_json::from_str::<Config>(&txt).is_err() {
                    let bak = path.with_extension("json.bak");
                    std::fs::copy(path, &bak).map_err(|e| e.to_string())?;
                }
            }
        }
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        if dir != std::path::Path::new(".") {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let txt = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("config");
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!("{}.{}.{}.tmp", fname, std::process::id(), seq));
        let written = (|| -> std::io::Result<()> {
            use std::io::Write;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(txt.as_bytes())?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, path)
        })();
        if written.is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
        // Guard against transient Windows Defender/indexer locks on the
        // destination (non-atomic fallback traded for pit responsiveness).
        std::fs::write(path, txt).map_err(|e| e.to_string())
    }

    /// Saved targets for the picker, most recently used first.
    pub fn picker_targets(&self) -> Vec<SavedTarget> {
        let mut v = self.saved_targets.clone();
        if let Some(last) = &self.last_target {
            let last_norm = riont_nt4::normalize_target_port(last);
            if let Some(pos) = v
                .iter()
                .position(|t| riont_nt4::normalize_target_port(&t.ip) == last_norm)
            {
                let t = v.remove(pos);
                v.insert(0, t);
            }
        }
        v
    }

    /// Resolve numbered preset slots `1..=9` (`0..9` indexed), folding in any
    /// legacy name-keyed `presets` into the first free slots without moving
    /// explicit slot entries.
    pub fn resolved_slots(&self) -> [Option<PresetSlot>; 9] {
        let mut slots: [Option<PresetSlot>; 9] = Default::default();
        for (&slot, ps) in &self.preset_slots {
            if (1..=9).contains(&slot) {
                slots[(slot - 1) as usize] = Some(ps.clone());
            }
        }
        for (name, topics) in &self.presets {
            let already = slots
                .iter()
                .flatten()
                .any(|s| &s.name == name && &s.topics == topics);
            if already {
                continue;
            }
            if let Some(empty) = slots.iter_mut().find(|s| s.is_none()) {
                *empty = Some(PresetSlot {
                    name: name.clone(),
                    topics: topics.clone(),
                });
            }
        }
        slots
    }

    /// Materialize legacy name-keyed `presets` into `preset_slots` before a
    /// mutation so slot indices never shift when new presets are saved.
    pub fn migrate_legacy_presets_to_slots(&mut self) {
        if self.presets.is_empty() {
            return;
        }
        let resolved = self.resolved_slots();
        self.preset_slots.clear();
        for (idx, slot) in resolved.into_iter().enumerate() {
            if let Some(ps) = slot {
                self.preset_slots.insert((idx + 1) as u8, ps);
            }
        }
        self.presets.clear();
    }

    /// Occupied slots in `1..=9` order as `(zero_based_idx, PresetSlot)`.
    pub fn occupied_slots(&self) -> Vec<(usize, PresetSlot)> {
        self.resolved_slots()
            .into_iter()
            .enumerate()
            .filter_map(|(idx, slot)| slot.map(|ps| (idx, ps)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_without_field_geometry_uses_defaults() {
        // Older/minimal configs (and the README example) omit length_m /
        // width_m; the whole config must still parse, never fall back.
        let cfg: Config =
            serde_json::from_str(r#"{"last_target": "10.1.18.2", "field": {"alliance": "blue"}}"#)
                .expect("minimal config must parse");
        assert_eq!(cfg.field.length_m, 16.54);
        assert_eq!(cfg.field.width_m, 8.21);
        assert_eq!(cfg.field.robot_length_m, 0.9);
        assert_eq!(cfg.field.robot_width_m, 0.9);
        assert_eq!(cfg.last_target.as_deref(), Some("10.1.18.2"));
    }

    #[test]
    fn robot_footprint_is_configurable() {
        let cfg: Config = serde_json::from_str(
            r#"{"field": {"alliance": "blue", "robot_length_m": 0.78,
                        "robot_width_m": 0.62}}"#,
        )
        .expect("robot footprint keys must parse");
        assert_eq!(cfg.field.robot_length_m, 0.78);
        assert_eq!(cfg.field.robot_width_m, 0.62);
    }

    #[test]
    fn default_field_map_is_2026_and_cycle_wraps() {
        assert_eq!(default_map(), "2026-rebuilt");
        // The palette's Cycle Map steps BUILTIN_MAPS in order and wraps —
        // with 2026 as the default, one cycle must land on 2024.
        let pos = crate::field::BUILTIN_MAPS
            .iter()
            .position(|n| *n == default_map())
            .expect("default map must be a built-in");
        assert_eq!(crate::field::BUILTIN_MAPS[(pos + 1) % 3], "2024-crescendo");
    }

    #[test]
    fn preset_slots_roundtrip_named_and_unnamed() {
        let mut cfg = Config::with_defaults();
        cfg.preset_slots.insert(
            1,
            PresetSlot {
                name: "bringup".into(),
                topics: vec!["Swerve/*".into()],
            },
        );
        cfg.preset_slots.insert(
            4,
            PresetSlot {
                name: String::new(),
                topics: vec!["SmartDashboard/Battery Voltage".into()],
            },
        );
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: Config = serde_json::from_str(&json).expect("deserialize");
        let slots = parsed.resolved_slots();
        assert_eq!(slots[0].as_ref().map(|s| s.name.as_str()), Some("bringup"));
        assert!(slots[1].is_none());
        assert!(slots[2].is_none());
        assert_eq!(slots[3].as_ref().map(|s| s.name.as_str()), Some(""));
        assert_eq!(
            slots[3].as_ref().map(|s| s.topics.as_slice()),
            Some(["SmartDashboard/Battery Voltage".to_string()].as_slice())
        );
    }

    #[test]
    fn legacy_presets_resolve_into_free_slots_without_clobbering_explicit() {
        let mut cfg = Config::with_defaults();
        cfg.preset_slots.insert(
            1,
            PresetSlot {
                name: "bringup".into(),
                topics: vec!["Bringup/*".into()],
            },
        );
        cfg.presets.insert("swerve".into(), vec!["Swerve/*".into()]);
        let slots = cfg.resolved_slots();
        assert_eq!(slots[0].as_ref().map(|s| s.name.as_str()), Some("bringup"));
        assert_eq!(slots[1].as_ref().map(|s| s.name.as_str()), Some("swerve"));
    }

    #[test]
    fn disable_pose_topics_defaults_empty_and_roundtrips() {
        let minimal: Config = serde_json::from_str("{}").expect("deserialize minimal");
        assert!(minimal.field.disable_pose_topics.is_empty());

        let mut cfg = Config::with_defaults();
        cfg.field.disable_pose_topics = vec!["Drive/Pose2d".into()];
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: Config = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(
            parsed.field.disable_pose_topics,
            vec!["Drive/Pose2d".to_string()]
        );
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "riont-config-{}-{}-{}",
                label,
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn save_to_writes_atomically_without_leftover_tmp() {
        let dir = TempDir::new("atomic");
        let path = dir.0.join("config.json");

        let mut cfg = Config::with_defaults();
        cfg.last_target = Some("10.0.0.2".into());
        cfg.save_to(&path).expect("initial save");

        cfg.last_target = Some("10.1.2.2".into());
        cfg.save_to(&path).expect("overwrite save");

        let txt = std::fs::read_to_string(&path).expect("read config");
        let parsed: Config = serde_json::from_str(&txt).expect("parse config");
        assert_eq!(parsed.last_target.as_deref(), Some("10.1.2.2"));

        let entries: Vec<String> = std::fs::read_dir(&dir.0)
            .expect("read temp dir")
            .map(|e| {
                e.expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(entries, vec!["config.json".to_string()]);
    }

    #[test]
    fn save_to_concurrent_saves_do_not_collide_or_leave_tmp() {
        let dir = TempDir::new("concurrent");
        let path = dir.0.join("config.json");

        std::thread::scope(|s| {
            for i in 0..4 {
                let target = path.clone();
                s.spawn(move || {
                    for j in 0..10 {
                        let mut cfg = Config::with_defaults();
                        cfg.last_target = Some(format!("10.{}.{}.2", i, j));
                        cfg.save_to(&target).expect("concurrent save");
                    }
                });
            }
        });

        let txt = std::fs::read_to_string(&path).expect("read config");
        let parsed: Config = serde_json::from_str(&txt).expect("parse valid json");
        assert!(parsed.last_target.is_some());

        let entries: Vec<String> = std::fs::read_dir(&dir.0)
            .expect("read temp dir")
            .map(|e| {
                e.expect("dir entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(entries, vec!["config.json".to_string()]);
    }

    #[test]
    fn ui_settings_defaults_and_lenient_parse() {
        let minimal: Config = serde_json::from_str("{}").expect("minimal config parses");
        assert_eq!(minimal.ui, UiSettings::default());
        assert_eq!(minimal.ui.tree_width_pct, 35);
        assert_eq!(minimal.ui.tree_height_pct, 70);
        assert_eq!(minimal.ui.theme, "default");
        assert!(minimal.ui.colors.is_empty());
        assert!(minimal.ui.mouse);

        let quirky: Config = serde_json::from_str(
            r##"{"ui": {"tree_width_pct": 5, "tree_height_pct": 99, "theme": "neon", "colors": {"ok": "not-hex", "bogus": "#112233"}, "mouse": false}}"##,
        )
        .expect("out-of-range splits, unknown theme, and bad hex must not fail load");
        assert!(!quirky.was_corrupt);
        assert_eq!(quirky.ui.tree_width_pct, 5);
        assert_eq!(quirky.ui.tree_height_pct, 99);
        assert_eq!(quirky.ui.theme, "neon");
        assert!(!quirky.ui.mouse);
        assert_eq!(
            quirky.ui.colors.get("ok").map(String::as_str),
            Some("not-hex")
        );
    }

    #[test]
    fn system_editor_defaults_none_and_roundtrips() {
        let omitted: Config =
            serde_json::from_str(r#"{"system": {"ssh_user": "admin", "restart_cmd": "reboot"}}"#)
                .expect("config without system.editor must parse");
        assert_eq!(omitted.system.editor, None);

        let explicit_null: Config = serde_json::from_str(
            r#"{"system": {"ssh_user": "admin", "restart_cmd": "reboot", "editor": null}}"#,
        )
        .expect("config with null system.editor must parse");
        assert_eq!(explicit_null.system.editor, None);

        let minimal: Config = serde_json::from_str("{}").expect("minimal config must parse");
        assert_eq!(minimal.system.editor, None);

        let mut cfg = Config::with_defaults();
        cfg.system.editor = Some("code --wait".into());
        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: Config = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed.system.editor.as_deref(), Some("code --wait"));
    }

    #[test]
    fn default_saved_targets_and_system_settings_preserve_compat() {
        let cfg = Config::with_defaults();
        assert_eq!(cfg.system.ssh_user, ROBORIO_SSH_USER);
        assert_eq!(cfg.system.restart_cmd, ROBORIO_RESTART_CMD);
        assert_eq!(cfg.system.editor, None);

        let expected_sc_usb = if cfg!(target_os = "windows") {
            "172.26.0.1:5810"
        } else {
            "172.27.0.1:5810"
        };
        assert_eq!(
            cfg.saved_targets,
            vec![
                SavedTarget {
                    name: "Simulation".into(),
                    ip: "127.0.0.1:5810".into(),
                },
                SavedTarget {
                    name: "Systemcore".into(),
                    ip: "robot.local:5810".into(),
                },
                SavedTarget {
                    name: "Systemcore USB".into(),
                    ip: expected_sc_usb.into(),
                },
                SavedTarget {
                    name: "Systemcore Wi-Fi".into(),
                    ip: "172.30.0.1:5810".into(),
                },
                SavedTarget {
                    name: "roboRIO USB".into(),
                    ip: "172.22.11.2:5810".into(),
                },
            ]
        );
    }

    #[test]
    fn picker_targets_promotes_mru_with_normalized_ports() {
        let mut cfg = Config::with_defaults();
        cfg.saved_targets = vec![
            SavedTarget {
                name: "Sim".into(),
                ip: "127.0.0.1:5810".into(),
            },
            SavedTarget {
                name: "Legacy USB".into(),
                ip: "172.22.11.2".into(),
            },
            SavedTarget {
                name: "Systemcore".into(),
                ip: "robot.local:5810".into(),
            },
            SavedTarget {
                name: "IPv6".into(),
                ip: "::1".into(),
            },
        ];

        // Saved without port, last_target has explicit default port.
        cfg.last_target = Some("172.22.11.2:5810".into());
        assert_eq!(cfg.picker_targets()[0].name, "Legacy USB");

        // Saved with explicit default port, last_target omits port.
        cfg.last_target = Some("robot.local".into());
        assert_eq!(cfg.picker_targets()[0].name, "Systemcore");

        // Bare IPv6 saved target matches bracketed last_target with default port.
        cfg.last_target = Some("[::1]:5810".into());
        assert_eq!(cfg.picker_targets()[0].name, "IPv6");

        // Explicit non-default port does not match :5810 saved target.
        cfg.last_target = Some("172.22.11.2:6810".into());
        assert_eq!(cfg.picker_targets()[0].name, "Sim");
    }
}

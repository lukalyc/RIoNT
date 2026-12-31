//! In-process TUI tests: keystrokes -> App state -> rendered buffer.
//!
//! This is the fast tier of the test pyramid (see README "Testing"):
//! everything the Python E2E harness verifies about *state and behavior*
//! is verified here deterministically in milliseconds, with no subprocess,
//! no network, no sleeps and no ANSI scraping:
//!
//! - keystrokes go straight to `App::handle_key`;
//! - NT updates go straight to `App::apply_values` / `set_connected`;
//! - rendering happens into a `ratatui::backend::TestBackend` buffer;
//! - publish side effects are asserted on the returned
//!   [`UiAction::Client`] command (the exact contract with the NT client
//!   task) instead of round-tripping through a socket.
//!
//! What is deliberately NOT tested here: the real socket, the real NT4
//! wire protocol, ANSI emission and terminal emulation. Those live in the
//! small contract-level E2E harness (`test/harness.py`).
//!
//! Hermeticity: `App::new_test` uses an in-memory default config, and
//! `RIONT_CONFIG` redirects the rare save-path (pin persistence, overlay
//! toggle) to a scratch file so the developer's real config.json is never
//! touched.

use crate::app::{App, Focus, MatrixSource, Mode, UiAction};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{backend::TestBackend, Terminal};
use riont_nt4::ClientCommand;
use riont_store::store::NtValue;

/// Redirect THIS test thread's `Config::path()` to a private scratch dir.
/// Thread-local (see `Config::set_test_path`): parallel test threads never
/// share or race on a config file, and the host's `~/.config/riont` is
/// never touched.
fn hermetic_config() {
    let thread_dir = std::env::temp_dir()
        .join("riont-test-config")
        .join(format!("{:?}", std::thread::current().id()));
    std::fs::create_dir_all(&thread_dir).expect("scratch config dir");
    crate::config::set_test_path(thread_dir.join("config.json"));
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::empty())
}

struct Tui {
    app: App,
    term: Terminal<TestBackend>,
}

impl Tui {
    fn new() -> Self {
        Self::with_size(120, 36)
    }

    fn with_size(cols: u16, rows: u16) -> Self {
        hermetic_config();
        let mut app = App::new_test("127.0.0.1:5814".into());
        app.env_editor_override = Some((None, None));
        let term = Terminal::new(TestBackend::new(cols, rows)).expect("test backend");
        Tui { app, term }
    }

    fn key(&mut self, code: KeyCode) -> UiAction {
        self.app.handle_key(key(code))
    }

    fn type_str(&mut self, s: &str) {
        for c in s.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    /// Search-jump: `/` + query + Enter. Lands the tree cursor on the
    /// first match with its ancestors expanded (the deterministic way to
    /// position the cursor, same as the E2E harness uses).
    fn jump(&mut self, query: &str) {
        self.key(KeyCode::Char('/'));
        self.type_str(query);
        self.key(KeyCode::Enter);
    }

    fn pin_via_search(&mut self, query: &str) {
        self.key(KeyCode::Char('/'));
        self.type_str(query);
        self.key(KeyCode::Char(' '));
        self.key(KeyCode::Esc);
    }

    /// Simulate a connected server streaming values.
    fn connect(&mut self) {
        self.app.set_connected("127.0.0.1:5814".into());
    }

    /// Feed a batch of topic values through the normal update intake.
    fn feed(&mut self, batch: Vec<(&str, NtValue)>) {
        self.feed_owned(
            batch
                .into_iter()
                .map(|(n, v)| (n.to_string(), v))
                .collect::<Vec<_>>(),
        );
    }

    /// Same as [`Self::feed`] with owned names (built-in loops).
    fn feed_owned(&mut self, batch: Vec<(String, NtValue)>) {
        let now = std::time::Instant::now();
        self.app
            .apply_values(batch.into_iter().map(|(n, v)| (n, v, 1_000)).collect(), now);
    }

    fn feed_battery(&mut self) {
        self.feed(vec![
            ("SmartDashboard/Battery Voltage", NtValue::Double(12.6)),
            ("SmartDashboard/kP", NtValue::Double(0.012)),
            ("Swerve/FrontLeft/Velocity", NtValue::Double(3.1)),
        ]);
    }

    /// Render and return the plain-text screen rows (trailing whitespace
    /// trimmed), like the E2E harness sees after ANSI decoding.
    fn render(&mut self) -> Vec<String> {
        let Tui { app, term, .. } = self;
        term.draw(|f| crate::ui::draw(f, app)).expect("test render");
        let buf = term.backend().buffer();
        let w = buf.area.width as usize;
        let mut lines = Vec::with_capacity(buf.area.height as usize);
        for y in 0..buf.area.height as usize {
            let mut line = String::new();
            for x in 0..w {
                let cell = &buf.content[y * w + x];
                line.push_str(cell.symbol());
            }
            lines.push(line.trim_end().to_string());
        }
        lines
    }

    fn text(&mut self) -> String {
        self.render().join("\n")
    }

    fn toast_text(&self) -> String {
        self.app
            .toasts
            .iter()
            .map(|t| format!("{:?}: {}", t.kind, t.msg))
            .collect::<Vec<_>>()
            .join(" | ")
    }
}

fn braille_chars(s: &str) -> usize {
    s.chars()
        .filter(|c| ('\u{2800}'..='\u{28ff}').contains(c))
        .count()
}

// ---------------------------------------------------------------------------
// HUD
// ---------------------------------------------------------------------------

#[test]
fn hud_online_shows_link_runtime_and_cargo_version() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    let l0 = t.render().remove(0);
    assert!(l0.contains("[CONNECTED (127.0.0.1)]"), "{l0}");
    assert!(!l0.contains("DISCONNECTED"), "{l0}");
    assert!(l0.contains("RUNTIME: "), "{l0}");
    // The header carries no robot-code indicator: link state + RUNTIME.
    assert!(!l0.contains("CODE"), "{l0}");
    // Version comes from Cargo.toml at compile time — this test doubles as
    // the version-release check (the E2E harness asserts the same thing).
    assert!(
        l0.contains(&format!("RIONT v{}", env!("CARGO_PKG_VERSION"))),
        "{l0}"
    );
}

#[test]
fn runtime_restarts_from_zero_on_reconnect() {
    let mut t = Tui::new();
    t.connect();
    // Age the session past an hour: the HUD must show it.
    t.app.connected_since = Some(std::time::Instant::now() - std::time::Duration::from_secs(3661));
    let l0 = t.render().remove(0);
    assert!(l0.contains("RUNTIME: 01:01:01"), "{l0}");

    // Disconnect freezes the counter at the reached value...
    t.app.set_disconnected();
    let l0 = t.render().remove(0);
    assert!(l0.contains("RUNTIME: 01:01:01"), "{l0}");

    // ...and reconnect restarts it from zero, not from the frozen value.
    t.connect();
    let l0 = t.render().remove(0);
    assert!(l0.contains("RUNTIME: 00:00:00"), "{l0}");
}

#[test]
fn runtime_is_blank_before_the_first_connection() {
    let mut t = Tui::new();
    let l0 = t.render().remove(0);
    assert!(l0.contains("RUNTIME: --:--:--"), "{l0}");
}

/// A retry loop reports the offline state on every attempt: freezing RUNTIME
/// must be idempotent, or the counter walks forward while the link is down
/// (and the HUD then shows a session longer than it ever lasted).
#[test]
fn runtime_freeze_is_idempotent_across_retry_attempts() {
    let mut t = Tui::new();
    t.connect();
    t.app.connected_since = Some(std::time::Instant::now() - std::time::Duration::from_secs(90));
    let toasts_before = t.app.toasts.len();
    t.app.set_disconnected();
    // A dropped link is not an error: RIONT retries on its own, so the
    // state change must stay silent (the HUD keyword is the whole signal).
    assert_eq!(t.app.toasts.len(), toasts_before, "a drop must not toast");
    let frozen = t.app.runtime_at_disconnect;
    assert!(frozen.is_some(), "freeze must latch on the first drop");

    // A later attempt finds the session still "aging"; the frozen value
    // must not move with it.
    t.app.connected_since = Some(std::time::Instant::now() - std::time::Duration::from_secs(120));
    t.app.set_disconnected();
    assert_eq!(t.app.runtime_at_disconnect, frozen);
    let l0 = t.render().remove(0);
    assert!(l0.contains("RUNTIME: 00:01:30"), "{l0}");
}

/// Offline, the HUD carries the animated keyword and the address, nothing
/// else: no attempt count and no reason text (`(attempt 3 — timed out)` was
/// unreadable at HUD scale).
#[test]
fn hud_offline_animates_the_keyword_without_count_or_reason() {
    let mut t = Tui::new();
    t.app.set_disconnected();
    let l0 = t.render().remove(0);
    let tail = l0
        .find("DISCONNECTED")
        .map(|i| &l0[i + "DISCONNECTED".len()..])
        .unwrap_or_else(|| panic!("no DISCONNECTED keyword: {l0}"));
    // 0..=3 dots — the phase comes from the wall clock, so the exact count
    // is not assertable here (the pure label test covers the cycle).
    let dots = tail.chars().take_while(|c| *c == '.').count();
    assert!(dots <= 3, "{l0}");
    assert!(l0.contains("127.0.0.1"), "{l0}");
    assert!(!l0.contains("attempt"), "{l0}");
    assert!(!l0.contains("timed out"), "{l0}");
}

/// Boot is already an attempt in flight: the header must render through the
/// animated label from the very first frame, not sit frozen until a retry
/// has failed. The three characters after the keyword are the dot field —
/// dots or its padding, never the address — so this pins the render path to
/// `offline_label` (the 0→3 cycle itself is covered by its unit test).
#[test]
fn hud_animates_from_the_very_first_attempt() {
    let mut t = Tui::new();
    let l0 = t.render().remove(0);
    let at = l0.find("DISCONNECTED").expect("keyword") + "DISCONNECTED".len();
    let field: String = l0[at..].chars().take(3).collect();
    assert!(field.chars().all(|c| c == '.' || c == ' '), "{l0}");
}

#[test]
fn hud_while_offline_names_the_target_it_is_trying() {
    // Field report: after a crash RIONT retried a stale target and the
    // operator could not tell WHICH one — "thought it was connected to
    // the simulation". The HUD must name the target whenever offline.
    let mut t = Tui::new();
    t.app.set_disconnected();
    let l0 = t.render().remove(0);
    assert!(l0.contains("127.0.0.1"), "{l0}");
}

#[test]
fn hud_wraps_version_in_dimmed_brackets_aligned_with_tree_border() {
    let mut t = Tui::new();
    let lines = t.render();
    let version = format!("RIONT v{}", env!("CARGO_PKG_VERSION"));
    let expected_prefix = format!("[{version}]  [");
    assert!(
        lines[0].starts_with(&expected_prefix),
        "HUD row 0 must start with bracketed version at col 0: {}",
        lines[0]
    );
    assert!(
        lines[1].starts_with('┌'),
        "tree top-left border must sit at col 0 under '[': {}",
        lines[1]
    );

    let buf = t.term.backend().buffer();
    let close_x = 1 + version.chars().count();
    let next_open_x = close_x + 3;
    let open_cell = &buf.content[0];
    let close_cell = &buf.content[close_x];
    let next_open_cell = &buf.content[next_open_x];
    assert_eq!(open_cell.symbol(), "[");
    assert_eq!(close_cell.symbol(), "]");
    assert_eq!(next_open_cell.symbol(), "[");
    assert_eq!(open_cell.fg, close_cell.fg);
    assert_eq!(open_cell.fg, next_open_cell.fg);
}

// ---------------------------------------------------------------------------
// Topic tree
// ---------------------------------------------------------------------------

#[test]
fn tree_starts_collapsed_and_search_expands_ancestors() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    let text = t.text();
    assert!(text.contains("[+] SmartDashboard"), "{text}");
    assert!(!text.contains("Battery Voltage"), "{text}");

    t.jump("batt");
    let text = t.text();
    assert!(text.contains("[-] SmartDashboard"), "{text}");
    assert!(text.contains("Battery Voltage"), "{text}");
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, crate::app::Focus::Tree);
}

#[test]
fn tree_row_shows_value_type_and_rate_inline() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("batt");
    let lines = t.render();
    let row = lines
        .iter()
        .find(|l| l.contains("Battery Voltage"))
        .expect("expanded tree row")
        .clone();
    assert!(row.contains("double"), "{row}");
    assert!(row.contains("12.6"), "{row}");
    assert!(row.contains("Hz"), "{row}");
}

#[test]
fn j_and_g_move_the_tree_cursor() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("batt");
    let before = t.app.tree_cursor;
    t.key(KeyCode::Char('j'));
    assert!(t.app.tree_cursor > before, "j must move down");
    t.key(KeyCode::Char('g'));
    assert_eq!(t.app.tree_cursor, 0, "g must jump to top");
}

#[test]
fn h_folds_the_cursor_topic_back_into_its_dir() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("batt");
    t.key(KeyCode::Char('h'));
    let text = t.text();
    assert!(text.contains("[+] SmartDashboard"), "{text}");
    assert!(!text.contains("[-] SmartDashboard"), "{text}");
}

// ---------------------------------------------------------------------------
// Pinning / watchlist
// ---------------------------------------------------------------------------

#[test]
fn space_pins_topic_card_and_marks_the_tree() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("batt");
    let action = t.key(KeyCode::Char(' '));
    assert_eq!(action, UiAction::None);
    assert!(t.app.is_pinned("SmartDashboard/Battery Voltage"));
    let text = t.text();
    assert!(text.contains("WATCHLIST (1)"), "{text}");
    assert!(text.contains("SmartDashboard/Battery Voltage"), "{text}");
    // Success toast names the pinned path.
    let toasts = t.toast_text();
    assert!(
        toasts.contains("Success") && toasts.contains("pinned"),
        "{toasts}"
    );
}

#[test]
fn x_removes_the_active_card() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("batt");
    t.key(KeyCode::Char(' '));
    t.key(KeyCode::Tab); // focus watchlist
    assert_eq!(t.app.focus, crate::app::Focus::Watchlist);
    t.key(KeyCode::Char('x'));
    assert!(!t.app.is_pinned("SmartDashboard/Battery Voltage"));
    assert!(t.text().contains("WATCHLIST (0)"));
}

#[test]
fn palette_clear_empties_the_watchlist() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.pin_via_search("batt");
    t.key(KeyCode::Char(':'));
    t.type_str("clear");
    t.key(KeyCode::Enter);
    assert!(t.app.watchlist.is_empty(), "{:?}", t.app.watchlist);
}

#[test]
fn watchlist_save_persists_to_riont_config_not_the_user_file() {
    // Hermeticity regression: the pin path persists the watchlist. It must
    // land in the RIONT_CONFIG scratch file, never the real config.json.
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.pin_via_search("batt");
    assert!(
        t.app.is_pinned("SmartDashboard/Battery Voltage"),
        "pin must succeed before persistence is checked"
    );
    let path = crate::config::Config::path();
    assert!(path.starts_with(std::env::temp_dir()), "{path:?}");
    let txt = std::fs::read_to_string(&path).expect("config written");
    assert!(txt.contains("Battery Voltage"), "{txt}");
}

// ---------------------------------------------------------------------------
// Edit + publish (the NT write contract)
// ---------------------------------------------------------------------------

#[test]
fn edit_publish_returns_client_command_with_parsed_value() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    t.type_str("0.05");
    let action = t.key(KeyCode::Enter);
    match action {
        UiAction::Client(ClientCommand::Publish { topic, value, .. }) => {
            assert_eq!(topic, "SmartDashboard/kP");
            assert_eq!(value, NtValue::Double(0.05));
        }
        other => panic!("expected Publish command, got {other:?}"),
    }
    let toasts = t.toast_text();
    assert!(toasts.contains("published"), "{toasts}");
    assert!(toasts.contains("SmartDashboard/kP"), "{toasts}");
}

// Edit confirmation: local echo + engine read-back verification (the
// server does NOT echo a client's own publish back, so the display must
// update locally, and the engine verifies the write with a read-back over
// a second connection; the app only reacts to its verdict).

#[test]
fn edit_applies_local_echo() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    let action = t.key(KeyCode::Enter);
    assert!(matches!(
        action,
        UiAction::Client(ClientCommand::Publish { .. })
    ));
    // The tree and inspector read the store: it must already hold the
    // edited value, not the pre-edit one.
    assert_eq!(
        t.app.store.topics["SmartDashboard/kP"].current,
        Some(NtValue::Double(0.05))
    );
}

#[test]
fn edit_readback_confirmed_silently() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Enter);
    // The engine read the topic back and the server holds the written
    // value: no extra toast.
    t.app.on_publish_verified(
        "SmartDashboard/kP",
        &NtValue::Double(0.05),
        &Some(NtValue::Double(0.05)),
    );
    let toasts = t.toast_text();
    assert!(!toasts.contains("not confirmed"), "{toasts}");
}

#[test]
fn edit_overridden_by_robot_warns() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Enter);
    // Read-back returned a DIFFERENT value: the robot overrode the write.
    t.app.on_publish_verified(
        "SmartDashboard/kP",
        &NtValue::Double(0.05),
        &Some(NtValue::Double(0.42)),
    );
    let toasts = t.toast_text();
    assert!(toasts.contains("not confirmed"), "{toasts}");
    assert!(toasts.contains("0.4200"), "{toasts}");
}

#[test]
fn edit_without_readback_warns() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Enter);
    // No value could be read back within the window.
    t.app
        .on_publish_verified("SmartDashboard/kP", &NtValue::Double(0.05), &None);
    let toasts = t.toast_text();
    assert!(toasts.contains("not confirmed"), "{toasts}");
}

#[test]
fn edit_fuzzy_readback_still_confirms() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Enter);
    // A server rounding the value through f32 must not count as failure.
    t.app.on_publish_verified(
        "SmartDashboard/kP",
        &NtValue::Double(0.05),
        &Some(NtValue::Double(0.05_f32 as f64)),
    );
    let toasts = t.toast_text();
    assert!(!toasts.contains("not confirmed"), "{toasts}");
}

#[test]
fn edit_publish_while_offline_queues_honestly() {
    let mut t = Tui::new();
    t.feed_battery(); // no set_connected: offline
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    let action = t.key(KeyCode::Enter);
    // The command is still emitted (the client re-queues it), but the toast
    // must say QUEUED, not "published" — a pit crew acts on that word.
    assert!(matches!(
        action,
        UiAction::Client(ClientCommand::Publish { .. })
    ));
    let toasts = t.toast_text();
    assert!(toasts.contains("queued"), "{toasts}");
    assert!(!toasts.contains("published"), "{toasts}");
}

#[test]
fn edit_invalid_input_keeps_editor_open_and_publishes_nothing() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("abc");
    let action = t.key(KeyCode::Enter);
    assert_eq!(action, UiAction::None);
    assert_eq!(
        t.app.mode,
        Mode::Edit,
        "invalid input keeps the editor open"
    );
    assert!(t.app.edit_error.is_some());
}

#[test]
fn esc_cancels_the_editor_without_publishing() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.edit_topic.is_none());
}

#[test]
fn edit_rejects_non_writable_topic_types() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "Swerve/Wheel Faults",
        NtValue::BooleanArray(vec![false, false, false, true]),
    )]);
    t.jump("faults");
    t.key(KeyCode::Char('e'));
    assert_eq!(
        t.app.mode,
        Mode::Normal,
        "boolean[] must not open the editor"
    );
    let toasts = t.toast_text();
    assert!(
        toasts.contains("Error") && toasts.contains("not editable"),
        "{toasts}"
    );
}

// ---------------------------------------------------------------------------
// Inspector dock: undecoded struct topics (schema + hex view)
// ---------------------------------------------------------------------------

/// Simulate TopicMeta intake for an undecoded struct topic: the wire type
/// is binary (`struct:*` type_str) with an advertised structSchema.
fn feed_struct_topic(t: &mut Tui, name: &str, schema: Option<&str>, bytes: Vec<u8>) {
    t.connect();
    let topic = t.app.store.ensure(name);
    topic.type_str = Some("struct:SwerveModuleState".into());
    topic.struct_schema = schema.map(|s| s.to_string());
    t.feed_owned(vec![(name.to_string(), NtValue::Raw(bytes))]);
    t.jump("SwerveModuleState");
}

#[test]
fn inspector_dock_title_reads_inspect() {
    let mut t = Tui::new();
    let text = t.text();
    assert!(text.contains(" INSPECT "), "{text}");
    assert!(!text.contains(" INSPECTOR "), "{text}");
}

#[test]
fn inspector_undecoded_struct_shows_schema_leaves_and_hex() {
    let mut t = Tui::new();
    feed_struct_topic(
        &mut t,
        "Swerve/FrontLeft/SwerveModuleState",
        Some(
            "SwerveModuleState{angle:Rotation2d{radians:double}, \
              speedMetersPerSecond:double}",
        ),
        vec![
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
            0xff, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
        ],
    );
    let text = t.text();
    // The dock must show parsed schema leaves (flattened, ordered) ...
    assert!(text.contains("radians"), "{text}");
    assert!(text.contains("speedMetersPerSecond"), "{text}");
    // ... the <N bytes> value line ...
    assert!(text.contains("<24 bytes>"), "{text}");
    // ... and the hex view: offset column + the raw byte pairs.
    assert!(text.contains("0000 11 22 33 44 55 66 77 88"), "{text}");
    assert!(text.contains("0008 99 aa bb cc dd ee ff 01"), "{text}");
}

#[test]
fn inspector_undecoded_struct_without_schema_still_shows_hex() {
    let mut t = Tui::new();
    feed_struct_topic(
        &mut t,
        "Swerve/FrontLeft/SwerveModuleState",
        None,
        vec![0xde, 0xad, 0xbe, 0xef],
    );
    let text = t.text();
    assert!(text.contains("0000 de ad be ef"), "{text}");
    assert!(!text.contains("Schema:"), "{text}");
}

#[test]
fn inspector_malformed_schema_degrades_to_raw_string() {
    let mut t = Tui::new();
    feed_struct_topic(
        &mut t,
        "Swerve/FrontLeft/SwerveModuleState",
        Some("SwerveModuleState{angle:Rotation2d"),
        vec![0x01],
    );
    let text = t.text();
    // Raw schema string, no leaf lines, and the hex view still present.
    // (The line is left-ellipsized to the dock width: assert on the tail.)
    assert!(text.contains("angle:Rotation2d"), "{text}");
    assert!(!text.contains("radians"), "{text}");
    assert!(text.contains("0000 01"), "{text}");
}

#[test]
fn inspector_decoded_struct_keeps_plain_value_no_hex() {
    let mut t = Tui::new();
    t.connect();
    // struct:Pose2d decodes on intake (see pose::decode_pose2d) — the
    // dock must keep the plain pose display, no schema/hex section.
    let topic = t.app.store.ensure("odometry/pose");
    topic.type_str = Some("struct:Pose2d".into());
    topic.struct_schema =
        Some("Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}".into());
    let mut b = Vec::new();
    b.extend_from_slice(&1.5f64.to_le_bytes());
    b.extend_from_slice(&(-2.5f64).to_le_bytes());
    b.extend_from_slice(&0.0f64.to_le_bytes());
    t.feed_owned(vec![("odometry/pose".to_string(), NtValue::Raw(b))]);
    t.jump("odometry/pose");
    let text = t.text();
    assert!(text.contains("(1.50 m, -2.50 m"), "{text}");
    assert!(!text.contains("0000 "), "{text}");
}

// ---------------------------------------------------------------------------
// Command palette
// ---------------------------------------------------------------------------

#[test]
fn palette_enter_runs_the_highlighted_entry() {
    let mut t = Tui::new();
    t.connect();
    t.key(KeyCode::Char(':'));
    assert_eq!(t.app.mode, Mode::Palette);
    t.key(KeyCode::Down); // cursor onto entry 1
    t.key(KeyCode::Enter);
    // Entry 1 is Settings: View Settings (read-only overlay).
    assert_eq!(t.app.mode, Mode::SettingsView);
}

#[test]
fn quit_key_returns_quit_action() {
    let mut t = Tui::new();
    t.connect();
    assert_eq!(t.key(KeyCode::Char('q')), UiAction::Quit);
}

// ---------------------------------------------------------------------------
// Connection picker
// ---------------------------------------------------------------------------

#[test]
fn picker_typed_target_retargets() {
    let mut t = Tui::new();
    t.connect();
    t.key(KeyCode::Char('c'));
    assert_eq!(t.app.mode, Mode::Connect);
    // Digits are ordinary input here — the whole point of the picker.
    t.type_str("127.0.0.1:5999");
    let action = t.key(KeyCode::Enter);
    match action {
        UiAction::Client(ClientCommand::Retarget(target)) => {
            assert_eq!(target, "127.0.0.1:5999");
        }
        other => panic!("expected Retarget, got {other:?}"),
    }
    assert!(
        t.app.store.topics.is_empty(),
        "retarget clears the old robot's topics"
    );
}

// ---------------------------------------------------------------------------
// Field cards (pose classification is exhaustively unit-tested in pose.rs;
// here we pin the render + sticky contract end to end)
// ---------------------------------------------------------------------------

#[test]
fn botpose_renders_a_field_card_that_survives_empty_estimates() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "SmartDashboard/botpose_wpiblue",
        NtValue::DoubleArray(vec![2.0, 4.1, 0.0, 0.0, 0.0, 90.0]),
    )]);
    t.pin_via_search("botpose");
    let text = t.text();
    assert!(text.contains("botpose_wpiblue"), "{text}");
    assert!(
        braille_chars(&text) > 20,
        "field card must draw a braille field, got {} braille chars",
        braille_chars(&text)
    );
    // Camera loses its estimate: empty array. The card must STAY a field
    // card (sticky pose) instead of flickering back to a value card.
    t.feed(vec![(
        "SmartDashboard/botpose_wpiblue",
        NtValue::DoubleArray(vec![]),
    )]);
    assert!(t.app.is_field_card("SmartDashboard/botpose_wpiblue"));
}

#[test]
fn lookalike_pose_topic_stays_a_value_card() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "SmartDashboard/targetpose",
        NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 45.0]),
    )]);
    t.pin_via_search("targetpose");
    let text = t.text();
    assert!(text.contains("targetpose"), "{text}");
    assert_eq!(braille_chars(&text), 0, "lookalike must not draw a field");
    assert!(!t.app.is_field_card("SmartDashboard/targetpose"));
}

#[test]
fn overlay_members_collapse_into_one_watchlist_cell() {
    let mut t = Tui::new();
    t.connect();
    t.app.watchlist = vec![
        MatrixSource::Topic("SmartDashboard/botpose_wpiblue".into()),
        MatrixSource::Topic("SmartDashboard/targetpose".into()),
    ];
    t.feed(vec![
        (
            "SmartDashboard/botpose_wpiblue",
            NtValue::DoubleArray(vec![2.0, 4.1, 0.0, 0.0, 0.0, 90.0]),
        ),
        (
            "SmartDashboard/targetpose",
            NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 45.0]),
        ),
    ]);
    // BOTH topics opt in to the overlay group — the group renders as ONE
    // composite card (first member owns the cell), matching the `o` key
    // flow exercised end-to-end in test/harness.py (T26l).
    for topic in [
        "SmartDashboard/botpose_wpiblue",
        "SmartDashboard/targetpose",
    ] {
        t.app.config.field.overlay_topics.push(topic.into());
    }
    t.app
        .config
        .field
        .force_pose_topics
        .push("SmartDashboard/targetpose".into());
    let cells = t.app.watchlist_cells();
    assert_eq!(
        cells.len(),
        1,
        "overlay group renders as ONE composite card"
    );
    assert_eq!(cells[0], "SmartDashboard/botpose_wpiblue");
}

fn feed_pose2d(t: &mut Tui, name: &str, x: f64, y: f64, radians: f64) {
    let topic = t.app.store.ensure(name);
    topic.type_str = Some("struct:Pose2d".into());
    topic.struct_schema =
        Some("Pose2d{Translation2d{x:double, y:double}, Rotation2d{radians:double}}".into());
    let mut b = Vec::with_capacity(24);
    b.extend_from_slice(&x.to_le_bytes());
    b.extend_from_slice(&y.to_le_bytes());
    b.extend_from_slice(&radians.to_le_bytes());
    t.feed_owned(vec![(name.to_string(), NtValue::Raw(b))]);
}

#[test]
fn v_collapses_pose2d_field_card_to_numeric_card_and_expands_back() {
    let mut t = Tui::new();
    t.connect();
    feed_pose2d(&mut t, "Drive/Pose2d", 2.0, 4.1, 0.0);
    t.pin_via_search("Drive/Pose2d");
    assert!(braille_chars(&t.text()) > 20, "starts as field card");

    // Focus the lone field card: hint shows `v card`.
    t.key(KeyCode::Tab);
    let hint_before = t.render().pop().expect("status row");
    assert!(hint_before.contains("v card"), "{hint_before}");

    // Collapse with `v`: renders compact numeric card with Pose2d numbers, no braille or toast.
    t.app.toasts.clear();
    t.key(KeyCode::Char('v'));
    assert!(
        t.app.toasts.is_empty(),
        "toggling pose card must not emit a toast: {}",
        t.toast_text()
    );
    let text = t.text();
    assert_eq!(
        braille_chars(&text),
        0,
        "collapsed card has no braille:\n{text}"
    );
    assert!(text.contains("WATCHLIST (1)"), "{text}");
    assert!(text.contains("(2.00 m, 4.10 m, 0.0\u{00b0})"), "{text}");
    assert!(
        t.app
            .config
            .field
            .disable_pose_topics
            .contains(&"Drive/Pose2d".to_string()),
        "opt-out persisted in config"
    );
    let hint_after = t.render().pop().expect("status row");
    assert!(hint_after.contains("v field"), "{hint_after}");
    assert!(!hint_after.contains("v card"), "{hint_after}");

    // Press `v` again: expands back to braille field card silently and clears opt-out.
    t.app.toasts.clear();
    t.key(KeyCode::Char('v'));
    assert!(
        t.app.toasts.is_empty(),
        "expanding pose card must not emit a toast: {}",
        t.toast_text()
    );
    let restored = t.text();
    assert!(
        braille_chars(&restored) > 20,
        "restored field card:\n{restored}"
    );
    assert!(t.app.config.field.disable_pose_topics.is_empty());
}

#[test]
fn palette_toggle_pose_view_collapses_auto_detected_pose_topic() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "SmartDashboard/botpose_wpiblue",
        NtValue::DoubleArray(vec![2.0, 4.1, 0.0, 0.0, 0.0, 90.0]),
    )]);
    t.pin_via_search("botpose");
    t.key(KeyCode::Tab);
    assert!(t.app.is_field_card("SmartDashboard/botpose_wpiblue"));

    let toggle_via_palette = |t: &mut Tui| {
        t.key(KeyCode::Char(':'));
        t.type_str("toggle pose");
        t.key(KeyCode::Enter);
    };

    toggle_via_palette(&mut t);
    assert!(!t.app.is_field_card("SmartDashboard/botpose_wpiblue"));
    assert_eq!(braille_chars(&t.text()), 0);

    toggle_via_palette(&mut t);
    assert!(t.app.is_field_card("SmartDashboard/botpose_wpiblue"));
    assert!(braille_chars(&t.text()) > 20);
}

#[test]
fn v_in_enlarged_field_view_collapses_to_numeric_card() {
    let mut t = Tui::new();
    t.connect();
    feed_pose2d(&mut t, "Drive/Pose2d", 1.25, 3.5, 0.0);
    t.pin_via_search("Drive/Pose2d");
    t.key(KeyCode::Tab);
    t.key(KeyCode::Char('f'));
    assert_eq!(t.app.mode, Mode::FieldView);
    assert!(t.text().contains("v card  f/Esc close"));

    t.key(KeyCode::Char('v'));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, crate::app::Focus::Watchlist);
    assert!(t.app.field_view.is_none());
    let text = t.text();
    assert_eq!(braille_chars(&text), 0, "{text}");
    assert!(text.contains("(1.25 m, 3.50 m, 0.0\u{00b0})"), "{text}");
}

#[test]
fn v_on_overlay_composite_collapses_all_members_and_restores_on_reexpand() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "SmartDashboard/botpose_wpiblue",
        NtValue::DoubleArray(vec![2.0, 4.1, 0.0, 0.0, 0.0, 90.0]),
    )]);
    feed_pose2d(&mut t, "Drive/Pose2d", 2.1, 4.0, 0.0);
    t.app.watchlist = vec![
        MatrixSource::Topic("SmartDashboard/botpose_wpiblue".into()),
        MatrixSource::Topic("Drive/Pose2d".into()),
    ];
    t.app.config.field.overlay_topics = vec![
        "SmartDashboard/botpose_wpiblue".into(),
        "Drive/Pose2d".into(),
    ];
    assert_eq!(t.app.watchlist_cells().len(), 1);
    assert!(braille_chars(&t.text()) > 20);

    // Collapsing the composite turns both members into compact numeric cards.
    t.key(KeyCode::Tab);
    t.key(KeyCode::Char('v'));
    assert_eq!(t.app.watchlist_cells().len(), 2);
    assert_eq!(braille_chars(&t.text()), 0);

    // Re-enabling both members restores the merged overlay card.
    t.key(KeyCode::Char('v'));
    t.key(KeyCode::Char('j'));
    t.key(KeyCode::Char('v'));
    assert_eq!(t.app.watchlist_cells().len(), 1);
    assert!(braille_chars(&t.text()) > 20);
}

#[test]
fn v_on_non_pose_scalar_card_stays_normal_card() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.pin_via_search("batt");
    assert_eq!(
        t.app.watchlist_cells(),
        vec!["SmartDashboard/Battery Voltage"]
    );
    t.key(KeyCode::Tab);
    t.app.toasts.clear();
    let hint = t.render().pop().expect("status row");
    assert!(
        !hint.contains("v card") && !hint.contains("v field"),
        "{hint}"
    );

    t.key(KeyCode::Char('v'));
    assert!(!t.app.is_field_card("SmartDashboard/Battery Voltage"));
    assert!(t
        .app
        .toasts
        .iter()
        .any(|m| m.msg.contains("not a pose topic")));
}

// ---------------------------------------------------------------------------
// Presets (config-resident; the legacy .nt-views.json path is E2E-only)
// ---------------------------------------------------------------------------

#[test]
fn preset_digit_loads_watchlist_from_config_presets() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.app
        .config
        .presets
        .insert("Test".into(), vec!["SmartDashboard/kP".into()]);
    t.key(KeyCode::Char('1'));
    assert!(t
        .app
        .watchlist
        .contains(&MatrixSource::Topic("SmartDashboard/kP".into())));
    assert!(
        t.app.focus == crate::app::Focus::Watchlist,
        "preset focuses the watchlist"
    );
}

// ---------------------------------------------------------------------------
// Robot glyph (field-card robot marker)
// ---------------------------------------------------------------------------

/// The size ladder, frozen: rect+arrow while the footprint spans >= 8
/// braille dots, rect+tick down to 3.5, chevron below (operator's pick —
/// see `robot_style_for`).
#[test]
fn robot_style_ladder() {
    use crate::ui::robot_style_for;
    // dots = robot_length_m * dots-per-meter.
    assert_eq!(robot_style_for(10.0), "A");
    assert_eq!(robot_style_for(8.0), "A");
    assert_eq!(robot_style_for(7.9), "B");
    assert_eq!(robot_style_for(5.2), "B"); // their small-card screenshot
    assert_eq!(robot_style_for(3.5), "B");
    assert_eq!(robot_style_for(3.4), "E");
    assert_eq!(robot_style_for(2.7), "E"); // dpm 3.0 × 0.9 m robot
}

/// Render one robot glyph alone on a blank canvas; returns the trimmed
/// text rows (the actual braille the canvas emits).
fn render_glyph(style: &str, dpm: f64) -> Vec<String> {
    use ratatui::{style::Color, symbols::Marker, widgets::canvas::Canvas};
    let (cols, rows) = (12usize, 5usize);
    let mut term = Terminal::new(TestBackend::new(cols as u16, rows as u16)).expect("backend");
    term.draw(|f| {
        let w = f.area().width as f64;
        let h = f.area().height as f64;
        let canvas = Canvas::default()
            .x_bounds([0.0, w * 2.0 / dpm])
            .y_bounds([0.0, h * 4.0 / dpm])
            .marker(Marker::Braille)
            .paint(|ctx| {
                crate::ui::draw_robot_style(
                    ctx,
                    (w * 2.0 / 2.0 / dpm, h * 4.0 / 2.0 / dpm),
                    30f64.to_radians(),
                    Color::Cyan,
                    0.9,
                    0.9,
                    style,
                );
            });
        f.render_widget(canvas, f.area());
    })
    .expect("draw");
    let buf = term.backend().buffer();
    (0..rows)
        .map(|y| {
            (0..cols)
                .map(|x| buf.content[y * cols + x].symbol().to_string())
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// Snapshot of the surviving glyphs at the sizes from the design review
/// (heading 30°, 0.9 × 0.9 m robot). If one of these breaks, the glyph
/// changed — re-review it visually before updating the strings.
/// The field-card pane text (everything from the watchlist border right).
fn pane(t: &mut Tui) -> String {
    t.text()
        .lines()
        .map(|l| l.chars().skip(43).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn robot_glyph_snapshots() {
    // Print the actual glyphs once if the snapshot drifts:
    // cargo test robot_glyph_snapshots -- --nocapture
    for (style, dpm) in [("A", 9.0), ("B", 5.2), ("E", 3.0)] {
        println!("{style} @ {dpm}: {:?}", render_glyph(style, dpm));
    }
    // B — rect + center->front tick, at the small-card resolution.
    assert_eq!(render_glyph("B", 5.2), vec!["⣀⡄", "⢫⠐⣚⠄", "⠉"]);
    // E — chevron, at the extra-small resolution.
    assert_eq!(render_glyph("E", 3.0), vec!["⠐⡺⠁"]);
    // A — rect + arrow (head folding back INSIDE the frame), normal card.
    assert_eq!(render_glyph("A", 9.0), vec!["⢀⡠⠒⠵⡀", "⠱⡀⠐⠉⣛⠄", "⠘⠔⠊"]);
}

// ---------------------------------------------------------------------------
// Field-card alliance mirror + swerve vectors + struct decoding expansion
// ---------------------------------------------------------------------------

/// Braille-only content of the rendered screen (the field canvas): colors
/// and chrome ignored, so renders compare as glyph geometry.
fn braille_screen(t: &mut Tui) -> Vec<String> {
    t.render()
        .into_iter()
        .map(|l| {
            l.chars()
                .filter(|c| ('\u{2800}'..='\u{28ff}').contains(c))
                .collect::<String>()
        })
        .filter(|l| !l.is_empty())
        .collect()
}

/// Feed a Limelight-style botpose (x, y, yaw_deg) at the given topic.
fn feed_botpose(t: &mut Tui, name: &str, x: f64, y: f64, yaw_deg: f64) {
    t.feed(vec![(
        name,
        NtValue::DoubleArray(vec![x, y, 0.0, 0.0, 0.0, yaw_deg]),
    )]);
}

/// Feed raw struct bytes for `name`, tagging the topic with `type_str`
/// first so the store's struct decode dispatch picks it up (in prod the
/// announce metadata carries it; here the wire path is simulated).
fn feed_raw_struct(t: &mut Tui, name: &str, type_str: &str, bytes: Vec<u8>) {
    t.app.store.ensure(name).type_str = Some(type_str.into());
    t.feed(vec![(name, NtValue::Raw(bytes))]);
}

fn swerve_payload(states: &[(f64, f64)]) -> Vec<u8> {
    let mut b = Vec::new();
    for (a, s) in states {
        b.extend_from_slice(&a.to_le_bytes());
        b.extend_from_slice(&s.to_le_bytes());
    }
    b
}

/// WPILib `struct:SwerveModuleState[]` wire order: `(speed_mps, angle_rad)`.
fn swerve_array_payload(states: &[(f64, f64)]) -> Vec<u8> {
    let mut b = Vec::new();
    for (speed, angle) in states {
        b.extend_from_slice(&speed.to_le_bytes());
        b.extend_from_slice(&angle.to_le_bytes());
    }
    b
}

fn pose3d_payload(x: f64, y: f64, z: f64, qw: f64, qx: f64, qy: f64, qz: f64) -> Vec<u8> {
    let mut b = Vec::with_capacity(56);
    for v in [x, y, z, qw, qx, qy, qz] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

fn pose2d_array_payload(poses: &[(f64, f64, f64)]) -> Vec<u8> {
    let mut b = Vec::with_capacity(poses.len() * 24);
    for &(x, y, radians) in poses {
        b.extend_from_slice(&x.to_le_bytes());
        b.extend_from_slice(&y.to_le_bytes());
        b.extend_from_slice(&radians.to_le_bytes());
    }
    b
}

/// Verify all four WPILib cardinal headings render the forward tick in the
/// expected direction: 0° = East (right), 90° = North (up), 180° = West
/// (left), -90° = South (down).
#[test]
fn robot_heading_matches_wpilib_cardinal_directions() {
    use ratatui::{style::Color, symbols::Marker, widgets::canvas::Canvas};

    // Braille dot bit layout within a 2×4 terminal cell (dx in 0..2, dy in 0..4,
    // top-to-bottom y).
    const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

    let tick_dots = |deg: f64| -> Vec<(f64, f64)> {
        let (cols, rows) = (20u16, 10u16);
        let dpm = 6.0;
        let cx_dot = (cols as i32 * 2) / 2;
        let cy_dot = (rows as i32 * 4) / 2;
        let mut term = Terminal::new(TestBackend::new(cols, rows)).expect("backend");
        term.draw(|f| {
            let canvas = Canvas::default()
                .x_bounds([0.0, cols as f64 * 2.0 / dpm])
                .y_bounds([0.0, rows as f64 * 4.0 / dpm])
                .marker(Marker::Braille)
                .paint(|ctx| {
                    crate::ui::draw_robot_style(
                        ctx,
                        (
                            cx_dot as f64 / dpm,
                            (rows as f64 * 4.0 - cy_dot as f64) / dpm,
                        ),
                        deg.to_radians(),
                        Color::Cyan,
                        2.0,
                        2.0,
                        "B",
                    );
                });
            f.render_widget(canvas, f.area());
        })
        .expect("draw");
        let buf = term.backend().buffer();
        let mut all_dots: Vec<(i32, i32)> = Vec::new();
        for y in 0..rows as usize {
            for x in 0..cols as usize {
                let ch = buf.content[y * cols as usize + x].symbol().chars().next();
                if let Some(c) = ch {
                    let mask = (c as u32).saturating_sub(0x2800) as u8;
                    for (by, row_bits) in BITS.iter().enumerate() {
                        for (bx, &bit) in row_bits.iter().enumerate() {
                            if mask & bit != 0 {
                                all_dots.push((x as i32 * 2 + bx as i32, y as i32 * 4 + by as i32));
                            }
                        }
                    }
                }
            }
        }
        let min_x = all_dots.iter().map(|d| d.0).min().unwrap();
        let max_x = all_dots.iter().map(|d| d.0).max().unwrap();
        let min_y = all_dots.iter().map(|d| d.1).min().unwrap();
        let max_y = all_dots.iter().map(|d| d.1).max().unwrap();
        let cx = (min_x + max_x) as f64 / 2.0;
        let cy = (min_y + max_y) as f64 / 2.0;
        // Keep strictly interior dots (>= 2 dots inside the outer square) so
        // only the center-to-front tick contributes.
        all_dots
            .into_iter()
            .filter(|&(px, py)| {
                px >= min_x + 2 && px <= max_x - 2 && py >= min_y + 2 && py <= max_y - 2
            })
            .map(|(px, py)| (px as f64 - cx, py as f64 - cy))
            .collect()
    };

    let summarize = |dots: &[(f64, f64)]| {
        assert!(!dots.is_empty());
        let n = dots.len() as f64;
        let mean_x = dots.iter().map(|d| d.0).sum::<f64>() / n;
        let mean_y = dots.iter().map(|d| d.1).sum::<f64>() / n;
        let min_x = dots.iter().map(|d| d.0).fold(f64::INFINITY, f64::min);
        let max_x = dots.iter().map(|d| d.0).fold(f64::NEG_INFINITY, f64::max);
        let min_y = dots.iter().map(|d| d.1).fold(f64::INFINITY, f64::min);
        let max_y = dots.iter().map(|d| d.1).fold(f64::NEG_INFINITY, f64::max);
        (mean_x, mean_y, min_x, max_x, min_y, max_y)
    };

    // 0° -> East (+x)
    let east = tick_dots(0.0);
    let (mx, my, minx, maxx, _, _) = summarize(&east);
    assert!(
        mx > 1.5 && my.abs() < 0.8 && minx >= -1.0 && maxx >= 3.0,
        "0° East: {east:?}"
    );

    // 90° -> North (-y on screen)
    let north = tick_dots(90.0);
    let (mx, my, _, _, miny, maxy) = summarize(&north);
    assert!(
        my < -1.5 && mx.abs() < 0.8 && maxy <= 1.0 && miny <= -3.0,
        "90° North: {north:?}"
    );

    // 180° -> West (-x)
    let west = tick_dots(180.0);
    let (mx, my, minx, maxx, _, _) = summarize(&west);
    assert!(
        mx < -1.5 && my.abs() < 0.8 && maxx <= 1.0 && minx <= -3.0,
        "180° West: {west:?}"
    );

    // -90° -> South (+y on screen)
    let south = tick_dots(-90.0);
    let (mx, my, _, _, miny, maxy) = summarize(&south);
    assert!(
        my > 1.5 && mx.abs() < 0.8 && miny >= -1.0 && maxy >= 3.0,
        "-90° South: {south:?}"
    );
}

/// Regression: red view at stored heading θ must render the robot glyph
/// EXACTLY like blue view at π − θ (the WPILib heading unit vector is
/// (cos θ, sin θ), whose x-mirror is (-cos θ, sin θ) = (cos(π − θ), sin(π − θ))).
/// The robot POSITION was always mirrored via fx(); mirroring heading as −θ
/// left red-view robots facing backwards relative to East/West.
#[test]
fn red_alliance_heading_mirrors_exactly_like_blue_at_pi_minus_theta() {
    use std::f64::consts::PI;
    let (x, y, theta) = (5.0f64, 4.0f64, 0.75f64 * PI);
    let (robot_len, robot_wid) = (4.0f64, 4.0f64);

    // Robot-only dot set: pane chars that differ once the pose estimate is
    // emptied (sticky card keeps rendering; only the glyph vanishes; the
    // trail dot is mirrored identically in both scenes).
    let robot_dots = |t: &mut Tui| {
        let with = pane(t);
        t.feed(vec![(
            "SmartDashboard/botpose_wpiblue",
            NtValue::DoubleArray(vec![]),
        )]);
        let without = pane(t);
        let mut dots: Vec<(usize, usize)> = Vec::new();
        let is_braille = |l: &str| l.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c));
        for (ri, (wr, br)) in with.lines().zip(without.lines()).enumerate() {
            // Canvas rows only: the card's meta row (rate/Δ) is
            // wall-clock dependent and carries no glyph information.
            if !is_braille(wr) {
                continue;
            }
            for (ci, (wc, bc)) in wr.chars().zip(br.chars()).enumerate() {
                if wc != bc {
                    dots.push((ri, ci));
                }
            }
        }
        dots.sort();
        dots
    };

    let scene = |t: &mut Tui, px: f64, heading: f64| {
        t.connect();
        t.app.config.field.robot_length_m = robot_len;
        t.app.config.field.robot_width_m = robot_wid;
        feed_botpose(
            t,
            "SmartDashboard/botpose_wpiblue",
            px,
            y,
            heading.to_degrees(),
        );
        t.pin_via_search("botpose");
    };

    let mut red = Tui::new();
    red.app.config.field.alliance = "red".into();
    scene(&mut red, x, theta);

    let mut blue_m = Tui::new();
    scene(&mut blue_m, x, PI - theta); // the apply_value below overwrites x
                                       // with the MIRRORED position (len − x)
    blue_m.app.store.apply_value(
        "SmartDashboard/botpose_wpiblue",
        NtValue::DoubleArray(vec![
            field_len(&blue_m) - x,
            y,
            0.0,
            0.0,
            0.0,
            (PI - theta).to_degrees(),
        ]),
        1_000,
        std::time::Instant::now(),
    );

    let mut blue_ref = Tui::new();
    scene(&mut blue_ref, x, theta);

    let red_dots = robot_dots(&mut red);
    let blue_mirrored_dots = robot_dots(&mut blue_m);
    let blue_plain_dots = robot_dots(&mut blue_ref);

    assert!(!blue_mirrored_dots.is_empty(), "robot glyph must render");
    // The mirror identity.
    assert_eq!(
        red_dots, blue_mirrored_dots,
        "red @ θ must equal blue @ π − θ (position mirrored)"
    );
    // And it must be discriminative: the un-mirrored blue scene differs.
    assert_ne!(
        red_dots, blue_plain_dots,
        "red @ θ must differ from blue @ θ, or the test is vacuous"
    );
}

fn field_len(t: &Tui) -> f64 {
    t.app.field_map.length_m
}

#[test]
fn struct_chassis_speeds_renders_named_fields() {
    let mut t = Tui::new();
    t.connect();
    let mut b = Vec::new();
    b.extend_from_slice(&1.25f64.to_le_bytes());
    b.extend_from_slice(&0.0f64.to_le_bytes());
    b.extend_from_slice(&0.5f64.to_le_bytes());
    feed_raw_struct(&mut t, "Odometry/ChassisSpeeds", "struct:ChassisSpeeds", b);
    t.pin_via_search("ChassisSpeeds");
    let text = t.text();
    assert!(text.contains("vx 1.25"), "{text}");
    assert!(!text.contains("<24 bytes>"), "{text}");
}

/// Swerve module vectors (ROADMAP 4): with exactly one decoded
/// `struct:SwerveModuleStates` topic in the store, the field card draws
/// each module's vector off the robot footprint corners.
#[test]
fn swerve_vectors_draw_on_the_field_card() {
    let mut t = Tui::new();
    t.connect();
    feed_botpose(&mut t, "SmartDashboard/botpose_wpiblue", 5.0, 4.0, 0.0);
    t.pin_via_search("botpose");
    let baseline = braille_screen(&mut t);
    assert!(!baseline.is_empty());

    feed_raw_struct(
        &mut t,
        "Swerve/ModuleStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.3, 4.0), (-0.5, 4.0), (1.2, 4.0), (0.0, 4.0)]),
    );
    let with_vectors = braille_screen(&mut t);
    assert_ne!(
        with_vectors, baseline,
        "module vectors must change the canvas"
    );
}

/// The exactly-one-topic rule: with ZERO or MULTIPLE decoded
/// SwerveModuleStates topics, no vectors are drawn (ambiguous source).
#[test]
fn swerve_vectors_require_exactly_one_module_states_topic() {
    let mut t = Tui::new();
    t.connect();
    feed_botpose(&mut t, "SmartDashboard/botpose_wpiblue", 5.0, 4.0, 0.0);
    t.pin_via_search("botpose");
    let baseline = braille_screen(&mut t);

    // TWO candidate topics: the rule refuses both.
    for name in ["Swerve/FrontStates", "Swerve/RearStates"] {
        feed_raw_struct(
            &mut t,
            name,
            "struct:SwerveModuleStates",
            swerve_payload(&[(0.3, 4.0), (-0.5, 4.0), (1.2, 4.0), (0.0, 4.0)]),
        );
    }
    assert_eq!(
        braille_screen(&mut t),
        baseline,
        "two swerve topics must draw no vectors"
    );

    // Unpin one candidate (x via the watchlist cursor — simplest: drop the
    // second topic from the store) leaves exactly one: vectors appear.
    t.app.store.topics.remove("Swerve/RearStates");
    let with_vectors = braille_screen(&mut t);
    assert_ne!(with_vectors, baseline, "one swerve topic draws vectors");
}

/// Vectors are skipped entirely when the footprint renders as the compact
/// chevron (below the robot_style_for threshold: too small to read).
#[test]
fn swerve_vectors_skip_on_compact_glyphs() {
    let mut t = Tui::new();
    t.connect();
    t.app.config.field.robot_length_m = 0.25;
    t.app.config.field.robot_width_m = 0.25;
    feed_botpose(&mut t, "SmartDashboard/botpose_wpiblue", 5.0, 4.0, 0.0);
    t.pin_via_search("botpose");
    let baseline = braille_screen(&mut t);

    feed_raw_struct(
        &mut t,
        "Swerve/ModuleStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.3, 4.0), (-0.5, 4.0), (1.2, 4.0), (0.0, 4.0)]),
    );
    assert_eq!(
        braille_screen(&mut t),
        baseline,
        "compact glyphs must draw no vectors"
    );
}

// ---------------------------------------------------------------------------
// Watchlist vertical scroll (many pins: the cursor must never leave view)
// ---------------------------------------------------------------------------

/// Regression: with more pinned cards than fit in three columns, the
/// overflow was appended to the last column and silently CLIPPED while
/// j/k kept moving the cursor down into the invisible region — cards the
/// operator pinned were never visible again. The watchlist now scrolls
/// vertically to keep the cursor's card on screen.
#[test]
fn watchlist_scrolls_to_keep_the_cursor_card_visible() {
    let mut t = Tui::with_size(120, 16); // ~3 cards per column
    t.connect();
    t.app.watchlist = (0..12)
        .map(|i| MatrixSource::Topic(format!("Grp/Topic{}", i)))
        .collect();
    t.app.clamp_watchlist_cursor();
    t.app.focus = Focus::Watchlist; // j/k/G must drive the watchlist
    t.app.toasts.clear(); // the connect toast would overlay the pane

    // Card titles render as "┌ Grp/TopicN " in the watchlist (the tree
    // shows the same names in a different row format, so anchor on the
    // card border, and count occurrences per line).
    let card_titles = |t: &mut Tui| {
        // Two cards share a text line (side-by-side columns), so count
        // title OCCURRENCES, not lines.
        t.text()
            .lines()
            .flat_map(|l| {
                l.match_indices("┌ Grp/Topic")
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>()
            })
            .count()
    };

    let before = card_titles(&mut t);
    // Loose pins fill columns to the brim; three columns are visible at
    // this size (3 cards each) with the tail h-scrolled.
    assert_eq!(before, 9, "3 visible columns × 3 cards");

    // Jump to the LAST pinned card: it must scroll into view.
    t.key(KeyCode::Char('G'));
    assert!(
        t.text().contains("┌ Grp/Topic11 "),
        "last card must scroll into view:\n{}",
        t.text()
    );

    // And back to the first: no stale offset.
    t.key(KeyCode::Char('g'));
    assert!(
        t.text().contains("┌ Grp/Topic0 "),
        "first card must scroll back into view:\n{}",
        t.text()
    );

    // h/l into the other column restarts its vertical follow from the top.
    t.key(KeyCode::Char('h'));
    assert!(
        t.text().contains("┌ Grp/Topic0 "),
        "entering column 1 shows its top again:\n{}",
        t.text()
    );

    // j one step at a time across the fold: the followed card is visible.
    t.app.watchlist_cursor = 7;
    t.key(KeyCode::Char('j'));
    assert!(
        t.text().contains("┌ Grp/Topic8 "),
        "card 8 must be visible after stepping onto it:\n{}",
        t.text()
    );
}

// ---------------------------------------------------------------------------
// Watchlist grouping (folder pins get their own columns with headers)
// ---------------------------------------------------------------------------

/// Folder pins group into their own columns: a `─ Name (count) ─` header
/// tops each group's column, and two folders sit side by side (left |
/// right) instead of their cards jumbling together.
#[test]
fn watchlist_folder_pins_get_group_columns_with_headers() {
    let mut t = Tui::with_size(120, 16);
    t.connect();
    t.feed(vec![
        ("LeftShooter/RPM", NtValue::Double(1.0)),
        ("LeftShooter/Current", NtValue::Double(2.0)),
        ("RightShooter/RPM", NtValue::Double(3.0)),
        ("RightShooter/Current", NtValue::Double(4.0)),
    ]);
    t.app.watchlist = vec![
        MatrixSource::Glob("LeftShooter".into()),
        MatrixSource::Glob("RightShooter".into()),
    ];
    t.app.focus = Focus::Watchlist;
    t.app.toasts.clear();

    let text = t.text();
    assert!(text.contains("LeftShooter (2)"), "{text}");
    assert!(text.contains("RightShooter (2)"), "{text}");
    // Both headers on the SAME row, Left column before Right column.
    let row = text
        .lines()
        .find(|l| l.contains("LeftShooter (2)"))
        .expect("header row");
    let lpos = row.find("LeftShooter (2)").expect("left header");
    let rpos = row
        .find("RightShooter (2)")
        .expect("right header on same row");
    assert!(rpos > lpos, "{row}");
    // The right column renders RIGHT cards (no left spillover above them).
    assert!(text.contains("┌ RightShooter/RPM"), "{text}");
}

/// A group bigger than one column continues in the next column WITH its
/// header repeated — cards after a column break keep their context.
#[test]
fn watchlist_group_overflow_repeats_the_header() {
    let mut t = Tui::with_size(120, 16);
    t.connect();
    t.feed_owned(
        (0..5)
            .map(|i| (format!("BigFolder/T{}", i), NtValue::Double(i as f64)))
            .collect(),
    );
    t.app.watchlist = vec![MatrixSource::Glob("BigFolder".into())];
    t.app.focus = Focus::Watchlist;
    t.app.toasts.clear();

    let text = t.text();
    // 5 four-row cards at this height: 2 per column under the header ->
    // three columns, each topped by the group's header.
    assert_eq!(
        text.matches("─ BigFolder (5)").count(),
        3,
        "header repeats on EVERY overflow column: {text}"
    );
}

/// Mixed content: a folder group keeps its own header-topped column and
/// adjacent loose pins pack header-less — no cross-contamination either
/// way. And the header count is LIVE: a topic published under the glob
/// mid-session bumps `n` on the next frame.
#[test]
fn watchlist_mixed_pins_and_live_group_count() {
    let mut t = Tui::with_size(120, 16);
    t.connect();
    t.feed(vec![
        ("LeftShooter/RPM", NtValue::Double(1.0)),
        ("LeftShooter/Current", NtValue::Double(2.0)),
        ("Misc/Value", NtValue::Double(3.0)),
    ]);
    t.app.watchlist = vec![
        MatrixSource::Glob("LeftShooter".into()),
        MatrixSource::Topic("Misc/Value".into()),
    ];
    t.app.focus = Focus::Watchlist;
    t.app.toasts.clear();

    let text = t.text();
    assert!(text.contains("LeftShooter (2)"), "{text}");
    // Loose pin shares the second column, header-less.
    assert!(text.contains("┌ Misc/Value"), "{text}");

    // Robot publishes a new topic under the folder: the count is live.
    t.feed(vec![("LeftShooter/Velocity", NtValue::Double(5.0))]);
    let text = t.text();
    assert!(text.contains("LeftShooter (3)"), "{text}");
}

// ---------------------------------------------------------------------------
// Panic evidence logging (double-clicked .exe: stderr is lost forever)
// ---------------------------------------------------------------------------

/// The panic hook appends one record per panic to `<dir>/riont-debug.log`
/// (the same file the NT4 engine appends session logs to). The helper must
/// APPEND — a second panic in the same directory must never wipe the first
/// one's evidence — and must tolerate an unwritable directory silently.
#[test]
fn panic_evidence_appends_message_location_and_backtrace_to_debug_log() {
    let dir = std::env::temp_dir().join(format!(
        "riont-panic-evidence-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");

    crate::append_panic_evidence(
        &dir,
        "index out of bounds: in watchlist packing",
        "src/ui/mod.rs:750:5",
        "frame 1\nframe 2",
    );
    crate::append_panic_evidence(&dir, "second panic", "src/main.rs:42:1", "frame A");

    let log = std::fs::read_to_string(dir.join("riont-debug.log")).expect("debug log written");
    assert!(
        log.contains("index out of bounds: in watchlist packing"),
        "{log}"
    );
    assert!(log.contains("src/ui/mod.rs:750:5"), "{log}");
    assert!(log.contains("frame 1\nframe 2"), "{log}");
    assert_eq!(
        log.matches("=== panic at").count(),
        2,
        "records append, never truncate: {log}"
    );

    // An unwritable target must be swallowed, not panic (the hook itself
    // must never panic).
    crate::append_panic_evidence(
        std::path::Path::new("/nonexistent-riont-test-dir"),
        "boom",
        "x:1:1",
        "bt",
    );

    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------------------
// Watchlist width estimate (folder arrays must not overflow their columns)
// ---------------------------------------------------------------------------

/// Regression: a folder group of long double[] cards used to be
/// height-measured at a WIDER nominal width than its real rendered
/// columns — the group overflows into more columns than the one-pass
/// guess assumes, heights came out too small, columns overfilled and the
/// painter clipped the overflow cards. Packing now iterates to the real
/// column width, so every rendered card fits its column.
#[test]
fn watchlist_folder_of_long_arrays_never_overflows_its_columns() {
    let mut t = Tui::new(); // 120x36: 31 card rows under a group header
    t.connect();
    // 7 double[] elements render 69 chars: one line at full-pane width
    // (69 <= 72), two lines at a half-pane column (69 > 33) — so the
    // measured height differs between the wrong and the right width.
    t.feed_owned(
        (0..10)
            .map(|i| {
                (
                    format!("Wrap/T{}", i),
                    NtValue::DoubleArray(vec![1000.0; 7]),
                )
            })
            .collect(),
    );
    t.app.watchlist = vec![MatrixSource::Glob("Wrap".into())];
    t.app.focus = Focus::Watchlist;
    t.app.toasts.clear();

    let text = t.text();
    for i in 0..10 {
        assert!(
            text.contains(&format!("┌ Wrap/T{}", i)),
            "card {i} missing:\n{text}"
        );
    }
    // Every visible card fully drawn: 10 card top-left borders plus the
    // three pane blocks (tree, inspector, watchlist), and exactly as many
    // bottom-right corners — a card clipped by an overfilled column
    // renders ┌ without its ┘.
    let tops = text.matches('┌').count();
    let bottoms = text.matches('┘').count();
    assert_eq!(
        tops, bottoms,
        "a card was clipped by an overfilled column:\n{text}"
    );
    assert!(
        tops >= 13,
        "expected 10 cards + 3 pane corners: {tops}\n{text}"
    );
}

// ---------------------------------------------------------------------------
// Topic Hz rate expiration & edit read-back accounting
// ---------------------------------------------------------------------------

#[test]
fn stale_topic_renders_zero_hz_in_watchlist_and_inspector() {
    let mut t = Tui::new();
    t.connect();
    let stale_at = std::time::Instant::now() - std::time::Duration::from_secs(5);
    t.app.store.apply_value(
        "SmartDashboard/Static",
        NtValue::Double(3.5),
        1_000,
        stale_at,
    );
    t.jump("Static");
    t.key(KeyCode::Char(' '));
    t.app.toasts.clear();

    let text = t.text();
    assert!(
        text.matches("0.0 Hz").count() >= 2,
        "expected 0.0 Hz in both inspector and watchlist card:\n{text}"
    );
    assert!(
        !text.contains("0.5 Hz"),
        "stale topic must not stay frozen at 0.5 Hz:\n{text}"
    );
}

#[test]
fn live_edit_readback_does_not_double_count_hz() {
    let mut t = Tui::new();
    t.connect();
    let old = std::time::Instant::now() - std::time::Duration::from_secs(5);
    t.app
        .store
        .apply_value("SmartDashboard/kP", NtValue::Double(0.012), 1_000, old);
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    t.type_str("0.05");
    t.key(KeyCode::Enter);

    let last_before = t.app.store.topics["SmartDashboard/kP"].last_update;
    let hz_before = t.app.store.topics["SmartDashboard/kP"]
        .hz()
        .expect("rate present");
    assert!(
        (hz_before - 0.2).abs() < 0.05,
        "expected ~0.2 Hz across 5s interval, got {hz_before}"
    );

    t.app.on_publish_verified(
        "SmartDashboard/kP",
        &NtValue::Double(0.05),
        &Some(NtValue::Double(0.05)),
    );
    assert_eq!(
        t.app.store.topics["SmartDashboard/kP"].last_update,
        last_before
    );
    let hz_after = t.app.store.topics["SmartDashboard/kP"]
        .hz()
        .expect("rate present");
    assert!(
        hz_after < 0.5,
        "read-back confirmation must not double-count live edit: {hz_after}"
    );
}

#[test]
fn watchlist_card_renders_fine_grained_hz_rate() {
    use std::time::{Duration, Instant};
    let mut t = Tui::new();
    t.connect();
    let now = Instant::now();
    for (i, ms) in [(0, 1400u64), (1, 700), (2, 0)] {
        t.app.store.apply_value(
            "SmartDashboard/Ramp",
            NtValue::Double(i as f64),
            (i + 1) * 1_000_000,
            now - Duration::from_millis(ms),
        );
    }
    t.jump("Ramp");
    t.key(KeyCode::Char(' '));
    t.app.toasts.clear();

    let text = t.text();
    assert!(
        text.contains("1.4 Hz"),
        "expected continuous 1.4 Hz rate, got:\n{text}"
    );
}

// ---------------------------------------------------------------------------
// HUD preset bar, focus flow, single-screen save/overwrite, dynamic limits
// ---------------------------------------------------------------------------

fn seed_slot(t: &mut Tui, slot: u8, name: &str, topics: &[&str]) {
    t.app.config.preset_slots.insert(
        slot,
        crate::config::PresetSlot {
            name: name.into(),
            topics: topics.iter().map(|s| (*s).to_string()).collect(),
        },
    );
}

#[test]
fn preset_bar_renders_in_hud_top_right_and_hides_inactive_names() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "bringup", &["SmartDashboard/Battery Voltage"]);
    seed_slot(&mut t, 2, "swerve", &["Swerve/FrontLeft/Velocity"]);

    t.key(KeyCode::Char('1'));
    let l0 = t.render().remove(0);
    assert!(l0.contains("[1:bringup]"), "{l0}");
    assert!(l0.contains("[2]"), "{l0}");
    assert!(
        !l0.contains("swerve"),
        "inactive name must stay hidden: {l0}"
    );
    assert!(l0.ends_with("[9]"), "preset bar must sit flush right: {l0}");
}

#[test]
fn p_focuses_preset_bar_jk_navigates_and_reveals_hovered_name() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "bringup", &["SmartDashboard/Battery Voltage"]);
    seed_slot(&mut t, 2, "swerve", &["Swerve/FrontLeft/Velocity"]);

    t.key(KeyCode::Char('1'));
    assert_eq!(t.app.focus, Focus::Watchlist);

    t.key(KeyCode::Char('p'));
    assert_eq!(t.app.focus, Focus::Presets);
    t.key(KeyCode::Char('k'));
    assert_eq!(t.app.preset_cursor, 1);

    let l0 = t.render().remove(0);
    // 120 cols truncates active [1:bringup] to [1:bri…] with 6-char versions like v0.10.0.
    assert!(l0.contains("[1:bri"), "{l0}");
    assert!(l0.contains("[2:swerve]"), "{l0}");

    t.key(KeyCode::Char('j'));
    assert_eq!(t.app.preset_cursor, 0);

    t.key(KeyCode::Esc);
    assert_eq!(t.app.focus, Focus::Watchlist);

    // Return to Tree, enter Presets via `p`, Esc returns to Tree.
    t.key(KeyCode::Tab);
    assert_eq!(t.app.focus, Focus::Tree);
    t.key(KeyCode::Char('p'));
    assert_eq!(t.app.focus, Focus::Presets);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.focus, Focus::Tree);
}

#[test]
fn tab_stays_strictly_between_tree_and_watchlist() {
    let mut t = Tui::new();
    assert_eq!(t.app.focus, Focus::Tree);
    t.key(KeyCode::Tab);
    assert_eq!(t.app.focus, Focus::Watchlist);
    t.key(KeyCode::Tab);
    assert_eq!(t.app.focus, Focus::Tree);
}

#[test]
fn preset_bar_space_saves_named_and_unnamed_and_single_screen_overwrites() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.pin_via_search("batt");

    t.key(KeyCode::Char('p'));
    t.key(KeyCode::Char('k'));
    t.key(KeyCode::Char('k')); // slot 3
    t.key(KeyCode::Char(' '));
    assert_eq!(t.app.mode, Mode::Prompt);

    // Blank Enter saves an unnamed preset in slot 3.
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.config.preset_slots[&3].name, "");
    assert_eq!(t.app.active_preset, Some(2));

    // Pin another topic, then overwrite slot 3 on a single prompt screen.
    t.key(KeyCode::Esc);
    t.pin_via_search("kp");
    t.key(KeyCode::Char('p'));
    t.key(KeyCode::Char(' '));
    let prompt_text = t.text();
    assert!(prompt_text.contains("SAVE PRESET"), "{prompt_text}");
    assert!(prompt_text.contains("Overwrites slot 3"), "{prompt_text}");

    t.type_str("bringup");
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.config.preset_slots[&3].name, "bringup");
    assert_eq!(t.app.config.preset_slots[&3].topics.len(), 2);
    let l0 = t.render().remove(0);
    assert!(l0.contains("[3:bringup]"), "{l0}");
}

#[test]
fn preset_name_overflow_renders_red_and_blocks_save_dynamically() {
    let mut wide = Tui::with_size(150, 36);
    wide.connect();
    wide.feed_battery();
    wide.render();
    let max_150 = wide.app.preset_name_max_len();

    let mut t = Tui::with_size(120, 36);
    t.connect();
    t.feed_battery();
    t.pin_via_search("batt");
    t.render();
    let max_120 = t.app.preset_name_max_len();
    assert!(
        max_150 > max_120,
        "wider screen must allow longer preset names: 150->{max_150}, 120->{max_120}"
    );

    t.key(KeyCode::Char('p'));
    t.key(KeyCode::Char(' '));
    let ok_name = "a".repeat(max_120);
    t.type_str(&ok_name);
    t.type_str("ZZ");

    let lines = t.render();
    let text = lines.join("\n");
    assert!(text.contains("Name is too long"), "{text}");

    let input_y = lines
        .iter()
        .position(|l| l.contains("Name (optional):"))
        .expect("input row");
    let buf = t.term.backend().buffer();
    let w = buf.area.width as usize;
    let z_cells: Vec<_> = (0..w)
        .map(|x| &buf.content[input_y * w + x])
        .filter(|c| c.symbol() == "Z")
        .collect();
    assert_eq!(z_cells.len(), 2, "expected 2 overflow Z chars");
    for c in z_cells {
        assert_eq!(c.fg, ratatui::style::Color::Red);
    }

    // Enter must refuse to save while over the dynamic limit.
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert!(!t.app.config.preset_slots.contains_key(&1));

    // Trimming back within limit lets Enter save.
    t.key(KeyCode::Backspace);
    t.key(KeyCode::Backspace);
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.config.preset_slots[&1].name, ok_name);
}

#[test]
fn preset_bar_rename_and_clear_slot() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "old", &["SmartDashboard/Battery Voltage"]);

    t.key(KeyCode::Char('p'));
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.mode, Mode::Prompt);
    for _ in 0..3 {
        t.key(KeyCode::Backspace);
    }
    t.type_str("new");
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.config.preset_slots[&1].name, "new");

    // Cancel clear with Esc leaves slot intact.
    t.key(KeyCode::Char('x'));
    assert_eq!(t.app.mode, Mode::ConfirmClearPreset);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.config.preset_slots.contains_key(&1));

    // Confirm clear with y removes slot.
    t.key(KeyCode::Char('x'));
    assert_eq!(t.app.mode, Mode::ConfirmClearPreset);
    t.key(KeyCode::Char('y'));
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(!t.app.config.preset_slots.contains_key(&1));
}

#[test]
fn active_preset_tracks_dirty_state_and_undo_restores() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "bringup", &["SmartDashboard/Battery Voltage"]);
    seed_slot(&mut t, 2, "swerve", &["Swerve/FrontLeft/Velocity"]);

    t.key(KeyCode::Char('1'));
    let l0 = t.render().remove(0);
    assert!(l0.contains("[1:bringup]"), "{l0}");
    assert!(!l0.contains("[1:bringup*]"), "{l0}");

    t.pin_via_search("kp");
    let l0 = t.render().remove(0);
    assert!(l0.contains("[1:bringup*]"), "{l0}");

    // Unpinning returns to clean active preset.
    t.key(KeyCode::Char('/'));
    t.type_str("kp");
    t.key(KeyCode::Char(' '));
    t.key(KeyCode::Esc);
    let l0 = t.render().remove(0);
    assert!(l0.contains("[1:bringup]"), "{l0}");
    assert!(!l0.contains("[1:bringup*]"), "{l0}");

    // Load slot 2, then `u` restores slot 1.
    t.key(KeyCode::Char('2'));
    let l0 = t.render().remove(0);
    assert!(l0.contains("[2:swerve]"), "{l0}");
    t.key(KeyCode::Char('u'));
    let l0 = t.render().remove(0);
    assert!(l0.contains("[1:bringup]"), "{l0}");
}

#[test]
fn status_bar_shows_u_restore_and_preset_bar_hints() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();

    let tree_bottom = t.render().pop().expect("status row");
    assert!(tree_bottom.contains("u restore"), "{tree_bottom}");
    assert!(tree_bottom.contains("1-9/p presets"), "{tree_bottom}");

    t.key(KeyCode::Tab);
    let watch_bottom = t.render().pop().expect("status row");
    assert!(watch_bottom.contains("u restore"), "{watch_bottom}");

    t.key(KeyCode::Char('p'));
    let preset_bottom = t.render().pop().expect("status row");
    assert!(preset_bottom.contains("j/k move"), "{preset_bottom}");
    assert!(preset_bottom.contains("spc save"), "{preset_bottom}");
    assert!(preset_bottom.contains("esc back"), "{preset_bottom}");
}

#[test]
fn narrow_hud_keeps_left_status_intact() {
    let mut t = Tui::with_size(90, 20);
    t.connect();
    t.feed_battery();
    let l0 = t.render().remove(0);
    assert!(l0.contains("RIONT v"), "{l0}");
    assert!(l0.contains("RUNTIME: "), "{l0}");
    assert!(l0.contains("topics"), "{l0}");
}

#[test]
fn preset_bar_hover_styles_and_suppresses_redundant_slot_name() {
    use ratatui::style::{Color, Modifier};
    const AMBER: Color = Color::Rgb(0xFA, 0xBD, 0x2F);
    const MUTED: Color = Color::Rgb(0x7C, 0x6F, 0x64);

    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "1", &["SmartDashboard/Battery Voltage"]);
    seed_slot(&mut t, 2, "bench", &["Swerve/FrontLeft/Velocity"]);
    seed_slot(&mut t, 3, "", &["SmartDashboard/kP"]);

    // Load slot 2, then press `p` to hover the currently loaded preset.
    t.key(KeyCode::Char('2'));
    t.key(KeyCode::Char('p'));
    let l0 = t.render().remove(0);
    let col = l0.find("[2:bench]").expect("active+hovered [2:bench]");
    let buf = t.term.backend().buffer();
    let open = &buf.content[col];
    let inner_num = &buf.content[col + 1];
    let inner_b = &buf.content[col + 3];
    let close = &buf.content[col + 8];
    assert_eq!(open.fg, AMBER);
    assert_eq!(close.fg, AMBER);
    assert_eq!(inner_num.fg, Color::Cyan);
    assert_eq!(inner_b.fg, Color::Cyan);
    assert!(!open.modifier.contains(Modifier::REVERSED));
    assert!(!inner_num.modifier.contains(Modifier::REVERSED));

    // Move left (`j`) to slot 1 whose name matches its slot digit `"1"`:
    // must render `[1]` (not `[1:1]`), with muted brackets and amber `1` (no reverse).
    t.key(KeyCode::Char('j'));
    let l0 = t.render().remove(0);
    assert!(!l0.contains("[1:1]"), "must not show [1:1]: {l0}");
    let col1 = l0.find("[1]").expect("[1] pill");
    let buf = t.term.backend().buffer();
    let open1 = &buf.content[col1];
    let num1 = &buf.content[col1 + 1];
    let close1 = &buf.content[col1 + 2];
    assert_eq!(open1.fg, MUTED);
    assert_eq!(close1.fg, MUTED);
    assert_eq!(num1.fg, AMBER);
    assert!(!num1.modifier.contains(Modifier::REVERSED));

    // Move right twice (`k`, `k`) to unnamed slot 3: must render `[3]`.
    t.key(KeyCode::Char('k'));
    t.key(KeyCode::Char('k'));
    let l0 = t.render().remove(0);
    assert!(l0.contains("[3]"), "{l0}");
    assert!(!l0.contains("[3:"), "{l0}");
}

// ---------------------------------------------------------------------------
// PR 1 optimization & correctness regressions
// ---------------------------------------------------------------------------

#[test]
fn array_needs_two_lines_is_bounded_on_large_double_array() {
    use crate::ui::array_needs_two_lines;
    let huge = NtValue::DoubleArray(vec![1.234; 10_000]);
    assert!(array_needs_two_lines(&huge, 40));
    assert!(!array_needs_two_lines(&huge, 500));
    let small = NtValue::DoubleArray(vec![1.0, 2.0]);
    assert!(!array_needs_two_lines(&small, 30));
}

#[test]
fn caches_invalidate_on_direct_mutations() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![
        (
            "SmartDashboard/botpose_wpiblue",
            NtValue::DoubleArray(vec![2.0, 4.1, 0.0, 0.0, 0.0, 90.0]),
        ),
        (
            "SmartDashboard/targetpose",
            NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 45.0]),
        ),
    ]);
    t.app.watchlist = vec![
        MatrixSource::Topic("SmartDashboard/botpose_wpiblue".into()),
        MatrixSource::Topic("SmartDashboard/targetpose".into()),
    ];
    // Warm preset, tree, and watchlist caches.
    t.render();
    assert_eq!(t.app.watchlist_cells().len(), 2);

    // 1. Direct `seed_slot` mutation invalidates preset slot cache.
    seed_slot(&mut t, 1, "seeded", &["SmartDashboard/botpose_wpiblue"]);
    assert_eq!(
        t.app
            .with_preset_slots(|s| s[0].as_ref().map(|p| p.name.clone())),
        Some("seeded".to_string())
    );

    // 2. Direct `overlay_topics` / `force_pose_topics` mutations invalidate watchlist cache.
    t.app
        .config
        .field
        .force_pose_topics
        .push("SmartDashboard/targetpose".into());
    t.app.config.field.overlay_topics = vec![
        "SmartDashboard/botpose_wpiblue".into(),
        "SmartDashboard/targetpose".into(),
    ];
    assert_eq!(t.app.watchlist_cells().len(), 1);
    assert!(t.text().contains("+1"));

    // 3. `toggle_pose_view` (`v`) invalidates watchlist cache and removes braille.
    t.app.focus = Focus::Watchlist;
    t.key(KeyCode::Char('v'));
    assert_eq!(t.app.watchlist_cells().len(), 2);
    assert_eq!(braille_chars(&t.text()), 0);

    // 4. Direct `store.topics.remove` invalidates tree row cache and swerve cache.
    feed_raw_struct(
        &mut t,
        "Swerve/FrontStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.2, 2.0)]),
    );
    feed_raw_struct(
        &mut t,
        "Swerve/RearStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.3, 3.0)]),
    );
    t.app.expanded.insert("Swerve".into());
    t.render();
    assert_eq!(t.app.store.single_swerve_states(), None);
    assert!(t
        .app
        .with_tree_rows(|rows| rows.iter().any(|r| r.path == "Swerve/RearStates")));
    t.app.store.topics.remove("Swerve/RearStates");
    assert_eq!(
        t.app.store.single_swerve_states(),
        Some(
            [riont_store::pose::SwerveModuleState {
                angle_rad: 0.2,
                speed_mps: 2.0,
            }]
            .as_slice()
        )
    );
    assert!(!t
        .app
        .with_tree_rows(|rows| rows.iter().any(|r| r.path == "Swerve/RearStates")));
}

#[test]
fn watch_cols_layout_honors_cached_watchlist_inner() {
    use ratatui::layout::Rect;
    let mut t = Tui::new();
    t.connect();
    t.feed_owned(
        (0..5)
            .map(|i| (format!("Grp/T{}", i), NtValue::Double(i as f64)))
            .collect(),
    );
    t.app.watchlist = (0..5)
        .map(|i| MatrixSource::Topic(format!("Grp/T{}", i)))
        .collect();
    t.app.focus = Focus::Watchlist;
    t.app.watchlist_cursor = 0;

    // Without a render, default inner height (31) fits all 5 four-row cards in column 0.
    t.app.layout.watchlist_inner = Rect::default();
    t.key(KeyCode::Char('l'));
    assert_eq!(t.app.watchlist_cursor, 0);

    // Cached non-default height (10) fits 2 four-row cards per column, so `l` jumps to index 2.
    t.app.layout.watchlist_inner = Rect::new(0, 0, 80, 10);
    t.key(KeyCode::Char('l'));
    assert_eq!(t.app.watchlist_cursor, 2);
}

#[test]
fn disconnect_cancels_reconcile_and_connect_to_clears_fms_and_swerve() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![
        ("FMSInfo/IsRedAlliance", NtValue::Boolean(true)),
        ("OldRobot/KeepAlive", NtValue::Double(1.0)),
    ]);
    feed_raw_struct(
        &mut t,
        "Swerve/ModuleStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.1, 1.5)]),
    );
    assert_eq!(t.app.fms_red, Some(true));
    assert!(t.app.store.single_swerve_states().is_some());

    // Reconnect arms stale-topic reconciliation, then disconnect cancels it so
    // topics are not dropped while offline (even far past any deadline).
    t.app.set_disconnected();
    t.connect();
    t.app.set_disconnected();
    let far_future = std::time::Instant::now() + std::time::Duration::from_secs(60);
    assert!(!t.app.maybe_reconcile_stale_topics(far_future));
    assert!(t.app.store.topics.contains_key("OldRobot/KeepAlive"));

    // Switching targets via the Connection Picker clears FMS alliance and swerve candidates.
    t.key(KeyCode::Char('c'));
    t.type_str("127.0.0.1:5998");
    let action = t.key(KeyCode::Enter);
    assert!(matches!(
        action,
        UiAction::Client(ClientCommand::Retarget(ref tgt)) if tgt == "127.0.0.1:5998"
    ));
    assert_eq!(t.app.fms_red, None);
    assert_eq!(t.app.store.single_swerve_states(), None);
    assert!(t.app.store.topics.is_empty());
}

// ---------------------------------------------------------------------------
// Wave B: dynamic struct INSPECT, Pose3d, Pose2d[], SwerveModuleState[],
// conservative Field2d, and proportional FieldView sizing
// ---------------------------------------------------------------------------

#[test]
fn inspector_dynamic_struct_decode_from_schema_topic() {
    let mut t = Tui::new();
    t.connect();
    t.app.store.ensure(".schema/struct:CustomSensor").type_str = Some("structschema".into());
    t.feed_owned(vec![(
        ".schema/struct:CustomSensor".into(),
        NtValue::Raw(b"double temp; int32 count;".to_vec()),
    )]);
    let mut bytes = Vec::with_capacity(12);
    bytes.extend_from_slice(&23.5f64.to_le_bytes());
    bytes.extend_from_slice(&42i32.to_le_bytes());
    feed_raw_struct(&mut t, "Sensors/Custom", "struct:CustomSensor", bytes);
    t.jump("Sensors/Custom");
    let text = t.text();
    assert!(text.contains("temp") && text.contains("23.5"), "{text}");
    assert!(text.contains("count") && text.contains("42"), "{text}");
    assert!(text.contains(" = "), "{text}");
    assert!(
        !text.contains("0000 "),
        "decoded struct must omit hex rows:\n{text}"
    );
}

#[test]
fn inspector_dynamic_struct_truncates_rows_and_preserves_value_on_narrow_width() {
    let mut t = Tui::with_size(90, 30);
    t.connect();
    t.app.store.ensure(".schema/struct:WideTelemetry").type_str = Some("structschema".into());
    let schema = (0..8)
        .map(|i| format!("double veryLongTelemetryMeasurementName{i};"))
        .collect::<Vec<_>>()
        .join(" ");
    t.feed_owned(vec![(
        ".schema/struct:WideTelemetry".into(),
        NtValue::Raw(schema.into_bytes()),
    )]);
    let mut bytes = Vec::with_capacity(64);
    for i in 0..8 {
        bytes.extend_from_slice(&(i as f64 + 1.25).to_le_bytes());
    }
    feed_raw_struct(&mut t, "Diag/Wide", "struct:WideTelemetry", bytes);
    t.jump("Diag/Wide");
    let text = t.text();
    assert!(text.contains("… +"), "expected truncation row:\n{text}");
    assert!(text.contains("more"), "expected truncation row:\n{text}");
    assert!(
        text.contains("= 1.25"),
        "expected value preserved on narrow dock:\n{text}"
    );
    assert!(!text.contains("0000 "), "{text}");
}

#[test]
fn swerve_module_state_array_decodes_in_wpilib_speed_angle_order() {
    use riont_store::pose::SwerveModuleState;
    let mut t = Tui::new();
    t.connect();
    feed_raw_struct(
        &mut t,
        "Swerve/MeasuredStates",
        "struct:SwerveModuleState[]",
        swerve_array_payload(&[(3.25, 0.5), (-1.5, 0.25)]),
    );
    assert_eq!(
        t.app.store.single_swerve_states(),
        Some(
            [
                SwerveModuleState {
                    speed_mps: 3.25,
                    angle_rad: 0.5,
                },
                SwerveModuleState {
                    speed_mps: -1.5,
                    angle_rad: 0.25,
                },
            ]
            .as_slice()
        )
    );
}

#[test]
fn struct_pose3d_classifies_and_renders_z_in_inspect_card_and_field_view() {
    let mut t = Tui::new();
    t.connect();
    feed_raw_struct(
        &mut t,
        "Vision/Pose3d",
        "struct:Pose3d",
        pose3d_payload(2.5, 3.5, 1.25, 1.0, 0.0, 0.0, 0.0),
    );
    assert!(t.app.is_field_card("Vision/Pose3d"));

    t.jump("Vision/Pose3d");
    let inspect_text = t.text();
    assert!(inspect_text.contains("1.25"), "{inspect_text}");

    t.key(KeyCode::Char(' '));
    assert!(braille_chars(&t.text()) > 20);

    // Collapsed numeric card displays z too.
    t.key(KeyCode::Tab);
    t.key(KeyCode::Char('v'));
    let card_text = t.text();
    assert_eq!(braille_chars(&card_text), 0, "{card_text}");
    assert!(card_text.contains("1.25"), "{card_text}");

    // Expanded FieldView legend includes z readout.
    t.key(KeyCode::Char('v'));
    t.key(KeyCode::Char('f'));
    assert_eq!(t.app.mode, Mode::FieldView);
    let fv_text = t.text();
    assert!(fv_text.contains("z: 1.25 m"), "{fv_text}");
}

#[test]
fn struct_pose2d_array_empty_and_large_render_without_swerve_vectors() {
    // Empty (0-byte) Pose2d[] renders cleanly without panicking.
    let mut empty = Tui::new();
    empty.connect();
    feed_raw_struct(&mut empty, "Auto/EmptyPath", "struct:Pose2d[]", Vec::new());
    assert!(empty.app.is_field_card("Auto/EmptyPath"));
    empty.pin_via_search("EmptyPath");
    let _ = empty.text();
    empty.key(KeyCode::Tab);
    empty.key(KeyCode::Char('f'));
    let empty_fv = empty.text();
    assert!(empty_fv.contains("0 poses"), "{empty_fv}");

    // Multi-pose (>8) Pose2d[] renders compact points, summarizes count, and skips swerve vectors.
    let mut t = Tui::new();
    t.connect();
    let poses: Vec<(f64, f64, f64)> = (0..12).map(|i| (2.0 + i as f64 * 0.5, 3.0, 0.0)).collect();
    feed_raw_struct(
        &mut t,
        "Auto/Trajectory",
        "struct:Pose2d[]",
        pose2d_array_payload(&poses),
    );
    assert!(t.app.is_field_card("Auto/Trajectory"));
    t.pin_via_search("Trajectory");
    let baseline = braille_screen(&mut t);
    assert!(!baseline.is_empty());

    feed_raw_struct(
        &mut t,
        "Swerve/ModuleStates",
        "struct:SwerveModuleStates",
        swerve_payload(&[(0.3, 4.0), (-0.5, 4.0), (1.2, 4.0), (0.0, 4.0)]),
    );
    assert_eq!(
        braille_screen(&mut t),
        baseline,
        "Pose2d[] must never draw swerve module vectors"
    );

    t.key(KeyCode::Tab);
    t.key(KeyCode::Char('f'));
    let fv_text = t.text();
    assert!(fv_text.contains("12 poses"), "{fv_text}");
}

#[test]
fn conservative_field2d_handles_both_arrival_orders_and_rejects_bare_double3() {
    let mut t = Tui::new();
    t.connect();

    // Order 1: .type before Robot.
    t.feed(vec![
        ("SmartDashboard/Field/.type", NtValue::Str("Field2d".into())),
        (
            "SmartDashboard/Field/Robot",
            NtValue::DoubleArray(vec![3.0, 4.0, 90.0]),
        ),
    ]);
    assert!(t.app.is_field_card("SmartDashboard/Field/Robot"));
    assert!(t.app.field_reading("SmartDashboard/Field/Robot").is_some());

    // Order 2: Robot before .type.
    t.feed(vec![(
        "SmartDashboard/Field2/Robot",
        NtValue::DoubleArray(vec![3.0, 4.0, 45.0]),
    )]);
    assert!(!t.app.is_field_card("SmartDashboard/Field2/Robot"));
    t.feed(vec![(
        "SmartDashboard/Field2/.type",
        NtValue::Str("Field2d".into()),
    )]);
    assert!(t.app.is_field_card("SmartDashboard/Field2/Robot"));
    assert!(t.app.field_reading("SmartDashboard/Field2/Robot").is_some());

    // Bare double[3] without .type = "Field2d" stays a plain value card.
    t.feed(vec![(
        "SmartDashboard/Unrelated/Robot",
        NtValue::DoubleArray(vec![3.0, 4.0, 45.0]),
    )]);
    assert!(!t.app.is_field_card("SmartDashboard/Unrelated/Robot"));
    t.pin_via_search("Unrelated/Robot");
    assert_eq!(braille_chars(&t.text()), 0);
}

#[test]
fn field_view_scales_proportionally_and_pins_footer_on_compact_screen() {
    // Wide 200x50 viewport: popup must grow wider than the old fixed 96-col cap.
    let mut wide = Tui::with_size(200, 50);
    wide.connect();
    feed_pose2d(&mut wide, "Drive/Pose2d", 2.0, 4.0, 0.0);
    wide.pin_via_search("Drive/Pose2d");
    wide.key(KeyCode::Tab);
    wide.key(KeyCode::Char('f'));
    let wide_lines = wide.render();
    let top_border = wide_lines
        .iter()
        .find(|l| l.contains("FIELD VIEW"))
        .expect("FIELD VIEW top border");
    let left = top_border.find('┌').expect("left border");
    let right = top_border.rfind('┐').expect("right border");
    let popup_cols = top_border[left..right].chars().count() + 1;
    assert!(
        popup_cols > 96,
        "expected FieldView wider than 96 cols on 200x50, got {popup_cols}: {top_border}"
    );
    assert!(wide_lines.join("\n").contains("v card  f/Esc close"));

    // Compact 90x20 viewport: close hint must remain completely visible.
    let mut narrow = Tui::with_size(90, 20);
    narrow.connect();
    feed_pose2d(&mut narrow, "Drive/Pose2d", 2.0, 4.0, 0.0);
    narrow.pin_via_search("Drive/Pose2d");
    narrow.key(KeyCode::Tab);
    narrow.key(KeyCode::Char('f'));
    let narrow_text = narrow.text();
    assert!(
        narrow_text.contains("v card  f/Esc close"),
        "expected pinned footer on 90x20:\n{narrow_text}"
    );
}

#[test]
fn inspector_rejected_struct_schema_falls_back_to_leaves_and_hex() {
    let mut t = Tui::new();
    t.connect();
    let topic = t.app.store.ensure("odometry/bad_pose");
    topic.set_type_str(Some("struct:Pose2d".into()));
    topic.set_struct_schema("Pose2d{east:double, north:double, heading:double}".into());
    let bytes = vec![
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
    ];
    t.feed_owned(vec![("odometry/bad_pose".to_string(), NtValue::Raw(bytes))]);
    t.jump("odometry/bad_pose");
    let text = t.text();
    assert!(text.contains("<24 bytes>"), "{text}");
    assert!(text.contains("east"), "{text}");
    assert!(text.contains("north"), "{text}");
    assert!(text.contains("heading"), "{text}");
    assert!(text.contains("0000 11 22 33 44 55 66 77 88"), "{text}");
    assert!(
        !text.contains("translation.x") && !text.contains("rotation.value"),
        "rejected structSchema must not decode via canonical registry:\n{text}"
    );
    assert!(
        !text.contains(" = "),
        "rejected structSchema must fall back to leaves + hex, not key = value rows:\n{text}"
    );
}

#[test]
fn field_view_legend_ellipsizes_long_paths_and_caps_overlay_overflow() {
    // Long Pose3d topic path on 90x20: ellipsize path while preserving z:/theta: and degree sign.
    let mut narrow = Tui::with_size(90, 20);
    narrow.connect();
    let long_topic = "Robot/Subsystems/Vision/AprilTag/Estimated/CameraLeft/Pose3dLongTopicName";
    feed_raw_struct(
        &mut narrow,
        long_topic,
        "struct:Pose3d",
        pose3d_payload(2.5, 3.5, 1.25, 1.0, 0.0, 0.0, 0.0),
    );
    narrow.pin_via_search("Pose3dLongTopicName");
    narrow.key(KeyCode::Tab);
    narrow.key(KeyCode::Char('f'));
    assert_eq!(narrow.app.mode, Mode::FieldView);
    narrow.app.toasts.clear();
    let narrow_lines = narrow.render();
    let top_border = narrow_lines
        .iter()
        .find(|l| l.contains("FIELD VIEW"))
        .expect("FIELD VIEW top border");
    let left_col = top_border
        .chars()
        .position(|c| c == '┌')
        .expect("left border");
    let right_col = top_border
        .chars()
        .enumerate()
        .filter(|&(_, c)| c == '┐')
        .map(|(i, _)| i)
        .last()
        .expect("right border");
    let legend_row = narrow_lines
        .iter()
        .find(|l| l.contains("z: 1.25 m"))
        .expect("Pose3d legend row");
    assert_eq!(legend_row.chars().nth(left_col), Some('│'), "{legend_row}");
    assert_eq!(legend_row.chars().nth(right_col), Some('│'), "{legend_row}");
    let legend_inner: String = legend_row
        .chars()
        .skip(left_col + 1)
        .take(right_col - left_col - 1)
        .collect();
    assert!(
        legend_inner.contains("theta: 0.0\u{00b0}"),
        "{legend_inner}"
    );
    assert!(legend_inner.contains('…'), "{legend_inner}");
    assert!(
        legend_inner.contains("Pose3dLongTopicName"),
        "{legend_inner}"
    );

    // Pose2d non-3D readout also carries the degree symbol.
    let mut p2 = Tui::with_size(90, 20);
    p2.connect();
    feed_pose2d(&mut p2, "Drive/Pose2d", 2.0, 4.0, 0.0);
    p2.pin_via_search("Drive/Pose2d");
    p2.key(KeyCode::Tab);
    p2.key(KeyCode::Char('f'));
    let p2_text = p2.text();
    assert!(p2_text.contains("theta: 0.0\u{00b0}"), "{p2_text}");

    // >5 overlay members reserve the last legend row for `… +N more`.
    let mut ov = Tui::with_size(120, 36);
    ov.connect();
    let topics: Vec<String> = (0..6).map(|i| format!("Odom/Pose{i}")).collect();
    for (i, name) in topics.iter().enumerate() {
        feed_pose2d(&mut ov, name, 1.0 + i as f64, 2.0, 0.0);
    }
    ov.app.watchlist = topics
        .iter()
        .map(|n| MatrixSource::Topic(n.clone()))
        .collect();
    ov.app.config.field.overlay_topics = topics;
    assert_eq!(ov.app.watchlist_cells().len(), 1);
    ov.key(KeyCode::Tab);
    ov.key(KeyCode::Char('f'));
    assert_eq!(ov.app.mode, Mode::FieldView);
    let fv_text = ov.text();
    assert!(fv_text.contains("overlay (6 topics)"), "{fv_text}");
    assert!(fv_text.contains("… +2 more"), "{fv_text}");
    assert!(fv_text.contains("v card  f/Esc close"), "{fv_text}");
}

#[test]
fn field2d_type_revocation_reverts_robot_to_numeric_card() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![
        ("SmartDashboard/Field/.type", NtValue::Str("Field2d".into())),
        (
            "SmartDashboard/Field/Robot",
            NtValue::DoubleArray(vec![3.0, 4.0, 90.0]),
        ),
    ]);
    t.pin_via_search("Field/Robot");
    assert!(t.app.is_field_card("SmartDashboard/Field/Robot"));
    assert!(braille_chars(&t.text()) > 20);

    t.feed(vec![(
        "SmartDashboard/Field/.type",
        NtValue::Str("Other".into()),
    )]);
    assert!(!t.app.is_field_card("SmartDashboard/Field/Robot"));
    assert!(t.app.field_reading("SmartDashboard/Field/Robot").is_none());
    assert_eq!(braille_chars(&t.text()), 0);
}

// ---------------------------------------------------------------------------
// Wave C: UiSettings, Theme palettes/overrides, SettingsView, mouse support,
// and theme_gen FIELD_BG_CACHE invalidation
// ---------------------------------------------------------------------------

#[test]
fn ui_settings_defaults_roundtrip_and_clamping() {
    use crate::config::{Config, UiSettings};

    let d = UiSettings::default();
    assert_eq!(d.tree_width_pct, 35);
    assert_eq!(d.tree_height_pct, 70);
    assert_eq!(d.theme, "default");
    assert!(d.colors.is_empty());
    assert!(d.mouse);

    // Missing `ui` section deserializes cleanly to defaults.
    let minimal: Config = serde_json::from_str("{}").expect("empty config json");
    assert_eq!(minimal.ui, d);

    // Custom `ui` round-trips through serde_json.
    let mut cfg = Config::with_defaults();
    cfg.ui.tree_width_pct = 48;
    cfg.ui.tree_height_pct = 55;
    cfg.ui.theme = "colorblind".into();
    cfg.ui.colors.insert("amber".into(), "#E69F00".into());
    cfg.ui.mouse = false;
    let json = serde_json::to_string(&cfg).expect("serialize config");
    let decoded: Config = serde_json::from_str(&json).expect("deserialize config");
    assert_eq!(decoded.ui, cfg.ui);

    // Clamping bounds: width 20..=60, height 30..=85.
    let mut t = Tui::new();
    t.app.config.ui.tree_width_pct = 10;
    t.app.config.ui.tree_height_pct = 5;
    assert_eq!(t.app.clamped_tree_splits(), (20, 30));

    t.app.config.ui.tree_width_pct = 90;
    t.app.config.ui.tree_height_pct = 99;
    assert_eq!(t.app.clamped_tree_splits(), (60, 85));

    // Clamped split actually drives layout geometry.
    t.render();
    let wide_tree = t.app.layout.tree_area.width;
    let tall_tree = t.app.layout.tree_area.height;
    t.app.config.ui.tree_width_pct = 10;
    t.app.config.ui.tree_height_pct = 5;
    t.render();
    assert!(t.app.layout.tree_area.width < wide_tree);
    assert!(t.app.layout.tree_area.height < tall_tree);
}

#[test]
fn theme_palettes_overrides_and_aggregated_warn_toast() {
    use crate::app::ToastKind;
    use crate::config::UiSettings;
    use crate::ui::theme::Theme;
    use ratatui::style::Color;

    // Default palette preserves exact legacy semantic colors.
    let def = Theme::default_palette();
    assert_eq!(def.err, Color::Red);
    assert_eq!(def.ok, Color::Green);
    assert_eq!(def.cyan, Color::Cyan);
    assert_eq!(def.amber, Color::Rgb(0xFA, 0xBD, 0x2F));
    assert_eq!(def.bool_false, Color::Rgb(0xB8, 0x4A, 0x3A));

    // Colorblind palette uses Okabe-Ito hues with zero red/green collisions.
    let cb = Theme::colorblind_palette();
    assert_eq!(cb.robot_blue, Color::Rgb(0x56, 0xB4, 0xE9));
    assert_eq!(cb.robot_red, Color::Rgb(0xD5, 0x5E, 0x00));
    assert_eq!(cb.ok, Color::Rgb(0x00, 0x9E, 0x73));
    assert_eq!(cb.err, Color::Rgb(0xD5, 0x5E, 0x00));
    assert_ne!(cb.ok, cb.err);
    assert_ne!(cb.ok, cb.bool_false);
    assert_ne!(cb.robot_blue, cb.robot_red);
    assert_ne!(cb.field_blue, cb.field_red);
    assert_ne!(cb.err, Color::Red);
    assert_ne!(cb.ok, Color::Green);

    // Valid hex override applies cleanly with zero warnings.
    let mut ui = UiSettings {
        theme: "colorblind".into(),
        ..UiSettings::default()
    };
    ui.colors.insert("cyan".into(), "#112233".into());
    let (resolved, warnings) = Theme::from_settings(&ui);
    assert!(warnings.is_empty());
    assert_eq!(resolved.cyan, Color::Rgb(0x11, 0x22, 0x33));
    assert_eq!(resolved.ok, cb.ok);

    // Invalid theme, hex, unknown color key, and out-of-range splits emit ONE
    // aggregated Warn toast on reload_ui_settings(), return true, and wrap
    // visibly on screen without dropping later keys.
    let mut t = Tui::new();
    t.app.toasts.clear();
    assert!(
        !t.app.reload_ui_settings(),
        "default valid UI config must return false"
    );
    assert!(t.app.toasts.is_empty());

    t.app.config.ui.theme = "nonexistent".into();
    t.app.config.ui.colors.insert("ok".into(), "#ZZZZZZ".into());
    t.app
        .config
        .ui
        .colors
        .insert("bogus_slot".into(), "#010203".into());
    t.app.config.ui.tree_width_pct = 5;
    t.app.config.ui.tree_height_pct = 99;
    assert!(
        t.app.reload_ui_settings(),
        "invalid UI config must return true"
    );
    assert_eq!(t.app.toasts.len(), 1, "{:?}", t.app.toasts);
    assert_eq!(t.app.toasts[0].kind, ToastKind::Warn);
    let msg = &t.app.toasts[0].msg;
    assert!(msg.contains("nonexistent"), "{msg}");
    assert!(msg.contains("#ZZZZZZ"), "{msg}");
    assert!(msg.contains("bogus_slot"), "{msg}");
    assert!(msg.contains("tree_width_pct"), "{msg}");
    assert!(msg.contains("tree_height_pct"), "{msg}");

    let screen = t.text();
    assert!(screen.contains("nonexistent"), "{screen}");
    assert!(screen.contains("#ZZZZZZ"), "{screen}");
    assert!(screen.contains("bogus_slot"), "{screen}");
    assert!(screen.contains("tree_width_pct"), "{screen}");
    assert!(screen.contains("tree_height_pct"), "{screen}");
}

#[test]
fn settings_view_shows_ui_summary_link_diagnostic_and_scrolls_at_90x20() {
    use crate::config::SavedTarget;
    use std::time::{Duration, Instant};

    let mut t = Tui::with_size(90, 20);
    t.app.config.ui.theme = "colorblind".into();
    t.app.config.ui.mouse = false;
    t.app.config.ui.tree_width_pct = 40;
    t.app.config.ui.tree_height_pct = 65;
    t.app.config.ui.colors.insert("ok".into(), "#00AA88".into());
    assert!(!t.app.reload_ui_settings());
    t.app.config.saved_targets = (0..14)
        .map(|i| SavedTarget {
            name: format!("RobotTarget{i:02}"),
            ip: format!("10.99.86.{}", i + 2),
        })
        .collect();
    t.app.config.system.restart_cmd =
        "/usr/local/frc/bin/frcRunRobot.sh restart --with-a-very-long-flag-list-to-ellipsize"
            .into();
    t.app.last_link_diagnostic = Some((
        "tcp_refused".into(),
        "Connection refused on port 5810 by remote host with extra detail text".into(),
        Instant::now() - Duration::from_secs(12),
    ));

    t.app.mode = Mode::SettingsView;
    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("link:"), "{full}");
    assert!(full.contains("DISCONNECTED"), "{full}");
    assert!(full.contains("tcp_refused:"), "{full}");
    assert!(full.contains("ago)"), "{full}");
    assert!(full.contains("ui:"), "{full}");
    assert!(full.contains("theme=colorblind"), "{full}");
    assert!(full.contains("split=40% / 65%"), "{full}");
    assert!(full.contains("mouse=off"), "{full}");
    assert!(full.contains("overrides=1"), "{full}");
    assert!(
        full.contains("j/k scroll  [Esc] close"),
        "expected pinned footer:\n{full}"
    );
    // Border remains intact at 90x20 even with long restart_cmd/diagnostic.
    let top_row = lines
        .iter()
        .find(|l| l.contains("SETTINGS"))
        .expect("SETTINGS top border");
    let left_col = top_row.chars().position(|c| c == '┌').expect("left border");
    let right_col = top_row
        .chars()
        .enumerate()
        .filter(|&(_, c)| c == '┐')
        .map(|(i, _)| i)
        .last()
        .expect("right border");
    let footer_row = lines
        .iter()
        .find(|l| l.contains("j/k scroll  [Esc] close"))
        .expect("footer row");
    assert_eq!(footer_row.chars().nth(left_col), Some('│'), "{footer_row}");
    assert_eq!(footer_row.chars().nth(right_col), Some('│'), "{footer_row}");

    // Scrolling advances down to reveal later targets and system row while footer stays pinned.
    assert_eq!(t.app.settings_scroll, 0);
    for _ in 0..10 {
        t.key(KeyCode::Char('j'));
    }
    let scrolled_lines = t.render();
    let scrolled_full = scrolled_lines.join("\n");
    assert!(t.app.settings_scroll > 0);
    assert!(scrolled_full.contains("RobotTarget13"), "{scrolled_full}");
    assert!(scrolled_full.contains("system"), "{scrolled_full}");
    assert!(
        scrolled_full.contains("j/k scroll  [Esc] close"),
        "{scrolled_full}"
    );

    // Oversized scroll value clamps cleanly during render.
    t.app.settings_scroll = 999;
    let _ = t.render();
    assert!(t.app.settings_scroll < 999);

    let prev = t.app.settings_scroll;
    t.key(KeyCode::Char('k'));
    assert!(t.app.settings_scroll < prev);
}

#[test]
fn mouse_navigation_preset_pills_tree_fold_watchlist_wheel_and_modal_dismiss() {
    use crate::app::ToastKind;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let mouse = |kind: MouseEventKind, column: u16, row: u16| -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        }
    };
    let left_click = |col: u16, row: u16| mouse(MouseEventKind::Down(MouseButton::Left), col, row);

    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    seed_slot(&mut t, 1, "bringup", &["SmartDashboard/Battery Voltage"]);
    t.render();

    // Occupied preset pill [1] loads slot 1.
    let pill1 = t.app.layout.preset_pills[0].expect("pill 1 rect");
    t.app.handle_mouse(left_click(pill1.x, pill1.y));
    assert_eq!(t.app.active_preset, Some(0));
    assert_eq!(
        t.app.watchlist,
        vec![MatrixSource::Topic("SmartDashboard/Battery Voltage".into())]
    );

    // Empty preset pill [2] leaves slot 1 active and warns.
    t.app.toasts.clear();
    let pill2 = t.app.layout.preset_pills[1].expect("pill 2 rect");
    t.app.handle_mouse(left_click(pill2.x, pill2.y));
    assert_eq!(t.app.active_preset, Some(0));
    assert_eq!(t.app.toasts.len(), 1);
    assert_eq!(t.app.toasts[0].kind, ToastKind::Warn);

    // Tree click on `[+]` glyph (col = inner.x + 1) expands directory immediately.
    let tree_inner = t.app.layout.tree_inner;
    assert!(!t.app.expanded.contains("SmartDashboard"));
    t.app
        .handle_mouse(left_click(tree_inner.x + 1, tree_inner.y));
    assert!(t.app.expanded.contains("SmartDashboard"));

    // Re-click on focused directory label folds it.
    t.app
        .handle_mouse(left_click(tree_inner.x + 6, tree_inner.y));
    assert!(!t.app.expanded.contains("SmartDashboard"));

    // Clicking a directory label from another pane focuses & selects without folding.
    t.app.focus = Focus::Watchlist;
    t.app
        .handle_mouse(left_click(tree_inner.x + 6, tree_inner.y));
    assert_eq!(t.app.focus, Focus::Tree);
    assert_eq!(t.app.tree_cursor, 0);
    assert!(!t.app.expanded.contains("SmartDashboard"));

    // Clicking a topic row selects it without folding.
    t.app
        .handle_mouse(left_click(tree_inner.x + 1, tree_inner.y)); // expand SmartDashboard
    t.render();
    t.app
        .handle_mouse(left_click(tree_inner.x + 6, tree_inner.y + 1));
    assert_eq!(t.app.tree_cursor, 1);
    assert!(t.app.expanded.contains("SmartDashboard"));

    // Watchlist card click selects card 1.
    t.app
        .watchlist
        .push(MatrixSource::Topic("SmartDashboard/kP".into()));
    t.render();
    let card1 = t
        .app
        .layout
        .watchlist_card_rects
        .iter()
        .find(|(idx, _)| *idx == 1)
        .expect("card 1 rect")
        .1;
    t.app.handle_mouse(left_click(card1.x + 1, card1.y + 1));
    assert_eq!(t.app.focus, Focus::Watchlist);
    assert_eq!(t.app.watchlist_cursor, 1);

    // Wheel scroll moves watchlist cursor up and tree cursor down.
    let watch_area = t.app.layout.watchlist_area;
    t.app.handle_mouse(mouse(
        MouseEventKind::ScrollUp,
        watch_area.x + 1,
        watch_area.y + 1,
    ));
    assert_eq!(t.app.watchlist_cursor, 0);

    let tree_area = t.app.layout.tree_area;
    t.app.tree_cursor = 0;
    t.app.handle_mouse(mouse(
        MouseEventKind::ScrollDown,
        tree_area.x + 1,
        tree_area.y + 1,
    ));
    assert_eq!(t.app.tree_cursor, 3);

    // SettingsView wheel scrolls settings_scroll; click inside keeps modal open;
    // click outside dismisses AND swallows click without touching background pane.
    t.app.config.saved_targets = (0..36)
        .map(|i| crate::config::SavedTarget {
            name: format!("Target{i:02}"),
            ip: format!("10.99.86.{}", i + 2),
        })
        .collect();
    t.app.focus = Focus::Tree;
    t.app.settings_scroll = 0;
    t.app.mode = Mode::SettingsView;
    t.render();
    let ov = t.app.layout.overlay_rect.expect("overlay rect");
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, ov.x + 2, ov.y + 2));
    assert_eq!(t.app.settings_scroll, 1);
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollUp, ov.x + 2, ov.y + 2));
    assert_eq!(t.app.settings_scroll, 0);
    t.app.handle_mouse(left_click(ov.x + 2, ov.y + 2));
    assert_eq!(t.app.mode, Mode::SettingsView);

    // Pick a point inside watchlist_area but strictly outside overlay_rect.
    let outside_x = watch_area.x + watch_area.width.saturating_sub(2);
    let outside_y = watch_area.y + 2;
    assert!(
        outside_x >= ov.x + ov.width || outside_y < ov.y,
        "expected outside click point ({outside_x}, {outside_y}) outside {ov:?}"
    );
    t.app.handle_mouse(left_click(outside_x, outside_y));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(
        t.app.focus,
        Focus::Tree,
        "dismiss click must not focus background watchlist pane"
    );
}

#[test]
fn theme_gen_change_invalidates_field_bg_cache_wall_color() {
    use crate::ui::theme::Theme;
    use ratatui::style::Color;

    let mut t = Tui::new();
    t.connect();
    feed_pose2d(&mut t, "Drive/Pose2d", 2.0, 4.0, 0.0);
    t.pin_via_search("Drive/Pose2d");
    t.render();

    let old_perim = Theme::default_palette().field_perimeter;
    let new_perim = Color::Rgb(0x12, 0xAB, 0x34);
    let has_fg = |buf: &ratatui::buffer::Buffer, c: Color| {
        buf.content.iter().any(|cell| {
            cell.fg == c
                && cell
                    .symbol()
                    .chars()
                    .any(|ch| ('\u{2800}'..='\u{28FF}').contains(&ch))
        })
    };
    assert!(
        has_fg(t.term.backend().buffer(), old_perim),
        "expected cached field perimeter color in braille buffer"
    );

    let prev_gen = t.app.theme_gen;
    t.app
        .config
        .ui
        .colors
        .insert("field_perimeter".into(), "#12AB34".into());
    t.app.reload_ui_settings();
    assert_ne!(t.app.theme_gen, prev_gen);

    t.render();
    assert!(
        has_fg(t.term.backend().buffer(), new_perim),
        "expected updated field perimeter color after theme_gen bump"
    );
    assert!(
        !has_fg(t.term.backend().buffer(), old_perim),
        "stale cached field perimeter color should be replaced"
    );
}

#[test]
fn settings_view_scroll_jumps_diagnostics_theme_summary_and_zero_size() {
    use crate::config::SavedTarget;
    use std::time::{Duration, Instant};

    let mut t = Tui::with_size(90, 20);
    t.app.config.saved_targets = (0..18)
        .map(|i| SavedTarget {
            name: format!("LongRobotTargetName{i:02}"),
            ip: format!("10.99.86.{}", i + 2),
        })
        .collect();
    t.app.mode = Mode::SettingsView;

    // Batched `G` before first render clamps on render so subsequent `k`
    // steps back from max_scroll rather than remaining at usize::MAX - 1.
    t.key(KeyCode::Char('G'));
    assert_eq!(t.app.settings_scroll, usize::MAX);
    let _ = t.render();
    let max_scroll = t.app.settings_max_scroll.expect("settings_max_scroll set");
    assert!(max_scroll > 0);
    assert_eq!(t.app.settings_scroll, max_scroll);
    t.key(KeyCode::Char('k'));
    assert_eq!(t.app.settings_scroll, max_scroll - 1);

    // `g` jumps to top, `G` jumps to bottom, `Esc` resets scroll & max_scroll.
    t.key(KeyCode::Char('g'));
    assert_eq!(t.app.settings_scroll, 0);
    t.key(KeyCode::Char('G'));
    assert_eq!(t.app.settings_scroll, max_scroll);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.settings_scroll, 0);
    assert_eq!(t.app.settings_max_scroll, None);

    // Empty detail omits dangling colon/space while preserving age suffix.
    t.app.connected = true;
    t.app.config.ui.theme = "".into();
    t.app.last_link_diagnostic = Some((
        "timeout".into(),
        "".into(),
        Instant::now() - Duration::from_secs(5),
    ));
    t.app.mode = Mode::SettingsView;
    let empty_detail_text = t.text();
    assert!(
        empty_detail_text.contains("CONNECTED"),
        "{empty_detail_text}"
    );
    assert!(
        empty_detail_text.contains("timeout ("),
        "{empty_detail_text}"
    );
    assert!(
        !empty_detail_text.contains("timeout:"),
        "{empty_detail_text}"
    );
    assert!(empty_detail_text.contains("ago)"), "{empty_detail_text}");
    assert!(
        empty_detail_text.contains("theme=default  "),
        "{empty_detail_text}"
    );

    // Invalid theme name and ignored color overrides are reported distinctly,
    // and tight diagnostic budget still preserves the `ago)` age suffix.
    let mut narrow = Tui::with_size(50, 20);
    narrow.app.config.ui.theme = "neon".into();
    narrow
        .app
        .config
        .ui
        .colors
        .insert("ok".into(), "#00AA88".into());
    narrow
        .app
        .config
        .ui
        .colors
        .insert("bad".into(), "xyz".into());
    narrow
        .app
        .config
        .ui
        .colors
        .insert("nope".into(), "#112233".into());
    assert!(narrow.app.reload_ui_settings());
    narrow.app.last_link_diagnostic = Some((
        "very_long_error_category_name_here".into(),
        "extra detail that cannot fit".into(),
        Instant::now() - Duration::from_secs(7),
    ));
    narrow.app.mode = Mode::SettingsView;
    let narrow_text = narrow.text();
    assert!(narrow_text.contains("ago)"), "{narrow_text}");
    assert!(
        narrow_text.contains("theme=default (from 'neon')"),
        "{narrow_text}"
    );

    let mut wide = Tui::with_size(100, 20);
    wide.app.config.ui = narrow.app.config.ui.clone();
    assert!(wide.app.reload_ui_settings());
    wide.app.mode = Mode::SettingsView;
    let wide_text = wide.text();
    assert!(
        wide_text.contains("theme=default (from 'neon')"),
        "{wide_text}"
    );
    assert!(wide_text.contains("overrides=1 (2 ignored)"), "{wide_text}");

    // Zero-size terminal renders SettingsView and Edit safely without panicking.
    let mut zero = Tui::with_size(0, 0);
    zero.app.mode = Mode::SettingsView;
    let _ = zero.render();
    zero.app.mode = Mode::Edit;
    let _ = zero.render();
    assert_eq!(zero.app.layout.overlay_rect.expect("edit rect").height, 0);

    // Short terminal clamps Edit overlay height to terminal height.
    let mut short = Tui::with_size(80, 3);
    short.app.mode = Mode::Edit;
    let _ = short.render();
    let edit_rect = short.app.layout.overlay_rect.expect("edit rect");
    assert_eq!(edit_rect.height, 3);
    assert_eq!(edit_rect.y, 0);
}

#[test]
fn mouse_edge_cases_opt_out_zero_size_deep_indent_modal_wheels_and_dismiss() {
    use crate::app::{PromptKind, TREE_INDENT_MAX};
    use crate::config::SavedTarget;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let mouse = |kind: MouseEventKind, column: u16, row: u16| -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        }
    };
    let left_click = |col: u16, row: u16| mouse(MouseEventKind::Down(MouseButton::Left), col, row);

    // Zero-size terminal and empty tree/watchlist handle mouse safely.
    let mut zero = Tui::with_size(0, 0);
    let _ = zero.render();
    assert_eq!(zero.app.handle_mouse(left_click(0, 0)), UiAction::None);
    assert_eq!(
        zero.app
            .handle_mouse(mouse(MouseEventKind::ScrollDown, 0, 0)),
        UiAction::None
    );

    let mut empty = Tui::new();
    let _ = empty.render();
    let ti = empty.app.layout.tree_inner;
    let wi = empty.app.layout.watchlist_area;
    assert_eq!(
        empty.app.handle_mouse(left_click(ti.x, ti.y)),
        UiAction::None
    );
    assert_eq!(
        empty
            .app
            .handle_mouse(mouse(MouseEventKind::ScrollDown, ti.x, ti.y)),
        UiAction::None
    );
    assert_eq!(
        empty
            .app
            .handle_mouse(mouse(MouseEventKind::ScrollDown, wi.x + 1, wi.y + 1)),
        UiAction::None
    );

    // ui.mouse = false ignores all mouse events completely.
    let mut disabled = Tui::new();
    disabled.connect();
    disabled.feed_battery();
    seed_slot(
        &mut disabled,
        1,
        "bringup",
        &["SmartDashboard/Battery Voltage"],
    );
    disabled.app.config.ui.mouse = false;
    disabled.render();
    let pill1 = disabled.app.layout.preset_pills[0].expect("pill 1");
    let watch_area = disabled.app.layout.watchlist_area;
    disabled.app.handle_mouse(left_click(pill1.x, pill1.y));
    assert_eq!(disabled.app.active_preset, None);
    disabled
        .app
        .handle_mouse(left_click(watch_area.x + 2, watch_area.y + 2));
    assert_eq!(disabled.app.focus, Focus::Tree);
    disabled.app.mode = Mode::SettingsView;
    disabled.render();
    disabled.app.handle_mouse(left_click(0, 0));
    assert_eq!(disabled.app.mode, Mode::SettingsView);

    // Non-left clicks and drag/move events are ignored.
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.app.config.ui.tree_width_pct = 50;
    t.render();
    let wa = t.app.layout.watchlist_area;
    for kind in [
        MouseEventKind::Down(MouseButton::Right),
        MouseEventKind::Down(MouseButton::Middle),
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Moved,
    ] {
        assert_eq!(
            t.app.handle_mouse(mouse(kind, wa.x + 2, wa.y + 2)),
            UiAction::None
        );
        assert_eq!(t.app.focus, Focus::Tree);
    }

    // Deep nesting (depth > 16) clamps glyph hit-testing to TREE_INDENT_MAX.
    let segs: Vec<String> = (0..20).map(|i| format!("d{i:02}")).collect();
    let deep_topic = format!("{}/leaf", segs.join("/"));
    t.feed_owned(vec![(deep_topic, NtValue::Double(1.0))]);
    let mut prefix = String::new();
    for seg in &segs[..19] {
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(seg);
        t.app.expanded.insert(prefix.clone());
    }
    let last_dir = segs.join("/");
    assert!(!t.app.expanded.contains(&last_dir));
    t.render();
    let row_idx = t
        .app
        .with_tree_rows(|rows| rows.iter().position(|r| r.path == last_dir))
        .expect("deep dir row");
    t.app.tree_cursor = row_idx;
    t.render();
    let rel_row = row_idx - t.app.layout.tree_scroll_start;
    let tree_inner = t.app.layout.tree_inner;
    let glyph_col = tree_inner.x + TREE_INDENT_MAX as u16 + 1;
    let row_y = tree_inner.y + rel_row as u16;
    // Leave Tree focus without re-rendering so only `on_glyph` (not
    // `reclick_dir`) can expand the deeply indented directory.
    t.app.focus = Focus::Watchlist;
    t.app.handle_mouse(left_click(glyph_col, row_y));
    assert!(t.app.expanded.contains(&last_dir));

    // Wheel scrolling works in Search, Palette, PickTarget, PickPreset, Connect.
    t.key(KeyCode::Char('/'));
    t.app.search_cursor = 0;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, 10, 10));
    assert_eq!(t.app.search_cursor, 1);
    t.app.handle_mouse(mouse(MouseEventKind::ScrollUp, 10, 10));
    assert_eq!(t.app.search_cursor, 0);
    t.key(KeyCode::Esc);

    t.key(KeyCode::Char(':'));
    t.app.palette_cursor = 0;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, 10, 10));
    assert_eq!(t.app.palette_cursor, 1);
    t.app.handle_mouse(mouse(MouseEventKind::ScrollUp, 10, 10));
    assert_eq!(t.app.palette_cursor, 0);
    t.key(KeyCode::Esc);

    t.app.config.saved_targets = vec![
        SavedTarget {
            name: "A".into(),
            ip: "127.0.0.1:5810".into(),
        },
        SavedTarget {
            name: "B".into(),
            ip: "10.99.86.2".into(),
        },
    ];
    t.app.mode = Mode::PickTarget;
    t.app.picker_cursor = 0;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, 10, 10));
    assert_eq!(t.app.picker_cursor, 1);
    t.app.handle_mouse(mouse(MouseEventKind::ScrollUp, 10, 10));
    assert_eq!(t.app.picker_cursor, 0);

    seed_slot(&mut t, 1, "one", &["SmartDashboard/Battery Voltage"]);
    seed_slot(&mut t, 2, "two", &["SmartDashboard/kP"]);
    t.app.mode = Mode::PickPreset;
    t.app.picker_cursor = 0;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, 10, 10));
    assert_eq!(t.app.picker_cursor, 1);
    t.app.handle_mouse(mouse(MouseEventKind::ScrollUp, 10, 10));
    assert_eq!(t.app.picker_cursor, 0);

    t.app.mode = Mode::Connect;
    t.app.connect_cursor = 0;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, 10, 10));
    assert_eq!(t.app.connect_cursor, 1);
    t.app.handle_mouse(mouse(MouseEventKind::ScrollUp, 10, 10));
    assert_eq!(t.app.connect_cursor, 0);
    t.key(KeyCode::Esc);

    // Click-outside dismisses and swallows click on Edit, Prompt, ConfirmClearPreset, FieldView.
    t.app.focus = Focus::Tree;
    t.app.edit_topic = Some("SmartDashboard/Battery Voltage".into());
    t.app.mode = Mode::Edit;
    t.render();
    let edit_ov = t.app.layout.overlay_rect.expect("edit overlay");
    assert!(edit_ov.y > 0);
    t.app.handle_mouse(left_click(wa.x + 2, 1));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, Focus::Tree);

    t.app.prompt_kind = PromptKind::AddTarget;
    t.app.mode = Mode::Prompt;
    t.render();
    t.app.handle_mouse(left_click(wa.x + 2, 1));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, Focus::Tree);

    t.app.clear_preset_slot = Some(0);
    t.app.mode = Mode::ConfirmClearPreset;
    t.render();
    t.app.handle_mouse(left_click(wa.x + 2, 1));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, Focus::Tree);

    feed_pose2d(&mut t, "Drive/Pose2d", 2.0, 4.0, 0.0);
    t.app.watchlist = vec![MatrixSource::Topic("Drive/Pose2d".into())];
    t.app.field_view = Some("Drive/Pose2d".into());
    t.app.mode = Mode::FieldView;
    t.render();
    let fv_ov = t.app.layout.overlay_rect.expect("field view overlay");
    assert!(fv_ov.x > 0 || fv_ov.y > 0);
    t.app.handle_mouse(left_click(0, 0));
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.focus, Focus::Watchlist);
}

// ---------------------------------------------------------------------------
// PR #5: editing, chooser, value view, sanitization, tree/watchlist ergonomics
// ---------------------------------------------------------------------------

#[test]
fn palette_harness_queries_rank_exact_commands_first() {
    use crate::app::{Command, COMMANDS};

    assert_eq!(COMMANDS[0].0, Command::SettingsOpen);
    assert_eq!(COMMANDS[1].0, Command::SettingsView);
    assert_eq!(COMMANDS[16].0, Command::CopyTopicValue);
    assert_eq!(COMMANDS[17].0, Command::TreeCollapseAll);
    assert_eq!(COMMANDS[18].0, Command::TreeExpandAll);
    assert_eq!(COMMANDS[19].0, Command::TreeToggleInternal);
    assert_eq!(COMMANDS[20].0, Command::SettingsSetEditor);
    assert_eq!(COMMANDS[21].0, Command::ThemeMenu);
    assert_eq!(COMMANDS[22].0, Command::SettingsTable);

    let cases = [
        ("clear", Command::WatchlistClear),
        ("recon", Command::ReconnectNt),
        ("add", Command::SettingsAddTarget),
        ("remove", Command::SettingsRemoveTarget),
        ("save", Command::WatchlistSavePreset),
        ("restart", Command::RestartRobotCode),
        ("togglepose", Command::FieldTogglePoseView),
        ("toggle pose", Command::FieldTogglePoseView),
        ("set", Command::SettingsOpen),
        ("set editor", Command::SettingsSetEditor),
        ("theme", Command::ThemeMenu),
        ("settings table", Command::SettingsTable),
        ("table", Command::SettingsTable),
    ];

    for (query, expected) in cases {
        let mut t = Tui::new();
        t.key(KeyCode::Char(':'));
        assert_eq!(t.app.mode, Mode::Palette);
        t.type_str(query);
        let top_idx = *t
            .app
            .palette_matches
            .first()
            .unwrap_or_else(|| panic!("no palette match for {query:?}"));
        assert_eq!(
            COMMANDS[top_idx].0, expected,
            "query {query:?} ranked {} instead of {expected:?}",
            COMMANDS[top_idx].1
        );
    }
}

#[test]
fn text_input_editing_cursor_shortcuts_select_all_utf8_and_ctrl_c() {
    use crate::app::text_input::TextInput;

    let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);

    let mut ti = TextInput::new();
    ti.set("ω°→".into());
    assert_eq!(ti.as_str(), "ω°→");
    ti.handle_key(key(KeyCode::Left));
    ti.handle_key(key(KeyCode::Char('x')));
    assert_eq!(ti.as_str(), "ω°x→");
    ti.handle_key(ctrl('a'));
    ti.handle_key(key(KeyCode::Delete));
    assert_eq!(ti.as_str(), "°x→");
    ti.handle_key(ctrl('e'));
    ti.handle_key(key(KeyCode::Backspace));
    assert_eq!(ti.as_str(), "°x");
    ti.set("alpha beta gamma".into());
    ti.handle_key(ctrl('w'));
    assert_eq!(ti.as_str(), "alpha beta ");
    ti.handle_key(ctrl('a'));
    ti.handle_key(key(KeyCode::Right));
    ti.handle_key(key(KeyCode::Right));
    ti.handle_key(ctrl('k'));
    assert_eq!(ti.as_str(), "al");
    ti.handle_key(ctrl('u'));
    assert!(ti.is_empty());

    // Edit select_all: untouched Enter is a no-op; typing replaces.
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();
    t.jump("kp");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    assert!(t.app.edit_input.select_all);
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.key(KeyCode::Char('e'));
    assert!(t.app.edit_input.select_all);
    t.type_str("0.25");
    assert!(!t.app.edit_input.select_all);
    assert_eq!(t.app.edit_input.as_str(), "0.25");
    t.app.handle_key(ctrl('c'));
    assert_eq!(t.app.mode, Mode::Normal);

    // Ctrl+C closes all modals without quitting.
    t.key(KeyCode::Char('/'));
    assert_eq!(t.app.mode, Mode::Search);
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.key(KeyCode::Char('c'));
    assert_eq!(t.app.mode, Mode::Connect);
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.key(KeyCode::Char(':'));
    assert_eq!(t.app.mode, Mode::Palette);
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.app.mode = Mode::Prompt;
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.app.mode = Mode::PickOption;
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    t.app.mode = Mode::ValueView;
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
}

#[test]
fn edit_prefills_full_f64_precision_and_supports_bool_shorthand() {
    use crate::app::parse_value;
    use riont_store::store::NtType;

    let mut t = Tui::new();
    t.connect();
    let precise = 0.123456789012345_f64;
    t.feed(vec![("SmartDashboard/FineGain", NtValue::Double(precise))]);
    t.jump("FineGain");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    assert_eq!(t.app.edit_input.as_str(), precise.to_string());
    assert!(t.app.edit_input.select_all);
    // Untouched Enter must not republish.
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);

    // Boolean shorthand works with hint == Some(Boolean).
    for truthy in ["t", "T", "1", "on", "ON", "yes", "Yes", "true"] {
        assert_eq!(
            parse_value(truthy, Some(NtType::Boolean)),
            Ok(NtValue::Boolean(true)),
            "{truthy}"
        );
    }
    for falsy in ["f", "F", "0", "off", "OFF", "no", "No", "false"] {
        assert_eq!(
            parse_value(falsy, Some(NtType::Boolean)),
            Ok(NtValue::Boolean(false)),
            "{falsy}"
        );
    }
    // Without Boolean hint, shorthand must NOT coerce to Boolean.
    assert_eq!(parse_value("t", None), Ok(NtValue::Str("t".into())));
    assert_eq!(parse_value("on", None), Ok(NtValue::Str("on".into())));
    assert_eq!(parse_value("yes", None), Ok(NtValue::Str("yes".into())));
    assert_eq!(parse_value("1", None), Ok(NtValue::Int(1)));
    assert_eq!(parse_value("0", None), Ok(NtValue::Int(0)));
}

#[test]
fn sendable_chooser_pick_option_modal_trigger_scroll_publish_and_cancel() {
    let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let mut t = Tui::with_size(90, 20);
    t.connect();
    let opts: Vec<String> = (0..25).map(|i| format!("AutoRoutine_{i:02}")).collect();
    t.feed(vec![
        (
            "SmartDashboard/Auto Mode/.type",
            NtValue::Str("String Chooser".into()),
        ),
        (
            "SmartDashboard/Auto Mode/options",
            NtValue::StringArray(opts.clone()),
        ),
        (
            "SmartDashboard/Auto Mode/selected",
            NtValue::Str("AutoRoutine_02".into()),
        ),
        (
            "SmartDashboard/Auto Mode/active",
            NtValue::Str("AutoRoutine_02".into()),
        ),
    ]);

    // Jump to selected topic (no space: space toggles pin in Search).
    t.jump("selected");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::PickOption);
    assert_eq!(t.app.chooser_cursor, 2);
    let text = t.text();
    assert!(text.contains("SELECT OPTION"), "{text}");
    assert!(text.contains("(active)"), "{text}");
    assert!(
        text.contains("j/k move  [Enter] set  [Esc] cancel"),
        "{text}"
    );

    // Scrolling with G brings the last option on screen with footer pinned.
    t.key(KeyCode::Char('G'));
    assert_eq!(t.app.chooser_cursor, 24);
    let scrolled = t.text();
    assert!(scrolled.contains("AutoRoutine_24"), "{scrolled}");
    assert!(
        scrolled.contains("j/k move  [Enter] set  [Esc] cancel"),
        "{scrolled}"
    );

    // Enter publishes to <dir>/selected.
    let action = t.key(KeyCode::Enter);
    match action {
        UiAction::Client(ClientCommand::Publish { topic, value, .. }) => {
            assert_eq!(topic, "SmartDashboard/Auto Mode/selected");
            assert_eq!(value, NtValue::Str("AutoRoutine_24".into()));
        }
        other => panic!("expected Publish, got {other:?}"),
    }
    assert_eq!(t.app.mode, Mode::Normal);

    // Folder row: Enter folds/expands (does NOT open picker), `e` opens picker.
    let dir_idx = t
        .app
        .with_tree_rows(|rows| {
            rows.iter()
                .position(|r| !r.is_topic && r.path == "SmartDashboard/Auto Mode")
        })
        .expect("chooser folder row");
    t.app.tree_cursor = dir_idx;
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::PickOption);

    // Esc cancels without publishing; Ctrl+C cancels without quitting.
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::PickOption);
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
}

#[test]
fn value_view_json_struct_hex_scroll_clamp_and_close() {
    let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let mut t = Tui::with_size(90, 20);
    t.connect();

    // JSON pretty print with 2-space indentation.
    let raw_json = r#"{"alpha":1,"nested":{"b":true,"c":[1,2,3,4,5,6,7,8]}}"#;
    t.feed(vec![(
        "SmartDashboard/Config",
        NtValue::Json(raw_json.into()),
    )]);
    t.jump("Config");
    t.key(KeyCode::Char('i'));
    assert_eq!(t.app.mode, Mode::ValueView);
    let json_text = t.text();
    assert!(json_text.contains("VALUE — "), "{json_text}");
    assert!(json_text.contains("  \"alpha\": 1"), "{json_text}");
    assert!(
        json_text.contains("j/k scroll  y copy  i/Esc close"),
        "{json_text}"
    );
    // G clamps on render and k steps back by 1.
    t.key(KeyCode::Char('G'));
    let _ = t.render();
    let max_scroll = t.app.value_view_max_scroll.expect("value_view_max_scroll");
    assert!(max_scroll > 0);
    assert_eq!(t.app.value_view_scroll, max_scroll);
    t.key(KeyCode::Char('k'));
    assert_eq!(t.app.value_view_scroll, max_scroll - 1);
    // Close via i, Esc, q, Ctrl+C without quitting.
    assert_eq!(t.key(KeyCode::Char('i')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    t.key(KeyCode::Char('i'));
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    t.key(KeyCode::Char('i'));
    assert_eq!(t.key(KeyCode::Char('q')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    t.key(KeyCode::Char('i'));
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);

    // struct:* Raw > 64 bytes shows dynamic decoded fields AND full hex past 0x40.
    let mut bytes = Vec::with_capacity(80);
    bytes.extend_from_slice(&1.25_f64.to_le_bytes());
    bytes.extend_from_slice(&[0xAB; 72]);
    t.app.store.schemas.insert(
        "struct:TestBlob".into(),
        riont_store::schema::parse_wpilib_schema("double val").expect("valid schema"),
    );
    let td = t.app.store.ensure("Test/Blob");
    td.type_str = Some("struct:TestBlob".into());
    t.feed_owned(vec![("Test/Blob".into(), NtValue::Raw(bytes))]);
    t.jump("Test/Blob");
    t.key(KeyCode::Char('i'));
    let top_text = t.text();
    assert!(top_text.contains("Raw bytes (80):"), "{top_text}");
    t.key(KeyCode::Char('G'));
    let bot_text = t.text();
    assert!(
        bot_text.contains("0048 ab ab ab ab ab ab ab ab"),
        "{bot_text}"
    );
}

#[test]
fn internal_topic_filter_collapse_expand_all_and_copy_value() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![
        ("/.schema/struct:Demo", NtValue::Raw(vec![1, 2, 3])),
        (
            "SmartDashboard/Auto Mode/.type",
            NtValue::Str("String Chooser".into()),
        ),
        ("SmartDashboard/Speed", NtValue::Double(2.5)),
    ]);

    assert!(!t.app.hide_internal_topics);
    assert!(t.app.store.topics.contains_key("/.schema/struct:Demo"));
    assert!(t
        .app
        .store
        .topics
        .contains_key("SmartDashboard/Auto Mode/.type"));

    // Toggle internal topics hidden.
    t.key(KeyCode::Char(':'));
    t.type_str("internal");
    t.key(KeyCode::Enter);
    assert!(t.app.hide_internal_topics);

    // Expand all -> internal topics remain hidden in tree.
    t.key(KeyCode::Char(':'));
    t.type_str("expand all");
    t.key(KeyCode::Enter);
    let expanded = t.text();
    assert!(expanded.contains("Speed"), "{expanded}");
    assert!(!expanded.contains(".schema"), "{expanded}");
    assert!(!expanded.contains(".type"), "{expanded}");

    // Hidden from search and glob expansion too.
    t.key(KeyCode::Char('/'));
    t.type_str(".schema");
    assert!(t.app.search_matches.is_empty());
    t.key(KeyCode::Esc);
    t.app.watchlist = vec![MatrixSource::Glob("SmartDashboard".into())];
    t.app.bump_watchlist_gen();
    t.app.with_watchlist_grouped(|g| {
        assert!(!g.iter().any(|(name, _)| name.ends_with("/.type")));
    });

    // Toggle internal topics visible again.
    t.key(KeyCode::Char(':'));
    t.type_str("internal");
    t.key(KeyCode::Enter);
    assert!(!t.app.hide_internal_topics);
    t.key(KeyCode::Char(':'));
    t.type_str("expand all");
    t.key(KeyCode::Enter);
    let shown = t.text();
    assert!(
        shown.contains(".schema") || shown.contains(".type"),
        "{shown}"
    );

    // Collapse all folds everything.
    t.key(KeyCode::Char(':'));
    t.type_str("collapse all");
    t.key(KeyCode::Enter);
    assert!(t.app.expanded.is_empty());
    assert!(t
        .app
        .with_tree_rows(|rows| rows.iter().all(|r| !r.is_topic)));
    let collapsed = t.text();
    assert!(collapsed.contains("[+] SmartDashboard (2)"), "{collapsed}");
    assert!(collapsed.contains("[+] .schema (1)"), "{collapsed}");

    // CopyTopicValue via palette does not panic and emits a clear toast.
    t.jump("Speed");
    t.app.toasts.clear();
    t.key(KeyCode::Char(':'));
    t.type_str("copy value");
    t.key(KeyCode::Enter);
    let toasts = t.toast_text();
    assert!(
        toasts.contains("copied") || toasts.contains("clipboard"),
        "{toasts}"
    );
}

#[test]
fn sanitize_inline_and_multiline_strip_escapes_and_borrow_clean_utf8() {
    use crate::ui::sanitize::{sanitize_inline, sanitize_multiline};
    use std::borrow::Cow;

    assert!(matches!(
        sanitize_inline("hello ° … ω →"),
        Cow::Borrowed("hello ° … ω →")
    ));
    assert!(matches!(
        sanitize_multiline("line1\nline2 °"),
        Cow::Borrowed("line1\nline2 °")
    ));

    let dirty =
        "a\x1b[31mRED\x1b[0m\u{009B}2Jb\x1b]0;title\x07c\x1b]52;c;abc\x1b\\d\r\n\te\u{0085}f";
    assert_eq!(sanitize_inline(dirty), "aREDbcd   ef");
    assert_eq!(sanitize_multiline(dirty), "aREDbcd\nef");

    // End-to-end render contains no ESC bytes.
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![(
        "SmartDashboard/\x1b[31mBadName\x1b[0m",
        NtValue::Str("\x1b]0;pwn\x07EVIL\x1b[2J".into()),
    )]);
    t.jump("BadName");
    let rendered = t.text();
    assert!(rendered.contains("BadName"), "{rendered}");
    assert!(rendered.contains("EVIL"), "{rendered}");
    assert!(!rendered.contains('\x1b'), "{rendered:?}");
}

#[test]
fn tree_shows_child_counts_and_glob_pin_star_before_bracket() {
    let mut t = Tui::new();
    t.connect();
    t.feed_battery();

    let initial = t.text();
    assert!(initial.contains("[+] SmartDashboard (2)"), "{initial}");

    // Pin SmartDashboard folder (row 0 in sorted tree).
    t.key(KeyCode::Char(' '));
    let lines = t.render();
    let dir_line = lines
        .iter()
        .find(|l| l.contains("SmartDashboard"))
        .expect("SmartDashboard dir line");
    assert!(
        dir_line.contains("> * [+] SmartDashboard (2)"),
        "{dir_line}"
    );

    // Search keeps `* ` on the selected pinned row too (no space: space toggles pin).
    t.key(KeyCode::Char('/'));
    t.type_str("Battery");
    let search_lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("search overlay");
    let sel_line = search_lines[ov.y as usize..(ov.y + ov.height) as usize]
        .iter()
        .find(|l| l.contains("Battery Voltage"))
        .expect("search match line");
    assert!(
        sel_line.contains("* SmartDashboard/Battery Voltage"),
        "{sel_line}"
    );
}

#[test]
fn watchlist_jk_reorder_skips_empty_globs_and_collapsed_overlays_and_r_reveals() {
    let mut t = Tui::new();
    t.connect();
    t.feed(vec![
        ("Drive/A", NtValue::Double(1.0)),
        ("Drive/B", NtValue::Double(2.0)),
    ]);
    feed_pose2d(&mut t, "Drive/Pose1", 1.0, 2.0, 0.0);
    feed_pose2d(&mut t, "Drive/Pose2", 3.0, 4.0, 0.0);
    t.app.watchlist = vec![
        MatrixSource::Topic("Drive/A".into()),
        MatrixSource::Glob("Empty/*".into()),
        MatrixSource::Topic("Drive/Pose1".into()),
        MatrixSource::Topic("Drive/Pose2".into()),
        MatrixSource::Topic("Drive/B".into()),
    ];
    t.app.config.field.overlay_topics = vec!["Drive/Pose1".into(), "Drive/Pose2".into()];
    t.app.bump_watchlist_gen();
    t.app.focus = Focus::Watchlist;
    t.app.watchlist_cursor = 0;

    // J moves Drive/A past the empty glob and the collapsed overlay group head.
    t.key(KeyCode::Char('J'));
    assert_eq!(t.app.active_topic().as_deref(), Some("Drive/A"));
    assert_eq!(
        t.app.watchlist[0],
        MatrixSource::Topic("Drive/Pose1".into())
    );
    assert_eq!(t.app.watchlist[1], MatrixSource::Glob("Empty/*".into()));
    assert_eq!(t.app.watchlist[2], MatrixSource::Topic("Drive/A".into()));

    // K moves Drive/A back before the overlay group (again skipping empty glob).
    t.key(KeyCode::Char('K'));
    assert_eq!(t.app.active_topic().as_deref(), Some("Drive/A"));
    assert_eq!(t.app.watchlist[0], MatrixSource::Topic("Drive/A".into()));

    // r reveals normal topic in tree.
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.focus, Focus::Tree);
    assert_eq!(t.app.cursor_path(), Some(("Drive/A".to_string(), true)));

    // r on unannounced topic warns.
    t.app.watchlist = vec![MatrixSource::Topic("Ghost/Missing".into())];
    t.app.bump_watchlist_gen();
    t.app.focus = Focus::Watchlist;
    t.app.watchlist_cursor = 0;
    t.key(KeyCode::Char('r'));
    assert!(t.toast_text().contains("no longer announced"));

    // r on hidden internal topic warns.
    t.app.hide_internal_topics = true;
    t.feed(vec![("/.schema/struct:X", NtValue::Raw(vec![0]))]);
    t.app.watchlist = vec![MatrixSource::Topic("/.schema/struct:X".into())];
    t.app.bump_watchlist_gen();
    t.app.focus = Focus::Watchlist;
    t.app.watchlist_cursor = 0;
    t.key(KeyCode::Char('r'));
    assert!(t.toast_text().contains("hidden"));
}

#[test]
fn responsive_status_bar_80_120_160_no_mid_token_cut() {
    let known: std::collections::HashSet<&str> = [
        "j/k move",
        "spc pin",
        "i view",
        "e edit",
        "h fold",
        "/ find",
        "tab watchlist",
        "g/G ends",
        "1-9/p presets",
        "u restore",
        ": commands",
        "c connect",
        ", settings",
        "q quit",
        "tab tree",
        "hjkl move",
        "x/spc unpin",
        "J/K order",
        "r tree",
        "f field",
        "v card",
        "v field",
        "o overlay",
        "spc save",
        "enter load",
        "r rename",
        "x clear",
        "1-9 load",
        "esc back",
    ]
    .into_iter()
    .collect();

    for width in [80u16, 120, 160] {
        let mut t = Tui::with_size(width, 24);
        t.connect();
        t.feed_battery();
        feed_pose2d(&mut t, "Drive/Pose", 1.0, 2.0, 0.0);
        t.app.watchlist = vec![MatrixSource::Topic("Drive/Pose".into())];

        // Tree focus
        t.app.focus = Focus::Tree;
        let tree_status = t.render().pop().expect("tree status");
        assert!(
            tree_status.chars().count() <= width as usize,
            "{tree_status}"
        );
        for tok in tree_status.split("  ") {
            assert!(
                known.contains(tok),
                "width={width} partial token {tok:?} in {tree_status:?}"
            );
        }
        if width == 80 {
            assert!(tree_status.contains("j/k move"), "{tree_status}");
            assert!(tree_status.contains("spc pin"), "{tree_status}");
            assert!(tree_status.contains(": commands"), "{tree_status}");
            assert!(tree_status.contains("q quit"), "{tree_status}");
        } else {
            assert!(tree_status.contains("u restore"), "{tree_status}");
            assert!(tree_status.contains("1-9/p presets"), "{tree_status}");
            assert!(tree_status.contains("i view"), "{tree_status}");
        }

        // Watchlist focus on field card
        t.app.focus = Focus::Watchlist;
        t.app.watchlist_cursor = 0;
        let field_status = t.render().pop().expect("field status");
        assert!(
            field_status.chars().count() <= width as usize,
            "{field_status}"
        );
        for tok in field_status.split("  ") {
            assert!(
                known.contains(tok),
                "width={width} partial token {tok:?} in {field_status:?}"
            );
        }
        if width >= 120 {
            assert!(field_status.contains("u restore"), "{field_status}");
            assert!(field_status.contains("1-9/p presets"), "{field_status}");
            assert!(field_status.contains("v card"), "{field_status}");
            assert!(field_status.contains("i view"), "{field_status}");
        }

        // Watchlist focus with field card toggled off (shows v field)
        t.app
            .config
            .field
            .disable_pose_topics
            .push("Drive/Pose".into());
        let card_status = t.render().pop().expect("pose card status");
        assert!(
            card_status.chars().count() <= width as usize,
            "{card_status}"
        );
        for tok in card_status.split("  ") {
            assert!(
                known.contains(tok),
                "width={width} partial token {tok:?} in {card_status:?}"
            );
        }
        if width >= 120 {
            assert!(card_status.contains("v field"), "{card_status}");
        }
    }
}

#[test]
fn edit_long_topic_keeps_input_and_hints_visible_and_add_target_layout() {
    let mut t = Tui::with_size(90, 24);
    t.connect();
    let long_topic = format!("Subsystem/{}/Gain", "VeryLongSegmentName".repeat(4));
    t.feed_owned(vec![(long_topic.clone(), NtValue::Double(1.5))]);
    t.jump(&long_topic);
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    let edit_text = t.text();
    assert!(edit_text.contains("[ 1.5 ]"), "{edit_text}");
    assert!(
        edit_text.contains("enter=publish  esc=cancel"),
        "{edit_text}"
    );

    // AddTarget prompt height is 6 with separate prompt/input/error/footer rows.
    t.key(KeyCode::Esc);
    t.key(KeyCode::Char(':'));
    t.type_str("add");
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Prompt);
    t.key(KeyCode::Enter); // empty triggers validation error on line 3
    t.type_str("Practice 10.99.86.2");
    let prompt_lines = t.render();
    let rect = t.app.layout.overlay_rect.expect("prompt rect");
    assert_eq!(rect.height, 6);
    let prompt_text = prompt_lines.join("\n");
    assert!(
        prompt_text.contains("Target (e.g. \"robot.local\", \"Bot 10.99.86.2\", \"118\"):"),
        "{prompt_text}"
    );
    assert!(
        prompt_text.contains("[ Practice 10.99.86.2"),
        "{prompt_text}"
    );
    assert!(prompt_text.contains("empty"), "{prompt_text}");
    assert!(
        prompt_text.contains("enter=save  esc=cancel"),
        "{prompt_text}"
    );
}

#[test]
fn value_view_caps_non_struct_raw_and_handles_leading_slash_store_keys() {
    let mut t = Tui::with_size(90, 20);
    t.connect();

    // Non-struct Raw payload > 4096 bytes must still use the 4096-byte hex cap.
    let raw_bytes = vec![0x5Au8; 4200];
    t.feed_owned(vec![("Vision/Blob".into(), NtValue::Raw(raw_bytes))]);
    t.jump("Blob");
    t.key(KeyCode::Char('i'));
    assert_eq!(t.app.mode, Mode::ValueView);
    let top_text = t.text();
    assert!(top_text.contains("Raw bytes (4200):"), "{top_text}");
    assert!(top_text.contains("[1/"), "{top_text}");
    t.key(KeyCode::Char('G'));
    let bot_text = t.text();
    assert!(bot_text.contains("… +104 more bytes"), "{bot_text}");
    assert!(
        bot_text.contains("0ff8 5a 5a 5a 5a 5a 5a 5a 5a"),
        "{bot_text}"
    );
    t.key(KeyCode::Esc);

    // Leading-slash Store key works in ValueView and reveal_in_tree.
    t.feed(vec![("/Robot/Gain", NtValue::Double(3.25))]);
    t.app.watchlist = vec![MatrixSource::Topic("/Robot/Gain".into())];
    t.app.bump_watchlist_gen();
    t.app.focus = Focus::Watchlist;
    t.app.watchlist_cursor = 0;
    t.key(KeyCode::Char('i'));
    let vv = t.text();
    assert!(vv.contains("Type: double"), "{vv}");
    assert!(vv.contains("3.25"), "{vv}");
    assert!(!vv.contains("no longer present"), "{vv}");
    t.key(KeyCode::Esc);

    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.focus, Focus::Tree);
    assert_eq!(t.app.cursor_path(), Some(("Robot/Gain".to_string(), true)));
}

#[test]
fn double_and_int_array_format_shows_plus_n_cap() {
    let doubles = NtValue::DoubleArray((0..12).map(|i| i as f64).collect()).format();
    let ints = NtValue::IntArray((0..12).collect()).format();
    assert!(doubles.contains("… (+4)"), "{doubles}");
    assert!(ints.contains("… (+4)"), "{ints}");
}

#[test]
fn edit_windows_long_input_horizontally_keeping_cursor_and_topic_visible() {
    let mut t = Tui::with_size(90, 24);
    t.connect();
    t.feed(vec![("SmartDashboard/kP", NtValue::Str("x".into()))]);
    t.jump("kP");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    let long_val = format!("{}ENDMARK", "a".repeat(90));
    t.type_str(&long_val);
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("edit rect");
    let line1 = &lines[(ov.y + 1) as usize];
    assert!(line1.contains("Set SmartDashboard/kP:"), "{line1}");
    assert!(line1.contains("ENDMARK"), "{line1}");
    assert!(line1.contains("]"), "{line1}");
    assert!(line1.contains("…"), "{line1}");
    assert!(line1.chars().count() <= ov.width as usize, "{line1}");
}

#[test]
fn chooser_cues_internal_hidden_badge_search_pinned_count_and_osc_9d() {
    use crate::ui::sanitize::sanitize_inline;

    // 8-bit OSC U+009D stripping with BEL and U+009C terminators.
    assert_eq!(sanitize_inline("ok\u{009D}0;evil\x07!"), "ok!");
    assert_eq!(sanitize_inline("a\u{009D}2;evil\u{009C}b"), "ab");

    let mut t = Tui::with_size(120, 24);
    t.connect();
    let opts: Vec<String> = (0..25).map(|i| format!("Opt_{i:02}")).collect();
    t.feed(vec![
        (
            "SmartDashboard/Auto/.type",
            NtValue::Str("String Chooser".into()),
        ),
        ("SmartDashboard/Auto/options", NtValue::StringArray(opts)),
        (
            "SmartDashboard/Auto/selected",
            NtValue::Str("Opt_01".into()),
        ),
        ("/.schema/struct:Hidden", NtValue::Raw(vec![1])),
    ]);

    // Default: no (internal hidden) badge.
    let normal_hdr = t.render().into_iter().nth(1).expect("tree header");
    assert!(normal_hdr.contains(" TOPIC TREE "), "{normal_hdr}");
    assert!(!normal_hdr.contains("internal hidden"), "{normal_hdr}");

    // Toggle internal hidden ON -> badge appears and search pinned_n excludes hidden pin.
    t.app.watchlist = vec![
        MatrixSource::Topic("/.schema/struct:Hidden".into()),
        MatrixSource::Topic("SmartDashboard/Auto/selected".into()),
    ];
    t.app.bump_watchlist_gen();
    t.app.hide_internal_topics = true;
    t.app.bump_topology_gen();
    let hidden_hdr = t.render().into_iter().nth(1).expect("tree header");
    assert!(
        hidden_hdr.contains(" TOPIC TREE (internal hidden) "),
        "{hidden_hdr}"
    );
    t.key(KeyCode::Char('/'));
    let search_lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("search rect");
    let search_hdr = &search_lines[ov.y as usize];
    assert!(search_hdr.contains("1 pinned"), "{search_hdr}");
    t.key(KeyCode::Esc);

    // Chooser cues in Tree and INSPECT (topic and folder), plus scroll indicator in PickOption.
    t.app.hide_internal_topics = false;
    t.app.bump_topology_gen();
    t.jump("selected");
    let topic_text = t.text();
    assert!(topic_text.contains("[chooser]"), "{topic_text}");
    assert!(
        topic_text.contains("Chooser: press e to pick option"),
        "{topic_text}"
    );

    let dir_idx = t
        .app
        .with_tree_rows(|rows| {
            rows.iter()
                .position(|r| !r.is_topic && r.path == "SmartDashboard/Auto")
        })
        .expect("chooser dir");
    t.app.tree_cursor = dir_idx;
    let dir_text = t.text();
    assert!(
        dir_text.contains("Chooser: press e to pick option"),
        "{dir_text}"
    );

    t.key(KeyCode::Char('e'));
    t.key(KeyCode::Char('G'));
    let picker_text = t.text();
    assert!(picker_text.contains("(25/25)"), "{picker_text}");
}

// ---------------------------------------------------------------------------
// External editor configuration & leave-RIONT warning confirmation
// ---------------------------------------------------------------------------

fn assert_overlay_borders_intact(lines: &[String], ov: ratatui::layout::Rect, max_cols: usize) {
    assert!(ov.width >= 2 && ov.height >= 2, "overlay too small: {ov:?}");
    let left = ov.x as usize;
    let right = (ov.x + ov.width - 1) as usize;
    let top_row = &lines[ov.y as usize];
    let bot_row = &lines[(ov.y + ov.height - 1) as usize];
    assert_eq!(top_row.chars().nth(left), Some('┌'), "{top_row}");
    assert_eq!(top_row.chars().nth(right), Some('┐'), "{top_row}");
    assert_eq!(bot_row.chars().nth(left), Some('└'), "{bot_row}");
    assert_eq!(bot_row.chars().nth(right), Some('┘'), "{bot_row}");
    for y in (ov.y + 1)..(ov.y + ov.height - 1) {
        let row = &lines[y as usize];
        assert_eq!(row.chars().nth(left), Some('│'), "row {y}: {row}");
        assert_eq!(row.chars().nth(right), Some('│'), "row {y}: {row}");
    }
    for (y, row) in lines.iter().enumerate() {
        assert!(row.chars().count() <= max_cols, "row {y} overflow: {row}");
    }
}

#[test]
fn open_configuration_without_editor_fails_cleanly_with_error_toast() {
    use crate::app::ToastKind;

    let mut t = Tui::with_size(90, 20);
    assert!(t.app.config.system.editor.is_none());
    assert!(t.app.resolve_configured_editor().is_none());

    // COMMANDS[0] is Settings: Open Configuration.
    t.key(KeyCode::Char(':'));
    let action = t.key(KeyCode::Enter);
    assert_eq!(action, UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());
    let toast = t.app.toasts.last().expect("error toast");
    assert_eq!(toast.kind, ToastKind::Error);
    assert!(
        toast
            .msg
            .to_ascii_lowercase()
            .contains("no configured editor"),
        "{}",
        toast.msg
    );
}

#[test]
fn open_configuration_confirm_modal_renders_and_handles_keys_and_click() {
    use crate::app::{EditorSource, PromptKind};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let open_config = |t: &mut Tui| -> UiAction {
        t.key(KeyCode::Char(':'));
        t.key(KeyCode::Enter)
    };

    // Configured system.editor path.
    let mut t = Tui::with_size(90, 20);
    t.app.config.system.editor = Some("code --wait".into());
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(
        t.app.pending_editor,
        Some(("code --wait".into(), EditorSource::Config))
    );

    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("WARNING — LEAVING RIONT"), "{full}");
    assert!(full.contains("code --wait"), "{full}");
    assert!(full.contains("(configured)"), "{full}");
    assert!(full.contains("y/enter=open editor"), "{full}");
    assert!(full.contains("e=change editor"), "{full}");
    assert!(full.contains("n/esc=cancel"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("confirm overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // n cancels cleanly.
    assert_eq!(t.key(KeyCode::Char('n')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    // Esc cancels cleanly.
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    // Ctrl+C cancels cleanly without quitting.
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.app.handle_key(ctrl_c), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    // Click outside cancels cleanly.
    assert_eq!(open_config(&mut t), UiAction::None);
    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("confirm overlay rect");
    assert!(
        ov.x > 0,
        "expected margin to left of centered modal: {ov:?}"
    );
    let outside = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::empty(),
    };
    assert_eq!(t.app.handle_mouse(outside), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    // y and Enter both emit UiAction::OpenEditor with config path and editor command.
    let expected_path = crate::config::Config::path();
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(
        t.key(KeyCode::Char('y')),
        UiAction::OpenEditor {
            path: expected_path.clone(),
            editor: "code --wait".into(),
        }
    );
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(
        t.key(KeyCode::Enter),
        UiAction::OpenEditor {
            path: expected_path,
            editor: "code --wait".into(),
        }
    );
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    // e switches directly to PromptKind::SetEditor.
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.key(KeyCode::Char('e')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);

    // Uppercase N, Y, E work, and Ctrl+Y does NOT launch the editor.
    let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.app.handle_key(ctrl_y), UiAction::None);
    assert_eq!(t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(
        t.app.pending_editor,
        Some(("code --wait".into(), EditorSource::Config))
    );
    assert_eq!(t.key(KeyCode::Char('N')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    let expected_path = crate::config::Config::path();
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(
        t.key(KeyCode::Char('Y')),
        UiAction::OpenEditor {
            path: expected_path,
            editor: "code --wait".into(),
        }
    );
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.pending_editor.is_none());

    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.key(KeyCode::Char('E')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);

    // 0x0 render does not panic.
    let mut zero = Tui::with_size(0, 0);
    zero.app.config.system.editor = Some("code --wait".into());
    assert_eq!(open_config(&mut zero), UiAction::None);
    assert_eq!(zero.app.mode, Mode::ConfirmOpenEditor);
    let _ = zero.render();

    // Narrow 40x12 keeps borders intact and uses the compact footer.
    let mut narrow = Tui::with_size(40, 12);
    narrow.app.config.system.editor = Some("code --wait".into());
    assert_eq!(open_config(&mut narrow), UiAction::None);
    let nlines = narrow.render();
    let nov = narrow
        .app
        .layout
        .overlay_rect
        .expect("narrow confirm overlay rect");
    assert_overlay_borders_intact(&nlines, nov, 40);
    let nfull = nlines.join("\n");
    assert!(nfull.contains("y=open  e=editor  n/esc=cancel"), "{nfull}");
    assert!(nfull.contains("n/esc=cancel"), "{nfull}");

    // ANSI/control characters in editor command are sanitized in the modal.
    let mut ansi_t = Tui::with_size(90, 20);
    ansi_t.app.config.system.editor = Some("\x1b[31mvim".into());
    assert_eq!(open_config(&mut ansi_t), UiAction::None);
    let ansi_full = ansi_t.text();
    assert!(!ansi_full.contains('\x1b'), "{ansi_full}");
    assert!(ansi_full.contains("vim"), "{ansi_full}");

    // $VISUAL takes precedence over $EDITOR when system.editor is unset.
    let mut env_t = Tui::with_size(90, 20);
    env_t.app.env_editor_override = Some((Some("nvim".into()), Some("nano".into())));
    assert_eq!(open_config(&mut env_t), UiAction::None);
    assert_eq!(env_t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(
        env_t.app.pending_editor,
        Some(("nvim".into(), EditorSource::EnvVisual))
    );
    let visual_text = env_t.text();
    assert!(visual_text.contains("nvim"), "{visual_text}");
    assert!(visual_text.contains("($VISUAL)"), "{visual_text}");

    // $EDITOR fallback when both system.editor and $VISUAL are unset.
    env_t.key(KeyCode::Char('n'));
    env_t.app.env_editor_override = Some((None, Some("nano".into())));
    assert_eq!(open_config(&mut env_t), UiAction::None);
    assert_eq!(env_t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(
        env_t.app.pending_editor,
        Some(("nano".into(), EditorSource::EnvEditor))
    );
    let editor_text = env_t.text();
    assert!(editor_text.contains("nano"), "{editor_text}");
    assert!(editor_text.contains("($EDITOR)"), "{editor_text}");
}

#[test]
fn set_external_editor_prompt_validates_saves_and_resets_to_default() {
    use crate::app::PromptKind;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
    let open_config = |t: &mut Tui| -> UiAction {
        t.key(KeyCode::Char(':'));
        t.key(KeyCode::Enter)
    };
    let mut t = Tui::with_size(90, 20);
    t.key(KeyCode::Char(':'));
    t.type_str("set editor");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);

    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("SET EXTERNAL EDITOR"), "{full}");
    assert!(full.contains("blank = system default"), "{full}");
    assert!(full.contains("enter=save  esc=cancel"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("prompt overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // Unmatched quotes stay open with an error and do not update config.
    t.type_str("\"unterminated");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert!(t.app.prompt_error.is_some());
    assert!(t.app.config.system.editor.is_none());
    let err_lines = t.render();
    assert_overlay_borders_intact(&err_lines, ov, 90);

    // Directory path stays open with an error mentioning "directory".
    t.app.handle_key(ctrl_u);
    let temp_dir = std::env::temp_dir().to_string_lossy().into_owned();
    t.type_str(&temp_dir);
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);
    let dir_err = t.app.prompt_error.as_deref().unwrap_or("");
    assert!(
        dir_err.to_ascii_lowercase().contains("directory"),
        "{dir_err}"
    );

    // Valid command saves to config.system.editor and persists to Config::path().
    t.app.handle_key(ctrl_u);
    t.type_str("/usr/bin/vim -u NONE");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(
        t.app.config.system.editor.as_deref(),
        Some("/usr/bin/vim -u NONE")
    );
    let saved = std::fs::read_to_string(crate::config::Config::path()).expect("saved config");
    assert!(saved.contains("/usr/bin/vim -u NONE"), "{saved}");

    // `e` in ConfirmOpenEditor pre-fills existing configured editor with select_all.
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(t.key(KeyCode::Char('e')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);
    assert_eq!(t.app.prompt_input.as_str(), "/usr/bin/vim -u NONE");
    assert!(t.app.prompt_input.select_all);

    // Esc, Ctrl+C, and click-outside cancel preserve config.system.editor and clear prompt_error.
    t.type_str("\"bad");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert!(t.app.prompt_error.is_some());
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.prompt_error.is_none());
    assert_eq!(
        t.app.config.system.editor.as_deref(),
        Some("/usr/bin/vim -u NONE")
    );

    t.key(KeyCode::Char(':'));
    t.type_str("set editor");
    t.key(KeyCode::Enter);
    t.type_str("\"bad");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert!(t.app.prompt_error.is_some());
    assert_eq!(t.app.handle_key(ctrl_c), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.prompt_error.is_none());
    assert_eq!(
        t.app.config.system.editor.as_deref(),
        Some("/usr/bin/vim -u NONE")
    );

    t.key(KeyCode::Char(':'));
    t.type_str("set editor");
    t.key(KeyCode::Enter);
    t.type_str("\"bad");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert!(t.app.prompt_error.is_some());
    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("prompt overlay rect");
    assert!(
        ov.x > 0,
        "expected margin to left of centered modal: {ov:?}"
    );
    let outside = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::empty(),
    };
    assert_eq!(t.app.handle_mouse(outside), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.prompt_error.is_none());
    assert_eq!(
        t.app.config.system.editor.as_deref(),
        Some("/usr/bin/vim -u NONE")
    );

    // Blank input clears config.system.editor back to None (system default) on disk too.
    t.key(KeyCode::Char(':'));
    t.type_str("set editor");
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);
    t.app.handle_key(ctrl_u);
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(t.app.config.system.editor.is_none());
    let reset_saved = std::fs::read_to_string(crate::config::Config::path()).expect("reset config");
    let reset_json: serde_json::Value =
        serde_json::from_str(&reset_saved).expect("valid reset json");
    assert!(reset_json["system"]["editor"].is_null(), "{reset_saved}");
    let reset_cfg: crate::config::Config =
        serde_json::from_str(&reset_saved).expect("deserialized reset config");
    assert!(reset_cfg.system.editor.is_none());

    // `e` in ConfirmOpenEditor starts empty when system.editor is unset (falling back to $VISUAL).
    t.app.env_editor_override = Some((Some("nvim".into()), None));
    assert_eq!(open_config(&mut t), UiAction::None);
    assert_eq!(t.app.mode, Mode::ConfirmOpenEditor);
    assert_eq!(t.key(KeyCode::Char('e')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Prompt);
    assert_eq!(t.app.prompt_kind, PromptKind::SetEditor);
    assert!(t.app.prompt_input.is_empty());
    assert!(!t.app.prompt_input.select_all);
}

#[test]
fn settings_view_displays_configured_editor_and_none_at_90x20() {
    let mut t = Tui::with_size(90, 20);
    t.app.mode = Mode::SettingsView;

    // Neither system.editor nor env vars set -> editor=none.
    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("editor=none"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("settings overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // Explicit system.editor -> editor=<cmd>.
    t.app.config.system.editor = Some("code --wait".into());
    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("editor=code --wait"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("settings overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // Very long configured editor right-ellipsizes cleanly without breaking borders.
    t.app.config.system.editor = Some(format!("/opt/editors/{}", "x".repeat(120)));
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("settings overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // ANSI control chars in config.system.editor are sanitized.
    t.app.config.system.editor = Some("\x1b[31mvim".into());
    let lines = t.render();
    let full = lines.join("\n");
    assert!(!full.contains('\x1b'), "{full}");
    assert!(full.contains("editor=vim"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("settings overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);

    // Unset system.editor with $VISUAL override shows system default source.
    t.app.config.system.editor = None;
    t.app.env_editor_override = Some((Some("hx".into()), None));
    let lines = t.render();
    let full = lines.join("\n");
    assert!(full.contains("system default"), "{full}");
    assert!(full.contains("$VISUAL"), "{full}");
    assert!(full.contains("hx"), "{full}");
    let ov = t.app.layout.overlay_rect.expect("settings overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);
}

// ---------------------------------------------------------------------------
// Live-preview theme picker (Theme: Select Theme)
// ---------------------------------------------------------------------------

#[test]
fn theme_picker_live_previews_reverts_on_cancel_and_commits_on_enter() {
    use crate::app::ToastKind;
    use crate::ui::theme::{Theme, THEME_PRESETS};
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::style::{Color, Modifier};

    let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let mouse = |kind: MouseEventKind, column: u16, row: u16| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let open_picker = |t: &mut Tui| {
        t.key(KeyCode::Char(':'));
        t.type_str("theme");
        assert_eq!(t.key(KeyCode::Enter), UiAction::None);
        assert_eq!(t.app.mode, Mode::ThemePicker);
    };

    assert_eq!(THEME_PRESETS.len(), 16);
    for id in [
        "default",
        "colorblind",
        "gruvbox",
        "nord",
        "dracula",
        "catppuccin",
        "catppuccin-latte",
        "tokyo-night",
        "monokai",
        "solarized",
        "solarized-light",
        "rose-pine",
        "cyberpunk",
        "matrix",
        "amber-crt",
        "high-contrast",
    ] {
        assert!(Theme::by_id(id).is_some(), "missing preset {id}");
    }

    let mut t = Tui::with_size(90, 20);
    let cfg_path = crate::config::Config::path();
    let _ = std::fs::remove_file(&cfg_path);
    let saved_state = (t.app.theme.name, t.app.theme_gen);
    assert_eq!(saved_state.0, "default");
    assert_eq!(t.app.config.ui.theme, "default");

    // Opening via :theme + Enter shows ThemePicker with saved '*' marker on Default.
    open_picker(&mut t);
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("theme overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);
    let default_row = lines
        .iter()
        .find(|l| l.contains("Default"))
        .expect("Default row rendered");
    assert!(default_row.contains("* "), "{default_row}");
    assert_eq!(t.app.theme_matches.len(), THEME_PRESETS.len());
    assert!(t.app.toasts.is_empty());

    // Down/Up, Tab/BackTab, Ctrl+N/Ctrl+P, and mouse wheel live-preview without saving or toasting.
    let before = (t.app.theme.name, t.app.theme_gen);
    t.key(KeyCode::Down);
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);
    assert_eq!(
        t.app.theme.name,
        THEME_PRESETS[t.app.theme_matches[t.app.theme_cursor]].id
    );

    let before = (t.app.theme.name, t.app.theme_gen);
    t.key(KeyCode::Up);
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);
    assert_eq!(t.app.theme.name, "default");

    let before = (t.app.theme.name, t.app.theme_gen);
    t.key(KeyCode::Tab);
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);

    let before = (t.app.theme.name, t.app.theme_gen);
    t.key(KeyCode::BackTab);
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);
    assert_eq!(t.app.theme.name, "default");

    let before = (t.app.theme.name, t.app.theme_gen);
    t.app.handle_key(ctrl('n'));
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);

    let before = (t.app.theme.name, t.app.theme_gen);
    t.app.handle_key(ctrl('p'));
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);
    assert_eq!(t.app.theme.name, "default");

    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("theme overlay rect");
    let before = (t.app.theme.name, t.app.theme_gen);
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, ov.x + 2, ov.y + 3));
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);

    let before = (t.app.theme.name, t.app.theme_gen);
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollUp, ov.x + 2, ov.y + 3));
    assert_ne!(t.app.theme.name, before.0);
    assert_ne!(t.app.theme_gen, before.1);
    assert_eq!(t.app.theme.name, "default");

    assert!(!cfg_path.exists(), "preview must not write config.json");
    assert!(t.app.toasts.is_empty(), "preview must not emit toasts");

    // Esc reverts exact (theme.name, theme_gen) with zero toasts.
    t.key(KeyCode::Down);
    assert_ne!(t.app.theme.name, saved_state.0);
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!((t.app.theme.name, t.app.theme_gen), saved_state);
    assert_eq!(t.app.config.ui.theme, "default");
    assert!(t.app.toasts.is_empty());

    // Ctrl+C reverts exact (theme.name, theme_gen) without quitting or toasting.
    open_picker(&mut t);
    t.key(KeyCode::Down);
    assert_ne!(t.app.theme.name, saved_state.0);
    assert_eq!(t.app.handle_key(ctrl('c')), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!((t.app.theme.name, t.app.theme_gen), saved_state);
    assert_eq!(t.app.config.ui.theme, "default");
    assert!(t.app.toasts.is_empty());

    // Click outside overlay_rect reverts exact (theme.name, theme_gen) with zero toasts.
    open_picker(&mut t);
    t.key(KeyCode::Down);
    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("theme overlay rect");
    assert!(ov.x > 0, "expected margin outside centered picker: {ov:?}");
    assert_eq!(
        t.app
            .handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0)),
        UiAction::None
    );
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!((t.app.theme.name, t.app.theme_gen), saved_state);
    assert_eq!(t.app.config.ui.theme, "default");
    assert!(t.app.toasts.is_empty());

    // Fuzzy filtering live-previews top match and renders non-reversed swatch RGB colors.
    open_picker(&mut t);
    t.type_str("drac");
    assert_eq!(t.app.theme_query.as_str(), "drac");
    assert!(!t.app.theme_matches.is_empty());
    assert_eq!(THEME_PRESETS[t.app.theme_matches[0]].id, "dracula");
    assert_eq!(t.app.theme.name, "dracula");

    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("filtered overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);
    let dracula_row = lines
        .iter()
        .position(|l| l.contains("Dracula"))
        .expect("Dracula row rendered");
    let buf = t.term.backend().buffer();
    let bw = buf.area.width as usize;
    let dots: Vec<_> = (ov.x as usize..(ov.x + ov.width) as usize)
        .filter_map(|x| {
            let cell = &buf.content[dracula_row * bw + x];
            (cell.symbol() == "●").then_some(cell)
        })
        .collect();
    let dracula_theme = Theme::by_id("dracula").unwrap();
    let expected_swatches = dracula_theme.swatches();
    assert_eq!(dots.len(), 4, "expected 4 swatch dots on Dracula row");
    for (idx, cell) in dots.iter().enumerate() {
        assert_eq!(cell.fg, expected_swatches[idx], "swatch {idx} fg mismatch");
        assert_eq!(cell.bg, dracula_theme.bg, "swatch {idx} bg mismatch");
        assert!(
            !cell.modifier.contains(Modifier::REVERSED),
            "swatch {idx} must not be reversed on cursor row"
        );
    }

    // Typing 'tokyo' (includes 'k') and 'j' acts as filter text rather than vim navigation.
    t.app.handle_key(ctrl('u'));
    assert_eq!(t.app.theme_matches.len(), THEME_PRESETS.len());
    t.type_str("tokyo");
    assert_eq!(t.app.theme_query.as_str(), "tokyo");
    assert_eq!(t.app.theme.name, "tokyo-night");
    t.app.handle_key(ctrl('u'));
    t.type_str("j");
    assert_eq!(t.app.theme_query.as_str(), "j");
    assert_eq!(t.app.mode, Mode::ThemePicker);

    // Empty match restores previous saved preview and keeps picker open on Enter.
    t.app.handle_key(ctrl('u'));
    t.type_str("zzzzz");
    assert!(t.app.theme_matches.is_empty());
    assert_eq!((t.app.theme.name, t.app.theme_gen), saved_state);
    let empty_lines = t.render();
    let empty_full = empty_lines.join("\n");
    assert!(empty_full.contains("no matching themes"), "{empty_full}");
    assert_overlay_borders_intact(&empty_lines, ov, 90);
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::ThemePicker);

    // Clearing restores all 16 presets; Enter commits selected preset to disk with Success toast.
    t.app.handle_key(ctrl('u'));
    assert_eq!(t.app.theme_matches.len(), THEME_PRESETS.len());
    t.type_str("drac");
    assert_eq!(t.app.theme.name, "dracula");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.config.ui.theme, "dracula");
    assert_eq!(t.app.theme.name, "dracula");
    let saved_raw = std::fs::read_to_string(&cfg_path).expect("config.json written on Enter");
    let saved_json: serde_json::Value = serde_json::from_str(&saved_raw).expect("valid json");
    assert_eq!(saved_json["ui"]["theme"], "dracula", "{saved_raw}");
    assert!(
        t.app
            .toasts
            .iter()
            .any(|toast| toast.kind == ToastKind::Success),
        "expected Success toast on apply, got {:?}",
        t.toast_text()
    );

    // Rendering with an active config.ui.colors override works cleanly across presets.
    t.app.toasts.clear();
    t.app
        .config
        .ui
        .colors
        .insert("amber".into(), "#123456".into());
    open_picker(&mut t);
    t.type_str("nord");
    assert_eq!(t.app.theme.name, "nord");
    assert_eq!(t.app.theme.overrides_applied, 1);
    assert_eq!(t.app.theme.amber, Color::Rgb(0x12, 0x34, 0x56));
    let ov_lines = t.render();
    let ov_full = ov_lines.join("\n");
    assert!(ov_full.contains("color override(s) active"), "{ov_full}");
    let ov_rect = t.app.layout.overlay_rect.expect("override overlay rect");
    assert_overlay_borders_intact(&ov_lines, ov_rect, 90);
    t.key(KeyCode::Esc);

    // 0x0 render does not panic and leaves overlay_rect as None.
    let mut zero = Tui::with_size(0, 0);
    open_picker(&mut zero);
    let _ = zero.render();
    assert!(zero.app.layout.overlay_rect.is_none());
}

#[test]
fn theme_picker_wrap_clamp_overrides_and_responsive_sizes() {
    use crate::ui::theme::THEME_PRESETS;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::style::{Color, Modifier};

    let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
    let mouse = |kind: MouseEventKind, column: u16, row: u16| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let open_picker = |t: &mut Tui| {
        t.key(KeyCode::Char(':'));
        t.type_str("theme");
        assert_eq!(t.key(KeyCode::Enter), UiAction::None);
        assert_eq!(t.app.mode, Mode::ThemePicker);
    };

    let mut t = Tui::with_size(90, 20);
    open_picker(&mut t);

    // At 90x20, borders stay intact and the selected saved '* ' marker
    // carries REVERSED on Default (which uses terminal-default selection).
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("theme overlay rect");
    assert_overlay_borders_intact(&lines, ov, 90);
    let default_y = lines
        .iter()
        .position(|l| l.contains("Default"))
        .expect("Default row");
    let buf = t.term.backend().buffer();
    let bw = buf.area.width as usize;
    let star_cell = (ov.x as usize..(ov.x + ov.width) as usize)
        .map(|x| &buf.content[default_y * bw + x])
        .find(|cell| cell.symbol() == "*")
        .expect("saved '*' marker on selected Default row");
    assert!(
        star_cell.modifier.contains(Modifier::REVERSED),
        "saved '*' marker on selected row should be REVERSED"
    );

    // At 120x36, all 16 presets fit simultaneously and Dracula / Monokai fit without ellipsis.
    let mut wide = Tui::with_size(120, 36);
    open_picker(&mut wide);
    let wlines = wide.render();
    let wov = wide.app.layout.overlay_rect.expect("wide overlay rect");
    assert_overlay_borders_intact(&wlines, wov, 120);
    assert_eq!(wov.width, 44);
    for label in ["Dracula", "Monokai", "Cyberpunk"] {
        let row = wlines
            .iter()
            .find(|l| l.contains(label))
            .unwrap_or_else(|| panic!("{label} row missing"));
        assert!(!row.contains('…'), "{row}");
        let (_, after_label) = row.split_once(label).expect("label in row");
        let (between, _) = after_label
            .split_once('●')
            .expect("swatch dot after theme label");
        assert!(
            !between.is_empty() && between.chars().all(char::is_whitespace),
            "expected only whitespace between {label:?} and swatch preview, got {between:?} in {row:?}"
        );
    }

    // Up and wheel-up clamp at 0 without bumping theme_gen.
    let gen0 = t.app.theme_gen;
    t.key(KeyCode::Up);
    assert_eq!(t.app.theme_cursor, 0);
    assert_eq!(t.app.theme_gen, gen0);
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollUp, ov.x + 2, ov.y + 3));
    assert_eq!(t.app.theme_cursor, 0);
    assert_eq!(t.app.theme_gen, gen0);

    // BackTab wraps 0 -> last (15); Tab wraps last -> 0.
    let last_idx = THEME_PRESETS.len() - 1;
    assert_eq!(last_idx, 15);
    t.key(KeyCode::BackTab);
    assert_eq!(t.app.theme_cursor, last_idx);
    assert_eq!(
        t.app.theme.name,
        THEME_PRESETS[t.app.theme_matches[last_idx]].id
    );

    // Down and wheel-down clamp at last_idx without bumping theme_gen.
    let gen_last = t.app.theme_gen;
    t.key(KeyCode::Down);
    assert_eq!(t.app.theme_cursor, last_idx);
    assert_eq!(t.app.theme_gen, gen_last);
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, ov.x + 2, ov.y + 3));
    assert_eq!(t.app.theme_cursor, last_idx);
    assert_eq!(t.app.theme_gen, gen_last);

    t.key(KeyCode::Tab);
    assert_eq!(t.app.theme_cursor, 0);
    assert_eq!(t.app.theme.name, "default");

    // Space-containing queries match multi-word theme labels.
    t.type_str("tokyo night");
    assert_eq!(t.app.theme_query.as_str(), "tokyo night");
    assert_eq!(t.app.theme.name, "tokyo-night");
    t.app.handle_key(ctrl('u'));
    t.type_str("high contrast");
    assert_eq!(t.app.theme_query.as_str(), "high contrast");
    assert_eq!(t.app.theme.name, "high-contrast");

    // Click inside overlay_rect keeps Mode::ThemePicker open.
    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("theme overlay rect");
    assert_eq!(
        t.app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            ov.x + 2,
            ov.y + 1
        )),
        UiAction::None
    );
    assert_eq!(t.app.mode, Mode::ThemePicker);
    t.key(KeyCode::Esc);

    // config.ui.colors overrides survive reload_ui_settings -> preview -> Esc and Enter.
    t.app
        .config
        .ui
        .colors
        .insert("amber".into(), "#123456".into());
    assert!(!t.app.reload_ui_settings());
    assert_eq!(t.app.theme.amber, Color::Rgb(0x12, 0x34, 0x56));
    assert_eq!(t.app.theme.overrides_applied, 1);
    let saved_override_state = (t.app.theme.name, t.app.theme_gen);

    open_picker(&mut t);
    t.type_str("nord");
    assert_eq!(t.app.theme.name, "nord");
    assert_eq!(t.app.theme.amber, Color::Rgb(0x12, 0x34, 0x56));
    assert_eq!(t.app.theme.overrides_applied, 1);
    assert_eq!(t.key(KeyCode::Esc), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!((t.app.theme.name, t.app.theme_gen), saved_override_state);
    assert_eq!(t.app.theme.amber, Color::Rgb(0x12, 0x34, 0x56));
    assert_eq!(t.app.theme.overrides_applied, 1);

    open_picker(&mut t);
    t.type_str("nord");
    assert_eq!(t.app.theme.name, "nord");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::Normal);
    assert_eq!(t.app.theme.name, "nord");
    assert_eq!(t.app.config.ui.theme, "nord");
    assert_eq!(t.app.theme.amber, Color::Rgb(0x12, 0x34, 0x56));
    assert_eq!(t.app.theme.overrides_applied, 1);

    // Narrow widths (48x14, 20x12) keep borders intact.
    for (w, h) in [(48u16, 14u16), (20, 12)] {
        let mut narrow = Tui::with_size(w, h);
        open_picker(&mut narrow);
        let nlines = narrow.render();
        let nov = narrow.app.layout.overlay_rect.expect("narrow overlay rect");
        assert_overlay_borders_intact(&nlines, nov, w as usize);
    }

    // Short scrolled height (90x10) shows (1/16).
    let mut short = Tui::with_size(90, 10);
    open_picker(&mut short);
    let slines = short.render();
    let sov = short.app.layout.overlay_rect.expect("short overlay rect");
    assert_overlay_borders_intact(&slines, sov, 90);
    let sfull = slines.join("\n");
    assert!(sfull.contains("(1/16)"), "{sfull}");

    // Ultra-short height (90x4) renders zero list rows and must NOT show (1/16).
    let mut ultra = Tui::with_size(90, 4);
    open_picker(&mut ultra);
    let ulines = ultra.render();
    let uov = ultra.app.layout.overlay_rect.expect("ultra overlay rect");
    assert_overlay_borders_intact(&ulines, uov, 90);
    let ufull = ulines.join("\n");
    assert!(!ufull.contains("(1/16)"), "{ufull}");
}

#[test]
fn full_surface_themes_paint_bg_surface_hud_field_and_light_modes() {
    use crate::app::ToastKind;
    use crate::ui::theme::{Theme, THEME_PRESETS};
    use ratatui::style::{Color, Modifier};

    let mut t = Tui::with_size(120, 36);
    t.connect();
    t.feed(vec![("SmartDashboard/Battery", NtValue::Double(12.6))]);
    feed_pose2d(&mut t, "Drive/Pose2d", 2.0, 4.1, 0.0);
    t.pin_via_search("SmartDashboard/Battery");
    t.pin_via_search("Drive/Pose2d");
    t.jump("SmartDashboard/Battery");
    assert_eq!(t.app.focus, Focus::Tree);

    let open_picker = |t: &mut Tui| {
        t.key(KeyCode::Char(':'));
        t.type_str("theme");
        assert_eq!(t.key(KeyCode::Enter), UiAction::None);
        assert_eq!(t.app.mode, Mode::ThemePicker);
    };

    for preset in THEME_PRESETS.iter().filter(|p| p.id != "default") {
        let id = preset.id;
        t.app.config.ui.theme = id.into();
        assert!(!t.app.reload_ui_settings(), "unexpected warning for {id}");
        let th = t.app.theme.clone();
        if id == "colorblind" {
            assert_eq!(th.bg, Color::Reset, "colorblind bg");
            assert_eq!(th.surface, Color::Reset, "colorblind surface");
            assert_eq!(th.hud_bg, Color::Reset, "colorblind hud_bg");
            assert_eq!(th.fg, Color::Reset, "colorblind fg");
            assert_eq!(th.selection_bg, Color::Reset, "colorblind selection_bg");
            assert_eq!(th.selection_fg, Color::Reset, "colorblind selection_fg");
            let _ = t.render();
            let cbuf = t.term.backend().buffer();
            let bw = cbuf.area.width as usize;
            let ti = t.app.layout.tree_inner;
            assert_eq!(
                cbuf.content[(ti.y + ti.height - 1) as usize * bw + (ti.x + ti.width - 1) as usize]
                    .bg,
                Color::Reset,
                "colorblind canvas bg"
            );
            assert_eq!(cbuf.content[0].bg, Color::Reset, "colorblind HUD bg");
            assert_eq!(
                cbuf.content[35 * bw].bg,
                Color::Reset,
                "colorblind status bg"
            );
            continue;
        }
        assert_ne!(th.bg, Color::Reset, "{id} bg");
        assert_ne!(th.surface, Color::Reset, "{id} surface");
        assert_ne!(th.hud_bg, Color::Reset, "{id} hud_bg");
        assert_ne!(th.fg, Color::Reset, "{id} fg");
        assert_ne!(th.selection_bg, Color::Reset, "{id} selection_bg");
        assert_ne!(th.selection_fg, Color::Reset, "{id} selection_fg");

        t.app.toasts.clear();
        t.app.toast(ToastKind::Info, "hello");

        // Normal dashboard: canvas bg, HUD/status bars, scalar card, Braille field, selection, toast.
        let _ = t.render();
        let buf = t.term.backend().buffer();
        let bw = buf.area.width as usize;

        let ti = t.app.layout.tree_inner;
        let canvas_x = ti.x + ti.width - 1;
        let canvas_y = ti.y + ti.height - 1;
        assert_eq!(
            buf.content[canvas_y as usize * bw + canvas_x as usize].bg,
            th.bg,
            "{id} empty canvas bg"
        );

        for x in 0..bw {
            assert_eq!(buf.content[x].bg, th.hud_bg, "{id} HUD row x={x}");
            assert_eq!(
                buf.content[35 * bw + x].bg,
                th.hud_bg,
                "{id} status row x={x}"
            );
        }

        let wi = t.app.layout.watchlist_inner;
        let scalar_cell = (wi.y..wi.y + wi.height)
            .find_map(|y| {
                let row = &buf.content
                    [y as usize * bw + wi.x as usize..y as usize * bw + (wi.x + wi.width) as usize];
                row.windows(4)
                    .find(|w| {
                        w[0].symbol() == "1"
                            && w[1].symbol() == "2"
                            && w[2].symbol() == "."
                            && w[3].symbol() == "6"
                    })
                    .map(|w| &w[0])
            })
            .expect("scalar card value '12.6'");
        assert_eq!(scalar_cell.bg, th.surface, "{id} scalar card interior bg");

        let mut braille_count = 0usize;
        for y in wi.y..wi.y + wi.height {
            for x in wi.x..wi.x + wi.width {
                let cell = &buf.content[y as usize * bw + x as usize];
                if cell
                    .symbol()
                    .chars()
                    .any(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
                {
                    braille_count += 1;
                    assert_eq!(cell.bg, th.surface, "{id} braille canvas cell ({x},{y}) bg");
                }
            }
        }
        assert!(braille_count > 20, "{id} expected visible field card");

        let tree_sel_cell = (ti.y..ti.y + ti.height)
            .find_map(|y| {
                let row = &buf.content
                    [y as usize * bw + ti.x as usize..y as usize * bw + (ti.x + ti.width) as usize];
                row.windows(7)
                    .find(|w| {
                        w.iter()
                            .map(|c| c.symbol())
                            .eq(["B", "a", "t", "t", "e", "r", "y"])
                    })
                    .map(|w| &w[0])
            })
            .expect("selected tree row 'Battery'");
        assert_eq!(
            tree_sel_cell.bg, th.selection_bg,
            "{id} selected tree row bg"
        );

        let toast_cell = (0..buf.area.height as usize)
            .find_map(|y| {
                let row = &buf.content[y * bw..(y + 1) * bw];
                row.windows(5)
                    .find(|w| w.iter().map(|c| c.symbol()).eq(["h", "e", "l", "l", "o"]))
                    .map(|w| &w[0])
            })
            .expect("toast 'hello' cell");
        assert_eq!(toast_cell.bg, th.surface, "{id} toast interior bg");

        // Palette modal: zero Color::Reset holes; interior uses surface or selection_bg.
        t.key(KeyCode::Char(':'));
        assert_eq!(t.app.mode, Mode::Palette);
        let _ = t.render();
        let pov = t.app.layout.overlay_rect.expect("palette overlay rect");
        let pbuf = t.term.backend().buffer();
        let mut palette_surface_cells = 0usize;
        for y in (pov.y + 1)..(pov.y + pov.height - 1) {
            for x in (pov.x + 1)..(pov.x + pov.width - 1) {
                let cell = &pbuf.content[y as usize * bw + x as usize];
                assert_ne!(
                    cell.bg,
                    Color::Reset,
                    "{id} palette Reset hole at ({x},{y})"
                );
                assert!(
                    cell.bg == th.surface || cell.bg == th.selection_bg,
                    "{id} palette unexpected bg {:?} at ({x},{y})",
                    cell.bg
                );
                if cell.bg == th.surface {
                    palette_surface_cells += 1;
                }
            }
        }
        assert!(palette_surface_cells > 0, "{id} palette surface cells");
        t.key(KeyCode::Esc);

        // ThemePicker modal: zero Reset holes outside Default/Colorblind swatch pills,
        // selected row uses selection_bg, and Catppuccin Latte / Cyberpunk pills preview true bg.
        open_picker(&mut t);
        let tlines = t.render();
        let tov = t
            .app
            .layout
            .overlay_rect
            .expect("theme picker overlay rect");
        let tbuf = t.term.backend().buffer();
        for y in (tov.y + 1)..(tov.y + tov.height - 1) {
            for x in (tov.x + 1)..(tov.x + tov.width - 10) {
                let cell = &tbuf.content[y as usize * bw + x as usize];
                assert_ne!(cell.bg, Color::Reset, "{id} picker Reset hole at ({x},{y})");
                assert!(
                    cell.bg == th.surface || cell.bg == th.selection_bg,
                    "{id} picker unexpected bg {:?} at ({x},{y})",
                    cell.bg
                );
            }
        }
        let picker_sel = (tov.y + 3..tov.y + tov.height - 2)
            .find_map(|y| {
                let cell = &tbuf.content[y as usize * bw + (tov.x + 1) as usize];
                (cell.symbol() == ">").then_some(cell)
            })
            .expect("selected '>' cell in ThemePicker");
        assert_eq!(
            picker_sel.bg, th.selection_bg,
            "{id} ThemePicker selected row bg"
        );
        for (label, preset_id) in [
            ("Catppuccin Latte", "catppuccin-latte"),
            ("Cyberpunk", "cyberpunk"),
        ] {
            let row_y = tlines
                .iter()
                .position(|l| l.contains(label))
                .unwrap_or_else(|| panic!("{label} row missing for {id}"));
            let preset = Theme::by_id(preset_id).unwrap();
            let dots: Vec<_> = (tov.x as usize..(tov.x + tov.width) as usize)
                .filter_map(|x| {
                    let cell = &tbuf.content[row_y * bw + x];
                    (cell.symbol() == "●").then_some(cell)
                })
                .collect();
            assert_eq!(dots.len(), 4, "{label} swatch dot count");
            for (di, cell) in dots.iter().enumerate() {
                assert_eq!(cell.fg, preset.swatches()[di], "{label} dot {di} fg");
                assert_eq!(cell.bg, preset.bg, "{label} dot {di} bg");
                assert!(
                    !cell.modifier.contains(Modifier::REVERSED),
                    "{label} dot {di} must not be reversed"
                );
            }
        }
        t.key(KeyCode::Esc);

        // SettingsTable modal: zero Color::Reset holes; selected row uses selection_bg.
        t.key(KeyCode::Char(','));
        assert_eq!(t.app.mode, Mode::SettingsTable);
        let _ = t.render();
        let sov = t
            .app
            .layout
            .overlay_rect
            .expect("settings table overlay rect");
        let sbuf = t.term.backend().buffer();
        for y in (sov.y + 1)..(sov.y + sov.height - 1) {
            for x in (sov.x + 1)..(sov.x + sov.width - 1) {
                let cell = &sbuf.content[y as usize * bw + x as usize];
                assert_ne!(
                    cell.bg,
                    Color::Reset,
                    "{id} settings table Reset hole at ({x},{y})"
                );
            }
        }
        let first_row = t.app.layout.settings_table_row_rects[0].1;
        assert_eq!(
            sbuf.content[first_row.y as usize * bw + first_row.x as usize].bg,
            th.selection_bg,
            "{id} settings table selected row bg"
        );
        let st_dots: Vec<_> = (first_row.x as usize..(first_row.x + first_row.width) as usize)
            .filter_map(|x| {
                let cell = &sbuf.content[first_row.y as usize * bw + x];
                (cell.symbol() == "●").then_some(cell)
            })
            .collect();
        assert_eq!(st_dots.len(), 4, "{id} settings table swatch dot count");
        for (di, cell) in st_dots.iter().enumerate() {
            assert_eq!(cell.fg, th.swatches()[di], "{id} settings dot {di} fg");
            assert_eq!(cell.bg, th.bg, "{id} settings dot {di} bg");
            assert!(
                !cell.modifier.contains(Modifier::REVERSED),
                "{id} settings dot {di} must not be reversed"
            );
        }
        t.key(KeyCode::Esc);
    }

    // Default keeps terminal-default Color::Reset backgrounds and REVERSED selection.
    t.app.config.ui.theme = "default".into();
    assert!(!t.app.reload_ui_settings());
    let _ = t.render();
    let dbuf = t.term.backend().buffer();
    let bw = dbuf.area.width as usize;
    let ti = t.app.layout.tree_inner;
    assert_eq!(
        dbuf.content[(ti.y + ti.height - 1) as usize * bw + (ti.x + ti.width - 1) as usize].bg,
        Color::Reset
    );
    assert_eq!(dbuf.content[0].bg, Color::Reset);
    assert_eq!(dbuf.content[35 * bw].bg, Color::Reset);
    let wi = t.app.layout.watchlist_inner;
    let def_scalar_cell = (wi.y..wi.y + wi.height)
        .find_map(|y| {
            let row = &dbuf.content
                [y as usize * bw + wi.x as usize..y as usize * bw + (wi.x + wi.width) as usize];
            row.windows(4)
                .find(|w| {
                    w[0].symbol() == "1"
                        && w[1].symbol() == "2"
                        && w[2].symbol() == "."
                        && w[3].symbol() == "6"
                })
                .map(|w| &w[0])
        })
        .expect("default scalar cell");
    assert_eq!(def_scalar_cell.bg, Color::Reset);
    let def_sel_cell = (ti.y..ti.y + ti.height)
        .find_map(|y| {
            let row = &dbuf.content
                [y as usize * bw + ti.x as usize..y as usize * bw + (ti.x + ti.width) as usize];
            row.windows(7)
                .find(|w| {
                    w.iter()
                        .map(|c| c.symbol())
                        .eq(["B", "a", "t", "t", "e", "r", "y"])
                })
                .map(|w| &w[0])
        })
        .expect("default selected tree row");
    assert!(def_sel_cell.modifier.contains(Modifier::REVERSED));

    // Live-previewing catppuccin-latte paints its light bg; Esc reverts to Color::Reset.
    open_picker(&mut t);
    t.type_str("catppuccin latte");
    assert_eq!(t.app.theme.name, "catppuccin-latte");
    let latte_bg = Theme::by_id("catppuccin-latte").unwrap().bg;
    assert_ne!(latte_bg, Color::Reset);
    assert_eq!(t.app.theme.bg, latte_bg);
    let _ = t.render();
    let lbuf = t.term.backend().buffer();
    assert_eq!(
        lbuf.content[(ti.y + ti.height - 1) as usize * bw + ti.x as usize].bg,
        latte_bg
    );
    t.key(KeyCode::Esc);
    assert_eq!(t.app.theme.name, "default");
    let _ = t.render();
    let rbuf = t.term.backend().buffer();
    assert_eq!(
        rbuf.content[(ti.y + ti.height - 1) as usize * bw + ti.x as usize].bg,
        Color::Reset
    );

    // All 6 new config.ui.colors slots override cleanly and take effect on render.
    let overrides = [
        ("bg", "#112233", Color::Rgb(0x11, 0x22, 0x33)),
        ("surface", "#223344", Color::Rgb(0x22, 0x33, 0x44)),
        ("hud_bg", "#334455", Color::Rgb(0x33, 0x44, 0x55)),
        ("fg", "#DDEEFF", Color::Rgb(0xDD, 0xEE, 0xFF)),
        ("selection_bg", "#445566", Color::Rgb(0x44, 0x55, 0x66)),
        ("selection_fg", "#FFEEDD", Color::Rgb(0xFF, 0xEE, 0xDD)),
    ];
    for (slot, hex, _) in overrides {
        t.app.config.ui.colors.insert(slot.into(), hex.into());
    }
    assert!(!t.app.reload_ui_settings());
    assert_eq!(t.app.theme.overrides_applied, 6);
    assert_eq!(t.app.theme.bg, overrides[0].2);
    assert_eq!(t.app.theme.surface, overrides[1].2);
    assert_eq!(t.app.theme.hud_bg, overrides[2].2);
    assert_eq!(t.app.theme.fg, overrides[3].2);
    assert_eq!(t.app.theme.selection_bg, overrides[4].2);
    assert_eq!(t.app.theme.selection_fg, overrides[5].2);
    let _ = t.render();
    let obuf = t.term.backend().buffer();
    let ti = t.app.layout.tree_inner;
    assert_eq!(
        obuf.content[(ti.y + ti.height - 1) as usize * bw + (ti.x + ti.width - 1) as usize].bg,
        overrides[0].2
    );
    assert_eq!(obuf.content[0].bg, overrides[2].2);
    let wi = t.app.layout.watchlist_inner;
    let ov_scalar = (wi.y..wi.y + wi.height)
        .find_map(|y| {
            let row = &obuf.content
                [y as usize * bw + wi.x as usize..y as usize * bw + (wi.x + wi.width) as usize];
            row.windows(4)
                .find(|w| {
                    w[0].symbol() == "1"
                        && w[1].symbol() == "2"
                        && w[2].symbol() == "."
                        && w[3].symbol() == "6"
                })
                .map(|w| &w[0])
        })
        .expect("overridden scalar cell");
    assert_eq!(ov_scalar.bg, overrides[1].2);
    let ov_sel = (ti.y..ti.y + ti.height)
        .find_map(|y| {
            let row = &obuf.content
                [y as usize * bw + ti.x as usize..y as usize * bw + (ti.x + ti.width) as usize];
            row.windows(7)
                .find(|w| {
                    w.iter()
                        .map(|c| c.symbol())
                        .eq(["B", "a", "t", "t", "e", "r", "y"])
                })
                .map(|w| &w[0])
        })
        .expect("overridden selected tree row");
    assert_eq!(ov_sel.bg, overrides[4].2);
    assert_eq!(ov_sel.fg, overrides[5].2);
}

#[test]
fn theme_modals_zero_reset_holes_and_responsive_sizes() {
    use crate::app::{EditorSource, PromptKind, SettingsRow, SETTINGS_ROWS};
    use crate::config::SavedTarget;
    use crate::ui::theme::Theme;
    use ratatui::layout::Rect;
    use ratatui::style::Color;

    let assert_rect_no_reset = |buf: &ratatui::buffer::Buffer, rect: Rect, label: &str| {
        let bw = buf.area.width as usize;
        for y in rect.y..rect.y.saturating_add(rect.height).min(buf.area.height) {
            for x in rect.x..rect.x.saturating_add(rect.width).min(buf.area.width) {
                let cell = &buf.content[y as usize * bw + x as usize];
                assert_ne!(cell.bg, Color::Reset, "{label} Reset hole at ({x},{y})");
            }
        }
    };

    for id in ["catppuccin-latte", "tokyo-night"] {
        let mut t = Tui::with_size(120, 36);
        t.connect();
        t.app.config.ui.theme = id.into();
        assert!(!t.app.reload_ui_settings(), "unexpected warning for {id}");
        let th = t.app.theme.clone();
        t.app.config.saved_targets.push(SavedTarget {
            name: "Practice".into(),
            ip: "10.99.86.2".into(),
        });
        seed_slot(&mut t, 1, "drive", &["Drive/Pose2d"]);
        t.feed(vec![
            ("SmartDashboard/Battery", NtValue::Double(12.6)),
            ("Other/Unpinned", NtValue::Double(1.0)),
        ]);
        feed_pose2d(&mut t, "Drive/Pose2d", 2.0, 4.1, 0.0);

        // Normal mode with empty Watchlist + Inspector + Tree + HUD.
        t.app.watchlist.clear();
        let _ = t.render();
        let buf = t.term.backend().buffer();
        assert_rect_no_reset(buf, t.app.layout.hud_area, &format!("{id} HUD"));
        assert_rect_no_reset(buf, t.app.layout.tree_area, &format!("{id} Tree"));
        assert_rect_no_reset(
            buf,
            t.app.layout.inspector_area,
            &format!("{id} Inspector (empty wl)"),
        );
        assert_rect_no_reset(
            buf,
            t.app.layout.watchlist_area,
            &format!("{id} empty Watchlist"),
        );

        // Watchlist group header + field card + Inspector populated.
        t.app.watchlist = vec![
            MatrixSource::Glob("SmartDashboard".into()),
            MatrixSource::Topic("Drive/Pose2d".into()),
        ];
        t.jump("SmartDashboard/Battery");
        let lines = t.render();
        let full = lines.join("\n");
        assert!(full.contains("SmartDashboard"), "{id} missing group header");
        let buf = t.term.backend().buffer();
        assert_rect_no_reset(
            buf,
            t.app.layout.watchlist_area,
            &format!("{id} Watchlist group header"),
        );
        assert_rect_no_reset(buf, t.app.layout.inspector_area, &format!("{id} Inspector"));

        // Search (non-pinned selected row must carry selection_fg and selection_bg on mark_rev).
        t.key(KeyCode::Char('/'));
        t.type_str("Unpinned");
        assert_eq!(t.app.mode, Mode::Search);
        assert!(
            !t.app.is_pinned("Other/Unpinned"),
            "{id} Other/Unpinned must remain unpinned"
        );
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("search overlay rect");
        let sbuf = t.term.backend().buffer();
        let bw = sbuf.area.width as usize;
        assert_rect_no_reset(sbuf, ov, &format!("{id} Search"));
        let mark_cell = &sbuf.content[(ov.y + 2) as usize * bw + (ov.x + 2) as usize];
        assert_eq!(
            mark_cell.bg, th.selection_bg,
            "{id} Search non-pinned mark bg"
        );
        assert_eq!(
            mark_cell.fg, th.selection_fg,
            "{id} Search non-pinned mark fg"
        );
        t.key(KeyCode::Esc);

        // FieldView.
        t.app.field_view = Some("Drive/Pose2d".into());
        t.app.mode = Mode::FieldView;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("field view overlay rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} FieldView"));
        t.app.field_view = None;

        // Edit.
        t.app.edit_topic = Some("SmartDashboard/Battery".into());
        t.app.edit_input.set("12.6".into());
        t.app.mode = Mode::Edit;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("edit overlay rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} Edit"));

        // Connect.
        t.app.mode = Mode::Connect;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("connect overlay rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} Connect"));

        // Prompt variants.
        for (name, kind) in [
            ("Prompt::AddTarget", PromptKind::AddTarget),
            ("Prompt::SavePreset", PromptKind::SavePreset { slot: 0 }),
            ("Prompt::SetEditor", PromptKind::SetEditor),
        ] {
            t.app.prompt_kind = kind;
            t.app.prompt_input.set("demo".into());
            t.app.mode = Mode::Prompt;
            let _ = t.render();
            let ov = t.app.layout.overlay_rect.expect("prompt overlay rect");
            assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} {name}"));
        }

        // ConfirmClearPreset.
        t.app.clear_preset_slot = Some(0);
        t.app.mode = Mode::ConfirmClearPreset;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("confirm clear rect");
        assert_rect_no_reset(
            t.term.backend().buffer(),
            ov,
            &format!("{id} ConfirmClearPreset"),
        );

        // ConfirmOpenEditor.
        t.app.pending_editor = Some(("nano".into(), EditorSource::Config));
        t.app.mode = Mode::ConfirmOpenEditor;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("confirm editor rect");
        assert_rect_no_reset(
            t.term.backend().buffer(),
            ov,
            &format!("{id} ConfirmOpenEditor"),
        );

        // PickTarget.
        t.app.picker_cursor = 0;
        t.app.mode = Mode::PickTarget;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("pick target rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} PickTarget"));

        // PickPreset.
        t.app.picker_cursor = 0;
        t.app.mode = Mode::PickPreset;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("pick preset rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} PickPreset"));

        // PickOption.
        t.app.chooser_dir = Some("Auto".into());
        t.app.chooser_options = vec!["Option A".into(), "Option B".into()];
        t.app.chooser_active = Some("Option A".into());
        t.app.chooser_cursor = 0;
        t.app.mode = Mode::PickOption;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("pick option rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} PickOption"));

        // ValueView.
        t.app.value_view_topic = Some("SmartDashboard/Battery".into());
        t.app.mode = Mode::ValueView;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("value view rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} ValueView"));

        // SettingsView.
        t.app.mode = Mode::SettingsView;
        let _ = t.render();
        let ov = t.app.layout.overlay_rect.expect("settings view rect");
        assert_rect_no_reset(t.term.backend().buffer(), ov, &format!("{id} SettingsView"));
    }

    // SettingsRow::Theme preserves (+6) override suffix when truncating Catppuccin Mocha at 90x20.
    let mut ov_t = Tui::with_size(90, 20);
    ov_t.app.config.ui.theme = "catppuccin".into();
    for (slot, hex) in [
        ("bg", "#112233"),
        ("surface", "#223344"),
        ("hud_bg", "#334455"),
        ("fg", "#DDEEFF"),
        ("selection_bg", "#445566"),
        ("selection_fg", "#FFEEDD"),
    ] {
        ov_t.app.config.ui.colors.insert(slot.into(), hex.into());
    }
    assert!(!ov_t.app.reload_ui_settings());
    ov_t.key(KeyCode::Char(','));
    ov_t.app.settings_table_cursor = SETTINGS_ROWS
        .iter()
        .position(|r| *r == SettingsRow::Theme)
        .unwrap();
    let ov_lines = ov_t.render();
    let ov_rect = ov_t.app.layout.overlay_rect.expect("90x20 settings rect");
    assert_overlay_borders_intact(&ov_lines, ov_rect, 90);
    let theme_row = ov_t.app.layout.settings_table_row_rects[0].1;
    let theme_text = &ov_lines[theme_row.y as usize];
    assert!(
        theme_text.contains("(+6)"),
        "expected preserved (+6) suffix on Catppuccin Mocha at 90x20: {theme_text}"
    );
    assert!(
        theme_text.contains('…'),
        "expected ellipsized label before (+6) at 90x20: {theme_text}"
    );

    // SettingsTable 8-col swatch fallback (42x14 -> value_w == 18) keeps selection_bg seamless.
    let mut mid_st = Tui::with_size(42, 14);
    mid_st.app.config.ui.theme = "catppuccin-latte".into();
    assert!(!mid_st.app.reload_ui_settings());
    let mid_th = Theme::by_id("catppuccin-latte").unwrap();
    mid_st.key(KeyCode::Char(','));
    let mlines = mid_st.render();
    let mov = mid_st.app.layout.overlay_rect.expect("42x14 settings rect");
    assert_overlay_borders_intact(&mlines, mov, 42);
    let mbuf = mid_st.term.backend().buffer();
    let mbw = mbuf.area.width as usize;
    let mrow = mid_st.app.layout.settings_table_row_rects[0].1;
    let first_dot_x = (mrow.x as usize..(mrow.x + mrow.width) as usize)
        .find(|&x| mbuf.content[mrow.y as usize * mbw + x].symbol() == "●")
        .expect("first swatch dot at 42x14");
    assert_eq!(
        mbuf.content[mrow.y as usize * mbw + first_dot_x - 1].bg,
        mid_th.selection_bg,
        "gap before 8-col swatch pill must not leave a surface notch on selected row"
    );

    // SettingsTable borders intact at 48x14 and 20x12; 0x0 leaves overlay_rect None for both modals.
    for (w, h) in [(48u16, 14u16), (20, 12)] {
        let mut st = Tui::with_size(w, h);
        st.app.config.ui.theme = "catppuccin-latte".into();
        assert!(!st.app.reload_ui_settings());
        st.key(KeyCode::Char(','));
        let slines = st.render();
        let sov = st.app.layout.overlay_rect.expect("settings overlay rect");
        assert_overlay_borders_intact(&slines, sov, w as usize);
        assert_rect_no_reset(
            st.term.backend().buffer(),
            sov,
            &format!("Settings {w}x{h}"),
        );
    }

    let mut zero_st = Tui::with_size(0, 0);
    zero_st.app.config.ui.theme = "catppuccin-latte".into();
    assert!(!zero_st.app.reload_ui_settings());
    zero_st.key(KeyCode::Char(','));
    let _ = zero_st.render();
    assert!(zero_st.app.layout.overlay_rect.is_none());
    assert!(zero_st.app.layout.settings_table_row_rects.is_empty());

    let mut zero_tp = Tui::with_size(0, 0);
    zero_tp.app.config.ui.theme = "catppuccin-latte".into();
    assert!(!zero_tp.app.reload_ui_settings());
    zero_tp.app.mode = Mode::ThemePicker;
    let _ = zero_tp.render();
    assert!(zero_tp.app.layout.overlay_rect.is_none());
}

// ---------------------------------------------------------------------------
// Interactive Settings Table (`,` / Settings: Open Settings Table)
// ---------------------------------------------------------------------------

#[test]
fn settings_table_edits_persists_resets_and_syncs_mouse() {
    use crate::app::{SettingsRow, SETTINGS_ROWS};
    use crate::ui::theme::THEME_PRESETS;

    let row_idx = |target: SettingsRow| {
        SETTINGS_ROWS
            .iter()
            .position(|r| *r == target)
            .expect("row present in SETTINGS_ROWS")
    };
    let read_saved_json = |path: &std::path::Path| -> serde_json::Value {
        let raw = std::fs::read_to_string(path).expect("config.json saved");
        serde_json::from_str(&raw).expect("valid config.json")
    };

    let mut t = Tui::with_size(90, 20);
    let cfg_path = crate::config::Config::path();
    let _ = std::fs::remove_file(&cfg_path);

    // Entry point 1: command palette (:settings table).
    t.key(KeyCode::Char(':'));
    t.type_str("settings table");
    assert_eq!(t.key(KeyCode::Enter), UiAction::None);
    assert_eq!(t.app.mode, Mode::SettingsTable);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::Normal);

    // Entry point 2: Normal-mode ',' shortcut.
    t.key(KeyCode::Char(','));
    assert_eq!(t.app.mode, Mode::SettingsTable);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::Normal);

    // Entry point 3: 'e' from SettingsView (and verify updated body hint).
    t.app.mode = Mode::SettingsView;
    let sv_lines = t.render();
    let sv_text = sv_lines.join("\n");
    assert!(sv_text.contains("press e for Settings Table"), "{sv_text}");
    assert!(sv_text.contains("j/k scroll  [Esc] close"), "{sv_text}");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::SettingsTable);

    // Theme: h/l live-cycles and persists; Enter opens ThemePicker and returns on Esc/Enter.
    t.app.settings_table_cursor = row_idx(SettingsRow::Theme);
    t.key(KeyCode::Char('l'));
    let next_id = THEME_PRESETS[1].id;
    assert_eq!(t.app.config.ui.theme, next_id);
    assert_eq!(t.app.theme.name, next_id);
    assert_eq!(read_saved_json(&cfg_path)["ui"]["theme"], next_id);
    t.key(KeyCode::Char('h'));
    assert_eq!(t.app.config.ui.theme, "default");
    assert_eq!(t.app.theme.name, "default");

    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    assert!(t.app.theme_return_to_settings);
    t.type_str("drac");
    assert_eq!(t.app.theme.name, "dracula");
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::SettingsTable);
    assert!(!t.app.theme_return_to_settings);
    assert_eq!(t.app.config.ui.theme, "default");
    assert_eq!(t.app.theme.name, "default");

    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    t.type_str("drac");
    assert_eq!(t.app.theme.name, "dracula");
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::SettingsTable);
    assert!(!t.app.theme_return_to_settings);
    assert_eq!(t.app.config.ui.theme, "dracula");
    assert_eq!(t.app.theme.name, "dracula");
    assert_eq!(read_saved_json(&cfg_path)["ui"]["theme"], "dracula");

    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    assert!(t.app.theme_return_to_settings);
    t.type_str("nord");
    assert_eq!(t.app.theme.name, "nord");
    t.app
        .handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(t.app.mode, Mode::SettingsTable);
    assert!(!t.app.theme_return_to_settings);
    assert_eq!(t.app.config.ui.theme, "dracula");
    assert_eq!(t.app.theme.name, "dracula");

    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    assert!(t.app.theme_return_to_settings);
    t.type_str("nord");
    assert_eq!(t.app.theme.name, "nord");
    let _ = t.render();
    let picker_ov = t.app.layout.overlay_rect.expect("theme picker overlay");
    assert!(
        picker_ov.x > 0,
        "expected margin outside picker: {picker_ov:?}"
    );
    t.app.handle_mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::empty(),
    });
    assert_eq!(t.app.mode, Mode::SettingsTable);
    assert!(!t.app.theme_return_to_settings);
    assert_eq!(t.app.config.ui.theme, "dracula");
    assert_eq!(t.app.theme.name, "dracula");

    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    assert!(t.app.theme_return_to_settings);
    t.type_str("zzzzz");
    assert!(t.app.theme_matches.is_empty());
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ThemePicker);
    assert!(t.app.theme_return_to_settings);
    t.key(KeyCode::Esc);
    assert_eq!(t.app.mode, Mode::SettingsTable);
    assert!(!t.app.theme_return_to_settings);
    assert_eq!(t.app.config.ui.theme, "dracula");
    assert_eq!(t.app.theme.name, "dracula");

    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.ui.theme, "default");
    assert_eq!(t.app.theme.name, "default");

    // TreeWidthPct & TreeHeightPct: h/l stepping/clamping + inline edit validation + Esc cancel.
    t.app.settings_table_cursor = row_idx(SettingsRow::TreeWidthPct);
    assert_eq!(t.app.config.ui.tree_width_pct, 35);
    t.key(KeyCode::Char('l'));
    assert_eq!(t.app.config.ui.tree_width_pct, 40);
    assert_eq!(read_saved_json(&cfg_path)["ui"]["tree_width_pct"], 40);
    for _ in 0..10 {
        t.key(KeyCode::Char('l'));
    }
    assert_eq!(t.app.config.ui.tree_width_pct, 60);
    for _ in 0..12 {
        t.key(KeyCode::Char('h'));
    }
    assert_eq!(t.app.config.ui.tree_width_pct, 20);
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    t.app.settings_table_input.set("99".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    t.app.settings_table_input.set("42".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_none());
    assert_eq!(t.app.config.ui.tree_width_pct, 42);
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.ui.tree_width_pct, 35);

    t.app.settings_table_cursor = row_idx(SettingsRow::TreeHeightPct);
    t.key(KeyCode::Char('h'));
    assert_eq!(t.app.config.ui.tree_height_pct, 65);
    for _ in 0..10 {
        t.key(KeyCode::Char('h'));
    }
    assert_eq!(t.app.config.ui.tree_height_pct, 30);
    for _ in 0..15 {
        t.key(KeyCode::Char('l'));
    }
    assert_eq!(t.app.config.ui.tree_height_pct, 85);
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    t.app.settings_table_input.set("12".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    // Esc cancels inline edit without closing the table.
    t.key(KeyCode::Esc);
    assert!(!t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_none());
    assert_eq!(t.app.mode, Mode::SettingsTable);
    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("75".into());
    t.key(KeyCode::Enter);
    assert_eq!(t.app.config.ui.tree_height_pct, 75);
    assert_eq!(read_saved_json(&cfg_path)["ui"]["tree_height_pct"], 75);
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.ui.tree_height_pct, 70);

    // MouseSupport: toggle & reset return UiAction::SyncMouse and persist.
    t.app.settings_table_cursor = row_idx(SettingsRow::MouseSupport);
    assert_eq!(t.key(KeyCode::Enter), UiAction::SyncMouse(false));
    assert!(!t.app.config.ui.mouse);
    assert_eq!(read_saved_json(&cfg_path)["ui"]["mouse"], false);
    assert_eq!(t.key(KeyCode::Char('r')), UiAction::SyncMouse(true));
    assert!(t.app.config.ui.mouse);
    assert_eq!(read_saved_json(&cfg_path)["ui"]["mouse"], true);

    // FieldAlliance & FieldMap (clears walls_file).
    t.app.settings_table_cursor = row_idx(SettingsRow::FieldAlliance);
    t.key(KeyCode::Enter);
    assert_eq!(t.app.config.field.alliance, "red");
    assert_eq!(read_saved_json(&cfg_path)["field"]["alliance"], "red");
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.field.alliance, "blue");

    t.app.settings_table_cursor = row_idx(SettingsRow::FieldMap);
    t.app.config.field.walls_file = Some("custom-field.json".into());
    t.key(KeyCode::Char('l'));
    assert!(t.app.config.field.walls_file.is_none());
    assert_eq!(t.app.config.field.map, "2024-crescendo");
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.field.map, "2026-rebuilt");
    assert!(t.app.config.field.walls_file.is_none());

    // RobotLengthM & RobotWidthM: h/l ±0.05 + inline edit with trailing 'm' + out-of-range error.
    t.app.settings_table_cursor = row_idx(SettingsRow::RobotLengthM);
    t.key(KeyCode::Char('l'));
    assert!((t.app.config.field.robot_length_m - 0.95).abs() < 1e-6);
    t.key(KeyCode::Char('h'));
    assert!((t.app.config.field.robot_length_m - 0.90).abs() < 1e-6);
    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("5.00".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    t.app.settings_table_input.set("1.25 m".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert!((t.app.config.field.robot_length_m - 1.25).abs() < 1e-6);
    t.key(KeyCode::Char('r'));
    assert!((t.app.config.field.robot_length_m - 0.90).abs() < 1e-6);

    t.app.settings_table_cursor = row_idx(SettingsRow::RobotWidthM);
    t.key(KeyCode::Char('l'));
    assert!((t.app.config.field.robot_width_m - 0.95).abs() < 1e-6);
    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("0.05".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    t.app.settings_table_input.set("0.80m".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert!((t.app.config.field.robot_width_m - 0.80).abs() < 1e-6);
    t.key(KeyCode::Char('r'));
    assert!((t.app.config.field.robot_width_m - 0.90).abs() < 1e-6);

    // Session-only toggles: PoseTrail & HideInternalTopics.
    t.app.settings_table_cursor = row_idx(SettingsRow::PoseTrail);
    assert!(t.app.show_pose_trail);
    t.key(KeyCode::Enter);
    assert!(!t.app.show_pose_trail);
    t.key(KeyCode::Char('r'));
    assert!(t.app.show_pose_trail);

    t.app.settings_table_cursor = row_idx(SettingsRow::HideInternalTopics);
    assert!(!t.app.hide_internal_topics);
    t.key(KeyCode::Char(' '));
    assert!(t.app.hide_internal_topics);
    t.key(KeyCode::Char('r'));
    assert!(!t.app.hide_internal_topics);

    // ExternalEditor: rejects directory & invalid quote, saves valid command, blank resets.
    t.app.settings_table_cursor = row_idx(SettingsRow::ExternalEditor);
    t.key(KeyCode::Enter);
    t.app
        .settings_table_input
        .set(std::env::temp_dir().display().to_string());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());

    t.app.settings_table_input.set("nvim 'unclosed".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());

    t.app.settings_table_input.set("code --wait".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert_eq!(t.app.config.system.editor.as_deref(), Some("code --wait"));
    assert_eq!(
        read_saved_json(&cfg_path)["system"]["editor"],
        "code --wait"
    );

    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("   ".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert!(t.app.config.system.editor.is_none());

    // SshUser & RestartCmd: reject empty, save valid, reset to default.
    t.app.settings_table_cursor = row_idx(SettingsRow::SshUser);
    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("   ".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    t.app.settings_table_input.set("lvuser".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert_eq!(t.app.config.system.ssh_user, "lvuser");
    t.key(KeyCode::Char('r'));
    assert_eq!(t.app.config.system.ssh_user, "admin");

    t.app.settings_table_cursor = row_idx(SettingsRow::RestartCmd);
    t.key(KeyCode::Enter);
    t.app.settings_table_input.set("".into());
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    assert!(t.app.settings_table_error.is_some());
    t.app
        .settings_table_input
        .set("systemctl restart robot".into());
    t.key(KeyCode::Enter);
    assert!(!t.app.settings_table_editing);
    assert_eq!(t.app.config.system.restart_cmd, "systemctl restart robot");
    t.key(KeyCode::Char('r'));
    assert_eq!(
        t.app.config.system.restart_cmd,
        "/usr/local/frc/bin/frcRunRobot.sh restart"
    );

    // OpenConfigFile: clean error toast when unset, ConfirmOpenEditor when configured.
    t.app.settings_table_cursor = row_idx(SettingsRow::OpenConfigFile);
    t.app.toasts.clear();
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(
        t.toast_text().to_ascii_lowercase().contains("editor"),
        "expected missing-editor toast, got {:?}",
        t.toast_text()
    );

    t.app.config.system.editor = Some("code --wait".into());
    t.key(KeyCode::Char(','));
    t.app.settings_table_cursor = row_idx(SettingsRow::OpenConfigFile);
    t.key(KeyCode::Enter);
    assert_eq!(t.app.mode, Mode::ConfirmOpenEditor);
}

#[test]
fn settings_table_mouse_scroll_and_responsive_borders() {
    use crate::app::{SettingsRow, SETTINGS_ROWS};
    use crate::ui::theme::Theme;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::style::Modifier;

    let mouse = |kind: MouseEventKind, column: u16, row: u16| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let row_idx = |target: SettingsRow| {
        SETTINGS_ROWS
            .iter()
            .position(|r| *r == target)
            .expect("row present in SETTINGS_ROWS")
    };
    let row_rect = |t: &Tui, idx: usize| {
        t.app
            .layout
            .settings_table_row_rects
            .iter()
            .find(|(i, _)| *i == idx)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("row {idx} rect missing"))
    };

    let mut t = Tui::with_size(90, 20);
    t.key(KeyCode::Char(','));
    assert_eq!(t.app.mode, Mode::SettingsTable);

    // 90x20: intact borders, CONTROL column visible, non-reversed Theme swatch dots.
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("settings table overlay");
    assert_overlay_borders_intact(&lines, ov, 90);
    let full = lines.join("\n");
    assert!(full.contains("SETTING"), "{full}");
    assert!(full.contains("VALUE"), "{full}");
    assert!(full.contains("CONTROL"), "{full}");
    assert!(full.contains("APPEARANCE"), "{full}");

    let theme_rect = row_rect(&t, row_idx(SettingsRow::Theme));
    let buf = t.term.backend().buffer();
    let bw = buf.area.width as usize;
    let dots: Vec<_> = (theme_rect.x as usize..(theme_rect.x + theme_rect.width) as usize)
        .filter_map(|x| {
            let cell = &buf.content[theme_rect.y as usize * bw + x];
            (cell.symbol() == "●").then_some(cell)
        })
        .collect();
    let expected = Theme::default_palette().swatches();
    assert_eq!(dots.len(), 4, "expected 4 swatch dots on Theme row");
    for (idx, cell) in dots.iter().enumerate() {
        assert_eq!(cell.fg, expected[idx], "swatch {idx} fg mismatch");
        assert!(
            !cell.modifier.contains(Modifier::REVERSED),
            "swatch {idx} must not be reversed on selected row"
        );
    }

    // Mouse wheel scrolls when not editing; ignored while inline editing.
    let start_cursor = t.app.settings_table_cursor;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, ov.x + 2, ov.y + 3));
    assert_eq!(t.app.settings_table_cursor, start_cursor + 1);
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    let edit_cursor = t.app.settings_table_cursor;
    t.app
        .handle_mouse(mouse(MouseEventKind::ScrollDown, ov.x + 2, ov.y + 3));
    assert_eq!(t.app.settings_table_cursor, edit_cursor);

    // Clicking an unselected row cancels active inline edit and selects that row.
    let _ = t.render();
    let mouse_idx = row_idx(SettingsRow::MouseSupport);
    let mouse_rect = row_rect(&t, mouse_idx);
    assert_eq!(
        t.app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            mouse_rect.x + 2,
            mouse_rect.y
        )),
        UiAction::None
    );
    assert!(!t.app.settings_table_editing);
    assert_eq!(t.app.settings_table_cursor, mouse_idx);

    // Clicking the already-selected MouseSupport row toggles it and returns SyncMouse(false).
    assert_eq!(
        t.app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            mouse_rect.x + 2,
            mouse_rect.y
        )),
        UiAction::SyncMouse(false)
    );
    assert!(!t.app.config.ui.mouse);

    // Re-enable mouse so we can verify click-outside dismissal while inline editing.
    t.app.config.ui.mouse = true;
    t.app.settings_table_cursor = row_idx(SettingsRow::TreeWidthPct);
    t.key(KeyCode::Enter);
    assert!(t.app.settings_table_editing);
    let _ = t.render();
    let ov = t.app.layout.overlay_rect.expect("settings table overlay");
    assert!(ov.x > 0, "expected margin outside modal: {ov:?}");
    assert_eq!(
        t.app
            .handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0)),
        UiAction::None
    );
    assert_eq!(t.app.mode, Mode::Normal);
    assert!(!t.app.settings_table_editing);
    let _ = t.render();
    assert!(t.app.layout.settings_table_row_rects.is_empty());

    // 90x20 scrolled + 120x36 full: long labels and control hints fit without ellipsis.
    t.key(KeyCode::Char(','));
    t.app.settings_table_cursor = row_idx(SettingsRow::ExternalEditor);
    let scrolled_lines = t.render();
    let scrolled_ov = t.app.layout.overlay_rect.expect("scrolled overlay");
    assert_overlay_borders_intact(&scrolled_lines, scrolled_ov, 90);
    let hide_line_90 = scrolled_lines
        .iter()
        .find(|l| l.contains("Hide Internal"))
        .expect("Hide Internal row at 90x20");
    assert!(
        hide_line_90.contains("Hide Internal (session)"),
        "{hide_line_90}"
    );
    assert!(!hide_line_90.contains('…'), "{hide_line_90}");
    let editor_line_90 = scrolled_lines
        .iter()
        .find(|l| l.contains("External Editor"))
        .expect("External Editor row at 90x20");
    assert!(
        editor_line_90.contains("Enter edit · blank=default"),
        "{editor_line_90}"
    );
    assert!(!editor_line_90.contains('…'), "{editor_line_90}");

    // Theme swatch dots reflect active ui.colors hex overrides after reload_ui_settings().
    t.app
        .config
        .ui
        .colors
        .insert("amber".into(), "#123456".into());
    assert!(!t.app.reload_ui_settings());
    t.app.settings_table_cursor = row_idx(SettingsRow::Theme);
    let ov_lines = t.render();
    let ov_rect = t.app.layout.overlay_rect.expect("override overlay");
    assert_overlay_borders_intact(&ov_lines, ov_rect, 90);
    let theme_rect = row_rect(&t, row_idx(SettingsRow::Theme));
    let buf = t.term.backend().buffer();
    let bw = buf.area.width as usize;
    let ov_dots: Vec<_> = (theme_rect.x as usize..(theme_rect.x + theme_rect.width) as usize)
        .filter_map(|x| {
            let cell = &buf.content[theme_rect.y as usize * bw + x];
            (cell.symbol() == "●").then_some(cell)
        })
        .collect();
    assert_eq!(ov_dots.len(), 4);
    assert_eq!(ov_dots[0].fg, ratatui::style::Color::Rgb(0x12, 0x34, 0x56));
    assert!(!ov_dots[0].modifier.contains(Modifier::REVERSED));
    assert!(
        ov_lines[theme_rect.y as usize].contains("(+1)"),
        "{}",
        ov_lines[theme_rect.y as usize]
    );

    // ANSI escape sanitization in SshUser value and settings_table_error.
    t.app.config.system.ssh_user = "\x1b[31mlvuser".into();
    t.app.settings_table_error = Some("\x1b[31mbad\x07err".into());
    t.app.settings_table_cursor = row_idx(SettingsRow::SshUser);
    let san_lines = t.render();
    let san_ov = t.app.layout.overlay_rect.expect("sanitized overlay");
    assert_overlay_borders_intact(&san_lines, san_ov, 90);
    let san_full = san_lines.join("\n");
    assert!(!san_full.contains('\x1b'), "{san_full}");
    assert!(!san_full.contains('\x07'), "{san_full}");
    assert!(san_full.contains("lvuser"), "{san_full}");
    assert!(san_full.contains("baderr"), "{san_full}");

    // 120x36: all rows visible without scrolling, long labels & hints untruncated.
    let mut wide = Tui::with_size(120, 36);
    wide.key(KeyCode::Char(','));
    let wlines = wide.render();
    let wov = wide.app.layout.overlay_rect.expect("wide overlay");
    assert_overlay_borders_intact(&wlines, wov, 120);
    let hide_line_120 = wlines
        .iter()
        .find(|l| l.contains("Hide Internal"))
        .expect("Hide Internal row at 120x36");
    assert!(
        hide_line_120.contains("Hide Internal (session)"),
        "{hide_line_120}"
    );
    assert!(!hide_line_120.contains('…'), "{hide_line_120}");
    let editor_line_120 = wlines
        .iter()
        .find(|l| l.contains("External Editor"))
        .expect("External Editor row at 120x36");
    assert!(
        editor_line_120.contains("Enter edit · blank=default"),
        "{editor_line_120}"
    );
    assert!(!editor_line_120.contains('…'), "{editor_line_120}");

    // 74x20: 2-column mode kicks in cleanly (no CONTROL header, Default untruncated).
    let mut mid = Tui::with_size(74, 20);
    mid.key(KeyCode::Char(','));
    let mlines = mid.render();
    let mov = mid.app.layout.overlay_rect.expect("74x20 overlay");
    assert_overlay_borders_intact(&mlines, mov, 74);
    let mfull = mlines.join("\n");
    assert!(mfull.contains("SETTING"), "{mfull}");
    assert!(mfull.contains("VALUE"), "{mfull}");
    assert!(!mfull.contains("CONTROL"), "{mfull}");
    assert!(mfull.contains("Default"), "{mfull}");

    // Narrow 40x12: intact borders, CONTROL column hidden, and active error bar intact.
    let mut narrow = Tui::with_size(40, 12);
    narrow.key(KeyCode::Char(','));
    let nlines = narrow.render();
    let nov = narrow.app.layout.overlay_rect.expect("narrow overlay rect");
    assert_overlay_borders_intact(&nlines, nov, 40);
    let nfull = nlines.join("\n");
    assert!(nfull.contains("SETTING"), "{nfull}");
    assert!(nfull.contains("VALUE"), "{nfull}");
    assert!(!nfull.contains("CONTROL"), "{nfull}");
    narrow.app.settings_table_cursor = row_idx(SettingsRow::TreeWidthPct);
    narrow.key(KeyCode::Enter);
    narrow.app.settings_table_input.set("99".into());
    narrow.key(KeyCode::Enter);
    assert!(narrow.app.settings_table_editing);
    assert!(narrow.app.settings_table_error.is_some());
    let nerr_lines = narrow.render();
    let nerr_ov = narrow.app.layout.overlay_rect.expect("narrow error rect");
    assert_overlay_borders_intact(&nerr_lines, nerr_ov, 40);
    let nerr_full = nerr_lines.join("\n");
    assert!(nerr_full.contains("enter an integer"), "{nerr_full}");

    // 0x0 render does not panic and clears overlay_rect / row rects.
    let mut zero = Tui::with_size(0, 0);
    zero.key(KeyCode::Char(','));
    let _ = zero.render();
    assert!(zero.app.layout.overlay_rect.is_none());
    assert!(zero.app.layout.settings_table_row_rects.is_empty());
}

// ---------------------------------------------------------------------------
// WPILib 2027 / Systemcore seamless TUI support
// ---------------------------------------------------------------------------

#[test]
fn hud_formats_ipv6_and_non_default_ports() {
    for (target, expected_addr) in [
        ("[::1]:5810", "::1"),
        ("172.27.0.1:6810", "172.27.0.1:6810"),
        ("[::1]:6810", "[::1]:6810"),
    ] {
        let mut t = Tui::new();
        t.app.target = target.into();
        t.app.set_connected(target.into());
        let l0 = t.render().remove(0);
        assert!(
            l0.contains(&format!("[CONNECTED ({expected_addr})]")),
            "target={target}: {l0}"
        );
        assert!(
            !l0.contains("[Systemcore]"),
            "unexpected [Systemcore] badge for {target}: {l0}"
        );
        assert!(
            !l0.contains("Systemcore"),
            "unexpected Systemcore label for {target}: {l0}"
        );
    }

    let mut offline = Tui::new();
    offline.app.target = "[::1]:6810".into();
    offline.app.set_disconnected();
    let l0 = offline.render().remove(0);
    assert!(l0.contains("DISCONNECTED"), "{l0}");
    assert!(l0.contains("[::1]:6810"), "{l0}");
    assert!(!l0.contains("Systemcore"), "{l0}");
}

#[test]
fn connect_picker_scrolls_aligns_and_settings_view_fits_90x20() {
    use crate::config::{Config, SavedTarget};

    let sys_usb_ip = if cfg!(target_os = "windows") {
        "172.26.0.1:5810"
    } else {
        "172.27.0.1:5810"
    };
    let expected_defaults = [
        ("Simulation", "127.0.0.1:5810"),
        ("Systemcore", "robot.local:5810"),
        ("Systemcore USB", sys_usb_ip),
        ("Systemcore Wi-Fi", "172.30.0.1:5810"),
        ("roboRIO USB", "172.22.11.2:5810"),
    ];

    let defaults = Config::with_defaults();
    assert_eq!(defaults.saved_targets.len(), expected_defaults.len());
    for (got, (name, ip)) in defaults.saved_targets.iter().zip(expected_defaults) {
        assert_eq!(got.name, name);
        assert_eq!(got.ip, ip);
    }

    // Connect picker aligns IP columns across all 5 defaults (including Systemcore Wi-Fi).
    let mut t = Tui::with_size(90, 20);
    t.key(KeyCode::Char('c'));
    assert_eq!(t.app.mode, Mode::Connect);
    let lines = t.render();
    let ov = t.app.layout.overlay_rect.expect("connect overlay");
    assert_overlay_borders_intact(&lines, ov, 90);
    let mut ip_cols = Vec::new();
    for (name, ip) in expected_defaults {
        let row = lines
            .iter()
            .find(|l| l.contains(name) && l.contains(ip))
            .unwrap_or_else(|| panic!("missing row for {name} / {ip}:\n{}", lines.join("\n")));
        let name_end_byte = row.find(name).expect("name") + name.len();
        let ip_byte = row.find(ip).expect("ip");
        assert!(
            ip_byte > name_end_byte,
            "missing gap between {name} and {ip}: {row}"
        );
        ip_cols.push(row[..ip_byte].chars().count());
    }
    assert!(
        ip_cols.iter().all(|&col| col == ip_cols[0]),
        "unaligned IP columns {ip_cols:?}:\n{}",
        lines.join("\n")
    );

    // Scrolling in Connect picker with >11 targets on 90x20 brings the last target into view.
    t.app.config.saved_targets = (0..15)
        .map(|i| SavedTarget {
            name: format!("Target{i:02}"),
            ip: format!("10.99.86.{}:5810", i + 2),
        })
        .collect();
    t.app.connect_cursor = 0;
    for _ in 0..14 {
        t.key(KeyCode::Down);
    }
    assert_eq!(t.app.connect_cursor, 14);
    let scrolled_lines = t.render();
    let scrolled_ov = t.app.layout.overlay_rect.expect("scrolled connect overlay");
    assert_overlay_borders_intact(&scrolled_lines, scrolled_ov, 90);
    let scrolled_text = scrolled_lines.join("\n");
    assert!(scrolled_text.contains("Target14"), "{scrolled_text}");
    assert!(!scrolled_text.contains("Target00"), "{scrolled_text}");
    assert!(scrolled_text.contains("[Enter] Connect"), "{scrolled_text}");

    // PickTarget supports g/G jumps.
    t.app.mode = Mode::PickTarget;
    t.app.picker_cursor = 0;
    t.key(KeyCode::Char('G'));
    assert_eq!(t.app.picker_cursor, 14);
    t.key(KeyCode::Char('g'));
    assert_eq!(t.app.picker_cursor, 0);

    // SettingsView at 90x20 shows the Settings Table hint without scrolling even with 5 defaults.
    let mut sv = Tui::with_size(90, 20);
    sv.app.mode = Mode::SettingsView;
    let sv_lines = sv.render();
    let sv_ov = sv.app.layout.overlay_rect.expect("settings overlay");
    assert_overlay_borders_intact(&sv_lines, sv_ov, 90);
    assert_eq!(sv.app.settings_scroll, 0);
    let sv_text = sv_lines.join("\n");
    assert!(sv_text.contains("press e for Settings Table"), "{sv_text}");
}

#[test]
fn selectable_chooser_two_level_trigger_and_retained_publish() {
    let mut t = Tui::with_size(120, 24);
    t.connect();
    t.feed(vec![
        (
            "SmartDashboard/Auto/.type",
            NtValue::Str("Selectable".into()),
        ),
        (
            "SmartDashboard/Auto/options",
            NtValue::StringArray(vec!["Left".into(), "Center".into(), "Right".into()]),
        ),
        (
            "SmartDashboard/Auto/selected/value",
            NtValue::Str("Left".into()),
        ),
        (
            "SmartDashboard/Auto/selected/tune",
            NtValue::Str("Right".into()),
        ),
    ]);
    t.app.expanded.insert("SmartDashboard".into());
    t.app.expanded.insert("SmartDashboard/Auto".into());
    t.app.expanded.insert("SmartDashboard/Auto/selected".into());
    t.app.bump_topology_gen();

    // [chooser] appears ONLY on the Selectable root directory, never on `selected/`.
    let lines = t.render();
    let auto_row = lines
        .iter()
        .find(|l| l.contains("Auto ("))
        .unwrap_or_else(|| panic!("Auto folder row missing:\n{}", lines.join("\n")));
    assert!(auto_row.contains("[chooser]"), "{auto_row}");
    let selected_row = lines
        .iter()
        .find(|l| l.contains("selected ("))
        .unwrap_or_else(|| panic!("selected folder row missing:\n{}", lines.join("\n")));
    assert!(!selected_row.contains("[chooser]"), "{selected_row}");
    assert!(t.app.is_chooser_dir("SmartDashboard/Auto"));
    assert!(!t.app.is_chooser_dir("SmartDashboard/Auto/selected"));

    let auto_idx = t
        .app
        .with_tree_rows(|rows| {
            rows.iter()
                .position(|r| !r.is_topic && r.path == "SmartDashboard/Auto")
        })
        .expect("missing SmartDashboard/Auto row");
    t.app.focus = Focus::Tree;
    t.app.tree_cursor = auto_idx;
    let inspect_text = t.text();
    assert!(
        inspect_text.contains("Active:") && inspect_text.contains("Left"),
        "{inspect_text}"
    );
    assert!(
        inspect_text.contains("Pending:") && inspect_text.contains("Right"),
        "{inspect_text}"
    );

    let triggers = [
        ("SmartDashboard/Auto", false),
        ("SmartDashboard/Auto/selected", false),
        ("SmartDashboard/Auto/selected/value", true),
        ("SmartDashboard/Auto/selected/tune", true),
    ];
    for (idx, (path, is_topic)) in triggers.iter().enumerate() {
        let row_idx = t
            .app
            .with_tree_rows(|rows| {
                rows.iter()
                    .position(|r| r.is_topic == *is_topic && r.path == *path)
            })
            .unwrap_or_else(|| panic!("missing tree row for {path}"));
        t.app.focus = Focus::Tree;
        t.app.tree_cursor = row_idx;
        t.key(KeyCode::Char('e'));
        assert_eq!(t.app.mode, Mode::PickOption, "trigger failed for {path}");
        let modal = t.text();
        assert!(modal.contains("* Left (active)"), "{modal}");
        assert!(modal.contains("Right (pending)"), "{modal}");
        if idx + 1 < triggers.len() {
            t.key(KeyCode::Esc);
            assert_eq!(t.app.mode, Mode::Normal);
        }
    }

    // Move to "Center" and confirm retained publish to <dir>/selected/tune.
    t.key(KeyCode::Char('g'));
    t.key(KeyCode::Char('j'));
    let action = t.key(KeyCode::Enter);
    match action {
        UiAction::Client(ClientCommand::Publish {
            topic,
            value,
            retained,
        }) => {
            assert_eq!(topic, "SmartDashboard/Auto/selected/tune");
            assert_eq!(value, NtValue::Str("Center".into()));
            assert!(retained);
        }
        other => panic!("expected retained Publish to selected/tune, got {other:?}"),
    }
    assert_eq!(t.app.mode, Mode::Normal);

    // Matching Selectable (selected/tune == selected/value) and 2026 String Chooser selected leaf
    // must not show a redundant Active: line in INSPECT.
    t.feed(vec![
        (
            "SmartDashboard/Auto/selected/tune",
            NtValue::Str("Left".into()),
        ),
        (
            "SmartDashboard/Mode/.type",
            NtValue::Str("String Chooser".into()),
        ),
        (
            "SmartDashboard/Mode/options",
            NtValue::StringArray(vec!["A".into(), "B".into()]),
        ),
        ("SmartDashboard/Mode/selected", NtValue::Str("A".into())),
        ("SmartDashboard/Mode/active", NtValue::Str("A".into())),
    ]);
    for topic in [
        "SmartDashboard/Auto/selected/tune",
        "SmartDashboard/Mode/selected",
    ] {
        t.jump(topic);
        let inspect = t.text();
        assert!(
            inspect.contains("Chooser: press e to pick option"),
            "{topic}: {inspect}"
        );
        assert!(
            !inspect.contains("Active:"),
            "redundant Active: on {topic}:\n{inspect}"
        );
        assert!(
            !inspect.contains("Pending:"),
            "redundant Pending: on {topic}:\n{inspect}"
        );
    }
}

#[test]
fn robust_tunable_edits_tune_with_value_type_hint_and_mutable_false_blocks() {
    use crate::app::ToastKind;

    let mut t = Tui::with_size(100, 24);
    t.connect();
    t.feed(vec![
        ("Drive/kP/value", NtValue::Double(0.25)),
        ("Sensors/Battery", NtValue::Double(12.4)),
        ("Arr/Nums", NtValue::DoubleArray(vec![1.0, 2.0])),
    ]);
    t.app
        .store
        .set_topic_tunable_flags("Drive/kP/value", Some(Some(true)), Some(Some(true)));
    t.app
        .store
        .set_topic_tunable_flags("Sensors/Battery", Some(Some(false)), Some(Some(false)));
    assert!(!t.app.store.topics.contains_key("Drive/kP/tune"));

    // Editing robust <base>/value publishes <base>/tune with value's Double type hint and retained=true.
    t.jump("Drive/kP/value");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Edit);
    t.type_str("1");
    let action = t.key(KeyCode::Enter);
    match action {
        UiAction::Client(ClientCommand::Publish {
            topic,
            value,
            retained,
        }) => {
            assert_eq!(topic, "Drive/kP/tune");
            assert_eq!(value, NtValue::Double(1.0));
            assert!(retained);
        }
        other => panic!("expected retained Double publish to Drive/kP/tune, got {other:?}"),
    }
    assert_eq!(
        t.app.store.topics["Drive/kP/value"].current,
        Some(NtValue::Double(0.25))
    );

    // mutable: Some(false) shows read-only in INSPECT, renders dim tag, and warns on e.
    t.jump("Sensors/Battery");
    let inspect_text = t.text();
    assert!(inspect_text.contains("read-only"), "{inspect_text}");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Normal);
    let ro_toast = t.app.toasts.last().expect("read-only toast");
    assert_eq!(ro_toast.kind, ToastKind::Warn);
    assert_eq!(ro_toast.msg, "topic is read-only");

    // Non-scalar topic still reports "topic type not editable".
    t.jump("Arr/Nums");
    t.key(KeyCode::Char('e'));
    assert_eq!(t.app.mode, Mode::Normal);
    let ns_toast = t.app.toasts.last().expect("non-scalar toast");
    assert_eq!(ns_toast.kind, ToastKind::Error);
    assert_eq!(ns_toast.msg, "topic type not editable");

    // Check unselected tree row type tag colors: dim for mutable=false, ok for editable value.
    let tag_fgs = |t: &mut Tui, needle: &str| -> Vec<ratatui::style::Color> {
        let lines = t.render();
        let (y, line) = lines
            .iter()
            .enumerate()
            .find(|(_, l)| l.contains(needle) && l.contains("[double]"))
            .unwrap_or_else(|| {
                panic!(
                    "row containing {needle:?} and [double] not found:\n{}",
                    lines.join("\n")
                )
            });
        let col = line[..line.find("[double]").expect("[double]")]
            .chars()
            .count();
        let buf = t.term.backend().buffer();
        let bw = buf.area.width as usize;
        (col..col + "[double]".len())
            .map(|x| buf.content[y * bw + x].fg)
            .collect()
    };
    let ro_fgs = tag_fgs(&mut t, "Battery");
    assert!(
        ro_fgs.iter().all(|&fg| fg == t.app.theme.muted),
        "expected dim tag for mutable=false: {ro_fgs:?}"
    );
    let rw_fgs = tag_fgs(&mut t, "value");
    assert!(
        rw_fgs.iter().all(|&fg| fg == t.app.theme.ok),
        "expected green tag for editable robust value: {rw_fgs:?}"
    );

    // Explicit mutable: Some(false) on <base>/tune blocks editing as read-only.
    t.feed(vec![
        ("Drive/kI/value", NtValue::Double(0.1)),
        ("Drive/kI/tune", NtValue::Double(0.1)),
    ]);
    t.app
        .store
        .set_topic_tunable_flags("Drive/kI/value", Some(Some(true)), Some(Some(true)));
    t.app
        .store
        .set_topic_tunable_flags("Drive/kI/tune", Some(Some(false)), Some(Some(false)));
    for topic in ["Drive/kI/value", "Drive/kI/tune"] {
        t.jump(topic);
        t.key(KeyCode::Char('e'));
        assert_eq!(t.app.mode, Mode::Normal, "{topic} should stay read-only");
        let toast = t.app.toasts.last().expect("read-only tune toast");
        assert_eq!(toast.kind, ToastKind::Warn, "{topic}: {toast:?}");
        assert_eq!(toast.msg, "topic is read-only", "{topic}: {toast:?}");
    }
}

#[test]
fn field_2027_center_origin_limelight_exclusion_single_pose_array_and_retarget_reset() {
    use riont_store::store::WpilibGeneration;

    let mut t = Tui::with_size(120, 36);
    t.connect();
    t.feed(vec![(
        "Robot/WPILibVersion",
        NtValue::Str("2027.1-1.0-beta".into()),
    )]);
    assert_eq!(t.app.effective_generation(), WpilibGeneration::Wpilib2027);

    let (raw_x, raw_y) = (1.5, -0.5);

    feed_pose2d(&mut t, "Drive/Pose", raw_x, raw_y, 0.0);
    t.feed(vec![("Field2d/.type", NtValue::Str("Field2d".into()))]);
    feed_raw_struct(
        &mut t,
        "Field2d/Robot",
        "struct:Pose2d[]",
        pose2d_array_payload(&[(raw_x, raw_y, 0.0)]),
    );
    feed_botpose(&mut t, "limelight/botpose_wpiblue", 2.0, 3.0, 45.0);

    // field_reading intentionally keeps raw native coordinates; wpilib2027_to_blue runs at render time.
    let pose = t
        .app
        .field_reading("Drive/Pose")
        .expect("Drive/Pose reading");
    assert!((pose.x - raw_x).abs() < 1e-9, "{pose:?}");
    assert!((pose.y - raw_y).abs() < 1e-9, "{pose:?}");

    let arr = t
        .app
        .field_reading("Field2d/Robot")
        .expect("Field2d/Robot reading");
    assert!((arr.x - raw_x).abs() < 1e-9, "{arr:?}");
    assert!((arr.y - raw_y).abs() < 1e-9, "{arr:?}");

    let ll = t
        .app
        .field_reading("limelight/botpose_wpiblue")
        .expect("limelight reading");
    assert!((ll.x - 2.0).abs() < 1e-9, "{ll:?}");
    assert!((ll.y - 3.0).abs() < 1e-9, "{ll:?}");

    // Render-time transform: 2027 moves Drive/Pose (x=+6.0, y=0.0 -> x_blue ≈ 2.27),
    // while Limelight botpose_wpiblue renders identically across 2026 and 2027.
    let canvas_rows = |gen_ver: &str, topic: &str| -> Vec<String> {
        let mut s = Tui::with_size(120, 36);
        s.connect();
        s.feed(vec![("Robot/WPILibVersion", NtValue::Str(gen_ver.into()))]);
        feed_pose2d(&mut s, "Drive/Pose", 6.0, 0.0, 0.0);
        feed_botpose(&mut s, "limelight/botpose_wpiblue", 2.0, 3.0, 45.0);
        s.app.field_view = Some(topic.into());
        s.app.mode = Mode::FieldView;
        s.render()
            .into_iter()
            .filter(|l| l.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)))
            .collect()
    };
    let pose_2027 = canvas_rows("2027.1-1.0-beta", "Drive/Pose");
    let pose_2026 = canvas_rows("2026.2.1", "Drive/Pose");
    assert!(!pose_2027.is_empty());
    assert_ne!(
        pose_2027, pose_2026,
        "2027 Drive/Pose must transform to blue-origin coordinates at render time"
    );
    let ll_2027 = canvas_rows("2027.1-1.0-beta", "limelight/botpose_wpiblue");
    let ll_2026 = canvas_rows("2026.2.1", "limelight/botpose_wpiblue");
    assert!(!ll_2027.is_empty());
    assert_eq!(
        ll_2027, ll_2026,
        "Limelight botpose_wpiblue must remain untransformed in 2027 mode"
    );

    // Single-element Pose2d[] in Red FieldView omits "1 poses" and keeps raw center-origin readout.
    t.app.config.field.alliance = "red".into();
    t.app.field_view = Some("Field2d/Robot".into());
    t.app.mode = Mode::FieldView;
    let fv = t.text();
    assert!(!fv.contains("1 poses"), "{fv}");
    assert!(fv.contains("x: 1.50 m"), "{fv}");
    assert!(fv.contains("y: -0.50 m"), "{fv}");
    assert!(
        !fv.contains(&format!("x: {:.2} m", t.app.field_map.length_m - raw_x)),
        "{fv}"
    );

    // Retargeting clears generation and alliance cleanly.
    t.feed(vec![("DriverStation/AllianceStationID", NtValue::Int(2))]);
    assert_eq!(t.app.fms_red, Some(true));
    t.key(KeyCode::Esc);
    t.key(KeyCode::Char('c'));
    t.type_str("127.0.0.1:5999");
    let action = t.key(KeyCode::Enter);
    assert!(matches!(
        action,
        UiAction::Client(ClientCommand::Retarget(ref tgt)) if tgt == "127.0.0.1:5999"
    ));
    assert_eq!(t.app.effective_generation(), WpilibGeneration::Unknown);
    assert_eq!(t.app.fms_red, None);
    assert!(t.app.store.topics.is_empty());
}

#[test]
fn driver_station_alliance_station_id_tints_field() {
    let mut t = Tui::new();
    t.connect();
    feed_pose2d(&mut t, "Drive/Pose", 4.0, 4.0, 0.0);
    t.pin_via_search("Drive/Pose");

    let has_braille_fg = |t: &mut Tui, color: ratatui::style::Color| -> bool {
        let _ = t.render();
        let area = t.app.layout.watchlist_area;
        let buf = t.term.backend().buffer();
        let bw = buf.area.width as usize;
        (area.y..area.y + area.height).any(|y| {
            (area.x..area.x + area.width).any(|x| {
                let cell = &buf.content[y as usize * bw + x as usize];
                cell.symbol()
                    .chars()
                    .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
                    && cell.fg == color
            })
        })
    };

    for id in 1..=3 {
        t.feed(vec![("DriverStation/AllianceStationID", NtValue::Int(id))]);
        assert_eq!(t.app.fms_red, Some(true), "station {id}");
        let red = t.app.theme.robot_red;
        let blue = t.app.theme.robot_blue;
        assert!(
            has_braille_fg(&mut t, red),
            "station {id} missing red glyph"
        );
        assert!(
            !has_braille_fg(&mut t, blue),
            "station {id} drew blue glyph"
        );
    }

    for id in 4..=6 {
        t.feed(vec![("DriverStation/AllianceStationID", NtValue::Int(id))]);
        assert_eq!(t.app.fms_red, Some(false), "station {id}");
        let red = t.app.theme.robot_red;
        let blue = t.app.theme.robot_blue;
        assert!(
            has_braille_fg(&mut t, blue),
            "station {id} missing blue glyph"
        );
        assert!(!has_braille_fg(&mut t, red), "station {id} drew red glyph");
    }

    t.feed(vec![("DriverStation/AllianceStationID", NtValue::Int(0))]);
    assert_eq!(t.app.fms_red, None);
    let red = t.app.theme.robot_red;
    let blue = t.app.theme.robot_blue;
    let cyan = t.app.theme.cyan;
    assert!(
        has_braille_fg(&mut t, cyan),
        "station 0 missing neutral cyan glyph"
    );
    assert!(!has_braille_fg(&mut t, red), "station 0 drew red glyph");
    assert!(!has_braille_fg(&mut t, blue), "station 0 drew blue glyph");
}

#[test]
fn ssh_restart_auto_selects_systemcore_preserves_override_blocks_loopback_and_handles_ipv6() {
    use crate::app::ToastKind;
    use crate::config::{SYSTEMCORE_RESTART_CMD, SYSTEMCORE_SSH_USER};

    let run_restart = |t: &mut Tui| {
        t.key(KeyCode::Char(':'));
        t.type_str("Restart Robot Code");
        t.key(KeyCode::Enter)
    };

    // 2027 robot with default roboRIO config auto-selects Systemcore user/cmd.
    let mut t = Tui::new();
    t.app.target = "172.27.0.1:5810".into();
    t.app.set_connected("172.27.0.1:5810".into());
    t.feed(vec![(
        "Robot/WPILibVersion",
        NtValue::Str("2027.1-1.0-beta".into()),
    )]);
    let (user, user_adapted, cmd, cmd_adapted) = t.app.effective_ssh_restart();
    assert_eq!(user, SYSTEMCORE_SSH_USER);
    assert!(user_adapted);
    assert_eq!(cmd, SYSTEMCORE_RESTART_CMD);
    assert!(cmd_adapted);
    assert_eq!(
        run_restart(&mut t),
        UiAction::RestartRobotCode {
            host: "172.27.0.1".into(),
            user: SYSTEMCORE_SSH_USER.into(),
            cmd: SYSTEMCORE_RESTART_CMD.into(),
        }
    );

    // One custom + one default on 2027: only the adapted default receives (auto) in Settings views.
    t.app.config.system.ssh_user = "pitops".into();
    let (user, user_adapted, cmd, cmd_adapted) = t.app.effective_ssh_restart();
    assert_eq!(user, "pitops");
    assert!(!user_adapted);
    assert_eq!(cmd, SYSTEMCORE_RESTART_CMD);
    assert!(cmd_adapted);

    t.app.mode = Mode::SettingsView;
    let sv_text = t.text();
    assert!(sv_text.contains("ssh_user=pitops  "), "{sv_text}");
    assert!(!sv_text.contains("pitops (auto)"), "{sv_text}");
    assert!(
        sv_text.contains(&format!("restart_cmd={SYSTEMCORE_RESTART_CMD} (auto)")),
        "{sv_text}"
    );

    t.app.mode = Mode::SettingsTable;
    let st_lines = t.render();
    let ssh_row = st_lines
        .iter()
        .find(|l| l.contains("SSH User"))
        .unwrap_or_else(|| panic!("SSH User row missing:\n{}", st_lines.join("\n")));
    assert!(ssh_row.contains("pitops"), "{ssh_row}");
    assert!(!ssh_row.contains("(auto)"), "{ssh_row}");
    let cmd_row = st_lines
        .iter()
        .find(|l| l.contains("Restart Command"))
        .unwrap_or_else(|| panic!("Restart Command row missing:\n{}", st_lines.join("\n")));
    assert!(
        cmd_row.contains(&format!("{SYSTEMCORE_RESTART_CMD} (auto)")),
        "{cmd_row}"
    );
    t.app.mode = Mode::Normal;

    // Custom override for both fields is preserved verbatim even on 2027.
    t.app.config.system.restart_cmd = "systemctl restart mybot".into();
    let (user, user_adapted, cmd, cmd_adapted) = t.app.effective_ssh_restart();
    assert_eq!(user, "pitops");
    assert!(!user_adapted);
    assert_eq!(cmd, "systemctl restart mybot");
    assert!(!cmd_adapted);
    assert_eq!(
        run_restart(&mut t),
        UiAction::RestartRobotCode {
            host: "172.27.0.1".into(),
            user: "pitops".into(),
            cmd: "systemctl restart mybot".into(),
        }
    );

    // Loopback targets are blocked with a warning toast.
    for loopback in ["127.0.0.1:5810", "[::1]:5810"] {
        let mut lb = Tui::new();
        lb.app.target = loopback.into();
        lb.app.set_connected(loopback.into());
        assert_eq!(run_restart(&mut lb), UiAction::None, "{loopback}");
        let toast = lb.app.toasts.last().expect("loopback toast");
        assert_eq!(toast.kind, ToastKind::Warn, "{loopback}: {toast:?}");
        assert_eq!(
            toast.msg, "cannot SSH restart simulation target",
            "{loopback}: {toast:?}"
        );
    }

    // IPv6 host strips brackets and port instead of splitting at the first ':'.
    let mut v6 = Tui::new();
    v6.app.target = "[fe80::1]:5810".into();
    v6.app.set_connected("[fe80::1]:5810".into());
    let (v6_user, _, v6_cmd, _) = v6.app.effective_ssh_restart();
    assert_eq!(
        run_restart(&mut v6),
        UiAction::RestartRobotCode {
            host: "fe80::1".into(),
            user: v6_user,
            cmd: v6_cmd,
        }
    );
}

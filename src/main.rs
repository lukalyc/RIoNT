mod app;
mod cli;
mod config;
// `field` is the product-side facade over the riont-field engine crate.
mod field;
mod ops;
mod term_bg;
mod ui;

#[cfg(test)]
mod tests_tui;

use riont_nt4::{channel, command_channel, run_client_with_budget, NtUpdate};

use app::{App, UiAction};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    },
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
    ExecutableCommand,
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{stdout, BufWriter, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static INTERACTIVE_TTY: AtomicBool = AtomicBool::new(false);
static MOUSE_ENABLED: AtomicBool = AtomicBool::new(false);

enum TermEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Resize,
    InputClosed,
}

fn set_mouse_capture(enable: bool) -> std::io::Result<()> {
    if enable && !MOUSE_ENABLED.load(Ordering::SeqCst) {
        stdout().execute(EnableMouseCapture)?;
        MOUSE_ENABLED.store(true, Ordering::SeqCst);
    } else if !enable && MOUSE_ENABLED.load(Ordering::SeqCst) {
        stdout().execute(DisableMouseCapture)?;
        MOUSE_ENABLED.store(false, Ordering::SeqCst);
    }
    Ok(())
}

fn restore_terminal() {
    if MOUSE_ENABLED.swap(false, Ordering::SeqCst) {
        let _ = stdout().execute(DisableMouseCapture);
    }
    term_bg::reset_now();
    if INTERACTIVE_TTY.swap(false, Ordering::SeqCst) {
        let _ = stdout().execute(LeaveAlternateScreen);
        let _ = disable_raw_mode();
    }
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RIONT_TRACE")
            .map(|v| v == "1")
            .unwrap_or(false)
    })
}

fn trace_args(args: std::fmt::Arguments<'_>) {
    static WRITER: Mutex<Option<BufWriter<std::fs::File>>> = Mutex::new(None);
    if let Ok(mut guard) = WRITER.lock() {
        if guard.is_none() {
            *guard = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open("riont-trace.log")
                .ok()
                .map(BufWriter::new);
        }
        if let Some(w) = guard.as_mut() {
            let _ = w.write_fmt(args);
            let _ = w.write_all(b"\n");
            let _ = w.flush();
        }
    }
}

macro_rules! trace {
    ($($arg:tt)*) => {
        if trace_enabled() {
            trace_args(format_args!($($arg)*));
        }
    };
}

/// Append one panic record to `<dir>/riont-debug.log` — the same file the
/// NT4 engine appends its session logs to (see `riont_nt4`'s private
/// `open_debug_log` for the name + OpenOptions-append pattern; duplicated
/// here because the engine fn is private). Every operation is fallible-
/// guarded: this runs from the panic hook and must never panic itself.
pub(crate) fn append_panic_evidence(
    dir: &std::path::Path,
    msg: &str,
    location: &str,
    backtrace: &str,
) -> bool {
    let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("riont-debug.log"))
    else {
        return false; // cannot open the log: caller may try fallback dir
    };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = writeln!(f, "=== panic at {} (unix s) ===", secs);
    let _ = writeln!(f, "message: {}", msg);
    let _ = writeln!(f, "location: {}", location);
    let _ = writeln!(f, "backtrace:\n{}", backtrace);
    true
}

fn panic_fallback_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    if home.is_empty() {
        return None;
    }
    Some(std::path::PathBuf::from(home).join(".config").join("riont"))
}

/// A double-clicked .exe on Windows opens a console that closes the
/// instant the process dies, so a panic message on stderr is lost
/// forever (a real field crash went undiagnosed for exactly this
/// reason). Record the evidence to riont-debug.log FIRST — message,
/// source location, backtrace — then delegate to the default hook so
/// stderr behavior is unchanged where a console does exist.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "<non-string panic payload>".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        if !append_panic_evidence(std::path::Path::new("."), &msg, &location, &backtrace) {
            if let Some(dir) = panic_fallback_dir() {
                let _ = std::fs::create_dir_all(&dir);
                append_panic_evidence(&dir, &msg, &location, &backtrace);
            }
        }
        restore_terminal();
        default_hook(info);
    }));
}

fn main() -> anyhow::Result<()> {
    let first_arg = std::env::args_os().nth(1);
    if let Some(code) =
        cli::reject_write_verb_if_present(first_arg.as_deref().and_then(|s| s.to_str()))
    {
        std::process::exit(code);
    }
    let parsed = match <cli::Cli as clap::Parser>::try_parse() {
        Ok(parsed) => parsed,
        Err(err) => {
            if matches!(
                err.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) {
                let _ = err.print();
                return Ok(());
            }
            cli::json::write_error_json(
                "usage",
                None,
                None,
                err.to_string().trim(),
                Some("Run `riont --help` for usage."),
            );
            std::process::exit(cli::session::EXIT_USAGE);
        }
    };
    if let Some(cmd) = parsed.command {
        let code = cli::run_headless(cmd);
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    if !std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::env::var("RIONT_HEADLESS").as_deref() != Ok("1")
    {
        eprintln!(
            "riont: interactive TUI requires a terminal (TTY).\n\
For headless agent/script use, run one of: status, tree, ls, get, watch, choosers, schema, skill\n\
Run `riont --help` for usage."
        );
        std::process::exit(cli::session::EXIT_USAGE);
    }
    install_panic_hook();
    trace!("main start");
    let (loaded_cfg, loaded_err) = config::Config::load();
    let target = match parsed.target {
        Some(t) => crate::app::resolve_target(&t),
        // No argument: fall back to the last successfully connected target
        // (config.json), then the USB tether address.
        None => loaded_cfg
            .last_target
            .clone()
            .unwrap_or_else(|| "172.22.11.2".into()),
    };
    trace!("target resolved: {}", target);

    // Runtime + channels: UI never blocks on the network.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;

    rt.block_on(async_main(target, loaded_cfg, loaded_err))
}

fn apply_nt_update(app: &mut App, update: NtUpdate, in_flight_values: &AtomicUsize) {
    match update {
        NtUpdate::Connecting => {
            // An attempt is in flight: the link is down, and the last
            // session's RUNTIME stays frozen until a session actually connects.
            app.set_disconnected();
        }
        NtUpdate::Connected { server_info } => {
            app.set_connected(server_info);
            // Remember the ACTUALLY connected target in config.json for the
            // next run (Connection Picker MRU ordering). NOT the launch target:
            // after a picker retarget the two differ, and persisting the launch
            // one silently drags the next launch back to a stale address.
            app.config.last_target = Some(app.target.clone());
            app.save_config_sync_warn();
        }
        // The client already logged the reason (debug log); the HUD only needs
        // the state change — a disconnect is normal here (RIONT retries
        // forever), not an error to shout.
        NtUpdate::Disconnected => app.set_disconnected(),
        NtUpdate::LinkDiagnostic { category, detail } => {
            app.set_link_diagnostic(category, detail);
        }
        NtUpdate::Values(batch) => {
            let mut cur = in_flight_values.load(Ordering::Acquire);
            while cur > 0 {
                match in_flight_values.compare_exchange_weak(
                    cur,
                    cur - 1,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur = actual,
                }
            }
            let now = Instant::now();
            app.apply_values(batch, now);
        }
        NtUpdate::TopicMeta {
            name,
            id,
            data_type,
            persistent,
            retained,
            mutable,
            robust,
            type_str,
            struct_schema,
        } => {
            app.mark_topic_announced(&name);
            let t = app.store.ensure(&name);
            if id != u64::MAX {
                t.id = id;
            }
            if let Some(dt) = data_type {
                t.data_type = dt;
            }
            if let Some(p) = persistent {
                t.persistent = p;
            }
            if let Some(r) = retained {
                t.retained = r;
            }
            if let Some(ts) = type_str {
                t.set_type_str(Some(ts));
            }
            match struct_schema {
                Some(Some(schema)) => t.set_struct_schema(schema),
                Some(None) => t.clear_struct_schema(),
                None => {}
            }
            app.store.set_topic_tunable_flags(&name, mutable, robust);
        }
        NtUpdate::TopicRemoved(name) => {
            app.store.remove_topic(&name);
            app.clear_fms_if_removed(&name);
        }
        NtUpdate::PublishVerified {
            topic,
            written,
            actual,
        } => {
            app.on_publish_verified(&topic, &written, &actual);
        }
        // The clock offset is engine-internal: it tunes clock-synced publishes
        // and never reaches the HUD.
        NtUpdate::ClockOffset(_) => {}
    }
}

const FRAME_COALESCE: Duration = Duration::from_millis(16);
// Mirrors `ui::hud::DOT_STEP_MS` (private to `ui::hud`) so the offline
// heartbeat wakes up once per dot-animation step without 400-on-200 aliasing.
const DISCONNECTED_DOT_STEP_MS: u128 = 400;

fn disconnected_dot_bucket() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() / DISCONNECTED_DOT_STEP_MS)
        .unwrap_or(0)
}

async fn async_main(
    target: String,
    loaded_cfg: config::Config,
    loaded_err: Option<String>,
) -> anyhow::Result<()> {
    trace!("async_main entered");
    let (update_tx, mut update_rx) = channel();
    let (cmd_tx, cmd_rx) = command_channel();
    // Background product operations (SSH restart, config saves) report back as toasts.
    let (toast_tx, mut toast_rx) =
        tokio::sync::mpsc::unbounded_channel::<(app::ToastKind, String)>();
    let in_flight_values = Arc::new(AtomicUsize::new(0));
    let handle = tokio::spawn(run_client_with_budget(
        target.clone(),
        update_tx,
        cmd_tx.clone(),
        cmd_rx,
        Some(in_flight_values.clone()),
    ));

    // Headless test mode: fixed viewport, keystroke script on stdin, ANSI
    // render on stdout. No console APIs required.
    let headless = std::env::var("RIONT_HEADLESS")
        .map(|v| v == "1")
        .unwrap_or(false);

    let initial_mouse = loaded_cfg.ui.mouse;

    let (mut terminal, mut key_rx, term_guard, key_tx_opt, mut reader_handle) = if headless {
        let (w, h) = std::env::var("RIONT_SIZE")
            .ok()
            .and_then(|s| {
                let mut it = s.split('x');
                Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
            })
            .unwrap_or((120u16, 36u16));
        trace!("headless terminal");
        let backend = CrosstermBackend::new(BufWriter::with_capacity(64 * 1024, stdout()));
        let terminal = Terminal::with_options(
            backend,
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, w, h)),
            },
        )?;
        let (key_tx, key_rx) = tokio::sync::mpsc::unbounded_channel::<TermEvent>();
        // Keystroke script on stdin: one line per batch of keys, or
        // "sleep:<ms>" to pause. Lines are processed in order. Arrow keys
        // (needed since overlays navigate by arrows, not j/k) use the
        // tokens UP/DOWN/LEFT/RIGHT alongside TAB/RET/ESC/SPC.
        std::thread::spawn(move || {
            use std::io::BufRead;
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if let Some(ms) = line
                    .strip_prefix("sleep:")
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    std::thread::sleep(Duration::from_millis(ms));
                    continue;
                }
                if line == "resize" {
                    // not supported headless; ignore
                    continue;
                }
                for token in line.split('\u{1f}') {
                    trace!("input token: {:?}", token);
                    match token {
                        "" => continue,
                        "TAB" | "RET" | "ESC" | "SPC" | "UP" | "DOWN" | "LEFT" | "RIGHT" => {
                            let code = match token {
                                "TAB" => KeyCode::Tab,
                                "RET" => KeyCode::Enter,
                                "ESC" => KeyCode::Esc,
                                "UP" => KeyCode::Up,
                                "DOWN" => KeyCode::Down,
                                "LEFT" => KeyCode::Left,
                                "RIGHT" => KeyCode::Right,
                                _ => KeyCode::Char(' '),
                            };
                            if key_tx
                                .send(TermEvent::Key(KeyEvent::new(code, KeyModifiers::empty())))
                                .is_err()
                            {
                                return;
                            }
                        }
                        word => {
                            for c in word.chars() {
                                let (code, mods) = if c.is_ascii_uppercase() {
                                    (KeyCode::Char(c), KeyModifiers::SHIFT)
                                } else {
                                    (KeyCode::Char(c), KeyModifiers::empty())
                                };
                                if key_tx
                                    .send(TermEvent::Key(KeyEvent::new(code, mods)))
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        });
        (terminal, key_rx, None, None, None)
    } else {
        trace!("before raw mode");
        enable_raw_mode()?;
        INTERACTIVE_TTY.store(true, Ordering::SeqCst);
        let guard = TerminalGuard;
        stdout().execute(EnterAlternateScreen)?;
        if initial_mouse {
            set_mouse_capture(true)?;
        }
        trace!("raw mode ok");
        let backend = CrosstermBackend::new(BufWriter::with_capacity(64 * 1024, stdout()));
        let terminal = Terminal::new(backend)?;
        trace!("terminal ready");
        let (key_tx, key_rx) = tokio::sync::mpsc::unbounded_channel::<TermEvent>();
        // Keyboard/mouse events on a dedicated OS thread -> unbounded channel.
        let reader = spawn_term_reader(key_tx.clone());
        (terminal, key_rx, Some(guard), Some(key_tx), Some(reader))
    };

    let mut app = App::from_loaded_config(target, loaded_cfg, loaded_err);
    let saver = ops::ConfigSaver::spawn(config::Config::path(), toast_tx.clone());
    app.attach_config_saver(saver);

    // Dirty-driven loop: housekeeping runs at 5 Hz; redraws fire immediately on
    // keys/resize and otherwise coalesce to ~60 fps with liveness heartbeats.
    let mut housekeeping = tokio::time::interval(Duration::from_millis(200));
    housekeeping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = true;
    let mut last_draw = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut force_immediate = true;
    let mut force_term_bg_sync = false;
    let mut last_dot_bucket: Option<u128> = None;

    let result = 'main: loop {
        tokio::select! {
            // keyboard / mouse / resize
            maybe_ev = key_rx.recv() => {
                let first_ev = match maybe_ev {
                    Some(ev) => ev,
                    None => break 'main Ok(()),
                };
                let mut next = Some(first_ev);
                while let Some(ev) = next {
                    let action = match ev {
                        TermEvent::InputClosed => break 'main Ok(()),
                        TermEvent::Resize => UiAction::None,
                        TermEvent::Mouse(m) => {
                            trace!("mouse: {:?} mode-before {:?}", m, app.mode);
                            app.handle_mouse(m)
                        }
                        TermEvent::Key(key) => {
                            trace!("key: {:?} mode-before {:?}", key, app.mode);
                            app.handle_key(key)
                        }
                    };
                    match action {
                        UiAction::Quit => break 'main Ok(()),
                        UiAction::Client(cmd) => {
                            cmd_tx.send(cmd).ok();
                        }
                        UiAction::RestartRobotCode { host, user, cmd } => {
                            ops::spawn_restart(toast_tx.clone(), host, user, cmd);
                        }
                        UiAction::ClearTerminal => {
                            terminal.clear()?;
                            force_term_bg_sync = true;
                        }
                        UiAction::SyncMouse(enabled) => {
                            if !headless && INTERACTIVE_TTY.load(Ordering::SeqCst) {
                                if let Err(me) = set_mouse_capture(enabled) {
                                    break 'main Err(me.into());
                                }
                            }
                        }
                        UiAction::OpenEditor { path, editor } => {
                            app.flush_config_saver();
                            if let Some((stop, reader)) = reader_handle.take() {
                                stop.store(true, Ordering::Release);
                                let _ = reader.join();
                            }
                            match run_editor(&path, &editor, &mut terminal, headless) {
                                Err(EditorError::TerminalBroken(e)) => {
                                    break 'main Err(e);
                                }
                                Err(EditorError::Recoverable(e)) => {
                                    if !headless && INTERACTIVE_TTY.load(Ordering::SeqCst) {
                                        if let Err(me) = set_mouse_capture(app.config.ui.mouse) {
                                            break 'main Err(me.into());
                                        }
                                    }
                                    app.toast(app::ToastKind::Error, format!("editor: {}", e));
                                }
                                Ok(()) => {
                                    // The user just saved config.json in
                                    // $EDITOR: reload it, otherwise the
                                    // round-trip is a silent no-op until
                                    // the next launch.
                                    let (cfg, err) = config::Config::load();
                                    match err {
                                        None => {
                                            app.config = cfg;
                                            // A new walls_file/map may have
                                            // been set in the editor —
                                            // re-resolve geometry and
                                            // refresh cached watchlist views.
                                            app.reload_field_map();
                                            let had_warnings = app.reload_ui_settings();
                                            app.bump_watchlist_gen();
                                            if !headless {
                                                if let Err(me) =
                                                    set_mouse_capture(app.config.ui.mouse)
                                                {
                                                    break 'main Err(me.into());
                                                }
                                            }
                                            if !had_warnings {
                                                app.toast(
                                                    app::ToastKind::Success,
                                                    "config reloaded",
                                                );
                                            }
                                        }
                                        Some(e) => {
                                            if !headless {
                                                if let Err(me) =
                                                    set_mouse_capture(app.config.ui.mouse)
                                                {
                                                    break 'main Err(me.into());
                                                }
                                            }
                                            // Mark corrupt so the next routine save/connect
                                            // backs up the broken-but-fixable config.json to
                                            // config.json.bak before overwriting it.
                                            app.config.was_corrupt = true;
                                            app.toast(
                                                app::ToastKind::Error,
                                                format!(
                                                    "config invalid: {} — keeping previous config; fix before restarting",
                                                    e
                                                ),
                                            );
                                        }
                                    }
                                }
                            }
                            if !headless {
                                while key_rx.try_recv().is_ok() {}
                                if INTERACTIVE_TTY.load(Ordering::SeqCst) {
                                    if let Some(ref tx) = key_tx_opt {
                                        reader_handle = Some(spawn_term_reader(tx.clone()));
                                    }
                                }
                            }
                            break;
                        }
                        UiAction::None => {}
                    }
                    trace!("mode-after {:?} query {:?}", app.mode, app.query);
                    next = key_rx.try_recv().ok();
                }
                dirty = true;
                force_immediate = true;
            }
            // network updates
            Some(update) = update_rx.recv() => {
                apply_nt_update(&mut app, update, &in_flight_values);
                for _ in 0..255 {
                    match update_rx.try_recv() {
                        Ok(more) => apply_nt_update(&mut app, more, &in_flight_values),
                        Err(_) => break,
                    }
                }
                dirty = true;
            }
            // background product operations (SSH restart, config saves)
            Some((kind, msg)) = toast_rx.recv() => {
                app.toast(kind, msg);
                while let Ok((k, m)) = toast_rx.try_recv() {
                    app.toast(k, m);
                }
                dirty = true;
            }
            // housekeeping & heartbeats
            _ = housekeeping.tick() => {
                let toasts_before = app.toasts.len();
                app.prune_toasts();
                if app.toasts.len() != toasts_before {
                    dirty = true;
                }
                if app.maybe_reconcile_stale_topics(Instant::now()) {
                    dirty = true;
                }
                if !app.connected {
                    let bucket = disconnected_dot_bucket();
                    if last_dot_bucket != Some(bucket) {
                        dirty = true;
                    }
                }
                if (app.connected || !app.toasts.is_empty())
                    && last_draw.elapsed() >= Duration::from_millis(250)
                {
                    dirty = true;
                }
            }
            // coalesce isolated updates/toasts to ~60 fps instead of waiting for housekeeping
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(
                last_draw + FRAME_COALESCE,
            )), if dirty && !force_immediate => {}
        }

        if dirty && (force_immediate || last_draw.elapsed() >= FRAME_COALESCE) {
            trace!("draw mode={:?} topics={}", app.mode, app.store.topics.len());
            let draw_dot_bucket = (!app.connected).then(disconnected_dot_bucket);
            let sync_bg_enabled = !headless
                && INTERACTIVE_TTY.load(Ordering::SeqCst)
                && term_bg::supports_osc11_reset();
            let pending_bg = match term_bg::queue_sync(
                terminal.backend_mut(),
                app.theme.bg,
                force_term_bg_sync,
                sync_bg_enabled,
            ) {
                Ok(p) => p,
                Err(e) => break 'main Err(e.into()),
            };
            if let Err(e) = terminal.draw(|f| {
                ui::draw(f, &mut app);
            }) {
                break 'main Err(e.into());
            }
            term_bg::commit_sync(pending_bg);
            force_term_bg_sync = false;
            dirty = false;
            force_immediate = false;
            last_draw = Instant::now();
            if let Some(bucket) = draw_dot_bucket {
                last_dot_bucket = Some(bucket);
            }
        }
    };

    // Teardown.
    if let Some((stop, _)) = reader_handle.take() {
        stop.store(true, Ordering::Release);
    }
    app.flush_config_saver();
    handle.abort();
    let _ = terminal.backend_mut().flush();
    drop(term_guard);
    result
}

fn spawn_term_reader(
    key_tx: tokio::sync::mpsc::UnboundedSender<TermEvent>,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        let mut input_err = false;
        while !stop_flag.load(Ordering::Acquire) {
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => {
                    if stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    match event::read() {
                        Ok(Event::Key(k)) => {
                            // Only send press events (Windows sends release events too).
                            if k.kind == KeyEventKind::Press
                                && key_tx.send(TermEvent::Key(k)).is_err()
                            {
                                break;
                            }
                        }
                        Ok(Event::Mouse(m)) => {
                            if matches!(
                                m.kind,
                                MouseEventKind::Down(MouseButton::Left)
                                    | MouseEventKind::ScrollUp
                                    | MouseEventKind::ScrollDown
                            ) && key_tx.send(TermEvent::Mouse(m)).is_err()
                            {
                                break;
                            }
                        }
                        Ok(Event::Resize(_, _)) => {
                            if key_tx.send(TermEvent::Resize).is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            input_err = true;
                            break;
                        }
                    }
                }
                Ok(false) => {}
                Err(_) => {
                    input_err = true;
                    break;
                }
            }
        }
        if input_err && !stop_flag.load(Ordering::Acquire) {
            let _ = key_tx.send(TermEvent::InputClosed);
        }
    });
    (stop, handle)
}

enum EditorError {
    Recoverable(anyhow::Error),
    TerminalBroken(anyhow::Error),
}

/// Suspend the TUI, open `path` in `editor`, then restore the terminal.
/// Blocking by design: the user is editing the config.
fn run_editor<W: Write>(
    path: &std::path::Path,
    editor: &str,
    terminal: &mut Terminal<CrosstermBackend<W>>,
    headless: bool,
) -> Result<(), EditorError> {
    let (program, args) = crate::app::parse_editor_command(editor).ok_or_else(|| {
        EditorError::Recoverable(anyhow::anyhow!("invalid editor command: {}", editor))
    })?;
    if headless {
        return Ok(()); // test mode: no interactive editor
    }

    let _ = terminal.backend_mut().flush();
    set_mouse_capture(false).map_err(|e| EditorError::Recoverable(e.into()))?;
    term_bg::reset_now();
    if let Err(e) = disable_raw_mode() {
        return Err(EditorError::Recoverable(e.into()));
    }
    if let Err(e) = stdout().execute(LeaveAlternateScreen) {
        if enable_raw_mode().is_err() {
            return Err(EditorError::TerminalBroken(e.into()));
        }
        return Err(EditorError::Recoverable(e.into()));
    }
    INTERACTIVE_TTY.store(false, Ordering::SeqCst);

    let status = std::process::Command::new(&program)
        .args(&args)
        .arg(path)
        .status()
        .map_err(|e| anyhow::anyhow!("launch {}: {}", program, e));

    let raw_on = enable_raw_mode();
    let alt_on = if raw_on.is_ok() {
        let r = stdout().execute(EnterAlternateScreen).map(|_| ());
        if r.is_ok() {
            INTERACTIVE_TTY.store(true, Ordering::SeqCst);
        }
        r
    } else {
        Ok(())
    };
    if let Err(e) = raw_on {
        return Err(EditorError::TerminalBroken(e.into()));
    }
    if let Err(e) = alt_on {
        let _ = disable_raw_mode();
        return Err(EditorError::TerminalBroken(e.into()));
    }
    terminal
        .clear()
        .map_err(|e| EditorError::TerminalBroken(e.into()))?;
    let exit = status.map_err(EditorError::Recoverable)?;
    if !exit.success() {
        return Err(EditorError::Recoverable(anyhow::anyhow!(
            "{} exited with {}",
            program,
            exit
        )));
    }
    Ok(())
}

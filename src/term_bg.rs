//! Outer terminal background synchronization via OSC 11 / OSC 111.
//!
//! When a theme paints an explicit RGB canvas background, updating the outer
//! terminal's default background eliminates unpainted margins and resize flash.
//! Active state lives in a lock-free atomic so the panic hook can safely emit
//! OSC 111 without risking deadlock.

use crossterm::{Command, ExecutableCommand, QueueableCommand};
use ratatui::style::Color;
use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

const UNSET: u32 = 0;
const RGB_TAG: u32 = 0x0100_0000;

static ACTIVE_BG: AtomicU32 = AtomicU32::new(UNSET);

fn encode_color(color: Color) -> u32 {
    match color {
        Color::Rgb(r, g, b) => RGB_TAG | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32),
        _ => UNSET,
    }
}

fn decode_rgb(encoded: u32) -> Option<(u8, u8, u8)> {
    if (encoded & RGB_TAG) != 0 {
        Some((
            ((encoded >> 16) & 0xff) as u8,
            ((encoded >> 8) & 0xff) as u8,
            (encoded & 0xff) as u8,
        ))
    } else {
        None
    }
}

struct SetTerminalBg(u8, u8, u8);

impl Command for SetTerminalBg {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        // `#rrggbb` works across OSC-11 terminals including Konsole; ST (`\x1b\\`) avoids bells.
        write!(
            f,
            "\x1b]11;#{:02x}{:02x}{:02x}\x1b\\",
            self.0, self.1, self.2
        )
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }
}

struct ResetTerminalBg;

impl Command for ResetTerminalBg {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        f.write_str("\x1b]111\x1b\\")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }
}

fn non_empty(env: &impl Fn(&str) -> Option<String>, key: &str) -> bool {
    env(key).is_some_and(|v| !v.is_empty())
}

// PseudoConsole and VisibleLegacyConhost are constructed via Win32 FFI on Windows (and in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
enum WindowsConsoleKind {
    PseudoConsole,
    VisibleLegacyConhost,
    Other,
}

#[cfg(any(windows, test))]
fn classify_windows_console_class(class_name: &str, visible: bool) -> WindowsConsoleKind {
    if class_name.eq_ignore_ascii_case("PseudoConsoleWindow") {
        WindowsConsoleKind::PseudoConsole
    } else if class_name.eq_ignore_ascii_case("ConsoleWindowClass") {
        if visible {
            WindowsConsoleKind::VisibleLegacyConhost
        } else {
            WindowsConsoleKind::Other
        }
    } else {
        WindowsConsoleKind::Other
    }
}

/// Inspect the attached Windows console window class.
///
/// `PseudoConsoleWindow` matches headless ConPTY hosts broadly — not solely Windows Terminal,
/// because no WT-specific window class is exposed when `WT_SESSION` is unset under Windows 11
/// Default Terminal (`defterm`) handoff (`microsoft/terminal#13006`).
/// `VisibleLegacyConhost` skips visible standalone legacy `conhost.exe` even when `WT_SESSION` or
/// `TERM_PROGRAM` leaked into the child environment via `start cmd`.
#[cfg(windows)]
fn detect_windows_console() -> WindowsConsoleKind {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleWindow() -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetClassNameW(hwnd: *mut c_void, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
    }

    // SAFETY: `GetConsoleWindow` takes no arguments and returns either null or a console HWND.
    let hwnd = unsafe { GetConsoleWindow() };
    if hwnd.is_null() {
        return WindowsConsoleKind::Other;
    }

    let mut buf = [0u16; 64];
    // SAFETY: `hwnd` is non-null from `GetConsoleWindow`, `buf` is valid writable UTF-16 storage
    // of length `buf.len()`, and `buf.len()` (64) fits in `i32`.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 || (len as usize) >= buf.len() - 1 {
        return WindowsConsoleKind::Other;
    }

    let class_name = String::from_utf16_lossy(&buf[..len as usize]);
    let visible = if class_name.eq_ignore_ascii_case("ConsoleWindowClass") {
        // SAFETY: `hwnd` is the non-null window handle returned by `GetConsoleWindow`.
        unsafe { IsWindowVisible(hwnd) != 0 }
    } else {
        false
    };
    classify_windows_console_class(&class_name, visible)
}

#[cfg(not(windows))]
fn detect_windows_console() -> WindowsConsoleKind {
    WindowsConsoleKind::Other
}

fn supports_osc11_reset_for(
    is_windows: bool,
    windows_console: WindowsConsoleKind,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    let term = env("TERM").map(|v| v.to_ascii_lowercase());
    // `st`, `stterm` (Debian), and the Linux VT do not handle OSC 111 cleanly.
    if matches!(term.as_deref(), Some("dumb" | "linux" | "st" | "stterm"))
        || term
            .as_deref()
            .is_some_and(|t| t.starts_with("st-") || t.starts_with("stterm-"))
    {
        return false;
    }
    // GNU Screen supports OSC 11 but not OSC 111; tmux 3.2+ handles both per-pane.
    if non_empty(&env, "STY") {
        return false;
    }
    if is_windows {
        match windows_console {
            WindowsConsoleKind::PseudoConsole => return true,
            WindowsConsoleKind::VisibleLegacyConhost => return false,
            WindowsConsoleKind::Other => {
                // Avoid tinting legacy Windows inbox conhost.exe when no modern VT host is detected.
                // Do not trust bare `TERM` or `ConEmuPID` alone (they can be set globally or in conhost).
                const WINDOWS_MODERN_ENV_VARS: &[&str] = &[
                    "WT_SESSION",
                    "TERM_PROGRAM",
                    "ALACRITTY_WINDOW_ID",
                    "ALACRITTY_SOCKET",
                    "WEZTERM_PANE",
                    "WEZTERM_EXECUTABLE",
                    "KITTY_WINDOW_ID",
                    "GHOSTTY_RESOURCES_DIR",
                    "SSH_TTY",
                    "SSH_CONNECTION",
                ];
                return WINDOWS_MODERN_ENV_VARS
                    .iter()
                    .any(|key| non_empty(&env, key));
            }
        }
    }
    // On Unix, fail closed when TERM is unset or empty.
    term.is_some_and(|t| !t.is_empty())
}

/// Returns whether the current terminal is expected to handle both OSC 11 and OSC 111.
pub(crate) fn supports_osc11_reset() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        supports_osc11_reset_for(cfg!(windows), detect_windows_console(), |k| {
            std::env::var(k).ok()
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingBgCommit {
    None,
    ClearActive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BgOp {
    Set(u8, u8, u8),
    Reset,
}

fn queue_sync_with<W: io::Write>(
    state: &AtomicU32,
    writer: &mut W,
    color: Color,
    force_reemit: bool,
    enabled: bool,
    mut emit: impl FnMut(&mut W, BgOp) -> io::Result<()>,
) -> io::Result<PendingBgCommit> {
    if !enabled {
        return Ok(PendingBgCommit::None);
    }
    let desired = encode_color(color);
    let prev = state.load(Ordering::SeqCst);
    if desired == prev && !(force_reemit && desired != UNSET) {
        return Ok(PendingBgCommit::None);
    }
    if let Some((r, g, b)) = decode_rgb(desired) {
        emit(writer, BgOp::Set(r, g, b))?;
        // Record conservatively before flush so a panic or flush error still
        // emits OSC 111 during terminal restore.
        state.store(desired, Ordering::SeqCst);
        // Flush immediately so buffered OSC 11 bytes can never outlive
        // `reset_now()` and get flushed by `BufWriter::drop` after teardown.
        writer.flush()?;
        Ok(PendingBgCommit::None)
    } else {
        emit(writer, BgOp::Reset)?;
        // Defer clearing until `terminal.draw(...)` flushes so a panic before
        // flush still resets; a duplicate OSC 111 on `BufWriter::drop` is idempotent.
        Ok(PendingBgCommit::ClearActive)
    }
}

fn commit_sync_with(state: &AtomicU32, pending: PendingBgCommit) {
    if matches!(pending, PendingBgCommit::ClearActive) {
        state.store(UNSET, Ordering::SeqCst);
    }
}

fn reset_now_with<W: io::Write>(
    state: &AtomicU32,
    writer: &mut W,
    mut emit: impl FnMut(&mut W, BgOp) -> io::Result<()>,
) {
    if state.swap(UNSET, Ordering::SeqCst) != UNSET {
        let _ = emit(writer, BgOp::Reset);
    }
}

/// Queue an OSC 11 or OSC 111 escape sequence onto `writer` ahead of `terminal.draw(...)`.
pub(crate) fn queue_sync<W: io::Write>(
    writer: &mut W,
    color: Color,
    force_reemit: bool,
    enabled: bool,
) -> io::Result<PendingBgCommit> {
    queue_sync_with(
        &ACTIVE_BG,
        writer,
        color,
        force_reemit,
        enabled,
        |w, op| match op {
            BgOp::Set(r, g, b) => {
                w.queue(SetTerminalBg(r, g, b))?;
                Ok(())
            }
            BgOp::Reset => {
                w.queue(ResetTerminalBg)?;
                Ok(())
            }
        },
    )
}

/// Clear active tracking after `terminal.draw(...)` has flushed a queued OSC 111 reset.
pub(crate) fn commit_sync(pending: PendingBgCommit) {
    commit_sync_with(&ACTIVE_BG, pending);
}

/// Immediately emit OSC 111 on stdout if this process currently holds an active tint.
pub(crate) fn reset_now() {
    let mut out = io::stdout();
    reset_now_with(&ACTIVE_BG, &mut out, |w, op| match op {
        BgOp::Set(r, g, b) => {
            w.execute(SetTerminalBg(r, g, b))?;
            Ok(())
        }
        BgOp::Reset => {
            w.execute(ResetTerminalBg)?;
            Ok(())
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn format_cmd<C: Command>(cmd: C) -> String {
        let mut out = String::new();
        cmd.write_ansi(&mut out).expect("write_ansi to String");
        out
    }

    fn emit_ansi<W: Write>(writer: &mut W, op: BgOp) -> io::Result<()> {
        let seq = match op {
            BgOp::Set(r, g, b) => format_cmd(SetTerminalBg(r, g, b)),
            BgOp::Reset => format_cmd(ResetTerminalBg),
        };
        writer.write_all(seq.as_bytes())
    }

    fn env_from<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    #[test]
    fn osc11_and_osc111_ansi_sequences() {
        assert_eq!(
            format_cmd(SetTerminalBg(0xef, 0xf1, 0xf5)),
            "\x1b]11;#eff1f5\x1b\\"
        );
        assert_eq!(format_cmd(SetTerminalBg(0, 0, 0)), "\x1b]11;#000000\x1b\\");
        assert_eq!(
            format_cmd(SetTerminalBg(0xff, 0xff, 0xff)),
            "\x1b]11;#ffffff\x1b\\"
        );
        assert_eq!(format_cmd(ResetTerminalBg), "\x1b]111\x1b\\");
    }

    #[test]
    fn encode_and_decode_rgb_and_non_rgb() {
        let black = encode_color(Color::Rgb(0, 0, 0));
        assert_ne!(black, UNSET);
        assert_eq!(decode_rgb(black), Some((0, 0, 0)));

        let latte = encode_color(Color::Rgb(0xef, 0xf1, 0xf5));
        assert_ne!(latte, UNSET);
        assert_eq!(decode_rgb(latte), Some((0xef, 0xf1, 0xf5)));

        assert_eq!(encode_color(Color::Reset), UNSET);
        assert_eq!(encode_color(Color::Red), UNSET);
        assert_eq!(decode_rgb(UNSET), None);
    }

    #[test]
    fn osc11_env_detection_matrix() {
        // Windows modern terminals / SSH.
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("WT_SESSION", "guid")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("WEZTERM_PANE", "0")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("WEZTERM_EXECUTABLE", "wezterm-gui.exe")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("ALACRITTY_WINDOW_ID", "1")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("ALACRITTY_SOCKET", "pipe")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("KITTY_WINDOW_ID", "1")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("GHOSTTY_RESOURCES_DIR", "C:\\ghostty")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("TERM_PROGRAM", "vscode")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("TERM_PROGRAM", "mintty")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("SSH_TTY", "/dev/pts/0")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("SSH_CONNECTION", "10.0.0.1 1234 10.0.0.2 22")])
        ));

        // Windows legacy conhost, empty env vars, bare TERM, and ConEmuPID alone.
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("WT_SESSION", ""), ("TERM_PROGRAM", ""), ("TERM", "")])
        ));
        for term in ["xterm-256color", "cygwin", "msys", "ansi", "vt100"] {
            assert!(
                !supports_osc11_reset_for(
                    true,
                    WindowsConsoleKind::Other,
                    env_from(&[("TERM", term)])
                ),
                "expected Windows bare TERM={term} to disable OSC 11"
            );
        }
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("ConEmuPID", "4242")])
        ));

        // Unix defaults, tmux, and fail-closed empty/unset TERM.
        assert!(supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[("TERM", "xterm-256color")])
        ));
        assert!(supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[
                ("TMUX", "/tmp/tmux-1000/default,1,0"),
                ("TERM", "tmux-256color")
            ])
        ));
        assert!(supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[("STY", ""), ("TERM", "xterm-256color")])
        ));
        assert!(!supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[])
        ));
        assert!(!supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[("TERM", "")])
        ));

        // Unsupported terminals and GNU Screen (including uppercase TERM and stterm).
        for term in [
            "dumb",
            "linux",
            "st",
            "st-256color",
            "stterm",
            "stterm-256color",
            "DUMB",
            "LINUX",
            "ST",
            "ST-256color",
            "STTERM",
            "STTERM-256color",
        ] {
            assert!(
                !supports_osc11_reset_for(
                    false,
                    WindowsConsoleKind::Other,
                    env_from(&[("TERM", term)])
                ),
                "expected Unix TERM={term} to disable OSC 11"
            );
            assert!(
                !supports_osc11_reset_for(
                    true,
                    WindowsConsoleKind::Other,
                    env_from(&[("WT_SESSION", "guid"), ("TERM", term)])
                ),
                "expected Windows TERM={term} to disable OSC 11"
            );
        }
        assert!(!supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[("STY", "1234.pts"), ("TERM", "screen-256color")])
        ));
        assert!(!supports_osc11_reset_for(
            false,
            WindowsConsoleKind::Other,
            env_from(&[
                ("STY", "1234.pts"),
                ("TMUX", "/tmp/tmux-1000/default,1,0"),
                ("TERM", "xterm-256color")
            ])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::Other,
            env_from(&[("STY", "1234.pts"), ("WT_SESSION", "guid")])
        ));
    }

    #[test]
    fn windows_console_class_classification() {
        assert_eq!(
            classify_windows_console_class("PseudoConsoleWindow", true),
            WindowsConsoleKind::PseudoConsole
        );
        assert_eq!(
            classify_windows_console_class("PseudoConsoleWindow", false),
            WindowsConsoleKind::PseudoConsole
        );
        assert_eq!(
            classify_windows_console_class("pSeUdOcOnSoLeWiNdOw", false),
            WindowsConsoleKind::PseudoConsole
        );
        assert_eq!(
            classify_windows_console_class("ConsoleWindowClass", true),
            WindowsConsoleKind::VisibleLegacyConhost
        );
        assert_eq!(
            classify_windows_console_class("consolewindowclass", true),
            WindowsConsoleKind::VisibleLegacyConhost
        );
        assert_eq!(
            classify_windows_console_class("ConsoleWindowClass", false),
            WindowsConsoleKind::Other
        );
        assert_eq!(
            classify_windows_console_class("", true),
            WindowsConsoleKind::Other
        );
        assert_eq!(
            classify_windows_console_class("CascadiaHostingWindowClass", true),
            WindowsConsoleKind::Other
        );
    }

    #[test]
    fn windows_console_kind_osc11_detection() {
        // Windows 11 defterm handoff: PseudoConsoleWindow with no WT_SESSION or other modern env.
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::PseudoConsole,
            env_from(&[])
        ));
        assert!(supports_osc11_reset_for(
            true,
            WindowsConsoleKind::PseudoConsole,
            env_from(&[("TERM", "xterm-256color"), ("STY", "")])
        ));
        // Blocklisted TERM and GNU Screen STY still override PseudoConsole.
        for term in [
            "dumb",
            "linux",
            "st",
            "stterm",
            "st-256color",
            "stterm-256color",
            "DUMB",
            "LINUX",
            "ST",
            "STTERM",
            "ST-256color",
            "STTERM-256color",
        ] {
            assert!(
                !supports_osc11_reset_for(
                    true,
                    WindowsConsoleKind::PseudoConsole,
                    env_from(&[("TERM", term)])
                ),
                "expected PseudoConsole TERM={term} to disable OSC 11"
            );
        }
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::PseudoConsole,
            env_from(&[("STY", "1234.pts")])
        ));

        // Visible legacy conhost.exe is always excluded, even with leaked modern env vars.
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::VisibleLegacyConhost,
            env_from(&[])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::VisibleLegacyConhost,
            env_from(&[("WT_SESSION", "guid"), ("TERM_PROGRAM", "vscode")])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::VisibleLegacyConhost,
            env_from(&[("WT_SESSION", "guid")])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::VisibleLegacyConhost,
            env_from(&[("TERM_PROGRAM", "mintty")])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            WindowsConsoleKind::VisibleLegacyConhost,
            env_from(&[("SSH_CONNECTION", "10.0.0.1 1234 10.0.0.2 22")])
        ));
    }

    #[test]
    fn state_machine_sync_dedup_reemit_reset_and_panic_safety() {
        let state = AtomicU32::new(UNSET);
        let mut buf = Vec::new();

        // disabled emits nothing and leaves state unset.
        let pending = queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0xef, 0xf1, 0xf5),
            true,
            false,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert!(buf.is_empty());
        assert_eq!(state.load(Ordering::SeqCst), UNSET);

        // default -> default emits 0 bytes.
        let pending =
            queue_sync_with(&state, &mut buf, Color::Reset, false, true, emit_ansi).unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert!(buf.is_empty());

        // UNSET -> RGB with force_reemit=true emits OSC 11 once.
        let pending = queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0xef, 0xf1, 0xf5),
            true,
            true,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]11;#eff1f5\x1b\\");
        buf.clear();

        // duplicate frame emits 0 bytes.
        let pending = queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0xef, 0xf1, 0xf5),
            false,
            true,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert!(buf.is_empty());

        // switching RGB emits updated OSC 11.
        let pending = queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0x28, 0x28, 0x28),
            false,
            true,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]11;#282828\x1b\\");
        buf.clear();

        // force_reemit on active RGB re-emits OSC 11.
        let pending = queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0x28, 0x28, 0x28),
            true,
            true,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]11;#282828\x1b\\");
        buf.clear();

        // PendingBgCommit::None leaves active state intact.
        commit_sync_with(&state, PendingBgCommit::None);
        assert_eq!(
            state.load(Ordering::SeqCst),
            encode_color(Color::Rgb(0x28, 0x28, 0x28))
        );

        // switching back to Reset emits OSC 111 and defers clearing state.
        let pending =
            queue_sync_with(&state, &mut buf, Color::Reset, false, true, emit_ansi).unwrap();
        assert_eq!(pending, PendingBgCommit::ClearActive);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]111\x1b\\");
        assert_ne!(state.load(Ordering::SeqCst), UNSET);
        buf.clear();

        // simulated panic before commit_sync_with still emits OSC 111.
        reset_now_with(&state, &mut buf, emit_ansi);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]111\x1b\\");
        assert_eq!(state.load(Ordering::SeqCst), UNSET);
        buf.clear();

        // reset_now_with called a second time is idempotent and emits 0 bytes.
        reset_now_with(&state, &mut buf, emit_ansi);
        assert!(buf.is_empty());

        // RGB -> non-RGB indexed color emits OSC 111; commit clears state.
        queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0x11, 0x22, 0x33),
            false,
            true,
            emit_ansi,
        )
        .unwrap();
        buf.clear();
        let pending =
            queue_sync_with(&state, &mut buf, Color::Indexed(1), false, true, emit_ansi).unwrap();
        assert_eq!(pending, PendingBgCommit::ClearActive);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]111\x1b\\");
        buf.clear();
        commit_sync_with(&state, pending);
        assert_eq!(state.load(Ordering::SeqCst), UNSET);
        reset_now_with(&state, &mut buf, emit_ansi);
        assert!(buf.is_empty());

        // force_reemit on Reset emits 0 bytes.
        let pending =
            queue_sync_with(&state, &mut buf, Color::Reset, true, true, emit_ansi).unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        assert!(buf.is_empty());
    }

    #[derive(Clone, Default)]
    struct SharedWriter(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct FailingFlushWriter {
        inner: Vec<u8>,
    }

    impl Write for FailingFlushWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.inner.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "flush failed"))
        }
    }

    #[test]
    fn bufwriter_drop_cannot_retint_after_reset() {
        let state = AtomicU32::new(UNSET);
        let shared = SharedWriter::default();
        let mut out = shared.clone();
        let mut bw = io::BufWriter::new(shared.clone());

        let pending = queue_sync_with(
            &state,
            &mut bw,
            Color::Rgb(0xef, 0xf1, 0xf5),
            false,
            true,
            emit_ansi,
        )
        .unwrap();
        assert_eq!(pending, PendingBgCommit::None);
        // Set must already be flushed before returning so BufWriter::drop cannot
        // replay a stale OSC 11 after reset_now().
        assert_eq!(
            String::from_utf8_lossy(&shared.0.borrow()),
            "\x1b]11;#eff1f5\x1b\\"
        );

        reset_now_with(&state, &mut out, emit_ansi);
        drop(bw);
        assert_eq!(
            String::from_utf8_lossy(&shared.0.borrow()),
            "\x1b]11;#eff1f5\x1b\\\x1b]111\x1b\\"
        );
    }

    #[test]
    fn io_errors_preserve_safe_active_state() {
        let state = AtomicU32::new(UNSET);
        let mut buf = Vec::new();
        let fail_emit = |_w: &mut Vec<u8>, _op: BgOp| {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "emit failed"))
        };

        // emit error on Set leaves state unchanged.
        assert!(queue_sync_with(
            &state,
            &mut buf,
            Color::Rgb(0xef, 0xf1, 0xf5),
            false,
            true,
            fail_emit,
        )
        .is_err());
        assert_eq!(state.load(Ordering::SeqCst), UNSET);

        // flush error on Set returns Err and still marks desired state so reset_now emits OSC 111.
        let mut failing_flush = FailingFlushWriter { inner: Vec::new() };
        let desired = Color::Rgb(0xaa, 0xbb, 0xcc);
        assert!(
            queue_sync_with(&state, &mut failing_flush, desired, false, true, emit_ansi).is_err()
        );
        assert_eq!(state.load(Ordering::SeqCst), encode_color(desired));
        assert_eq!(
            String::from_utf8_lossy(&failing_flush.inner),
            "\x1b]11;#aabbcc\x1b\\"
        );
        reset_now_with(&state, &mut buf, emit_ansi);
        assert_eq!(String::from_utf8_lossy(&buf), "\x1b]111\x1b\\");
        assert_eq!(state.load(Ordering::SeqCst), UNSET);
        buf.clear();

        // emit error on Reset leaves active state intact.
        queue_sync_with(&state, &mut buf, desired, false, true, emit_ansi).unwrap();
        buf.clear();
        assert!(queue_sync_with(&state, &mut buf, Color::Reset, false, true, fail_emit).is_err());
        assert_eq!(state.load(Ordering::SeqCst), encode_color(desired));

        // emit error in reset_now_with is swallowed and still clears state.
        reset_now_with(&state, &mut buf, fail_emit);
        assert_eq!(state.load(Ordering::SeqCst), UNSET);
    }
}

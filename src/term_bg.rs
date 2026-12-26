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

fn supports_osc11_reset_for(is_windows: bool, env: impl Fn(&str) -> Option<String>) -> bool {
    let term = env("TERM").map(|v| v.to_ascii_lowercase());
    // `st` and the Linux VT do not handle OSC 111 cleanly.
    if matches!(term.as_deref(), Some("dumb" | "linux" | "st"))
        || term.as_deref().is_some_and(|t| t.starts_with("st-"))
    {
        return false;
    }
    // GNU Screen supports OSC 11 but not OSC 111; tmux 3.2+ handles both per-pane.
    if non_empty(&env, "STY") {
        return false;
    }
    if is_windows {
        // Avoid tinting legacy Windows inbox conhost.exe when no modern VT host is detected.
        const WINDOWS_MODERN_ENV_VARS: &[&str] = &[
            "WT_SESSION",
            "TERM_PROGRAM",
            "ALACRITTY_WINDOW_ID",
            "ALACRITTY_SOCKET",
            "WEZTERM_PANE",
            "WEZTERM_EXECUTABLE",
            "KITTY_WINDOW_ID",
            "GHOSTTY_RESOURCES_DIR",
            "ConEmuPID",
            "SSH_TTY",
            "SSH_CONNECTION",
            "TERM",
        ];
        return WINDOWS_MODERN_ENV_VARS
            .iter()
            .any(|key| non_empty(&env, key));
    }
    true
}

/// Returns whether the current terminal is expected to handle both OSC 11 and OSC 111.
pub(crate) fn supports_osc11_reset() -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| supports_osc11_reset_for(cfg!(windows), |k| std::env::var(k).ok()))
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
        // Record conservatively so a panic before flush still emits OSC 111 on restore.
        state.store(desired, Ordering::SeqCst);
        Ok(PendingBgCommit::None)
    } else {
        emit(writer, BgOp::Reset)?;
        // Defer clearing until `terminal.draw(...)` flushes so a panic before flush still resets.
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

    fn emit_ansi(writer: &mut Vec<u8>, op: BgOp) -> io::Result<()> {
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
            env_from(&[("WT_SESSION", "guid")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("TERM", "xterm-256color")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("WEZTERM_PANE", "0")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("WEZTERM_EXECUTABLE", "wezterm-gui.exe")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("ALACRITTY_WINDOW_ID", "1")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("ALACRITTY_SOCKET", "pipe")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("KITTY_WINDOW_ID", "1")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("GHOSTTY_RESOURCES_DIR", "C:\\ghostty")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("ConEmuPID", "4242")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("TERM_PROGRAM", "vscode")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("SSH_TTY", "/dev/pts/0")])
        ));
        assert!(supports_osc11_reset_for(
            true,
            env_from(&[("SSH_CONNECTION", "10.0.0.1 1234 10.0.0.2 22")])
        ));

        // Windows legacy conhost and empty env vars.
        assert!(!supports_osc11_reset_for(true, env_from(&[])));
        assert!(!supports_osc11_reset_for(
            true,
            env_from(&[("WT_SESSION", ""), ("TERM", "")])
        ));

        // Unix defaults and tmux.
        assert!(supports_osc11_reset_for(
            false,
            env_from(&[("TERM", "xterm-256color")])
        ));
        assert!(supports_osc11_reset_for(
            false,
            env_from(&[
                ("TMUX", "/tmp/tmux-1000/default,1,0"),
                ("TERM", "tmux-256color")
            ])
        ));
        assert!(supports_osc11_reset_for(
            false,
            env_from(&[("STY", ""), ("TERM", "xterm-256color")])
        ));

        // Unsupported terminals and GNU Screen (including uppercase TERM).
        for term in [
            "dumb",
            "linux",
            "st",
            "st-256color",
            "DUMB",
            "LINUX",
            "ST",
            "ST-256color",
        ] {
            assert!(
                !supports_osc11_reset_for(false, env_from(&[("TERM", term)])),
                "expected Unix TERM={term} to disable OSC 11"
            );
            assert!(
                !supports_osc11_reset_for(
                    true,
                    env_from(&[("WT_SESSION", "guid"), ("TERM", term)])
                ),
                "expected Windows TERM={term} to disable OSC 11"
            );
        }
        assert!(!supports_osc11_reset_for(
            false,
            env_from(&[("STY", "1234.pts"), ("TERM", "screen-256color")])
        ));
        assert!(!supports_osc11_reset_for(
            true,
            env_from(&[("STY", "1234.pts"), ("WT_SESSION", "guid")])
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

        // default -> RGB emits OSC 11 once.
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

        // normal reset + commit leaves state unset so reset_now_with emits 0 bytes.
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
            queue_sync_with(&state, &mut buf, Color::Reset, false, true, emit_ansi).unwrap();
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
}

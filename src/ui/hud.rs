//! One-line driver-station HUD with top-right `[1]`–`[9]` preset bar.

use super::sanitize::sanitize_inline;
use super::theme::{bold, dim, plain, Theme};
use super::watchlist::ellipsize;
use crate::app::{App, Focus};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use std::time::{SystemTime, UNIX_EPOCH};

// HUD offline animation: the keyword plus 0→3 dots, one dot per step, so a
// full loop takes 1.6 s — slow enough to read, fast enough to prove the app
// is alive.
#[cfg(test)]
pub(crate) const OFFLINE_KEYWORD: &str = "DISCONNECTED";
pub(crate) const MAX_DOTS: usize = 3;
pub(crate) const DOT_STEP_MS: u128 = 400;

const OFFLINE_FRAMES: [&str; 4] = [
    "DISCONNECTED   ",
    "DISCONNECTED.  ",
    "DISCONNECTED.. ",
    "DISCONNECTED...",
];

pub(super) fn draw_hud(f: &mut Frame, app: &mut App, area: Rect, now: std::time::Instant) {
    let th = &app.theme;
    let hud_style = th.hud_style();
    f.buffer_mut().set_style(area, hud_style);
    let ip = sanitize_inline(&format_hud_target(&app.target)).into_owned();
    let comm = if app.connected {
        Span::styled(
            format!("CONNECTED ({})", ip),
            Style::default().fg(th.ok).add_modifier(Modifier::BOLD),
        )
    } else {
        // RIONT retries forever (README: "auto-reconnects forever"), so
        // EVERY offline frame is an attempt in flight — the very first one
        // included. The marching dots are what says so: a frozen keyword on
        // an unreachable robot reads as a hung app. The failure cause is NOT
        // here (the client logs it): the HUD carries only what an operator
        // acts on — that the link is down, and which address is hammered.
        Span::styled(
            offline_label(now_ms()),
            Style::default().fg(th.err).add_modifier(Modifier::BOLD),
        )
    };
    // While OFFLINE the retried target is named too: an operator coming back
    // after a crash must see WHICH address RIONT is hammering (a stale
    // last_target otherwise reads as "connected to the sim" ghost state).
    let mut comm = vec![comm];
    if !app.connected {
        comm.push(dim(format!(" {}", ip), th));
    }

    // RUNTIME: how long the current connection has been up, measured
    // locally. Starts from zero on every connect (a robot-code restart
    // drops the link, so it restarts there too), freezes at the value the
    // session reached while disconnected. Rendered HH:MM:SS, no local-app
    // wall clock, no dependence on robot clock sync.
    let runtime = match (app.connected_since, app.runtime_at_disconnect) {
        (Some(_), Some(frozen)) => fmt_hms(frozen.as_secs()),
        (Some(since), None) => fmt_hms(now.saturating_duration_since(since).as_secs()),
        (None, frozen) => match frozen {
            Some(d) => fmt_hms(d.as_secs()),
            None => "--:--:--".into(),
        },
    };

    let mut line = vec![
        dim("[", th),
        // Single source of truth: Cargo.toml's `version`, baked in at
        // compile time. Never hardcode a version string here.
        bold(format!("RIONT v{}", env!("CARGO_PKG_VERSION"))),
        dim("]  [", th),
    ];
    line.extend(comm);
    line.extend([
        dim("]", th),
        dim("  [RUNTIME: ", th),
        plain(runtime),
        dim("]", th),
        dim(format!("  {} topics", app.store.topics.len()), th),
    ]);

    let left_len: usize = line.iter().map(|s| s.content.chars().count()).sum();
    app.hud_width = area.width;
    app.hud_left_width = left_len as u16;
    app.layout.hud_area = area;
    app.layout.preset_pills = [None; 9];

    let avail = (area.width as usize).saturating_sub(left_len + 2);
    let (bar_spans, bar_w, rel_pills) = build_preset_bar(app, avail);
    if !bar_spans.is_empty() && left_len + 2 + bar_w <= area.width as usize {
        let pad = (area.width as usize) - left_len - bar_w;
        line.push(plain(" ".repeat(pad)));
        line.extend(bar_spans);
        let bar_x = area.x + area.width.saturating_sub(bar_w as u16);
        for (i, rel) in rel_pills.into_iter().enumerate() {
            if let Some((off, pw)) = rel {
                app.layout.preset_pills[i] = Some(Rect {
                    x: bar_x + off,
                    y: area.y,
                    width: pw,
                    height: area.height,
                });
            }
        }
    }

    f.render_widget(Paragraph::new(Line::from(line)).style(hud_style), area);
}

/// Return the preset label to display after `N:`, suppressing empty names or a
/// redundant name equal to the slot's own digit (so slot 1 never shows `[1:1]`).
fn display_preset_name(slot_idx: usize, name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.parse::<usize>() == Ok(slot_idx + 1) {
        ""
    } else {
        trimmed
    }
}

fn preset_pill_spans(
    idx: usize,
    occupied: bool,
    active: bool,
    hovered: bool,
    inner_text: String,
    th: &Theme,
) -> Vec<Span<'static>> {
    if hovered && active {
        vec![
            Span::styled(
                "[",
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                inner_text,
                Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "]",
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
            ),
        ]
    } else if hovered {
        vec![
            dim("[", th),
            Span::styled(
                inner_text,
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
            ),
            dim("]", th),
        ]
    } else if active {
        vec![
            dim("[", th),
            Span::styled(
                inner_text,
                Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
            ),
            dim("]", th),
        ]
    } else if occupied {
        vec![dim("[", th), plain(inner_text), dim("]", th)]
    } else {
        vec![Span::styled(
            format!("[{}]", idx + 1),
            Style::default().fg(th.border_grey),
        )]
    }
}

type PresetBarLayout = (Vec<Span<'static>>, usize, [Option<(u16, u16)>; 9]);

fn build_preset_bar(app: &App, avail: usize) -> PresetBarLayout {
    let hovered_slot = if app.focus == Focus::Presets {
        Some(app.preset_cursor.min(8))
    } else {
        None
    };
    let active_slot = app.active_preset.filter(|&i| i < 9);
    let preset_dirty = app.preset_dirty;
    let th = &app.theme;

    app.with_preset_slots(|slots| {
        let mut rel_pills = [None; 9];

        if avail >= 35 {
            let mut extra = avail - 35;
            let show_dirty = active_slot.is_some() && preset_dirty && extra >= 1;
            if show_dirty {
                extra -= 1;
            }

            let mut names: [String; 9] = Default::default();
            // Priority: hovered slot expands first, then active slot.
            if let Some(hi) = hovered_slot {
                if let Some(ps) = &slots[hi] {
                    let disp = sanitize_inline(display_preset_name(hi, &ps.name));
                    if !disp.is_empty() && extra >= 2 {
                        let budget = extra - 1;
                        let shown = ellipsize(&disp, budget);
                        extra -= 1 + shown.chars().count();
                        names[hi] = shown;
                    }
                }
            }
            if let Some(ai) = active_slot {
                if Some(ai) != hovered_slot {
                    if let Some(ps) = &slots[ai] {
                        let disp = sanitize_inline(display_preset_name(ai, &ps.name));
                        if !disp.is_empty() && extra >= 2 {
                            let budget = extra - 1;
                            let shown = ellipsize(&disp, budget);
                            names[ai] = shown;
                        }
                    }
                }
            }

            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut x_off = 0u16;
            for (i, slot) in slots.iter().enumerate() {
                if i > 0 {
                    spans.push(plain(" "));
                    x_off += 1;
                }
                let occupied = slot.is_some();
                let active = active_slot == Some(i);
                let hovered = hovered_slot == Some(i);
                let mut inner = format!("{}", i + 1);
                if !names[i].is_empty() {
                    inner.push(':');
                    inner.push_str(&names[i]);
                }
                if active && show_dirty {
                    inner.push('*');
                }
                let pill = preset_pill_spans(i, occupied, active, hovered, inner, th);
                let pw: u16 = pill.iter().map(|s| s.content.chars().count() as u16).sum();
                rel_pills[i] = Some((x_off, pw));
                x_off += pw;
                spans.extend(pill);
            }
            return (spans, x_off as usize, rel_pills);
        }

        if avail >= 27 {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut x_off = 0u16;
            for (i, slot) in slots.iter().enumerate() {
                let occupied = slot.is_some();
                let active = active_slot == Some(i);
                let hovered = hovered_slot == Some(i);
                let pill =
                    preset_pill_spans(i, occupied, active, hovered, format!("{}", i + 1), th);
                let pw: u16 = pill.iter().map(|s| s.content.chars().count() as u16).sum();
                rel_pills[i] = Some((x_off, pw));
                x_off += pw;
                spans.extend(pill);
            }
            return (spans, x_off as usize, rel_pills);
        }

        if avail >= 4 {
            if let Some(idx) = hovered_slot.or(active_slot) {
                let occupied = slots[idx].is_some();
                let active = active_slot == Some(idx);
                let hovered = hovered_slot == Some(idx);
                let mut inner = format!("{}", idx + 1);
                if let Some(ps) = &slots[idx] {
                    let disp = sanitize_inline(display_preset_name(idx, &ps.name));
                    if !disp.is_empty() {
                        inner.push(':');
                        inner.push_str(&disp);
                    }
                }
                if active && preset_dirty {
                    inner.push('*');
                }
                let inner = ellipsize(&inner, avail.saturating_sub(2));
                let pill = preset_pill_spans(idx, occupied, active, hovered, inner, th);
                let pw: u16 = pill.iter().map(|s| s.content.chars().count() as u16).sum();
                rel_pills[idx] = Some((0, pw));
                return (pill, pw as usize, rel_pills);
            }
        }

        (Vec::new(), 0, rel_pills)
    })
}

/// Wall-clock milliseconds, for the HUD's offline animation. The render
/// loop is stateless and ticks at 120 Hz, so the phase is derived here
/// instead of being tracked on `App`. Wall clock (not `Instant`) keeps the
/// phase identical across frames and pins it at step 0 before the epoch,
/// which still renders a readable keyword.
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Animated offline keyword: `DISCONNECTED`, then 0→3 dots, then back to
/// none, forever. Padded to its widest frame so the address and RUNTIME to
/// its right stay put while the dots march — a HUD that shimmies at 2.5 Hz
/// is worse than one that pauses.
pub(crate) fn offline_label(now: u128) -> &'static str {
    OFFLINE_FRAMES[(now / DOT_STEP_MS) as usize % (MAX_DOTS + 1)]
}

fn fmt_hms(total_secs: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        total_secs / 3600,
        (total_secs / 60) % 60,
        total_secs % 60
    )
}

/// Format the HUD target label: strip IPv6 brackets and hide ports except
/// Systemcore System Server (`6810`) so non-6810 targets keep the exact HUD
/// width budget.
fn format_hud_target(target: &str) -> String {
    let (host, port) = riont_nt4::split_target_host_port(target);
    match port {
        Some(p @ 6810) => {
            if host.contains(':') {
                format!("[{host}]:{p}")
            } else {
                format!("{host}:{p}")
            }
        }
        _ => host.to_string(),
    }
}

/// Humanized Δ since last change: `20ms`, `14.2s`, `3.4m`, `1.2h`.
pub(super) fn fmt_delta(secs: f64) -> String {
    if secs < 1.0 {
        format!("{:.0}ms", secs * 1000.0)
    } else if secs < 90.0 {
        format!("{:.1}s", secs)
    } else if secs < 5400.0 {
        format!("{:.1}m", secs / 60.0)
    } else {
        format!("{:.1}h", secs / 3600.0)
    }
}

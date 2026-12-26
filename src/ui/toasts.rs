//! Bottom-right transient toast notifications.

use super::sanitize::sanitize_inline;
use super::theme::Theme;
use crate::app::{App, Mode};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

const MAX_TOAST_LINES: usize = 4;

fn toast_kind_tag(kind: crate::app::ToastKind) -> &'static str {
    match kind {
        crate::app::ToastKind::Info => "INFO",
        crate::app::ToastKind::Success => "SUCCESS",
        crate::app::ToastKind::Warn => "WARN",
        crate::app::ToastKind::Error => "ERROR",
    }
}

fn toast_color(kind: crate::app::ToastKind, th: &Theme) -> Color {
    match kind {
        crate::app::ToastKind::Info => th.muted,
        crate::app::ToastKind::Success => th.ok,
        crate::app::ToastKind::Warn => th.warn,
        crate::app::ToastKind::Error => th.err,
    }
}

/// Word-wrap `text` (splitting overlong tokens by char) into at most
/// `max_lines` lines of width `max_w`, ellipsizing the final line on overflow.
fn wrap_toast_lines(text: &str, max_w: usize, max_lines: usize) -> Vec<String> {
    if max_w == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut overflow = false;

    'outer: for para in text.split('\n') {
        let mut cur = String::new();
        let mut cur_len = 0usize;
        for word in para.split_whitespace() {
            let word_len = word.chars().count();
            if !cur.is_empty() {
                if cur_len + 1 + word_len <= max_w {
                    cur.push(' ');
                    cur.push_str(word);
                    cur_len += 1 + word_len;
                    continue;
                }
                lines.push(std::mem::take(&mut cur));
                cur_len = 0;
                if lines.len() == max_lines {
                    overflow = true;
                    break 'outer;
                }
            }
            if word_len <= max_w {
                cur.push_str(word);
                cur_len = word_len;
            } else {
                let mut chars = word.chars().peekable();
                while chars.peek().is_some() {
                    let chunk: String = chars.by_ref().take(max_w).collect();
                    let chunk_len = chunk.chars().count();
                    if chars.peek().is_some() {
                        lines.push(chunk);
                        if lines.len() == max_lines {
                            overflow = true;
                            break 'outer;
                        }
                    } else {
                        cur = chunk;
                        cur_len = chunk_len;
                    }
                }
            }
        }
        if lines.len() == max_lines {
            overflow = true;
            break;
        }
        lines.push(cur);
    }

    if overflow {
        if let Some(last) = lines.last_mut() {
            if last.chars().count() >= max_w {
                let mut trimmed: String = last.chars().take(max_w.saturating_sub(1)).collect();
                trimmed.push('…');
                *last = trimmed;
            } else {
                last.push('…');
            }
        }
    }
    lines
}

pub(super) fn draw_toasts(f: &mut Frame, app: &App) {
    let root = f.area();
    // The inline edit prompt is bottom-anchored and rendered BEFORE the
    // toasts; during Edit shift the stack up so a toast's Clear can never
    // erase the prompt (or its parse error) — they share the same rows.
    let shift = if app.mode == Mode::Edit { 5u16 } else { 0u16 };
    let mut bottom = root.height.saturating_sub(1 + shift); // just above the status bar
    for toast in app.toasts.iter().rev().take(3) {
        let text = format!(
            "[{}] {}",
            toast_kind_tag(toast.kind),
            sanitize_inline(&toast.msg)
        );
        // Clamp width to 60 cols (inner 58) and wrap up to 4 lines so
        // aggregated warnings remain visible instead of clipping off-screen.
        let w = ((text.chars().count() as u16) + 4)
            .clamp(12, 60)
            .min(root.width);
        let inner_w = w.saturating_sub(2) as usize;
        if inner_w == 0 {
            break;
        }
        let wrapped = wrap_toast_lines(&text, inner_w, MAX_TOAST_LINES);
        let h = (wrapped.len() as u16).saturating_add(2);
        if bottom < h {
            break;
        }
        let rect = Rect {
            x: root.width.saturating_sub(w + 1),
            y: bottom - h,
            width: w,
            height: h,
        };
        f.render_widget(Clear, rect);
        let color = toast_color(toast.kind, &app.theme);
        let block = Block::default()
            .borders(Borders::ALL)
            .style(app.theme.surface_style())
            .border_style(Style::default().fg(color));
        f.render_widget(block, rect);
        let inner = Rect {
            x: rect.x + 1,
            y: rect.y + 1,
            width: w.saturating_sub(2),
            height: wrapped.len() as u16,
        };
        let lines: Vec<Line> = wrapped
            .into_iter()
            .map(|l| Line::from(Span::styled(l, Style::default().fg(color))))
            .collect();
        f.render_widget(
            Paragraph::new(lines).style(app.theme.surface_style()),
            inner,
        );
        bottom = bottom.saturating_sub(h);
    }
}

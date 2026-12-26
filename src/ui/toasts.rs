//! Bottom-right transient toast notifications.

use super::theme::Theme;
use super::watchlist::ellipsize;
use crate::app::{App, Mode};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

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

pub(super) fn draw_toasts(f: &mut Frame, app: &App) {
    let root = f.area();
    // The inline edit prompt is bottom-anchored and rendered BEFORE the
    // toasts; during Edit shift the stack up so a toast's Clear can never
    // erase the prompt (or its parse error) — they share the same rows.
    let shift = if app.mode == Mode::Edit { 5u16 } else { 0u16 };
    let mut bottom = root.height.saturating_sub(1 + shift); // just above the status bar
    for toast in app.toasts.iter().rev().take(3) {
        let text = format!("[{}] {}", toast_kind_tag(toast.kind), toast.msg);
        // Clamp to the terminal width (never skip rendering on narrow
        // terms) and ellipsize to the inner width so long failure reasons
        // terminate visibly instead of hard-clipping mid-word.
        let w = ((text.chars().count() as u16) + 4)
            .clamp(12, 60)
            .min(root.width);
        let h = 3u16;
        if bottom < h {
            break;
        }
        let text = ellipsize(&text, (w as usize).saturating_sub(2));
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
            .border_style(Style::default().fg(color));
        f.render_widget(block, rect);
        let inner = Rect {
            x: rect.x + 1,
            y: rect.y + 1,
            width: w.saturating_sub(2),
            height: 1,
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(text, Style::default().fg(color)))),
            inner,
        );
        bottom = bottom.saturating_sub(h);
    }
}

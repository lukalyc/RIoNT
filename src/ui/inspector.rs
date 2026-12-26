//! Passive `INSPECT` dock rendering (metadata, schema leaves, hex view).

use super::hud::fmt_delta;
use super::theme::{dim, muted, plain, BORDER_GREY, MUTED};
use crate::app::{App, Focus};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub(super) fn draw_inspector(f: &mut Frame, app: &mut App, area: Rect, now: std::time::Instant) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(BORDER_GREY))
        .title(Span::styled(" INSPECT ", Style::default().fg(MUTED)));
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.layout.inspector_area = area;
    app.layout.inspector_inner = inner;

    let w = inner.width as usize;
    // Mirror the EFFECTIVE active topic: with focus on the watchlist the
    // tree cursor is stale, yet every active command (e/edit, copy path)
    // acts on the card — so the dock shows the card's topic there. The
    // dock stays strictly passive; only WHAT it mirrors changes.
    let (path, is_topic) = if app.focus == Focus::Watchlist {
        // Canvas rows are always topics; an empty canvas shows the
        // no-selection state.
        match app.active_topic() {
            Some(t) => (t, true),
            None => (String::new(), false),
        }
    } else {
        app.cursor_path().unwrap_or_else(|| (String::new(), false))
    };

    let mut lines: Vec<Line> = Vec::new();
    if path.is_empty() {
        lines.push(Line::from(dim("(no topic selected)")));
    } else if !is_topic {
        lines.push(Line::from(vec![dim("Path:  "), plain(&path)]));
        lines.push(Line::from(dim("(directory)")));
    } else if let Some(t) = app.store.topics.get(&path) {
        lines.push(Line::from(vec![
            dim("Path:  "),
            plain(ellipsize_left(&path, w.saturating_sub(7))),
        ]));

        let flags = match (t.persistent, t.retained) {
            (true, true) => "persistent,retained",
            (true, false) => "persistent",
            (false, true) => "retained",
            (false, false) => "read",
        };
        lines.push(Line::from(vec![
            dim("Type:  "),
            plain(t.data_type.as_str()),
            dim("  Flags: "),
            dim(flags),
        ]));

        let hz = t
            .hz_at(now)
            .map(|h| format!("{:.1} Hz", h))
            .unwrap_or_else(|| "--".into());
        let age = t
            .age_secs_at(now)
            .map(fmt_delta)
            .unwrap_or_else(|| "--".into());
        lines.push(Line::from(vec![
            dim("Rate:  "),
            muted(hz),
            dim(format!("  \u{394} {}", age)),
        ]));

        let val = t
            .current
            .as_ref()
            .map(|v| v.format_bounded(w))
            .unwrap_or(std::borrow::Cow::Borrowed("-"));
        lines.push(Line::from(vec![
            dim("Value: "),
            plain(super::watchlist::ellipsize(&val, w.saturating_sub(8))),
        ]));

        // Undecoded struct topic (wire type binary, `type_str` `struct:*`):
        // instead of a bare `<N bytes>`, show the advertised structSchema
        // flattened to its leaf fields plus a hex view of the raw bytes.
        // Decoded structs (e.g. struct:Pose2d) keep the plain value display.
        if t.type_str
            .as_deref()
            .is_some_and(|s| s.starts_with("struct:"))
        {
            if let Some(riont_store::store::NtValue::Raw(bytes)) = &t.current {
                if let Some(schema) = t.struct_schema.as_deref() {
                    let leaves: std::borrow::Cow<'_, [riont_store::schema::SchemaLeaf]> =
                        match t.parsed_schema.as_deref() {
                            Some(cached) => std::borrow::Cow::Borrowed(cached),
                            None => std::borrow::Cow::Owned(
                                riont_store::schema::parse_struct_schema(schema),
                            ),
                        };
                    if leaves.is_empty() {
                        // Malformed/empty schema: degrade to the raw string.
                        lines.push(Line::from(vec![
                            dim("Schema: "),
                            dim(ellipsize_left(schema, w.saturating_sub(8))),
                        ]));
                    } else {
                        // Cap the leaf list so a wide schema can't push the
                        // hex view below the dock's fixed pane.
                        const MAX_SCHEMA_LEAVES: usize = 8;
                        for leaf in leaves.iter().take(MAX_SCHEMA_LEAVES) {
                            lines.push(Line::from(vec![
                                plain("  "),
                                plain(leaf.name.clone()),
                                dim(format!(" {}", leaf.ty)),
                            ]));
                        }
                        if leaves.len() > MAX_SCHEMA_LEAVES {
                            lines.push(Line::from(dim(format!(
                                "  … {} more fields",
                                leaves.len() - MAX_SCHEMA_LEAVES
                            ))));
                        }
                    }
                }
                for row in hex_rows(bytes) {
                    lines.push(Line::from(dim(row)));
                }
            }
        }
    }

    f.render_widget(Paragraph::new(lines), inner);
}

/// Left-ellipsize: keep the tail (most specific path segments) visible.
fn ellipsize_left(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width || width < 2 {
        return s.to_string();
    }
    format!("…{}", s.chars().skip(n - width + 1).collect::<String>())
}

/// Hex-dump rows for the inspector dock: 8 bytes per row with a 4-digit
/// offset column, capped at [`HEX_VIEW_CAP`] bytes with a trailing
/// ellipsis row when truncated. The dock's `Paragraph` clips anything
/// past its fixed pane height — rows must never force a scroll or wrap.
const HEX_VIEW_CAP: usize = 64;

fn hex_rows(bytes: &[u8]) -> Vec<String> {
    use std::fmt::Write;
    let shown = &bytes[..bytes.len().min(HEX_VIEW_CAP)];
    let mut rows =
        Vec::with_capacity(shown.len().div_ceil(8) + usize::from(bytes.len() > HEX_VIEW_CAP));
    for (i, chunk) in shown.chunks(8).enumerate() {
        let mut row = String::with_capacity(4 + chunk.len() * 3);
        let _ = write!(row, "{:04x}", i * 8);
        for b in chunk {
            let _ = write!(row, " {:02x}", b);
        }
        rows.push(row);
    }
    if bytes.len() > HEX_VIEW_CAP {
        rows.push(format!("… +{} bytes", bytes.len() - HEX_VIEW_CAP));
    }
    rows
}

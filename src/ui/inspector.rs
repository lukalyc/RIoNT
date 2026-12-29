//! Passive `INSPECT` dock rendering (metadata, schema leaves, hex view).

use super::hud::fmt_delta;
use super::sanitize::{sanitize_inline, sanitize_inline_cow};
use super::theme::{dim, muted, plain};
use crate::app::{App, Focus};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub(super) fn draw_inspector(f: &mut Frame, app: &mut App, area: Rect, now: std::time::Instant) {
    let th = &app.theme;
    let block = Block::default()
        .borders(Borders::ALL)
        .style(th.canvas_style())
        .border_style(Style::default().fg(th.border_grey))
        .title(Span::styled(" INSPECT ", Style::default().fg(th.muted)));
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
        lines.push(Line::from(dim("(no topic selected)", th)));
    } else if !is_topic {
        lines.push(Line::from(vec![
            dim("Path:  ", th),
            plain(sanitize_inline(&path)),
        ]));
        lines.push(Line::from(dim("(directory)", th)));
        if let Some((_kind, active, pending, default)) = app.chooser_info_for_inspect(&path) {
            if let Some(a) = active.as_deref() {
                let clean = sanitize_inline(a);
                lines.push(Line::from(vec![
                    dim("Active:  ", th),
                    plain(ellipsize_right(&clean, w.saturating_sub(9))),
                ]));
            }
            if let Some(p) = pending.as_deref() {
                if pending.as_deref() != active.as_deref() {
                    let clean = sanitize_inline(p);
                    lines.push(Line::from(vec![
                        dim("Pending: ", th),
                        Span::styled(
                            ellipsize_right(&clean, w.saturating_sub(9)),
                            Style::default().fg(th.amber),
                        ),
                    ]));
                }
            }
            if let Some(d) = default.as_deref() {
                let clean = sanitize_inline(d);
                lines.push(Line::from(vec![
                    dim("Default: ", th),
                    dim(ellipsize_right(&clean, w.saturating_sub(9)), th),
                ]));
            }
            lines.push(Line::from(dim("Chooser: press e to pick option", th)));
        } else if let Some((value_topic, tune_topic, is_editable)) = app.robust_tunable_info(&path)
        {
            push_robust_tunable_lines(
                &mut lines,
                app,
                &path,
                (&value_topic, &tune_topic, is_editable),
                w,
                th,
            );
        }
    } else if let Some((_, t)) = crate::app::lookup_store_topic(&app.store, &path) {
        let clean_path = sanitize_inline(&path);
        lines.push(Line::from(vec![
            dim("Path:  ", th),
            plain(ellipsize_left(&clean_path, w.saturating_sub(7))),
        ]));

        let flags = format_flags(t);
        lines.push(Line::from(vec![
            dim("Type:  ", th),
            plain(t.data_type.as_str()),
            dim("  Flags: ", th),
            dim(flags, th),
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
            dim("Rate:  ", th),
            muted(hz, th),
            dim(format!("  \u{394} {}", age), th),
        ]));

        let val = sanitize_inline_cow(
            t.current
                .as_ref()
                .map(|v| v.format_bounded(w))
                .unwrap_or(std::borrow::Cow::Borrowed("-")),
        );
        lines.push(Line::from(vec![
            dim("Value: ", th),
            plain(ellipsize_right(&val, w.saturating_sub(7))),
        ]));
        if let Some((kind, active, pending, _default)) = app.chooser_info_for_inspect(&path) {
            lines.push(Line::from(dim("Chooser: press e to pick option", th)));
            if active != pending {
                let leaf = path.rsplit('/').next().unwrap_or(path.as_str());
                let is_pending_leaf = match kind {
                    riont_store::store::ChooserKind::StringChooser => leaf == "selected",
                    riont_store::store::ChooserKind::Selectable => leaf == "tune",
                };
                if is_pending_leaf {
                    if let Some(a) = active.as_deref().filter(|_| {
                        kind == riont_store::store::ChooserKind::Selectable && pending.is_some()
                    }) {
                        let clean = sanitize_inline(a);
                        lines.push(Line::from(vec![
                            dim("Active:  ", th),
                            Span::styled(
                                ellipsize_right(&clean, w.saturating_sub(9)),
                                Style::default().fg(th.amber),
                            ),
                        ]));
                    }
                } else if let Some(p) = pending.as_deref() {
                    let clean = sanitize_inline(p);
                    lines.push(Line::from(vec![
                        dim("Pending: ", th),
                        Span::styled(
                            ellipsize_right(&clean, w.saturating_sub(9)),
                            Style::default().fg(th.amber),
                        ),
                    ]));
                }
            }
        } else if let Some((value_topic, tune_topic, is_editable)) = app.robust_tunable_info(&path)
        {
            push_robust_tunable_lines(
                &mut lines,
                app,
                &path,
                (&value_topic, &tune_topic, is_editable),
                w,
                th,
            );
        }

        // Struct topics whose wire value is still Raw(bytes): first try
        // dynamic decoding against the store's `.schema/struct:*` registry.
        // If decoded, render clean `name = value` lines (no hex); otherwise
        // fall back to the advertised structSchema leaves plus hex view.
        // Pre-decoded structs (Pose2d, Pose3d, etc.) keep the plain Value line.
        if let Some(type_str) = t.type_str.as_deref().filter(|s| s.starts_with("struct:")) {
            if let Some(riont_store::store::NtValue::Raw(bytes)) = &t.current {
                let dynamic_fields = if t.allows_dynamic_registry_decode() {
                    riont_store::schema::decode_dynamic_struct(type_str, bytes, &app.store.schemas)
                        .filter(|fields| !fields.is_empty())
                } else {
                    None
                };
                if let Some(fields) = dynamic_fields {
                    let budget = inner.height.saturating_sub(4) as usize;
                    if budget > 0 {
                        let (shown, remaining) = if fields.len() > budget {
                            let show = budget.saturating_sub(1);
                            (show, fields.len() - show)
                        } else {
                            (fields.len(), 0)
                        };
                        for (name, val) in fields.iter().take(shown) {
                            let clean_val = sanitize_inline(val);
                            if name == "\u{2026}" {
                                lines.push(Line::from(dim(
                                    ellipsize_right(&format!("  \u{2026} {}", clean_val), w),
                                    th,
                                )));
                                continue;
                            }
                            let clean_name = sanitize_inline(name);
                            let prefix = "  ";
                            let sep = " = ";
                            let val_budget = w.saturating_sub(prefix.len() + sep.len() + 4);
                            let val_disp = ellipsize_right(&clean_val, val_budget);
                            let val_len = val_disp.chars().count();
                            let name_budget = w.saturating_sub(prefix.len() + sep.len() + val_len);
                            let name_disp = ellipsize_left(&clean_name, name_budget);
                            lines.push(Line::from(vec![
                                plain(prefix),
                                plain(name_disp),
                                dim(sep, th),
                                plain(val_disp),
                            ]));
                        }
                        if remaining > 0 {
                            lines.push(Line::from(dim(
                                ellipsize_right(&format!("… +{} more", remaining), w),
                                th,
                            )));
                        }
                    }
                } else {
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
                            let clean_schema = sanitize_inline(schema);
                            lines.push(Line::from(vec![
                                dim("Schema: ", th),
                                dim(ellipsize_left(&clean_schema, w.saturating_sub(8)), th),
                            ]));
                        } else {
                            // Cap the leaf list so a wide schema can't push the
                            // hex view below the dock's fixed pane.
                            const MAX_SCHEMA_LEAVES: usize = 8;
                            for leaf in leaves.iter().take(MAX_SCHEMA_LEAVES) {
                                lines.push(Line::from(vec![
                                    plain("  "),
                                    plain(sanitize_inline(&leaf.name).into_owned()),
                                    dim(format!(" {}", sanitize_inline(&leaf.ty)), th),
                                ]));
                            }
                            if leaves.len() > MAX_SCHEMA_LEAVES {
                                lines.push(Line::from(dim(
                                    format!("  … {} more fields", leaves.len() - MAX_SCHEMA_LEAVES),
                                    th,
                                )));
                            }
                        }
                    }
                    let (rows, remaining) = format_hex_dump(bytes, HEX_VIEW_CAP);
                    for row in rows {
                        lines.push(Line::from(dim(row, th)));
                    }
                    if remaining > 0 {
                        lines.push(Line::from(dim(format!("… +{} bytes", remaining), th)));
                    }
                }
            }
        }
    }

    f.render_widget(Paragraph::new(lines).style(th.canvas_style()), inner);
}

fn format_flags(t: &riont_store::store::TopicData) -> String {
    let mut parts = Vec::with_capacity(4);
    if t.persistent {
        parts.push("persistent");
    }
    if t.retained {
        parts.push("retained");
    }
    if t.robust {
        parts.push("robust");
    }
    if t.mutable == Some(false) {
        parts.push("read-only");
    }
    if parts.is_empty() {
        "read".to_string()
    } else {
        parts.join(",")
    }
}

fn push_robust_tunable_lines(
    lines: &mut Vec<Line<'_>>,
    app: &App,
    path: &str,
    tunable: (&str, &str, bool),
    w: usize,
    th: &super::theme::Theme,
) {
    let (value_topic, tune_topic, is_editable) = tunable;
    let val_cur = crate::app::lookup_store_topic(&app.store, value_topic)
        .and_then(|(_, td)| td.current.as_ref());
    let tune_cur = crate::app::lookup_store_topic(&app.store, tune_topic)
        .and_then(|(_, td)| td.current.as_ref());
    let val_str = val_cur.map(|v| sanitize_inline_cow(v.format_bounded(w)).into_owned());
    let tune_str = tune_cur.map(|v| sanitize_inline_cow(v.format_bounded(w)).into_owned());
    let differs = val_cur != tune_cur;
    fn norm(s: &str) -> &str {
        s.strip_prefix('/').unwrap_or(s)
    }
    if norm(path) == norm(tune_topic) {
        if let Some(a) = val_str.as_deref().filter(|_| differs) {
            lines.push(Line::from(vec![
                dim("Active: ", th),
                Span::styled(
                    ellipsize_right(a, w.saturating_sub(8)),
                    Style::default().fg(th.amber),
                ),
            ]));
        }
        if is_editable {
            lines.push(Line::from(dim("Tunable: press e to edit", th)));
        }
    } else if norm(path) == norm(value_topic) {
        if let Some(t) = tune_str.as_deref().filter(|_| differs) {
            lines.push(Line::from(vec![
                dim("Tune:   ", th),
                Span::styled(
                    ellipsize_right(t, w.saturating_sub(8)),
                    Style::default().fg(th.amber),
                ),
            ]));
        }
        if is_editable {
            lines.push(Line::from(dim("Tunable: press e to edit", th)));
        }
    } else {
        if let Some(a) = val_str.as_deref() {
            lines.push(Line::from(vec![
                dim("Active: ", th),
                plain(ellipsize_right(a, w.saturating_sub(8))),
            ]));
        }
        if let Some(t) = tune_str.as_deref().filter(|_| differs) {
            lines.push(Line::from(vec![
                dim("Tune:   ", th),
                Span::styled(
                    ellipsize_right(t, w.saturating_sub(8)),
                    Style::default().fg(th.amber),
                ),
            ]));
        }
        if is_editable {
            lines.push(Line::from(dim("Tunable: press e to edit", th)));
        }
    }
}

/// Right-ellipsize to fit within `width` display chars (`""` at 0, `"…"` at 1).
pub(super) fn ellipsize_right(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    format!("{}…", s.chars().take(width - 1).collect::<String>())
}

/// Left-ellipsize: keep the tail (most specific path segments) visible.
pub(super) fn ellipsize_left(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        return s.to_string();
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    format!("…{}", s.chars().skip(n - width + 1).collect::<String>())
}

/// Hex-dump rows for the inspector dock: 8 bytes per row with a 4-digit
/// offset column, capped at [`HEX_VIEW_CAP`] bytes with a trailing
/// ellipsis row when truncated. The dock's `Paragraph` clips anything
/// past its fixed pane height — rows must never force a scroll or wrap.
const HEX_VIEW_CAP: usize = 64;

pub(super) fn format_hex_dump(bytes: &[u8], cap: usize) -> (Vec<String>, usize) {
    use std::fmt::Write;
    let shown = &bytes[..bytes.len().min(cap)];
    let mut rows = Vec::with_capacity(shown.len().div_ceil(8));
    for (i, chunk) in shown.chunks(8).enumerate() {
        let mut row = String::with_capacity(4 + chunk.len() * 3);
        let _ = write!(row, "{:04x}", i * 8);
        for b in chunk {
            let _ = write!(row, " {:02x}", b);
        }
        rows.push(row);
    }
    (rows, bytes.len().saturating_sub(cap))
}

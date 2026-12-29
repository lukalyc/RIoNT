//! Topic tree pane rendering.

use super::sanitize::{sanitize_inline, sanitize_inline_cow};
use super::theme::{bold, dim, ok, plain};
use crate::app::{App, Focus};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem};
use ratatui::Frame;

const INDENT_SPACES: &str = "                                ";

pub(super) fn draw_tree(f: &mut Frame, app: &mut App, area: Rect, now: std::time::Instant) {
    let th = &app.theme;
    let border = if app.focus == Focus::Tree {
        Style::default().fg(th.amber).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(th.border_grey)
    };
    let title = if app.hide_internal_topics {
        " TOPIC TREE (internal hidden) "
    } else {
        " TOPIC TREE "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .style(th.canvas_style())
        .border_style(border)
        .title(Span::styled(
            title,
            if app.focus == Focus::Tree {
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(th.muted)
            },
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let height = inner.height as usize;
    let start = app.with_tree_rows(|rows| {
        let mut start = app.tree_scroll;
        if height > 0 {
            if app.tree_cursor < start {
                start = app.tree_cursor;
            } else if app.tree_cursor >= start + height {
                start = app.tree_cursor + 1 - height;
            }
        }
        start = start.min(rows.len().saturating_sub(height));
        let end = (start + height).min(rows.len());

        let items: Vec<ListItem<'_>> = rows[start..end]
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let idx = start + i;
                let indent = &INDENT_SPACES[..row
                    .depth
                    .saturating_mul(2)
                    .min(INDENT_SPACES.len().min(crate::app::TREE_INDENT_MAX))];
                let selected = idx == app.tree_cursor && app.focus == Focus::Tree;
                // Full row content (leaf, star, type tag, value, Hz) is built
                // once; the selected row reuses the SAME spans so nothing gets
                // clipped out of the highlight — the REVERSED modifier is
                // applied per-span so tag/value/rate all invert with the row.
                let mut spans: Vec<Span<'_>> = if row.is_topic {
                    let td = crate::app::lookup_store_topic(&app.store, &row.path).map(|(_, t)| t);
                    let val = sanitize_inline_cow(
                        td.and_then(|t| t.current.as_ref())
                            .map(|v| v.format_bounded(inner.width as usize))
                            .unwrap_or(std::borrow::Cow::Borrowed("-")),
                    );
                    let ty = td.map(|t| t.data_type.as_str()).unwrap_or("?");
                    let hz = td
                        .and_then(|t| t.hz_at(now))
                        .map(|h| format!("{:.0}Hz", h))
                        .unwrap_or_default();
                    let leaf = sanitize_inline(row.path.rsplit('/').next().unwrap_or(&row.path));
                    // Green type tag = editable (e works); dim = read-only type or immutable.
                    let type_tag = if app.is_topic_effectively_editable(&row.path) {
                        ok(format!(" [{}] ", ty), th)
                    } else {
                        dim(format!(" [{}] ", ty), th)
                    };
                    // Amber bold star = direct pin; dim star = covered by a
                    // subtree (glob) pin — so the tree shows inherited pins too
                    // and Space/x on them is never a surprise.
                    let star = if app.is_direct_pinned(&row.path) {
                        Span::styled(
                            "* ",
                            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                        )
                    } else if app.is_glob_pinned(&row.path) {
                        Span::styled("* ", Style::default().fg(th.muted))
                    } else {
                        plain("")
                    };
                    vec![
                        plain(indent),
                        star,
                        plain(leaf),
                        type_tag,
                        plain(val),
                        dim(format!(" {}", hz), th),
                    ]
                } else {
                    let star = if app.is_exact_glob_pinned(&row.path) {
                        Span::styled(
                            "* ",
                            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                        )
                    } else if app.is_glob_pinned(&row.path) {
                        Span::styled("* ", Style::default().fg(th.muted))
                    } else {
                        plain("")
                    };
                    let mut spans = vec![
                        plain(indent),
                        star,
                        plain(sanitize_inline(&row.label)),
                        dim(format!(" ({})", row.child_count), th),
                    ];
                    if app.is_chooser_dir(&row.path) {
                        spans.push(dim(" [chooser]", th));
                    }
                    spans
                };
                if selected {
                    if th.has_custom_selection() {
                        // Cursor marker takes the place of the first indent spaces;
                        // apply the theme's selection background uniformly across the row.
                        spans[0] = Span::styled(
                            "> ",
                            Style::default()
                                .fg(th.amber)
                                .bg(th.selection_bg)
                                .add_modifier(Modifier::BOLD),
                        );
                        for s in spans.iter_mut() {
                            s.style = s.style.bg(th.selection_bg);
                            if s.style.fg.is_none() {
                                s.style = s.style.fg(th.selection_fg);
                            }
                        }
                        ListItem::new(Line::from(spans)).style(th.selection_style())
                    } else {
                        // Cursor marker takes the place of the first indent spaces;
                        // REVERSED on every span inverts the entire row uniformly.
                        spans[0] = bold("> ");
                        for s in spans.iter_mut() {
                            s.style = s.style.add_modifier(Modifier::REVERSED);
                        }
                        ListItem::new(Line::from(spans))
                            .style(Style::default().add_modifier(Modifier::REVERSED))
                    }
                } else {
                    ListItem::new(Line::from(spans))
                }
            })
            .collect();

        let list = List::new(items);
        f.render_widget(list, inner);
        start
    });

    app.tree_scroll = start;
    app.layout.tree_area = area;
    app.layout.tree_inner = inner;
    app.layout.tree_scroll_start = start;
}

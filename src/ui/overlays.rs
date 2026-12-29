//! Bottom status bar and modal overlays (search, edit, connect, prompts, palette).

use super::centered_rect;
use super::hud::fmt_delta;
use super::inspector::{ellipsize_left, ellipsize_right, format_hex_dump};
use super::sanitize::{sanitize_inline, sanitize_multiline};
use super::theme::{bold, dim, err, muted, plain, rev_themed};
use crate::app::text_input::TextInput;
use crate::app::{App, Focus};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

pub(super) fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    // Hints list only keys that work in the current state — the empty
    // canvas drops its dead card keys (h/j/k/l, x, e, spc) instead of
    // advertising them. Tokens carry priority ranks (lower = kept first)
    // so narrow terminals drop low-priority hints cleanly without ever
    // clipping mid-token.
    let active_watch = if app.focus == Focus::Watchlist {
        app.active_topic()
    } else {
        None
    };
    let tokens: &[(u8, &str)] = match app.focus {
        Focus::Tree => &[
            (0, "j/k move"),
            (0, "spc pin"),
            (1, "i view"),
            (1, "e edit"),
            (2, "h fold"),
            (2, "/ find"),
            (2, "tab watchlist"),
            (4, "g/G ends"),
            (1, "1-9/p presets"),
            (1, "u restore"),
            (0, ": commands"),
            (3, "c connect"),
            (3, ", settings"),
            (0, "q quit"),
        ],
        Focus::Watchlist if app.watchlist.is_empty() => &[
            (0, "tab tree"),
            (1, "1-9/p presets"),
            (1, "u restore"),
            (2, "/ find"),
            (0, ": commands"),
            (2, "c connect"),
            (3, ", settings"),
            (0, "q quit"),
        ],
        Focus::Watchlist
            if active_watch
                .as_deref()
                .is_some_and(|t| app.is_field_card(t)) =>
        {
            &[
                (0, "hjkl move"),
                (0, "x/spc unpin"),
                (2, "J/K order"),
                (2, "r tree"),
                (1, "i view"),
                (1, "e edit"),
                (2, "f field"),
                (1, "v card"),
                (3, "o overlay"),
                (3, "tab tree"),
                (4, "g/G ends"),
                (1, "1-9/p presets"),
                (1, "u restore"),
                (0, ": commands"),
                (3, "c connect"),
                (3, ", settings"),
                (0, "q quit"),
            ]
        }
        Focus::Watchlist
            if active_watch
                .as_deref()
                .is_some_and(|t| app.can_toggle_field_card(t)) =>
        {
            &[
                (0, "hjkl move"),
                (0, "x/spc unpin"),
                (2, "J/K order"),
                (2, "r tree"),
                (1, "i view"),
                (1, "e edit"),
                (1, "v field"),
                (3, "tab tree"),
                (4, "g/G ends"),
                (1, "1-9/p presets"),
                (1, "u restore"),
                (0, ": commands"),
                (3, "c connect"),
                (3, ", settings"),
                (0, "q quit"),
            ]
        }
        Focus::Watchlist => &[
            (0, "hjkl move"),
            (0, "x/spc unpin"),
            (2, "J/K order"),
            (2, "r tree"),
            (1, "i view"),
            (1, "e edit"),
            (2, "tab tree"),
            (4, "g/G ends"),
            (1, "1-9/p presets"),
            (1, "u restore"),
            (0, ": commands"),
            (3, "c connect"),
            (3, ", settings"),
            (0, "q quit"),
        ],
        Focus::Presets => &[
            (0, "j/k move"),
            (0, "spc save"),
            (0, "enter load"),
            (1, "r rename"),
            (1, "x clear"),
            (2, "1-9 load"),
            (0, "esc back"),
        ],
    };
    let hints = fit_status_tokens(tokens, area.width as usize);
    let th = &app.theme;
    let hud_style = th.hud_style();
    f.buffer_mut().set_style(area, hud_style);
    f.render_widget(
        Paragraph::new(Line::from(vec![dim(hints, th)])).style(hud_style),
        area,
    );
}

fn fit_status_tokens(tokens: &[(u8, &str)], max_w: usize) -> String {
    let mut order: Vec<usize> = (0..tokens.len()).collect();
    order.sort_by_key(|&i| (tokens[i].0, i));
    let mut chosen = vec![false; tokens.len()];
    let mut used = 0usize;
    let mut count = 0usize;
    for i in order {
        let tw = tokens[i].1.chars().count();
        let add = if count == 0 { tw } else { 2 + tw };
        if used + add <= max_w {
            chosen[i] = true;
            used += add;
            count += 1;
        }
    }
    tokens
        .iter()
        .enumerate()
        .filter(|(i, _)| chosen[*i])
        .map(|(_, (_, s))| *s)
        .collect::<Vec<_>>()
        .join("  ")
}

/// Render a [`TextInput`] windowed horizontally to `max_w` columns with
/// block-cursor highlighting (or full selection reversal when
/// `input.select_all` is set). Overflow characters past `max_len` keep
/// `overflow_style` so preset-name validation stays visible.
fn text_input_spans(
    input: &TextInput,
    base_style: Style,
    overflow_style: Option<Style>,
    max_len: Option<usize>,
    max_w: usize,
) -> Vec<Span<'static>> {
    if max_w == 0 {
        return Vec::new();
    }
    let over_style = overflow_style.unwrap_or(base_style);
    if input.select_all {
        if input.is_empty() {
            return vec![Span::styled(
                " ",
                base_style.add_modifier(Modifier::REVERSED),
            )];
        }
        let clean = sanitize_inline(input.as_str());
        let cells: Vec<(char, bool, Option<usize>)> = clean
            .chars()
            .take(max_w)
            .enumerate()
            .map(|(i, c)| (c, true, Some(i)))
            .collect();
        return coalesce_input_cells(&cells, max_len, base_style, over_style);
    }

    let (before_raw, cur_raw, after_raw) = input.split_at_cursor();
    let before = sanitize_inline(before_raw);
    let after = sanitize_inline(after_raw);

    let mut cells: Vec<(char, bool, Option<usize>)> =
        Vec::with_capacity(before.chars().count() + 1 + after.chars().count());
    let mut orig = 0usize;
    for ch in before.chars() {
        cells.push((ch, false, Some(orig)));
        orig += 1;
    }
    let cursor_pos = cells.len();
    if let Some(ch) = cur_raw {
        let mut buf = [0u8; 4];
        let clean_cur = sanitize_inline(ch.encode_utf8(&mut buf));
        let mut cur_chars = clean_cur.chars();
        if let Some(first) = cur_chars.next() {
            cells.push((first, true, Some(orig)));
            orig += 1;
            for extra in cur_chars {
                cells.push((extra, false, Some(orig)));
                orig += 1;
            }
        } else {
            cells.push((' ', true, None));
        }
    } else {
        cells.push((' ', true, None));
    }
    for ch in after.chars() {
        cells.push((ch, false, Some(orig)));
        orig += 1;
    }

    let total = cells.len();
    let (win_start, win_end) = if total <= max_w {
        (0, total)
    } else if cursor_pos < max_w {
        (0, max_w)
    } else {
        (cursor_pos + 1 - max_w, cursor_pos + 1)
    };
    let mut window = cells[win_start..win_end].to_vec();
    let wlen = window.len();
    if win_start > 0 && wlen >= 3 && cursor_pos > win_start {
        window[0] = ('…', false, None);
    }
    if win_end < total && wlen >= 3 && cursor_pos + 1 < win_end {
        window[wlen - 1] = ('…', false, None);
    }
    coalesce_input_cells(&window, max_len, base_style, over_style)
}

fn coalesce_input_cells(
    cells: &[(char, bool, Option<usize>)],
    max_len: Option<usize>,
    base_style: Style,
    overflow_style: Style,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut cur_style: Option<Style> = None;
    let mut buf = String::new();
    for &(ch, is_cursor, orig_idx) in cells {
        let is_over = match (max_len, orig_idx) {
            (Some(limit), Some(idx)) => idx >= limit,
            _ => false,
        };
        let mut style = if is_over { overflow_style } else { base_style };
        if is_cursor {
            style = style.add_modifier(Modifier::REVERSED);
        }
        if cur_style == Some(style) {
            buf.push(ch);
        } else {
            if let Some(st) = cur_style.replace(style) {
                spans.push(Span::styled(std::mem::take(&mut buf), st));
            }
            buf.push(ch);
        }
    }
    if let Some(st) = cur_style {
        spans.push(Span::styled(buf, st));
    }
    spans
}

// ---------------------------------------------------------------------------
// overlays
// ---------------------------------------------------------------------------

pub(super) fn draw_search(f: &mut Frame, app: &mut App) {
    let area = centered_rect(f.area(), 66, 14);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    // Glob-aware pinned count: is_pinned honors subtree pins, so the old
    // Topic-only count under-counted — the title said "0 pinned" while
    // the rows showed amber stars.
    let pinned_n = app
        .store
        .topics
        .keys()
        .filter(|n| !(app.hide_internal_topics && crate::app::is_internal_topic(n)))
        .filter(|n| app.is_pinned(n))
        .count();
    let title = if pinned_n == 0 {
        " search — space/tab pin · enter jump · esc close ".to_string()
    } else {
        format!(
            " search — {} pinned · space/tab pin · enter jump · esc close ",
            pinned_n
        )
    };
    let inner_w = area.width.saturating_sub(2) as usize;
    let mut query_spans = vec![plain("/")];
    query_spans.extend(text_input_spans(
        &app.query,
        Style::default().add_modifier(Modifier::BOLD),
        None,
        None,
        inner_w.saturating_sub(1),
    ));
    let mut lines: Vec<Line> = vec![Line::from(query_spans)];
    // Never a silent blank box (the palette shows "no matching commands";
    // search owes the same courtesy).
    if app.search_matches.is_empty() {
        lines.push(Line::from(dim("no matches", th)));
    }
    let visible = (area.height as usize).saturating_sub(2);
    let start = app
        .search_cursor
        .saturating_sub(visible.saturating_sub(2))
        .min(app.search_matches.len().saturating_sub(1));
    // search_matches holds NAMES (not indices): a topic announcing between
    // keystrokes cannot shift the list under the cursor.
    for (i, name) in app
        .search_matches
        .iter()
        .skip(start)
        .take(visible.saturating_sub(1))
        .enumerate()
    {
        let row = start + i;
        let clean_name = sanitize_inline(name);
        let is_pinned = app.is_pinned(name);
        let mark = if is_pinned {
            Span::styled(
                "* ",
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
            )
        } else {
            plain("  ")
        };
        if row == app.search_cursor {
            let mark_rev = if is_pinned {
                let mut m = mark;
                if th.has_custom_selection() {
                    m.style = m.style.bg(th.selection_bg);
                } else {
                    m.style = m.style.add_modifier(Modifier::REVERSED);
                }
                m
            } else {
                Span::styled("  ", th.selection_style())
            };
            lines.push(Line::from(vec![
                rev_themed(" ", th),
                mark_rev,
                rev_themed(format!("{} ", clean_name), th),
            ]));
        } else {
            lines.push(Line::from(vec![plain(" "), mark, plain(clean_name)]));
        }
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Inline edit prompt pinned to the bottom of the screen:
/// `Set limelight-front/tv: [ 1.0000_ ]` over a dim `type · current:` row.
pub(super) fn draw_edit(f: &mut Frame, app: &mut App) {
    let root = f.area();
    let w = root.width.min(90);
    // 5 rows: 2 borders + input line + type/current line + error line. The
    // parse error gets its OWN row so a long topic path can never push it
    // off-screen (the error is the point of the screen); showing the type
    // and current value lets the operator compose the new value without
    // memorizing either.
    let h = 5u16.min(root.height);
    let rect = Rect {
        x: 0,
        y: root.height.saturating_sub(h),
        width: w,
        height: h,
    };
    app.layout.overlay_rect = Some(rect);
    let th = &app.theme;
    f.render_widget(Clear, rect);
    f.buffer_mut().set_style(rect, th.surface_style());

    let inner_w = w.saturating_sub(2) as usize;
    let topic = app.edit_topic.clone().unwrap_or_default();
    let clean_topic = sanitize_inline(&topic);
    let cursor_extra = if app.edit_input.select_all {
        usize::from(app.edit_input.is_empty())
    } else {
        usize::from(app.edit_input.split_at_cursor().1.is_none())
    };
    let natural_input_w = app.edit_input.as_str().chars().count() + cursor_extra;
    let topic_len = clean_topic.chars().count();
    let hint = "enter=publish  esc=cancel";
    let hint_with_gap = "   enter=publish  esc=cancel";
    // "Set " (4) + ":  [ " (5) + " ]" (2) = 11 fixed chars around topic + input.
    let hint_on_line1 = 11 + topic_len + natural_input_w + hint_with_gap.chars().count() <= inner_w;
    let (topic_disp, input_max_w) = if hint_on_line1 {
        (clean_topic.into_owned(), natural_input_w)
    } else {
        let min_topic = topic_len.min(20);
        let max_topic_for_input = inner_w.saturating_sub(11 + natural_input_w);
        let topic_budget = if natural_input_w <= inner_w.saturating_sub(11 + topic_len) {
            topic_len
        } else {
            max_topic_for_input
                .max(min_topic)
                .min(inner_w.saturating_sub(12))
                .min(topic_len)
        };
        let td = ellipsize_left(&clean_topic, topic_budget);
        let imw = inner_w.saturating_sub(11 + td.chars().count());
        (td, imw)
    };
    let input_spans = text_input_spans(
        &app.edit_input,
        Style::default().add_modifier(Modifier::BOLD),
        None,
        None,
        input_max_w,
    );

    let mut line1 = vec![bold("Set "), plain(topic_disp), plain(":  [ ")];
    line1.extend(input_spans);
    line1.push(plain(" ]"));
    if hint_on_line1 {
        line1.push(dim(hint_with_gap, th));
    }
    let mut lines = vec![Line::from(line1)];

    let target_td = crate::app::lookup_store_topic(&app.store, &topic).map(|(_, t)| t);
    let source_td = app
        .edit_source_topic
        .as_deref()
        .and_then(|s| crate::app::lookup_store_topic(&app.store, s))
        .map(|(_, t)| t);
    let type_label = app
        .edit_type_hint
        .map(|ty| ty.as_str())
        .or_else(|| target_td.map(|t| t.data_type.as_str()))
        .or_else(|| source_td.map(|t| t.data_type.as_str()));
    let fmt_val = |td: &riont_store::store::TopicData| {
        sanitize_inline(
            &td.current
                .as_ref()
                .map(|v| v.format_bounded(inner_w))
                .unwrap_or(std::borrow::Cow::Borrowed("-")),
        )
        .into_owned()
    };
    let meta = match (type_label, source_td, target_td) {
        (Some(ty), Some(src), Some(dst))
            if app
                .edit_source_topic
                .as_deref()
                .map(|s| s.strip_prefix('/').unwrap_or(s))
                != Some(topic.strip_prefix('/').unwrap_or(&topic)) =>
        {
            if src.current.is_some() && dst.current.is_some() && src.current != dst.current {
                format!("{ty} · active: {} · tune: {}", fmt_val(src), fmt_val(dst))
            } else if dst.current.is_some() {
                format!("{ty} · current: {}", fmt_val(dst))
            } else {
                format!("{ty} · current: {}", fmt_val(src))
            }
        }
        (Some(ty), Some(src), None) => format!("{ty} · current: {}", fmt_val(src)),
        (Some(ty), _, Some(dst)) => format!("{ty} · current: {}", fmt_val(dst)),
        (Some(ty), None, None) => format!("{ty} · current: -"),
        (None, _, _) => String::new(),
    };
    if !meta.is_empty() {
        if !hint_on_line1 && app.edit_error.is_some() {
            let meta_budget = inner_w.saturating_sub(hint_with_gap.chars().count());
            if inner_w <= hint.chars().count() {
                lines.push(Line::from(dim(ellipsize_right(hint, inner_w), th)));
            } else {
                lines.push(Line::from(vec![
                    dim(ellipsize_right(&meta, meta_budget), th),
                    dim(hint_with_gap, th),
                ]));
            }
        } else {
            lines.push(Line::from(dim(ellipsize_right(&meta, inner_w), th)));
        }
    } else if !hint_on_line1 && app.edit_error.is_some() {
        lines.push(Line::from(dim(ellipsize_right(hint, inner_w), th)));
    }

    if let Some(e) = &app.edit_error {
        lines.push(Line::from(err(
            ellipsize_right(&sanitize_inline(e), inner_w),
            th,
        )));
    } else if !hint_on_line1 {
        lines.push(Line::from(dim(ellipsize_right(hint, inner_w), th)));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(Span::styled(" set value ", Style::default().fg(th.amber)));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Connection Picker: select and connect only. Saved targets (most recently
/// used first) plus a free-text input; selection is arrow-based because
/// digits are ordinary input (addresses start with digits). Zero
/// management options — that belongs to the Settings commands.
pub(super) fn draw_connect(f: &mut Frame, app: &mut App) {
    let targets = app.config.picker_targets();
    let h = (targets.len() as u16 + 6)
        .min(f.area().height.saturating_sub(4))
        .max(6);
    let area = centered_rect(f.area(), 60, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let list_h = area.height.saturating_sub(4) as usize;
    let cursor = app.connect_cursor.min(targets.len().saturating_sub(1));
    let scroll_ind = if targets.len() > list_h {
        format!(" ({}/{})", cursor + 1, targets.len())
    } else {
        String::new()
    };
    let title = format!(" [CONNECT TARGET]{} ", scroll_ind);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(Span::styled(
            title,
            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
    let input_area = chunks[0];
    let list_area = chunks[1];
    let footer_area = chunks[2];

    if input_area.height > 0 {
        let inner_w = input_area.width as usize;
        let mut input_spans = vec![dim("connect to: ", th)];
        input_spans.extend(text_input_spans(
            &app.connect_input,
            Style::default().add_modifier(Modifier::BOLD),
            None,
            None,
            inner_w.saturating_sub(12),
        ));
        f.render_widget(Paragraph::new(Line::from(input_spans)), input_area);
    }

    if list_area.height > 0 {
        let inner_w = list_area.width as usize;
        let max_name = targets
            .iter()
            .map(|t| sanitize_inline(&t.name).chars().count())
            .max()
            .unwrap_or(14);
        let name_w = max_name.clamp(14, 18);
        let visible = list_area.height as usize;
        let start = if targets.len() <= visible {
            0
        } else {
            cursor
                .saturating_sub(visible.saturating_sub(1))
                .min(targets.len().saturating_sub(visible))
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (i, t) in targets.iter().enumerate().skip(start).take(visible) {
            // No [n] index prefixes: digits are ordinary input (addresses
            // start with digits), so [n] would advertise a shortcut that
            // must not exist.
            let marker = if i == cursor && app.connect_input.is_empty() {
                bold("> ")
            } else {
                plain("  ")
            };
            let name = sanitize_inline(&t.name);
            let name_disp = format!("{:<width$}", ellipsize_right(&name, name_w), width = name_w);
            let ip_budget = inner_w.saturating_sub(2 + name_w + 1);
            let ip_disp = ellipsize_right(&sanitize_inline(&t.ip), ip_budget);
            lines.push(Line::from(vec![
                marker,
                plain(format!("{name_disp} ")),
                dim(ip_disp, th),
            ]));
        }
        f.render_widget(Paragraph::new(lines), list_area);
    }

    if footer_area.height > 0 {
        let footer = ellipsize_right(
            "[Enter] Connect   [Arrows] Select   [Esc]",
            footer_area.width as usize,
        );
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

/// Focused single-input prompt (Add Robot Target / Save or Rename Preset / Set External Editor).
pub(super) fn draw_prompt(f: &mut Frame, app: &mut App) {
    match app.prompt_kind {
        crate::app::PromptKind::AddTarget => {
            let area = centered_rect(f.area(), 60, 6);
            app.layout.overlay_rect = Some(area);
            let th = &app.theme;
            f.render_widget(Clear, area);
            f.buffer_mut().set_style(area, th.surface_style());
            let inner_w = area.width.saturating_sub(2) as usize;
            let mut input_spans = vec![plain("[ ")];
            input_spans.extend(text_input_spans(
                &app.prompt_input,
                Style::default().add_modifier(Modifier::BOLD),
                None,
                None,
                inner_w.saturating_sub(4),
            ));
            input_spans.push(plain(" ]"));
            let err_line = if let Some(e) = &app.prompt_error {
                Line::from(err(sanitize_inline(e).into_owned(), th))
            } else {
                Line::from("")
            };
            let lines = vec![
                Line::from(dim(
                    "Target (e.g. \"robot.local\", \"Bot 10.99.86.2\", \"118\"):",
                    th,
                )),
                Line::from(input_spans),
                err_line,
                Line::from(dim("enter=save  esc=cancel", th)),
            ];
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(th.border_grey))
                .style(th.surface_style())
                .title(Span::styled(
                    " [ADD ROBOT TARGET] ",
                    Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                ));
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(Paragraph::new(lines), inner);
        }
        crate::app::PromptKind::SavePreset { slot }
        | crate::app::PromptKind::RenamePreset { slot } => {
            let is_rename = matches!(app.prompt_kind, crate::app::PromptKind::RenamePreset { .. });
            let area = centered_rect(f.area(), 66, 7);
            app.layout.overlay_rect = Some(area);
            let max_len = app.preset_name_max_len();
            let th = &app.theme;
            f.render_widget(Clear, area);
            f.buffer_mut().set_style(area, th.surface_style());

            let title = if is_rename {
                format!(" [RENAME PRESET — SLOT {}] ", slot + 1)
            } else {
                format!(" [SAVE PRESET — SLOT {}] ", slot + 1)
            };

            let mut lines: Vec<Line> = Vec::new();
            if is_rename {
                lines.push(Line::from(dim(
                    format!("Renaming preset slot {}", slot + 1),
                    th,
                )));
            } else if let Some(existing) = &app.preset_slots()[slot] {
                let prev = if existing.name.is_empty() {
                    "(unnamed)".to_string()
                } else {
                    sanitize_inline(&existing.name).into_owned()
                };
                lines.push(Line::from(Span::styled(
                    format!(
                        "! Overwrites slot {}: {} ({} topics)",
                        slot + 1,
                        prev,
                        existing.topics.len()
                    ),
                    Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                )));
            } else {
                lines.push(Line::from(dim(
                    format!("Saving {} topics to slot {}", app.watchlist.len(), slot + 1),
                    th,
                )));
            }

            let char_len = app.prompt_input.as_str().chars().count();
            let counter = format!(" {}/{}", char_len, max_len);
            let inner_w = area.width.saturating_sub(2) as usize;
            let input_max_w = inner_w.saturating_sub(19 + 2 + counter.chars().count());
            let mut input_spans = vec![dim("Name (optional): ", th), plain("[ ")];
            input_spans.extend(text_input_spans(
                &app.prompt_input,
                Style::default().add_modifier(Modifier::BOLD),
                Some(Style::default().fg(th.err).add_modifier(Modifier::BOLD)),
                Some(max_len),
                input_max_w,
            ));
            input_spans.push(plain(" ]"));
            if char_len > max_len {
                input_spans.push(err(counter, th));
            } else {
                input_spans.push(dim(counter, th));
            }
            lines.push(Line::from(input_spans));

            if char_len > max_len {
                lines.push(Line::from(err(
                    format!(
                        "Name is too long ({}/{} chars max for this screen)",
                        char_len, max_len
                    ),
                    th,
                )));
            } else if let Some(e) = &app.prompt_error {
                lines.push(Line::from(err(sanitize_inline(e).into_owned(), th)));
            } else {
                lines.push(Line::from(""));
            }

            let footer = if is_rename {
                "enter=rename (blank clears name)  esc=cancel"
            } else {
                "enter=save (blank for unnamed)  esc=cancel"
            };
            lines.push(Line::from(dim(footer, th)));

            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(th.border_grey))
                .style(th.surface_style())
                .title(Span::styled(
                    title,
                    Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                ));
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(Paragraph::new(lines), inner);
        }
        crate::app::PromptKind::SetEditor => {
            let area = centered_rect(f.area(), 66, 7);
            app.layout.overlay_rect = Some(area);
            let th = &app.theme;
            f.render_widget(Clear, area);
            f.buffer_mut().set_style(area, th.surface_style());
            let inner_w = area.width.saturating_sub(2) as usize;
            let mut input_spans = vec![plain("[ ")];
            input_spans.extend(text_input_spans(
                &app.prompt_input,
                Style::default().add_modifier(Modifier::BOLD),
                None,
                None,
                inner_w.saturating_sub(4),
            ));
            input_spans.push(plain(" ]"));
            let err_line = if let Some(e) = &app.prompt_error {
                Line::from(err(ellipsize_right(&sanitize_inline(e), inner_w), th))
            } else {
                Line::from("")
            };
            let lines = vec![
                Line::from(dim(
                    ellipsize_right(
                        "Path or command (blank = system default $VISUAL/$EDITOR):",
                        inner_w,
                    ),
                    th,
                )),
                Line::from(input_spans),
                err_line,
                Line::from(dim(ellipsize_right("enter=save  esc=cancel", inner_w), th)),
            ];
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(th.border_grey))
                .style(th.surface_style())
                .title(Span::styled(
                    " [SET EXTERNAL EDITOR] ",
                    Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                ));
            let inner = block.inner(area);
            f.render_widget(block, area);
            f.render_widget(Paragraph::new(lines), inner);
        }
    }
}

pub(super) fn draw_confirm_clear_preset(f: &mut Frame, app: &mut App) {
    let Some(slot) = app.clear_preset_slot else {
        return;
    };
    let area = centered_rect(f.area(), 58, 5);
    app.layout.overlay_rect = Some(area);
    let summary = match &app.preset_slots()[slot] {
        Some(ps) => {
            let label = if ps.name.is_empty() {
                "(unnamed)".to_string()
            } else {
                sanitize_inline(&ps.name).into_owned()
            };
            format!(
                "Clear slot {}: {} ({} topics)?",
                slot + 1,
                label,
                ps.topics.len()
            )
        }
        None => format!("Clear preset slot {}?", slot + 1),
    };
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let lines = vec![
        Line::from(Span::styled(
            summary,
            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(dim("y/enter=clear  esc/n=cancel", th)),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(Span::styled(
            " [CLEAR PRESET] ",
            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Warning confirmation modal shown before suspending RIONT into an external editor.
pub(super) fn draw_confirm_open_editor(f: &mut Frame, app: &mut App) {
    let root = f.area();
    let w = root.width.saturating_sub(4).clamp(52, 74).min(root.width);
    let h = 10u16.min(root.height);
    let area = centered_rect(root, w, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.warn).add_modifier(Modifier::BOLD))
        .style(th.surface_style())
        .title(Span::styled(
            " [WARNING — LEAVING RIONT] ",
            Style::default().fg(th.warn).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    let body_area = chunks[0];
    let footer_area = chunks[1];
    let inner_w = body_area.width as usize;

    if body_area.height > 0 {
        let mut lines: Vec<Line<'static>> = Vec::new();
        for wrapped in wrap_words(
            "Opening the external editor will suspend RIONT and take you out of the app until the editor closes.",
            inner_w,
        ) {
            lines.push(Line::from(bold(wrapped)));
        }
        if body_area.height >= 6 {
            lines.push(Line::from(""));
        }

        let editor_line = match &app.pending_editor {
            Some((cmd, source)) => {
                let prefix = "Editor: ";
                let clean_cmd = sanitize_inline(cmd);
                let suffix = format!(" ({})", source.label());
                let fixed_w = prefix.chars().count() + suffix.chars().count();
                if inner_w < fixed_w + 4 {
                    Line::from(dim(
                        ellipsize_right(&format!("{prefix}{clean_cmd}{suffix}"), inner_w),
                        th,
                    ))
                } else {
                    let cmd_disp = ellipsize_right(&clean_cmd, inner_w - fixed_w);
                    Line::from(vec![dim(prefix, th), bold(cmd_disp), dim(suffix, th)])
                }
            }
            None => Line::from(vec![dim("Editor: ", th), dim("(none)", th)]),
        };
        lines.push(editor_line);

        let file_prefix = "File:   ";
        let path_raw = crate::config::Config::path().display().to_string();
        let path_str = sanitize_inline(&path_raw);
        let file_disp = ellipsize_left(
            &path_str,
            inner_w.saturating_sub(file_prefix.chars().count()),
        );
        lines.push(Line::from(vec![dim(file_prefix, th), plain(file_disp)]));

        f.render_widget(Paragraph::new(lines), body_area);
    }

    if footer_area.height > 0 {
        let footer_text = if footer_area.width < 50 {
            "y=open  e=editor  n/esc=cancel"
        } else {
            "y/enter=open editor  e=change editor  n/esc=cancel"
        };
        let footer = ellipsize_right(footer_text, footer_area.width as usize);
        f.render_widget(Paragraph::new(Line::from(dim(footer, th))), footer_area);
    }
}

pub(super) fn draw_pick_target(f: &mut Frame, app: &mut App) {
    let targets = app.config.saved_targets.clone();
    let h = (targets.len() as u16 + 4)
        .min(f.area().height.saturating_sub(4))
        .max(5);
    let area = centered_rect(f.area(), 60, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let list_h = area.height.saturating_sub(4) as usize;
    let cursor = app.picker_cursor.min(targets.len().saturating_sub(1));
    let scroll_ind = if targets.len() > list_h {
        format!(" ({}/{})", cursor + 1, targets.len())
    } else {
        String::new()
    };
    let title = format!(" [REMOVE ROBOT TARGET]{} ", scroll_ind);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
    let header_area = chunks[0];
    let list_area = chunks[1];
    let footer_area = chunks[2];

    if header_area.height > 0 {
        f.render_widget(
            Paragraph::new(Line::from(dim("select a target to remove", th))),
            header_area,
        );
    }

    if list_area.height > 0 {
        let inner_w = list_area.width as usize;
        let max_name = targets
            .iter()
            .map(|t| sanitize_inline(&t.name).chars().count())
            .max()
            .unwrap_or(14);
        let name_w = max_name.clamp(14, 18);
        let visible = list_area.height as usize;
        let start = if targets.len() <= visible {
            0
        } else {
            cursor
                .saturating_sub(visible.saturating_sub(1))
                .min(targets.len().saturating_sub(visible))
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (i, t) in targets.iter().enumerate().skip(start).take(visible) {
            let clean_name = sanitize_inline(&t.name);
            let name_disp = format!(
                "{:<width$}",
                ellipsize_right(&clean_name, name_w),
                width = name_w
            );
            let ip_budget = inner_w.saturating_sub(2 + name_w + 1);
            let ip_disp = ellipsize_right(&sanitize_inline(&t.ip), ip_budget);
            if i == cursor {
                lines.push(Line::from(vec![
                    bold("> "),
                    plain(format!("{name_disp} ")),
                    dim(ip_disp, th),
                ]));
            } else {
                lines.push(Line::from(vec![
                    plain("  "),
                    dim(format!("{name_disp} "), th),
                    dim(ip_disp, th),
                ]));
            }
        }
        f.render_widget(Paragraph::new(lines), list_area);
    }

    if footer_area.height > 0 {
        let footer = ellipsize_right(
            "[Enter] Remove   [j/k] Select   [g/G] Jump   [Esc]",
            footer_area.width as usize,
        );
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

pub(super) fn draw_pick_preset(f: &mut Frame, app: &mut App) {
    let presets = app.occupied_preset_slots();
    let h = (presets.len() as u16 + 4)
        .min(f.area().height.saturating_sub(4))
        .max(5);
    let area = centered_rect(f.area(), 60, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let mut lines = Vec::new();
    for (row, (slot_idx, ps)) in presets.iter().enumerate() {
        let marker = if row == app.picker_cursor {
            bold("> ")
        } else {
            plain("  ")
        };
        let label = if ps.name.is_empty() {
            "(unnamed)".to_string()
        } else {
            sanitize_inline(&ps.name).into_owned()
        };
        lines.push(Line::from(vec![
            marker,
            plain(format!("[{}] ", slot_idx + 1)),
            plain(format!("{:<14} ", label)),
            dim(format!("{} topics", ps.topics.len()), th),
        ]));
    }
    lines.push(Line::from(dim(
        "[Enter] Load   [1-9] Quick Load   [Esc]",
        th,
    )));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(" [LOAD PRESET] ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Scrollable picker modal for WPILib `SendableChooser` topics.
pub(super) fn draw_pick_option(f: &mut Frame, app: &mut App) {
    let root = f.area();
    let dir = app.chooser_dir.as_deref().unwrap_or("");
    let opts = &app.chooser_options;
    let h = (opts.len().min(u16::MAX as usize) as u16)
        .saturating_add(4)
        .max(6)
        .min(root.height.saturating_sub(2));
    let area = centered_rect(root, 56, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let list_h = area.height.saturating_sub(3) as usize;
    let scroll_ind = if opts.len() > list_h {
        format!(
            " ({}/{})",
            app.chooser_cursor.min(opts.len().saturating_sub(1)) + 1,
            opts.len()
        )
    } else {
        String::new()
    };
    let title_dir = ellipsize_left(
        &sanitize_inline(dir),
        area.width.saturating_sub(22 + scroll_ind.len() as u16) as usize,
    );
    let title = format!(" [SELECT OPTION — {}]{} ", title_dir, scroll_ind);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(Span::styled(
            title,
            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    let list_area = chunks[0];
    let footer_area = chunks[1];

    if list_area.height > 0 {
        let visible = list_area.height as usize;
        let inner_w = list_area.width as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        if opts.is_empty() {
            lines.push(Line::from(dim("(no options)", th)));
        } else {
            let cursor = app.chooser_cursor.min(opts.len().saturating_sub(1));
            let start = if opts.len() <= visible {
                0
            } else {
                cursor
                    .saturating_sub(visible.saturating_sub(1))
                    .min(opts.len().saturating_sub(visible))
            };
            for (i, opt) in opts.iter().enumerate().skip(start).take(visible) {
                let is_active = app.chooser_active.as_deref() == Some(opt.as_str());
                let is_pending = !is_active && app.chooser_pending.as_deref() == Some(opt.as_str());
                let marker = if is_active { "* " } else { "  " };
                let suffix = if is_active {
                    " (active)"
                } else if is_pending {
                    " (pending)"
                } else {
                    ""
                };
                let opt_budget = inner_w.saturating_sub(4 + suffix.len());
                let disp = ellipsize_right(&sanitize_inline(opt), opt_budget);
                if i == cursor {
                    let mut spans = vec![
                        rev_themed("> ", th),
                        Span::styled(
                            marker,
                            if is_active {
                                th.selected_accent_style(th.amber)
                            } else {
                                th.selection_style()
                            },
                        ),
                        rev_themed(disp, th),
                    ];
                    if !suffix.is_empty() {
                        spans.push(rev_themed(suffix, th));
                    }
                    lines.push(Line::from(spans));
                } else {
                    let mut spans = vec![
                        plain("  "),
                        if is_active {
                            Span::styled(
                                marker,
                                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
                            )
                        } else {
                            plain(marker)
                        },
                        plain(disp),
                    ];
                    if is_active {
                        spans.push(dim(suffix, th));
                    } else if is_pending {
                        spans.push(muted(suffix, th));
                    }
                    lines.push(Line::from(spans));
                }
            }
        }
        f.render_widget(Paragraph::new(lines), list_area);
    }

    if footer_area.height > 0 {
        let footer = ellipsize_right(
            "j/k move  [Enter] set  [Esc] cancel",
            footer_area.width as usize,
        );
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

/// Full-value scrollable modal inspector (`i` key).
pub(super) fn draw_value_view(f: &mut Frame, app: &mut App) {
    const VALUE_VIEW_HEX_CAP: usize = 4096;

    let Some(topic) = app.value_view_topic.clone() else {
        return;
    };
    let root = f.area();
    let w = (root.width.saturating_mul(80) / 100)
        .clamp(50, 120)
        .min(root.width);
    let h = (root.height.saturating_mul(80) / 100)
        .clamp(10, 40)
        .min(root.height);
    let area = centered_rect(root, w, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let title_topic = ellipsize_left(
        &sanitize_inline(&topic),
        area.width.saturating_sub(14) as usize,
    );
    let title = format!(" VALUE — {} ", title_topic);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.cyan).add_modifier(Modifier::BOLD))
        .style(th.surface_style())
        .title(Span::styled(
            title,
            Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    let body_area = chunks[0];
    let footer_area = chunks[1];
    let inner_w = body_area.width as usize;

    let now = std::time::Instant::now();
    let mut body_lines: Vec<Line<'static>> = Vec::new();
    if let Some((_, t)) = crate::app::lookup_store_topic(&app.store, &topic) {
        let hz = t
            .hz_at(now)
            .map(|h| format!("{:.1} Hz", h))
            .unwrap_or_else(|| "--".into());
        let age = t
            .age_secs_at(now)
            .map(fmt_delta)
            .unwrap_or_else(|| "--".into());
        body_lines.push(Line::from(vec![
            dim("Type: ", th),
            plain(t.data_type.as_str()),
            dim("  Rate: ", th),
            muted(hz, th),
            dim(format!("  \u{394} {}", age), th),
        ]));
        body_lines.push(Line::from(""));

        match &t.current {
            None => body_lines.push(Line::from(dim("-", th))),
            Some(riont_store::store::NtValue::Json(s)) => {
                let pretty = pretty_print_json(s);
                let clean = sanitize_multiline(&pretty);
                for line in wrap_multiline(&clean, inner_w) {
                    body_lines.push(Line::from(plain(line)));
                }
            }
            Some(riont_store::store::NtValue::Raw(bytes)) => {
                if let Some(type_str) = t.type_str.as_deref().filter(|s| s.starts_with("struct:")) {
                    if t.allows_dynamic_registry_decode() {
                        if let Some(fields) = riont_store::schema::decode_dynamic_struct(
                            type_str,
                            bytes,
                            &app.store.schemas,
                        )
                        .filter(|fields| !fields.is_empty())
                        {
                            body_lines.push(Line::from(dim("Decoded fields:", th)));
                            for (name, val) in fields {
                                let line_text = if name == "\u{2026}" {
                                    format!("  \u{2026} {}", sanitize_multiline(&val))
                                } else {
                                    format!(
                                        "  {} = {}",
                                        sanitize_multiline(&name),
                                        sanitize_multiline(&val)
                                    )
                                };
                                for wrapped in wrap_multiline(&line_text, inner_w) {
                                    body_lines.push(Line::from(plain(wrapped)));
                                }
                            }
                            body_lines.push(Line::from(""));
                        }
                    }
                }
                body_lines.push(Line::from(dim(format!("Raw bytes ({}):", bytes.len()), th)));
                let (rows, remaining) = format_hex_dump(bytes, VALUE_VIEW_HEX_CAP);
                for row in rows {
                    body_lines.push(Line::from(dim(row, th)));
                }
                if remaining > 0 {
                    body_lines.push(Line::from(dim(format!("… +{} more bytes", remaining), th)));
                }
            }
            Some(val) => {
                let full = val.format_full();
                let clean = sanitize_multiline(&full);
                for line in wrap_multiline(&clean, inner_w) {
                    body_lines.push(Line::from(plain(line)));
                }
            }
        }
    } else {
        body_lines.push(Line::from(dim("(topic no longer present)", th)));
    }

    let max_scroll = body_lines
        .len()
        .saturating_sub(body_area.height as usize)
        .min(u16::MAX as usize);
    app.value_view_max_scroll = Some(max_scroll);
    app.value_view_scroll = app.value_view_scroll.min(max_scroll);
    let scroll = app.value_view_scroll;

    if body_area.height > 0 {
        f.render_widget(
            Paragraph::new(body_lines).scroll((scroll as u16, 0)),
            body_area,
        );
    }
    if footer_area.height > 0 {
        let base_footer = "j/k scroll  y copy  i/Esc close";
        let footer_text = if max_scroll > 0 {
            let pos = format!("  [{}/{}]", scroll + 1, max_scroll + 1);
            if base_footer.len() + pos.len() <= footer_area.width as usize {
                format!("{base_footer}{pos}")
            } else {
                base_footer.to_string()
            }
        } else {
            base_footer.to_string()
        };
        let footer = ellipsize_right(&footer_text, footer_area.width as usize);
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

fn pretty_print_json(s: &str) -> String {
    serde_json::from_str::<serde_json::Value>(s)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| s.to_string())
}

fn wrap_multiline(text: &str, max_w: usize) -> Vec<String> {
    if max_w == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for para in text.split('\n') {
        if para.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut chars = para.chars().peekable();
        while chars.peek().is_some() {
            let chunk: String = chars.by_ref().take(max_w).collect();
            out.push(chunk);
        }
    }
    out
}

fn wrap_words(text: &str, max_w: usize) -> Vec<String> {
    if max_w == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if !cur.is_empty() && cur_len + 1 + word_len <= max_w {
            cur.push(' ');
            cur.push_str(word);
            cur_len += 1 + word_len;
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        let mut chars = word.chars().peekable();
        while chars.peek().is_some() {
            let chunk: String = chars.by_ref().take(max_w).collect();
            let clen = chunk.chars().count();
            if chars.peek().is_some() {
                out.push(chunk);
            } else {
                cur = chunk;
                cur_len = clen;
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Read-only configuration summary (Settings: View Settings).
pub(super) fn draw_settings_view(f: &mut Frame, app: &mut App) {
    let root = f.area();
    let w = root.width.saturating_sub(4).clamp(50, 96);
    let inner_w = w.min(root.width).saturating_sub(2) as usize;

    let body_lines: Vec<Line<'static>> = {
        let th = &app.theme;
        let cfg = &app.config;
        let path_str =
            sanitize_inline(&crate::config::Config::path().display().to_string()).into_owned();

        let (state_label, state_color) = if app.connected {
            ("CONNECTED", th.ok)
        } else {
            ("DISCONNECTED", th.err)
        };
        let mut link_spans = vec![
            dim("link:   ", th),
            Span::styled(
                state_label,
                Style::default()
                    .fg(state_color)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if let Some((cat, detail, when)) = &app.last_link_diagnostic {
            let cat = sanitize_inline(cat);
            let detail = sanitize_inline(detail);
            let used = 8 + state_label.chars().count() + 2;
            let budget = inner_w.saturating_sub(used);
            if budget > 0 {
                let age = fmt_delta(when.elapsed().as_secs_f64());
                let suffix = format!(" ({} ago)", age);
                let suffix_w = suffix.chars().count();
                let diag = if budget < suffix_w {
                    if detail.is_empty() {
                        ellipsize_right(&format!("{}{}", cat, suffix), budget)
                    } else {
                        ellipsize_right(&format!("{}: {}{}", cat, detail, suffix), budget)
                    }
                } else if detail.is_empty() {
                    let cat_budget = budget - suffix_w;
                    format!("{}{}", ellipsize_right(&cat, cat_budget), suffix)
                } else {
                    let prefix = format!("{}: ", cat);
                    let prefix_w = prefix.chars().count();
                    if let Some(detail_budget) = budget.checked_sub(prefix_w + suffix_w) {
                        if detail_budget == 0 {
                            format!("{}{}", cat, suffix)
                        } else {
                            format!(
                                "{}{}{}",
                                prefix,
                                ellipsize_right(&detail, detail_budget),
                                suffix
                            )
                        }
                    } else {
                        let cat_budget = budget - suffix_w;
                        format!("{}{}", ellipsize_right(&cat, cat_budget), suffix)
                    }
                };
                link_spans.push(plain("  "));
                link_spans.push(dim(diag, th));
            }
        }

        let (tree_w, tree_h) = app.clamped_tree_splits();
        let mouse_label = if cfg.ui.mouse { "on" } else { "off" };
        let raw_theme = sanitize_inline(cfg.ui.theme.trim());
        let theme_disp = if raw_theme.is_empty() || raw_theme.eq_ignore_ascii_case(th.name) {
            th.name.to_string()
        } else {
            format!("{} (from '{}')", th.name, raw_theme)
        };
        let ignored = cfg.ui.colors.len().saturating_sub(th.overrides_applied);
        let overrides_disp = if ignored > 0 {
            format!("{} ({} ignored)", th.overrides_applied, ignored)
        } else {
            format!("{}", th.overrides_applied)
        };
        let ui_summary = format!(
            "theme={}  split={}% / {}%  mouse={}  overrides={}",
            theme_disp, tree_w, tree_h, mouse_label, overrides_disp
        );

        let mut lines = vec![
            Line::from(vec![
                dim("config: ", th),
                plain(ellipsize_left(&path_str, inner_w.saturating_sub(8))),
            ]),
            Line::from(link_spans),
        ];
        let wpilib_gen = app.effective_generation();
        if app.connected && wpilib_gen != riont_store::store::WpilibGeneration::Unknown {
            let platform = match wpilib_gen {
                riont_store::store::WpilibGeneration::Wpilib2027 => "Systemcore",
                riont_store::store::WpilibGeneration::Wpilib2026 => "roboRIO",
                riont_store::store::WpilibGeneration::Unknown => unreachable!(),
            };
            let wpilib_part = match app.store.wpilib_version() {
                Some(ver) => format!("WPILib {}", sanitize_inline(ver)),
                None => match wpilib_gen {
                    riont_store::store::WpilibGeneration::Wpilib2027 => "WPILib 2027".to_string(),
                    riont_store::store::WpilibGeneration::Wpilib2026 => "WPILib 2026".to_string(),
                    riont_store::store::WpilibGeneration::Unknown => unreachable!(),
                },
            };
            let proto = if app.server_info.contains("NT4.1") {
                Some("NT4.1")
            } else if app.server_info.contains("NT4.0") {
                Some("NT4.0")
            } else if app.server_info.contains("NT4") {
                Some("NT4")
            } else {
                None
            };
            let detail = match proto {
                Some(p) => format!("{platform} ({wpilib_part} · {p})"),
                None => format!("{platform} ({wpilib_part})"),
            };
            lines.push(Line::from(vec![
                dim("robot:  ", th),
                plain(ellipsize_right(&detail, inner_w.saturating_sub(8))),
            ]));
        }
        lines.push(Line::from(vec![
            dim("ui:     ", th),
            plain(ellipsize_right(&ui_summary, inner_w.saturating_sub(8))),
        ]));
        lines.push(Line::from(""));

        let targets_hdr = format!("targets ({})", cfg.saved_targets.len());
        let last_text = cfg
            .last_target
            .as_ref()
            .map(|t| format!("  last: {}", sanitize_inline(t)))
            .unwrap_or_default();
        let last_budget = inner_w.saturating_sub(targets_hdr.chars().count());
        lines.push(Line::from(vec![
            bold(targets_hdr),
            dim(ellipsize_right(&last_text, last_budget), th),
        ]));
        for t in &cfg.saved_targets {
            let clean_name = sanitize_inline(&t.name);
            let clean_ip = sanitize_inline(&t.ip);
            let name_budget = inner_w.saturating_sub(4);
            let name_disp = ellipsize_right(&clean_name, name_budget);
            let ip_budget = inner_w.saturating_sub(2 + name_disp.chars().count());
            let mut spans = vec![plain("  "), plain(name_disp)];
            if ip_budget > 2 {
                spans.push(dim(
                    format!("  {}", ellipsize_right(&clean_ip, ip_budget - 2)),
                    th,
                ));
            }
            lines.push(Line::from(spans));
        }

        let slots = cfg.occupied_slots();
        let slot_summary = slots
            .iter()
            .map(|(idx, ps)| {
                if ps.name.is_empty() {
                    format!("[{}]", idx + 1)
                } else {
                    format!("[{}:{}]", idx + 1, sanitize_inline(&ps.name))
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        let presets_hdr = format!("presets ({})", slots.len());
        let presets_budget = inner_w.saturating_sub(presets_hdr.chars().count() + 2);
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            bold(presets_hdr),
            dim(": ", th),
            dim(ellipsize_right(&slot_summary, presets_budget), th),
        ]));

        let (ssh_user, user_adapted, restart_cmd, cmd_adapted) = app.effective_ssh_restart();
        let user_suffix = if user_adapted { " (auto)" } else { "" };
        let cmd_suffix = if cmd_adapted { " (auto)" } else { "" };
        let sys_detail = format!(
            "  ssh_user={}{user_suffix}  restart_cmd={}{cmd_suffix}",
            sanitize_inline(&ssh_user),
            sanitize_inline(&restart_cmd)
        );
        lines.push(Line::from(vec![
            bold("system"),
            dim(ellipsize_right(&sys_detail, inner_w.saturating_sub(6)), th),
        ]));
        let editor_val = match app.resolve_configured_editor() {
            Some((cmd, crate::app::EditorSource::Config)) => sanitize_inline(&cmd).into_owned(),
            Some((cmd, src)) => format!(
                "system default ({}: {})",
                src.label(),
                sanitize_inline(&cmd)
            ),
            None => "none".to_string(),
        };
        let editor_detail = format!("editor={}", editor_val);
        lines.push(Line::from(vec![
            dim("        ", th),
            dim(
                ellipsize_right(&editor_detail, inner_w.saturating_sub(8)),
                th,
            ),
        ]));
        lines.push(Line::from(dim(
            ellipsize_right(
                "press e for Settings Table · or 'Settings: Open Configuration'",
                inner_w,
            ),
            th,
        )));
        lines
    };

    let h = (body_lines.len().min(u16::MAX as usize) as u16)
        .saturating_add(4)
        .min(root.height.saturating_sub(2))
        .max(8);
    let area = centered_rect(root, w, h);
    app.layout.overlay_rect = Some(area);
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, app.theme.surface_style());

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(app.theme.border_grey))
        .style(app.theme.surface_style())
        .title(" SETTINGS ");
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(inner);
    let body_area = chunks[0];
    let footer_area = chunks[1];

    let max_scroll = body_lines.len().saturating_sub(body_area.height as usize);
    app.settings_max_scroll = Some(max_scroll);
    app.settings_scroll = app.settings_scroll.min(max_scroll);
    let scroll = app.settings_scroll;

    if body_area.height > 0 {
        f.render_widget(
            Paragraph::new(body_lines).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
            body_area,
        );
    }
    if footer_area.height > 0 {
        let footer = ellipsize_right("j/k scroll  [Esc] close", footer_area.width as usize);
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, &app.theme))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

pub(super) fn draw_palette(f: &mut Frame, app: &mut App) {
    let matches_len = app.palette_matches.len();
    let h = (matches_len as u16 + 3).clamp(4, 12);
    let area = centered_rect(f.area(), 55, h);
    app.layout.overlay_rect = Some(area);
    let matches = &app.palette_matches;
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let inner_w = area.width.saturating_sub(2) as usize;
    let mut query_spans = vec![plain("> ")];
    query_spans.extend(text_input_spans(
        &app.palette_query,
        Style::default().add_modifier(Modifier::BOLD),
        None,
        None,
        inner_w.saturating_sub(2),
    ));
    let mut lines: Vec<Line> = vec![Line::from(query_spans)];
    let visible = (area.height as usize).saturating_sub(3);
    let start = app
        .palette_cursor
        .saturating_sub(visible.saturating_sub(1))
        .min(matches.len().saturating_sub(1));
    for (i, &ci) in matches.iter().skip(start).take(visible).enumerate() {
        let name = crate::app::COMMANDS[ci].1;
        let row = start + i;
        if row == app.palette_cursor {
            lines.push(Line::from(vec![rev_themed(format!(" > {} ", name), th)]));
        } else {
            lines.push(Line::from(vec![plain("   "), plain(name)]));
        }
    }
    if matches.is_empty() {
        lines.push(Line::from(dim("   no matching commands", th)));
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.border_grey))
        .style(th.surface_style())
        .title(" commands ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Compact live-preview theme picker (`Theme: Select Theme`).
pub(super) fn draw_theme_picker(f: &mut Frame, app: &mut App) {
    let root = f.area();
    if root.width < 3 || root.height < 3 {
        app.layout.overlay_rect = None;
        return;
    }
    let w = root.width.saturating_sub(4).clamp(50, 74).min(root.width);
    let desired_h = (crate::ui::theme::THEME_PRESETS.len() as u16).saturating_add(5);
    let max_h = root.height.saturating_sub(4).max(8).min(root.height);
    let h = desired_h.min(max_h).max(8).min(root.height);
    let area = centered_rect(root, w, h);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, th.surface_style());

    let list_h = area.height.saturating_sub(5) as usize;
    let total_matches = app.theme_matches.len();
    let cursor = app.theme_cursor.min(total_matches.saturating_sub(1));
    let scroll_ind = if list_h > 0 && total_matches > list_h {
        format!(" ({}/{})", cursor + 1, total_matches)
    } else {
        String::new()
    };
    let title = format!(" [THEME]{} ", scroll_ind);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(th.cyan).add_modifier(Modifier::BOLD))
        .style(th.surface_style())
        .title(Span::styled(
            title,
            Style::default().fg(th.cyan).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
    let filter_area = chunks[0];
    let subtitle_area = chunks[1];
    let list_area = chunks[2];
    let footer_area = chunks[3];

    if filter_area.height > 0 {
        let filter_w = filter_area.width.saturating_sub(2) as usize;
        let mut filter_spans = vec![plain("> ")];
        filter_spans.extend(text_input_spans(
            &app.theme_query,
            Style::default().add_modifier(Modifier::BOLD),
            None,
            None,
            filter_w,
        ));
        let hint = "  type to filter";
        if app.theme_query.is_empty() && filter_w > hint.chars().count() {
            filter_spans.push(dim(hint, th));
        }
        f.render_widget(Paragraph::new(Line::from(filter_spans)), filter_area);
    }

    if subtitle_area.height > 0 {
        let subtitle = if th.overrides_applied > 0 {
            format!(
                "live preview — {} color override(s) active",
                th.overrides_applied
            )
        } else {
            "live preview — enter to save".to_string()
        };
        let subtitle = ellipsize_right(&subtitle, subtitle_area.width as usize);
        f.render_widget(Paragraph::new(Line::from(dim(subtitle, th))), subtitle_area);
    }

    if list_area.height > 0 {
        let visible = list_area.height as usize;
        let list_w = list_area.width as usize;
        let saved_raw = app.config.ui.theme.trim();
        let saved_id = if saved_raw.is_empty() {
            "default"
        } else {
            saved_raw
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        if app.theme_matches.is_empty() {
            lines.push(Line::from(dim(
                ellipsize_right("  no matching themes", list_w),
                th,
            )));
        } else {
            let start = if total_matches <= visible {
                0
            } else {
                cursor
                    .saturating_sub(visible.saturating_sub(1))
                    .min(total_matches.saturating_sub(visible))
            };
            for (row_idx, &preset_idx) in app
                .theme_matches
                .iter()
                .enumerate()
                .skip(start)
                .take(visible)
            {
                let preset = &crate::ui::theme::THEME_PRESETS[preset_idx];
                let is_selected = row_idx == cursor;
                let is_saved = preset.id.eq_ignore_ascii_case(saved_id);
                let clean_label = sanitize_inline(preset.label);
                if list_w < 4 {
                    let marker = if is_selected { ">" } else { " " };
                    let text = ellipsize_right(&format!("{}{}", marker, clean_label), list_w);
                    let span = if is_selected {
                        rev_themed(text, th)
                    } else {
                        plain(text)
                    };
                    lines.push(Line::from(vec![span]));
                    continue;
                }
                let preset_theme = crate::ui::theme::Theme::by_id(preset.id)
                    .unwrap_or_else(crate::ui::theme::Theme::default_palette);
                let swatches = preset_theme.swatches();
                let clean_desc = sanitize_inline(preset.description);
                let swatch_block_w = if list_w >= 20 {
                    9
                } else if list_w >= 16 {
                    7
                } else {
                    0
                };
                let avail = list_w.saturating_sub(4 + swatch_block_w);
                let label_col_w = 17.min(avail);
                let label_text = ellipsize_right(&clean_label, label_col_w);
                let label_len = label_text.chars().count();
                let label_pad = " ".repeat(label_col_w.saturating_sub(label_len));
                let desc_area_w = avail.saturating_sub(label_col_w);
                let (desc_text, desc_pad) = if desc_area_w >= 4 {
                    let desc_max = desc_area_w - 1;
                    let d = ellipsize_right(&clean_desc, desc_max);
                    let dlen = d.chars().count();
                    (format!(" {}", d), " ".repeat(desc_max.saturating_sub(dlen)))
                } else {
                    (String::new(), " ".repeat(desc_area_w))
                };

                let mut spans = Vec::new();
                if is_selected {
                    spans.push(rev_themed("> ", th));
                    if is_saved {
                        spans.push(Span::styled("* ", th.selected_accent_style(th.ok)));
                    } else {
                        spans.push(rev_themed("  ", th));
                    }
                    spans.push(Span::styled(
                        format!("{}{}", label_text, label_pad),
                        th.selection_bold_style(),
                    ));
                    spans.push(rev_themed(format!("{}{}", desc_text, desc_pad), th));
                } else {
                    spans.push(plain("  "));
                    if is_saved {
                        spans.push(Span::styled(
                            "* ",
                            Style::default().fg(th.ok).add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(plain("  "));
                    }
                    spans.push(plain(format!("{}{}", label_text, label_pad)));
                    if !desc_text.is_empty() {
                        spans.push(dim(desc_text, th));
                    }
                    if !desc_pad.is_empty() {
                        spans.push(plain(desc_pad));
                    }
                }
                if swatch_block_w > 0 {
                    let pill_bg = Style::default().bg(preset_theme.bg);
                    if swatch_block_w == 9 {
                        spans.push(Span::styled(" ", pill_bg));
                    }
                    for (di, color) in swatches.into_iter().enumerate() {
                        if di > 0 {
                            spans.push(Span::styled(" ", pill_bg));
                        }
                        spans.push(Span::styled(
                            "●",
                            Style::default().fg(color).bg(preset_theme.bg),
                        ));
                    }
                    if swatch_block_w == 9 {
                        spans.push(Span::styled(" ", pill_bg));
                    }
                }
                lines.push(Line::from(spans));
            }
        }
        f.render_widget(Paragraph::new(lines), list_area);
    }

    if footer_area.height > 0 {
        let footer_text = if footer_area.width < 40 {
            "↑/↓ preview  Enter  Esc"
        } else {
            "↑/↓/Tab preview  Enter apply  Esc cancel"
        };
        let footer = ellipsize_right(footer_text, footer_area.width as usize);
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }
}

fn pad_right(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - len))
    }
}

/// Interactive grouped settings table (`,` / `Settings: Open Settings Table`).
pub(super) fn draw_settings_table(f: &mut Frame, app: &mut App) {
    use crate::app::{SettingsRow, SETTINGS_ROWS};

    let root = f.area();
    if root.width < 4 || root.height < 5 {
        app.layout.overlay_rect = None;
        return;
    }

    let w = root.width.saturating_sub(4).clamp(62, 98).min(root.width);
    let h = root.height.saturating_sub(4).clamp(14, 26).min(root.height);
    let area = centered_rect(root, w, h);
    app.layout.overlay_rect = Some(area);
    f.render_widget(Clear, area);
    f.buffer_mut().set_style(area, app.theme.surface_style());

    let mut display_items: Vec<Option<usize>> = Vec::with_capacity(SETTINGS_ROWS.len() + 4);
    let mut prev_section: Option<&'static str> = None;
    let cursor = app
        .settings_table_cursor
        .min(SETTINGS_ROWS.len().saturating_sub(1));
    let mut cursor_display_idx = 0usize;
    for (idx, row) in SETTINGS_ROWS.iter().enumerate() {
        let sec = row.section().label();
        if prev_section != Some(sec) {
            display_items.push(None);
            prev_section = Some(sec);
        }
        if idx == cursor {
            cursor_display_idx = display_items.len();
        }
        display_items.push(Some(idx));
    }

    let has_error = app.settings_table_error.is_some();
    let fixed_rows = 3usize + usize::from(has_error);
    let est_body_h = (area.height.saturating_sub(2) as usize).saturating_sub(fixed_rows);
    let scroll_ind = if est_body_h > 0 && display_items.len() > est_body_h {
        format!(" ({}/{})", cursor + 1, SETTINGS_ROWS.len())
    } else {
        String::new()
    };
    let title_full = format!(" [SETTINGS TABLE]{} ", scroll_ind);
    let title = ellipsize_right(&title_full, area.width.saturating_sub(2) as usize);

    let border_style = Style::default()
        .fg(app.theme.cyan)
        .add_modifier(Modifier::BOLD);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(app.theme.surface_style())
        .title(Span::styled(title, border_style));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let constraints = if has_error {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ]
    } else {
        vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ]
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(inner);
    let header_area = chunks[0];
    let divider_area = chunks[1];
    let body_area = chunks[2];
    let (error_area, footer_area) = if has_error {
        (Some(chunks[3]), chunks[4])
    } else {
        (None, chunks[3])
    };

    let body_h = body_area.height as usize;
    let scroll = if body_h == 0 || display_items.len() <= body_h {
        0
    } else {
        let max_scroll = display_items.len().saturating_sub(body_h);
        let mut s = app.settings_table_scroll.min(max_scroll);
        let wants_header_idx =
            if cursor_display_idx > 0 && display_items[cursor_display_idx - 1].is_none() {
                cursor_display_idx - 1
            } else {
                cursor_display_idx
            };
        if cursor_display_idx >= s + body_h {
            s = cursor_display_idx + 1 - body_h;
        } else if wants_header_idx < s {
            if cursor_display_idx - wants_header_idx < body_h {
                s = wants_header_idx;
            } else {
                s = cursor_display_idx;
            }
        }
        s.min(max_scroll)
    };
    app.settings_table_scroll = scroll;

    let inner_w = inner.width as usize;
    let (setting_w, value_w, control_w) = if inner_w >= 78 {
        let sw = 26usize;
        let cw = 26usize;
        let vw = inner_w.saturating_sub(sw + cw + 4);
        (sw, vw, cw)
    } else {
        let sw = (inner_w / 2).clamp(10, 24).min(inner_w);
        let vw = inner_w.saturating_sub(sw + 2);
        (sw, vw, 0usize)
    };

    let th = &app.theme;
    let hdr_style = Style::default().fg(th.muted).add_modifier(Modifier::BOLD);

    if header_area.height > 0 {
        let mut hdr_spans = vec![
            Span::styled(
                pad_right(&ellipsize_right("  SETTING", setting_w), setting_w),
                hdr_style,
            ),
            plain("  "),
            Span::styled(
                pad_right(&ellipsize_right("VALUE", value_w), value_w),
                hdr_style,
            ),
        ];
        if control_w > 0 {
            hdr_spans.push(plain("  "));
            hdr_spans.push(Span::styled(
                pad_right(&ellipsize_right("CONTROL", control_w), control_w),
                hdr_style,
            ));
        }
        f.render_widget(Paragraph::new(Line::from(hdr_spans)), header_area);
    }

    if divider_area.height > 0 {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner_w),
                Style::default().fg(th.border_grey),
            ))),
            divider_area,
        );
    }

    let mut new_rects: Vec<(usize, Rect)> = Vec::new();
    if body_area.height > 0 {
        let mut lines: Vec<Line<'static>> = Vec::with_capacity(body_h);
        let section_style = Style::default().fg(th.amber).add_modifier(Modifier::BOLD);
        for (y, &item) in display_items.iter().skip(scroll).take(body_h).enumerate() {
            let Some(row_idx) = item else {
                // Find the section label from the immediately following row.
                let sec_label = display_items
                    .get(scroll + y + 1)
                    .and_then(|next| *next)
                    .map(|idx| SETTINGS_ROWS[idx].section().label())
                    .unwrap_or("");
                lines.push(Line::from(Span::styled(
                    ellipsize_right(sec_label, inner_w),
                    section_style,
                )));
                continue;
            };

            let row = SETTINGS_ROWS[row_idx];
            new_rects.push((
                row_idx,
                Rect::new(body_area.x, body_area.y + y as u16, body_area.width, 1),
            ));
            let is_selected = row_idx == cursor;
            let is_editing = is_selected && app.settings_table_editing;

            let label_budget = setting_w.saturating_sub(2);
            let label_col = pad_right(&ellipsize_right(row.label(), label_budget), label_budget);
            let mut spans: Vec<Span<'static>> = Vec::new();
            if is_selected {
                spans.push(Span::styled("> ", th.selection_bold_style()));
                spans.push(Span::styled(label_col, th.selection_bold_style()));
                if is_editing {
                    spans.push(plain("  "));
                } else {
                    spans.push(Span::styled("  ", th.selection_style()));
                }
            } else {
                spans.push(plain("  "));
                spans.push(plain(label_col));
                spans.push(plain("  "));
            }

            if is_editing {
                if value_w >= 4 {
                    let input_spans = text_input_spans(
                        &app.settings_table_input,
                        th.surface_style().add_modifier(Modifier::BOLD),
                        None,
                        None,
                        value_w - 4,
                    );
                    let used_w: usize = input_spans.iter().map(|s| s.content.chars().count()).sum();
                    spans.push(plain("[ "));
                    spans.extend(input_spans);
                    spans.push(plain(" ]"));
                    if 4 + used_w < value_w {
                        spans.push(plain(" ".repeat(value_w - 4 - used_w)));
                    }
                } else {
                    let input_spans = text_input_spans(
                        &app.settings_table_input,
                        th.surface_style().add_modifier(Modifier::BOLD),
                        None,
                        None,
                        value_w,
                    );
                    let used_w: usize = input_spans.iter().map(|s| s.content.chars().count()).sum();
                    spans.extend(input_spans);
                    if used_w < value_w {
                        spans.push(plain(" ".repeat(value_w - used_w)));
                    }
                }
            } else if matches!(row, SettingsRow::Theme) {
                let raw_theme = app.config.ui.theme.trim();
                let resolved_theme = crate::ui::theme::Theme::by_id(raw_theme)
                    .unwrap_or_else(crate::ui::theme::Theme::default_palette);
                let preset_label = crate::ui::theme::THEME_PRESETS
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(resolved_theme.name))
                    .map(|p| p.label)
                    .unwrap_or(resolved_theme.name);
                let swatches = th.swatches();
                let ov_suffix = if th.overrides_applied > 0 {
                    format!(" (+{})", th.overrides_applied)
                } else {
                    String::new()
                };
                let swatch_block_w = if value_w >= 20 {
                    9
                } else if value_w >= 16 {
                    8
                } else {
                    0
                };
                let text_budget = value_w.saturating_sub(swatch_block_w);
                let label_with_ov = if ov_suffix.is_empty() {
                    ellipsize_right(preset_label, text_budget)
                } else {
                    let ov_len = ov_suffix.chars().count();
                    if preset_label.chars().count() + ov_len <= text_budget {
                        format!("{}{}", preset_label, ov_suffix)
                    } else if text_budget > ov_len + 1 {
                        let name_budget = text_budget - ov_len;
                        format!(
                            "{}{}",
                            ellipsize_right(preset_label, name_budget),
                            ov_suffix
                        )
                    } else {
                        ellipsize_right(preset_label, text_budget)
                    }
                };
                let label_padded = pad_right(&label_with_ov, text_budget);
                let label_style = if is_selected {
                    th.selection_bold_style()
                } else {
                    Style::default()
                };
                spans.push(Span::styled(label_padded, label_style));
                if swatch_block_w > 0 {
                    let pill_bg = Style::default().bg(th.bg);
                    if swatch_block_w >= 9 {
                        spans.push(Span::styled(" ", pill_bg));
                    } else {
                        let gap_style = if is_selected {
                            th.selection_style()
                        } else {
                            th.surface_style()
                        };
                        spans.push(Span::styled(" ", gap_style));
                    }
                    for (di, color) in swatches.into_iter().enumerate() {
                        if di > 0 {
                            spans.push(Span::styled(" ", pill_bg));
                        }
                        // Keep swatch dots non-reversed so true palette colors remain visible.
                        spans.push(Span::styled("●", Style::default().fg(color).bg(th.bg)));
                    }
                    if swatch_block_w >= 9 {
                        spans.push(Span::styled(" ", pill_bg));
                    }
                }
            } else {
                let (val_text, base_style, left_truncate) = match row {
                    SettingsRow::Theme => unreachable!("handled above"),
                    SettingsRow::TreeWidthPct => (
                        format!("{}%", app.config.ui.tree_width_pct.clamp(20, 60)),
                        Style::default(),
                        false,
                    ),
                    SettingsRow::TreeHeightPct => (
                        format!("{}%", app.config.ui.tree_height_pct.clamp(30, 85)),
                        Style::default(),
                        false,
                    ),
                    SettingsRow::MouseSupport => {
                        if app.config.ui.mouse {
                            ("on".to_string(), Style::default().fg(th.ok), false)
                        } else {
                            ("off".to_string(), Style::default().fg(th.muted), false)
                        }
                    }
                    SettingsRow::FieldAlliance => {
                        if app.config.field.alliance.eq_ignore_ascii_case("red") {
                            ("red".to_string(), Style::default().fg(th.robot_red), false)
                        } else {
                            (
                                "blue".to_string(),
                                Style::default().fg(th.robot_blue),
                                false,
                            )
                        }
                    }
                    SettingsRow::FieldMap => {
                        let name = sanitize_inline(&app.field_map.name);
                        let text = if app.config.field.walls_file.is_some() {
                            format!("{} (custom)", name)
                        } else {
                            name.into_owned()
                        };
                        (text, Style::default(), false)
                    }
                    SettingsRow::RobotLengthM => (
                        format!("{:.2} m", app.config.field.robot_length_m),
                        Style::default(),
                        false,
                    ),
                    SettingsRow::RobotWidthM => (
                        format!("{:.2} m", app.config.field.robot_width_m),
                        Style::default(),
                        false,
                    ),
                    SettingsRow::PoseTrail => {
                        if app.show_pose_trail {
                            ("on".to_string(), Style::default().fg(th.ok), false)
                        } else {
                            ("off".to_string(), Style::default().fg(th.muted), false)
                        }
                    }
                    SettingsRow::HideInternalTopics => {
                        if app.hide_internal_topics {
                            ("on".to_string(), Style::default().fg(th.ok), false)
                        } else {
                            ("off".to_string(), Style::default().fg(th.muted), false)
                        }
                    }
                    SettingsRow::ExternalEditor => match app.resolve_configured_editor() {
                        Some((cmd, crate::app::EditorSource::Config)) => {
                            (sanitize_inline(&cmd).into_owned(), Style::default(), false)
                        }
                        Some((cmd, src)) => (
                            format!("default ({}: {})", src.label(), sanitize_inline(&cmd)),
                            Style::default(),
                            false,
                        ),
                        None => ("none".to_string(), Style::default().fg(th.muted), false),
                    },
                    SettingsRow::SshUser => {
                        let (user, user_adapted, _, _) = app.effective_ssh_restart();
                        let text = if user_adapted {
                            format!("{} (auto)", sanitize_inline(&user))
                        } else {
                            sanitize_inline(&user).into_owned()
                        };
                        (text, Style::default(), false)
                    }
                    SettingsRow::RestartCmd => {
                        let (_, _, cmd, cmd_adapted) = app.effective_ssh_restart();
                        let text = if cmd_adapted {
                            format!("{} (auto)", sanitize_inline(&cmd))
                        } else {
                            sanitize_inline(&cmd).into_owned()
                        };
                        (text, Style::default(), false)
                    }
                    SettingsRow::OpenConfigFile => {
                        let path_raw = crate::config::Config::path().display().to_string();
                        (
                            sanitize_inline(&path_raw).into_owned(),
                            Style::default(),
                            true,
                        )
                    }
                };
                let truncated = if left_truncate {
                    ellipsize_left(&val_text, value_w)
                } else {
                    ellipsize_right(&val_text, value_w)
                };
                let val_style = if is_selected {
                    th.selection_style().patch(base_style)
                } else {
                    base_style
                };
                spans.push(Span::styled(pad_right(&truncated, value_w), val_style));
            }

            if control_w > 0 {
                let ctrl_text =
                    pad_right(&ellipsize_right(row.control_hint(), control_w), control_w);
                spans.push(plain("  "));
                spans.push(dim(ctrl_text, th));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), body_area);
    }

    if let (Some(err_area), Some(msg)) = (error_area, app.settings_table_error.as_deref()) {
        if err_area.height > 0 {
            let text = ellipsize_right(&sanitize_inline(msg), err_area.width as usize);
            f.render_widget(Paragraph::new(Line::from(err(text, th))), err_area);
        }
    }

    if footer_area.height > 0 {
        let footer_text = if app.settings_table_editing {
            "Enter save  Esc cancel edit"
        } else if footer_area.width < 56 {
            "j/k  h/l  Enter  r  Esc"
        } else {
            "j/k move  h/l adjust  Enter edit/toggle  r reset  Esc close"
        };
        let footer = ellipsize_right(footer_text, footer_area.width as usize);
        f.render_widget(
            Paragraph::new(Line::from(dim(footer, th))).alignment(Alignment::Left),
            footer_area,
        );
    }

    app.layout.settings_table_row_rects = new_rects;
}

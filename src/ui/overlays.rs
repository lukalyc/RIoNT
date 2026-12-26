//! Bottom status bar and modal overlays (search, edit, connect, prompts, palette).

use super::centered_rect;
use super::hud::fmt_delta;
use super::inspector::{ellipsize_left, ellipsize_right};
use super::theme::{bold, dim, err, plain, rev};
use crate::app::{App, Focus};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

pub(super) fn draw_status(f: &mut Frame, app: &App, area: Rect) {
    // Hints list only keys that work in the current state — the empty
    // canvas drops its dead card keys (h/j/k/l, x, e, spc) instead of
    // advertising them.
    let active_watch = if app.focus == Focus::Watchlist {
        app.active_topic()
    } else {
        None
    };
    let hints = match app.focus {
        Focus::Tree => {
            "j/k move  h fold  spc pin  / find  e edit  tab watchlist  g/G ends  1-9/p presets  u restore  : commands  c connect  q quit"
        }
        Focus::Watchlist if app.watchlist.is_empty() => {
            "tab tree  1-9/p presets  u restore  / find  : commands  c connect  q quit"
        }
        Focus::Watchlist if active_watch.as_deref().is_some_and(|t| app.is_field_card(t)) => {
            "h/j/k/l move  x remove  e edit  spc unpin  f field  v card  o overlay  tab tree  g/G ends  1-9/p presets  u restore  : commands  c connect  q quit"
        }
        Focus::Watchlist
            if active_watch
                .as_deref()
                .is_some_and(|t| app.can_toggle_field_card(t)) =>
        {
            "h/j/k/l move  x remove  e edit  spc unpin  v field  tab tree  g/G ends  1-9/p presets  u restore  : commands  c connect  q quit"
        }
        Focus::Watchlist => {
            "h/j/k/l move  x remove  e edit  spc unpin  tab tree  g/G ends  1-9/p presets  u restore  : commands  c connect  q quit"
        }
        Focus::Presets => {
            "j/k move  spc save  enter load  r rename  x clear  1-9 load  esc back"
        }
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![dim(hints, &app.theme)])),
        area,
    );
}

// ---------------------------------------------------------------------------
// overlays
// ---------------------------------------------------------------------------

pub(super) fn draw_search(f: &mut Frame, app: &mut App) {
    let area = centered_rect(f.area(), 60, 14);
    app.layout.overlay_rect = Some(area);
    let th = &app.theme;
    f.render_widget(Clear, area);

    // Glob-aware pinned count: is_pinned honors subtree pins, so the old
    // Topic-only count under-counted — the title said "0 pinned" while
    // the rows showed amber stars.
    let pinned_n = app.store.topics.keys().filter(|n| app.is_pinned(n)).count();
    let title = if pinned_n == 0 {
        " search — space/tab pin · enter jump · esc close ".to_string()
    } else {
        format!(
            " search — {} pinned · space/tab pin · enter jump · esc close ",
            pinned_n
        )
    };
    let mut lines: Vec<Line> = vec![Line::from(vec![plain("/"), bold(app.query.clone())])];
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
        let mark = if app.is_pinned(name) {
            Span::styled(
                "* ",
                Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
            )
        } else {
            plain("  ")
        };
        if row == app.search_cursor {
            lines.push(Line::from(vec![rev(format!(" {} ", name))]));
        } else {
            lines.push(Line::from(vec![plain(" "), mark, plain(name.clone())]));
        }
    }
    let block = Block::default().borders(Borders::ALL).title(title);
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

    let topic = app.edit_topic.clone().unwrap_or_default();
    let mut lines = vec![Line::from(vec![
        bold("Set "),
        plain(topic.clone()),
        plain(":  [ "),
        bold(app.edit_input.clone()),
        plain("_"),
        plain(" ]"),
        dim("   enter=publish  esc=cancel", th),
    ])];
    if let Some(t) = app.store.topics.get(&topic) {
        let cur = t
            .current
            .as_ref()
            .map(|v| v.format())
            .unwrap_or_else(|| "-".into());
        lines.push(Line::from(dim(
            format!("{} · current: {}", t.data_type.as_str(), cur),
            th,
        )));
    }
    if let Some(e) = &app.edit_error {
        lines.push(Line::from(err(e.clone(), th)));
    }
    let block = Block::default()
        .borders(Borders::ALL)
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

    let mut lines: Vec<Line> = vec![Line::from(vec![
        dim("connect to: ", th),
        bold(app.connect_input.clone()),
        plain("_"),
    ])];
    for (i, t) in targets.iter().enumerate() {
        // No [n] index prefixes: digits are ordinary input (addresses
        // start with digits), so [n] would advertise a shortcut that
        // must not exist.
        let marker = if i == app.connect_cursor && app.connect_input.is_empty() {
            bold("> ")
        } else {
            plain("  ")
        };
        lines.push(Line::from(vec![
            marker,
            plain(format!("{:<14} ", t.name)),
            dim(&t.ip, th),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(dim(
        "[Enter] Connect   [Arrows] Select   [Esc]",
        th,
    )));

    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        " [CONNECT TARGET] ",
        Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
    ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Focused single-input prompt (Add Robot Target / Save or Rename Preset).
pub(super) fn draw_prompt(f: &mut Frame, app: &mut App) {
    match app.prompt_kind {
        crate::app::PromptKind::AddTarget => {
            let area = centered_rect(f.area(), 60, 5);
            app.layout.overlay_rect = Some(area);
            let th = &app.theme;
            f.render_widget(Clear, area);
            let mut spans = vec![
                dim("IP/Team (e.g. \"Practice 10.99.86.2\" or \"118\"): ", th),
                plain("[ "),
                bold(app.prompt_input.clone()),
                plain("_"),
                plain(" ]"),
            ];
            if let Some(e) = &app.prompt_error {
                spans.push(err(format!("  {}", e), th));
            }
            let lines = vec![
                Line::from(spans),
                Line::from(dim("enter=save  esc=cancel", th)),
            ];
            let block = Block::default().borders(Borders::ALL).title(Span::styled(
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
                    existing.name.clone()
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

            let chars: Vec<char> = app.prompt_input.chars().collect();
            let ok_part: String = chars.iter().take(max_len).collect();
            let over_part: String = chars.iter().skip(max_len).collect();
            let char_len = chars.len();

            let mut input_spans = vec![dim("Name (optional): ", th), plain("[ "), bold(ok_part)];
            if !over_part.is_empty() {
                input_spans.push(Span::styled(
                    over_part,
                    Style::default().fg(th.err).add_modifier(Modifier::BOLD),
                ));
            }
            input_spans.push(plain("_ ]"));
            let counter = format!(" {}/{}", char_len, max_len);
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
                lines.push(Line::from(err(e.clone(), th)));
            } else {
                lines.push(Line::from(""));
            }

            let footer = if is_rename {
                "enter=rename (blank clears name)  esc=cancel"
            } else {
                "enter=save (blank for unnamed)  esc=cancel"
            };
            lines.push(Line::from(dim(footer, th)));

            let block = Block::default().borders(Borders::ALL).title(Span::styled(
                title,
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
                ps.name.clone()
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

    let lines = vec![
        Line::from(Span::styled(
            summary,
            Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from(dim("y/enter=clear  esc/n=cancel", th)),
    ];
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        " [CLEAR PRESET] ",
        Style::default().fg(th.amber).add_modifier(Modifier::BOLD),
    ));
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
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

    let mut lines = vec![Line::from(dim("select a target to remove", th))];
    for (i, t) in targets.iter().enumerate() {
        if i == app.picker_cursor {
            lines.push(Line::from(vec![
                bold("> "),
                plain(&t.name),
                dim(format!("  {}", t.ip), th),
            ]));
        } else {
            lines.push(Line::from(vec![
                plain("  "),
                dim(&t.name, th),
                dim(format!("  {}", t.ip), th),
            ]));
        }
    }
    lines.push(Line::from(dim("[Enter] Remove   [j/k] Select   [Esc]", th)));
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" [REMOVE ROBOT TARGET] ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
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
            ps.name.clone()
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
        .title(" [LOAD PRESET] ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

/// Read-only configuration summary (Settings: View Settings).
pub(super) fn draw_settings_view(f: &mut Frame, app: &mut App) {
    let root = f.area();
    let w = root.width.saturating_sub(4).clamp(50, 96);
    let inner_w = w.min(root.width).saturating_sub(2) as usize;

    let body_lines: Vec<Line<'static>> = {
        let th = &app.theme;
        let cfg = &app.config;
        let path_str = crate::config::Config::path().display().to_string();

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
                    format!("{}{}", ellipsize_right(cat, cat_budget), suffix)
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
                                ellipsize_right(detail, detail_budget),
                                suffix
                            )
                        }
                    } else {
                        let cat_budget = budget - suffix_w;
                        format!("{}{}", ellipsize_right(cat, cat_budget), suffix)
                    }
                };
                link_spans.push(plain("  "));
                link_spans.push(dim(diag, th));
            }
        }

        let (tree_w, tree_h) = app.clamped_tree_splits();
        let mouse_label = if cfg.ui.mouse { "on" } else { "off" };
        let raw_theme = cfg.ui.theme.trim();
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
            Line::from(vec![
                dim("ui:     ", th),
                plain(ellipsize_right(&ui_summary, inner_w.saturating_sub(8))),
            ]),
            Line::from(""),
        ];

        let targets_hdr = format!("targets ({})", cfg.saved_targets.len());
        let last_text = cfg
            .last_target
            .as_ref()
            .map(|t| format!("  last: {}", t))
            .unwrap_or_default();
        let last_budget = inner_w.saturating_sub(targets_hdr.chars().count());
        lines.push(Line::from(vec![
            bold(targets_hdr),
            dim(ellipsize_right(&last_text, last_budget), th),
        ]));
        for t in &cfg.saved_targets {
            let name_budget = inner_w.saturating_sub(4);
            let name_disp = ellipsize_right(&t.name, name_budget);
            let ip_budget = inner_w.saturating_sub(2 + name_disp.chars().count());
            let mut spans = vec![plain("  "), plain(name_disp)];
            if ip_budget > 2 {
                spans.push(dim(
                    format!("  {}", ellipsize_right(&t.ip, ip_budget - 2)),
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
                    format!("[{}:{}]", idx + 1, ps.name)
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

        let sys_detail = format!(
            "  ssh_user={}  restart_cmd={}",
            cfg.system.ssh_user, cfg.system.restart_cmd
        );
        lines.push(Line::from(vec![
            bold("system"),
            dim(ellipsize_right(&sys_detail, inner_w.saturating_sub(6)), th),
        ]));
        lines.push(Line::from(""));
        lines.push(Line::from(dim(
            ellipsize_right(
                "edit with 'Settings: Open Configuration' in the palette",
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

    let block = Block::default().borders(Borders::ALL).title(" SETTINGS ");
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

    let mut lines: Vec<Line> = vec![Line::from(vec![
        plain("> "),
        bold(app.palette_query.clone()),
    ])];
    let visible = (area.height as usize).saturating_sub(3);
    let start = app
        .palette_cursor
        .saturating_sub(visible.saturating_sub(1))
        .min(matches.len().saturating_sub(1));
    for (i, &ci) in matches.iter().skip(start).take(visible).enumerate() {
        let name = crate::app::COMMANDS[ci].1;
        let row = start + i;
        if row == app.palette_cursor {
            lines.push(Line::from(vec![rev(format!(" > {} ", name))]));
        } else {
            lines.push(Line::from(vec![plain("   "), plain(name)]));
        }
    }
    if matches.is_empty() {
        lines.push(Line::from(dim("   no matching commands", th)));
    }
    let block = Block::default().borders(Borders::ALL).title(" commands ");
    let inner = block.inner(area);
    f.render_widget(block, area);
    f.render_widget(Paragraph::new(lines), inner);
}

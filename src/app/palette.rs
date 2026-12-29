//! Command palette action dispatch.

use super::helpers::copy_to_clipboard;
use super::*;

impl App {
    pub(super) fn exec_command(&mut self, cmd: Command) -> UiAction {
        match cmd {
            Command::ReconnectNt => {
                // Pure internal client action: drop the socket, re-handshake
                // with the same target. Never queries a topic.
                self.toast(
                    ToastKind::Info,
                    format!("reconnecting to {}...", self.target),
                );
                UiAction::Client(ClientCommand::Reconnect)
            }
            Command::WatchlistClear => {
                // Destructive but recoverable: stash for `u` / Restore Previous
                // instead of a y/n prompt (faster in the pit).
                self.last_watchlist = Some(self.watchlist.clone());
                self.last_active_preset = self.active_preset;
                let n = self.watchlist.len();
                self.watchlist.clear();
                self.watchlist_cursor = 0;
                self.watchlist_scroll = 0;
                self.watchlist_vscroll = 0;
                self.bump_watchlist_gen();
                self.toast(
                    ToastKind::Success,
                    format!("watchlist cleared ({} card(s)) — restore available", n),
                );
                self.persist_watchlist();
                UiAction::None
            }
            Command::WatchlistRestorePrevious => {
                self.restore_previous_watchlist();
                UiAction::None
            }
            // Alliance is USER-SET ONLY: the app never infers it from topic
            // names or values. The setting affects rendering only (x mirror
            // on the field card); stored NT values are never transformed.
            Command::FieldAllianceBlue => {
                self.config.field.alliance = "blue".into();
                self.save_config_sync_err();
                self.toast(ToastKind::Info, "field: blue origin (no x flip)");
                UiAction::None
            }
            Command::FieldAllianceRed => {
                self.config.field.alliance = "red".into();
                self.save_config_sync_err();
                self.toast(ToastKind::Info, "field: red origin (field cards mirror x)");
                UiAction::None
            }
            Command::FieldTogglePoseView => {
                // Opt-in/opt-out override for field card rendering on the active
                // topic (collapses auto-detected pose cards or widens lookalikes).
                match self.active_topic() {
                    Some(topic) => self.toggle_pose_view_on(&topic),
                    None => self.toast(ToastKind::Warn, "no topic under cursor"),
                }
                UiAction::None
            }
            Command::FieldToggleTrail => {
                self.show_pose_trail = !self.show_pose_trail;
                self.toast(
                    ToastKind::Info,
                    format!(
                        "pose trail {}",
                        if self.show_pose_trail { "on" } else { "off" }
                    ),
                );
                UiAction::None
            }
            Command::FieldCycleMap => {
                // Cycle the built-in maps (2024 -> 2025 -> 2026 -> ...).
                // Cycling selects built-ins, so an external walls_file is
                // cleared — the file overrides built-ins while it is set.
                let pos = crate::field::BUILTIN_MAPS
                    .iter()
                    .position(|n| *n == self.field_map.name)
                    .map(|p| (p + 1) % crate::field::BUILTIN_MAPS.len())
                    .unwrap_or(0);
                let next = crate::field::BUILTIN_MAPS[pos];
                self.config.field.map = next.to_string();
                self.config.field.walls_file = None;
                self.save_config_sync_err();
                self.reload_field_map();
                let m = &self.field_map;
                self.toast(
                    ToastKind::Success,
                    format!(
                        "field map: {} — {} ({:.2} x {:.2} m)",
                        m.name, m.game, m.length_m, m.width_m
                    ),
                );
                UiAction::None
            }
            Command::CopyTopicPath => {
                match self.active_topic() {
                    Some(topic) => match copy_to_clipboard(&topic) {
                        Ok(()) => self.toast(ToastKind::Success, format!("copied {}", topic)),
                        Err(e) => self.toast(ToastKind::Error, format!("clipboard: {}", e)),
                    },
                    None => self.toast(ToastKind::Warn, "no topic under cursor"),
                }
                UiAction::None
            }
            Command::CopyTopicValue => {
                match self.active_topic() {
                    Some(topic) => self.copy_topic_value(&topic),
                    None => self.toast(ToastKind::Warn, "no topic under cursor"),
                }
                UiAction::None
            }
            Command::TreeCollapseAll => {
                self.expanded.clear();
                self.bump_topology_gen();
                let n = self.with_tree_rows(|r| r.len());
                self.tree_cursor = self.tree_cursor.min(n.saturating_sub(1));
                self.toast(ToastKind::Info, "tree collapsed");
                UiAction::None
            }
            Command::TreeExpandAll => {
                for name in self.store.topics.keys() {
                    if self.hide_internal_topics && is_internal_topic(name) {
                        continue;
                    }
                    let mut path = String::new();
                    let mut parts = name.strip_prefix('/').unwrap_or(name).split('/').peekable();
                    while let Some(part) = parts.next() {
                        if parts.peek().is_none() {
                            break;
                        }
                        if !path.is_empty() {
                            path.push('/');
                        }
                        path.push_str(part);
                        if !self.expanded.contains(&path) {
                            self.expanded.insert(path.clone());
                        }
                    }
                }
                self.bump_topology_gen();
                self.toast(ToastKind::Info, "tree expanded");
                UiAction::None
            }
            Command::TreeToggleInternal => {
                self.hide_internal_topics = !self.hide_internal_topics;
                self.bump_topology_gen();
                self.bump_watchlist_gen();
                let tree_len = self.with_tree_rows(|r| r.len());
                self.tree_cursor = self.tree_cursor.min(tree_len.saturating_sub(1));
                self.clamp_watchlist_cursor();
                self.toast(
                    ToastKind::Info,
                    if self.hide_internal_topics {
                        "internal topics hidden"
                    } else {
                        "internal topics shown"
                    },
                );
                UiAction::None
            }
            Command::SettingsOpen => match self.resolve_configured_editor() {
                None => {
                    self.toast(
                        ToastKind::Error,
                        "system has no configured editor — run 'Settings: Set External Editor' or set $VISUAL/$EDITOR",
                    );
                    UiAction::None
                }
                Some(resolved) => {
                    self.pending_editor = Some(resolved);
                    self.mode = Mode::ConfirmOpenEditor;
                    UiAction::None
                }
            },
            Command::SettingsSetEditor => {
                self.open_set_editor_prompt();
                UiAction::None
            }
            Command::ThemeMenu => {
                self.theme_return_to_settings = false;
                self.open_theme_picker();
                UiAction::None
            }
            Command::SettingsView => {
                self.mode = Mode::SettingsView;
                UiAction::None
            }
            Command::SettingsTable => {
                self.open_settings_table();
                UiAction::None
            }
            Command::SettingsAddTarget => {
                self.mode = Mode::Prompt;
                self.prompt_kind = PromptKind::AddTarget;
                self.prompt_input.clear();
                self.prompt_error = None;
                UiAction::None
            }
            Command::SettingsRemoveTarget => {
                if self.config.saved_targets.is_empty() {
                    self.toast(ToastKind::Warn, "no saved targets to remove");
                } else {
                    self.mode = Mode::PickTarget;
                    self.picker_cursor = 0;
                }
                UiAction::None
            }
            Command::WatchlistSavePreset => {
                self.refresh_legacy_presets_now();
                let target_slot = self
                    .with_preset_slots(|slots| slots.iter().position(|s| s.is_none()))
                    .unwrap_or_else(|| self.active_preset.unwrap_or(0));
                self.open_save_preset(target_slot);
                UiAction::None
            }
            Command::WatchlistLoadPreset => {
                self.refresh_legacy_presets_now();
                if self.occupied_preset_slots().is_empty() {
                    self.toast(
                        ToastKind::Warn,
                        "no presets configured (press p to save one to slots 1-9)",
                    );
                } else {
                    self.mode = Mode::PickPreset;
                    self.picker_cursor = 0;
                }
                UiAction::None
            }
            Command::RestartRobotCode => {
                // Check if the robot is connected before attempting to restart its code.
                if !self.connected {
                    self.toast(ToastKind::Warn, "robot is not connected");
                    return UiAction::None;
                }

                // Primary method: background SSH to the robot (no NT topic
                // involved). The client task spawns it asynchronously and
                // reports the outcome as a toast.
                let host = riont_nt4::split_target_host_port(&self.target)
                    .0
                    .to_string();
                if helpers::is_loopback_host(&host) {
                    self.toast(ToastKind::Warn, "cannot SSH restart simulation target");
                    return UiAction::None;
                }
                let (user, _, restart, _) = self.effective_ssh_restart();
                self.toast(
                    ToastKind::Info,
                    format!("restart: ssh {}@{}...", user, host),
                );
                UiAction::RestartRobotCode {
                    host,
                    user,
                    cmd: restart,
                }
            }
        }
    }

    pub(super) fn copy_topic_value(&mut self, topic: &str) {
        match helpers::lookup_store_topic(&self.store, topic).and_then(|(_, t)| t.current.as_ref())
        {
            Some(val) => {
                let text = val.format_full();
                match copy_to_clipboard(&text) {
                    Ok(()) => self.toast(ToastKind::Success, format!("copied value of {}", topic)),
                    Err(e) => self.toast(ToastKind::Error, format!("clipboard: {}", e)),
                }
            }
            None => self.toast(ToastKind::Warn, format!("no value for {}", topic)),
        }
    }
}

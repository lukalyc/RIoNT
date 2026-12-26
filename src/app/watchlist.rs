//! Watchlist management, pin/unpin, overlay grouping, and pose-card toggling.

use super::*;

pub(crate) fn matches_glob(topic: &str, prefix: &str) -> bool {
    topic
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl App {
    pub fn is_pinned(&self, topic: &str) -> bool {
        self.watchlist.iter().any(|s| match s {
            MatrixSource::Topic(t) => t == topic,
            MatrixSource::Glob(p) => matches_glob(topic, p),
        })
    }

    pub fn is_direct_pinned(&self, topic: &str) -> bool {
        self.watchlist
            .iter()
            .any(|s| matches!(s, MatrixSource::Topic(t) if t == topic))
    }

    pub fn is_glob_pinned(&self, topic: &str) -> bool {
        self.watchlist
            .iter()
            .any(|s| matches!(s, MatrixSource::Glob(p) if matches_glob(topic, p)))
    }

    pub fn is_exact_glob_pinned(&self, dir: &str) -> bool {
        self.watchlist
            .iter()
            .any(|s| matches!(s, MatrixSource::Glob(p) if p == dir))
    }

    /// Toggle the pin state of the tree cursor's item: topics pin
    /// individually, directories pin their whole subtree (glob).
    pub(super) fn toggle_pin_cursor(&mut self) {
        let Some((path, is_topic)) = self.cursor_path() else {
            return;
        };
        if is_topic {
            if self.is_pinned(&path) {
                self.unpin_topic_inner(&path, false);
            } else {
                self.watchlist.push(MatrixSource::Topic(path.clone()));
                self.toast(ToastKind::Success, format!("pinned {}", path));
            }
        } else if self.watchlist.contains(&MatrixSource::Glob(path.clone())) {
            self.watchlist
                .retain(|s| s != &MatrixSource::Glob(path.clone()));
            self.toast(ToastKind::Info, format!("unpinned {}/*", path));
        } else {
            self.watchlist.push(MatrixSource::Glob(path.clone()));
            self.toast(ToastKind::Success, format!("pinned {}/* (subtree)", path));
        }
        self.bump_watchlist_gen();
        self.persist_watchlist();
        self.clamp_watchlist_cursor();
    }

    pub(super) fn unpin_topic(&mut self, topic: &str) {
        self.unpin_topic_inner(topic, true);
    }

    pub(super) fn unpin_topic_inner(&mut self, topic: &str, persist: bool) {
        let glob_removed: Vec<String> = self
            .watchlist
            .iter()
            .filter_map(|s| match s {
                MatrixSource::Glob(p) if matches_glob(topic, p) => Some(p.clone()),
                _ => None,
            })
            .collect();
        self.watchlist.retain(|s| match s {
            MatrixSource::Topic(t) => t != topic,
            MatrixSource::Glob(p) => !matches_glob(topic, p),
        });
        if let Some(p) = glob_removed.first() {
            let cards = self
                .store
                .topics_with_prefix(p)
                .filter(|(n, _)| !self.hide_internal_topics || !is_internal_topic(n))
                .count();
            self.toast(
                ToastKind::Info,
                format!("unpinned glob {}/* ({} cards removed)", p, cards),
            );
        } else {
            self.toast(ToastKind::Info, format!("unpinned {}", topic));
        }
        self.bump_watchlist_gen();
        if persist {
            self.persist_watchlist();
        }
    }

    /// Current watchlist entries serialized in config/preset format.
    pub fn current_watchlist_strings(&self) -> Vec<String> {
        self.watchlist
            .iter()
            .map(|s| match s {
                MatrixSource::Topic(t) => t.clone(),
                MatrixSource::Glob(p) => format!("{}/*", p),
            })
            .collect()
    }

    pub(super) fn sync_preset_dirty(&mut self) {
        if self.watchlist.is_empty() {
            self.active_preset = None;
            self.preset_dirty = false;
            return;
        }
        if let Some(idx) = self.active_preset {
            let current = self.current_watchlist_strings();
            self.preset_dirty = self.with_preset_slots(|slots| {
                slots[idx].as_ref().map(|s| &s.topics) != Some(&current)
            });
        } else {
            self.preset_dirty = false;
        }
    }

    /// Snapshot the watchlist into `config.last_view` (glob `prefix/*` form)
    /// and persist. Uses background `ConfigSaver` in runtime mode.
    pub(super) fn persist_watchlist(&mut self) {
        self.config.last_view = self.current_watchlist_strings();
        self.sync_preset_dirty();
        self.save_config_async();
    }

    /// Restore the watchlist stashed by the last destructive transition
    /// (preset load / Clear All). One level only — the slot is consumed.
    pub(super) fn restore_previous_watchlist(&mut self) {
        match self.last_watchlist.take() {
            Some(prev) => {
                self.watchlist = prev;
                self.active_preset = self.last_active_preset.take();
                self.watchlist_cursor = 0;
                self.watchlist_scroll = 0;
                self.watchlist_vscroll = 0;
                self.bump_watchlist_gen();
                self.clamp_watchlist_cursor();
                self.toast(ToastKind::Success, "watchlist restored");
                self.persist_watchlist();
            }
            None => self.toast(ToastKind::Warn, "nothing to restore"),
        }
    }

    pub fn clamp_watchlist_cursor(&mut self) {
        let n = self.with_watchlist_grouped(|g| g.len());
        self.watchlist_cursor = self.watchlist_cursor.min(n.saturating_sub(1));
    }

    /// Expand the watchlist sources into the concrete topic list. Globs are
    /// re-expanded when topology/watchlist changes so newly announced topics
    /// appear automatically.
    #[cfg(test)]
    pub fn watchlist_cells(&self) -> Vec<String> {
        self.with_watchlist_grouped(|items| items.iter().map(|(c, _)| c.clone()).collect())
    }

    fn watchlist_cache_key(&self) -> u64 {
        let mut h = FNV_OFFSET;
        fnv_u64(&mut h, self.store.topology_gen);
        fnv_usize(&mut h, self.store.topics.len());
        fnv_u64(&mut h, self.watchlist_gen);
        fnv_byte(&mut h, u8::from(self.hide_internal_topics));
        fnv_usize(&mut h, self.watchlist.len());
        for src in &self.watchlist {
            match src {
                MatrixSource::Topic(t) => {
                    fnv_byte(&mut h, 0);
                    fnv_str(&mut h, t);
                }
                MatrixSource::Glob(p) => {
                    fnv_byte(&mut h, 1);
                    fnv_str(&mut h, p);
                }
            }
        }
        fnv_usize(&mut h, self.config.field.overlay_topics.len());
        for t in &self.config.field.overlay_topics {
            fnv_str(&mut h, t);
        }
        fnv_usize(&mut h, self.config.field.force_pose_topics.len());
        for t in &self.config.field.force_pose_topics {
            fnv_str(&mut h, t);
        }
        fnv_usize(&mut h, self.config.field.disable_pose_topics.len());
        for t in &self.config.field.disable_pose_topics {
            fnv_str(&mut h, t);
        }
        h
    }

    fn watchlist_grouped_with_sources(&self) -> Vec<(String, Option<String>, usize)> {
        let raw = self.watchlist_cells_raw_with_sources();
        let mut overlay_seen = false;
        raw.into_iter()
            .filter(|(c, _, _)| {
                if self.is_field_card(c) && self.config.field.overlay_topics.iter().any(|t| t == c)
                {
                    if overlay_seen {
                        return false;
                    }
                    overlay_seen = true;
                }
                true
            })
            .collect()
    }

    fn build_watchlist_grouped(&self) -> Vec<(String, Option<String>)> {
        self.watchlist_grouped_with_sources()
            .into_iter()
            .map(|(c, p, _)| (c, p))
            .collect()
    }

    /// Borrow-free clone avoidance inside the renderer: rebuilds the cache if
    /// stale and invokes `f` with the cached slice.
    pub fn with_watchlist_grouped<R>(&self, f: impl FnOnce(&[(String, Option<String>)]) -> R) -> R {
        let key = self.watchlist_cache_key();
        let needs_rebuild = {
            let cache = self.watchlist_grouped_cache.borrow();
            !matches!(&*cache, Some((k, _)) if *k == key)
        };
        if needs_rebuild {
            let items = self.build_watchlist_grouped();
            *self.watchlist_grouped_cache.borrow_mut() = Some((key, items));
        }
        let cache = self.watchlist_grouped_cache.borrow();
        let slice = cache.as_ref().map(|(_, v)| v.as_slice()).unwrap_or(&[]);
        f(slice)
    }

    /// Pinned topics in display order WITHOUT overlay collapsing, each
    /// tagged with the folder pin (glob prefix) it came from — None for
    /// explicitly pinned topics — and its owning `MatrixSource` index.
    /// Uses `BTreeMap::range` for O(log T + K) globs.
    fn watchlist_cells_raw_with_sources(&self) -> Vec<(String, Option<String>, usize)> {
        let mut out: Vec<(String, Option<String>, usize)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (src_idx, src) in self.watchlist.iter().enumerate() {
            match src {
                MatrixSource::Topic(t) => {
                    if seen.insert(t.clone()) {
                        out.push((t.clone(), None, src_idx));
                    }
                }
                MatrixSource::Glob(prefix) => {
                    for (n, _) in self.store.topics_with_prefix(prefix) {
                        if self.hide_internal_topics && is_internal_topic(n) {
                            continue;
                        }
                        if seen.insert(n.clone()) {
                            out.push((n.clone(), Some(prefix.clone()), src_idx));
                        }
                    }
                }
            }
        }
        out
    }

    fn watchlist_cells_raw(&self) -> Vec<(String, Option<String>)> {
        self.watchlist_cells_raw_with_sources()
            .into_iter()
            .map(|(c, p, _)| (c, p))
            .collect()
    }

    /// Expand `topic`'s ancestors, focus the tree, and move the tree cursor
    /// onto `topic`. Returns `false` with a warning when missing or filtered.
    pub(super) fn reveal_in_tree(&mut self, topic: &str) -> bool {
        if lookup_store_topic(&self.store, topic).is_none() {
            self.toast(ToastKind::Warn, "topic no longer announced");
            return false;
        }
        if self.hide_internal_topics && is_internal_topic(topic) {
            self.toast(
                ToastKind::Warn,
                "topic is hidden (internal topics filtered)",
            );
            return false;
        }
        self.expand_ancestors(topic);
        self.mode = Mode::Normal;
        self.focus = Focus::Tree;
        let norm = topic.strip_prefix('/').unwrap_or(topic);
        if let Some(pos) =
            self.with_tree_rows(|rows| rows.iter().position(|r| r.is_topic && r.path == norm))
        {
            self.tree_cursor = pos;
        }
        true
    }

    /// Swap the active card's owning `MatrixSource` with the next (`forward`)
    /// or previous visible `MatrixSource`, keeping the cursor on the moved card.
    pub(super) fn move_watchlist_source(&mut self, forward: bool) {
        let entries = self.watchlist_grouped_with_sources();
        let Some((moved_topic, _, cur_src)) = entries.get(self.watchlist_cursor).cloned() else {
            return;
        };
        let mut visible_srcs: Vec<usize> = Vec::with_capacity(entries.len());
        for &(_, _, src_idx) in &entries {
            if visible_srcs.last().copied() != Some(src_idx) {
                visible_srcs.push(src_idx);
            }
        }
        let Some(pos) = visible_srcs.iter().position(|&idx| idx == cur_src) else {
            return;
        };
        let target_src = if forward {
            let Some(&next) = visible_srcs.get(pos + 1) else {
                return;
            };
            next
        } else {
            if pos == 0 {
                return;
            }
            visible_srcs[pos - 1]
        };
        let moved_was_overlay = self.is_field_card(&moved_topic)
            && self
                .config
                .field
                .overlay_topics
                .iter()
                .any(|t| t == &moved_topic);
        self.watchlist.swap(cur_src, target_src);
        self.bump_watchlist_gen();
        let old_cursor = self.watchlist_cursor;
        let new_idx = self.with_watchlist_grouped(|g| {
            g.iter().position(|(t, _)| t == &moved_topic).or_else(|| {
                if moved_was_overlay {
                    g.iter().position(|(t, _)| {
                        self.is_field_card(t)
                            && self.config.field.overlay_topics.iter().any(|x| x == t)
                    })
                } else {
                    None
                }
            })
        });
        if let Some(idx) = new_idx {
            self.watchlist_cursor = idx;
        } else {
            self.clamp_watchlist_cursor();
        }
        if self.watchlist_cursor != old_cursor {
            let cols = self.watch_cols_layout();
            let old_col = cols
                .iter()
                .position(|(s, cnt)| old_cursor >= *s && old_cursor < s + cnt);
            let new_col = cols.iter().position(|(s, cnt)| {
                self.watchlist_cursor >= *s && self.watchlist_cursor < s + cnt
            });
            if old_col != new_col {
                self.watchlist_vscroll = 0;
            }
        }
        self.persist_watchlist();
    }

    /// The topics drawn together on the field card that `topic` belongs
    /// to: just itself, unless it is a member of an overlay group with
    /// more field-card members.
    pub fn field_members(&self, topic: &str) -> Vec<String> {
        if !self.is_field_card(topic) {
            return Vec::new();
        }
        let member = self.config.field.overlay_topics.iter().any(|t| t == topic);
        if !member {
            return vec![topic.to_string()];
        }
        self.watchlist_cells_raw()
            .into_iter()
            .map(|(c, _)| c)
            .filter(|c| {
                self.is_field_card(c) && self.config.field.overlay_topics.iter().any(|t| t == c)
            })
            .collect()
    }

    /// Watchlist canvas geometry from the last rendered frame (eliminates
    /// `crossterm::terminal::size()` syscalls and stays honest in tests/headless).
    pub(super) fn watch_cols_layout(&self) -> Vec<(usize, usize)> {
        let (avail_w, avail_h) =
            if self.layout.watchlist_inner.width > 0 && self.layout.watchlist_inner.height > 0 {
                (
                    self.layout.watchlist_inner.width,
                    self.layout.watchlist_inner.height,
                )
            } else {
                // Reasonable default matching 120x36 before the first render frame.
                (76, 31)
            };
        crate::ui::watch_columns(self, avail_h, avail_w)
            .into_iter()
            .map(|c| (c.start, c.count))
            .collect()
    }

    /// The topic the current focus points at (tree cursor or watchlist card).
    pub fn active_topic(&self) -> Option<String> {
        match self.focus {
            Focus::Tree | Focus::Presets => {
                self.cursor_path()
                    .and_then(|(p, is_topic)| if is_topic { Some(p) } else { None })
            }
            Focus::Watchlist => self
                .with_watchlist_grouped(|g| g.get(self.watchlist_cursor).map(|(c, _)| c.clone())),
        }
    }

    /// Is this topic rendered as a pose field card? Sticky: true once the
    /// topic has EVER classified as a pose (pose sources legitimately
    /// publish empty/no-estimate values between fixes — without stickiness
    /// the card would flicker on every cycle), or the user explicitly
    /// opted it in via `v` / `Field: Toggle Pose View on Active Card` —
    /// unless explicitly collapsed to a compact numeric card via
    /// `field.disable_pose_topics`. Lookalike topics (target poses,
    /// arbitrary double[6]) that never classified stay normal value cards.
    pub fn is_field_card(&self, topic: &str) -> bool {
        if self
            .config
            .field
            .disable_pose_topics
            .iter()
            .any(|t| t == topic)
        {
            return false;
        }
        self.store
            .topics
            .get(topic)
            .map(|t| t.is_pose_source())
            .unwrap_or(false)
            || self.store.field2d_pose(topic).is_some()
            || self
                .config
                .field
                .force_pose_topics
                .iter()
                .any(|t| t == topic)
    }

    /// Can this topic be toggled between a braille field card and a compact
    /// numeric card via `v`?
    pub fn can_toggle_field_card(&self, topic: &str) -> bool {
        if self.is_field_card(topic)
            || self
                .config
                .field
                .disable_pose_topics
                .iter()
                .any(|t| t == topic)
        {
            return true;
        }
        self.store.topics.get(topic).is_some_and(|td| {
            td.is_pose_source()
                || td
                    .current
                    .as_ref()
                    .and_then(crate::field::forced_reading)
                    .is_some()
        })
    }

    /// Collapse a field card (and any overlay-group members drawn with it)
    /// into compact numeric card(s), or re-enable field rendering on a
    /// collapsed/lookalike pose topic.
    pub(super) fn toggle_pose_view_on(&mut self, topic: &str) {
        if self.is_field_card(topic) {
            let mut members = self.field_members(topic);
            if members.is_empty() {
                members.push(topic.to_string());
            }
            for t in &members {
                self.config.field.force_pose_topics.retain(|x| x != t);
                let auto = self
                    .store
                    .topics
                    .get(t)
                    .is_some_and(|td| td.is_pose_source())
                    || self.store.field2d_pose(t).is_some();
                if auto && !self.config.field.disable_pose_topics.iter().any(|x| x == t) {
                    self.config.field.disable_pose_topics.push(t.clone());
                }
            }
        } else {
            self.config.field.disable_pose_topics.retain(|x| x != topic);
            let auto = self
                .store
                .topics
                .get(topic)
                .is_some_and(|td| td.is_pose_source())
                || self.store.field2d_pose(topic).is_some();
            if !auto
                && !self
                    .config
                    .field
                    .force_pose_topics
                    .iter()
                    .any(|x| x == topic)
            {
                self.config.field.force_pose_topics.push(topic.to_string());
            }
        }
        self.bump_watchlist_gen();
        self.save_config_sync_err();
        self.clamp_watchlist_cursor();
    }

    /// The topic's current pose reading, if the current value classifies.
    /// None between estimates (empty arrays etc.) — the field card then
    /// renders WITHOUT the robot marker instead of disappearing.
    pub fn field_reading(&self, topic: &str) -> Option<riont_store::pose::PoseReading> {
        let td = self.store.topics.get(topic)?;
        let v = td.current.as_ref()?;
        let forced = self
            .config
            .field
            .force_pose_topics
            .iter()
            .any(|t| t == topic);
        let auto = riont_store::pose::classify(topic, td.type_str.as_deref(), v)
            .or_else(|| self.store.field2d_pose(topic));
        // Forced only widens for topics the user explicitly opted in.
        if forced {
            auto.or_else(|| crate::field::forced_reading(v))
        } else {
            auto
        }
    }

    /// Re-resolve the cached field map from config (palette cycle, config
    /// editor reload). Warns when an external walls_file fails and the
    /// built-in fallback is used instead.
    pub fn reload_field_map(&mut self) {
        let (map, warn) = crate::field::resolve(&self.config);
        self.field_map = map;
        self.field_map_gen = next_field_map_gen();
        if let Some(w) = warn {
            self.toast(ToastKind::Warn, format!("{} — using built-in map", w));
        }
    }
}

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

    #[allow(dead_code)] // wired in PR 4 tree glob-pin folder indicator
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
            let cards = self.store.topics_with_prefix(p).count();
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

    fn build_watchlist_grouped(&self) -> Vec<(String, Option<String>)> {
        let raw = self.watchlist_cells_raw();
        let mut overlay_seen = false;
        raw.into_iter()
            .filter(|(c, _)| {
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
    /// explicitly pinned topics. Uses `BTreeMap::range` for O(log T + K) globs.
    fn watchlist_cells_raw(&self) -> Vec<(String, Option<String>)> {
        let mut out: Vec<(String, Option<String>)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for src in &self.watchlist {
            match src {
                MatrixSource::Topic(t) => {
                    if seen.insert(t.clone()) {
                        out.push((t.clone(), None));
                    }
                }
                MatrixSource::Glob(prefix) => {
                    for (n, _) in self.store.topics_with_prefix(prefix) {
                        if seen.insert(n.clone()) {
                            out.push((n.clone(), Some(prefix.clone())));
                        }
                    }
                }
            }
        }
        out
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

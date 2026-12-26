//! Numbered workspace preset slots (1-9) and legacy `.nt-views.json` fallback.

use super::*;

const LEGACY_PRESETS_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

fn hash_legacy_presets(entries: &[(String, Vec<String>)]) -> u64 {
    let mut h = FNV_OFFSET;
    fnv_byte(&mut h, 0);
    fnv_usize(&mut h, entries.len());
    for (name, topics) in entries {
        fnv_str(&mut h, name);
        fnv_usize(&mut h, topics.len());
        for t in topics {
            fnv_str(&mut h, t);
        }
    }
    h
}

impl App {
    fn config_presets_key(&self) -> u64 {
        let mut h = FNV_OFFSET;
        fnv_byte(&mut h, 1);
        fnv_usize(&mut h, self.config.preset_slots.len());
        for (&slot, ps) in &self.config.preset_slots {
            fnv_byte(&mut h, slot);
            fnv_str(&mut h, &ps.name);
            fnv_usize(&mut h, ps.topics.len());
            for t in &ps.topics {
                fnv_str(&mut h, t);
            }
        }
        fnv_usize(&mut h, self.config.presets.len());
        for (name, topics) in &self.config.presets {
            fnv_str(&mut h, name);
            fnv_usize(&mut h, topics.len());
            for t in topics {
                fnv_str(&mut h, t);
            }
        }
        h
    }

    fn sync_legacy_presets(&self, force: bool) -> u64 {
        let now = std::time::Instant::now();
        let should_check = if force {
            true
        } else {
            let cache = self.legacy_presets_cache.borrow();
            cache
                .0
                .is_none_or(|t| now.saturating_duration_since(t) >= LEGACY_PRESETS_POLL_INTERVAL)
        };
        if should_check {
            let cur_mtime = std::fs::metadata(".nt-views.json")
                .and_then(|m| m.modified())
                .ok();
            let mut cache = self.legacy_presets_cache.borrow_mut();
            let need_reload = cur_mtime != cache.1 || (force && cur_mtime.is_some());
            cache.0 = Some(now);
            if need_reload {
                cache.1 = cur_mtime;
                cache.2 = legacy_presets();
            }
            return hash_legacy_presets(&cache.2);
        }
        let cache = self.legacy_presets_cache.borrow();
        hash_legacy_presets(&cache.2)
    }

    pub(super) fn refresh_legacy_presets_now(&self) {
        if self.config.preset_slots.is_empty() && self.config.presets.is_empty() {
            self.sync_legacy_presets(true);
            *self.preset_slots_cache.borrow_mut() = None;
        }
    }

    /// Borrow-free access to resolved numbered preset slots `1..=9`, cached
    /// against config preset hashes or lazily polled `.nt-views.json` mtime.
    pub fn with_preset_slots<R>(
        &self,
        f: impl FnOnce(&[Option<crate::config::PresetSlot>; 9]) -> R,
    ) -> R {
        let use_legacy = self.config.preset_slots.is_empty() && self.config.presets.is_empty();
        let key = if use_legacy {
            self.sync_legacy_presets(false)
        } else {
            self.config_presets_key()
        };
        let needs_rebuild = {
            let cache = self.preset_slots_cache.borrow();
            !matches!(&*cache, Some((k, _)) if *k == key)
        };
        if needs_rebuild {
            let slots = if use_legacy {
                let legacy = self.legacy_presets_cache.borrow();
                let mut s: [Option<crate::config::PresetSlot>; 9] = Default::default();
                for (i, (name, topics)) in legacy.2.iter().take(9).enumerate() {
                    s[i] = Some(crate::config::PresetSlot {
                        name: name.clone(),
                        topics: topics.clone(),
                    });
                }
                s
            } else {
                self.config.resolved_slots()
            };
            *self.preset_slots_cache.borrow_mut() = Some((key, slots));
        }
        let cache = self.preset_slots_cache.borrow();
        let slots = &cache.as_ref().expect("just populated").1;
        f(slots)
    }

    /// Resolved numbered preset slots `1..=9` (cloned from cache).
    pub fn preset_slots(&self) -> [Option<crate::config::PresetSlot>; 9] {
        self.with_preset_slots(|s| s.clone())
    }

    /// Occupied preset slots in `1..=9` order as `(zero_based_idx, PresetSlot)`.
    pub fn occupied_preset_slots(&self) -> Vec<(usize, crate::config::PresetSlot)> {
        self.with_preset_slots(|slots| {
            slots
                .iter()
                .enumerate()
                .filter_map(|(idx, slot)| slot.clone().map(|ps| (idx, ps)))
                .collect()
        })
    }

    /// Maximum preset name character count that fits alongside `[1]..[9]` in
    /// the current terminal HUD width.
    pub fn preset_name_max_len(&self) -> usize {
        // Reserve: left HUD + 2-space gap + 35-col base strip (`[1]..[9]`) + 2 (`:` and `*`).
        let used = self.hud_left_width as usize + 2 + 35 + 2;
        (self.hud_width as usize).saturating_sub(used).clamp(6, 24)
    }

    pub(super) fn open_save_preset(&mut self, slot: usize) {
        if self.watchlist.is_empty() {
            self.toast(ToastKind::Warn, "watchlist is empty — nothing to save");
            return;
        }
        self.refresh_legacy_presets_now();
        let existing_name = self.with_preset_slots(|slots| {
            slots[slot]
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_default()
        });
        self.mode = Mode::Prompt;
        self.prompt_kind = PromptKind::SavePreset { slot };
        self.prompt_input.set(existing_name);
        self.prompt_error = None;
    }

    pub(super) fn open_rename_preset(&mut self, slot: usize) {
        self.refresh_legacy_presets_now();
        if let Some(name) =
            self.with_preset_slots(|slots| slots[slot].as_ref().map(|ps| ps.name.clone()))
        {
            self.mode = Mode::Prompt;
            self.prompt_kind = PromptKind::RenamePreset { slot };
            self.prompt_input.set(name);
            self.prompt_error = None;
        } else {
            self.toast(
                ToastKind::Warn,
                format!("preset slot {} is empty", slot + 1),
            );
        }
    }

    pub(super) fn save_preset_slot(&mut self, slot: usize, name: String) {
        self.config.migrate_legacy_presets_to_slots();
        let topics = self.current_watchlist_strings();
        self.config.preset_slots.insert(
            (slot + 1) as u8,
            crate::config::PresetSlot {
                name: name.clone(),
                topics,
            },
        );
        *self.preset_slots_cache.borrow_mut() = None;
        self.save_config_sync_err();
        self.active_preset = Some(slot);
        self.preset_dirty = false;
        let msg = if name.is_empty() {
            format!("Preset {} saved", slot + 1)
        } else {
            format!("Preset {} ('{}') saved", slot + 1, name)
        };
        self.toast(ToastKind::Success, msg);
    }

    pub(super) fn rename_preset_slot(&mut self, slot: usize, name: String) {
        self.config.migrate_legacy_presets_to_slots();
        if let Some(ps) = self.config.preset_slots.get_mut(&((slot + 1) as u8)) {
            ps.name = name.clone();
        }
        *self.preset_slots_cache.borrow_mut() = None;
        self.save_config_sync_err();
        let msg = if name.is_empty() {
            format!("Preset {} name cleared", slot + 1)
        } else {
            format!("Preset {} renamed to '{}'", slot + 1, name)
        };
        self.toast(ToastKind::Success, msg);
    }

    pub(super) fn clear_preset_slot_at(&mut self, slot: usize) {
        self.config.migrate_legacy_presets_to_slots();
        self.config.preset_slots.remove(&((slot + 1) as u8));
        *self.preset_slots_cache.borrow_mut() = None;
        self.save_config_sync_err();
        if self.active_preset == Some(slot) {
            self.active_preset = None;
            self.preset_dirty = false;
        }
        self.toast(ToastKind::Info, format!("Cleared preset slot {}", slot + 1));
    }

    /// Load preset `idx` (0-based) into the watchlist and focus it.
    pub(super) fn apply_preset(&mut self, idx: usize) {
        self.refresh_legacy_presets_now();
        match self.with_preset_slots(|slots| slots.get(idx).and_then(|o| o.clone())) {
            Some(ps) => {
                self.load_preset_slot(idx, &ps);
            }
            None => {
                self.toast(
                    ToastKind::Warn,
                    format!("preset slot {} is empty — press p to save", idx + 1),
                );
            }
        }
    }

    pub(super) fn load_preset_slot(&mut self, idx: usize, ps: &crate::config::PresetSlot) {
        // Stash the replaced view so `u` / Restore Previous can bring it
        // back — a stray preset digit must never be a one-way door.
        self.last_watchlist = Some(self.watchlist.clone());
        self.last_active_preset = self.active_preset;
        let replaced = self.with_watchlist_grouped(|g| g.len());
        self.watchlist = ps
            .topics
            .iter()
            .map(|t| {
                if let Some(prefix) = t.strip_suffix("/*") {
                    MatrixSource::Glob(prefix.to_string())
                } else {
                    MatrixSource::Topic(t.clone())
                }
            })
            .collect();
        self.watchlist_cursor = 0;
        self.watchlist_scroll = 0;
        self.watchlist_vscroll = 0;
        self.focus = Focus::Watchlist;
        self.active_preset = Some(idx);
        self.preset_dirty = false;
        self.bump_watchlist_gen();
        let label = if ps.name.is_empty() {
            format!("#{}", idx + 1)
        } else {
            format!("{}:{}", idx + 1, ps.name)
        };
        let n = self.with_watchlist_grouped(|g| g.len());
        if replaced > 0 {
            self.toast(
                ToastKind::Success,
                format!(
                    "preset {}: {} card(s) (replaced {} — restore available)",
                    label, n, replaced
                ),
            );
        } else {
            self.toast(
                ToastKind::Success,
                format!("preset {}: {} card(s)", label, n),
            );
        }
        self.persist_watchlist();
    }
}

/// Legacy preset file `.nt-views.json` (array form) — still honored when
/// the config has no presets so old setups keep working after the config
/// migration.
pub(super) fn legacy_presets() -> Vec<(String, Vec<String>)> {
    let Ok(txt) = std::fs::read_to_string(".nt-views.json") else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
        return Vec::new();
    };
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|it| {
                    let name = it.get("name")?.as_str()?.to_string();
                    let topics = it
                        .get("topics")?
                        .as_array()?
                        .iter()
                        .filter_map(|t| t.as_str().map(String::from))
                        .collect();
                    Some((name, topics))
                })
                .collect()
        })
        .unwrap_or_default()
}

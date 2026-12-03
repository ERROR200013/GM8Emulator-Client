use imgui::{ImColor32, StyleColor};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    client_settings::{tr, Language},
    game::{
        recording::{
            keybinds::Binding,
            window::{EmulatorContext, Window},
        },
        savestate::SaveState,
        Game, GetAsset,
    },
    imgui_utils::*,
};

pub const THUMB_W: u32 = 96;
pub const THUMB_H: u32 = 72;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbSpan {
    pub y: u8,
    pub x0: u8,
    pub x1: u8,
    pub rgba: [u8; 4],
}

pub fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn file_mtime_unix(path: &Path) -> Option<i64> {
    let mod_time = std::fs::metadata(path).ok()?.modified().ok()?;
    mod_time.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

pub fn format_local_datetime(unix_secs: i64, with_seconds: bool) -> String {
    let offset_secs = i64::from(
        time::UtcOffset::current_local_offset()
            .unwrap_or(time::UtcOffset::UTC)
            .whole_seconds(),
    );
    let local_secs = unix_secs.saturating_add(offset_secs);
    let dt = time::macros::date!(1970 - 1 - 1).midnight() + time::Duration::seconds(local_secs);
    let d = dt.date();
    let t = dt.time();
    if with_seconds {
        format!(
            "{:02}.{:02}.{:04} {:02}:{:02}:{:02}",
            d.day(),
            d.month() as u8,
            d.year(),
            t.hour(),
            t.minute(),
            t.second()
        )
    } else {
        format!(
            "{:02}.{:02}.{:02} {:02}:{:02}",
            d.day(),
            d.month() as u8,
            d.year().rem_euclid(100),
            t.hour(),
            t.minute()
        )
    }
}

/// Downsamples a top-down RGBA framebuffer screenshot into a horizontal-run RLE thumbnail
/// so ImGui can draw crisp previews without allocating dynamic OpenGL textures or altering AtlasRef IDs.
pub fn build_rle_thumbnail(pixels: &[u8], src_w: u32, src_h: u32) -> Vec<ThumbSpan> {
    if src_w == 0 || src_h == 0 || pixels.len() < (src_w as usize) * (src_h as usize) * 4 {
        return Vec::new();
    }

    let mut spans = Vec::with_capacity(512);
    let sw = src_w as usize;
    let sh = src_h as usize;

    for ty in 0..THUMB_H {
        let sy = ((ty as usize) * sh / (THUMB_H as usize)).min(sh - 1);
        let row_base = sy * sw * 4;
        let mut cur_x0: u8 = 0;
        let mut cur_q: Option<(u8, u8, u8)> = None;
        let mut cur_rgba: [u8; 4] = [0, 0, 0, 255];

        for tx in 0..THUMB_W {
            let sx = ((tx as usize) * sw / (THUMB_W as usize)).min(sw - 1);
            let idx = row_base + sx * 4;
            let r = pixels[idx];
            let g = pixels[idx + 1];
            let b = pixels[idx + 2];
            let q = (r >> 3, g >> 3, b >> 3);

            match cur_q {
                Some(prev_q) if prev_q == q => {},
                Some(_) => {
                    spans.push(ThumbSpan {
                        y: ty as u8,
                        x0: cur_x0,
                        x1: tx as u8,
                        rgba: cur_rgba,
                    });
                    cur_x0 = tx as u8;
                    cur_q = Some(q);
                    cur_rgba = [r, g, b, 255];
                },
                None => {
                    cur_x0 = tx as u8;
                    cur_q = Some(q);
                    cur_rgba = [r, g, b, 255];
                },
            }
        }
        if cur_q.is_some() && usize::from(cur_x0) < THUMB_W as usize {
            spans.push(ThumbSpan {
                y: ty as u8,
                x0: cur_x0,
                x1: THUMB_W as u8,
                rgba: cur_rgba,
            });
        }
    }

    spans
}

pub fn draw_rle_thumbnail(
    dl: &imgui::DrawListMut<'_>,
    origin: [f32; 2],
    dst_w: f32,
    dst_h: f32,
    spans: &[ThumbSpan],
    border_col: ImColor32,
    low_end_mode: bool,
) {
    let max_pt = [origin[0] + dst_w, origin[1] + dst_h];
    dl.add_rect(origin, max_pt, ImColor32::from_rgba(12, 14, 18, 255))
        .filled(true)
        .build();

    if !spans.is_empty() && dst_w > 0.0 && dst_h > 0.0 {
        let sx = dst_w / (THUMB_W as f32);
        let sy = dst_h / (THUMB_H as f32);
        let thin_skip = low_end_mode && dst_h <= 64.0;
        let y_step: u8 = if thin_skip { 2 } else { 1 };
        for sp in spans {
            if thin_skip && sp.y % 2 == 1 {
                continue;
            }
            let x0 = (origin[0] + f32::from(sp.x0) * sx).floor().clamp(origin[0], max_pt[0]);
            let x1 = (origin[0] + f32::from(sp.x1) * sx).ceil().clamp(x0, max_pt[0]);
            let y0 = (origin[1] + f32::from(sp.y) * sy).floor().clamp(origin[1], max_pt[1]);
            let y1 = (origin[1] + f32::from(sp.y.saturating_add(y_step)) * sy)
                .ceil()
                .clamp(y0, max_pt[1]);
            if x1 > x0 && y1 > y0 {
                dl.add_rect(
                    [x0, y0],
                    [x1, y1],
                    ImColor32::from_rgba(sp.rgba[0], sp.rgba[1], sp.rgba[2], 255),
                )
                .filled(true)
                .build();
            }
        }
    }

    dl.add_rect(origin, max_pt, border_col).thickness(1.0).build();
}

fn sanitize_meta_text(s: &str) -> String {
    s.replace(['\0', '\r', '\n'], " ").trim().to_owned()
}

#[derive(Clone, Default, Debug)]
pub struct SaveStateSlotMeta {
    pub known: bool,
    pub frame: usize,
    pub room_id: i32,
    pub room_name: String,
    pub title: String,
    pub note: String,
    pub saved_at_unix: Option<i64>,
    pub thumb: Option<Vec<ThumbSpan>>,
    pub probed_disk: bool,
}

pub struct SaveStateMetaStore {
    meta_path: PathBuf,
    persist: bool,
    pub card_view: bool,
    slots: Vec<SaveStateSlotMeta>,
}

impl SaveStateMetaStore {
    pub fn load_or_default(project_path: &Path, capacity: usize, persist: bool) -> Self {
        let meta_path = project_path.join("savestates_meta.ini");
        let mut slots = vec![SaveStateSlotMeta::default(); capacity];
        let mut card_view = true;

        if persist {
            if let Ok(ini) = ini::Ini::load_from_file(&meta_path) {
                if let Some(sec) = ini.section(Some("ui")) {
                    if let Some(vm) = sec.get("view_mode") {
                        card_view = !vm.trim().eq_ignore_ascii_case("compact");
                    }
                }
                for (i, slot) in slots.iter_mut().enumerate() {
                    let sec_name = format!("slot_{}", i);
                    if let Some(sec) = ini.section(Some(sec_name.as_str())) {
                        slot.known = sec
                            .get("known")
                            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                            .unwrap_or(false);
                        if let Some(f) = sec.get("frame").and_then(|v| v.trim().parse::<usize>().ok()) {
                            slot.frame = f;
                        }
                        if let Some(r) = sec.get("room_id").and_then(|v| v.trim().parse::<i32>().ok()) {
                            slot.room_id = r;
                        }
                        if let Some(rn) = sec.get("room_name") {
                            slot.room_name = rn.to_owned();
                        }
                        if let Some(ts) = sec.get("saved_at_unix").and_then(|v| v.trim().parse::<i64>().ok()) {
                            slot.saved_at_unix = Some(ts);
                        }
                        if let Some(title) = sec.get("title") {
                            slot.title = sanitize_meta_text(title);
                        }
                        if let Some(note) = sec.get("note") {
                            slot.note = sanitize_meta_text(note);
                        }
                    }
                }
            }
        }

        Self {
            meta_path,
            persist,
            card_view,
            slots,
        }
    }

    pub fn save(&self) {
        if !self.persist {
            return;
        }
        if let Some(parent) = self.meta_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut ini = ini::Ini::new();
        ini.with_section(Some("ui"))
            .set("view_mode", if self.card_view { "cards" } else { "compact" });

        for (i, slot) in self.slots.iter().enumerate() {
            if !slot.known && slot.title.is_empty() && slot.note.is_empty() {
                continue;
            }
            let sec_name = format!("slot_{}", i);
            let mut sec = ini.with_section(Some(sec_name));
            sec.set("known", if slot.known { "1" } else { "0" })
                .set("frame", slot.frame.to_string())
                .set("room_id", slot.room_id.to_string())
                .set("room_name", &slot.room_name)
                .set("title", sanitize_meta_text(&slot.title))
                .set("note", sanitize_meta_text(&slot.note));
            if let Some(ts) = slot.saved_at_unix {
                sec.set("saved_at_unix", ts.to_string());
            }
        }
        let _ = ini.write_to_file(&self.meta_path);
    }

    pub fn resolve_room_name(game: &Game, room_id: i32) -> String {
        game.assets
            .rooms
            .get_asset(room_id)
            .map(|r| r.name.decode(game.encoding).replace('\0', ""))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("room_{}", room_id))
    }

    pub fn slot(&self, idx: usize) -> Option<&SaveStateSlotMeta> {
        self.slots.get(idx)
    }

    pub fn record_saved_state(&mut self, slot: usize, state: &SaveState, game: &Game) {
        self.update_slot_from_state(slot, state, game, Some(current_unix_secs()), true);
    }

    pub fn populate_from_existing_file(&mut self, slot: usize, state: &SaveState, game: &Game, path: &Path) {
        let already_known = self.slots.get(slot).map(|s| s.known).unwrap_or(false);
        let existing_ts = self.slots.get(slot).and_then(|s| s.saved_at_unix);
        let fallback_ts = if existing_ts.is_none() {
            file_mtime_unix(path)
        } else {
            None
        };
        let should_save = !already_known || fallback_ts.is_some();
        self.update_slot_from_state(slot, state, game, fallback_ts, should_save);
    }

    #[allow(dead_code)]
    pub fn populate_thumb_from_state(&mut self, slot: usize, state: &SaveState, game: &Game) {
        let already_known = self.slots.get(slot).map(|s| s.known).unwrap_or(false);
        self.update_slot_from_state(slot, state, game, None, !already_known);
    }

    fn update_slot_from_state(
        &mut self,
        slot: usize,
        state: &SaveState,
        game: &Game,
        new_timestamp: Option<i64>,
        persist_now: bool,
    ) {
        if slot >= self.slots.len() {
            return;
        }
        let (px, w, h) = state.screenshot_data();
        let room_id = state.room_id();
        let room_name = Self::resolve_room_name(game, room_id);
        let thumb = build_rle_thumbnail(px, w, h);

        let entry = &mut self.slots[slot];
        entry.known = true;
        entry.frame = state.replay().frame_count();
        entry.room_id = room_id;
        entry.room_name = room_name;
        if let Some(ts) = new_timestamp {
            entry.saved_at_unix = Some(ts);
        }
        entry.thumb = Some(thumb);
        entry.probed_disk = true;
        if persist_now {
            self.save();
        }
    }

    pub fn mark_probed(&mut self, slot: usize) {
        if let Some(entry) = self.slots.get_mut(slot) {
            entry.probed_disk = true;
        }
    }

    pub fn set_title_and_note(&mut self, slot: usize, title: String, note: String) {
        if let Some(entry) = self.slots.get_mut(slot) {
            entry.title = sanitize_meta_text(&title);
            entry.note = sanitize_meta_text(&note);
            self.save();
        }
    }

    #[allow(dead_code)]
    pub fn set_note(&mut self, slot: usize, note: String) {
        if let Some(entry) = self.slots.get_mut(slot) {
            entry.note = sanitize_meta_text(&note);
            self.save();
        }
    }

    pub fn set_card_view(&mut self, card_view: bool) {
        if self.card_view != card_view {
            self.card_view = card_view;
            self.save();
        }
    }
}

// Savestates window
pub struct SaveStateWindow {
    capacity: usize,
    cached_lang: Option<Language>,
    save_text: Vec<String>,
    load_text: Vec<String>,
    select_text: Vec<String>,
    edit_btn_text: Vec<String>,
    editing_slot: Option<usize>,
    title_buf: String,
    note_buf: String,
    open_meta_popup: bool,
    probe_cursor: usize,
}

impl Window for SaveStateWindow {
    fn name(&self) -> String {
        "Savestates".to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let low_end = info.client_settings.low_end_mode;
        if self.cached_lang != Some(lang) {
            self.cached_lang = Some(lang);
            let s = tr(lang, "Save", "Сохр.");
            let l = tr(lang, "Load", "Загр.");
            let sel = tr(lang, "Sel", "Выб");
            let edit = tr(lang, "Edit", "Изм.");
            for i in 0..self.capacity {
                self.save_text[i] = format!("{} {}###Save{}", s, i + 1, i + 1);
                self.load_text[i] = format!("{}###Load{}", l, i + 1);
                self.select_text[i] = format!("{}###Select{}", sel, i + 1);
                self.edit_btn_text[i] = format!("{}###EditBtn{}", edit, i + 1);
            }
        }

        let title = format!("{}###Savestates", tr(lang, "Savestates", "Сохранения"));
        info.frame
            .window(&title)
            .position([306.0, 8.0], imgui::Condition::FirstUseEver)
            .size([445.0, 520.0], imgui::Condition::FirstUseEver)
            .size_constraints([340.0, 260.0], [980.0, 1400.0])
            .build(|| {
                if info.keybind_pressed(Binding::SelectNext) {
                    let mut slot = info.config.quicksave_slot;
                    if slot == self.capacity - 1 {
                        slot = 0;
                    } else {
                        slot += 1;
                    }
                    while slot != info.config.quicksave_slot && !info.savestate_set_quicksave_slot(slot) {
                        if slot == self.capacity - 1 {
                            slot = 0;
                        } else {
                            slot += 1;
                        }
                    }
                }
                if info.keybind_pressed(Binding::SelectPrevious) {
                    let mut slot = info.config.quicksave_slot;
                    if slot == 0 {
                        slot = self.capacity - 1;
                    } else {
                        slot -= 1;
                    }
                    while slot != info.config.quicksave_slot && !info.savestate_set_quicksave_slot(slot) {
                        if slot == 0 {
                            slot = self.capacity - 1;
                        } else {
                            slot -= 1;
                        }
                    }
                }

                // Lazily backfill metadata, thumbnails, and file timestamps for at most 1 pre-existing save*.bin per frame
                for step in 0..self.capacity {
                    let idx = (self.probe_cursor + step) % self.capacity;
                    let exists = info.savestate_exists(idx);
                    let needs_probe = exists
                        && info
                            .savestate_meta
                            .slot(idx)
                            .map(|m| !m.probed_disk && (!m.known || m.thumb.is_none() || m.saved_at_unix.is_none()))
                            .unwrap_or(false);
                    if needs_probe {
                        info.savestate_meta.mark_probed(idx);
                        let slot_path = info.save_paths[idx].clone();
                        if idx == info.config.quicksave_slot && *info.startup_successful {
                            info.savestate_meta
                                .populate_from_existing_file(idx, info.savestate, info.game, &slot_path);
                        } else if let Some(st) = info.savestate_peek_slot(idx) {
                            info.savestate_meta
                                .populate_from_existing_file(idx, &st, info.game, &slot_path);
                        }
                        self.probe_cursor = (idx + 1) % self.capacity;
                        break;
                    }
                }

                // Compact top bar: Cards vs Compact toggle + occupied slot count
                let card_view = info.savestate_meta.card_view;
                let occupied_count = (0..self.capacity).filter(|&i| info.savestate_exists(i)).count();

                let cards_tok = card_view.then(|| info.frame.push_style_color(StyleColor::Button, [0.22, 0.52, 0.36, 1.0]));
                if info.frame.small_button(format!("{}###ss_mode_cards", tr(lang, "Cards", "Карточки"))) {
                    info.savestate_meta.set_card_view(true);
                }
                if let Some(t) = cards_tok {
                    t.end();
                }
                info.frame.same_line();
                let cmp_tok = (!card_view).then(|| info.frame.push_style_color(StyleColor::Button, [0.22, 0.52, 0.36, 1.0]));
                if info.frame.small_button(format!("{}###ss_mode_cmp", tr(lang, "Compact", "Компакт"))) {
                    info.savestate_meta.set_card_view(false);
                }
                if let Some(t) = cmp_tok {
                    t.end();
                }
                info.frame.same_line();
                info.frame.text_disabled(&format!(
                    "  {}: {}/{}",
                    tr(lang, "Used", "Занято"),
                    occupied_count,
                    self.capacity
                ));
                info.frame.separator();

                let card_view = info.savestate_meta.card_view;
                let (row_h, row_step) = if card_view { (74.0f32, 78.0f32) } else { (24.0f32, 26.0f32) };

                let win_pos = info.frame.window_pos();
                let win_size = info.frame.window_size();
                let win_w = win_size[0];
                let local_base_x = info.frame.window_content_region_min()[0];
                let content_min_x = win_pos[0] + local_base_x - 4.0;
                let content_max_x = (win_pos[0] + win_w - 6.0).max(content_min_x + 40.0);
                let list_start_local_y = info.frame.cursor_pos()[1];
                let list_start_screen_y = info.frame.cursor_screen_pos()[1];
                let vis_min_y = win_pos[1] - 90.0;
                let vis_max_y = win_pos[1] + win_size[1] + 90.0;
                let mouse_pos = info.frame.io().mouse_pos;
                let win_hovered = info.frame.is_window_hovered();

                let mut hovered_slot: Option<usize> = None;

                for i in 0..self.capacity {
                    let row_top = list_start_screen_y + (i as f32) * row_step;
                    let row_bot = row_top + row_h;
                    let y_local = list_start_local_y + (i as f32) * row_step;
                    let exists = info.savestate_exists(i);
                    let row_visible = row_bot >= vis_min_y && row_top <= vis_max_y;

                    let meta_opt = info.savestate_meta.slot(i).cloned();
                    let dt_str = if exists {
                        meta_opt
                            .as_ref()
                            .and_then(|m| m.saved_at_unix)
                            .map(|ts| format_local_datetime(ts, false))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let dt_width = if !dt_str.is_empty() {
                        info.frame.calc_text_size(&dt_str)[0]
                    } else {
                        0.0
                    };

                    if row_visible {
                        let dl = info.frame.get_window_draw_list();
                        if i == info.config.quicksave_slot {
                            dl.add_rect(
                                [content_min_x, row_top],
                                [content_max_x, row_bot],
                                ImColor32::from_rgba(26, 96, 52, 225),
                            )
                            .filled(true)
                            .rounding(4.0)
                            .build();
                            dl.add_rect(
                                [content_min_x, row_top],
                                [content_max_x, row_bot],
                                ImColor32::from_rgba(88, 210, 128, 175),
                            )
                            .rounding(4.0)
                            .thickness(1.0)
                            .build();
                        } else if i % 2 == 1 {
                            dl.add_rect(
                                [content_min_x, row_top],
                                [content_max_x, row_bot],
                                ImColor32::from_rgba(255, 255, 255, 14),
                            )
                            .filled(true)
                            .rounding(4.0)
                            .build();
                        } else if card_view {
                            dl.add_rect(
                                [content_min_x, row_top],
                                [content_max_x, row_bot],
                                ImColor32::from_rgba(255, 255, 255, 7),
                            )
                            .filled(true)
                            .rounding(4.0)
                            .build();
                        }
                    }

                    if card_view {
                        let thumb_w = 80.0f32;
                        let thumb_h = 60.0f32;
                        let thumb_origin = [content_min_x + 6.0, row_top + 7.0];

                        if row_visible {
                            let dl = info.frame.get_window_draw_list();
                            if exists {
                                let border = if i == info.config.quicksave_slot {
                                    ImColor32::from_rgba(120, 235, 160, 210)
                                } else {
                                    ImColor32::from_rgba(125, 145, 175, 170)
                                };
                                let spans = meta_opt.as_ref().and_then(|m| m.thumb.as_deref()).unwrap_or(&[]);
                                draw_rle_thumbnail(&dl, thumb_origin, thumb_w, thumb_h, spans, border, low_end);
                                if spans.is_empty() {
                                    dl.add_text(
                                        [thumb_origin[0] + 30.0, thumb_origin[1] + 22.0],
                                        ImColor32::from_rgba(160, 175, 195, 200),
                                        "...",
                                    );
                                }
                            } else {
                                dl.add_rect(
                                    thumb_origin,
                                    [thumb_origin[0] + thumb_w, thumb_origin[1] + thumb_h],
                                    ImColor32::from_rgba(18, 21, 28, 170),
                                )
                                .filled(true)
                                .rounding(3.0)
                                .build();
                                dl.add_rect(
                                    thumb_origin,
                                    [thumb_origin[0] + thumb_w, thumb_origin[1] + thumb_h],
                                    ImColor32::from_rgba(90, 100, 118, 120),
                                )
                                .rounding(3.0)
                                .thickness(1.0)
                                .build();
                                dl.add_text(
                                    [thumb_origin[0] + 28.0, thumb_origin[1] + 22.0],
                                    ImColor32::from_rgba(120, 130, 148, 175),
                                    &format!("#{}", i + 1),
                                );
                            }
                        }

                        let right_local_x = local_base_x + 90.0;
                        let right_screen_x = win_pos[0] + right_local_x;

                        if row_visible {
                            let dl = info.frame.get_window_draw_list();
                            let qs_tag = if i == info.config.quicksave_slot { " [QS]" } else { "" };

                            // Line 1: #N + Title (or room name / Empty) on left, Date/Time on right
                            let (line1_text, line1_col) = if let Some(meta) = &meta_opt {
                                if !meta.title.is_empty() {
                                    (
                                        format!("#{}{}: {}", i + 1, qs_tag, meta.title),
                                        ImColor32::from_rgba(255, 228, 130, 255),
                                    )
                                } else if exists && meta.known {
                                    (
                                        format!("#{}{}: {}", i + 1, qs_tag, meta.room_name),
                                        ImColor32::from_rgba(232, 240, 250, 250),
                                    )
                                } else if exists {
                                    (
                                        format!("#{}{}: {}", i + 1, qs_tag, tr(lang, "Saved", "Сохранено")),
                                        ImColor32::from_rgba(220, 232, 244, 235),
                                    )
                                } else {
                                    (
                                        format!("#{}{}: {}", i + 1, qs_tag, tr(lang, "Empty", "Пусто")),
                                        ImColor32::from_rgba(148, 156, 170, 175),
                                    )
                                }
                            } else {
                                (
                                    format!("#{}{}", i + 1, qs_tag),
                                    ImColor32::from_rgba(148, 156, 170, 175),
                                )
                            };

                            let dt_reserve = if dt_width > 0.0 { dt_width + 12.0 } else { 6.0 };
                            let line1_clip_max_x = (content_max_x - dt_reserve).max(right_screen_x + 20.0);
                            dl.with_clip_rect_intersect(
                                [right_screen_x, row_top],
                                [line1_clip_max_x, row_top + 20.0],
                                || {
                                    dl.add_text([right_screen_x, row_top + 4.0], line1_col, &line1_text);
                                },
                            );

                            if !dt_str.is_empty() {
                                let dt_x = (content_max_x - dt_width - 6.0).max(right_screen_x);
                                dl.with_clip_rect_intersect(
                                    [right_screen_x, row_top],
                                    [content_max_x - 4.0, row_top + 20.0],
                                    || {
                                        dl.add_text(
                                            [dt_x, row_top + 4.0],
                                            ImColor32::from_rgba(165, 205, 240, 235),
                                            &dt_str,
                                        );
                                    },
                                );
                            }

                            // Line 2: Frame + Room
                            let line2_text = if let Some(meta) = &meta_opt {
                                if exists && meta.known {
                                    format!(
                                        "{}: {}  |  {}",
                                        tr(lang, "Frame", "Кадр"),
                                        meta.frame,
                                        meta.room_name
                                    )
                                } else if exists {
                                    tr(lang, "Saved (loading metadata...)", "Сохранено (чтение данных...)").to_owned()
                                } else {
                                    tr(lang, "Empty slot", "Пустой слот").to_owned()
                                }
                            } else {
                                String::new()
                            };
                            if !line2_text.is_empty() {
                                let line2_col = if exists {
                                    ImColor32::from_rgba(185, 228, 205, 240)
                                } else {
                                    ImColor32::from_rgba(135, 144, 158, 160)
                                };
                                dl.with_clip_rect_intersect(
                                    [right_screen_x, row_top + 18.0],
                                    [content_max_x - 4.0, row_top + 36.0],
                                    || {
                                        dl.add_text([right_screen_x, row_top + 20.0], line2_col, &line2_text);
                                    },
                                );
                            }

                            // Line 3: Note
                            if let Some(meta) = &meta_opt {
                                if !meta.note.is_empty() {
                                    dl.with_clip_rect_intersect(
                                        [right_screen_x, row_top + 33.0],
                                        [content_max_x - 4.0, row_top + 51.0],
                                        || {
                                            dl.add_text(
                                                [right_screen_x, row_top + 35.0],
                                                ImColor32::from_rgba(248, 218, 128, 245),
                                                &meta.note,
                                            );
                                        },
                                    );
                                }
                            }
                        }

                        // Line 4: Action buttons
                        let btn_y = y_local + 51.0;
                        let button_color = info.frame.push_style_color(StyleColor::Button, [0.98, 0.59, 0.26, 0.42]);
                        let button_hovered_color =
                            info.frame.push_style_color(StyleColor::ButtonHovered, [0.98, 0.59, 0.26, 1.0]);
                        let button_active_color =
                            info.frame.push_style_color(StyleColor::ButtonActive, [0.98, 0.53, 0.06, 1.0]);

                        if info
                            .frame
                            .button_with_size_and_pos(&self.save_text[i], Vec2(56.0, 20.0), Vec2(right_local_x, btn_y))
                            && *info.game_running
                        {
                            info.savestate_save(i);
                        }
                        let mut row_item_hovered = info.frame.is_item_hovered();

                        button_active_color.end();
                        button_hovered_color.end();
                        button_color.end();

                        let mut next_btn_x = right_local_x + 60.0;
                        if exists {
                            if info
                                .frame
                                .button_with_size_and_pos(&self.load_text[i], Vec2(48.0, 20.0), Vec2(next_btn_x, btn_y))
                                && *info.startup_successful
                            {
                                info.savestate_load(i);
                            }
                            row_item_hovered |= info.frame.is_item_hovered();
                            next_btn_x += 52.0;

                            let sel_active = info.config.quicksave_slot == i;
                            let sel_tok = sel_active
                                .then(|| info.frame.push_style_color(StyleColor::Button, [0.22, 0.58, 0.34, 1.0]));
                            if info
                                .frame
                                .button_with_size_and_pos(&self.select_text[i], Vec2(36.0, 20.0), Vec2(next_btn_x, btn_y))
                                && !sel_active
                            {
                                info.savestate_set_quicksave_slot(i);
                            }
                            row_item_hovered |= info.frame.is_item_hovered();
                            if let Some(t) = sel_tok {
                                t.end();
                            }
                            next_btn_x += 40.0;
                        }

                        if info
                            .frame
                            .button_with_size_and_pos(&self.edit_btn_text[i], Vec2(46.0, 20.0), Vec2(next_btn_x, btn_y))
                        {
                            self.editing_slot = Some(i);
                            self.title_buf = meta_opt.as_ref().map(|m| m.title.clone()).unwrap_or_default();
                            self.note_buf = meta_opt.as_ref().map(|m| m.note.clone()).unwrap_or_default();
                            self.open_meta_popup = true;
                        }
                        row_item_hovered |= info.frame.is_item_hovered();

                        let mouse_in_row = win_hovered
                            && mouse_pos[0] >= content_min_x
                            && mouse_pos[0] <= content_max_x
                            && mouse_pos[1] >= row_top
                            && mouse_pos[1] < row_bot;
                        if exists && (row_item_hovered || mouse_in_row) {
                            hovered_slot = Some(i);
                        }
                    } else {
                        // Compact view with mini inline thumbnail, buttons, frame, date/time, title & note
                        let mini_w = 28.0f32;
                        let mini_h = 21.0f32;
                        let mini_origin = [win_pos[0] + local_base_x, row_top + 1.5];
                        if row_visible {
                            let dl = info.frame.get_window_draw_list();
                            if exists {
                                let spans = meta_opt.as_ref().and_then(|m| m.thumb.as_deref()).unwrap_or(&[]);
                                draw_rle_thumbnail(
                                    &dl,
                                    mini_origin,
                                    mini_w,
                                    mini_h,
                                    spans,
                                    ImColor32::from_rgba(120, 140, 170, 165),
                                    low_end,
                                );
                            } else {
                                dl.add_rect(
                                    mini_origin,
                                    [mini_origin[0] + mini_w, mini_origin[1] + mini_h],
                                    ImColor32::from_rgba(20, 23, 30, 150),
                                )
                                .filled(true)
                                .build();
                                dl.add_rect(
                                    mini_origin,
                                    [mini_origin[0] + mini_w, mini_origin[1] + mini_h],
                                    ImColor32::from_rgba(85, 95, 112, 110),
                                )
                                .build();
                            }
                        }

                        let btn_y = y_local + 2.0;
                        let mut bx = local_base_x + 32.0;

                        let button_color = info.frame.push_style_color(StyleColor::Button, [0.98, 0.59, 0.26, 0.42]);
                        let button_hovered_color =
                            info.frame.push_style_color(StyleColor::ButtonHovered, [0.98, 0.59, 0.26, 1.0]);
                        let button_active_color =
                            info.frame.push_style_color(StyleColor::ButtonActive, [0.98, 0.53, 0.06, 1.0]);

                        if info
                            .frame
                            .button_with_size_and_pos(&self.save_text[i], Vec2(52.0, 20.0), Vec2(bx, btn_y))
                            && *info.game_running
                        {
                            info.savestate_save(i);
                        }
                        let mut row_item_hovered = info.frame.is_item_hovered();

                        button_active_color.end();
                        button_hovered_color.end();
                        button_color.end();
                        bx += 55.0;

                        if exists {
                            if info
                                .frame
                                .button_with_size_and_pos(&self.load_text[i], Vec2(44.0, 20.0), Vec2(bx, btn_y))
                                && *info.startup_successful
                            {
                                info.savestate_load(i);
                            }
                            row_item_hovered |= info.frame.is_item_hovered();
                            bx += 47.0;

                            let sel_active = info.config.quicksave_slot == i;
                            let sel_tok = sel_active
                                .then(|| info.frame.push_style_color(StyleColor::Button, [0.22, 0.58, 0.34, 1.0]));
                            if info
                                .frame
                                .button_with_size_and_pos(&self.select_text[i], Vec2(32.0, 20.0), Vec2(bx, btn_y))
                                && !sel_active
                            {
                                info.savestate_set_quicksave_slot(i);
                            }
                            row_item_hovered |= info.frame.is_item_hovered();
                            if let Some(t) = sel_tok {
                                t.end();
                            }
                            bx += 35.0;
                        }

                        if info
                            .frame
                            .button_with_size_and_pos(&self.edit_btn_text[i], Vec2(42.0, 20.0), Vec2(bx, btn_y))
                        {
                            self.editing_slot = Some(i);
                            self.title_buf = meta_opt.as_ref().map(|m| m.title.clone()).unwrap_or_default();
                            self.note_buf = meta_opt.as_ref().map(|m| m.note.clone()).unwrap_or_default();
                            self.open_meta_popup = true;
                        }
                        row_item_hovered |= info.frame.is_item_hovered();
                        bx += 46.0;

                        if row_visible {
                            let mut parts: Vec<String> = Vec::new();
                            if let Some(meta) = &meta_opt {
                                if !meta.title.is_empty() {
                                    parts.push(format!("[{}]", meta.title));
                                }
                                if exists && meta.known {
                                    parts.push(format!("f{}", meta.frame));
                                    if !dt_str.is_empty() {
                                        parts.push(dt_str.clone());
                                    }
                                    parts.push(meta.room_name.clone());
                                } else if exists {
                                    if !dt_str.is_empty() {
                                        parts.push(dt_str.clone());
                                    } else {
                                        parts.push(tr(lang, "Saved", "Сохр.").to_owned());
                                    }
                                }
                                if !meta.note.is_empty() {
                                    parts.push(format!("- {}", meta.note));
                                }
                            }
                            let summary = if parts.is_empty() {
                                if exists {
                                    tr(lang, "Saved", "Сохр.").to_owned()
                                } else {
                                    "-".to_owned()
                                }
                            } else {
                                parts.join(" ")
                            };

                            let tx = win_pos[0] + bx;
                            let ty = row_top + 4.0;
                            let col = if exists {
                                let has_custom = meta_opt
                                    .as_ref()
                                    .map(|m| !m.title.is_empty() || !m.note.is_empty())
                                    .unwrap_or(false);
                                if has_custom {
                                    ImColor32::from_rgba(252, 224, 128, 255)
                                } else {
                                    ImColor32::from_rgba(220, 232, 244, 240)
                                }
                            } else {
                                ImColor32::from_rgba(155, 165, 178, 170)
                            };
                            let dl = info.frame.get_window_draw_list();
                            dl.with_clip_rect_intersect([tx, row_top], [content_max_x - 2.0, row_bot], || {
                                dl.add_text([tx, ty], col, &summary);
                            });
                        }

                        let mouse_in_row = win_hovered
                            && mouse_pos[0] >= content_min_x
                            && mouse_pos[0] <= content_max_x
                            && mouse_pos[1] >= row_top
                            && mouse_pos[1] < row_bot;
                        if exists && (row_item_hovered || mouse_in_row) {
                            hovered_slot = Some(i);
                        }
                    }
                }

                // Reserve full vertical height so scrolling works reliably when window is compact
                let total_h = (self.capacity as f32) * row_step;
                info.frame.set_cursor_pos([4.0, list_start_local_y + total_h]);
                info.frame.dummy([1.0, 2.0]);

                if self.open_meta_popup {
                    info.frame.open_popup("##ss_meta_popup");
                    self.open_meta_popup = false;
                }

                let mut meta_popup_visible = false;
                info.frame.popup("##ss_meta_popup", || {
                    meta_popup_visible = true;
                    if let Some(slot_idx) = self.editing_slot {
                        info.frame.text_colored(
                            [0.68, 0.88, 1.0, 1.0],
                            &format!(
                                "{} #{} — {}",
                                tr(lang, "Savestate", "Слот"),
                                slot_idx + 1,
                                tr(lang, "Title & Note", "Титул и заметка")
                            ),
                        );
                        info.frame.separator();

                        info.frame.text(tr(lang, "Title:", "Титул (название):"));
                        info.frame.set_next_item_width(280.0);
                        let sub_title = info
                            .frame
                            .input_text("##ss_title_input", &mut self.title_buf)
                            .enter_returns_true(true)
                            .build();

                        info.frame.text(tr(lang, "Note:", "Заметка:"));
                        info.frame.set_next_item_width(280.0);
                        let sub_note = info
                            .frame
                            .input_text("##ss_note_input", &mut self.note_buf)
                            .enter_returns_true(true)
                            .build();

                        if sub_title
                            || sub_note
                            || info.frame.button_with_size(
                                format!("{}###ss_meta_ok", tr(lang, "Save", "Сохранить")),
                                [88.0, 22.0],
                            )
                        {
                            info.savestate_meta
                                .set_title_and_note(slot_idx, self.title_buf.clone(), self.note_buf.clone());
                            self.editing_slot = None;
                            info.frame.close_current_popup();
                        }
                        info.frame.same_line();
                        if info.frame.button_with_size(
                            format!("{}###ss_meta_clr", tr(lang, "Clear", "Очистить")),
                            [88.0, 22.0],
                        ) {
                            self.title_buf.clear();
                            self.note_buf.clear();
                            info.savestate_meta
                                .set_title_and_note(slot_idx, String::new(), String::new());
                            self.editing_slot = None;
                            info.frame.close_current_popup();
                        }
                        info.frame.same_line();
                        if info.frame.button_with_size(
                            format!("{}###ss_meta_can", tr(lang, "Cancel", "Отмена")),
                            [88.0, 22.0],
                        ) || info.frame.is_key_pressed(imgui::Key::Escape)
                        {
                            self.editing_slot = None;
                            info.frame.close_current_popup();
                        }
                    }
                });

                if !meta_popup_visible {
                    if let Some(slot_idx) = hovered_slot {
                        let needs_thumb = info
                            .savestate_meta
                            .slot(slot_idx)
                            .map(|m| m.thumb.is_none() || m.saved_at_unix.is_none())
                            .unwrap_or(false);
                        if needs_thumb {
                            let slot_path = info.save_paths[slot_idx].clone();
                            if slot_idx == info.config.quicksave_slot && *info.startup_successful {
                                info.savestate_meta
                                    .populate_from_existing_file(slot_idx, info.savestate, info.game, &slot_path);
                            } else if let Some(st) = info.savestate_peek_slot(slot_idx) {
                                info.savestate_meta
                                    .populate_from_existing_file(slot_idx, &st, info.game, &slot_path);
                            }
                        }

                        if let Some(meta) = info.savestate_meta.slot(slot_idx).cloned() {
                            info.frame.tooltip(|| {
                                let qs_badge = if slot_idx == info.config.quicksave_slot {
                                    tr(lang, " [Quicksave]", " [Быстрый слот]")
                                } else {
                                    ""
                                };
                                info.frame.text_colored(
                                    [0.68, 0.88, 1.0, 1.0],
                                    &format!("Slot #{}{}", slot_idx + 1, qs_badge),
                                );
                                if !meta.title.is_empty() {
                                    info.frame.text_colored(
                                        [1.0, 0.88, 0.45, 1.0],
                                        &format!("{}: {}", tr(lang, "Title", "Титул"), meta.title),
                                    );
                                }
                                if meta.known {
                                    info.frame.text(&format!(
                                        "{}: {}  |  {}: {} (#{})",
                                        tr(lang, "Frame", "Кадр"),
                                        meta.frame,
                                        tr(lang, "Room", "Комната"),
                                        meta.room_name,
                                        meta.room_id
                                    ));
                                }
                                if let Some(ts) = meta.saved_at_unix {
                                    info.frame.text_colored(
                                        [0.68, 0.84, 0.96, 1.0],
                                        &format!(
                                            "{}: {}",
                                            tr(lang, "Saved", "Сохранено"),
                                            format_local_datetime(ts, true)
                                        ),
                                    );
                                }
                                if !meta.note.is_empty() {
                                    info.frame.text_colored(
                                        [0.98, 0.86, 0.45, 1.0],
                                        &format!("{}: {}", tr(lang, "Note", "Заметка"), meta.note),
                                    );
                                }
                                if let Some(spans) = &meta.thumb {
                                    if !spans.is_empty() {
                                        let preview_w = (THUMB_W * 2) as f32;
                                        let preview_h = (THUMB_H * 2) as f32;
                                        let origin = info.frame.cursor_screen_pos();
                                        info.frame.dummy([preview_w, preview_h]);
                                        let dl = info.frame.get_window_draw_list();
                                        draw_rle_thumbnail(
                                            &dl,
                                            origin,
                                            preview_w,
                                            preview_h,
                                            spans,
                                            ImColor32::from_rgba(140, 175, 215, 210),
                                            false,
                                        );
                                    }
                                }
                            });
                        }
                    }
                }
            });
    }

    fn is_open(&self) -> bool {
        true
    }
}

impl SaveStateWindow {
    pub fn new(capacity: usize) -> Self {
        SaveStateWindow {
            capacity,
            cached_lang: None,
            save_text: (0..capacity).map(|i| format!("Save {}###Save{}", i + 1, i + 1)).collect(),
            load_text: (0..capacity).map(|i| format!("Load###Load{}", i + 1)).collect(),
            select_text: (0..capacity).map(|i| format!("Sel###Select{}", i + 1)).collect(),
            edit_btn_text: (0..capacity).map(|i| format!("Edit###EditBtn{}", i + 1)).collect(),
            editing_slot: None,
            title_buf: String::new(),
            note_buf: String::new(),
            open_meta_popup: false,
            probe_cursor: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rle_thumbnail_compresses_uniform_rows_and_handles_empty() {
        assert!(build_rle_thumbnail(&[], 0, 0).is_empty());
        assert!(build_rle_thumbnail(&[0; 12], 10, 10).is_empty());

        let w = 16u32;
        let h = 16u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if x < w / 2 {
                    pixels[idx] = 40;
                    pixels[idx + 1] = 120;
                    pixels[idx + 2] = 220;
                    pixels[idx + 3] = 255;
                } else {
                    pixels[idx] = 200;
                    pixels[idx + 1] = 40;
                    pixels[idx + 2] = 60;
                    pixels[idx + 3] = 255;
                }
            }
        }
        let spans = build_rle_thumbnail(&pixels, w, h);
        // 2 uniform color halves per row * 72 rows = 144 spans
        assert_eq!(spans.len(), (THUMB_H * 2) as usize);
        assert_eq!(spans[0].x0, 0);
        assert_eq!(spans[0].x1, (THUMB_W / 2) as u8);
        assert_eq!(spans[1].x0, (THUMB_W / 2) as u8);
        assert_eq!(spans[1].x1, THUMB_W as u8);
    }

    #[test]
    fn savestate_meta_ini_roundtrip_preserves_title_notes_timestamp_and_view_mode() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_ssmeta_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut store = SaveStateMetaStore::load_or_default(&dir, 4, true);
        assert!(store.card_view);
        store.slots[1].known = true;
        store.slots[1].frame = 1234;
        store.slots[1].room_id = 7;
        store.slots[1].room_name = "rStageBoss".to_owned();
        store.slots[1].saved_at_unix = Some(1_733_160_000);
        store.set_card_view(false);
        store.set_title_and_note(1, "Phase 2 Entry\nFast".to_owned(), "Перед 2 фазой\nтест".to_owned());

        let reloaded = SaveStateMetaStore::load_or_default(&dir, 4, true);
        assert!(!reloaded.card_view);
        let s1 = reloaded.slot(1).unwrap();
        assert!(s1.known);
        assert_eq!(s1.frame, 1234);
        assert_eq!(s1.room_id, 7);
        assert_eq!(s1.room_name, "rStageBoss");
        assert_eq!(s1.saved_at_unix, Some(1_733_160_000));
        assert_eq!(s1.title, "Phase 2 Entry Fast");
        assert_eq!(s1.note, "Перед 2 фазой тест");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_local_datetime_formats_with_and_without_seconds() {
        let full = format_local_datetime(0, true);
        assert_eq!(full.len(), 19);
        assert_eq!(&full[2..3], ".");
        assert_eq!(&full[5..6], ".");
        assert_eq!(&full[10..11], " ");
        assert_eq!(&full[13..14], ":");
        assert_eq!(&full[16..17], ":");

        let short = format_local_datetime(0, false);
        assert_eq!(short.len(), 14);
        assert_eq!(&short[2..3], ".");
        assert_eq!(&short[5..6], ".");
        assert_eq!(&short[8..9], " ");
        assert_eq!(&short[11..12], ":");
    }
}

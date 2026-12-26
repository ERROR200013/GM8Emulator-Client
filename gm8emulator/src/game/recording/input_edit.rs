use crate::{
    client_settings::{tr, Language},
    game::{
        recording::{
            keybinds::Binding,
            record_settings::GameKeySlot,
            window::{EmulatorContext, FrameStepperRequest, Openable, Window},
            window_trick::MAX_WINDOW_TRICK_MS,
            KeyState,
        },
        replay::{FrameRng, Input, Replay},
    },
    imgui_utils::*,
    input::{self, Button},
};

use super::popup_dialog::{string_input::RNGSelect, Dialog, DialogState};
use imgui::*;
use ramen::input::Key as RamenKey;

/// Dear ImGui hard cap (`IMGUI_TABLE_MAX_COLUMNS == 64`), minus `ADDITIONAL_COLUMNS` (`4`).
const MAX_KEY_COLUMNS: usize = 60;

#[derive(PartialEq, Eq)]
enum MouseSelection {
    None,
    Left,
    Right,
    Fixed,
}

#[derive(PartialEq, Eq, Copy, Clone)]
enum TableColor {
    DISABLED,
    CURRENT,
    SELECTED,
    DEFAULT,
    NONE,
}

/// Computes the expected baseline `current_time` (in nanoseconds) immediately before applying
/// `frame_idx`'s own `new_time` (accounting for any prior frames that jumped the clock).
pub fn estimate_frame_base_clock_nanos(replay: &Replay, frame_idx: usize, room_fps: u32) -> u128 {
    let step_ns = 1_000_000_000u128 / u128::from(room_fps.max(1));
    let mut clock = replay.start_time;
    let limit = frame_idx.min(replay.frame_count());
    for f in 0..limit {
        if let Some(fr) = replay.get_frame(f) {
            if let Some(t) = fr.new_time {
                clock = t;
            }
        }
        clock = clock.saturating_add(step_ns);
    }
    clock
}

/// Returns the Window Trick clock jump duration (in milliseconds) for `frame_idx`, if `new_time` is set.
pub fn frame_window_trick_delta_ms(replay: &Replay, frame_idx: usize, room_fps: u32) -> Option<u64> {
    let target = replay.get_frame(frame_idx)?.new_time?;
    let base = estimate_frame_base_clock_nanos(replay, frame_idx, room_fps);
    Some((target.saturating_sub(base) / 1_000_000) as u64)
}

/// Computes cached `Option<delta_ms>` for every frame in `0..replay.frame_count()` in O(N) time.
pub fn compute_all_wt_deltas(replay: &Replay, room_fps: u32) -> Vec<Option<u64>> {
    let total = replay.frame_count();
    let step_ns = 1_000_000_000u128 / u128::from(room_fps.max(1));
    let mut clock = replay.start_time;
    let mut out = Vec::with_capacity(total);
    for f in 0..total {
        if let Some(fr) = replay.get_frame(f) {
            if let Some(t) = fr.new_time {
                let delta = (t.saturating_sub(clock) / 1_000_000) as u64;
                out.push(Some(delta));
                clock = t;
            } else {
                out.push(None);
            }
        } else {
            out.push(None);
        }
        clock = clock.saturating_add(step_ns);
    }
    out
}

/// Sets or clears (`delta_ms == 0`) Window Trick `new_time` on `frame_idx`, shifting any subsequent
/// `new_time` frames by the same clock offset so downstream Window Tricks keep their relative delta.
pub fn set_frame_window_trick_delta_ms(
    replay: &mut Replay,
    frame_idx: usize,
    delta_ms: u64,
    room_fps: u32,
) -> bool {
    let total = replay.frame_count();
    if frame_idx >= total {
        return false;
    }
    let base = estimate_frame_base_clock_nanos(replay, frame_idx, room_fps);
    let old_effective = replay.get_frame(frame_idx).and_then(|f| f.new_time).unwrap_or(base);
    let new_effective = if delta_ms == 0 {
        base
    } else {
        base.saturating_add(u128::from(delta_ms).saturating_mul(1_000_000))
    };

    if let Some(fr) = replay.get_frame_mut(frame_idx) {
        fr.new_time = if delta_ms == 0 { None } else { Some(new_effective) };
    }

    if new_effective != old_effective {
        let forward = new_effective > old_effective;
        let mag = new_effective.abs_diff(old_effective);
        for k in (frame_idx + 1)..total {
            if let Some(fr) = replay.get_frame_mut(k) {
                if let Some(tk) = fr.new_time {
                    fr.new_time = Some(if forward {
                        tk.saturating_add(mag)
                    } else {
                        tk.saturating_sub(mag)
                    });
                }
            }
        }
    }
    true
}

/// Compact display formatter for the `WT` table column.
pub fn format_wt_cell(delta_ms: u64) -> String {
    if delta_ms >= 1000 && delta_ms % 100 == 0 {
        format!("+{:.1}s", delta_ms as f64 / 1000.0)
    } else {
        format!("+{}ms", delta_ms)
    }
}

pub struct InputEditWindow {
    is_open: bool,
    updated: bool,
    keys: Vec<u8>,
    pinned_keys: Vec<u8>,
    states: Vec<Vec<KeyState>>,
    wt_deltas: Vec<Option<u64>>,
    last_frame: usize,
    last_replay_len: usize,
    last_replay_rev: u64,
    last_room_fps: u32,
    scroll_y: f32,
    hovered_text: Option<&'static str>,
    scroll_to_current_frame: bool,

    setting_mouse_pos_for_frame: Option<usize>,
    setting_mouse_pos_end_frame: Option<usize>,
    single_frame_mouse: bool,

    auto_sync_past_edits: bool,
    dirty_from_frame: Option<usize>,

    is_selecting: MouseSelection,
    selection_column: Option<usize>,
    selection_start_index: usize,
    selection_end_index: usize,

    context_menu: bool,
    /// The indices for the context menu. First value contains the frame, second value is the column that was clicked on, if it existed
    context_menu_indices: (usize, Option<usize>),
    context_menu_keystate: KeyState,

    open_wt_popup: bool,
    wt_edit_range: Option<(usize, usize)>,
    wt_edit_delta_ms: i32,
    wt_edit_input_action: u8,

    open_add_key_popup: bool,

    open_seg_opt_popup: bool,
    seg_opt_start: i32,
    seg_opt_end: i32,

    open_gz_popup: bool,

    rng_select: RNGSelect,
}

struct RowColorStack<'a> {
    ui: &'a Ui,
    row_color: Option<ColorStackToken<'a>>,
    row_color_alt: Option<ColorStackToken<'a>>,

    last_table_color: TableColor,
}

impl RowColorStack<'_> {
    fn new(ui: &Ui) -> RowColorStack<'_> {
        RowColorStack {
            ui,
            row_color: None,
            row_color_alt: None,
            last_table_color: TableColor::NONE,
        }
    }

    fn drop_current_colors(&mut self) {
        if let Some(alt_color) = std::mem::take(&mut self.row_color_alt) {
            alt_color.end();
        }
        if let Some(color) = std::mem::take(&mut self.row_color) {
            color.end();
        }
    }

    /// Sets the row color and alternative row color.
    pub fn set_table_colors(&mut self, color: [f32; 4], color_alt: [f32; 4]) {
        self.drop_current_colors();
        self.row_color = Some(self.ui.push_style_color(StyleColor::TableRowBg, color));
        self.row_color_alt = Some(self.ui.push_style_color(StyleColor::TableRowBgAlt, color_alt));
    }

    pub fn set_table_color(&mut self, color: TableColor) {
        if self.last_table_color != color {
            self.last_table_color = color;
            match color {
                TableColor::NONE => {},
                TableColor::DISABLED => self.set_table_colors(BGCOLOR_DISABLED, BGCOLOR_DISABLED_ALT),
                TableColor::SELECTED => self.set_table_colors(BGCOLOR_SELECTED, BGCOLOR_SELECTED_ALT),
                TableColor::CURRENT => self.set_table_colors(BGCOLOR_CURRENT, BGCOLOR_CURRENT_ALT),
                TableColor::DEFAULT => {
                    self.drop_current_colors();
                },
            }
        }
    }

    fn end(self) {
        // Left empty for drop
    }
}

impl Drop for RowColorStack<'_> {
    fn drop(&mut self) {
        self.drop_current_colors();
    }
}

const INPUT_TABLE_WIDTH: f32 = 50.0;
const INPUT_TABLE_WT_WIDTH: f32 = 66.0;
const INPUT_TABLE_RNG_WIDTH: f32 = INPUT_TABLE_WIDTH * 1.5;
const INPUT_TABLE_MOUSE_WIDTH: f32 = INPUT_TABLE_WIDTH * 1.5;
const INPUT_TABLE_HEIGHT: f32 = 20.0;
const INPUT_TABLE_YPOS: f32 = 70.0;
const TABLE_PADDING: f32 = 2.0;
const TOTAL_INPUT_TABLE_HEIGHT: f32 = INPUT_TABLE_HEIGHT + TABLE_PADDING * 2.0; // total height = table height + top padding + bottom padding
const TABLE_CLIPPING: f32 = TOTAL_INPUT_TABLE_HEIGHT * 2.0; // draw 2 elements above and below the visible region

macro_rules! rgb {
    ($r:expr, $g:expr, $b:expr) => {
        // create rgb value with 0.5 alpha
        [($r as f32) / 255.0, ($g as f32) / 255.0, ($b as f32) / 255.0, 0.5]
    };
}
const BGCOLOR_CURRENT: [f32; 4] = rgb!(145, 210, 145);
const BGCOLOR_CURRENT_ALT: [f32; 4] = rgb!(120, 165, 121);
const BGCOLOR_DISABLED: [f32; 4] = rgb!(150, 155, 175);
const BGCOLOR_DISABLED_ALT: [f32; 4] = rgb!(128, 132, 150);
const BGCOLOR_SELECTED: [f32; 4] = rgb!(244, 231, 90);
const BGCOLOR_SELECTED_ALT: [f32; 4] = rgb!(232, 223, 127);

const QUICK_ADD_KEYS: [(&str, RamenKey); 12] = [
    ("Shift", RamenKey::LeftShift),
    ("Z", RamenKey::Z),
    ("Left", RamenKey::LeftArrow),
    ("Right", RamenKey::RightArrow),
    ("Up", RamenKey::UpArrow),
    ("Down", RamenKey::DownArrow),
    ("R", RamenKey::R),
    ("F2", RamenKey::F2),
    ("X", RamenKey::X),
    ("Space", RamenKey::Space),
    ("Enter", RamenKey::Return),
    ("Esc", RamenKey::Escape),
];

impl Window for InputEditWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        Some(super::WindowKind::InputEditor)
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let cur_len = info.replay.frame_count();
        let cur_rev = *info.replay_edit_rev;
        let room_fps = info.game.room.speed.max(1);
        if !self.updated
            || self.last_frame != info.config.current_frame
            || self.last_replay_len != cur_len
            || self.last_replay_rev != cur_rev
            || self.last_room_fps != room_fps
        {
            let frame_changed = self.last_frame != info.config.current_frame;
            self.updated = true;
            self.last_frame = info.config.current_frame;
            self.last_replay_len = cur_len;
            self.last_replay_rev = cur_rev;
            self.last_room_fps = room_fps;
            if frame_changed && info.pending_seek_progress.is_none() {
                self.scroll_to_current_frame = true;
            }
            self.update_keys(info.replay, room_fps);
        }

        if self.setting_mouse_pos_for_frame.is_some() && !*info.setting_mouse_pos {
            let frame = self.setting_mouse_pos_for_frame.unwrap();
            if frame < info.replay.frame_count() {
                let new_mouse_pos = info.new_mouse_pos.take().unwrap_or_else(|| {
                    if frame == 0 {
                        (0, 0)
                    } else {
                        let replay_frame = info.replay.get_frame(frame - 1).unwrap();
                        (replay_frame.mouse_x, replay_frame.mouse_y)
                    }
                });
                self.update_mouse_position_for_frame(
                    frame,
                    self.setting_mouse_pos_end_frame,
                    new_mouse_pos.0,
                    new_mouse_pos.1,
                    info.replay,
                );
                self.notify_replay_edited(info, frame, None);
            }
            self.setting_mouse_pos_for_frame = None;
            self.setting_mouse_pos_end_frame = None;
        }

        let lang = info.client_settings.language;
        let mut is_open = self.is_open;
        let window_padding_style_var = info.frame.push_style_var(StyleVar::WindowPadding([0.0, 0.0]));
        info.frame.window(Self::window_name()).opened(&mut is_open).build(|| {
            // Top toolbar
            info.frame.set_cursor_pos([6.0, 22.0]);
            if info.frame.small_button(format!("{}###ie_add_key_btn", tr(lang, "+ Key", "+ Клавиша"))) {
                self.open_add_key_popup = true;
            }
            info.frame.same_line();
            if info.frame.small_button("+1 F##ie_add_1f") {
                info.replay.new_frame();
                self.notify_replay_edited(info, info.replay.frame_count().saturating_sub(1), None);
            }
            info.frame.same_line();
            if info.frame.small_button("+10 F##ie_add_10f") {
                let first_new = info.replay.frame_count();
                for _ in 0..10 {
                    info.replay.new_frame();
                }
                self.notify_replay_edited(info, first_new, None);
            }
            info.frame.same_line();
            if info.frame.small_button(format!("{}##ie_opt_seg", tr(lang, "Opt Seg", "Опт. отрезка"))) {
                let total = info.replay.frame_count();
                if self.is_selecting != MouseSelection::None {
                    let s = usize::min(self.selection_start_index, self.selection_end_index);
                    let e = usize::max(self.selection_start_index, self.selection_end_index).saturating_add(1).min(total);
                    self.seg_opt_start = s as i32;
                    self.seg_opt_end = e as i32;
                } else {
                    let cur = info.config.current_frame.min(total);
                    self.seg_opt_start = cur.saturating_sub(120) as i32;
                    self.seg_opt_end = cur as i32;
                }
                self.open_seg_opt_popup = true;
            }

            info.frame.same_line();
            info.frame.checkbox(
                format!("{}##ie_auto_sync", tr(lang, "Auto-Sync", "Авто-синхр.")),
                &mut self.auto_sync_past_edits,
            );
            if let Some(dirty_f) = self.dirty_from_frame {
                info.frame.same_line();
                let tok = info.frame.push_style_color(StyleColor::Button, [0.72, 0.45, 0.14, 1.0]);
                if info.frame.small_button(format!("{}##ie_sync_now", tr(lang, "Sync Now", "Синхр."))) {
                    let target = info.config.current_frame.min(info.replay.frame_count());
                    info.record_history.truncate_after(dirty_f);
                    *info.frame_stepper_req = FrameStepperRequest::SeekTo(target);
                    self.dirty_from_frame = None;
                }
                tok.end();
            }

            if let Some((cur_s, tgt_s)) = info.pending_seek_progress {
                info.frame.same_line();
                info.frame.text_colored(
                    [1.0, 0.78, 0.25, 1.0],
                    &format!("{} {}/{} (Esc)", tr(lang, "Sync:", "Синхр.:"), cur_s, tgt_s),
                );
            } else {
                let hovered_text = if self.is_selecting != MouseSelection::None {
                    let count = self.selection_start_index.abs_diff(self.selection_end_index) + 1;
                    Some(match self.hovered_text {
                        Some(text) => format!("{} selected; {}", count, text),
                        _ => format!("{} selected", count),
                    })
                } else {
                    self.hovered_text.map(String::from)
                };

                if let Some(text) = hovered_text {
                    info.frame.same_line();
                    info.frame.text_disabled(text.as_str());
                    self.hovered_text = None;
                }
            }

            let text = tr(lang, "1F Mouse:", "Мышь 1к:");
            let size = info.frame.calc_text_size(text);
            let height = info.frame.frame_height_with_spacing();
            let x = info.frame.window_size()[0] - height - size[0];
            if x > 260.0 {
                info.frame.set_cursor_pos([x - 8.0, 22.0]);
                info.frame.text(text);
                info.frame.same_line();
                info.frame.checkbox("##mouse", &mut self.single_frame_mouse);
            }

            if self.open_add_key_popup {
                info.frame.open_popup("##ie_add_key_popup");
                self.open_add_key_popup = false;
            }
            self.draw_add_key_popup(info);

            if self.open_wt_popup {
                info.frame.open_popup("##ie_wt_popup");
                self.open_wt_popup = false;
            }
            self.draw_wt_popup(info);

            if self.open_seg_opt_popup {
                info.frame.open_popup("##ie_seg_opt_popup");
                self.open_seg_opt_popup = false;
            }
            self.draw_seg_opt_popup(info);

            // Greenzone status strip (row 2: y = 46..66)
            {
                let gz = info.record_history.stats();
                let verified_max = info.record_history.max_verified_frame(info.replay).unwrap_or(0);
                let gz_mb = (gz.compressed_bytes as f64) / (1024.0 * 1024.0);
                let max_mb = (gz.max_bytes as f64) / (1024.0 * 1024.0);
                info.frame.set_cursor_pos([6.0, 46.0]);
                info.frame.text_colored(
                    [0.35, 0.92, 0.55, 1.0],
                    &format!(
                        "GZ: {}f | {:.1}/{:.0} MB ({} ckpts @ {}f)",
                        verified_max, gz_mb, max_mb, gz.greenzone_count, gz.interval
                    ),
                );
                info.frame.same_line();
                if info.frame.button_with_size("GZ...##ie_gz_btn", [44.0, 20.0]) {
                    self.open_gz_popup = true;
                }
            }
            if self.open_gz_popup {
                info.frame.open_popup("##ie_gz_popup");
                self.open_gz_popup = false;
            }
            self.draw_gz_popup(info);

            info.frame.set_cursor_pos([0.0, INPUT_TABLE_YPOS]);
            let cell_padding_style_var = info.frame.push_style_var(StyleVar::CellPadding([TABLE_PADDING, 0.0]));

            let mut table_size = info.frame.window_size();
            table_size[1] = (table_size[1] - INPUT_TABLE_YPOS).max(40.0);

            let total_cols = (self.keys.len() + Self::ADDITIONAL_COLUMNS).clamp(Self::ADDITIONAL_COLUMNS, 64);
            let table_id = format!("InputRollV2_c{}", total_cols);
            let mut pending_edit: Option<usize> = None;

            if let Some(table_token) = info.frame.begin_table_with_sizing(
                &table_id,
                total_cols,
                TableFlags::ROW_BG
                    | TableFlags::BORDERS
                    | TableFlags::NO_PAD_OUTER_X
                    | TableFlags::NO_PAD_INNER_X
                    | TableFlags::SCROLL_Y
                    | TableFlags::NO_SAVED_SETTINGS,
                table_size,
                0.0,
            ) {
                let mut row_color_stack = RowColorStack::new(info.frame);

                info.frame.table_setup_column_with(TableColumnSetup::with_flags(
                    "Frame",
                    TableColumnFlags::NO_REORDER,
                ));
                for key in self.keys.iter() {
                    let col_label = Button::try_from(*key)
                        .map(|b| b.to_string())
                        .unwrap_or_else(|_| format!("VK{:02X}", key));
                    info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                        col_label,
                        TableColumnFlags::WIDTH_FIXED,
                        INPUT_TABLE_WIDTH,
                    ));
                }
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "WT",
                    TableColumnFlags::NO_REORDER | TableColumnFlags::WIDTH_FIXED,
                    INPUT_TABLE_WT_WIDTH,
                ));
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "RNG",
                    TableColumnFlags::NO_REORDER | TableColumnFlags::WIDTH_FIXED,
                    INPUT_TABLE_RNG_WIDTH,
                ));
                info.frame.table_setup_column_with(TableColumnSetup::with_flags_and_init_width_or_weight(
                    "Mouse",
                    TableColumnFlags::NO_REORDER | TableColumnFlags::WIDTH_FIXED,
                    INPUT_TABLE_MOUSE_WIDTH,
                ));
                info.frame.table_setup_scroll_freeze(0, 1); // freeze header row
                info.frame.table_headers_row();

                if self.scroll_to_current_frame {
                    self.scroll_to_current_frame = false;
                    let scroll_target =
                        (info.config.current_frame as f32 * TOTAL_INPUT_TABLE_HEIGHT - TOTAL_INPUT_TABLE_HEIGHT * 2.0)
                            .max(0.0);
                    info.frame.set_scroll_y(scroll_target);
                }

                self.scroll_y = info.frame.scroll_y();

                pending_edit = self.draw_input_rows(info, &mut row_color_stack);

                row_color_stack.end();
                table_token.end();
            }
            cell_padding_style_var.end();

            // Perform all replay/column mutations strictly AFTER ending the ImGui table!
            if let Some(min_f) = pending_edit {
                self.notify_replay_edited(info, min_f, None);
            }
            self.check_selection(info);
        });
        self.is_open = is_open;

        window_padding_style_var.end();
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn name(&self) -> String {
        Self::window_name().to_owned()
    }

    fn show_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        self.display_context_menu(info)
    }

    fn context_menu_close(&mut self) {
        self.context_menu = false;
        self.is_selecting = MouseSelection::None;
    }

    fn handle_modal(&mut self, info: &mut EmulatorContext) -> bool {
        let mut any_open = false;
        match self.rng_select.show(info) {
            DialogState::Submit => {
                let new_seed = self.rng_select.get_result();
                let start = usize::min(self.selection_start_index, self.selection_end_index);
                let end = usize::max(self.selection_start_index, self.selection_end_index)
                    .min(info.replay.frame_count().saturating_sub(1));

                if info.replay.frame_count() > 0 && start <= end {
                    for frame_index in start..=end {
                        if let Some(fr) = info.replay.get_frame_mut(frame_index) {
                            fr.new_seed = new_seed.clone();
                        }
                    }
                    self.notify_replay_edited(info, start, None);
                }
                self.is_selecting = MouseSelection::None;
            },
            DialogState::Open => {
                any_open = true;
                self.is_selecting = MouseSelection::Fixed;
            },
            _ => self.is_selecting = MouseSelection::None,
        };

        any_open
    }
}

impl Openable<Self> for InputEditWindow {
    fn window_name() -> &'static str {
        "Input Editor"
    }

    fn open(_id: usize) -> Self {
        Self::new()
    }
}

impl InputEditWindow {
    const ADDITIONAL_COLUMNS: usize = 4; // Frame counter, WT, RNG Seed and Mouse columns
    const ADDITIONAL_COLUMNS_INFRONT: usize = 1; // Frame column before key columns

    fn new() -> Self {
        Self {
            is_open: true,
            updated: false,
            keys: Vec::new(),
            pinned_keys: Vec::new(),
            states: Vec::new(),
            wt_deltas: Vec::new(),
            last_frame: 0,
            last_replay_len: 0,
            last_replay_rev: 0,
            last_room_fps: 50,
            scroll_y: 0.0,
            hovered_text: None,
            scroll_to_current_frame: false,

            setting_mouse_pos_for_frame: None,
            setting_mouse_pos_end_frame: None,
            single_frame_mouse: false,

            auto_sync_past_edits: true,
            dirty_from_frame: None,

            is_selecting: MouseSelection::None,
            selection_column: None,
            selection_start_index: 0,
            selection_end_index: 0,

            context_menu: false,
            context_menu_indices: (0, None),
            context_menu_keystate: KeyState::Neutral,

            open_wt_popup: false,
            wt_edit_range: None,
            wt_edit_delta_ms: 1000,
            wt_edit_input_action: 0,

            open_add_key_popup: false,

            open_seg_opt_popup: false,
            seg_opt_start: 0,
            seg_opt_end: 0,

            open_gz_popup: false,

            rng_select: RNGSelect::new("Pick RNG"),
        }
    }

    /// Adds a virtual-key column (`vk`) so it remains visible even when no frames currently toggle it.
    pub fn add_pinned_key(&mut self, vk: u8, replay: &mut Replay, room_fps: u32) {
        if !self.pinned_keys.contains(&vk) && self.pinned_keys.len() < MAX_KEY_COLUMNS {
            self.pinned_keys.push(vk);
        }
        self.update_keys(replay, room_fps);
    }

    /// Prunes pinned columns that have zero press/release events across the entire replay.
    pub fn clean_unused_pinned_keys(&mut self, replay: &mut Replay, room_fps: u32) {
        self.pinned_keys.clear();
        self.update_keys(replay, room_fps);
    }

    fn notify_replay_edited(
        &mut self,
        info: &mut EmulatorContext,
        min_edited_frame: usize,
        target_frame_override: Option<usize>,
    ) {
        let room_fps = info.game.room.speed.max(1);
        *info.replay_edit_rev = info.replay_edit_rev.wrapping_add(1);
        self.update_keys(info.replay, room_fps);
        self.last_replay_len = info.replay.frame_count();
        self.last_replay_rev = *info.replay_edit_rev;
        self.last_room_fps = room_fps;

        info.tas_assist.invalidate_preview();
        info.record_trajectory.truncate(min_edited_frame + 1);
        *info.record_trajectory_version = info.record_trajectory_version.wrapping_add(1);

        info.config.rerecords += 1;
        if let Some(error) = info.config.save() { *info.err_string = Some(error); }

        if let Some(target_override) = target_frame_override {
            info.record_history.truncate_after(min_edited_frame);
            self.dirty_from_frame = None;
            *info.frame_stepper_req = FrameStepperRequest::SeekTo(target_override.min(info.replay.frame_count()));
        } else if min_edited_frame < info.config.current_frame {
            if self.auto_sync_past_edits {
                info.record_history.truncate_after(min_edited_frame);
                self.dirty_from_frame = None;
                let target = info.config.current_frame.min(info.replay.frame_count());
                *info.frame_stepper_req = FrameStepperRequest::SeekTo(target);
            } else {
                self.dirty_from_frame = Some(match self.dirty_from_frame {
                    Some(prev) => prev.min(min_edited_frame),
                    None => min_edited_frame,
                });
            }
        }
    }

    fn draw_add_key_popup(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let room_fps = info.game.room.speed.max(1);
        info.frame.popup("##ie_add_key_popup", || {
            info.frame.text_colored(
                [0.68, 0.88, 1.0, 1.0],
                tr(lang, "Add Key Column to Input Editor", "Добавить столбец клавиши в Input Editor"),
            );
            info.frame.separator();

            if info.frame.button_with_size(
                &format!("{}###ie_add_iwbtg", tr(lang, "Add Standard IWBTG Keys", "Добавить стандартные IWBTG")),
                [260.0, 22.0],
            ) {
                for &rkey in &[
                    RamenKey::LeftShift,
                    RamenKey::Z,
                    RamenKey::LeftArrow,
                    RamenKey::RightArrow,
                    RamenKey::UpArrow,
                    RamenKey::DownArrow,
                    RamenKey::R,
                    RamenKey::F2,
                ] {
                    let vk = input::ramen2vk(rkey);
                    if !self.pinned_keys.contains(&vk) && self.pinned_keys.len() < MAX_KEY_COLUMNS {
                        self.pinned_keys.push(vk);
                    }
                }
                self.update_keys(info.replay, room_fps);
                info.frame.close_current_popup();
            }

            info.frame.separator();
            for (idx, (label, rkey)) in QUICK_ADD_KEYS.iter().enumerate() {
                if idx % 4 != 0 {
                    info.frame.same_line();
                }
                let vk = input::ramen2vk(*rkey);
                let already = self.keys.contains(&vk);
                let tok = if already {
                    Some(info.frame.push_style_color(StyleColor::Button, [0.24, 0.50, 0.36, 1.0]))
                } else {
                    None
                };
                if info.frame.button_with_size(&format!("{}##ie_ak_{}", label, idx), [60.0, 22.0]) {
                    self.add_pinned_key(vk, info.replay, room_fps);
                    info.frame.close_current_popup();
                }
                if let Some(t) = tok {
                    t.end();
                }
            }

            info.frame.separator();
            if info.frame.button_with_size(
                &format!("{}###ie_clean_cols", tr(lang, "Clean Unused Columns", "Убрать пустые столбцы")),
                [260.0, 20.0],
            ) {
                self.clean_unused_pinned_keys(info.replay, room_fps);
                info.frame.close_current_popup();
            }
        });
    }

    fn draw_seg_opt_popup(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let total = info.replay.frame_count();
        info.frame.popup("##ie_seg_opt_popup", || {
            info.frame.text_colored(
                [0.45, 0.90, 0.65, 1.0],
                tr(lang, "Optimize Recorded Segment", "Оптимизация записанного отрезка"),
            );
            info.frame.separator();

            info.frame.set_next_item_width(120.0);
            info.frame
                .input_int(tr(lang, "Start Frame##ie_seg_s", "Нач. кадр##ie_seg_s"), &mut self.seg_opt_start)
                .build();
            info.frame.set_next_item_width(120.0);
            info.frame
                .input_int(tr(lang, "End Frame (excl)##ie_seg_e", "Кон. кадр##ie_seg_e"), &mut self.seg_opt_end)
                .build();

            let max_end = total as i32;
            self.seg_opt_start = self.seg_opt_start.clamp(0, max_end.saturating_sub(1));
            self.seg_opt_end = self.seg_opt_end.clamp((self.seg_opt_start + 1).min(max_end), max_end);

            let can_run = *info.game_running && info.err_string.is_none() && self.seg_opt_start < self.seg_opt_end;
            if info.frame.button_with_size(
                &format!("{}##ie_seg_run", tr(lang, "Run Optimizer", "Оптимизировать")),
                [220.0, 22.0],
            ) && can_run
            {
                info.shortcut_finder.run_segment_optimizer(
                    info.game,
                    info.renderer_state,
                    info.ui_renderer_state,
                    info.object_classifier,
                    info.record_settings,
                    info.record_history,
                    info.replay,
                    info.config.current_frame,
                    self.seg_opt_start as usize,
                    self.seg_opt_end as usize,
                );
            }

            if let Some(err) = info.shortcut_finder.last_segment_opt_err.clone() {
                info.frame.text_colored([1.0, 0.45, 0.45, 1.0], &err);
            }
            if let Some(res) = info.shortcut_finder.last_segment_opt.clone() {
                let saved = res.orig_frames.saturating_sub(res.opt_frames);
                info.frame.separator();
                info.frame.text_colored(
                    if saved > 0 { [0.40, 0.95, 0.55, 1.0] } else { [0.85, 0.85, 0.85, 1.0] },
                    &format!(
                        "{}: {} -> {} (-{} f)",
                        tr(lang, "Result", "Результат"),
                        res.orig_frames,
                        res.opt_frames,
                        saved
                    ),
                );
                info.frame.text_disabled(&res.note);
                if saved > 0
                    && info.frame.button_with_size(
                        &format!("{}##ie_seg_apply", tr(lang, "Apply to Replay", "Применить к реплею")),
                        [220.0, 22.0],
                    )
                {
                    crate::game::recording::shortcut_finder::segment_opt::apply_segment_replacement(
                        info.replay,
                        res.start_frame,
                        res.orig_end_frame,
                        &res.replacement,
                    );
                    let new_cur = res.start_frame + res.opt_frames;
                    info.shortcut_finder.last_segment_opt = None;
                    self.notify_replay_edited(info, res.start_frame, Some(new_cur));
                    info.frame.close_current_popup();
                }
            }
        });
    }

    fn draw_gz_popup(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        info.frame.popup("##ie_gz_popup", || {
            let gz = info.record_history.stats();
            let raw_mb = (gz.raw_bytes as f64) / (1024.0 * 1024.0);
            let comp_mb = (gz.compressed_bytes as f64) / (1024.0 * 1024.0);
            info.frame.text_colored(
                [0.35, 0.92, 0.55, 1.0],
                tr(lang, "Greenzone (LZ4 History)", "Greenzone (LZ4 история кадров)"),
            );
            info.frame.separator();
            info.frame.text(format!(
                "{}: {:.1} MB LZ4 ({:.1} MB raw) | {} + {} full",
                tr(lang, "Usage", "Память"),
                comp_mb,
                raw_mb,
                gz.greenzone_count,
                gz.full_count
            ));

            let mut max_mb = info.record_settings.greenzone_max_mb as i32;
            info.frame.set_next_item_width(140.0);
            if info
                .frame
                .input_int(tr(lang, "Max RAM (MB)##ie_gz_mb", "Лимит ОЗУ (МБ)##ie_gz_mb"), &mut max_mb)
                .build()
            {
                info.record_settings.greenzone_max_mb = (max_mb.clamp(16, 4096)) as u32;
                info.record_history
                    .apply_settings(info.record_settings.greenzone_max_mb, info.record_settings.greenzone_interval);
                info.record_settings.save();
            }

            let mut interval = info.record_settings.greenzone_interval as i32;
            info.frame.set_next_item_width(140.0);
            if info
                .frame
                .input_int(tr(lang, "Interval (f)##ie_gz_iv", "Интервал (кадры)##ie_gz_iv"), &mut interval)
                .build()
            {
                info.record_settings.greenzone_interval = (interval.clamp(10, 600)) as u32;
                info.record_history
                    .apply_settings(info.record_settings.greenzone_max_mb, info.record_settings.greenzone_interval);
                info.record_settings.save();
            }

            if info.frame.button_with_size(
                &format!("{}##ie_gz_clear", tr(lang, "Clear Checkpoints", "Очистить чекпоинты")),
                [180.0, 22.0],
            ) {
                info.record_history.clear();
            }
        });
    }

    fn draw_wt_popup(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        info.frame.popup("##ie_wt_popup", || {
            let Some((start, end)) = self.wt_edit_range else {
                info.frame.close_current_popup();
                return;
            };
            let title = if start == end {
                format!("{} #{}", tr(lang, "Edit Window Trick — Frame", "Window Trick — Кадр"), start)
            } else {
                format!("{} #{}..={}", tr(lang, "Edit Window Trick — Frames", "Window Trick — Кадры"), start, end)
            };
            info.frame.text_colored([1.0, 0.80, 0.28, 1.0], &title);
            info.frame.separator();

            info.frame.set_next_item_width(170.0);
            info.frame
                .input_int(tr(lang, "delta ms##ie_wt_ms", "скачок мс##ie_wt_ms"), &mut self.wt_edit_delta_ms)
                .build();
            self.wt_edit_delta_ms = self.wt_edit_delta_ms.clamp(0, MAX_WINDOW_TRICK_MS);

            const PRESETS: [(&str, i32); 5] = [
                ("0", 0),
                ("+100ms", 100),
                ("+500ms", 500),
                ("+1s", 1000),
                ("+3s", 3000),
            ];
            const PRESETS2: [(&str, i32); 4] = [
                ("+5s", 5000),
                ("+10s", 10000),
                ("+30s", 30000),
                ("+60s", 60000),
            ];
            for (i, (lbl, val)) in PRESETS.iter().enumerate() {
                if i > 0 {
                    info.frame.same_line();
                }
                if info.frame.small_button(format!("{}##ie_wtp1_{}", lbl, i)) {
                    self.wt_edit_delta_ms = *val;
                }
            }
            for (i, (lbl, val)) in PRESETS2.iter().enumerate() {
                if i > 0 {
                    info.frame.same_line();
                }
                if info.frame.small_button(format!("{}##ie_wtp2_{}", lbl, i)) {
                    self.wt_edit_delta_ms = *val;
                }
            }

            info.frame.separator();
            info.frame.text(tr(lang, "Optional Key Action:", "Действие клавиш на кадре:"));
            let opt0 = tr(lang, "Keep current keys", "Не менять клавиши");
            let opt1 = tr(lang, "Release all held keys (WM_KILLFOCUS)", "Отпустить все зажатые (расфокус)");
            let opt2 = tr(lang, "Cactus-Release Jump (Shift)", "Cactus-Release прыжка (Shift)");
            for (idx, lbl) in [(0u8, opt0), (1u8, opt1), (2u8, opt2)] {
                if info.frame.radio_button_bool(format!("{}##ie_wt_act_{}", lbl, idx), self.wt_edit_input_action == idx) {
                    self.wt_edit_input_action = idx;
                }
            }

            info.frame.separator();
            if info.frame.button_with_size(
                &format!("{}###ie_wt_apply", tr(lang, "Apply", "Применить")),
                [90.0, 22.0],
            ) {
                self.apply_wt_edit(info, start, end, self.wt_edit_delta_ms as u64, self.wt_edit_input_action);
                info.frame.close_current_popup();
            }
            info.frame.same_line();
            if info.frame.button_with_size(
                &format!("{}###ie_wt_clear", tr(lang, "Clear WT", "Убрать WT")),
                [90.0, 22.0],
            ) {
                self.apply_wt_edit(info, start, end, 0, self.wt_edit_input_action);
                info.frame.close_current_popup();
            }
            info.frame.same_line();
            if info.frame.button_with_size(
                &format!("{}###ie_wt_cancel", tr(lang, "Cancel", "Отмена")),
                [80.0, 22.0],
            ) {
                info.frame.close_current_popup();
            }
        });
    }

    fn apply_wt_edit(&mut self, info: &mut EmulatorContext, start: usize, end: usize, delta_ms: u64, input_action: u8) {
        let total = info.replay.frame_count();
        if total == 0 || start >= total {
            return;
        }
        let s = start.min(total - 1);
        let e = end.min(total - 1);
        if s > e {
            return;
        }
        let room_fps = info.game.room.speed.max(1);

        if input_action == 2 {
            let jump_vk = input::ramen2vk(GameKeySlot::Jump.target_ramen_key());
            self.add_pinned_key(jump_vk, info.replay, room_fps);
        } else {
            self.update_keys(info.replay, room_fps);
        }

        for frame_idx in s..=e {
            set_frame_window_trick_delta_ms(info.replay, frame_idx, delta_ms, room_fps);
            match input_action {
                1 => {
                    for key_idx in 0..self.keys.len() {
                        let Some(&cur) = self.states.get(frame_idx).and_then(|r| r.get(key_idx)) else {
                            continue;
                        };
                        let target = if cur.starts_with_press() {
                            KeyState::HeldWillRelease
                        } else {
                            KeyState::Neutral
                        };
                        if target != cur {
                            self.update_replay_keystate(frame_idx, key_idx, target, info.replay);
                        }
                    }
                },
                2 => {
                    let jump_vk = input::ramen2vk(GameKeySlot::Jump.target_ramen_key());
                    if let Some(key_idx) = self.keys.iter().position(|&k| k == jump_vk) {
                        if let Some(&cur) = self.states.get(frame_idx).and_then(|r| r.get(key_idx)) {
                            let target = if cur.starts_with_press() {
                                KeyState::HeldWillRelease
                            } else {
                                KeyState::NeutralWillCactus
                            };
                            self.update_replay_keystate(frame_idx, key_idx, target, info.replay);
                        }
                    }
                },
                _ => {},
            }
        }

        self.notify_replay_edited(info, s, None);
    }

    fn update_mouse_position_for_frame(
        &mut self,
        frame: usize,
        end_frame: Option<usize>,
        x: i32,
        y: i32,
        replay: &mut Replay,
    ) {
        if let Some(replay_frame) = replay.get_frame_mut(frame) {
            if self.single_frame_mouse && end_frame.is_none() {
                replay_frame.mouse_x = x;
                replay_frame.mouse_y = y;
            } else {
                let old_mouse_x = replay_frame.mouse_x;
                let old_mouse_y = replay_frame.mouse_y;
                replay_frame.mouse_x = x;
                replay_frame.mouse_y = y;

                let mut current_frame = frame + 1;
                while let Some(next_frame) = replay.get_frame_mut(current_frame) {
                    if end_frame.is_some() && current_frame <= end_frame.unwrap()
                        || end_frame.is_none() && next_frame.mouse_x == old_mouse_x && next_frame.mouse_y == old_mouse_y
                    {
                        next_frame.mouse_x = x;
                        next_frame.mouse_y = y;
                        current_frame += 1;
                    } else {
                        break;
                    }
                }
            }
        }
    }

    fn display_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        let lang = info.client_settings.language;
        let total = info.replay.frame_count();
        if total == 0 {
            self.context_menu = false;
            return false;
        }

        let start = usize::min(self.selection_start_index, self.selection_end_index).min(total - 1);
        let end = usize::max(self.selection_start_index, self.selection_end_index).min(total - 1);

        if let Some(key_index) = self.context_menu_indices.1 {
            if key_index >= self.keys.len() {
                self.is_selecting = MouseSelection::None;
                self.context_menu = false;
                return false;
            }
            if self.selection_start_index == self.selection_end_index {
                if !self.context_menu_keystate.menu_localized(info.frame, lang) {
                    let frame_index = self.context_menu_indices.0.min(total - 1);
                    if let Some(&cur_ks) = self.states.get(frame_index).and_then(|r| r.get(key_index)) {
                        let mut target = cur_ks;
                        target.reset_to_state(self.context_menu_keystate);
                        self.update_replay_keystate(frame_index, key_index, target, info.replay);
                        self.notify_replay_edited(info, frame_index, None);
                    }
                    self.is_selecting = MouseSelection::None;
                    self.context_menu = false;
                }
            } else if let Some(chosen_state) = self.any_button_menu(info.frame, lang) {
                for frame_index in start..=end {
                    if let Some(&cur_ks) = self.states.get(frame_index).and_then(|r| r.get(key_index)) {
                        let mut target = cur_ks;
                        target.reset_to_state(chosen_state);
                        self.update_replay_keystate(frame_index, key_index, target, info.replay);
                    }
                }

                self.is_selecting = MouseSelection::None;
                self.context_menu = false;
                self.notify_replay_edited(info, start, None);
            }
        } else {
            let room_fps = info.game.room.speed.max(1);
            let frame = info.frame;

            if frame.menu_item(&format!("{} #{}", tr(lang, "Go to Frame", "Перейти к кадру"), start)) {
                *info.frame_stepper_req = FrameStepperRequest::SeekTo(start);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Set Window Trick...", "Задать Window Trick...")) {
                self.wt_edit_range = Some((start, end));
                if let Some(cur_ms) = self.wt_deltas.get(start).copied().flatten() {
                    self.wt_edit_delta_ms = cur_ms.min(MAX_WINDOW_TRICK_MS as u64) as i32;
                }
                self.wt_edit_input_action = 0;
                self.open_wt_popup = true;
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Clear Window Trick", "Убрать Window Trick")) {
                self.apply_wt_edit(info, start, end, 0, 0);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Optimize Segment...", "Оптимизировать отрезок...")) {
                self.seg_opt_start = start as i32;
                self.seg_opt_end = (end + 1).min(total) as i32;
                self.open_seg_opt_popup = true;
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Clear Key Actions on Frame(s)", "Очистить действия клавиш")) {
                for frame_index in start..=end {
                    for key_index in 0..self.keys.len() {
                        if let Some(&cur_ks) = self.states.get(frame_index).and_then(|r| r.get(key_index)) {
                            let mut target = cur_ks;
                            target.reset_to_state(KeyState::Neutral);
                            if target != cur_ks {
                                self.update_replay_keystate(frame_index, key_index, target, info.replay);
                            }
                        }
                    }
                }
                self.notify_replay_edited(info, start, None);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 1 frame before", "Добавить 1 кадр до")) {
                self.add_frames(info.replay, start, 1, room_fps);
                let new_cur = if info.config.current_frame > start {
                    Some(info.config.current_frame + 1)
                } else {
                    None
                };
                self.notify_replay_edited(info, start, new_cur);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 10 frames before", "Добавить 10 кадров до")) {
                self.add_frames(info.replay, start, 10, room_fps);
                let new_cur = if info.config.current_frame > start {
                    Some(info.config.current_frame + 10)
                } else {
                    None
                };
                self.notify_replay_edited(info, start, new_cur);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 50 frames before", "Добавить 50 кадров до")) {
                self.add_frames(info.replay, start, 50, room_fps);
                let new_cur = if info.config.current_frame > start {
                    Some(info.config.current_frame + 50)
                } else {
                    None
                };
                self.notify_replay_edited(info, start, new_cur);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 1 frame after", "Добавить 1 кадр после")) {
                let insert_at = end + 1;
                self.add_frames(info.replay, insert_at, 1, room_fps);
                self.notify_replay_edited(info, insert_at, None);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 10 frames after", "Добавить 10 кадров после")) {
                let insert_at = end + 1;
                self.add_frames(info.replay, insert_at, 10, room_fps);
                self.notify_replay_edited(info, insert_at, None);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Add 50 frames after", "Добавить 50 кадров после")) {
                let insert_at = end + 1;
                self.add_frames(info.replay, insert_at, 50, room_fps);
                self.notify_replay_edited(info, insert_at, None);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Delete frame(s)", "Удалить кадр(ы)")) {
                let cur = info.config.current_frame;
                self.delete_frames(info.replay, start, end, room_fps);
                let target_override = if cur > start {
                    let deleted_before = (end.min(cur - 1) - start) + 1;
                    Some(cur.saturating_sub(deleted_before).min(info.replay.frame_count()))
                } else {
                    None
                };
                self.notify_replay_edited(info, start, target_override);
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Set Mouse", "Задать мышь")) {
                if let Some(current_frame) = info.replay.get_frame(start) {
                    *info.setting_mouse_pos = true;
                    *info.new_mouse_pos = Some((current_frame.mouse_x, current_frame.mouse_y));
                    self.setting_mouse_pos_for_frame = Some(start);
                    self.setting_mouse_pos_end_frame = Some(end);
                }
                self.context_menu = false;
            } else if frame.menu_item(tr(lang, "Pick RNG", "Выбрать RNG")) {
                info.request_modal(&mut self.rng_select);
                self.context_menu = false;
            } else if end >= info.config.current_frame
                && frame.menu_item(tr(lang, "Run until last selected frame", "Прокрутить до конца выделения"))
            {
                *info.run_until_frame = Some(end);
                self.context_menu = false;
            }
        }

        self.context_menu
    }

    fn any_button_menu(&self, frame: &imgui::Ui, lang: Language) -> Option<KeyState> {
        Some(if frame.menu_item(tr(lang, "Neutral (Clear)", "Отпущена (Очистить)")) {
            KeyState::Neutral
        } else if frame.menu_item(tr(lang, "Press / Hold", "Нажать / Удерживать")) {
            KeyState::NeutralWillPress
        } else if frame.menu_item(tr(lang, "Release", "Отпустить")) {
            KeyState::HeldWillRelease
        } else if frame.menu_item(tr(lang, "Press, Release", "Нажать, Отпустить")) {
            KeyState::NeutralWillDouble
        } else if frame.menu_item(tr(lang, "Press, Release, Press", "Нажать, Отпустить, Нажать")) {
            KeyState::NeutralWillTriple
        } else if frame.menu_item(tr(lang, "Release, Press", "Отпустить, Нажать")) {
            KeyState::HeldWillDouble
        } else if frame.menu_item(tr(lang, "Release, Press, Release", "Отпустить, Нажать, Отпустить")) {
            KeyState::HeldWillTriple
        } else if frame.menu_item(tr(lang, "Tap Every Frame", "Нажимать каждый кадр")) {
            KeyState::NeutralDoubleEveryFrame
        } else if frame.menu_item("Cactus-Release") {
            KeyState::NeutralWillCactus
        } else {
            return None;
        })
    }

    fn update_replay_keystate(
        &mut self,
        frame_index: usize,
        key_index: usize,
        new_keystate: KeyState,
        replay: &mut Replay,
    ) {
        let Some(&old_keystate) = self.states.get(frame_index).and_then(|row| row.get(key_index)) else {
            return;
        };
        let old_press = old_keystate.ends_in_press();
        let new_press = new_keystate.ends_in_press();

        if old_press != new_press {
            if let Some(&next_state) = self.states.get(frame_index + 1).and_then(|row| row.get(key_index)) {
                if let Some(adj_state) = match next_state {
                    KeyState::Held | KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::NeutralWillPress)
                        }
                    },

                    KeyState::HeldWillRelease => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::Neutral)
                        }
                    },

                    KeyState::HeldWillTriple => {
                        if new_press {
                            None
                        } else {
                            Some(KeyState::NeutralWillDouble)
                        }
                    },

                    KeyState::Neutral
                    | KeyState::NeutralWillDouble
                    | KeyState::NeutralDoubleEveryFrame
                    | KeyState::NeutralWillCactus => {
                        if new_press {
                            Some(KeyState::HeldWillRelease)
                        } else {
                            None
                        }
                    },

                    KeyState::NeutralWillPress => {
                        if new_press {
                            Some(KeyState::Held)
                        } else {
                            None
                        }
                    },

                    KeyState::NeutralWillTriple => {
                        if new_press {
                            Some(KeyState::HeldWillDouble)
                        } else {
                            None
                        }
                    },
                } {
                    self.update_replay(frame_index + 1, key_index, replay, adj_state);
                }
            }
        }

        self.update_replay(frame_index, key_index, replay, new_keystate);
    }

    fn update_keys(&mut self, replay: &mut Replay, room_fps: u32) {
        self.is_selecting = MouseSelection::None;

        // Discover keys from replay and auto-pin them (up to MAX_KEY_COLUMNS = 60, leaving total columns <= 64)
        for i in 0..replay.frame_count() {
            if self.pinned_keys.len() >= MAX_KEY_COLUMNS {
                break;
            }
            if let Some(frame) = replay.get_frame(i) {
                for input in &frame.inputs {
                    if let Input::KeyPress(btn) | Input::KeyRelease(btn) = input {
                        if !self.pinned_keys.contains(btn) {
                            self.pinned_keys.push(*btn);
                            if self.pinned_keys.len() >= MAX_KEY_COLUMNS {
                                break;
                            }
                        }
                    }
                }
            }
        }

        self.keys.clear();
        for &vk in &self.pinned_keys {
            if !self.keys.contains(&vk) {
                self.keys.push(vk);
            }
        }
        self.keys.sort_unstable();
        self.keys.truncate(MAX_KEY_COLUMNS);

        let total = replay.frame_count();
        self.states.clear();
        self.states.reserve(total + 1);
        self.states.push(vec![KeyState::Neutral; self.keys.len()]);

        for i in 0..total {
            if let Some(frame) = replay.get_frame(i) {
                for input in &frame.inputs {
                    match input {
                        Input::KeyPress(current_key) | Input::KeyRelease(current_key) => {
                            if let Some(index) = self.keys.iter().position(|k| k == current_key) {
                                self.update_keystate(i, index, matches!(input, Input::KeyPress(_)));
                            }
                        },
                        _ => {},
                    }
                }

                self.states.push(self.states[i].clone());
                for state in self.states[i + 1].iter_mut() {
                    *state = match state {
                        KeyState::NeutralWillPress
                        | KeyState::NeutralWillTriple
                        | KeyState::HeldWillDouble
                        | KeyState::HeldDoubleEveryFrame
                        | KeyState::Held => KeyState::Held,
                        KeyState::NeutralWillDouble
                        | KeyState::NeutralDoubleEveryFrame
                        | KeyState::HeldWillRelease
                        | KeyState::NeutralWillCactus
                        | KeyState::HeldWillTriple
                        | KeyState::Neutral => KeyState::Neutral,
                    }
                }
            }
        }

        self.wt_deltas = compute_all_wt_deltas(replay, room_fps);
    }

    fn draw_input_rows(&mut self, info: &mut EmulatorContext, row_color_stack: &mut RowColorStack) -> Option<usize> {
        let total = info.replay.frame_count();
        if total == 0 {
            return None;
        }
        let set_mouse_bind_pressed = info.keybind_pressed(Binding::SetMouse);
        let lang = info.client_settings.language;
        let room_fps = info.game.room.speed.max(1);
        let mouse_pos = info.frame.mouse_pos();

        let visible_height = (info.frame.window_size()[1] - INPUT_TABLE_YPOS).max(0.0);
        let float_count = total as f32;

        let clipped_above = (f32::max(self.scroll_y - TABLE_CLIPPING, 0.0) / TOTAL_INPUT_TABLE_HEIGHT).floor();
        let clipped_below =
            (f32::min(self.scroll_y + visible_height + TABLE_CLIPPING, float_count * TOTAL_INPUT_TABLE_HEIGHT)
                / TOTAL_INPUT_TABLE_HEIGHT)
                .floor()
                .max(clipped_above);

        if clipped_above > 0.0 {
            info.frame
                .table_next_row_with_height(TableRowFlags::empty(), clipped_above * TOTAL_INPUT_TABLE_HEIGHT);
        }

        let mut pending_edit: Option<usize> = None;
        let gz_max_verified = info.record_history.max_verified_frame(info.replay);

        let start_index = (clipped_above as usize).min(total);
        let end_index = (clipped_below as usize).min(total);
        for i in start_index..end_index {
            info.frame.table_next_row_with_height(TableRowFlags::empty(), TOTAL_INPUT_TABLE_HEIGHT);

            if self.is_selecting != MouseSelection::None
                && self.selection_column.is_none()
                && i >= usize::min(self.selection_start_index, self.selection_end_index)
                && i <= usize::max(self.selection_start_index, self.selection_end_index)
            {
                row_color_stack.set_table_color(TableColor::SELECTED);
            } else if i == info.config.current_frame {
                row_color_stack.set_table_color(TableColor::CURRENT);
            } else if i < info.config.current_frame {
                row_color_stack.set_table_color(TableColor::DISABLED);
            } else {
                row_color_stack.set_table_color(TableColor::DEFAULT);
            }

            // Column 0: Frame number (Greenzone state + [WT] badge + double-click to seek)
            info.frame.table_set_column_index(0);
            let wt_ms_opt = self.wt_deltas.get(i).copied().flatten();
            let is_dirty = self.dirty_from_frame.is_some_and(|d| i >= d);
            let is_verified = !is_dirty && gz_max_verified.map_or(i <= info.config.current_frame, |mv| i <= mv);
            let has_ckpt = is_verified && info.record_history.has_checkpoint_at(i);
            let frame_label = if wt_ms_opt.is_some() {
                format!("{} [WT]", i)
            } else {
                i.to_string()
            };
            let frame_color = if has_ckpt {
                [0.32, 0.95, 0.52, 1.0]
            } else if wt_ms_opt.is_some() {
                [1.0, 0.80, 0.28, 1.0]
            } else if is_verified {
                [0.72, 0.90, 0.76, 1.0]
            } else {
                [0.55, 0.58, 0.65, 1.0]
            };
            info.frame.text_colored(frame_color, frame_label);
            if info.frame.is_item_hovered() && info.frame.is_mouse_double_clicked(imgui::MouseButton::Left) {
                *info.frame_stepper_req = FrameStepperRequest::SeekTo(i);
            }

            let mut any_button_hovered = false;
            for j in 0..self.keys.len() {
                info.frame.table_set_column_index(j + Self::ADDITIONAL_COLUMNS_INFRONT);
                let Some(keystate) = self.states.get(i).and_then(|row| row.get(j)) else {
                    continue;
                };
                info.frame
                    .invisible_button(format!("##k_{}_{}", i, j), [INPUT_TABLE_WIDTH, TOTAL_INPUT_TABLE_HEIGHT]);

                let hovered = info.frame.is_item_hovered();
                let item_rect_min: Vec2<f32> = info.frame.item_rect_min().into();
                let item_rect_size: Vec2<f32> = info.frame.item_rect_size().into();

                let mut within_selection = false;
                if self.is_selecting != MouseSelection::None && j == self.selection_column.unwrap_or(j) {
                    if self.is_selecting != MouseSelection::Fixed
                        && !self.context_menu
                        && (hovered
                            || (mouse_pos.1 >= item_rect_min.1 && mouse_pos.1 <= item_rect_min.1 + item_rect_size.1))
                    {
                        within_selection = true;
                        self.selection_end_index = i;
                    } else {
                        within_selection = i >= usize::min(self.selection_start_index, self.selection_end_index)
                            && i <= usize::max(self.selection_start_index, self.selection_end_index);
                    }
                }

                keystate.draw_keystate(
                    info.frame,
                    item_rect_min - info.frame.window_pos().into() + Vec2(0.0, TABLE_PADDING),
                    item_rect_size - Vec2(0.0, TABLE_PADDING * 2.0),
                );
                if within_selection {
                    info.frame.rect(
                        item_rect_min + Vec2(0.0, TABLE_PADDING),
                        item_rect_min + item_rect_size - Vec2(0.0, TABLE_PADDING * 2.0 - 1.0),
                        crate::types::Colour::new(0.3, 0.4, 0.7),
                        128,
                    );
                }

                if hovered {
                    any_button_hovered = true;
                    self.hovered_text = Some(keystate.repr_localized(lang));
                    if info.frame.is_mouse_clicked(imgui::MouseButton::Left) {
                        self.is_selecting = MouseSelection::Left;
                        self.selection_start_index = i;
                        self.selection_end_index = i;
                        self.selection_column = Some(j);
                    } else if info.frame.is_mouse_clicked(imgui::MouseButton::Right) {
                        self.is_selecting = MouseSelection::Right;
                        self.selection_start_index = i;
                        self.selection_end_index = i;
                        self.selection_column = Some(j);
                    }
                }
            }

            // WT Column
            info.frame
                .table_set_column_index(self.keys.len() + Self::ADDITIONAL_COLUMNS_INFRONT);
            let wt_label = match wt_ms_opt {
                Some(ms) => format!("{}##wt_{}", format_wt_cell(ms), i),
                None => format!("-##wt_{}", i),
            };
            let wt_tok = if wt_ms_opt.is_some() {
                Some(info.frame.push_style_color(StyleColor::Button, [0.72, 0.45, 0.14, 1.0]))
            } else {
                None
            };
            info.frame.button_with_size(&wt_label, [INPUT_TABLE_WT_WIDTH, INPUT_TABLE_HEIGHT]);
            if let Some(t) = wt_tok {
                t.end();
            }
            if info.frame.is_item_hovered() {
                any_button_hovered = true;
                if info.frame.is_mouse_clicked(imgui::MouseButton::Left) {
                    self.wt_edit_range = Some((i, i));
                    if let Some(cur_ms) = wt_ms_opt {
                        self.wt_edit_delta_ms = cur_ms.min(MAX_WINDOW_TRICK_MS as u64) as i32;
                    }
                    self.wt_edit_input_action = 0;
                    self.open_wt_popup = true;
                } else if info.frame.is_mouse_clicked(imgui::MouseButton::Middle) && wt_ms_opt.is_some() {
                    set_frame_window_trick_delta_ms(info.replay, i, 0, room_fps);
                    pending_edit = Some(pending_edit.map_or(i, |m| m.min(i)));
                } else if info.frame.is_mouse_clicked(imgui::MouseButton::Right) {
                    self.is_selecting = MouseSelection::Right;
                    self.selection_start_index = i;
                    self.selection_end_index = i;
                    self.selection_column = None;
                }
            }

            // RNG Column
            info.frame
                .table_set_column_index(self.keys.len() + Self::ADDITIONAL_COLUMNS_INFRONT + 1);
            let rng_text = match info.replay.get_frame(i).and_then(|f| f.new_seed.as_ref()) {
                None => format!("-##rng_{}", i),
                Some(FrameRng::Override(new_seed)) => format!("{}##rng_{}", new_seed, i),
                Some(FrameRng::Increment(count)) => format!("+{}##rng_{}", count, i),
            };

            info.frame.button_with_size(&rng_text, [INPUT_TABLE_RNG_WIDTH, INPUT_TABLE_HEIGHT]);
            if info.frame.is_item_hovered() {
                any_button_hovered = true;
                if let Some(current_frame) = info.replay.get_frame_mut(i) {
                    if info.frame.is_mouse_clicked(imgui::MouseButton::Left) {
                        current_frame.new_seed = Some(FrameRng::Increment(match current_frame.new_seed {
                            None | Some(FrameRng::Override(_)) => 1,
                            Some(FrameRng::Increment(count)) => count + 1,
                        }));
                        pending_edit = Some(pending_edit.map_or(i, |m| m.min(i)));
                    } else if info.frame.is_mouse_clicked(imgui::MouseButton::Right) {
                        current_frame.new_seed = match current_frame.new_seed {
                            None => None,
                            Some(FrameRng::Override(new_seed)) => Some(FrameRng::Override(new_seed)),
                            Some(FrameRng::Increment(count)) => {
                                if count == 1 {
                                    None
                                } else {
                                    Some(FrameRng::Increment(count - 1))
                                }
                            },
                        };
                        pending_edit = Some(pending_edit.map_or(i, |m| m.min(i)));
                    } else if info.frame.is_mouse_clicked(imgui::MouseButton::Middle) {
                        current_frame.new_seed = None;
                        pending_edit = Some(pending_edit.map_or(i, |m| m.min(i)));
                    }
                }
            }

            // Mouse Column
            info.frame
                .table_set_column_index(self.keys.len() + Self::ADDITIONAL_COLUMNS_INFRONT + 2);
            if let Some(current_frame) = info.replay.get_frame(i) {
                let prev_frame = if i == 0 { None } else { info.replay.get_frame(i - 1) };
                let mouse_text = if self.single_frame_mouse || prev_frame.is_none() {
                    format!("{}, {}##mse_{}", current_frame.mouse_x, current_frame.mouse_y, i)
                } else if prev_frame.unwrap().mouse_x == current_frame.mouse_x
                    && prev_frame.unwrap().mouse_y == current_frame.mouse_y
                {
                    format!("-##mse_{}", i)
                } else {
                    format!("{}, {}##mse_{}", current_frame.mouse_x, current_frame.mouse_y, i)
                };

                info.frame
                    .button_with_size(&mouse_text, [INPUT_TABLE_MOUSE_WIDTH, INPUT_TABLE_HEIGHT]);
                let mouse_hovered = info.frame.is_item_hovered();
                if mouse_hovered {
                    any_button_hovered = true;
                }

                if (info.frame.is_mouse_clicked(imgui::MouseButton::Left) && mouse_hovered)
                    || (i == info.config.current_frame && set_mouse_bind_pressed)
                {
                    *info.setting_mouse_pos = true;
                    *info.new_mouse_pos = Some((current_frame.mouse_x, current_frame.mouse_y));
                    self.setting_mouse_pos_for_frame = Some(i);
                } else if info.frame.is_mouse_clicked(imgui::MouseButton::Middle) && mouse_hovered {
                    let (px, py) = prev_frame.map(|f| (f.mouse_x, f.mouse_y)).unwrap_or((0, 0));
                    self.update_mouse_position_for_frame(i, None, px, py, info.replay);
                    pending_edit = Some(pending_edit.map_or(i, |m| m.min(i)));
                }
            }

            if info.frame.is_mouse_clicked(imgui::MouseButton::Right)
                && !any_button_hovered
                && info.frame.is_window_hovered()
            {
                let row_pos = info.frame.item_rect_min();
                if mouse_pos.1 >= row_pos[1] && mouse_pos.1 <= row_pos[1] + INPUT_TABLE_HEIGHT {
                    self.is_selecting = MouseSelection::Right;
                    self.selection_start_index = i;
                    self.selection_end_index = i;
                    self.selection_column = None;
                }
            }
        }

        if float_count - clipped_below > 0.0 {
            info.frame.table_next_row_with_height(
                TableRowFlags::empty(),
                (float_count - clipped_below) * TOTAL_INPUT_TABLE_HEIGHT,
            );
        }

        pending_edit
    }

    fn check_selection(&mut self, info: &mut EmulatorContext) {
        match self.is_selecting {
            MouseSelection::Left => {
                if info.frame.is_mouse_released(imgui::MouseButton::Left) {
                    if let Some(key_index) = self.selection_column {
                        let start = usize::min(self.selection_start_index, self.selection_end_index);
                        let end = usize::max(self.selection_start_index, self.selection_end_index);
                        if start < self.states.len()
                            && end < self.states.len()
                            && start < info.replay.frame_count()
                            && key_index < self.keys.len()
                        {
                            let clamped_end = end.min(info.replay.frame_count() - 1);
                            for frame_index in start..=clamped_end {
                                if let Some(&cur_ks) = self.states.get(frame_index).and_then(|r| r.get(key_index)) {
                                    let mut target_state = cur_ks;
                                    target_state.click();
                                    self.update_replay_keystate(frame_index, key_index, target_state, info.replay);
                                }
                            }
                            self.notify_replay_edited(info, start, None);
                        }
                    }
                    self.is_selecting = MouseSelection::None;
                }
            },
            MouseSelection::Right => {
                if info.frame.is_mouse_released(imgui::MouseButton::Right) {
                    if info.request_context_menu() {
                        self.is_selecting = MouseSelection::Fixed;
                        self.context_menu = true;
                        self.context_menu_indices = (self.selection_start_index, self.selection_column);
                        if let Some(index) = self.selection_column {
                            if let Some(&ks) = self.states.get(self.selection_start_index).and_then(|r| r.get(index)) {
                                self.context_menu_keystate = ks;
                            }
                        }
                    }
                }
            },
            MouseSelection::Fixed => {},
            _ => {
                if !info.frame.is_any_mouse_down() {
                    self.is_selecting = MouseSelection::None;
                }
            },
        }
    }

    fn add_frames(&mut self, replay: &mut Replay, index: usize, count: usize, room_fps: u32) {
        if count != 0 {
            let clamped = index.min(replay.frame_count());
            for _ in 0..count {
                replay.insert_new_frame(clamped);
            }
            self.update_keys(replay, room_fps);
        }
    }

    fn delete_frames(&mut self, replay: &mut Replay, start: usize, end: usize, room_fps: u32) {
        let total = replay.frame_count();
        if total == 0 || start >= total || start > end {
            return;
        }
        let end = end.min(total - 1);

        if end + 1 >= total {
            replay.truncate_frames(start);
        } else {
            for _ in start..=end {
                replay.delete_frame(start);
                if start < self.states.len() {
                    self.states.remove(start);
                }
            }

            for key in 0..self.keys.len() {
                let start_pressed = if start == 0 {
                    false
                } else {
                    self.states
                        .get(start - 1)
                        .and_then(|r| r.get(key))
                        .map(|s| s.ends_in_press())
                        .unwrap_or(false)
                };

                if let Some(state) = self.update_keystate_front(start, key, start_pressed).copied() {
                    self.update_replay(start, key, replay, state);
                }
            }
        }

        self.update_keys(replay, room_fps);
    }

    fn update_replay(&mut self, frame_index: usize, key_index: usize, replay: &mut Replay, target_state: KeyState) {
        if key_index >= self.keys.len() {
            return;
        }
        if let Some(replay_frame) = replay.get_frame_mut(frame_index) {
            let target_vk = self.keys[key_index];
            let mut new_inputs: Vec<Input> = replay_frame
                .inputs
                .iter()
                .filter(|input| match input {
                    Input::KeyPress(key) | Input::KeyRelease(key) => *key != target_vk,
                    _ => true,
                })
                .cloned()
                .collect();

            target_state.push_key_inputs(target_vk, &mut new_inputs);
            replay_frame.inputs = new_inputs;

            if let Some(row) = self.states.get_mut(frame_index) {
                if let Some(slot) = row.get_mut(key_index) {
                    *slot = target_state;
                }
            }
        }
    }

    fn update_keystate(&mut self, frame_index: usize, key_index: usize, pressed: bool) {
        let Some(state) = self.states.get_mut(frame_index).and_then(|row| row.get_mut(key_index)) else {
            return;
        };

        macro_rules! invalid {
            () => {{
                println!("Warning: Invalid input order {}: {}", state.repr(), pressed);
                KeyState::Neutral
            }};
        }

        *state = match state {
            KeyState::Held => {
                if pressed {
                    KeyState::Held
                } else {
                    KeyState::HeldWillRelease
                }
            },
            KeyState::HeldWillRelease => {
                if pressed {
                    KeyState::HeldWillDouble
                } else {
                    invalid!()
                }
            },
            KeyState::HeldWillDouble => {
                if pressed {
                    invalid!()
                } else {
                    KeyState::HeldWillTriple
                }
            },
            KeyState::HeldWillTriple => invalid!(),

            KeyState::Neutral => {
                if pressed {
                    KeyState::NeutralWillPress
                } else {
                    KeyState::NeutralWillCactus
                }
            },
            KeyState::NeutralWillPress => {
                if pressed {
                    invalid!()
                } else {
                    KeyState::NeutralWillDouble
                }
            },
            KeyState::NeutralWillDouble => {
                if pressed {
                    KeyState::NeutralWillTriple
                } else {
                    invalid!()
                }
            },
            KeyState::NeutralWillTriple => invalid!(),

            _ => {
                if pressed {
                    KeyState::NeutralWillPress
                } else {
                    KeyState::HeldWillRelease
                }
            },
        };
    }

    fn update_keystate_front(&mut self, frame_index: usize, key_index: usize, start_pressed: bool) -> Option<&KeyState> {
        let state = self.states.get_mut(frame_index)?.get_mut(key_index)?;

        if state.starts_with_press() != start_pressed {
            *state = match state {
                KeyState::NeutralWillPress => KeyState::Held,
                KeyState::Neutral | KeyState::NeutralWillDouble | KeyState::NeutralDoubleEveryFrame => {
                    KeyState::HeldWillRelease
                },
                KeyState::NeutralWillTriple => KeyState::HeldWillDouble,
                KeyState::NeutralWillCactus => KeyState::HeldWillRelease,

                KeyState::HeldWillRelease => KeyState::Neutral,
                KeyState::Held | KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                    KeyState::NeutralWillPress
                },
                KeyState::HeldWillTriple => KeyState::NeutralWillDouble,
            }
        }

        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_trick_edit_sets_reads_shifts_and_clears() {
        let mut replay = Replay::new(10_000_000_000, 1);
        for _ in 0..10 {
            replay.new_frame();
        }
        let fps = 50; // 20 ms per frame

        assert!(set_frame_window_trick_delta_ms(&mut replay, 2, 3000, fps));
        assert!(set_frame_window_trick_delta_ms(&mut replay, 6, 2000, fps));

        assert_eq!(frame_window_trick_delta_ms(&replay, 2, fps), Some(3000));
        assert_eq!(frame_window_trick_delta_ms(&replay, 6, fps), Some(2000));
        assert_eq!(frame_window_trick_delta_ms(&replay, 3, fps), None);

        assert!(set_frame_window_trick_delta_ms(&mut replay, 2, 5000, fps));
        assert_eq!(frame_window_trick_delta_ms(&replay, 2, fps), Some(5000));
        assert_eq!(frame_window_trick_delta_ms(&replay, 6, fps), Some(2000));

        assert!(set_frame_window_trick_delta_ms(&mut replay, 2, 0, fps));
        assert_eq!(frame_window_trick_delta_ms(&replay, 2, fps), None);
        assert_eq!(frame_window_trick_delta_ms(&replay, 6, fps), Some(2000));

        assert_eq!(format_wt_cell(3000), "+3.0s");
        assert_eq!(format_wt_cell(250), "+250ms");
    }

    #[test]
    fn input_editor_add_pinned_key_and_edit_action() {
        let mut replay = Replay::new(0, 1);
        for _ in 0..4 {
            replay.new_frame();
        }
        let mut editor = InputEditWindow::new();
        let shift_vk = input::ramen2vk(RamenKey::LeftShift);
        editor.add_pinned_key(shift_vk, &mut replay, 50);
        assert_eq!(editor.keys, vec![shift_vk]);
        assert_eq!(editor.states.len(), 5);

        editor.update_replay_keystate(0, 0, KeyState::NeutralWillPress, &mut replay);
        assert!(replay.get_frame(0).unwrap().inputs.contains(&Input::KeyPress(shift_vk)));
        assert!(replay.get_frame(1).unwrap().inputs.contains(&Input::KeyRelease(shift_vk)));

        editor.update_replay_keystate(1, 0, KeyState::Held, &mut replay);
        assert!(replay.get_frame(1).unwrap().inputs.is_empty());
        assert!(replay.get_frame(2).unwrap().inputs.contains(&Input::KeyRelease(shift_vk)));

        editor.update_replay_keystate(3, 0, KeyState::NeutralWillCactus, &mut replay);
        assert!(replay.get_frame(3).unwrap().inputs.contains(&Input::KeyRelease(shift_vk)));

        editor.update_keys(&mut replay, 50);
        assert_eq!(editor.states[0][0], KeyState::NeutralWillPress);
        assert_eq!(editor.states[1][0], KeyState::Held);
        assert_eq!(editor.states[2][0], KeyState::HeldWillRelease);
        assert_eq!(editor.states[3][0], KeyState::NeutralWillCactus);
    }

    #[test]
    fn input_editor_add_after_and_delete_frames() {
        let mut replay = Replay::new(0, 1);
        for _ in 0..4 {
            replay.new_frame();
        }
        let z_vk = input::ramen2vk(RamenKey::Z);
        let mut editor = InputEditWindow::new();
        editor.add_pinned_key(z_vk, &mut replay, 50);
        editor.update_replay_keystate(1, 0, KeyState::NeutralWillPress, &mut replay);
        editor.update_replay_keystate(2, 0, KeyState::HeldWillRelease, &mut replay);

        editor.add_frames(&mut replay, 2, 2, 50);
        assert_eq!(replay.frame_count(), 6);
        assert!(replay.get_frame(1).unwrap().inputs.contains(&Input::KeyPress(z_vk)));
        assert!(replay.get_frame(4).unwrap().inputs.contains(&Input::KeyRelease(z_vk)));

        editor.delete_frames(&mut replay, 2, 3, 50);
        assert_eq!(replay.frame_count(), 4);
        assert_eq!(editor.states[1][0], KeyState::NeutralWillPress);
        assert_eq!(editor.states[2][0], KeyState::HeldWillRelease);
    }

    #[test]
    fn input_editor_columns_never_vanish_and_cap_at_imgui_limit() {
        let mut replay = Replay::new(0, 1);
        for _ in 0..3 {
            replay.new_frame();
        }
        let shift_vk = input::ramen2vk(RamenKey::LeftShift);
        replay.get_frame_mut(0).unwrap().inputs.push(Input::KeyPress(shift_vk));
        replay.get_frame_mut(0).unwrap().inputs.push(Input::KeyRelease(shift_vk));

        let mut editor = InputEditWindow::new();
        editor.update_keys(&mut replay, 50);
        assert_eq!(editor.keys, vec![shift_vk]);

        // Clearing the only press on `shift_vk` must keep the column pinned so ImGui doesn't drop it mid-edit!
        editor.update_replay_keystate(0, 0, KeyState::Neutral, &mut replay);
        editor.update_keys(&mut replay, 50);
        assert!(replay.get_frame(0).unwrap().inputs.is_empty());
        assert_eq!(editor.keys, vec![shift_vk]);

        // Explicitly pruning empty columns removes it
        editor.clean_unused_pinned_keys(&mut replay, 50);
        assert!(editor.keys.is_empty());

        // Adding > 60 keys caps safely at MAX_KEY_COLUMNS = 60 (total table columns <= 64)
        for vk in 1..=100u8 {
            editor.add_pinned_key(vk, &mut replay, 50);
        }
        assert_eq!(editor.keys.len(), MAX_KEY_COLUMNS);
        assert!(editor.keys.len() + InputEditWindow::ADDITIONAL_COLUMNS <= 64);
    }

    #[test]
    fn input_editor_cached_wt_deltas_match_exact_estimation() {
        let mut replay = Replay::new(5_000_000_000, 7);
        for _ in 0..8 {
            replay.new_frame();
        }
        let fps = 50;
        assert!(set_frame_window_trick_delta_ms(&mut replay, 1, 1200, fps));
        assert!(set_frame_window_trick_delta_ms(&mut replay, 5, 3400, fps));

        let cached = compute_all_wt_deltas(&replay, fps);
        assert_eq!(cached.len(), 8);
        for i in 0..8 {
            assert_eq!(cached[i], frame_window_trick_delta_ms(&replay, i, fps));
        }
    }

    #[test]
    fn input_editor_oob_edits_do_not_panic() {
        let mut replay = Replay::new(0, 1);
        let mut editor = InputEditWindow::new();
        editor.update_keys(&mut replay, 50);
        editor.update_replay_keystate(99, 99, KeyState::NeutralWillPress, &mut replay);
        editor.delete_frames(&mut replay, 5, 10, 50);
        assert!(!set_frame_window_trick_delta_ms(&mut replay, 0, 1000, 50));
    }
}

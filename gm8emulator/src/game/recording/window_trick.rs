use crate::{
    client_settings::{tr, Language},
    game::recording::{
        keybinds::{Binding, KeybindEditorState, Keybindings, WINDOW_TRICK_BINDINGS},
        record_settings::{GameKeySlot, RecordSettings},
        window::EmulatorContext,
        KeyState,
    },
    input,
};
use imgui::{CollapsingHeader, StyleColor};
use ramen::input::Key as RamenKey;
use std::time::Instant;

/// Max allowed Window Trick jump in a single frame (1 hour = 3,600,000 ms).
pub const MAX_WINDOW_TRICK_MS: i32 = 3_600_000;

/// Keyboard / focus side-effect applied alongside (or without) a Window Trick clock jump.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WindowTrickInputMode {
    /// Keep all current key states untouched and only advance `current_time` / audio clock.
    TimeOnly,
    /// Simulate `WM_KILLFOCUS` / unfocusing during window drag: cleanly release all held keys.
    ReleaseAll,
    /// Queue a 1-frame Cactus-Release (`KeyRelease` without `KeyPress`) on the Jump key (`Shift`).
    CactusJump,
    /// Release all held keys AND queue Cactus-Release on Jump (`Shift`).
    ReleaseAllAndCactusJump,
    /// Queue a 1-frame Cactus-Release on a user-chosen key (`custom_cactus_vk`).
    CactusCustomKey,
}

impl WindowTrickInputMode {
    pub const ALL: [Self; 5] = [
        Self::TimeOnly,
        Self::ReleaseAll,
        Self::CactusJump,
        Self::ReleaseAllAndCactusJump,
        Self::CactusCustomKey,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::TimeOnly => tr(lang, "Time Jump Only (keep keys as-is)", "Только скачок времени (клавиши не трогать)"),
            Self::ReleaseAll => tr(lang, "Release All Held Keys (WM_KILLFOCUS)", "Отпустить все зажатые клавиши (расфокус)"),
            Self::CactusJump => tr(lang, "Cactus-Release Jump (Shift)", "Cactus-Release прыжка (Shift)"),
            Self::ReleaseAllAndCactusJump => {
                tr(lang, "Release All + Cactus-Release Jump", "Отпустить все + Cactus-Release (Shift)")
            },
            Self::CactusCustomKey => tr(lang, "Cactus-Release on Custom Key", "Cactus-Release на выбранную клавишу"),
        }
    }
}

/// Computes target spoofed game clock (nanoseconds) for a Window Trick jump of `delta_ms`.
/// Returns `None` when `delta_ms == 0`.
pub fn compute_window_trick_target_time(current_nanos: u128, delta_ms: u64) -> Option<u128> {
    if delta_ms == 0 {
        None
    } else {
        Some(current_nanos.saturating_add(u128::from(delta_ms).saturating_mul(1_000_000)))
    }
}

/// Formats nanosecond game clock as `MM:SS.mmm (<ms> ms)`.
pub fn format_clock_ms(nanos: u128) -> String {
    let total_ms = nanos / 1_000_000;
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{:02}:{:02}.{:03} ({} ms)", mins, secs, ms, total_ms)
}

fn release_key_state(state: &mut KeyState) {
    match *state {
        KeyState::Held
        | KeyState::HeldWillRelease
        | KeyState::HeldWillDouble
        | KeyState::HeldWillTriple
        | KeyState::HeldDoubleEveryFrame => {
            *state = KeyState::HeldWillRelease;
        },
        KeyState::Neutral
        | KeyState::NeutralWillPress
        | KeyState::NeutralWillDouble
        | KeyState::NeutralWillTriple
        | KeyState::NeutralDoubleEveryFrame
        | KeyState::NeutralWillCactus => {
            *state = KeyState::Neutral;
        },
    }
}

fn arm_cactus_for_vk(vk: u8, keyboard_state: &mut [KeyState; 256], armed_special: &mut [bool; 256]) {
    let idx = usize::from(vk);
    if keyboard_state[idx].starts_with_press() {
        keyboard_state[idx] = KeyState::HeldWillRelease;
    } else {
        keyboard_state[idx] = KeyState::NeutralWillCactus;
        armed_special[idx] = true;
    }
}

/// Applies the chosen Window Trick keyboard effect onto `keyboard_state` and `armed_special`.
pub fn apply_window_trick_inputs(
    mode: WindowTrickInputMode,
    custom_vk: u8,
    keyboard_state: &mut [KeyState; 256],
    armed_special: &mut [bool; 256],
) {
    let jump_vk = input::ramen2vk(GameKeySlot::Jump.target_ramen_key());
    match mode {
        WindowTrickInputMode::TimeOnly => {},
        WindowTrickInputMode::ReleaseAll => {
            for (idx, ks) in keyboard_state.iter_mut().enumerate() {
                release_key_state(ks);
                armed_special[idx] = false;
            }
        },
        WindowTrickInputMode::CactusJump => {
            arm_cactus_for_vk(jump_vk, keyboard_state, armed_special);
        },
        WindowTrickInputMode::ReleaseAllAndCactusJump => {
            for (idx, ks) in keyboard_state.iter_mut().enumerate() {
                if idx != usize::from(jump_vk) {
                    release_key_state(ks);
                    armed_special[idx] = false;
                }
            }
            arm_cactus_for_vk(jump_vk, keyboard_state, armed_special);
        },
        WindowTrickInputMode::CactusCustomKey => {
            arm_cactus_for_vk(custom_vk, keyboard_state, armed_special);
        },
    }
}

const CUSTOM_KEY_CHOICES: [(&str, RamenKey); 8] = [
    ("Shift", RamenKey::LeftShift),
    ("Z", RamenKey::Z),
    ("Left", RamenKey::LeftArrow),
    ("Right", RamenKey::RightArrow),
    ("Up", RamenKey::UpArrow),
    ("Down", RamenKey::DownArrow),
    ("X", RamenKey::X),
    ("Space", RamenKey::Space),
];

/// Persistent UI state for the Window Trick TAS tool window.
pub struct WindowTrickState {
    pub delta_ms: i32,
    pub input_mode: WindowTrickInputMode,
    pub custom_cactus_vk: u8,
    pub hold_start: Option<Instant>,
    pub hotkey_hold_start: Option<Instant>,
    pub last_hold_ms: u64,
    pub auto_advance_on_hold_release: bool,
    keybind_editor: KeybindEditorState,
}

impl WindowTrickState {
    pub fn new() -> Self {
        Self {
            delta_ms: 1000,
            input_mode: WindowTrickInputMode::TimeOnly,
            custom_cactus_vk: input::ramen2vk(GameKeySlot::Jump.target_ramen_key()),
            hold_start: None,
            hotkey_hold_start: None,
            last_hold_ms: 0,
            auto_advance_on_hold_release: false,
            keybind_editor: KeybindEditorState::new(),
        }
    }

    pub fn is_capturing(&self) -> bool {
        self.keybind_editor.is_capturing()
    }

    pub fn active_hold_ms(&self) -> Option<u64> {
        self.hotkey_hold_start
            .or(self.hold_start)
            .map(|started| (started.elapsed().as_millis() as u64).min(MAX_WINDOW_TRICK_MS as u64))
    }

    pub fn arm_current(
        &self,
        new_time_delta_ms: &mut Option<u64>,
        keyboard_state: &mut [KeyState; 256],
        armed_special: &mut [bool; 256],
    ) {
        *new_time_delta_ms = (self.delta_ms > 0).then_some(self.delta_ms as u64);
        apply_window_trick_inputs(
            self.input_mode,
            self.custom_cactus_vk,
            keyboard_state,
            armed_special,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_hotkeys(
        &mut self,
        frame: &imgui::Ui,
        keybindings: &Keybindings,
        record_settings: &mut RecordSettings,
        new_time_delta_ms: &mut Option<u64>,
        window_trick_advance_req: &mut bool,
        keyboard_state: &mut [KeyState; 256],
        armed_special: &mut [bool; 256],
        can_advance: bool,
    ) {
        if keybindings.keybind_pressed(Binding::ToggleWindowTrick, frame) {
            record_settings.window_trick_open = !record_settings.window_trick_open;
            record_settings.save();
        }
        if keybindings.keybind_pressed(Binding::WindowTrickArm, frame) {
            self.arm_current(new_time_delta_ms, keyboard_state, armed_special);
        }
        if keybindings.keybind_pressed(Binding::WindowTrickApplyAdvance, frame) && can_advance {
            self.arm_current(new_time_delta_ms, keyboard_state, armed_special);
            *window_trick_advance_req = true;
        }
        if keybindings.keybind_pressed(Binding::WindowTrickReleaseAll, frame) {
            apply_window_trick_inputs(
                WindowTrickInputMode::ReleaseAll,
                self.custom_cactus_vk,
                keyboard_state,
                armed_special,
            );
        }
        if keybindings.keybind_pressed(Binding::WindowTrickCancel, frame) {
            *new_time_delta_ms = None;
            self.hold_start = None;
            self.hotkey_hold_start = None;
        }

        if keybindings.keybind_down(Binding::WindowTrickHold, frame) {
            if self.hotkey_hold_start.is_none() {
                self.hotkey_hold_start = Some(Instant::now());
            }
        } else if let Some(started) = self.hotkey_hold_start.take() {
            let elapsed_ms = (started.elapsed().as_millis() as u64).clamp(1, MAX_WINDOW_TRICK_MS as u64);
            self.last_hold_ms = elapsed_ms;
            self.delta_ms = elapsed_ms as i32;
            *new_time_delta_ms = Some(elapsed_ms);
            apply_window_trick_inputs(
                self.input_mode,
                self.custom_cactus_vk,
                keyboard_state,
                armed_special,
            );
            if self.auto_advance_on_hold_release && can_advance {
                *window_trick_advance_req = true;
            }
        }
    }

    pub fn draw_window(&mut self, info: &mut EmulatorContext) {
        if !info.record_settings.window_trick_open {
            self.hold_start = None;
            self.keybind_editor.cancel_capture();
            return;
        }

        let lang = info.client_settings.language;
        let title = format!("{}###WindowTrickWin", tr(lang, "Window Trick", "Window Trick (Трюк окна)"));
        let mut is_open = info.record_settings.window_trick_open;

        info.frame
            .window(&title)
            .opened(&mut is_open)
            .size([420.0, 480.0], imgui::Condition::FirstUseEver)
            .build(|| {
                let frame = info.frame;
                let cur_nanos = info.game.clock.as_nanos();
                let room_fps = info.game.room.speed.max(1);

                // 1. Live Clock & Armed Status Header
                frame.text(&format!(
                    "{}: {} | current_time: {}",
                    tr(lang, "Frame", "Кадр"),
                    info.config.current_frame,
                    format_clock_ms(cur_nanos)
                ));

                if let Some(armed_ms) = *info.new_time_delta_ms {
                    let target = compute_window_trick_target_time(cur_nanos, armed_ms).unwrap_or(cur_nanos);
                    frame.text_colored(
                        [1.0, 0.80, 0.28, 1.0],
                        &format!(
                            "{}: +{} ms -> {}",
                            tr(lang, "ARMED NEXT FRAME", "ГОТОВО НА СЛЕД. КАДР"),
                            armed_ms,
                            format_clock_ms(target)
                        ),
                    );
                } else if self.input_mode != WindowTrickInputMode::TimeOnly {
                    frame.text_colored(
                        [0.55, 0.85, 0.95, 1.0],
                        &format!(
                            "{}: 0 ms ({})",
                            tr(lang, "Mode ready", "Режим готов"),
                            tr(lang, "input/focus only", "только ввод/фокус")
                        ),
                    );
                } else {
                    frame.text_disabled(tr(lang, "Status: Idle (no pending clock jump)", "Статус: не подготовлено"));
                }

                frame.separator();

                // 2. Time Jump Controls
                frame.text(tr(
                    lang,
                    "Clock Jump (delta_ms added to current_time on next frame):",
                    "Скачок времени (добавляется к current_time на след. кадре):",
                ));

                frame.set_next_item_width(170.0);
                frame.input_int(tr(lang, "ms##wt_delta_ms", "мс##wt_delta_ms"), &mut self.delta_ms).build();
                self.delta_ms = self.delta_ms.clamp(0, MAX_WINDOW_TRICK_MS);

                frame.same_line();
                let approx_frames = (f64::from(self.delta_ms) / 1000.0) * f64::from(room_fps);
                frame.text_disabled(&format!(
                    "(~{:.1} {} @ {} FPS)",
                    approx_frames,
                    tr(lang, "frames", "кадр."),
                    room_fps
                ));

                // Presets row 1
                const ROW1: [(&str, i32); 5] = [
                    ("0 ms", 0),
                    ("+50 ms", 50),
                    ("+200 ms", 200),
                    ("+500 ms", 500),
                    ("+1 s", 1000),
                ];
                const ROW2: [(&str, i32); 5] = [
                    ("+3 s", 3000),
                    ("+5 s", 5000),
                    ("+10 s", 10000),
                    ("+30 s", 30000),
                    ("+1 min", 60000),
                ];
                for (idx, (lbl, val)) in ROW1.iter().enumerate() {
                    if idx > 0 {
                        frame.same_line();
                    }
                    if frame.small_button(format!("{}##wt_p1_{}", lbl, idx)) {
                        self.delta_ms = *val;
                    }
                }
                for (idx, (lbl, val)) in ROW2.iter().enumerate() {
                    if idx > 0 {
                        frame.same_line();
                    }
                    if frame.small_button(format!("{}##wt_p2_{}", lbl, idx)) {
                        self.delta_ms = *val;
                    }
                }

                frame.spacing();

                // Interactive Hold-to-Freeze simulator (mimics dragging the GM8 window titlebar)
                let avail_w = frame.content_region_avail()[0];
                let active_hold = self.hotkey_hold_start.or(self.hold_start);
                let holding_now = active_hold.is_some();
                let hold_bind = info.keybindings.binding_display(Binding::WindowTrickHold);
                let hold_label = if let Some(started) = active_hold {
                    let live_ms = started.elapsed().as_millis().min(u128::from(MAX_WINDOW_TRICK_MS as u32));
                    format!(
                        "{}: {} ms...###wt_hold_btn",
                        tr(lang, "HOLDING WINDOW", "УДЕРЖАНИЕ ОКНА"),
                        live_ms
                    )
                } else {
                    format!(
                        "{} [{}]###wt_hold_btn",
                        tr(
                            lang,
                            "Hold Mouse/Key (Simulate Window Drag)",
                            "Зажмите мышь/бинд (удержание окна)"
                        ),
                        hold_bind
                    )
                };
                let hold_col = frame.push_style_color(
                    StyleColor::Button,
                    if holding_now { [0.72, 0.45, 0.14, 1.0] } else { [0.24, 0.34, 0.48, 1.0] },
                );
                frame.button_with_size(&hold_label, [avail_w, 26.0]);
                hold_col.end();

                if frame.is_item_active() {
                    if self.hold_start.is_none() {
                        self.hold_start = Some(Instant::now());
                    }
                } else if let Some(started) = self.hold_start.take() {
                    let elapsed_ms = (started.elapsed().as_millis() as u64)
                        .clamp(1, MAX_WINDOW_TRICK_MS as u64);
                    self.last_hold_ms = elapsed_ms;
                    self.delta_ms = elapsed_ms as i32;
                    *info.new_time_delta_ms = Some(elapsed_ms);
                    apply_window_trick_inputs(
                        self.input_mode,
                        self.custom_cactus_vk,
                        info.keyboard_state,
                        info.armed_special,
                    );
                    if self.auto_advance_on_hold_release && *info.game_running && info.err_string.is_none() {
                        *info.window_trick_advance_req = true;
                    }
                }

                frame.checkbox(
                    format!(
                        "{}##wt_auto_adv_hold",
                        tr(
                            lang,
                            "Auto-advance 1 frame when releasing hold button",
                            "Автоматически шагнуть на 1 кадр при отпускании"
                        )
                    ),
                    &mut self.auto_advance_on_hold_release,
                );
                if self.last_hold_ms > 0 {
                    frame.text_disabled(&format!(
                        "{}: {} ms",
                        tr(lang, "Last measured hold", "Последнее удержание"),
                        self.last_hold_ms
                    ));
                }

                frame.separator();

                // 3. Keyboard / Focus Effect Mode
                frame.text(tr(lang, "Keyboard / Focus Effect on Frame:", "Эффект клавиатуры / фокуса на кадре:"));
                for mode in WindowTrickInputMode::ALL {
                    let mut selected = self.input_mode == mode;
                    if frame.radio_button_bool(mode.label(lang), selected) {
                        self.input_mode = mode;
                        selected = true;
                    }
                    let _ = selected;
                }

                if self.input_mode == WindowTrickInputMode::CactusCustomKey {
                    frame.indent();
                    frame.text_disabled(tr(lang, "Target key:", "Клавиша:"));
                    for (idx, (name, rkey)) in CUSTOM_KEY_CHOICES.iter().enumerate() {
                        frame.same_line();
                        let vk = input::ramen2vk(*rkey);
                        let active = self.custom_cactus_vk == vk;
                        let tok = if active {
                            Some(frame.push_style_color(StyleColor::Button, [0.28, 0.56, 0.38, 1.0]))
                        } else {
                            None
                        };
                        if frame.small_button(format!("{}##wt_ck_{}", name, idx)) {
                            self.custom_cactus_vk = vk;
                        }
                        if let Some(t) = tok {
                            t.end();
                        }
                    }
                    frame.unindent();
                }

                frame.separator();

                // 4. Arm / Apply / Cancel Buttons
                let half_w = ((avail_w - 6.0) * 0.5).floor();
                let arm_bind = info.keybindings.binding_display(Binding::WindowTrickArm);
                if frame.button_with_size(
                    &format!("{} ({})###wt_arm", tr(lang, "Arm Next", "Подготовить"), arm_bind),
                    [half_w, 24.0],
                ) {
                    self.arm_current(info.new_time_delta_ms, info.keyboard_state, info.armed_special);
                }

                frame.same_line();
                let apply_bind = info.keybindings.binding_display(Binding::WindowTrickApplyAdvance);
                let apply_tok = frame.push_style_color(StyleColor::Button, [0.70, 0.44, 0.14, 1.0]);
                if frame.button_with_size(
                    &format!("{} ({})###wt_apply_adv", tr(lang, "Apply +1", "Применить +1"), apply_bind),
                    [avail_w - half_w - 6.0, 24.0],
                ) && *info.game_running
                    && info.err_string.is_none()
                {
                    self.arm_current(info.new_time_delta_ms, info.keyboard_state, info.armed_special);
                    *info.window_trick_advance_req = true;
                }
                apply_tok.end();

                if info.new_time_delta_ms.is_some() {
                    let cancel_bind = info.keybindings.binding_display(Binding::WindowTrickCancel);
                    if frame.button_with_size(
                        &format!(
                            "{} ({})###wt_cancel",
                            tr(lang, "Cancel Armed Time Jump", "Отменить скачок времени"),
                            cancel_bind
                        ),
                        [avail_w, 20.0],
                    ) {
                        *info.new_time_delta_ms = None;
                    }
                }

                frame.separator();

                // 5. Dedicated Window Trick Hotkeys Editor
                if CollapsingHeader::new(format!(
                    "{}###wt_hotkeys_hdr",
                    tr(lang, "Window Trick Hotkeys", "Горячие клавиши Window Trick")
                ))
                .build(frame)
                {
                    let save_path = info.keybind_path.as_path();
                    self.keybind_editor.draw_filtered_table(
                        frame,
                        info.keybindings,
                        save_path,
                        lang,
                        "WTKeybinds##tbl",
                        WINDOW_TRICK_BINDINGS,
                    );
                }

                frame.separator();

                // 5. Built-in Quick Guide
                if CollapsingHeader::new(format!(
                    "{}###wt_guide_hdr",
                    tr(lang, "TAS Guide: How Window Trick Works", "Инструкция: применение Window Trick в TAS")
                ))
                .build(frame)
                {
                    if lang == Language::Russian {
                        frame.text_wrapped(
                            "1. Скачок current_time (+мс): в настоящем GM8 удержание заголовка окна замораживает \
                             цикл игры на N мс, пока реальные часы и потоки музыки продолжают идти. \
                             На следующем кадре current_time и позиции FMOD/SuperSound прыгают вперёд за 0 кадров.\n\
                             2. Скип avoidance / музыкальных фаз: задайте +мс (или зажмите кнопку удержания) и \
                             нажмите 'Применить +1 кадр' — таймеры босса по current_time / FMODInstanceGetPosition \
                             проскочат фазу атаки мгновенно.\n\
                             3. Cactus-Release / расфокус: при потере фокуса/перехвате заголовка клавиши могут \
                             дать Release без Press (vspeed *= 0.45 в воздухе) или отпустить все удержанные клавиши.\n\
                             4. Реплей и экспорт видео: прыжок сохраняется в .gmtas (frame.new_time), а звук \
                             автоматически пересинхронизируется при скачке > 100 мс.",
                        );
                    } else {
                        frame.text_wrapped(
                            "1. Clock Jump (+ms): dragging/holding the GM8 titlebar freezes the main step loop while \
                             wall-clock time and music threads keep running. On the next frame, current_time and \
                             FMOD/SuperSound positions jump forward in 0 game frames.\n\
                             2. Avoidance / Timer Skips: enter delta_ms (or use Hold Mouse) and click 'Apply & Advance +1' \
                             to skip clock-synced boss phases or timers instantaneously.\n\
                             3. Cactus-Release / Unfocus: simulate WM_KILLFOCUS key release or queue a 1-frame \
                             Cactus-Release (Release without Press) on Shift or a custom key.\n\
                             4. Deterministic Replays & Video: saved cleanly in .gmtas (frame.new_time), and audio \
                             re-syncs automatically on forward jumps > 100 ms.",
                        );
                    }
                }
            });

        if is_open != info.record_settings.window_trick_open {
            info.record_settings.window_trick_open = is_open;
            info.record_settings.save();
            if !is_open {
                self.keybind_editor.cancel_capture();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::replay::{Frame, Replay};

    #[test]
    fn window_trick_target_time_math() {
        assert_eq!(compute_window_trick_target_time(5_000_000_000, 0), None);
        assert_eq!(
            compute_window_trick_target_time(5_000_000_000, 1250),
            Some(6_250_000_000)
        );
        assert_eq!(compute_window_trick_target_time(u128::MAX - 10, 100), Some(u128::MAX));
    }

    #[test]
    fn window_trick_input_modes() {
        let jump_vk = usize::from(input::ramen2vk(GameKeySlot::Jump.target_ramen_key()));
        let right_vk = usize::from(input::ramen2vk(GameKeySlot::Right.target_ramen_key()));
        let shoot_vk = usize::from(input::ramen2vk(GameKeySlot::Shoot.target_ramen_key()));

        // TimeOnly touches nothing
        let mut kb = [KeyState::Neutral; 256];
        let mut armed = [false; 256];
        kb[right_vk] = KeyState::Held;
        apply_window_trick_inputs(WindowTrickInputMode::TimeOnly, jump_vk as u8, &mut kb, &mut armed);
        assert_eq!(kb[right_vk], KeyState::Held);
        assert_eq!(kb[jump_vk], KeyState::Neutral);

        // ReleaseAll releases Held and clears pending press
        kb[shoot_vk] = KeyState::NeutralWillPress;
        apply_window_trick_inputs(WindowTrickInputMode::ReleaseAll, jump_vk as u8, &mut kb, &mut armed);
        assert_eq!(kb[right_vk], KeyState::HeldWillRelease);
        assert_eq!(kb[shoot_vk], KeyState::Neutral);

        // CactusJump sets NeutralWillCactus + armed_special when neutral, HeldWillRelease when held
        let mut kb2 = [KeyState::Neutral; 256];
        let mut armed2 = [false; 256];
        apply_window_trick_inputs(WindowTrickInputMode::CactusJump, jump_vk as u8, &mut kb2, &mut armed2);
        assert_eq!(kb2[jump_vk], KeyState::NeutralWillCactus);
        assert!(armed2[jump_vk]);

        kb2[jump_vk] = KeyState::Held;
        kb2[right_vk] = KeyState::Held;
        apply_window_trick_inputs(
            WindowTrickInputMode::ReleaseAllAndCactusJump,
            jump_vk as u8,
            &mut kb2,
            &mut armed2,
        );
        assert_eq!(kb2[right_vk], KeyState::HeldWillRelease);
        assert_eq!(kb2[jump_vk], KeyState::HeldWillRelease);

        // Custom key cactus
        let mut kb3 = [KeyState::Neutral; 256];
        let mut armed3 = [false; 256];
        apply_window_trick_inputs(WindowTrickInputMode::CactusCustomKey, shoot_vk as u8, &mut kb3, &mut armed3);
        assert_eq!(kb3[shoot_vk], KeyState::NeutralWillCactus);
        assert!(armed3[shoot_vk]);
    }

    #[test]
    fn window_trick_replay_roundtrip_and_prefix_hash() {
        let mut r_plain = Replay::new(10_000_000_000, 12345);
        *r_plain.new_frame() = Frame {
            mouse_x: 100,
            mouse_y: 200,
            inputs: vec![],
            events: vec![],
            new_seed: None,
            new_time: None,
        };

        let mut r_wt = Replay::new(10_000_000_000, 12345);
        let jumped = compute_window_trick_target_time(10_000_000_000, 3500);
        *r_wt.new_frame() = Frame {
            mouse_x: 100,
            mouse_y: 200,
            inputs: vec![],
            events: vec![],
            new_seed: None,
            new_time: jumped,
        };

        assert_ne!(r_plain.prefix_hash(1), r_wt.prefix_hash(1));

        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let tmp_path = std::env::temp_dir().join(format!("opengmk_wt_replay_{}.gmtas", nanos));
        r_wt.to_file(&tmp_path).expect("write .gmtas");
        let loaded = Replay::from_file(&tmp_path).expect("read .gmtas");
        let _ = std::fs::remove_file(&tmp_path);

        assert_eq!(loaded.frame_count(), 1);
        assert_eq!(loaded.get_frame(0).unwrap().new_time, Some(13_500_000_000));
    }

    #[test]
    fn window_trick_arm_current_helper() {
        let mut state = WindowTrickState::new();
        state.delta_ms = 2500;
        state.input_mode = WindowTrickInputMode::CactusJump;

        let mut delta = None;
        let mut kb = [KeyState::Neutral; 256];
        let mut armed = [false; 256];
        state.arm_current(&mut delta, &mut kb, &mut armed);

        let jump_vk = usize::from(input::ramen2vk(GameKeySlot::Jump.target_ramen_key()));
        assert_eq!(delta, Some(2500));
        assert_eq!(kb[jump_vk], KeyState::NeutralWillCactus);
        assert!(armed[jump_vk]);

        state.delta_ms = 0;
        state.input_mode = WindowTrickInputMode::ReleaseAll;
        kb[jump_vk] = KeyState::Held;
        state.arm_current(&mut delta, &mut kb, &mut armed);
        assert_eq!(delta, None);
        assert_eq!(kb[jump_vk], KeyState::HeldWillRelease);
    }
}

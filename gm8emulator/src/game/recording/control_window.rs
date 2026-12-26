use crate::{
    client_settings::tr,
    game::{
        recording::{
            keybinds::Binding,
            overlay::{find_primary_player_position_cfg, TrajectoryPoint},
            window::{EmulatorContext, FrameStepperRequest, Window},
            InputMode, KeyState,
        },
        replay::{self, Frame, FrameRng},
        Game, GameClock, SceneChange,
    },
    imgui_utils::{UiCustomFunction, Vec2},
};

use super::popup_dialog::{string_input::RNGSelect, Dialog, DialogState};

pub struct ControlWindow {
    seed_text: String,
    rerecord_text: String,
    rng_select: RNGSelect,
    seed_base: (i32, i32, i32),
    cached_rerecords: u64,
    cached_seed_plain: Option<(i32, crate::client_settings::Language)>,
    cached_rerecord_lang: Option<crate::client_settings::Language>,
    playing_tas: bool,
    playback_accum: f64,
    last_tick: std::time::Instant,
    export_notice: Option<(String, std::time::Instant)>,
}

impl Window for ControlWindow {
    fn name(&self) -> String {
        "Control".to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let win_title = format!("{}###Control", tr(lang, "Control", "Управление"));
        info.frame.window(win_title).position([8.0, 8.0], imgui::Condition::FirstUseEver).build(|| {
            self.update_texts(info);

            let run_until_frame = if let Some(frame) = *info.run_until_frame {
                if frame > info.config.current_frame {
                    true
                } else {
                    *info.run_until_frame = None;
                    false
                }
            } else {
                false
            };

            let content_width = info.frame.content_region_avail()[0];

            let wt_adv = std::mem::replace(info.window_trick_advance_req, false);
            let next_frame_new_time = info.new_time_delta_ms.and_then(|d| {
                super::window_trick::compute_window_trick_target_time(info.game.clock.as_nanos(), d)
            });
            let adv_pressed = info.frame.button_with_size(&format!("{}###Advance", tr(lang, "Advance", "След. кадр")), [content_width, 20.0])
                || info.keybind_pressed(Binding::Advance)
                || wt_adv;
            if (adv_pressed || run_until_frame) && *info.game_running && info.err_string.is_none() {
                self.playing_tas = false;
                info.tas_assist.cancel_active_stepping();
                info.game.audio.set_output_enabled(false);
                info.tas_assist.ensure_next_frame_lethal_checked(
                    info.game,
                    info.renderer_state,
                    info.ui_renderer_state,
                    info.config,
                    info.replay,
                    info.keyboard_state,
                    info.mouse_state,
                    *info.new_mouse_pos,
                    info.new_rand.as_ref(),
                    next_frame_new_time,
                    info.record_settings,
                    info.object_classifier,
                    info.client_settings.low_end_mode,
                    *info.game_running,
                );
                let blocked = info.tas_assist.should_block_for_death(
                    info.config.current_frame,
                    info.record_settings.auto_stop_before_death,
                    adv_pressed,
                    lang,
                );
                if blocked {
                    *info.run_until_frame = None;
                } else {
                    self.advance_frame_internal(info, false);
                }
            }

            let has_future_frames = info.config.current_frame < info.replay.frame_count();
            let play_label = if self.playing_tas {
                format!("{}###PlayPauseTAS", tr(lang, "Pause TAS", "Пауза TAS"))
            } else {
                format!("{}###PlayPauseTAS", tr(lang, "Play TAS", "Играть TAS"))
            };
            let play_btn_col = if self.playing_tas {
                [0.24, 0.56, 0.34, 1.0]
            } else if has_future_frames {
                [0.20, 0.42, 0.68, 1.0]
            } else {
                [0.22, 0.24, 0.28, 0.7]
            };
            let col_tok = info.frame.push_style_color(imgui::StyleColor::Button, play_btn_col);
            let mut play_just_pressed = false;
            if info.frame.button_with_size(&play_label, [content_width, 20.0]) {
                if self.playing_tas {
                    self.playing_tas = false;
                    self.playback_accum = 0.0;
                    info.game.audio.set_output_enabled(false);
                } else if has_future_frames && *info.game_running && info.err_string.is_none() {
                    *info.run_until_frame = None;
                    info.tas_assist.cancel_active_stepping();
                    self.playing_tas = true;
                    self.playback_accum = 0.0;
                    self.last_tick = std::time::Instant::now();
                    play_just_pressed = true;
                }
            }
            col_tok.end();

            let half_w = ((content_width - 4.0) * 0.5).floor();
            let back_lbl = format!("< -1 ({})###StepBackBtn", info.keybindings.binding_display(Binding::StepBackward));
            let fwd_lbl = format!("+1 > ({})###StepFwdBtn", info.keybindings.binding_display(Binding::StepForward));
            if (info.frame.button_with_size(&back_lbl, [half_w, 20.0]) || info.keybind_pressed(Binding::StepBackward))
                && info.config.current_frame > 0
                && *info.startup_successful
                && info.err_string.is_none()
            {
                self.playing_tas = false;
                self.playback_accum = 0.0;
                *info.run_until_frame = None;
                info.game.audio.set_output_enabled(false);
                *info.frame_stepper_req = FrameStepperRequest::Backward;
            }
            info.frame.same_line();
            if (info.frame.button_with_size(&fwd_lbl, [content_width - half_w - 4.0, 20.0])
                || info.keybind_pressed(Binding::StepForward))
                && *info.game_running
                && info.err_string.is_none()
            {
                self.playing_tas = false;
                self.playback_accum = 0.0;
                *info.run_until_frame = None;
                info.tas_assist.cancel_active_stepping();
                info.game.audio.set_output_enabled(false);
                if info.config.current_frame < info.replay.frame_count() {
                    *info.frame_stepper_req = FrameStepperRequest::Forward;
                } else {
                    info.tas_assist.ensure_next_frame_lethal_checked(
                        info.game,
                        info.renderer_state,
                        info.ui_renderer_state,
                        info.config,
                        info.replay,
                        info.keyboard_state,
                        info.mouse_state,
                        *info.new_mouse_pos,
                        info.new_rand.as_ref(),
                        next_frame_new_time,
                        info.record_settings,
                        info.object_classifier,
                        info.client_settings.low_end_mode,
                        *info.game_running,
                    );
                    if !info.tas_assist.should_block_for_death(
                        info.config.current_frame,
                        info.record_settings.auto_stop_before_death,
                        true,
                        lang,
                    ) {
                        self.advance_frame_internal(info, false);
                    }
                }
            }

            if info.frame.is_key_pressed(imgui::Key::Escape) && (self.playing_tas || info.tas_assist.is_stepping_active()) {
                self.playing_tas = false;
                self.playback_accum = 0.0;
                info.tas_assist.cancel_active_stepping();
                info.game.audio.set_output_enabled(false);
            }

            if info.tas_assist.is_stepping_active()
                && !self.playing_tas
                && info.run_until_frame.is_none()
                && *info.game_running
                && info.err_string.is_none()
            {
                info.game.audio.set_output_enabled(false);
                let max_steps = if info.tas_assist.is_playing_shortcut() {
                    info.shortcut_finder.config.playback_speed.clamp(1, 8)
                } else {
                    4
                };
                for _ in 0..max_steps {
                    if !info.tas_assist.is_stepping_active() || !*info.game_running || info.err_string.is_some() {
                        break;
                    }
                    let was_hold_jump = matches!(
                        info.tas_assist.step_until,
                        crate::game::recording::tas_assist::StepUntilMode::HoldJumpFrames { .. }
                    );
                    if info.tas_assist.is_playing_shortcut() {
                        info.tas_assist.prepare_shortcut_frame(info.keyboard_state, info.armed_special);
                    } else if was_hold_jump {
                        info.tas_assist.prepare_hold_jump_frame(info.keyboard_state, info.armed_special);
                    }
                    if !info.tas_assist.is_playing_shortcut() {
                        info.tas_assist.refresh_preview(
                            info.game,
                            info.renderer_state,
                            info.ui_renderer_state,
                            info.config,
                            info.replay,
                            info.keyboard_state,
                            info.mouse_state,
                            *info.new_mouse_pos,
                            info.new_rand.as_ref(),
                            next_frame_new_time,
                            info.record_settings,
                            info.object_classifier,
                            info.client_settings.low_end_mode,
                            *info.game_running,
                            1000,
                        );
                        if info.tas_assist.should_block_for_death(
                            info.config.current_frame,
                            info.record_settings.auto_stop_before_death,
                            false,
                            lang,
                        ) {
                            break;
                        }
                    }
                    self.advance_frame_internal(info, false);
                    info.tas_assist.on_step_completed(
                        info.game,
                        info.record_settings,
                        info.object_classifier,
                        lang,
                    );
                }
            }

            if self.playing_tas {
                if !*info.game_running
                    || info.err_string.is_some()
                    || info.config.current_frame >= info.replay.frame_count()
                {
                    self.playing_tas = false;
                    self.playback_accum = 0.0;
                    info.game.audio.set_output_enabled(false);
                } else {
                    let now = std::time::Instant::now();
                    let dt = (now - self.last_tick).as_secs_f64().min(0.25);
                    self.last_tick = now;
                    self.playback_accum += dt;

                    let eff_fps = info.replay_settings.effective_playback_fps(info.game.room.speed);
                    let step_dt = 1.0 / f64::from(eff_fps);
                    info.game.audio.set_output_enabled(true);
                    let mut steps = 0usize;
                    while self.playback_accum >= step_dt
                        && steps < 8
                        && *info.game_running
                        && info.err_string.is_none()
                        && info.config.current_frame < info.replay.frame_count()
                    {
                        if info.record_settings.auto_stop_before_death {
                            info.tas_assist.ensure_next_frame_lethal_checked(
                                info.game,
                                info.renderer_state,
                                info.ui_renderer_state,
                                info.config,
                                info.replay,
                                info.keyboard_state,
                                info.mouse_state,
                                *info.new_mouse_pos,
                                info.new_rand.as_ref(),
                                next_frame_new_time,
                                info.record_settings,
                                info.object_classifier,
                                info.client_settings.low_end_mode,
                                *info.game_running,
                            );
                            if info.tas_assist.should_block_for_death(
                                info.config.current_frame,
                                true,
                                steps == 0 && play_just_pressed,
                                lang,
                            ) {
                                self.playing_tas = false;
                                self.playback_accum = 0.0;
                                info.game.audio.set_output_enabled(false);
                                break;
                            }
                        }
                        self.playback_accum -= step_dt;
                        self.advance_frame_internal(info, true);
                        steps += 1;
                    }
                    if steps >= 8 {
                        self.playback_accum = 0.0;
                    }

                    if info.config.current_frame >= info.replay.frame_count()
                        || !*info.game_running
                        || info.err_string.is_some()
                    {
                        self.playing_tas = false;
                        self.playback_accum = 0.0;
                        info.game.audio.set_output_enabled(false);
                        if info.config.current_frame >= info.replay.frame_count() && info.config.is_read_only {
                            info.config.is_read_only = false;
                            if let Some(error) = info.config.save() { *info.err_string = Some(error); }
                        }
                    }
                }
            }

            let qs_lbl = format!("{}###QuickSave", tr(lang, "Quick Save", "Быстрое сохр."));
            if (info.frame.button_with_size(&qs_lbl, [content_width, 20.0])
                || info.keybind_pressed(Binding::Quicksave)
              ) && *info.game_running
                && info.err_string.is_none()
            {
                info.savestate_save(info.config.quicksave_slot);
            }

            let ql_lbl = format!("{}###LoadQuicksave", tr(lang, "Load Quicksave", "Загрузить сохр."));
            if info.frame.button_with_size(&ql_lbl, [content_width, 20.0])
                || info.keybind_pressed(Binding::Quickload)
            {
                self.playing_tas = false;
                self.playback_accum = 0.0;
                info.game.audio.set_output_enabled(false);
                if *info.startup_successful {
                    info.savestate_load(info.config.quicksave_slot);
                }
            }

            let exp_lbl = format!("{}###ExportGmtas", tr(lang, "Export to .gmtas", "Экспорт в .gmtas"));
            if info.frame.button_with_size(&exp_lbl, [content_width, 20.0])
                || info.keybind_pressed(Binding::ExportGmtas)
            {
                if info.replay.frame_count() == 0 {
                    *info.err_string = Some(
                        tr(lang, "No recorded TAS frames to export.", "Нет записанных кадров TAS для экспорта.")
                            .to_owned(),
                    );
                } else {
                    let mut filepath = info.project_path.clone();
                    filepath.push("save.gmtas");
                    match info.replay.to_file(&filepath) {
                        Ok(()) => {
                            self.export_notice = Some((
                                format!(
                                    "{} ({} {})",
                                    tr(lang, "Exported save.gmtas", "Экспортирован save.gmtas"),
                                    info.replay.frame_count(),
                                    tr(lang, "frames", "кадров")
                                ),
                                std::time::Instant::now(),
                            ));
                        },
                        Err(replay::WriteError::IOErr(err)) => {
                            *info.err_string = Some(format!("Failed to write save.gmtas: {}", err))
                        },
                        Err(replay::WriteError::CompressErr(err)) => {
                            *info.err_string = Some(format!("Failed to compress save.gmtas: {}", err))
                        },
                        Err(replay::WriteError::SerializeErr(err)) => {
                            *info.err_string = Some(format!("Failed to serialize save.gmtas: {}", err))
                        },
                    }
                }
            }
            if let Some((msg, at)) = &self.export_notice {
                if at.elapsed() < std::time::Duration::from_secs(4) {
                    info.frame.text_colored([0.35, 0.90, 0.50, 1.0], msg);
                } else {
                    self.export_notice = None;
                }
            }

            let frame_text = match info.config.is_read_only {
                true => format!("{}: {}/{}", tr(lang, "Frame", "Кадр"), info.config.current_frame, info.replay.frame_count()),
                false => format!("{}: {}", tr(lang, "Frame", "Кадр"), info.config.current_frame),
            };
            info.frame.text(&frame_text);

            let seed_y = info.frame.cursor_pos()[1];
            if info.new_rand.is_some() {
                info.frame.text_colored([1.0, 0.5, 0.5, 1.0], &self.seed_text);
            } else {
                info.frame.text(&self.seed_text);
            }
            info.frame.text(&self.rerecord_text);
            info.frame.text(&info.fps_text);
            if let Some((cur, target)) = info.pending_seek_progress {
                info.frame.text_colored([1.0, 0.78, 0.25, 1.0], &format!("Sync: {}/{} (Esc)", cur, target));
            }
            if let Some(hold_ms) = info.window_trick_holding_ms {
                info.frame.text_colored([1.0, 0.68, 0.20, 1.0], &format!("WT HOLD: {} ms...", hold_ms));
            } else if let Some(wt_ms) = *info.new_time_delta_ms {
                info.frame.text_colored([1.0, 0.80, 0.28, 1.0], &format!("WT: +{} ms", wt_ms));
            }

            let keyboard_label = match info.config.full_keyboard {
                true => format!("{}###KeyboardLayout", tr(lang, "Simple Keyboard", "Простая клавиатура")),
                false => format!("{}###KeyboardLayout", tr(lang, "Full Keyboard", "Полная клавиатура")),
            };
            if info.frame.button_with_size(&keyboard_label, [content_width, 20.0])
                || info.keybind_pressed(Binding::ToggleKeyboard)
            {
                info.config.full_keyboard = !info.config.full_keyboard;
                if let Some(error) = info.config.save() { *info.err_string = Some(error); }
            }

            let input_label = match info.config.input_mode {
                InputMode::Direct => format!("{}###InputMethod", tr(lang, "Switch to mouse input", "Перекл. на ввод мышью")),
                InputMode::Mouse => format!("{}###InputMethod", tr(lang, "Switch to direct input", "Перекл. на прямой ввод")),
            };
            if info.frame.button_with_size(&input_label, [content_width, 20.0])
                || info.keybind_pressed(Binding::ToggleDirect)
            {
                info.config.input_mode = match info.config.input_mode {
                    InputMode::Mouse => InputMode::Direct,
                    InputMode::Direct => InputMode::Mouse,
                }
            }

            let read_only_label = match info.config.is_read_only {
                true => format!("{}###IsReadOnly", tr(lang, "Switch to Read/Write", "Вкл. запись (Read/Write)")),
                false => format!("{}###IsReadOnly", tr(lang, "Switch to Read-only", "Режим чтения (Read-only)")),
            };
            if info.frame.button_with_size(&read_only_label, [content_width, 20.0])
                || info.keybind_pressed(Binding::ToggleReadOnly)
            {
                info.config.is_read_only = !info.config.is_read_only;
                if let Some(error) = info.config.save() { *info.err_string = Some(error); }
            }

            let mouse_set_label = match info.config.set_mouse_using_textbox {
                true => format!("{}###mouse_set_label", tr(lang, "Set Mouse: textbox", "Мышь: ввод цифр")),
                false => format!("{}###mouse_set_label", tr(lang, "Set Mouse: clicking", "Мышь: клик")),
            };
            if info.frame.button_with_size(&mouse_set_label, [content_width, 20.0]) {
                info.config.set_mouse_using_textbox = !info.config.set_mouse_using_textbox;
                if let Some(error) = info.config.save() { *info.err_string = Some(error); }
            }

            let assist_col = info.frame.push_style_color(
                imgui::StyleColor::Button,
                if info.record_settings.tas_assist_open {
                    [0.24, 0.50, 0.36, 1.0]
                } else {
                    [0.20, 0.28, 0.42, 1.0]
                },
            );
            let assist_lbl = format!("{}###tas_assist_btn", tr(lang, "TAS Assist / Solvers", "TAS Assist / Брутфорсер"));
            if info.frame.button_with_size(&assist_lbl, [content_width, 20.0]) {
                info.record_settings.tas_assist_open = !info.record_settings.tas_assist_open;
                info.record_settings.save();
            }
            assist_col.end();

            let wt_col = info.frame.push_style_color(
                imgui::StyleColor::Button,
                if info.new_time_delta_ms.is_some() {
                    [0.72, 0.45, 0.14, 1.0]
                } else if info.record_settings.window_trick_open {
                    [0.24, 0.50, 0.36, 1.0]
                } else {
                    [0.20, 0.28, 0.42, 1.0]
                },
            );
            let wt_lbl = format!("{}###window_trick_btn", tr(lang, "Window Trick", "Window Trick (Трюк окна)"));
            if info.frame.button_with_size(&wt_lbl, [content_width, 20.0]) {
                info.record_settings.window_trick_open = !info.record_settings.window_trick_open;
                info.record_settings.save();
            }
            wt_col.end();

            let sf_col = info.frame.push_style_color(
                imgui::StyleColor::Button,
                if info.shortcut_finder.is_scanning() {
                    [0.72, 0.48, 0.14, 1.0]
                } else if info.shortcut_finder.current_solution().is_some()
                    || info.record_settings.shortcut_finder_open
                {
                    [0.20, 0.52, 0.36, 1.0]
                } else {
                    [0.20, 0.28, 0.42, 1.0]
                },
            );
            let sf_lbl = format!("{}###find_shortcut_btn", tr(lang, "Find Shortcut", "Поиск шортката"));
            if info.frame.button_with_size(&sf_lbl, [content_width, 20.0]) {
                info.record_settings.shortcut_finder_open = !info.record_settings.shortcut_finder_open;
                info.record_settings.save();
            }
            sf_col.end();

            if info.frame.button_with_size_and_pos(">", Vec2(18.0, 18.0), Vec2(content_width - 18.0, seed_y))
                || info.keybind_pressed(Binding::NextRand)
            {
                if let Some(rand) = &mut info.new_rand {
                    rand.increase();
                } else {
                    *info.new_rand = Some(FrameRng::Increment(1));
                }
            }

            if info.frame.is_item_hovered() && info.frame.is_mouse_clicked(imgui::MouseButton::Right) {
                info.request_context_menu();
            }
        });
    }

    fn is_open(&self) -> bool {
        true
    }

    fn show_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        let lang = info.client_settings.language;
        let current_increment = if let Some(FrameRng::Increment(amount)) = info.new_rand { *amount } else { 0 };
        *info.new_rand = if info.new_rand.is_some() && info.frame.menu_item(tr(lang, "Reset", "Сбросить")) {
            None
        } else if info.frame.menu_item(tr(lang, "Lock current seed", "Зафиксировать текущий сид")) {
            Some(FrameRng::Override(info.game.rand.seed()))
        } else if info.frame.menu_item(tr(lang, "+1 RNG call", "+1 сдвиг RNG")) {
            Some(FrameRng::Increment(current_increment.saturating_add(1)))
        } else if info.frame.menu_item(tr(lang, "+5 RNG calls", "+5 сдвигов RNG")) {
            Some(FrameRng::Increment(current_increment.saturating_add(5)))
        } else if info.frame.menu_item(tr(lang, "+10 RNG calls", "+10 сдвигов RNG")) {
            Some(FrameRng::Increment(current_increment.saturating_add(10)))
        } else if info.frame.menu_item(tr(lang, "+50 RNG calls", "+50 сдвигов RNG")) {
            Some(FrameRng::Increment(current_increment.saturating_add(50)))
        } else if info.frame.menu_item(tr(lang, "Pick RNG", "Выбрать RNG")) {
            info.request_modal(&mut self.rng_select);
            return false;
        } else {
            return true; // Keep context menu open if nothing was clicked
        };

        return false;
    }

    fn handle_modal(&mut self, info: &mut EmulatorContext) -> bool {
        match self.rng_select.show(info) {
            DialogState::Submit => {
                *info.new_rand = self.rng_select.get_result();
                false
            },
            DialogState::Open => true,
            _ => false,
        }
    }

    fn is_actively_animating(&self) -> bool {
        self.playing_tas
    }
}

impl ControlWindow {
    pub fn new() -> Self {
        ControlWindow {
            rerecord_text: format!("Re-Records: {}", 0),
            seed_text: format!("Seed: {}", 0),
            rng_select: RNGSelect::new("Pick RNG"),
            seed_base: (0, 0, 0), // Stores (base_seed, cycles, result_seed) to not have to re-calculate that every frame
            cached_rerecords: u64::MAX,
            cached_seed_plain: None,
            cached_rerecord_lang: None,
            playing_tas: false,
            playback_accum: 0.0,
            last_tick: std::time::Instant::now(),
            export_notice: None,
        }
    }

    fn update_texts(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        if self.cached_rerecords != info.config.rerecords || self.cached_rerecord_lang != Some(lang) {
            self.cached_rerecords = info.config.rerecords;
            self.cached_rerecord_lang = Some(lang);
            self.rerecord_text = format!("{}: {}", tr(lang, "Re-Records", "Перезаписи"), info.config.rerecords);
        }
        if let Some(rand) = info.new_rand {
            self.cached_seed_plain = None;
            self.seed_text = match *rand {
                FrameRng::Increment(amount) => {
                    if self.seed_base.0 != info.game.rand.seed() || self.seed_base.1 != amount {
                        let mut rng = info.game.rand.clone();
                        rng.advance(amount);
                        self.seed_base = (info.game.rand.seed(), amount, rng.seed());
                    }
                    format!("{}: +{} ({})", tr(lang, "Seed", "Сид"), self.seed_base.1, self.seed_base.2)
                },
                FrameRng::Override(new_seed) => {
                    format!("{} [LOCK]: {}", tr(lang, "Seed", "Сид"), new_seed)
                },
            }
        } else {
            let cur_seed = info.game.rand.seed();
            if self.cached_seed_plain != Some((cur_seed, lang)) {
                self.cached_seed_plain = Some((cur_seed, lang));
                self.seed_text = format!("{}: {}", tr(lang, "Seed", "Сид"), cur_seed);
            }
        }
    }

    #[allow(dead_code)]
    fn advance_frame(&mut self, info: &mut EmulatorContext) {
        self.advance_frame_internal(info, false);
    }

    fn advance_frame_internal(&mut self, info: &mut EmulatorContext, force_replay_existing: bool) {
        info.game.input.mouse_step();

        let consume_events = (info.config.is_read_only || force_replay_existing)
            && info.replay.get_frame(info.config.current_frame).is_some();
        let frame: &mut Frame;
        let mut current_frame: Frame;

        if consume_events {
            current_frame = info.replay.get_frame(info.config.current_frame).unwrap().clone();
            frame = &mut current_frame;
        } else {
            if info.config.is_read_only {
                // Playback reached the end in Read-Only mode: automatically switch to Read/Write
                // so continuing TAS creation records events and new inputs without panicking.
                info.config.is_read_only = false;
                if let Some(error) = info.config.save() { *info.err_string = Some(error); }
            }

            if info.config.current_frame > info.replay.frame_count() {
                info.config.current_frame = info.replay.frame_count();
            }

            // if we write a new frame in the middle of the recording, truncate all following frames
            if info.replay.frame_count() > info.config.current_frame {
                info.replay.truncate_frames(info.config.current_frame);
                info.record_history.truncate_after(info.config.current_frame);
                info.record_trajectory.truncate(info.config.current_frame + 1);
                *info.record_trajectory_version = info.record_trajectory_version.wrapping_add(1);
                info.config.rerecords += 1;
                if let Some(error) = info.config.save() { *info.err_string = Some(error); }
            }

            let new_frame = info.replay.new_frame();
            self.update_keyboard_state(info.keyboard_state, new_frame);
            self.update_mouse_state(info.mouse_state, new_frame);

            if let Some((x, y)) = *info.new_mouse_pos {
                new_frame.mouse_x = x;
                new_frame.mouse_y = y;
            }

            new_frame.new_seed = resolve_frame_rng_for_record(info.new_rand.as_ref(), &info.game.rand);

            if let Some(delta_ms) = *info.new_time_delta_ms {
                new_frame.new_time = super::window_trick::compute_window_trick_target_time(
                    info.game.clock.as_nanos(),
                    delta_ms,
                );
            }

            frame = new_frame;
        }

        let prev_frame = info.config.current_frame;
        if info.record_trajectory.len() <= prev_frame {
            info.record_trajectory.resize(prev_frame + 1, None);
        }
        if info.record_trajectory[prev_frame].is_none() {
            if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                info.game,
                info.object_classifier,
                info.record_settings.player_object_override,
                &info.record_settings.object_overrides,
                info.record_settings.revision,
                2,
            ) {
                info.record_trajectory[prev_frame] = Some(TrajectoryPoint {
                    room_id,
                    x,
                    y,
                    is_action_frame: false,
                });
                *info.record_trajectory_version = info.record_trajectory_version.wrapping_add(1);
            }
        }

        info.game.set_input_from_frame(frame);
        info.game.replay_consume_events = consume_events;
        let step_err = self.run_frame(info.game, info.renderer_state);
        info.game.replay_consume_events = false;

        if let Some(error) = step_err {
            *info.err_string = Some(error);
            *info.game_running = false;
        }

        info.config.current_frame += 1;

        if info.record_trajectory.len() <= info.config.current_frame {
            info.record_trajectory.resize(info.config.current_frame + 1, None);
        }
        if let Some((room_id, x, y)) = find_primary_player_position_cfg(
            info.game,
            info.object_classifier,
            info.record_settings.player_object_override,
            &info.record_settings.object_overrides,
            info.record_settings.revision,
            2,
        ) {
            let has_action = frame
                .inputs
                .iter()
                .any(|inp| matches!(inp, replay::Input::KeyPress(_) | replay::Input::MousePress(_)));
            info.record_trajectory[info.config.current_frame] = Some(TrajectoryPoint {
                room_id,
                x,
                y,
                is_action_frame: has_action,
            });
            *info.record_trajectory_version = info.record_trajectory_version.wrapping_add(1);
        }

        if !consume_events {
            for ev in info.game.stored_events.iter() {
                frame.events.push(ev.clone());
            }
        }
        info.game.stored_events.clear();
        for (i, state) in info.keyboard_state.iter_mut().enumerate() {
            state.reset_to(info.game.input.keyboard_check_direct(i as u8));
            if !matches!(state, KeyState::NeutralDoubleEveryFrame | KeyState::HeldDoubleEveryFrame) {
                info.armed_special[i] = false;
            }
        }
        for (i, state) in info.mouse_state.iter_mut().enumerate() {
            state.reset_to(info.game.input.mouse_check_button(i as i8 + 1));
            if !matches!(state, KeyState::NeutralDoubleEveryFrame | KeyState::HeldDoubleEveryFrame) {
                info.armed_mouse_special[i] = false;
            }
        }

        // Fake frame limiter stuff (don't actually frame-limit in record mode)
        if let GameClock::SpoofedNanos(t) = &mut info.game.clock {
            *t += 1_000_000_000 / info.game.room.speed.max(1) as u128;
        }
        if info.game.frame_counter == info.game.room.speed {
            info.game.fps = info.game.room.speed;
            info.game.frame_counter = 0;
        }
        info.game.frame_counter += 1;

        info.game.renderer.resize_framebuffer(info.config.ui_width.into(), info.config.ui_height.into(), true);
        info.game.renderer.set_view(
            0, 0,
            info.config.ui_width.into(),
            info.config.ui_height.into(),
            0.0,
            0, 0,
            info.config.ui_width.into(),
            info.config.ui_height.into(),
        );
        let (_, clear_good, _, clear_bad) = info.client_settings.active_palette().studio_grid_colours();
        info.game.renderer.clear_view(if *info.clean_state { clear_good } else { clear_bad }, 1.0);
        *info.renderer_state = info.game.renderer.state();
        info.game.renderer.set_state(info.ui_renderer_state);
        info.clear_context_menu();
        *info.new_rand = None;
        *info.new_time_delta_ms = None;
        *info.new_mouse_pos = None;

        info.update_instance_reports();
        *info.stepped_this_frame = true;
        info.tas_assist.on_frame_advanced();

        let checkpoint_frame = info.config.current_frame;
        if info.record_history.will_record_sim_checkpoint(checkpoint_frame) {
            let p_hash = info.replay.prefix_hash(checkpoint_frame);
            let ren_state = info.renderer_state.clone();
            info.record_history.record_sim_checkpoint(checkpoint_frame, p_hash, || {
                crate::game::savestate::SimSnapshot::capture(info.game, ren_state)
            });
        }
        if !info.game.room.show_colour || !info.game.auto_draw {
            let p_hash = info.replay.prefix_hash(checkpoint_frame);
            let clean_state = *info.clean_state;
            let ren_state = info.renderer_state.clone();
            info.record_history.record_full_checkpoint(checkpoint_frame, p_hash, || {
                let mut rep = info.replay.clone();
                rep.truncate_frames(checkpoint_frame);
                crate::game::savestate::SaveState::from(info.game, rep, ren_state, clean_state)
            });
        }
    }

    fn update_keyboard_state(&self, keyboard_state: &mut [KeyState; 256], frame: &mut Frame) {
        for (i, state) in keyboard_state.iter().enumerate() {
            let i = i as u8;
            state.push_key_inputs(i, &mut frame.inputs);
        }
    }

    fn update_mouse_state(&self, mouse_state: &mut [KeyState; 3], frame: &mut Frame) {
        for (i, state) in mouse_state.iter().enumerate() {
            state.push_mouse_inputs(i as i8 + 1, &mut frame.inputs);
        }
    }

    /// runs a frame of the game
    /// if an error occured it will return a message, otherwise None
    fn run_frame(&self, game: &mut Game, renderer_state: &crate::render::RendererState) -> Option<String> {
        let (w, h) = game.renderer.stored_size();

        game.renderer.set_suppress_draws(false);
        game.renderer.reset_target();
        game.renderer.set_state(&renderer_state);
        game.renderer.resize_framebuffer(w, h, false);
        game.renderer.set_view(
            0,
            0,
            game.unscaled_width as _,
            game.unscaled_height as _,
            0.0,
            0,
            0,
            game.unscaled_width as _,
            game.unscaled_height as _,
        );
        game.renderer.draw_stored(0, 0, w, h);
        if let Some(surf) = game.surface_target.and_then(|id| game.surfaces.get(id)) {
            game.renderer.set_target(surf.atlas_ref);
        }
        if let Err(e) = match game.frame() {
            Ok(()) => match game.scene_change {
                Some(SceneChange::Room(id)) => game.load_room(id),
                Some(SceneChange::Restart) => game.restart(),
                Some(SceneChange::End) => game.restart(),
                Some(SceneChange::Load(ref mut path)) => {
                    let path = std::mem::take(path);
                    game.load_gm_save(path)
                },
                None => Ok(()),
            },
            Err(e) => Err(e.into()),
        } {
            Some(format!("Game crashed: {}\n\nPlease load a savestate.", e))
        } else {
            None
        }
    }
}

fn resolve_frame_rng_for_record(
    new_rand: Option<&FrameRng>,
    current_rand: &crate::gml::rand::Random,
) -> Option<FrameRng> {
    new_rand.and_then(|rand| match *rand {
        FrameRng::Override(seed) => Some(FrameRng::Override(seed)),
        FrameRng::Increment(amount) if amount > 0 => {
            let mut rng = current_rand.clone();
            rng.advance(amount);
            Some(FrameRng::Override(rng.seed()))
        },
        FrameRng::Increment(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::resolve_frame_rng_for_record;
    use crate::{game::replay::FrameRng, gml::rand::Random};

    #[test]
    fn resolve_frame_rng_for_record_pins_exact_seed() {
        let mut rng = Random::new();
        rng.set_seed(12345);
        let cur_seed = rng.seed();

        let mut expected = rng.clone();
        for _ in 0..63 {
            expected.cycle();
        }
        assert_eq!(
            resolve_frame_rng_for_record(Some(&FrameRng::Increment(63)), &rng),
            Some(FrameRng::Override(expected.seed()))
        );
        assert_eq!(
            resolve_frame_rng_for_record(Some(&FrameRng::Override(cur_seed)), &rng),
            Some(FrameRng::Override(cur_seed))
        );
        assert_eq!(resolve_frame_rng_for_record(Some(&FrameRng::Increment(0)), &rng), None);
        assert_eq!(resolve_frame_rng_for_record(None, &rng), None);
    }
}

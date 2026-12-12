use crate::{
    client_settings::{tr, ClientSettings, Language},
    game::{
        recording::{
            overlay::{
                collect_viewports, compute_gm8_bbox_i32, draw_bullet_trajectories, predict_bullet_tracks_kinematic,
                resolve_player_mask_sprite, HitboxCategory, ObjectClassifier, PredictedBulletStep,
                PredictedBulletTrack,
            },
            record_settings::{BulletPredictionFilter, BulletPredictionMode, GameKeySlot, RecordSettings},
            KeyState, ProjectConfig,
        },
        replay::{self, Frame, FrameRng, Replay},
        savestate::SimSnapshot,
        Game, GameClock, GetAsset, SceneChange,
    },
    gml,
    imgui_utils::{TableColumnSetupCustomFunction, UiCustomFunction},
    input,
    render::{Renderer, RendererState},
};
use imgui::{ImColor32, TabBar, TabItem, TableColumnFlags, TableColumnSetup, TableFlags};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PredictedPoint {
    pub step_offset: usize,
    pub room_id: i32,
    pub x: f32,
    pub y: f32,
    pub vspeed: f32,
    pub landed: bool,
    pub dead: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewSignature {
    pub current_frame: usize,
    pub replay_len: usize,
    pub is_read_only: bool,
    pub rand_seed: i32,
    pub room_id: i32,
    pub player_id: Option<i32>,
    pub player_x_bits: u64,
    pub player_y_bits: u64,
    pub player_hspd_bits: u64,
    pub player_vspd_bits: u64,
    pub kb_hash: u64,
    pub mouse_hash: u64,
    pub new_mouse_pos: Option<(i32, i32)>,
    pub new_rand_key: Option<(u8, i32)>,
    pub new_time: Option<u128>,
    pub horizon: usize,
    pub settings_revision: u64,
    pub bullet_pred_enabled: bool,
    pub bullet_pred_exact: bool,
    pub bullet_pred_all_moving: bool,
    pub bullet_horizon: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum StepUntilMode {
    None,
    LandOnGround {
        saw_airborne: bool,
    },
    RoomChange {
        start_room: i32,
    },
    PlayerAlarmZero,
    ObjectCountChange {
        object_index: Option<i32>,
        target_name: String,
        initial_count: usize,
    },
    HoldJumpFrames {
        remaining_hold: usize,
        release_pending: bool,
        jump_vk: u8,
        dir_vk: Option<u8>,
        total_hold: usize,
    },
    PlayShortcut {
        steps: Vec<u16>,
        next_idx: usize,
        start_room: i32,
        total_steps: usize,
    },
}

impl StepUntilMode {
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JumpDirection {
    KeepCurrent,
    HoldLeft,
    HoldRight,
    Neutral,
}

impl JumpDirection {
    pub const ALL: [Self; 4] = [Self::KeepCurrent, Self::HoldLeft, Self::HoldRight, Self::Neutral];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::KeepCurrent => tr(lang, "Keep Current", "Текущее напр."),
            Self::HoldLeft => tr(lang, "Hold Left (<)", "Держать Влево (<)"),
            Self::HoldRight => tr(lang, "Hold Right (>)", "Держать Вправо (>)"),
            Self::Neutral => tr(lang, "No Horizontal", "Без влево/вправо"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct JumpSolveResult {
    pub hold_frames: usize,
    pub survived: bool,
    pub death_step: Option<usize>,
    pub landed_step: Option<usize>,
    pub peak_y: f64,
    pub end_x: f64,
    pub end_y: f64,
    pub min_hazard_px: Option<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RngGoal {
    Survive,
    MaxX,
    MinX,
    MinY,
    MaxHazardClearance,
}

impl RngGoal {
    pub const ALL: [Self; 5] = [
        Self::Survive,
        Self::MaxX,
        Self::MinX,
        Self::MinY,
        Self::MaxHazardClearance,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Survive => tr(lang, "Survive First", "Выживание"),
            Self::MaxX => tr(lang, "Maximize X", "Максимум X"),
            Self::MinX => tr(lang, "Minimize X", "Минимум X"),
            Self::MinY => tr(lang, "Highest Jump (Min Y)", "Выше всего (Min Y)"),
            Self::MaxHazardClearance => tr(lang, "Max Hazard Clearance", "Макс. дистанция до угроз"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RngSolveResult {
    pub increment: i32,
    pub resulting_seed: i32,
    pub survived: bool,
    pub death_step: Option<usize>,
    pub end_x: f64,
    pub end_y: f64,
    pub min_hazard_px: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerPhysicsSnapshot {
    pub inst_id: i32,
    pub room_id: i32,
    pub x: f64,
    pub y: f64,
    pub hspeed: f64,
    pub vspeed: f64,
    pub gravity: f64,
    pub alarm0: Option<i32>,
    pub djump: Option<f64>,
    pub solid_clear: [i32; 4], // Left, Right, Up, Down in integer pixels (capped at 999)
    pub nearest_hazard_px: Option<f64>,
}

#[repr(C)]
pub struct MagnifierBlitData {
    pub renderer: *mut Renderer,
    pub src_x: i32,
    pub src_y: i32,
    pub src_w: i32,
    pub src_h: i32,
    pub dst_x: i32,
    pub dst_y: i32,
    pub dst_w: u32,
    pub dst_h: u32,
    pub active: bool,
}

impl Default for MagnifierBlitData {
    fn default() -> Self {
        Self {
            renderer: std::ptr::null_mut(),
            src_x: 0,
            src_y: 0,
            src_w: 0,
            src_h: 0,
            dst_x: 0,
            dst_y: 0,
            dst_w: 0,
            dst_h: 0,
            active: false,
        }
    }
}

pub unsafe extern "C" fn magnifier_blit_callback(
    _draw_list: *const imgui::sys::ImDrawList,
    ptr: *const imgui::sys::ImDrawCmd,
) {
    let data = &*((*ptr).UserCallbackData as *const MagnifierBlitData);
    if data.active && !data.renderer.is_null() {
        (*data.renderer).draw_stored_region(
            data.src_x,
            data.src_y,
            data.src_w,
            data.src_h,
            data.dst_x,
            data.dst_y,
            data.dst_w,
            data.dst_h,
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CachedPlayerPhysicsKey {
    frame: usize,
    room_id: i32,
    inst_id: i32,
    x_bits: u64,
    y_bits: u64,
    hspd_bits: u64,
    vspd_bits: u64,
    settings_rev: u64,
}

struct PendingPreviewScan {
    sig: PreviewSignature,
    frames: Vec<Frame>,
    next_idx: usize,
    cursor: Option<SimSnapshot>,
    had_player: bool,
    start_x: f64,
    start_y: f64,
    start_room: i32,
    prev_vspeed: f64,
    prev_room: i32,
    end_x: f64,
    end_y: f64,
    first_land_step: Option<usize>,
    death_step: Option<usize>,
    player_dead: bool,
    points: Vec<PredictedPoint>,
    raw_bullet_tracks: HashMap<i32, (bool, Vec<PredictedBulletStep>)>,
    collect_bullets: Option<(usize, bool, usize)>,
    player_horizon: usize,
}

pub struct TasAssistState {
    cached_sig: Option<PreviewSignature>,
    last_checked_sig: Option<PreviewSignature>,
    pending_preview: Option<PendingPreviewScan>,
    cached_phys_key: Option<CachedPlayerPhysicsKey>,
    cached_phys: Option<PlayerPhysicsSnapshot>,
    pub preview_points: Vec<PredictedPoint>,
    pub bullet_tracks: Vec<PredictedBulletTrack>,
    pub preview_next_lethal: bool,
    pub auto_stop_warning_frame: Option<usize>,
    bypass_death_sig: Option<PreviewSignature>,
    pub step_until: StepUntilMode,
    pub step_status_msg: Option<String>,
    pub selected_watch_obj: Option<i32>,

    // Magnifier & Ruler state
    pub last_cursor_fb_pos: Option<[f32; 2]>,
    pub ruler_anchor_room: Option<(f64, f64)>,

    // Jump Timing Solver UI & results
    pub jump_dir: JumpDirection,
    pub jump_max_hold: i32,
    pub jump_horizon: i32,
    pub jump_results: Vec<JumpSolveResult>,

    // RNG Solver UI & results
    pub rng_max_shift: i32,
    pub rng_horizon: i32,
    pub rng_goal: RngGoal,
    pub rng_results: Vec<RngSolveResult>,
}

pub struct TasAssistUiCtx<'a> {
    pub frame: &'a imgui::Ui,
    pub game: &'a mut Game,
    pub game_running: &'a mut bool,
    pub err_string: &'a mut Option<String>,
    pub replay: &'a Replay,
    pub config: &'a ProjectConfig,
    pub keyboard_state: &'a mut [KeyState; 256],
    pub mouse_state: &'a [KeyState; 3],
    pub armed_special: &'a mut [bool; 256],
    pub new_mouse_pos: &'a Option<(i32, i32)>,
    pub new_rand: &'a mut Option<FrameRng>,
    pub renderer_state: &'a RendererState,
    pub ui_renderer_state: &'a RendererState,
    pub run_until_frame: &'a mut Option<usize>,
    pub record_settings: &'a mut RecordSettings,
    pub client_settings: &'a ClientSettings,
    pub object_classifier: &'a mut ObjectClassifier,
}

impl TasAssistState {
    pub fn new() -> Self {
        Self {
            cached_sig: None,
            last_checked_sig: None,
            pending_preview: None,
            cached_phys_key: None,
            cached_phys: None,
            preview_points: Vec::new(),
            bullet_tracks: Vec::new(),
            preview_next_lethal: false,
            auto_stop_warning_frame: None,
            bypass_death_sig: None,
            step_until: StepUntilMode::None,
            step_status_msg: None,
            selected_watch_obj: None,
            last_cursor_fb_pos: None,
            ruler_anchor_room: None,
            jump_dir: JumpDirection::KeepCurrent,
            jump_max_hold: 20,
            jump_horizon: 35,
            jump_results: Vec::new(),
            rng_max_shift: 100,
            rng_horizon: 20,
            rng_goal: RngGoal::Survive,
            rng_results: Vec::new(),
        }
    }

    pub fn invalidate_preview(&mut self) {
        self.cached_sig = None;
        self.last_checked_sig = None;
        self.pending_preview = None;
        self.cached_phys_key = None;
        self.preview_next_lethal = false;
    }

    pub fn on_frame_advanced(&mut self) {
        self.cached_sig = None;
        self.last_checked_sig = None;
        self.pending_preview = None;
        self.cached_phys_key = None;
        self.preview_next_lethal = false;
        self.preview_points.retain_mut(|pt| {
            if pt.step_offset > 1 {
                pt.step_offset -= 1;
                true
            } else {
                false
            }
        });
        if let Some(first_dead) = self.preview_points.iter().find(|p| p.dead) {
            if first_dead.step_offset == 1 {
                self.preview_next_lethal = true;
            }
        }
    }

    pub fn needs_preview_refresh(&self, record_settings: &RecordSettings, game_running: bool) -> bool {
        if !game_running {
            return false;
        }
        let want_any = record_settings.show_future_preview
            || record_settings.show_bullet_prediction
            || record_settings.auto_stop_before_death;
        want_any && (self.cached_sig.is_none() || self.pending_preview.is_some())
    }

    pub fn is_preview_scanning(&self) -> bool {
        self.pending_preview.is_some()
    }

    pub fn cancel_active_stepping(&mut self) {
        self.step_until = StepUntilMode::None;
    }

    pub fn is_stepping_active(&self) -> bool {
        self.step_until.is_active()
    }

    pub fn is_playing_shortcut(&self) -> bool {
        matches!(self.step_until, StepUntilMode::PlayShortcut { .. })
    }

    pub fn shortcut_playback_progress(&self) -> Option<(usize, usize)> {
        if let StepUntilMode::PlayShortcut {
            next_idx,
            total_steps,
            ..
        } = &self.step_until
        {
            Some((*next_idx, *total_steps))
        } else {
            None
        }
    }

    pub fn start_play_shortcut(&mut self, steps: Vec<u16>, start_room: i32) {
        if steps.is_empty() {
            return;
        }
        let total_steps = steps.len();
        self.step_status_msg = None;
        self.step_until = StepUntilMode::PlayShortcut {
            steps,
            next_idx: 0,
            start_room,
            total_steps,
        };
    }

    pub fn prepare_shortcut_frame(&mut self, keyboard_state: &mut [KeyState; 256], armed_special: &mut [bool; 256]) {
        if let StepUntilMode::PlayShortcut {
            steps,
            next_idx,
            ..
        } = &self.step_until
        {
            if let Some(&mask) = steps.get(*next_idx) {
                crate::game::recording::shortcut_finder::apply_mask_to_keyboard_state(
                    keyboard_state,
                    armed_special,
                    mask,
                );
            }
        }
    }

    pub fn get_or_inspect_player_physics(
        &mut self,
        game: &Game,
        current_frame: usize,
        classifier: &ObjectClassifier,
        record_settings: &RecordSettings,
    ) -> Option<PlayerPhysicsSnapshot> {
        let basic = inspect_player_basic(game, classifier);
        let key = CachedPlayerPhysicsKey {
            frame: current_frame,
            room_id: game.room.id,
            inst_id: basic.map(|b| b.0).unwrap_or(-1),
            x_bits: basic.map(|b| b.2.to_bits()).unwrap_or(0),
            y_bits: basic.map(|b| b.3.to_bits()).unwrap_or(0),
            hspd_bits: basic.map(|b| b.4.to_bits()).unwrap_or(0),
            vspd_bits: basic.map(|b| b.5.to_bits()).unwrap_or(0),
            settings_rev: record_settings.revision,
        };
        if self.cached_phys_key == Some(key) {
            return self.cached_phys;
        }
        let res = inspect_player_physics(game, classifier, record_settings.player_mask_override);
        self.cached_phys_key = Some(key);
        self.cached_phys = res;
        res
    }

    pub fn should_block_for_death(
        &mut self,
        current_frame: usize,
        auto_stop_enabled: bool,
        allow_single_override: bool,
        lang: Language,
    ) -> bool {
        if !auto_stop_enabled || !self.preview_next_lethal {
            return false;
        }
        if allow_single_override
            && self.auto_stop_warning_frame == Some(current_frame)
            && self.bypass_death_sig.is_some()
            && self.bypass_death_sig == self.last_checked_sig
        {
            self.bypass_death_sig = None;
            self.auto_stop_warning_frame = None;
            return false;
        }
        self.auto_stop_warning_frame = Some(current_frame);
        self.bypass_death_sig = self.last_checked_sig.clone().or_else(|| self.cached_sig.clone());
        self.step_until = StepUntilMode::None;
        self.step_status_msg = Some(
            tr(
                lang,
                "Auto-stopped 1 frame before death! Press Advance again to step anyway.",
                "Авто-стоп за 1 кадр до смерти! Нажмите Advance ещё раз, чтобы шагнуть всё равно.",
            )
            .to_owned(),
        );
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn build_preview_sig(
        game: &Game,
        config: &ProjectConfig,
        replay: &Replay,
        keyboard_state: &[KeyState; 256],
        mouse_state: &[KeyState; 3],
        new_mouse_pos: Option<(i32, i32)>,
        new_rand: Option<&FrameRng>,
        new_time: Option<u128>,
        record_settings: &RecordSettings,
        classifier: &mut ObjectClassifier,
        low_end_mode: bool,
    ) -> (
        PreviewSignature,
        Option<(i32, i32, f64, f64, f64, f64)>,
        bool,
        bool,
        bool,
        usize,
        usize,
        bool,
        usize,
    ) {
        let want_player_sim = record_settings.show_future_preview || record_settings.auto_stop_before_death;
        let want_bullet_exact =
            record_settings.show_bullet_prediction && record_settings.bullet_prediction_mode == BulletPredictionMode::ExactSim;
        let want_bullet_kinematic =
            record_settings.show_bullet_prediction && record_settings.bullet_prediction_mode == BulletPredictionMode::Kinematic;

        let player_horizon = if record_settings.show_future_preview {
            let max_h = if low_end_mode { 15 } else { 60 };
            record_settings.future_preview_frames.clamp(5, max_h)
        } else if record_settings.auto_stop_before_death {
            1
        } else {
            0
        };
        let bullet_horizon = if record_settings.show_bullet_prediction {
            let max_bh = if low_end_mode && want_bullet_exact { 20 } else { 60 };
            record_settings.bullet_prediction_frames.clamp(5, max_bh)
        } else {
            0
        };
        let max_tracks = if low_end_mode { 64 } else { 160 };
        let include_other = record_settings.bullet_prediction_filter == BulletPredictionFilter::AllMoving;

        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );

        let initial_basic = inspect_player_basic(game, classifier);
        let sig = PreviewSignature {
            current_frame: config.current_frame,
            replay_len: replay.frame_count(),
            is_read_only: config.is_read_only,
            rand_seed: game.rand.seed(),
            room_id: game.room.id,
            player_id: initial_basic.map(|b| b.0),
            player_x_bits: initial_basic.map(|b| b.2.to_bits()).unwrap_or(0),
            player_y_bits: initial_basic.map(|b| b.3.to_bits()).unwrap_or(0),
            player_hspd_bits: initial_basic.map(|b| b.4.to_bits()).unwrap_or(0),
            player_vspd_bits: initial_basic.map(|b| b.5.to_bits()).unwrap_or(0),
            kb_hash: hash_key_states(keyboard_state),
            mouse_hash: hash_mouse_states(mouse_state),
            new_mouse_pos,
            new_rand_key: new_rand.map(|r| match r {
                FrameRng::Increment(n) => (1, *n),
                FrameRng::Override(s) => (2, *s),
            }),
            new_time,
            horizon: player_horizon,
            settings_revision: record_settings.revision,
            bullet_pred_enabled: record_settings.show_bullet_prediction,
            bullet_pred_exact: want_bullet_exact,
            bullet_pred_all_moving: include_other,
            bullet_horizon,
        };
        (
            sig,
            initial_basic,
            want_player_sim,
            want_bullet_exact,
            want_bullet_kinematic,
            player_horizon,
            bullet_horizon,
            include_other,
            max_tracks,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ensure_next_frame_lethal_checked(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        config: &ProjectConfig,
        replay: &Replay,
        keyboard_state: &[KeyState; 256],
        mouse_state: &[KeyState; 3],
        new_mouse_pos: Option<(i32, i32)>,
        new_rand: Option<&FrameRng>,
        new_time: Option<u128>,
        record_settings: &RecordSettings,
        classifier: &mut ObjectClassifier,
        low_end_mode: bool,
        game_running: bool,
    ) {
        if !record_settings.auto_stop_before_death || !game_running {
            return;
        }
        let (sig, initial_basic, ..) = Self::build_preview_sig(
            game,
            config,
            replay,
            keyboard_state,
            mouse_state,
            new_mouse_pos,
            new_rand,
            new_time,
            record_settings,
            classifier,
            low_end_mode,
        );
        if self.last_checked_sig.as_ref() == Some(&sig) || self.cached_sig.as_ref() == Some(&sig) {
            return;
        }
        if self.auto_stop_warning_frame != Some(config.current_frame)
            || self.bypass_death_sig.as_ref() != Some(&sig)
        {
            self.bypass_death_sig = None;
            if self.auto_stop_warning_frame != Some(config.current_frame) {
                self.auto_stop_warning_frame = None;
            }
        }

        let frames = build_speculative_frames(
            1,
            config.current_frame,
            config.is_read_only,
            replay,
            keyboard_state,
            mouse_state,
            new_mouse_pos,
            new_rand.cloned(),
            new_time,
            (game.input.mouse_x(), game.input.mouse_y()),
        );
        let Some(fdata) = frames.first() else {
            return;
        };

        let saved_live = SimSnapshot::capture(game, game_renderer_state.clone());
        let had_player = initial_basic.is_some();
        let prev_room = game.room.id;

        game.renderer.set_state(game_renderer_state);
        let prev_suppress = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.speculative_sim = true;

        game.input.mouse_step();
        game.set_input_from_frame(fdata);
        game.replay_consume_events = !fdata.events.is_empty();

        let mut fatal_restart = false;
        let step_err = match game.frame() {
            Ok(()) => match game.scene_change {
                Some(SceneChange::Room(id)) => game.load_room(id),
                Some(SceneChange::Restart) | Some(SceneChange::End) => {
                    fatal_restart = true;
                    game.restart()
                },
                Some(SceneChange::Load(ref mut path)) => {
                    fatal_restart = true;
                    let p = std::mem::take(path);
                    game.load_gm_save(p)
                },
                None => Ok(()),
            },
            Err(e) => Err(e.into()),
        };
        game.replay_consume_events = false;
        game.stored_events.clear();

        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );
        let cur_p = inspect_player_basic(game, classifier);
        let dead = if step_err.is_err() || fatal_restart {
            true
        } else if had_player && cur_p.is_none() {
            if game.room.id == prev_room {
                true
            } else {
                has_death_or_gameover_object(game)
            }
        } else {
            false
        };

        let _ = saved_live.restore(game);
        game.speculative_sim = false;
        game.renderer.set_suppress_draws(prev_suppress);
        game.audio.set_suppress_output(prev_sup_audio);
        game.renderer.set_state(ui_renderer_state);

        self.preview_next_lethal = dead;
        self.last_checked_sig = Some(sig.clone());
        if !record_settings.show_future_preview && !record_settings.show_bullet_prediction {
            self.cached_sig = Some(sig);
        }
    }

    /// Recomputes cached lookahead preview incrementally within `budget_us`.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh_preview(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        config: &ProjectConfig,
        replay: &Replay,
        keyboard_state: &[KeyState; 256],
        mouse_state: &[KeyState; 3],
        new_mouse_pos: Option<(i32, i32)>,
        new_rand: Option<&FrameRng>,
        new_time: Option<u128>,
        record_settings: &RecordSettings,
        classifier: &mut ObjectClassifier,
        low_end_mode: bool,
        game_running: bool,
        budget_us: u64,
    ) {
        let want_player_sim = record_settings.show_future_preview || record_settings.auto_stop_before_death;
        let want_bullet_exact =
            record_settings.show_bullet_prediction && record_settings.bullet_prediction_mode == BulletPredictionMode::ExactSim;
        let want_bullet_kinematic =
            record_settings.show_bullet_prediction && record_settings.bullet_prediction_mode == BulletPredictionMode::Kinematic;

        if !game_running || (!want_player_sim && !want_bullet_exact && !want_bullet_kinematic) {
            self.cached_sig = None;
            self.last_checked_sig = None;
            self.pending_preview = None;
            self.preview_points.clear();
            self.bullet_tracks.clear();
            self.preview_next_lethal = false;
            return;
        }

        let (
            sig,
            initial_basic,
            want_player_sim,
            want_bullet_exact,
            want_bullet_kinematic,
            player_horizon,
            bullet_horizon,
            include_other,
            max_tracks,
        ) = Self::build_preview_sig(
            game,
            config,
            replay,
            keyboard_state,
            mouse_state,
            new_mouse_pos,
            new_rand,
            new_time,
            record_settings,
            classifier,
            low_end_mode,
        );

        if self.cached_sig.as_ref() == Some(&sig) && self.pending_preview.is_none() {
            return;
        }

        if self.auto_stop_warning_frame != Some(config.current_frame)
            || self.bypass_death_sig.as_ref() != Some(&sig)
        {
            self.bypass_death_sig = None;
            if self.auto_stop_warning_frame != Some(config.current_frame) {
                self.auto_stop_warning_frame = None;
            }
        }

        if !want_player_sim && want_bullet_kinematic {
            self.pending_preview = None;
            self.preview_points.clear();
            self.preview_next_lethal = false;
            self.bullet_tracks = predict_bullet_tracks_kinematic(
                game,
                classifier,
                bullet_horizon,
                include_other,
                max_tracks,
                initial_basic.map(|b| (b.2, b.3)),
            );
            self.cached_sig = Some(sig.clone());
            self.last_checked_sig = Some(sig);
            return;
        }

        let resuming = self.pending_preview.as_ref().map(|p| p.sig == sig).unwrap_or(false);
        let saved_live = SimSnapshot::capture(game, game_renderer_state.clone());

        let mut scan = if resuming {
            let s = self.pending_preview.take().unwrap();
            if let Some(cur) = s.cursor.as_ref() {
                let _ = cur.restore(game);
            } else {
                game.renderer.set_state(game_renderer_state);
            }
            s
        } else {
            game.renderer.set_state(game_renderer_state);
            self.preview_next_lethal = false;
            let sim_horizon = player_horizon.max(if want_bullet_exact { bullet_horizon } else { 0 }).max(1);
            let frames = build_speculative_frames(
                sim_horizon,
                config.current_frame,
                config.is_read_only,
                replay,
                keyboard_state,
                mouse_state,
                new_mouse_pos,
                new_rand.cloned(),
                new_time,
                (game.input.mouse_x(), game.input.mouse_y()),
            );
            let collect_bullets = want_bullet_exact.then_some((bullet_horizon, include_other, max_tracks));
            let mut raw_bullet_tracks = HashMap::new();
            if let Some((_, inc_other, _)) = collect_bullets {
                collect_bullet_step_samples(game, classifier, inc_other, 0, false, &mut raw_bullet_tracks);
            }
            let start_x = initial_basic.map(|b| b.2).unwrap_or(0.0);
            let start_y = initial_basic.map(|b| b.3).unwrap_or(0.0);
            PendingPreviewScan {
                sig: sig.clone(),
                frames,
                next_idx: 0,
                cursor: None,
                had_player: initial_basic.is_some(),
                start_x,
                start_y,
                start_room: game.room.id,
                prev_vspeed: initial_basic.map(|b| b.5).unwrap_or(0.0),
                prev_room: game.room.id,
                end_x: start_x,
                end_y: start_y,
                first_land_step: None,
                death_step: None,
                player_dead: false,
                points: Vec::with_capacity(sim_horizon),
                raw_bullet_tracks,
                collect_bullets,
                player_horizon,
            }
        };

        let prev_suppress = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.speculative_sim = true;

        let budget = Duration::from_micros(budget_us.max(250));
        let start_time = Instant::now();
        let mut stepped = 0usize;
        let mut finished = false;

        while scan.next_idx < scan.frames.len() && (stepped == 0 || start_time.elapsed() < budget) {
            let fdata = &scan.frames[scan.next_idx];
            let step_num = scan.next_idx + 1;
            scan.next_idx += 1;
            stepped += 1;

            game.input.mouse_step();
            game.set_input_from_frame(fdata);
            game.replay_consume_events = !fdata.events.is_empty();

            let mut fatal_restart = false;
            let step_err = match game.frame() {
                Ok(()) => match game.scene_change {
                    Some(SceneChange::Room(id)) => game.load_room(id),
                    Some(SceneChange::Restart) | Some(SceneChange::End) => {
                        fatal_restart = true;
                        game.restart()
                    },
                    Some(SceneChange::Load(ref mut path)) => {
                        fatal_restart = true;
                        let p = std::mem::take(path);
                        game.load_gm_save(p)
                    },
                    None => Ok(()),
                },
                Err(e) => Err(e.into()),
            };
            game.replay_consume_events = false;
            game.stored_events.clear();
            if let GameClock::SpoofedNanos(t) = &mut game.clock {
                *t += 1_000_000_000 / game.room.speed.max(1) as u128;
            }
            if game.frame_counter == game.room.speed {
                game.fps = game.room.speed;
                game.frame_counter = 0;
            }
            game.frame_counter += 1;

            classifier.ensure_classified_with(
                game,
                record_settings.player_object_override,
                &record_settings.object_overrides,
                record_settings.revision,
                2,
            );

            if let Some((b_horizon, inc_other, _)) = scan.collect_bullets {
                if step_num <= b_horizon && game.room.id == scan.start_room && step_err.is_ok() && !fatal_restart {
                    collect_bullet_step_samples(game, classifier, inc_other, step_num, true, &mut scan.raw_bullet_tracks);
                }
            }

            if !scan.player_dead {
                let cur_p = inspect_player_basic(game, classifier);
                let dead = if step_err.is_err() || fatal_restart {
                    true
                } else if scan.had_player && cur_p.is_none() {
                    if game.room.id == scan.prev_room {
                        true
                    } else {
                        has_death_or_gameover_object(game)
                    }
                } else {
                    false
                };

                if let Some((_pid, proom, px, py, _ph, pv)) = cur_p {
                    scan.end_x = px;
                    scan.end_y = py;
                    let landed = (scan.prev_vspeed.abs() > 1e-4 || scan.first_land_step.is_none())
                        && pv.abs() <= 1e-4
                        && scan.prev_vspeed >= 0.0
                        && is_player_grounded(game, classifier, record_settings.player_mask_override);
                    if landed && scan.first_land_step.is_none() {
                        scan.first_land_step = Some(step_num);
                    }
                    scan.prev_vspeed = pv;
                    scan.prev_room = proom;
                    scan.points.push(PredictedPoint {
                        step_offset: step_num,
                        room_id: proom,
                        x: px as f32,
                        y: py as f32,
                        vspeed: pv as f32,
                        landed,
                        dead,
                    });
                } else {
                    scan.points.push(PredictedPoint {
                        step_offset: step_num,
                        room_id: game.room.id,
                        x: scan.end_x as f32,
                        y: scan.end_y as f32,
                        vspeed: scan.prev_vspeed as f32,
                        landed: false,
                        dead,
                    });
                }

                if dead {
                    scan.death_step = Some(step_num);
                    scan.player_dead = true;
                }
            }

            if step_err.is_err()
                || fatal_restart
                || (scan.player_dead && scan.collect_bullets.map(|(bh, _, _)| step_num >= bh).unwrap_or(true))
            {
                finished = true;
                break;
            }
        }

        if scan.next_idx >= scan.frames.len() {
            finished = true;
        }
        if !finished {
            scan.cursor = Some(SimSnapshot::capture(game, game.renderer.state()));
        } else {
            scan.cursor = None;
        }

        let _ = saved_live.restore(game);
        game.speculative_sim = false;
        game.renderer.set_suppress_draws(prev_suppress);
        game.audio.set_suppress_output(prev_sup_audio);
        game.renderer.set_state(ui_renderer_state);

        self.preview_next_lethal = scan.death_step == Some(1);
        if record_settings.show_future_preview {
            let mut pts = scan.points.clone();
            pts.truncate(scan.player_horizon);
            self.preview_points = pts;
        } else {
            self.preview_points.clear();
        }

        if want_bullet_exact {
            let focus = if scan.had_player {
                (scan.start_x, scan.start_y)
            } else {
                (f64::from(game.room.width) * 0.5, f64::from(game.room.height) * 0.5)
            };
            self.bullet_tracks = finalize_bullet_tracks(&scan.raw_bullet_tracks, scan.start_room, focus, max_tracks);
        } else if want_bullet_kinematic {
            if !resuming {
                self.bullet_tracks = predict_bullet_tracks_kinematic(
                    game,
                    classifier,
                    bullet_horizon,
                    include_other,
                    max_tracks,
                    initial_basic.map(|b| (b.2, b.3)),
                );
            }
        } else {
            self.bullet_tracks.clear();
        }

        self.cached_sig = Some(sig.clone());
        self.last_checked_sig = Some(sig);
        self.pending_preview = if finished { None } else { Some(scan) };
    }

    pub fn prepare_hold_jump_frame(
        &mut self,
        keyboard_state: &mut [KeyState; 256],
        armed_special: &mut [bool; 256],
    ) {
        if let StepUntilMode::HoldJumpFrames {
            remaining_hold,
            release_pending,
            jump_vk,
            dir_vk,
            ..
        } = &mut self.step_until
        {
            let jvk = usize::from(*jump_vk);
            let left_vk = usize::from(input::ramen2vk(GameKeySlot::Left.target_ramen_key()));
            let right_vk = usize::from(input::ramen2vk(GameKeySlot::Right.target_ramen_key()));

            if let Some(dvk) = *dir_vk {
                let dvk_usize = usize::from(dvk);
                if dvk_usize == left_vk {
                    keyboard_state[left_vk] = if keyboard_state[left_vk].starts_with_press() {
                        KeyState::Held
                    } else {
                        KeyState::NeutralWillPress
                    };
                    keyboard_state[right_vk] = if keyboard_state[right_vk].starts_with_press() {
                        KeyState::HeldWillRelease
                    } else {
                        KeyState::Neutral
                    };
                } else if dvk_usize == right_vk {
                    keyboard_state[right_vk] = if keyboard_state[right_vk].starts_with_press() {
                        KeyState::Held
                    } else {
                        KeyState::NeutralWillPress
                    };
                    keyboard_state[left_vk] = if keyboard_state[left_vk].starts_with_press() {
                        KeyState::HeldWillRelease
                    } else {
                        KeyState::Neutral
                    };
                }
            }

            if *remaining_hold > 0 {
                keyboard_state[jvk] = if keyboard_state[jvk].starts_with_press() {
                    KeyState::Held
                } else {
                    KeyState::NeutralWillPress
                };
                armed_special[jvk] = false;
            } else if *release_pending {
                keyboard_state[jvk] = if keyboard_state[jvk].starts_with_press() {
                    KeyState::HeldWillRelease
                } else {
                    KeyState::NeutralWillDouble
                };
                armed_special[jvk] = !keyboard_state[jvk].starts_with_press();
            }
        }
    }

    /// Evaluates whether an active `StepUntilMode` should stop after advancing one frame.
    pub fn on_step_completed(
        &mut self,
        game: &Game,
        record_settings: &RecordSettings,
        classifier: &mut ObjectClassifier,
        lang: Language,
    ) {
        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );
        match &mut self.step_until {
            StepUntilMode::None => {},
            StepUntilMode::LandOnGround { saw_airborne } => {
                if let Some(p) = inspect_player_physics(game, classifier, record_settings.player_mask_override) {
                    if p.vspeed.abs() > 1e-4 || p.solid_clear[3] > 0 {
                        *saw_airborne = true;
                    }
                    if *saw_airborne && p.vspeed.abs() <= 1e-4 && p.solid_clear[3] == 0 {
                        self.step_until = StepUntilMode::None;
                        self.step_status_msg = Some(tr(lang, "Reached ground.", "Достигнута земля.").to_owned());
                    }
                } else {
                    self.step_until = StepUntilMode::None;
                }
            },
            StepUntilMode::RoomChange { start_room } => {
                if game.room.id != *start_room {
                    self.step_until = StepUntilMode::None;
                    self.step_status_msg = Some(format!(
                        "{}: {}",
                        tr(lang, "Entered room", "Переход в комнату"),
                        game.room.id
                    ));
                }
            },
            StepUntilMode::PlayerAlarmZero => {
                if let Some(p) = inspect_player_physics(game, classifier, record_settings.player_mask_override) {
                    match p.alarm0 {
                        Some(a) if a <= 0 => {
                            self.step_until = StepUntilMode::None;
                            self.step_status_msg =
                                Some(tr(lang, "alarm[0] triggered / reached 0.", "alarm[0] сработал / <= 0.").to_owned());
                        },
                        None => {
                            self.step_until = StepUntilMode::None;
                        },
                        _ => {},
                    }
                } else {
                    self.step_until = StepUntilMode::None;
                }
            },
            StepUntilMode::ObjectCountChange {
                object_index,
                target_name,
                initial_count,
            } => {
                let count = count_matching_objects(game, *object_index, classifier);
                if count != *initial_count {
                    let msg = format!(
                        "{}: {} ({} -> {})",
                        tr(lang, "Count changed", "Изменение кол-ва"),
                        target_name,
                        initial_count,
                        count
                    );
                    self.step_until = StepUntilMode::None;
                    self.step_status_msg = Some(msg);
                }
            },
            StepUntilMode::HoldJumpFrames {
                remaining_hold,
                release_pending,
                total_hold,
                ..
            } => {
                if *remaining_hold > 0 {
                    *remaining_hold -= 1;
                    if *remaining_hold == 0 && !*release_pending {
                        let h = *total_hold;
                        self.step_until = StepUntilMode::None;
                        self.step_status_msg = Some(format!(
                            "{} ({}f)",
                            tr(lang, "Finished jump hold", "Прыжок выполнен"),
                            h
                        ));
                    }
                } else if *release_pending {
                    let h = *total_hold;
                    self.step_until = StepUntilMode::None;
                    self.step_status_msg = Some(format!(
                        "{} ({}f)",
                        tr(lang, "Finished jump hold & release", "Прыжок и отпуск выполнены"),
                        h
                    ));
                } else {
                    self.step_until = StepUntilMode::None;
                }
            },
            StepUntilMode::PlayShortcut {
                steps,
                next_idx,
                start_room,
                total_steps,
            } => {
                *next_idx += 1;
                let entered_new_room = game.room.id != *start_room && !has_death_or_gameover_object(game);
                if *next_idx >= *total_steps
                    || *next_idx >= steps.len()
                    || (entered_new_room && *next_idx >= steps.len().saturating_sub(1))
                {
                    let total = *total_steps;
                    self.step_until = StepUntilMode::None;
                    self.step_status_msg = Some(format!(
                        "{} ({}f)",
                        tr(lang, "Shortcut completed", "Шорткат выполнен"),
                        total
                    ));
                }
            },
        }
    }

    pub fn draw_window(&mut self, info: &mut TasAssistUiCtx<'_>) {
        if !info.record_settings.tas_assist_open {
            return;
        }
        let lang = info.client_settings.language;
        let mut is_open = info.record_settings.tas_assist_open;
        let title = format!(
            "{}###TasAssistWindow",
            tr(lang, "TAS Assist & Solvers", "TAS Assist и Брутфорсер")
        );
        let mut settings_changed = false;

        info.frame
            .window(title)
            .opened(&mut is_open)
            .position([315.0, 210.0], imgui::Condition::FirstUseEver)
            .size([410.0, 460.0], imgui::Condition::FirstUseEver)
            .build(|| {
                if !*info.game_running || info.err_string.is_some() {
                    info.frame.text_colored(
                        [1.0, 0.45, 0.45, 1.0],
                        tr(lang, "Game is not running or has crashed.", "Игра не запущена или упала с ошибкой."),
                    );
                    return;
                }

                info.object_classifier.ensure_classified_with(
                    info.game,
                    info.record_settings.player_object_override,
                    &info.record_settings.object_overrides,
                    info.record_settings.revision,
                    2,
                );

                TabBar::new("##tas_assist_tabs").build(info.frame, || {
                    TabItem::new(format!("{}##tas_tab_assist", tr(lang, "Assist & Step", "Помощник / Шаги"))).build(
                        info.frame,
                        || {
                            info.frame.spacing();
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_fut",
                                    tr(lang, "Future Jump/Arc Preview (Ctrl+P)", "Предсказание траектории (Ctrl+P)")
                                ),
                                &mut info.record_settings.show_future_preview,
                            );
                            if info.record_settings.show_future_preview {
                                let max_h = if info.client_settings.low_end_mode { 15 } else { 60 };
                                let mut hor = (info.record_settings.future_preview_frames as i32).clamp(5, max_h);
                                if info.frame
                                    .slider_config(
                                        format!("{}##ta_hor", tr(lang, "Lookahead", "Горизонт")),
                                        5,
                                        max_h,
                                    )
                                    .display_format("%d frames")
                                    .build(&mut hor)
                                {
                                    info.record_settings.future_preview_frames = hor as usize;
                                    settings_changed = true;
                                }
                            }
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_bpred",
                                    tr(
                                        lang,
                                        "Boss / Avoidance Bullet Prediction (Ctrl+B)",
                                        "Предсказание пуль (Ctrl+B)"
                                    )
                                ),
                                &mut info.record_settings.show_bullet_prediction,
                            );
                            if info.record_settings.show_bullet_prediction {
                                let max_bh = if info.client_settings.low_end_mode
                                    && info.record_settings.bullet_prediction_mode == BulletPredictionMode::ExactSim
                                {
                                    20
                                } else {
                                    60
                                };
                                let mut bhor = (info.record_settings.bullet_prediction_frames as i32).clamp(5, max_bh);
                                if info.frame
                                    .slider_config(
                                        format!("{}##ta_bhor", tr(lang, "Bullet Lookahead", "Горизонт пуль")),
                                        5,
                                        max_bh,
                                    )
                                    .display_format("%d frames")
                                    .build(&mut bhor)
                                {
                                    info.record_settings.bullet_prediction_frames = bhor as usize;
                                    settings_changed = true;
                                }
                                if info.frame.radio_button_bool(
                                    format!("{}##ta_bp_ex", tr(lang, "Exact Sim", "Симуляция")),
                                    info.record_settings.bullet_prediction_mode == BulletPredictionMode::ExactSim,
                                ) {
                                    info.record_settings.bullet_prediction_mode = BulletPredictionMode::ExactSim;
                                    settings_changed = true;
                                }
                                info.frame.same_line();
                                if info.frame.radio_button_bool(
                                    format!("{}##ta_bp_kin", tr(lang, "Fast Physics", "Физика")),
                                    info.record_settings.bullet_prediction_mode == BulletPredictionMode::Kinematic,
                                ) {
                                    info.record_settings.bullet_prediction_mode = BulletPredictionMode::Kinematic;
                                    settings_changed = true;
                                }
                                info.frame.same_line();
                                if info.frame.radio_button_bool(
                                    format!("{}##ta_bp_haz", tr(lang, "Hazards", "Угрозы")),
                                    info.record_settings.bullet_prediction_filter == BulletPredictionFilter::HazardsOnly,
                                ) {
                                    info.record_settings.bullet_prediction_filter = BulletPredictionFilter::HazardsOnly;
                                    settings_changed = true;
                                }
                                info.frame.same_line();
                                if info.frame.radio_button_bool(
                                    format!("{}##ta_bp_all", tr(lang, "All Moving", "Все")),
                                    info.record_settings.bullet_prediction_filter == BulletPredictionFilter::AllMoving,
                                ) {
                                    info.record_settings.bullet_prediction_filter = BulletPredictionFilter::AllMoving;
                                    settings_changed = true;
                                }
                            }
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_death",
                                    tr(lang, "Auto-Stop 1 Frame Before Death", "Авто-стоп за 1 кадр до смерти")
                                ),
                                &mut info.record_settings.auto_stop_before_death,
                            );
                            if self.auto_stop_warning_frame == Some(info.config.current_frame)
                                && self.preview_next_lethal
                            {
                                info.frame.text_colored(
                                    [1.0, 0.42, 0.35, 1.0],
                                    tr(
                                        lang,
                                        "WARN: Next frame kills the player! Press Advance once more to bypass.",
                                        "ВНИМАНИЕ: Следующий кадр убьёт игрока! Нажмите Advance ещё раз для пропуска.",
                                    ),
                                );
                            }

                            info.frame.separator();
                            info.frame.text(tr(lang, "HUD, Magnifier & Ruler:", "HUD, Лупа и Линейка:"));
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_hud",
                                    tr(lang, "Physics & Subpixel HUD", "HUD физики и субпикселей")
                                ),
                                &mut info.record_settings.show_physics_hud,
                            );
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_mag",
                                    tr(lang, "Pixel Magnifier PiP (Ctrl+G)", "Экранная лупа PiP (Ctrl+G)")
                                ),
                                &mut info.record_settings.magnifier_enabled,
                            );
                            if info.record_settings.magnifier_enabled {
                                info.frame.same_line();
                                for z in [2u8, 4u8, 8u8] {
                                    let active = info.record_settings.magnifier_zoom == z;
                                    let tok = active.then(|| {
                                        info.frame.push_style_color(imgui::StyleColor::Button, [0.22, 0.52, 0.36, 1.0])
                                    });
                                    if info.frame.small_button(&format!("{}x##mag_z{}", z, z)) {
                                        info.record_settings.magnifier_zoom = z;
                                        settings_changed = true;
                                    }
                                    if let Some(t) = tok {
                                        t.end();
                                    }
                                    if z != 8 {
                                        info.frame.same_line();
                                    }
                                }
                                settings_changed |= info.frame.checkbox(
                                    format!(
                                        "{}##ta_mag_mouse",
                                        tr(lang, "Center Magnifier on Mouse Cursor", "Центрировать лупу на курсоре")
                                    ),
                                    &mut info.record_settings.magnifier_follow_mouse,
                                );
                            }
                            settings_changed |= info.frame.checkbox(
                                format!(
                                    "{}##ta_ruler",
                                    tr(lang, "Pixel Ruler Overlay (Alt+Hover on Game)", "Линейка пикселей (или зажмите Alt)")
                                ),
                                &mut info.record_settings.ruler_enabled,
                            );
                            if info.record_settings.ruler_enabled || self.ruler_anchor_room.is_some() {
                                info.frame.same_line();
                                if info.frame.small_button(format!(
                                    "{}##ta_clr_anchor",
                                    tr(lang, "Reset Anchor", "Сброс якоря")
                                )) {
                                    self.ruler_anchor_room = None;
                                }
                            }

                            info.frame.separator();
                            info.frame.text(tr(lang, "Step Until Event (ESC to stop):", "Шаг до события (ESC = стоп):"));
                            let player_now = inspect_player_physics(
                                info.game,
                                info.object_classifier,
                                info.record_settings.player_mask_override,
                            );
                            let avail = info.frame.content_region_avail()[0];
                            let hw = ((avail - 6.0) * 0.5).max(80.0);

                            if info.frame.button_with_size(
                                format!("{}###su_land", tr(lang, "Until Land on Ground", "До приземления")),
                                [hw, 24.0],
                            ) {
                                *info.run_until_frame = None;
                                self.step_status_msg = None;
                                let saw_airborne = player_now
                                    .as_ref()
                                    .map(|p| p.vspeed.abs() > 1e-4 || p.solid_clear[3] > 0)
                                    .unwrap_or(false);
                                self.step_until = StepUntilMode::LandOnGround { saw_airborne };
                            }
                            info.frame.same_line();
                            if info.frame.button_with_size(
                                format!("{}###su_room", tr(lang, "Until Room Change", "До смены комнаты")),
                                [avail - hw - 6.0, 24.0],
                            ) {
                                *info.run_until_frame = None;
                                self.step_status_msg = None;
                                self.step_until = StepUntilMode::RoomChange {
                                    start_room: info.game.room.id,
                                };
                            }

                            let has_alarm0 = player_now.as_ref().and_then(|p| p.alarm0).map(|a| a > 0).unwrap_or(false);
                            if info.frame.button_with_size(
                                format!(
                                    "{}###su_alarm0",
                                    if has_alarm0 {
                                        tr(lang, "Until Player alarm[0]", "До alarm[0] игрока")
                                    } else {
                                        tr(lang, "Until alarm[0] (inactive)", "До alarm[0] (не активен)")
                                    }
                                ),
                                [hw, 24.0],
                            ) {
                                *info.run_until_frame = None;
                                self.step_status_msg = None;
                                self.step_until = StepUntilMode::PlayerAlarmZero;
                            }
                            info.frame.same_line();
                            if info.frame.button_with_size(
                                format!("{}###su_spawn", tr(lang, "Until Spawn/Destroy", "До спавна/смерти об.")),
                                [avail - hw - 6.0, 24.0],
                            ) {
                                *info.run_until_frame = None;
                                self.step_status_msg = None;
                                let initial_count =
                                    count_matching_objects(info.game, self.selected_watch_obj, info.object_classifier);
                                let target_name = match self.selected_watch_obj {
                                    None => tr(lang, "Any Hazard/Boss", "Любая угроза/босс").to_owned(),
                                    Some(oid) => info
                                        .game
                                        .assets
                                        .objects
                                        .get_asset(oid)
                                        .map(|o| o.name.decode(info.game.encoding).replace('\0', ""))
                                        .unwrap_or_else(|| format!("obj_{}", oid)),
                                };
                                self.step_until = StepUntilMode::ObjectCountChange {
                                    object_index: self.selected_watch_obj,
                                    target_name,
                                    initial_count,
                                };
                            }

                            // Object selector for Spawn/Destroy step-until
                            let watch_preview = match self.selected_watch_obj {
                                None => tr(lang, "Watch: Any Hazard/Boss", "Цель: Любая угроза/босс").to_owned(),
                                Some(oid) => info
                                    .game
                                    .assets
                                    .objects
                                    .get_asset(oid)
                                    .map(|o| format!("{} ({})", o.name.decode(info.game.encoding).replace('\0', ""), oid))
                                    .unwrap_or_else(|| format!("obj_{}", oid)),
                            };
                            if let Some(_cb) = info.frame.begin_combo(
                                format!("{}##su_obj_watch", tr(lang, "Trigger Object", "Объект-цель")),
                                &watch_preview,
                            ) {
                                if info
                                    .frame
                                    .selectable_config(format!(
                                        "{}##su_obj_anyhaz",
                                        tr(lang, "Any Hazard / Boss", "Любая угроза / босс")
                                    ))
                                    .selected(self.selected_watch_obj.is_none())
                                    .build()
                                {
                                    self.selected_watch_obj = None;
                                }
                                let mut seen = std::collections::BTreeMap::<i32, usize>::new();
                                let mut iter = info.game.room.instance_list.iter_by_drawing();
                                while let Some(h) = iter.next(&info.game.room.instance_list) {
                                    let oid = info.game.room.instance_list.get(h).object_index.get();
                                    *seen.entry(oid).or_insert(0) += 1;
                                }
                                for (oid, cnt) in seen {
                                    let oname = info
                                        .game
                                        .assets
                                        .objects
                                        .get_asset(oid)
                                        .map(|o| o.name.decode(info.game.encoding).replace('\0', ""))
                                        .unwrap_or_else(|| format!("obj_{}", oid));
                                    if info
                                        .frame
                                        .selectable_config(&format!("{} (x{})##su_obj_{}", oname, cnt, oid))
                                        .selected(self.selected_watch_obj == Some(oid))
                                        .build()
                                    {
                                        self.selected_watch_obj = Some(oid);
                                    }
                                }
                            }

                            if self.step_until.is_active() {
                                let tok = info
                                    .frame
                                    .push_style_color(imgui::StyleColor::Button, [0.72, 0.24, 0.24, 1.0]);
                                if info.frame.button_with_size(
                                    format!("{}##su_stop_btn", tr(lang, "Stop Stepping (ESC)", "Остановить шаг (ESC)")),
                                    [avail, 22.0],
                                ) {
                                    self.step_until = StepUntilMode::None;
                                }
                                tok.end();
                            }
                            if let Some(msg) = &self.step_status_msg {
                                info.frame.text_wrapped(msg);
                            }

                            if let Some(p) = player_now {
                                info.frame.separator();
                                info.frame.text(&format!(
                                    "X: {:.4} {} | Y: {:.4} {}",
                                    p.x,
                                    subpixel_tag(p.x),
                                    p.y,
                                    subpixel_tag(p.y)
                                ));
                                let djump_str = p.djump.map(|d| format!(" | DJump: {:.0}", d)).unwrap_or_default();
                                info.frame.text(&format!(
                                    "H: {:+.3} | V: {:+.3} | G: {:.3}{}",
                                    p.hspeed, p.vspeed, p.gravity, djump_str
                                ));
                                let haz_str = p
                                    .nearest_hazard_px
                                    .map(|d| format!("{:.1} px", d))
                                    .unwrap_or_else(|| "-".to_owned());
                                info.frame.text(&format!(
                                    "Solid L:{} R:{} U:{} D:{} | Haz: {}",
                                    fmt_clear(p.solid_clear[0]),
                                    fmt_clear(p.solid_clear[1]),
                                    fmt_clear(p.solid_clear[2]),
                                    fmt_clear(p.solid_clear[3]),
                                    haz_str
                                ));
                            }
                        },
                    );

                    TabItem::new(format!("{}##tas_tab_jump", tr(lang, "Jump Solver", "Тайминг прыжка"))).build(
                        info.frame,
                        || {
                            info.frame.spacing();
                            info.frame.text_wrapped(tr(
                                lang,
                                "Tests holding Jump (Shift) for 0..N frames (0f = Cactus/instant release) + releases afterward to find surviving jump heights & clearances.",
                                "Перебирает длительность удержания прыжка (Shift) от 0 до N кадров (0f = кактус / отпуск) и находит безопасные высоты и приземления.",
                            ));

                            if let Some(_cb) = info.frame.begin_combo(
                                format!("{}##js_dir", tr(lang, "Direction", "Направление")),
                                self.jump_dir.label(lang),
                            ) {
                                for d in JumpDirection::ALL {
                                    if info
                                        .frame
                                        .selectable_config(format!("{}##js_d_{:?}", d.label(lang), d))
                                        .selected(self.jump_dir == d)
                                        .build()
                                    {
                                        self.jump_dir = d;
                                    }
                                }
                            }

                            info.frame
                                .slider_config(
                                    format!("{}##js_maxh", tr(lang, "Max Hold Frames", "Макс. удержание")),
                                    1,
                                    35,
                                )
                                .display_format("%d f")
                                .build(&mut self.jump_max_hold);
                            if self.jump_horizon < self.jump_max_hold + 4 {
                                self.jump_horizon = self.jump_max_hold + 4;
                            }
                            info.frame
                                .slider_config(
                                    format!("{}##js_hor", tr(lang, "Sim Horizon", "Горизонт симуляции")),
                                    10,
                                    60,
                                )
                                .display_format("%d f")
                                .build(&mut self.jump_horizon);

                            let avail = info.frame.content_region_avail()[0];
                            if info.frame.button_with_size(
                                format!("{}##js_run", tr(lang, "Solve Jump Timings", "Подобрать прыжок")),
                                [avail, 24.0],
                            ) {
                                self.run_jump_solver(info);
                            }

                            if !self.jump_results.is_empty() {
                                info.frame.separator();
                                let mut pending_arm: Option<usize> = None;
                                let mut pending_run: Option<usize> = None;
                                if let Some(tbl) = info.frame.begin_table_header_with_flags(
                                    "JumpSolveTbl##tbl",
                                    [
                                        TableColumnSetup::with_flags_and_init_width_or_weight(
                                            tr(lang, "Hold", "Удерж."),
                                            TableColumnFlags::WIDTH_FIXED,
                                            46.0,
                                        ),
                                        TableColumnSetup::new(tr(lang, "Outcome", "Исход")),
                                        TableColumnSetup::new(tr(lang, "Peak Y", "Пик Y")),
                                        TableColumnSetup::new(tr(lang, "Haz px", "Угроза")),
                                        TableColumnSetup::with_flags_and_init_width_or_weight(
                                            tr(lang, "Action", "Действ."),
                                            TableColumnFlags::WIDTH_FIXED,
                                            96.0,
                                        ),
                                    ],
                                    TableFlags::ROW_BG | TableFlags::BORDERS | TableFlags::SCROLL_Y,
                                ) {
                                    for res in &self.jump_results {
                                        info.frame.table_next_column();
                                        info.frame.text(&format!("{}f", res.hold_frames));

                                        info.frame.table_next_column();
                                        if res.survived {
                                            if let Some(ls) = res.landed_step {
                                                info.frame.text_colored([0.45, 0.95, 0.55, 1.0], &format!("Land +{}", ls));
                                            } else {
                                                info.frame.text_colored([0.55, 0.90, 0.95, 1.0], "Alive");
                                            }
                                        } else {
                                            info.frame.text_colored(
                                                [1.0, 0.38, 0.38, 1.0],
                                                &format!("Dead +{}", res.death_step.unwrap_or(1)),
                                            );
                                        }

                                        info.frame.table_next_column();
                                        info.frame.text(&format!("{:.1}", res.peak_y));
                                        if info.frame.is_item_hovered() {
                                            info.frame.tooltip_text(&format!(
                                                "End: ({:.2}, {:.2})",
                                                res.end_x, res.end_y
                                            ));
                                        }

                                        info.frame.table_next_column();
                                        let htxt = res
                                            .min_hazard_px
                                            .map(|d| format!("{:.1}", d))
                                            .unwrap_or_else(|| "-".to_owned());
                                        info.frame.text(&htxt);

                                        info.frame.table_next_column();
                                        if info.frame.small_button(&format!(
                                            "{}##ja_{}",
                                            tr(lang, "Arm", "Взв."),
                                            res.hold_frames
                                        )) {
                                            pending_arm = Some(res.hold_frames);
                                        }
                                        info.frame.same_line();
                                        if info.frame.small_button(&format!(
                                            "{}##jr_{}",
                                            tr(lang, "Run", "Пуск"),
                                            res.hold_frames
                                        )) {
                                            pending_run = Some(res.hold_frames);
                                        }
                                    }
                                    tbl.end();
                                }
                                if let Some(hold_frames) = pending_arm {
                                    arm_jump_inputs(hold_frames, self.jump_dir, info.keyboard_state, info.armed_special);
                                    self.invalidate_preview();
                                }
                                if let Some(hold_frames) = pending_run {
                                    let jump_vk = input::ramen2vk(GameKeySlot::Jump.target_ramen_key());
                                    let dir_vk = match self.jump_dir {
                                        JumpDirection::HoldLeft => {
                                            Some(input::ramen2vk(GameKeySlot::Left.target_ramen_key()))
                                        },
                                        JumpDirection::HoldRight => {
                                            Some(input::ramen2vk(GameKeySlot::Right.target_ramen_key()))
                                        },
                                        _ => None,
                                    };
                                    arm_jump_inputs(hold_frames, self.jump_dir, info.keyboard_state, info.armed_special);
                                    self.step_status_msg = None;
                                    *info.run_until_frame = None;
                                    self.step_until = StepUntilMode::HoldJumpFrames {
                                        remaining_hold: hold_frames,
                                        release_pending: true,
                                        jump_vk,
                                        dir_vk,
                                        total_hold: hold_frames,
                                    };
                                    self.invalidate_preview();
                                }
                            }
                        },
                    );

                    TabItem::new(format!("{}##tas_tab_rng", tr(lang, "RNG Solver", "Брутфорс RNG"))).build(
                        info.frame,
                        || {
                            info.frame.spacing();
                            info.frame.text_wrapped(tr(
                                lang,
                                "Searches RNG shifts (+0..+N) for the next frame and simulates ahead to find surviving seeds or extreme positions.",
                                "Перебирает сдвиги RNG (+0..+N) на следующий кадр и симулирует вперёд, находя безопасные сиды или нужные координаты.",
                            ));

                            if let Some(_cb) = info.frame.begin_combo(
                                format!("{}##rs_goal", tr(lang, "Objective", "Цель поиска")),
                                self.rng_goal.label(lang),
                            ) {
                                for g in RngGoal::ALL {
                                    if info
                                        .frame
                                        .selectable_config(format!("{}##rs_g_{:?}", g.label(lang), g))
                                        .selected(self.rng_goal == g)
                                        .build()
                                    {
                                        self.rng_goal = g;
                                    }
                                }
                            }

                            info.frame
                                .slider_config(
                                    format!("{}##rs_max", tr(lang, "Max RNG Shift (+N)", "Макс. сдвиг (+N)")),
                                    5,
                                    300,
                                )
                                .display_format("+%d")
                                .build(&mut self.rng_max_shift);
                            info.frame
                                .slider_config(
                                    format!("{}##rs_hor", tr(lang, "Sim Horizon", "Горизонт")),
                                    1,
                                    60,
                                )
                                .display_format("%d f")
                                .build(&mut self.rng_horizon);

                            let avail = info.frame.content_region_avail()[0];
                            if info.frame.button_with_size(
                                format!("{}##rs_run", tr(lang, "Search RNG Seeds", "Найти RNG сид")),
                                [avail, 24.0],
                            ) {
                                self.run_rng_solver(info);
                            }

                            if !self.rng_results.is_empty() {
                                info.frame.separator();
                                let mut pending_rng: Option<i32> = None;
                                if let Some(tbl) = info.frame.begin_table_header_with_flags(
                                    "RngSolveTbl##tbl",
                                    [
                                        TableColumnSetup::with_flags_and_init_width_or_weight(
                                            tr(lang, "Shift", "Сдвиг"),
                                            TableColumnFlags::WIDTH_FIXED,
                                            46.0,
                                        ),
                                        TableColumnSetup::new(tr(lang, "Result", "Исход")),
                                        TableColumnSetup::new(tr(lang, "End (X, Y)", "Кон. (X, Y)")),
                                        TableColumnSetup::new(tr(lang, "Haz px", "Угроза")),
                                        TableColumnSetup::with_flags_and_init_width_or_weight(
                                            tr(lang, "Apply", "Прим."),
                                            TableColumnFlags::WIDTH_FIXED,
                                            56.0,
                                        ),
                                    ],
                                    TableFlags::ROW_BG | TableFlags::BORDERS | TableFlags::SCROLL_Y,
                                ) {
                                    for res in &self.rng_results {
                                        info.frame.table_next_column();
                                        info.frame.text(&format!("+{}", res.increment));
                                        if info.frame.is_item_hovered() {
                                            info.frame.tooltip_text(&format!("Seed: {}", res.resulting_seed));
                                        }

                                        info.frame.table_next_column();
                                        if res.survived {
                                            info.frame.text_colored([0.45, 0.95, 0.55, 1.0], "Survive");
                                        } else {
                                            info.frame.text_colored(
                                                [1.0, 0.38, 0.38, 1.0],
                                                &format!("Dead +{}", res.death_step.unwrap_or(1)),
                                            );
                                        }

                                        info.frame.table_next_column();
                                        info.frame.text(&format!("{:.1}, {:.1}", res.end_x, res.end_y));

                                        info.frame.table_next_column();
                                        let htxt = res
                                            .min_hazard_px
                                            .map(|d| format!("{:.1}", d))
                                            .unwrap_or_else(|| "-".to_owned());
                                        info.frame.text(&htxt);

                                        info.frame.table_next_column();
                                        if info.frame.small_button(&format!(
                                            "{}##ra_{}",
                                            tr(lang, "Use", "Взять"),
                                            res.increment
                                        )) {
                                            pending_rng = Some(res.increment);
                                        }
                                    }
                                    tbl.end();
                                }
                                if let Some(inc) = pending_rng {
                                    *info.new_rand = if inc == 0 {
                                        None
                                    } else {
                                        Some(FrameRng::Increment(inc))
                                    };
                                    self.invalidate_preview();
                                }
                            }
                        },
                    );
                });
            });

        if !is_open {
            info.record_settings.tas_assist_open = false;
            settings_changed = true;
        }
        if settings_changed {
            info.record_settings.save();
        }
    }

    fn run_jump_solver(&mut self, info: &mut TasAssistUiCtx<'_>) {
        self.jump_results.clear();
        let initial_player = inspect_player_physics(
            info.game,
            info.object_classifier,
            info.record_settings.player_mask_override,
        );
        let max_hold = self.jump_max_hold.clamp(1, 35) as usize;
        let horizon = self.jump_horizon.clamp(5, 60) as usize;
        let jump_dir = self.jump_dir;

        let snap = SimSnapshot::capture(info.game, info.renderer_state.clone());
        let base_mouse = (info.game.input.mouse_x(), info.game.input.mouse_y());

        for hold in 0..=max_hold {
            let mut sim_kb = *info.keyboard_state;
            let mut dummy_armed = [false; 256];
            arm_jump_inputs(hold, jump_dir, &mut sim_kb, &mut dummy_armed);

            let mut frames = Vec::with_capacity(horizon);
            let mut cur_kb = sim_kb;
            let mut cur_mouse = *info.mouse_state;
            let jump_vk = usize::from(input::ramen2vk(GameKeySlot::Jump.target_ramen_key()));

            for step in 0..horizon {
                if step > 0 {
                    if step == hold && hold > 0 {
                        cur_kb[jump_vk] = if cur_kb[jump_vk].starts_with_press() {
                            KeyState::HeldWillRelease
                        } else {
                            KeyState::Neutral
                        };
                    }
                }
                frames.push(build_single_speculative_frame(
                    &cur_kb,
                    &cur_mouse,
                    if step == 0 { *info.new_mouse_pos } else { None },
                    if step == 0 { info.new_rand.clone() } else { None },
                    None,
                    base_mouse,
                ));
                cur_kb = advance_key_states(&cur_kb);
                cur_mouse = advance_mouse_states(&cur_mouse);
            }

            let out = run_speculative_horizon(
                info.game,
                &snap,
                info.ui_renderer_state,
                info.config.ui_width,
                info.config.ui_height,
                &frames,
                initial_player.as_ref(),
                info.record_settings,
                info.object_classifier,
                None,
            );
            self.jump_results.push(JumpSolveResult {
                hold_frames: hold,
                survived: out.death_step.is_none(),
                death_step: out.death_step,
                landed_step: out.first_land_step,
                peak_y: out.min_y,
                end_x: out.end_x,
                end_y: out.end_y,
                min_hazard_px: out.min_hazard_px,
            });
        }
    }

    fn run_rng_solver(&mut self, info: &mut TasAssistUiCtx<'_>) {
        self.rng_results.clear();
        let initial_player = inspect_player_physics(
            info.game,
            info.object_classifier,
            info.record_settings.player_mask_override,
        );
        let max_shift = self.rng_max_shift.clamp(1, 300);
        let horizon = self.rng_horizon.clamp(1, 60) as usize;
        let base_mouse = (info.game.input.mouse_x(), info.game.input.mouse_y());
        let snap = SimSnapshot::capture(info.game, info.renderer_state.clone());

        let mut base_frames = build_speculative_frames(
            horizon,
            info.config.current_frame,
            info.config.is_read_only,
            info.replay,
            info.keyboard_state,
            info.mouse_state,
            *info.new_mouse_pos,
            None,
            None,
            base_mouse,
        );

        let mut rng_iter = info.game.rand.clone();
        for inc in 0..=max_shift {
            if let Some(f0) = base_frames.first_mut() {
                f0.new_seed = if inc == 0 { None } else { Some(FrameRng::Increment(inc)) };
            }
            let out = run_speculative_horizon(
                info.game,
                &snap,
                info.ui_renderer_state,
                info.config.ui_width,
                info.config.ui_height,
                &base_frames,
                initial_player.as_ref(),
                info.record_settings,
                info.object_classifier,
                None,
            );
            self.rng_results.push(RngSolveResult {
                increment: inc,
                resulting_seed: rng_iter.seed(),
                survived: out.death_step.is_none(),
                death_step: out.death_step,
                end_x: out.end_x,
                end_y: out.end_y,
                min_hazard_px: out.min_hazard_px,
            });
            rng_iter.cycle();
        }

        let goal = self.rng_goal;
        self.rng_results.sort_by(|a, b| {
            b.survived
                .cmp(&a.survived)
                .then_with(|| b.death_step.unwrap_or(usize::MAX).cmp(&a.death_step.unwrap_or(usize::MAX)))
                .then_with(|| match goal {
                    RngGoal::Survive => a.increment.cmp(&b.increment),
                    RngGoal::MaxX => b.end_x.total_cmp(&a.end_x),
                    RngGoal::MinX => a.end_x.total_cmp(&b.end_x),
                    RngGoal::MinY => a.end_y.total_cmp(&b.end_y),
                    RngGoal::MaxHazardClearance => b
                        .min_hazard_px
                        .unwrap_or(-1.0)
                        .total_cmp(&a.min_hazard_px.unwrap_or(-1.0)),
                })
        });
        if self.rng_results.len() > 64 {
            self.rng_results.truncate(64);
        }
    }
}

pub fn draw_game_assist_overlays(
    frame: &imgui::Ui,
    game: &Game,
    game_origin: [f32; 2],
    display_size: [f32; 2],
    current_frame: usize,
    record_settings: &RecordSettings,
    classifier: &mut ObjectClassifier,
    assist: &mut TasAssistState,
    magnifier_data: &mut MagnifierBlitData,
    renderer_ptr: *mut Renderer,
    client_settings: &ClientSettings,
) {
    let lang = client_settings.language;
    classifier.ensure_classified_with(
        game,
        record_settings.player_object_override,
        &record_settings.object_overrides,
        record_settings.revision,
        2,
    );
    let fb_w = game.unscaled_width.max(1) as f32;
    let fb_h = game.unscaled_height.max(1) as f32;
    let scale_x = display_size[0] / fb_w;
    let scale_y = display_size[1] / fb_h;
    let game_max = [game_origin[0] + display_size[0], game_origin[1] + display_size[1]];
    let viewports = collect_viewports(game);
    let player_phys = assist.get_or_inspect_player_physics(game, current_frame, classifier, record_settings);

    {
        let draw_list = frame.get_window_draw_list();

        // 0. Boss / Avoidance Bullet Trajectory Prediction
        if record_settings.show_bullet_prediction && !assist.bullet_tracks.is_empty() {
            let player_now = player_phys.as_ref().map(|p| (p.x as f32, p.y as f32));
            let player_future: Vec<(usize, f32, f32)> = assist
                .preview_points
                .iter()
                .filter(|pt| !pt.dead && pt.room_id == game.room.id)
                .map(|pt| (pt.step_offset, pt.x, pt.y))
                .collect();
            for vp in &viewports {
                let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
                let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
                let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
                if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
                    continue;
                }
                draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
                    draw_bullet_trajectories(
                        &draw_list,
                        vp,
                        game.room.id,
                        game_origin,
                        scale_x,
                        scale_y,
                        &assist.bullet_tracks,
                        player_now,
                        &player_future,
                        &client_settings.visual_colors,
                        record_settings.bullet_prediction_dots,
                        record_settings.bullet_prediction_danger_markers,
                        client_settings.low_end_mode,
                    );
                });
            }
        }

        // 1. Future Trajectory Arc Preview
        if record_settings.show_future_preview && !assist.preview_points.is_empty() {
            let line_col = ImColor32::from_rgba(70, 235, 255, 225);
            for vp in &viewports {
                let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
                let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
                let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
                if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
                    continue;
                }
                draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
                    let mut prev: Option<(i32, f32, f32, [f32; 2])> = player_phys.as_ref().map(|p| {
                        let s = vp.room_to_screen(p.x, p.y, game_origin, scale_x, scale_y);
                        (p.room_id, p.x as f32, p.y as f32, s)
                    });
                    let mut poly_run: Vec<[f32; 2]> = prev
                        .as_ref()
                        .filter(|p| p.0 == game.room.id)
                        .map(|p| vec![p.3])
                        .unwrap_or_default();
                    let mut markers: Vec<(usize, [f32; 2], bool)> = Vec::new();
                    let mut death_marker: Option<([f32; 2], usize)> = None;

                    for pt in &assist.preview_points {
                        if pt.dead {
                            let death_pos = prev
                                .as_ref()
                                .filter(|prev_p| prev_p.0 == game.room.id)
                                .map(|prev_p| prev_p.3)
                                .unwrap_or_else(|| {
                                    vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y)
                                });
                            death_marker = Some((death_pos, pt.step_offset));
                            break;
                        }
                        if pt.room_id != game.room.id {
                            if poly_run.len() >= 2 {
                                draw_list.add_polyline(std::mem::take(&mut poly_run), line_col).thickness(1.8).build();
                            } else {
                                poly_run.clear();
                            }
                            prev = None;
                            continue;
                        }
                        let s = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
                        if let Some((pr, px, py, _)) = prev {
                            if pr == pt.room_id && (pt.x - px).hypot(pt.y - py) <= 96.0 {
                                poly_run.push(s);
                            } else {
                                if poly_run.len() >= 2 {
                                    draw_list
                                        .add_polyline(std::mem::take(&mut poly_run), line_col)
                                        .thickness(1.8)
                                        .build();
                                } else {
                                    poly_run.clear();
                                }
                                poly_run.push(s);
                            }
                        } else {
                            poly_run.push(s);
                        }
                        markers.push((pt.step_offset, s, pt.landed));
                        prev = Some((pt.room_id, pt.x, pt.y, s));
                    }

                    if poly_run.len() >= 2 {
                        draw_list.add_polyline(poly_run, line_col).thickness(1.8).build();
                    }

                    for (step_offset, s, landed) in markers {
                        if landed {
                            draw_list
                                .add_line([s[0] - 6.0, s[1] + 1.0], [s[0] + 6.0, s[1] + 1.0], ImColor32::from_rgba(110, 255, 130, 245))
                                .thickness(2.0)
                                .build();
                        } else if step_offset % 5 == 0 {
                            draw_list
                                .add_circle(s, 3.0, ImColor32::from_rgba(255, 220, 75, 240))
                                .filled(true)
                                .build();
                        } else {
                            draw_list
                                .add_circle(s, 1.8, ImColor32::from_rgba(120, 245, 255, 220))
                                .filled(true)
                                .build();
                        }
                    }

                    if let Some((death_pos, step_offset)) = death_marker {
                        let r = 6.0;
                        let red = ImColor32::from_rgba(255, 58, 58, 245);
                        draw_list
                            .add_line([death_pos[0] - r, death_pos[1] - r], [death_pos[0] + r, death_pos[1] + r], red)
                            .thickness(2.4)
                            .build();
                        draw_list
                            .add_line([death_pos[0] + r, death_pos[1] - r], [death_pos[0] - r, death_pos[1] + r], red)
                            .thickness(2.4)
                            .build();
                        draw_list.add_text(
                            [death_pos[0] + 8.0, death_pos[1] - 7.0],
                            ImColor32::from_rgba(255, 110, 110, 255),
                            &format!("DEAD +{}", step_offset),
                        );
                    }
                });
            }
        }

        // 2. Top-Center Auto-Stop / Step-Until Banner
        if assist.auto_stop_warning_frame == Some(current_frame) && assist.preview_next_lethal {
            let msg = tr(
                lang,
                "AUTO-STOP: Death on next frame! (Advance again to force)",
                "АВТО-СТОП: Смерть на след. кадре! (Нажмите Advance снова)",
            );
            let w_box = (msg.len() as f32 * 7.1 + 18.0).min(display_size[0] - 16.0);
            let x0 = game_origin[0] + (display_size[0] - w_box) * 0.5;
            let y0 = game_origin[1] + 8.0;
            draw_list.with_clip_rect_intersect(game_origin, game_max, || {
                draw_list
                    .add_rect([x0, y0], [x0 + w_box, y0 + 22.0], ImColor32::from_rgba(110, 20, 20, 220))
                    .rounding(4.0)
                    .filled(true)
                    .build();
                draw_list
                    .add_rect([x0, y0], [x0 + w_box, y0 + 22.0], ImColor32::from_rgba(255, 95, 85, 245))
                    .rounding(4.0)
                    .build();
                draw_list.add_text([x0 + 8.0, y0 + 4.0], ImColor32::from_rgba(255, 235, 225, 255), msg);
            });
        } else if assist.step_until.is_active() {
            let msg = tr(lang, "Stepping until condition... (ESC to stop)", "Шаг до события... (ESC = стоп)");
            let w_box = (msg.len() as f32 * 7.1 + 18.0).min(display_size[0] - 16.0);
            let x0 = game_origin[0] + (display_size[0] - w_box) * 0.5;
            let y0 = game_origin[1] + 8.0;
            draw_list.with_clip_rect_intersect(game_origin, game_max, || {
                draw_list
                    .add_rect([x0, y0], [x0 + w_box, y0 + 22.0], ImColor32::from_rgba(20, 55, 95, 220))
                    .rounding(4.0)
                    .filled(true)
                    .build();
                draw_list.add_text([x0 + 8.0, y0 + 4.0], ImColor32::from_rgba(215, 240, 255, 255), msg);
            });
        }

        // 3. Compact Physics & Subpixel HUD
        if record_settings.show_physics_hud {
            if let Some(p) = &player_phys {
                let top_offset = if record_settings.show_frames { 33.0 } else { 8.0 };
                let x0 = game_origin[0] + 8.0;
                let y0 = game_origin[1] + top_offset;
                let l1 = format!("X:{:.4}{} Y:{:.4}{}", p.x, subpixel_tag(p.x), p.y, subpixel_tag(p.y));
                let l2 = format!(
                    "H:{:+.3} V:{:+.3} G:{:.3}{}",
                    p.hspeed,
                    p.vspeed,
                    p.gravity,
                    p.djump.map(|d| format!(" J:{:.0}", d)).unwrap_or_default()
                );
                let l3 = format!(
                    "S L:{} R:{} U:{} D:{} | Haz:{}",
                    fmt_clear(p.solid_clear[0]),
                    fmt_clear(p.solid_clear[1]),
                    fmt_clear(p.solid_clear[2]),
                    fmt_clear(p.solid_clear[3]),
                    p.nearest_hazard_px
                        .map(|d| format!("{:.1}", d))
                        .unwrap_or_else(|| "-".to_owned())
                );
                let max_chars = l1.len().max(l2.len()).max(l3.len()) as f32;
                let box_w = (max_chars * 7.2 + 14.0).min(display_size[0] - 16.0);
                let box_h = 52.0;
                let haz_warn = p.nearest_hazard_px.map(|d| d <= 2.0).unwrap_or(false);
                draw_list.with_clip_rect_intersect(game_origin, game_max, || {
                    draw_list
                        .add_rect([x0 - 4.0, y0 - 2.0], [x0 + box_w, y0 + box_h], ImColor32::from_rgba(12, 16, 22, 192))
                        .rounding(4.0)
                        .filled(true)
                        .build();
                    let pos_col = if is_half_or_whole(p.x) || is_half_or_whole(p.y) {
                        ImColor32::from_rgba(120, 250, 210, 255)
                    } else {
                        ImColor32::from_rgba(225, 240, 255, 245)
                    };
                    draw_list.add_text([x0, y0], pos_col, &l1);
                    draw_list.add_text([x0, y0 + 16.0], ImColor32::from_rgba(215, 230, 245, 240), &l2);
                    let clr_col = if haz_warn {
                        ImColor32::from_rgba(255, 115, 95, 255)
                    } else {
                        ImColor32::from_rgba(190, 225, 200, 240)
                    };
                    draw_list.add_text([x0, y0 + 32.0], clr_col, &l3);
                });
            }
        }

        // 4. Track mouse inside Game window + Pixel Ruler
        let mpos = frame.io().mouse_pos;
        let mouse_in_game = mpos[0] >= game_origin[0]
            && mpos[0] < game_max[0]
            && mpos[1] >= game_origin[1]
            && mpos[1] < game_max[1];
        if mouse_in_game {
            assist.last_cursor_fb_pos = Some([mpos[0] - game_origin[0], mpos[1] - game_origin[1]]);
        }
        let show_ruler = record_settings.ruler_enabled || (mouse_in_game && frame.io().key_alt);
        if show_ruler {
            if let Some(vp) = viewports.first() {
                if mouse_in_game && frame.is_mouse_clicked(imgui::MouseButton::Middle) {
                    let local_x = ((mpos[0] - game_origin[0]) / scale_x.max(1e-4)).floor() as i32;
                    let local_y = ((mpos[1] - game_origin[1]) / scale_y.max(1e-4)).floor() as i32;
                    let (rx, ry) = game.translate_screen_to_room(local_x, local_y);
                    assist.ruler_anchor_room = Some((f64::from(rx), f64::from(ry)));
                }
                let anchor_room = assist
                    .ruler_anchor_room
                    .or_else(|| player_phys.as_ref().map(|p| (p.x, p.y)));
                let cursor_fb = if mouse_in_game {
                    Some([mpos[0] - game_origin[0], mpos[1] - game_origin[1]])
                } else {
                    assist.last_cursor_fb_pos
                };
                if let (Some((ax, ay)), Some(cfb)) = (anchor_room, cursor_fb) {
                    let (mx_i, my_i) = game.translate_screen_to_room(
                        (cfb[0] / scale_x.max(1e-4)).floor() as i32,
                        (cfb[1] / scale_y.max(1e-4)).floor() as i32,
                    );
                    let (mx, my) = (f64::from(mx_i), f64::from(my_i));
                    let p0 = vp.room_to_screen(ax, ay, game_origin, scale_x, scale_y);
                    let p1 = [game_origin[0] + cfb[0], game_origin[1] + cfb[1]];
                    let (dx, dy, dist, frames_at_3) = compute_ruler_metrics(ax, ay, mx, my);
                    let lbl = format!("dX:{:+.1} dY:{:+.1} (L:{:.1}, ~{:.1}f@3)", dx, dy, dist, frames_at_3);
                    draw_list.with_clip_rect_intersect(game_origin, game_max, || {
                        draw_list
                            .add_line(p0, p1, ImColor32::from_rgba(255, 225, 70, 240))
                            .thickness(1.5)
                            .build();
                        draw_list
                            .add_circle(p0, 3.5, ImColor32::from_rgba(255, 225, 70, 240))
                            .filled(true)
                            .build();
                        let lx = (p1[0] + 10.0).min(game_max[0] - 205.0).max(game_origin[0] + 4.0);
                        let ly = (p1[1] - 18.0).max(game_origin[1] + 4.0);
                        draw_list
                            .add_rect([lx - 3.0, ly - 2.0], [lx + lbl.len() as f32 * 6.9 + 5.0, ly + 15.0], ImColor32::from_rgba(12, 16, 22, 210))
                            .rounding(3.0)
                            .filled(true)
                            .build();
                        draw_list.add_text([lx, ly], ImColor32::from_rgba(255, 235, 130, 255), &lbl);
                    });
                }
            }
        }
    }

    // 5. GL_NEAREST Pixel Magnifier PiP
    magnifier_data.active = false;
    if !record_settings.magnifier_enabled || display_size[0] < 180.0 || display_size[1] < 180.0 {
        return;
    }

    let zoom: u8 = match record_settings.magnifier_zoom {
        0..=2 => 2,
        3..=5 => 4,
        _ => 8,
    };
    let pip_size: i32 = 160;
    let src_dim = pip_size / i32::from(zoom);

    let center_fb = if record_settings.magnifier_follow_mouse || player_phys.is_none() {
        assist.last_cursor_fb_pos.unwrap_or([display_size[0] * 0.5, display_size[1] * 0.5])
    } else if let (Some(p), Some(vp)) = (&player_phys, viewports.first()) {
        let s = vp.room_to_screen(p.x, p.y, [0.0, 0.0], scale_x, scale_y);
        s
    } else {
        [display_size[0] * 0.5, display_size[1] * 0.5]
    };

    // Auto-dodge PiP placement so it stays out of the zoomed target area
    let in_br = center_fb[0] > display_size[0] - pip_size as f32 - 24.0
        && center_fb[1] > display_size[1] - pip_size as f32 - 24.0;
    let pip_x = if in_br {
        (game_origin[0] + 8.0).round() as i32
    } else {
        (game_max[0] - pip_size as f32 - 8.0).round() as i32
    };
    let pip_y = (game_max[1] - pip_size as f32 - 8.0).round() as i32;
    let pip_min = [pip_x as f32, pip_y as f32];
    let pip_max = [(pip_x + pip_size) as f32, (pip_y + pip_size) as f32];

    let src_x = center_fb[0].round() as i32 - src_dim / 2;
    let src_y = center_fb[1].round() as i32 - src_dim / 2;

    {
        let draw_list = frame.get_window_draw_list();
        draw_list
            .add_rect(pip_min, pip_max, ImColor32::from_rgba(14, 16, 20, 240))
            .filled(true)
            .build();
    }

    *magnifier_data = MagnifierBlitData {
        renderer: renderer_ptr,
        src_x,
        src_y,
        src_w: src_dim,
        src_h: src_dim,
        dst_x: pip_x,
        dst_y: pip_y,
        dst_w: pip_size as u32,
        dst_h: pip_size as u32,
        active: true,
    };
    frame.callback(magnifier_blit_callback, magnifier_data);

    // Draw zoomed pixel grid, zoomed hitboxes, crosshair, and badge cleanly on top of the blitted FBO pixels
    let draw_list = frame.get_window_draw_list();
    let zoom_f = f32::from(zoom);
    draw_list.with_clip_rect_intersect(pip_min, pip_max, || {
        if zoom >= 4 {
            let grid_col = ImColor32::from_rgba(255, 255, 255, 34);
            for i in 1..src_dim {
                let d = i as f32 * zoom_f;
                draw_list.add_line([pip_min[0] + d, pip_min[1]], [pip_min[0] + d, pip_max[1]], grid_col).build();
                draw_list.add_line([pip_min[0], pip_min[1] + d], [pip_max[0], pip_min[1] + d], grid_col).build();
            }
        }

        // Draw zoomed solid/hazard/player bbox outlines matching exact zoomed pixel coordinates
        if let Some(vp) = viewports.first() {
            let mut iter = game.room.instance_list.iter_by_drawing();
            while let Some(h) = iter.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                let cat = classifier.category_of(oid);
                let col = match cat {
                    HitboxCategory::Player => ImColor32::from_rgba(65, 255, 110, 245),
                    HitboxCategory::Hazard => ImColor32::from_rgba(255, 70, 70, 235),
                    HitboxCategory::Solid => ImColor32::from_rgba(80, 175, 255, 210),
                    _ => continue,
                };
                let mid = if cat == HitboxCategory::Player {
                    resolve_player_mask_sprite(game, inst, classifier, record_settings.player_mask_override)
                } else {
                    let m = inst.mask_index.get();
                    if m >= 0 { m } else { inst.sprite_index.get() }
                };
                let spr = game.assets.sprites.get_asset(mid).map(|s| s.as_ref());
                if let Some([bl, bt, br, bb]) = compute_gm8_bbox_i32(inst, spr) {
                    let s0 = vp.room_to_screen(f64::from(bl), f64::from(bt), [0.0, 0.0], scale_x, scale_y);
                    let s1 = vp.room_to_screen(f64::from(br + 1), f64::from(bb + 1), [0.0, 0.0], scale_x, scale_y);
                    let z0 = [pip_min[0] + (s0[0] - src_x as f32) * zoom_f, pip_min[1] + (s0[1] - src_y as f32) * zoom_f];
                    let z1 = [pip_min[0] + (s1[0] - src_x as f32) * zoom_f, pip_min[1] + (s1[1] - src_y as f32) * zoom_f];
                    if z1[0] >= pip_min[0] && z0[0] <= pip_max[0] && z1[1] >= pip_min[1] && z0[1] <= pip_max[1] {
                        draw_list.add_rect(z0, z1, col).thickness(1.3).build();
                    }
                }
            }
        }

        let cx = pip_min[0] + (pip_size as f32) * 0.5;
        let cy = pip_min[1] + (pip_size as f32) * 0.5;
        let ch_col = ImColor32::from_rgba(255, 255, 255, 150);
        draw_list.add_line([cx - 6.0, cy], [cx + 6.0, cy], ch_col).build();
        draw_list.add_line([cx, cy - 6.0], [cx, cy + 6.0], ch_col).build();
        draw_list.add_text([pip_min[0] + 4.0, pip_min[1] + 2.0], ImColor32::from_rgba(255, 240, 120, 250), &format!("{}x", zoom));
    });
    draw_list
        .add_rect(pip_min, pip_max, ImColor32::from_rgba(120, 210, 255, 245))
        .thickness(1.5)
        .build();
}

pub fn subpixel_tag(v: f64) -> &'static str {
    let frac = v.rem_euclid(1.0);
    if frac < 0.0005 || frac > 0.9995 {
        "[.0]"
    } else if (frac - 0.5).abs() < 0.0005 {
        "[.5]"
    } else {
        ""
    }
}

pub fn is_half_or_whole(v: f64) -> bool {
    !subpixel_tag(v).is_empty()
}

fn fmt_clear(d: i32) -> String {
    if d >= 999 {
        "99+".to_owned()
    } else {
        d.to_string()
    }
}

pub fn compute_ruler_metrics(ax: f64, ay: f64, bx: f64, by: f64) -> (f64, f64, f64, f64) {
    let dx = bx - ax;
    let dy = by - ay;
    let dist = dx.hypot(dy);
    let frames_at_3 = dx.abs() / 3.0;
    (dx, dy, dist, frames_at_3)
}

pub fn compute_bbox_clearance(player_bbox: [i32; 4], sol_bboxes: &[[i32; 4]]) -> [i32; 4] {
    let [pl, pt, pr, pb] = player_bbox;
    let mut clear = [999i32; 4]; // L, R, U, D
    for &[sl, st, sr, sb] in sol_bboxes {
        if sl <= pr && sr >= pl {
            if sb < pt {
                clear[2] = clear[2].min((pt - sb - 1).max(0));
            } else if st > pb {
                clear[3] = clear[3].min((st - pb - 1).max(0));
            }
        }
        if st <= pb && sb >= pt {
            if sr < pl {
                clear[0] = clear[0].min((pl - sr - 1).max(0));
            } else if sl > pr {
                clear[1] = clear[1].min((sl - pr - 1).max(0));
            }
        }
    }
    clear
}

pub fn compute_min_hazard_distance(player_bbox: [i32; 4], haz_bboxes: &[[i32; 4]]) -> Option<f64> {
    let [pl, pt, pr, pb] = player_bbox;
    let mut best: Option<f64> = None;
    for &[hl, ht, hr, hb] in haz_bboxes {
        let dx = if hl > pr {
            hl - pr - 1
        } else if pl > hr {
            pl - hr - 1
        } else {
            0
        };
        let dy = if ht > pb {
            ht - pb - 1
        } else if pt > hb {
            pt - hb - 1
        } else {
            0
        };
        let d = f64::from(dx).hypot(f64::from(dy));
        best = Some(match best {
            Some(cur) => cur.min(d),
            None => d,
        });
    }
    best
}

pub fn inspect_player_basic(
    game: &Game,
    classifier: &ObjectClassifier,
) -> Option<(i32, i32, f64, f64, f64, f64)> {
    let primary_id = classifier.primary_player_id();
    let mut selected_handle = None;
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(h) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if Some(oid) == primary_id {
            selected_handle = Some(h);
            break;
        }
        if selected_handle.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
            selected_handle = Some(h);
        }
    }
    let handle = selected_handle?;
    let p_inst = game.room.instance_list.get(handle);
    Some((
        p_inst.id.get(),
        game.room.id,
        p_inst.x.get().into_inner(),
        p_inst.y.get().into_inner(),
        p_inst.hspeed.get().into_inner(),
        p_inst.vspeed.get().into_inner(),
    ))
}

pub fn is_player_grounded(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
) -> bool {
    let primary_id = classifier.primary_player_id();
    let mut selected_handle = None;
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(h) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if Some(oid) == primary_id {
            selected_handle = Some(h);
            break;
        }
        if selected_handle.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
            selected_handle = Some(h);
        }
    }
    let Some(handle) = selected_handle else {
        return false;
    };
    let p_inst = game.room.instance_list.get(handle);
    let inst_id = p_inst.id.get();
    let mask_id = resolve_player_mask_sprite(game, p_inst, classifier, player_mask_override);
    let mask_spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
    let Some([pl, _pt, pr, pb]) = compute_gm8_bbox_i32(p_inst, mask_spr) else {
        return false;
    };

    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(oh) = it.next(&game.room.instance_list) {
        let oinst = game.room.instance_list.get(oh);
        if oinst.id.get() == inst_id {
            continue;
        }
        let oid = oinst.object_index.get();
        let cat = classifier.category_of(oid);
        if cat != HitboxCategory::Solid && !oinst.solid.get() {
            continue;
        }
        let omask = {
            let m = oinst.mask_index.get();
            if m >= 0 { m } else { oinst.sprite_index.get() }
        };
        let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
        if let Some([sl, st, sr, _sb]) = compute_gm8_bbox_i32(oinst, ospr) {
            if sl <= pr && sr >= pl && st == pb + 1 {
                return true;
            }
        }
    }
    false
}

pub fn inspect_player_physics(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
) -> Option<PlayerPhysicsSnapshot> {
    let primary_id = classifier.primary_player_id();
    let mut selected_handle = None;
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(h) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if Some(oid) == primary_id {
            selected_handle = Some(h);
            break;
        }
        if selected_handle.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
            selected_handle = Some(h);
        }
    }
    let handle = selected_handle?;
    let p_inst = game.room.instance_list.get(handle);
    let inst_id = p_inst.id.get();
    let x = p_inst.x.get().into_inner();
    let y = p_inst.y.get().into_inner();
    let hspeed = p_inst.hspeed.get().into_inner();
    let vspeed = p_inst.vspeed.get().into_inner();
    let gravity = p_inst.gravity.get().into_inner();
    let mask_id = resolve_player_mask_sprite(game, p_inst, classifier, player_mask_override);
    let mask_spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
    let bbox = compute_gm8_bbox_i32(p_inst, mask_spr);
    let alarm0 = p_inst.alarms.borrow().get(&0).copied();

    let mut djump: Option<f64> = None;
    for (&fid, field) in p_inst.fields.borrow().iter() {
        if let Some(fname) = game.compiler.get_field_name(fid) {
            if matches!(
                fname.to_ascii_lowercase().as_str(),
                "djump"
                    | "can_djump"
                    | "candjump"
                    | "d_jump"
                    | "doublejump"
                    | "double_jump"
                    | "numjumps"
                    | "num_jumps"
                    | "jumps"
                    | "jumpsleft"
                    | "jumps_left"
                    | "airjump"
                    | "air_jump"
                    | "extrajump"
                    | "extra_jump"
            ) {
                if let crate::instance::Field::Single(gml::Value::Real(r)) = field {
                    djump = Some(r.into_inner());
                    break;
                }
            }
        }
    }

    let (solid_clear, nearest_hazard_px) = if let Some(p_box) = bbox {
        let mut solids = Vec::new();
        let mut hazards = Vec::new();
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(oh) = it.next(&game.room.instance_list) {
            let oinst = game.room.instance_list.get(oh);
            if oinst.id.get() == inst_id {
                continue;
            }
            let oid = oinst.object_index.get();
            let cat = classifier.category_of(oid);
            let is_solid = cat == HitboxCategory::Solid || oinst.solid.get();
            let is_haz = cat == HitboxCategory::Hazard;
            if !is_solid && !is_haz {
                continue;
            }
            let omask = {
                let m = oinst.mask_index.get();
                if m >= 0 { m } else { oinst.sprite_index.get() }
            };
            let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
            if let Some(obox) = compute_gm8_bbox_i32(oinst, ospr) {
                if is_solid {
                    solids.push(obox);
                }
                if is_haz {
                    hazards.push(obox);
                }
            }
        }
        (compute_bbox_clearance(p_box, &solids), compute_min_hazard_distance(p_box, &hazards))
    } else {
        ([999; 4], None)
    };

    Some(PlayerPhysicsSnapshot {
        inst_id,
        room_id: game.room.id,
        x,
        y,
        hspeed,
        vspeed,
        gravity,
        alarm0,
        djump,
        solid_clear,
        nearest_hazard_px,
    })
}

fn count_matching_objects(game: &Game, obj_idx: Option<i32>, classifier: &ObjectClassifier) -> usize {
    let mut count = 0usize;
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let oid = game.room.instance_list.get(h).object_index.get();
        match obj_idx {
            Some(target) if oid == target => count += 1,
            None if classifier.category_of(oid) == HitboxCategory::Hazard => count += 1,
            _ => {},
        }
    }
    count
}

fn hash_key_states(ks: &[KeyState; 256]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (idx, s) in ks.iter().enumerate() {
        let code = key_state_code(*s);
        if code != 0 {
            idx.hash(&mut hasher);
            code.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn hash_mouse_states(ms: &[KeyState; 3]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for s in ms {
        key_state_code(*s).hash(&mut hasher);
    }
    hasher.finish()
}

fn key_state_code(s: KeyState) -> u8 {
    match s {
        KeyState::Neutral => 0,
        KeyState::NeutralWillPress => 1,
        KeyState::NeutralWillDouble => 2,
        KeyState::NeutralWillTriple => 3,
        KeyState::NeutralWillCactus => 4,
        KeyState::NeutralDoubleEveryFrame => 5,
        KeyState::Held => 6,
        KeyState::HeldWillRelease => 7,
        KeyState::HeldWillDouble => 8,
        KeyState::HeldWillTriple => 9,
        KeyState::HeldDoubleEveryFrame => 10,
    }
}

pub fn advance_key_states(ks: &[KeyState; 256]) -> [KeyState; 256] {
    let mut next = *ks;
    for s in &mut next {
        *s = match *s {
            KeyState::NeutralDoubleEveryFrame => KeyState::NeutralDoubleEveryFrame,
            KeyState::HeldDoubleEveryFrame => KeyState::HeldDoubleEveryFrame,
            other if other.ends_in_press() => KeyState::Held,
            _ => KeyState::Neutral,
        };
    }
    next
}

pub fn advance_mouse_states(ms: &[KeyState; 3]) -> [KeyState; 3] {
    let mut next = *ms;
    for s in &mut next {
        *s = match *s {
            KeyState::NeutralDoubleEveryFrame => KeyState::NeutralDoubleEveryFrame,
            KeyState::HeldDoubleEveryFrame => KeyState::HeldDoubleEveryFrame,
            other if other.ends_in_press() => KeyState::Held,
            _ => KeyState::Neutral,
        };
    }
    next
}

pub fn build_single_speculative_frame(
    keyboard_state: &[KeyState; 256],
    mouse_state: &[KeyState; 3],
    new_mouse_pos: Option<(i32, i32)>,
    new_rand: Option<FrameRng>,
    new_time: Option<u128>,
    fallback_mouse: (i32, i32),
) -> Frame {
    let mut inputs = Vec::with_capacity(8);
    for (i, state) in keyboard_state.iter().enumerate() {
        state.push_key_inputs(i as u8, &mut inputs);
    }
    for (i, state) in mouse_state.iter().enumerate() {
        state.push_mouse_inputs(i as i8 + 1, &mut inputs);
    }
    let (mx, my) = new_mouse_pos.unwrap_or(fallback_mouse);
    Frame {
        mouse_x: mx,
        mouse_y: my,
        inputs,
        events: Vec::new(),
        new_seed: new_rand,
        new_time,
    }
}

pub fn build_speculative_frames(
    horizon: usize,
    current_frame: usize,
    is_read_only: bool,
    replay: &Replay,
    keyboard_state: &[KeyState; 256],
    mouse_state: &[KeyState; 3],
    new_mouse_pos: Option<(i32, i32)>,
    new_rand: Option<FrameRng>,
    new_time: Option<u128>,
    fallback_mouse: (i32, i32),
) -> Vec<Frame> {
    let mut frames = Vec::with_capacity(horizon);
    let mut cur_kb = *keyboard_state;
    let mut cur_mouse = *mouse_state;
    let mut cur_mxy = fallback_mouse;

    for step in 0..horizon {
        let f_idx = current_frame + step;
        if is_read_only && f_idx < replay.frame_count() {
            if let Some(rf) = replay.get_frame(f_idx) {
                cur_mxy = (rf.mouse_x, rf.mouse_y);
                frames.push(rf.clone());
                continue;
            }
        }
        let frame = build_single_speculative_frame(
            &cur_kb,
            &cur_mouse,
            if step == 0 { new_mouse_pos } else { None },
            if step == 0 { new_rand.clone() } else { None },
            if step == 0 { new_time } else { None },
            cur_mxy,
        );
        cur_mxy = (frame.mouse_x, frame.mouse_y);
        frames.push(frame);
        cur_kb = advance_key_states(&cur_kb);
        cur_mouse = advance_mouse_states(&cur_mouse);
    }
    frames
}

pub fn arm_jump_inputs(
    hold_frames: usize,
    dir: JumpDirection,
    keyboard_state: &mut [KeyState; 256],
    armed_special: &mut [bool; 256],
) {
    let jump_vk = usize::from(input::ramen2vk(GameKeySlot::Jump.target_ramen_key()));
    let left_vk = usize::from(input::ramen2vk(GameKeySlot::Left.target_ramen_key()));
    let right_vk = usize::from(input::ramen2vk(GameKeySlot::Right.target_ramen_key()));

    if hold_frames == 0 {
        keyboard_state[jump_vk] = if keyboard_state[jump_vk].starts_with_press() {
            KeyState::HeldWillRelease
        } else {
            KeyState::NeutralWillDouble
        };
        armed_special[jump_vk] = !keyboard_state[jump_vk].starts_with_press();
    } else {
        keyboard_state[jump_vk] = if keyboard_state[jump_vk].starts_with_press() {
            KeyState::Held
        } else {
            KeyState::NeutralWillPress
        };
        armed_special[jump_vk] = false;
    }

    match dir {
        JumpDirection::KeepCurrent => {},
        JumpDirection::HoldLeft => {
            keyboard_state[left_vk] = if keyboard_state[left_vk].starts_with_press() {
                KeyState::Held
            } else {
                KeyState::NeutralWillPress
            };
            keyboard_state[right_vk] = if keyboard_state[right_vk].starts_with_press() {
                KeyState::HeldWillRelease
            } else {
                KeyState::Neutral
            };
            armed_special[left_vk] = false;
            armed_special[right_vk] = false;
        },
        JumpDirection::HoldRight => {
            keyboard_state[right_vk] = if keyboard_state[right_vk].starts_with_press() {
                KeyState::Held
            } else {
                KeyState::NeutralWillPress
            };
            keyboard_state[left_vk] = if keyboard_state[left_vk].starts_with_press() {
                KeyState::HeldWillRelease
            } else {
                KeyState::Neutral
            };
            armed_special[left_vk] = false;
            armed_special[right_vk] = false;
        },
        JumpDirection::Neutral => {
            keyboard_state[left_vk] = if keyboard_state[left_vk].starts_with_press() {
                KeyState::HeldWillRelease
            } else {
                KeyState::Neutral
            };
            keyboard_state[right_vk] = if keyboard_state[right_vk].starts_with_press() {
                KeyState::HeldWillRelease
            } else {
                KeyState::Neutral
            };
            armed_special[left_vk] = false;
            armed_special[right_vk] = false;
        },
    }
}

struct HorizonOutcome {
    #[allow(dead_code)]
    points: Vec<PredictedPoint>,
    #[allow(dead_code)]
    bullet_tracks: Vec<PredictedBulletTrack>,
    death_step: Option<usize>,
    first_land_step: Option<usize>,
    min_y: f64,
    end_x: f64,
    end_y: f64,
    min_hazard_px: Option<f64>,
}

fn collect_bullet_step_samples(
    game: &Game,
    classifier: &ObjectClassifier,
    include_other: bool,
    step_offset: usize,
    spawned_in_future: bool,
    raw_tracks: &mut HashMap<i32, (bool, Vec<PredictedBulletStep>)>,
) {
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        let cat = classifier.category_of(oid);
        if cat != HitboxCategory::Hazard && !(include_other && cat == HitboxCategory::Other) {
            continue;
        }
        let ix = inst.x.get().into_inner();
        let iy = inst.y.get().into_inner();
        if !ix.is_finite() || !iy.is_finite() {
            continue;
        }
        let iid = inst.id.get();
        let entry = raw_tracks
            .entry(iid)
            .or_insert_with(|| (spawned_in_future, Vec::with_capacity(16)));
        entry.1.push(PredictedBulletStep {
            step_offset,
            x: ix as f32,
            y: iy as f32,
        });
    }
}

fn finalize_bullet_tracks(
    raw_bullet_tracks: &HashMap<i32, (bool, Vec<PredictedBulletStep>)>,
    start_room: i32,
    focus: (f64, f64),
    max_tracks: usize,
) -> Vec<PredictedBulletTrack> {
    let mut tracks: Vec<(f64, PredictedBulletTrack)> = raw_bullet_tracks
        .iter()
        .filter_map(|(&inst_id, (spawned_in_future, pts))| {
            if pts.len() < 2 {
                return None;
            }
            let p0 = pts[0];
            let max_disp = pts.iter().map(|p| (p.x - p0.x).hypot(p.y - p0.y)).fold(0.0f32, f32::max);
            if !*spawned_in_future && max_disp < 0.25 {
                return None;
            }
            let dist_sq = (f64::from(p0.x) - focus.0).powi(2) + (f64::from(p0.y) - focus.1).powi(2);
            Some((
                dist_sq,
                PredictedBulletTrack {
                    inst_id,
                    room_id: start_room,
                    spawned_in_future: *spawned_in_future,
                    points: pts.clone(),
                },
            ))
        })
        .collect();
    if tracks.len() > max_tracks {
        tracks.sort_by(|a, b| a.0.total_cmp(&b.0));
        tracks.truncate(max_tracks);
    }
    tracks.into_iter().map(|(_, t)| t).collect()
}

fn run_speculative_horizon(
    game: &mut Game,
    snap: &SimSnapshot,
    ui_renderer_state: &RendererState,
    _ui_width: u16,
    _ui_height: u16,
    frames: &[Frame],
    initial_player: Option<&PlayerPhysicsSnapshot>,
    record_settings: &RecordSettings,
    classifier: &mut ObjectClassifier,
    collect_bullets: Option<(usize, bool, usize)>,
) -> HorizonOutcome {
    let had_player = initial_player.is_some();
    let start_x = initial_player.map(|p| p.x).unwrap_or(0.0);
    let start_y = initial_player.map(|p| p.y).unwrap_or(0.0);
    let start_room = game.room.id;
    let mut prev_vspeed = initial_player.map(|p| p.vspeed).unwrap_or(0.0);
    let mut prev_room = game.room.id;
    let mut min_y = start_y;
    let mut end_x = start_x;
    let mut end_y = start_y;
    let mut min_hazard_px = initial_player.and_then(|p| p.nearest_hazard_px);
    let mut first_land_step = None;
    let mut death_step = None;
    let mut player_dead = false;
    let mut points = Vec::with_capacity(frames.len());
    let mut raw_bullet_tracks: HashMap<i32, (bool, Vec<PredictedBulletStep>)> = HashMap::new();

    if let Some((_, include_other, _)) = collect_bullets {
        collect_bullet_step_samples(game, classifier, include_other, 0, false, &mut raw_bullet_tracks);
    }

    game.renderer.set_state(snap.renderer_state());
    let prev_suppress = game.renderer.set_suppress_draws(true);
    let prev_audio = false;
    game.audio.set_output_enabled(prev_audio);
    game.speculative_sim = true;

    for (idx, fdata) in frames.iter().enumerate() {
        let step_num = idx + 1;
        game.input.mouse_step();
        game.set_input_from_frame(fdata);
        game.replay_consume_events = !fdata.events.is_empty();

        let mut fatal_restart = false;
        let step_err = match game.frame() {
            Ok(()) => match game.scene_change {
                Some(SceneChange::Room(id)) => game.load_room(id),
                Some(SceneChange::Restart) | Some(SceneChange::End) => {
                    fatal_restart = true;
                    game.restart()
                },
                Some(SceneChange::Load(ref mut path)) => {
                    fatal_restart = true;
                    let p = std::mem::take(path);
                    game.load_gm_save(p)
                },
                None => Ok(()),
            },
            Err(e) => Err(e.into()),
        };
        game.replay_consume_events = false;
        game.stored_events.clear();
        if let GameClock::SpoofedNanos(t) = &mut game.clock {
            *t += 1_000_000_000 / game.room.speed.max(1) as u128;
        }
        if game.frame_counter == game.room.speed {
            game.fps = game.room.speed;
            game.frame_counter = 0;
        }
        game.frame_counter += 1;

        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );

        if let Some((b_horizon, include_other, _)) = collect_bullets {
            if step_num <= b_horizon && game.room.id == start_room && step_err.is_ok() && !fatal_restart {
                collect_bullet_step_samples(game, classifier, include_other, step_num, true, &mut raw_bullet_tracks);
            }
        }

        if !player_dead {
            let cur_p = inspect_player_physics(game, classifier, record_settings.player_mask_override);
            let dead = if step_err.is_err() || fatal_restart {
                true
            } else if had_player && cur_p.is_none() {
                if game.room.id == prev_room {
                    true
                } else {
                    has_death_or_gameover_object(game)
                }
            } else {
                false
            };

            if let Some(p) = &cur_p {
                end_x = p.x;
                end_y = p.y;
                min_y = min_y.min(p.y);
                if let Some(hd) = p.nearest_hazard_px {
                    min_hazard_px = Some(match min_hazard_px {
                        Some(cur) => cur.min(hd),
                        None => hd,
                    });
                }
                let landed = (prev_vspeed.abs() > 1e-4 || first_land_step.is_none())
                    && p.vspeed.abs() <= 1e-4
                    && p.solid_clear[3] == 0
                    && prev_vspeed >= 0.0;
                if landed && first_land_step.is_none() {
                    first_land_step = Some(step_num);
                }
                prev_vspeed = p.vspeed;
                prev_room = p.room_id;
                points.push(PredictedPoint {
                    step_offset: step_num,
                    room_id: p.room_id,
                    x: p.x as f32,
                    y: p.y as f32,
                    vspeed: p.vspeed as f32,
                    landed,
                    dead,
                });
            } else {
                points.push(PredictedPoint {
                    step_offset: step_num,
                    room_id: game.room.id,
                    x: end_x as f32,
                    y: end_y as f32,
                    vspeed: prev_vspeed as f32,
                    landed: false,
                    dead,
                });
            }

            if dead {
                death_step = Some(step_num);
                player_dead = true;
            }
        }

        if step_err.is_err() || fatal_restart {
            break;
        }
        if player_dead && collect_bullets.map(|(bh, _, _)| step_num >= bh).unwrap_or(true) {
            break;
        }
    }

    let focus = if had_player {
        (start_x, start_y)
    } else {
        (f64::from(game.room.width) * 0.5, f64::from(game.room.height) * 0.5)
    };
    let bullet_tracks = if let Some((_, _, max_tracks)) = collect_bullets {
        finalize_bullet_tracks(&raw_bullet_tracks, start_room, focus, max_tracks)
    } else {
        Vec::new()
    };

    let _ = snap.restore(game);
    game.speculative_sim = false;
    game.renderer.set_suppress_draws(prev_suppress);
    game.renderer.set_state(ui_renderer_state);

    HorizonOutcome {
        points,
        bullet_tracks,
        death_step,
        first_land_step,
        min_y,
        end_x,
        end_y,
        min_hazard_px,
    }
}

pub(crate) fn has_death_or_gameover_object(game: &Game) -> bool {
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let oid = game.room.instance_list.get(h).object_index.get();
        if let Some(obj) = game.assets.objects.get_asset(oid) {
            let name = obj.name.decode(game.encoding).to_ascii_lowercase();
            if name.contains("gameover") || name.contains("game_over") || name.contains("death") || name.contains("dead") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpixel_and_clearance_calculations_are_exact() {
        assert_eq!(subpixel_tag(124.0), "[.0]");
        assert_eq!(subpixel_tag(124.5), "[.5]");
        assert_eq!(subpixel_tag(124.25), "");
        assert!(is_half_or_whole(10.50001));
        assert!(!is_half_or_whole(10.33));

        // Player bbox [10, 10, 20, 30], floor at [0, 31, 40, 63], wall right at [25, 0, 50, 40]
        let player = [10, 10, 20, 30];
        let solids = [[0, 31, 40, 63], [25, 0, 50, 40], [100, 100, 120, 120]];
        let clear = compute_bbox_clearance(player, &solids);
        assert_eq!(clear, [999, 4, 999, 0]);

        let hazards = [[24, 15, 32, 25], [10, 10, 15, 15]];
        let hd = compute_min_hazard_distance(player, &hazards).unwrap();
        assert!((hd - 0.0).abs() < 1e-9);

        let sep_hazards = [[24, 15, 32, 25]]; // 24 - 20 - 1 = 3 px right
        let hd2 = compute_min_hazard_distance(player, &sep_hazards).unwrap();
        assert!((hd2 - 3.0).abs() < 1e-9);

        let (dx, dy, dist, f3) = compute_ruler_metrics(10.0, 20.0, 22.0, 25.0);
        assert_eq!((dx, dy), (12.0, 5.0));
        assert!((dist - 13.0).abs() < 1e-9);
        assert!((f3 - 4.0).abs() < 1e-9);
    }

    #[test]
    fn build_speculative_frames_handles_press_cactus_and_tap_every_frame() {
        let mut kb = [KeyState::Neutral; 256];
        let mouse = [KeyState::Neutral; 3];
        let shift_vk = usize::from(input::ramen2vk(GameKeySlot::Jump.target_ramen_key()));
        let shoot_vk = usize::from(input::ramen2vk(GameKeySlot::Shoot.target_ramen_key()));
        let right_vk = usize::from(input::ramen2vk(GameKeySlot::Right.target_ramen_key()));

        kb[shift_vk] = KeyState::NeutralWillPress;
        kb[shoot_vk] = KeyState::NeutralWillDouble; // P-R on frame 0 only
        kb[right_vk] = KeyState::NeutralDoubleEveryFrame; // Tap every frame

        let replay = Replay::new(0, 1);
        let frames = build_speculative_frames(
            3,
            0,
            false,
            &replay,
            &kb,
            &mouse,
            Some((120, 240)),
            Some(FrameRng::Increment(7)),
            None,
            (0, 0),
        );
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].mouse_x, 120);
        assert_eq!(frames[0].mouse_y, 240);
        assert_eq!(frames[0].new_seed, Some(FrameRng::Increment(7)));
        assert!(frames[0].inputs.contains(&replay::Input::KeyPress(shift_vk as u8)));
        assert!(frames[0].inputs.contains(&replay::Input::KeyPress(shoot_vk as u8)));
        assert!(frames[0].inputs.contains(&replay::Input::KeyRelease(shoot_vk as u8)));
        assert!(frames[0].inputs.contains(&replay::Input::KeyPress(right_vk as u8)));
        assert!(frames[0].inputs.contains(&replay::Input::KeyRelease(right_vk as u8)));

        // Frame 1: shift becomes Held (no events), shoot becomes Neutral (no events), right keeps tapping!
        assert_eq!(frames[1].new_seed, None);
        assert!(!frames[1].inputs.contains(&replay::Input::KeyPress(shift_vk as u8)));
        assert!(!frames[1].inputs.contains(&replay::Input::KeyPress(shoot_vk as u8)));
        assert!(frames[1].inputs.contains(&replay::Input::KeyPress(right_vk as u8)));
        assert!(frames[1].inputs.contains(&replay::Input::KeyRelease(right_vk as u8)));
    }

    #[test]
    fn on_frame_advanced_shifts_preview_without_losing_points() {
        let mut st = TasAssistState::new();
        st.preview_points = vec![
            PredictedPoint {
                step_offset: 1,
                room_id: 0,
                x: 10.0,
                y: 20.0,
                vspeed: 0.0,
                landed: false,
                dead: false,
            },
            PredictedPoint {
                step_offset: 2,
                room_id: 0,
                x: 13.0,
                y: 20.0,
                vspeed: 0.0,
                landed: false,
                dead: true,
            },
            PredictedPoint {
                step_offset: 3,
                room_id: 0,
                x: 16.0,
                y: 20.0,
                vspeed: 0.0,
                landed: false,
                dead: false,
            },
        ];
        st.on_frame_advanced();
        assert_eq!(st.preview_points.len(), 2);
        assert_eq!(st.preview_points[0].step_offset, 1);
        assert_eq!(st.preview_points[0].x, 13.0);
        assert!(st.preview_next_lethal);
        assert_eq!(st.preview_points[1].step_offset, 2);
        assert_eq!(st.preview_points[1].x, 16.0);
    }
}

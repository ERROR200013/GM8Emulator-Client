use crate::{
    client_settings::{tr, ClientSettings},
    game::{
        recording::overlay::{find_primary_player_position, ColliderMeshCache, ObjectClassifier, OverlayHudInfo, TrajectoryPoint},
        recording::replay_settings::{ReplaySettings, ReplaySettingsWindow},
        replay::{self, Frame, Replay},
        savestate::{self, CompressedSimSnapshot, SaveState, SimSnapshot},
        Game, GameClock, SceneChange,
    },
    imgui_utils::*,
    input::Button,
    render::{Renderer, RendererState},
    util::Shared,
    win_dialogs,
};
use imgui::{ProgressBar, StyleColor};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceTab {
    Record,
    Replay,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReplayUiAction {
    None,
    RequestContinueTas,
    LaunchInGame,
    RecordVideo,
}

struct ScanProgress {
    next_frame: usize,
    cursor: Rc<SimSnapshot>,
}

#[derive(Clone)]
enum ReplayCheckpoint {
    Full(Rc<SaveState>),
    Sim(Rc<SimSnapshot>),
    CompressedSim(Rc<CompressedSimSnapshot>),
}

const MAX_REPLAY_KEYFRAME_BYTES: usize = 128 * 1024 * 1024;

struct ReplayGameViewData {
    renderer: *mut Renderer,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

#[derive(Default)]
pub(super) struct ReplaySeeds {
    seen: Vec<Option<i32>>,
    reported: bool,
}

impl ReplaySeeds {
    fn observe(&mut self, frame: usize, seed: i32) -> Option<String> {
        if self.reported { return None; }
        if frame >= self.seen.len() { self.seen.resize(frame + 1, None); }
        let expected = *self.seen[frame].get_or_insert(seed);
        if expected == seed { return None; }
        self.reported = true;
        Some(format!("RNG desync at frame {frame}: previous seed {expected}, current seed {seed}"))
    }
}

#[test]
fn rng_reports_first_divergence_only() {
    let mut trace = ReplaySeeds::default();
    assert!(trace.observe(3, 11).is_none());
    assert!(trace.observe(3, 11).is_none());
    assert!(trace.observe(3, 12).unwrap().contains("frame 3"));
    assert!(trace.observe(3, 13).is_none());
}

pub struct ReplayPlayerState {
    pub pre_init_state: SaveState,
    pub base_savestate: SaveState,
    base_sim_snapshot: Option<Rc<SimSnapshot>>,
    base_vfs_files: Shared<HashMap<PathBuf, Option<Vec<u8>>>>,
    pub active_replay: Replay,
    pub source_name: String,
    pub source_dir: Option<PathBuf>,
    pub has_loaded_replay: bool,
    pub is_project_tas: bool,

    pub current_frame: usize,
    pub pending_seek: Option<usize>,
    pub playing: bool,
    pub loop_playback: bool,
    pub audio_enabled: bool,
    pub playback_accumulator: f64,
    pub last_tick: Instant,
    pub measured_fps: f32,
    pub last_step_instant: Instant,

    keyframes: Vec<(usize, ReplayCheckpoint)>,
    near_checkpoints: VecDeque<(usize, ReplayCheckpoint)>,
    pub trajectory: Vec<Option<TrajectoryPoint>>,
    pub(super) seeds: ReplaySeeds,
    pub trajectory_version: u64,
    scan_state: Option<ScanProgress>,
    pub err_string: Option<String>,
    pub last_backup_notice: Option<String>,
    pub last_notice_dir: Option<PathBuf>,

    view_data: ReplayGameViewData,
}

pub fn prepare_replay_draw_frame(game: &mut Game, renderer_state: Option<&RendererState>, draw_stored_prev: bool) {
    if let Some(rs) = renderer_state {
        game.renderer.set_state(rs);
    }
    game.renderer.reset_target();
    game.renderer.set_suppress_draws(false);
    let (w, h) = if draw_stored_prev {
        game.renderer.stored_size()
    } else {
        (game.unscaled_width.max(1), game.unscaled_height.max(1))
    };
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
    if draw_stored_prev {
        game.renderer.draw_stored(0, 0, w, h);
    }
    if let Some(surf) = game.surface_target.and_then(|id| game.surfaces.get(id)) {
        game.renderer.set_target(surf.atlas_ref);
    }
}

pub fn begin_replay_batch(game: &mut Game, renderer_state: &RendererState) {
    prepare_replay_draw_frame(game, Some(renderer_state), true);
}

pub fn step_replay_frame_in_batch(
    game: &mut Game,
    replay_frame: &Frame,
    suppress_draws: bool,
) -> Option<String> {
    game.input.mouse_step();
    game.set_input_from_frame(replay_frame);

    let prev_sup = game.renderer.set_suppress_draws(suppress_draws);
    game.replay_consume_events = true;
    let res = match game.frame() {
        Ok(()) => {
            if game.scene_change.is_some() && !suppress_draws {
                game.renderer.set_suppress_draws(false);
            }
            match game.scene_change {
                Some(SceneChange::Room(id)) => game.load_room(id),
                Some(SceneChange::Restart) => game.restart(),
                Some(SceneChange::End) => game.restart(),
                Some(SceneChange::Load(ref mut path)) => {
                    let path = std::mem::take(path);
                    game.load_gm_save(path)
                },
                None => Ok(()),
            }
        },
        Err(e) => Err(e.into()),
    };
    game.replay_consume_events = false;
    game.renderer.set_suppress_draws(prev_sup);
    let missed_rng = game.unused_rng_event();
    game.stored_events.clear();

    if let GameClock::SpoofedNanos(t) = &mut game.clock {
        *t += 1_000_000_000 / game.room.speed.max(1) as u128;
    }
    if game.frame_counter == game.room.speed {
        game.fps = game.room.speed;
        game.frame_counter = 0;
    }
    game.frame_counter += 1;

    res.err().map(|e| format!("Replay error: {e} (seed {})", game.rand.seed())).or(missed_rng)
}

pub fn end_replay_batch(
    game: &mut Game,
    renderer_state: &mut RendererState,
    ui_renderer_state: &RendererState,
    ui_width: u16,
    ui_height: u16,
) {
    game.renderer.set_suppress_draws(false);
    game.renderer.reset_target();
    game.renderer
        .resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), true);
    game.renderer.set_view(
        0,
        0,
        i32::from(ui_width.max(1)),
        i32::from(ui_height.max(1)),
        0.0,
        0,
        0,
        i32::from(ui_width.max(1)),
        i32::from(ui_height.max(1)),
    );
    *renderer_state = game.renderer.state();
    game.renderer.set_state(ui_renderer_state);
}

pub fn step_replay_frame(
    game: &mut Game,
    replay_frame: &Frame,
    renderer_state: &mut RendererState,
    ui_renderer_state: &RendererState,
    ui_width: u16,
    ui_height: u16,
    restore_ui_state: bool,
) -> Option<String> {
    begin_replay_batch(game, renderer_state);
    let err = step_replay_frame_in_batch(game, replay_frame, false);

    game.renderer.reset_target();
    game.renderer
        .resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), true);
    if restore_ui_state {
        game.renderer.set_view(
            0,
            0,
            i32::from(ui_width.max(1)),
            i32::from(ui_height.max(1)),
            0.0,
            0,
            0,
            i32::from(ui_width.max(1)),
            i32::from(ui_height.max(1)),
        );
    }
    *renderer_state = game.renderer.state();
    if restore_ui_state {
        game.renderer.set_state(ui_renderer_state);
    }

    err
}

impl ReplayPlayerState {
    pub fn new(pre_init_state: SaveState, initial_source_dir: Option<PathBuf>) -> Self {
        let base_savestate = pre_init_state.clone();
        Self {
            pre_init_state,
            base_savestate,
            base_sim_snapshot: None,
            base_vfs_files: Shared::new(HashMap::new()),
            active_replay: Replay::new(0, 0),
            source_name: "No replay loaded".to_owned(),
            source_dir: initial_source_dir,
            has_loaded_replay: false,
            is_project_tas: false,
            current_frame: 0,
            pending_seek: None,
            playing: false,
            loop_playback: false,
            audio_enabled: true,
            playback_accumulator: 0.0,
            last_tick: Instant::now(),
            measured_fps: 0.0,
            last_step_instant: Instant::now(),
            keyframes: Vec::new(),
            near_checkpoints: VecDeque::new(),
            trajectory: Vec::new(),
            seeds: ReplaySeeds::default(),
            trajectory_version: 1,
            scan_state: None,
            err_string: None,
            last_backup_notice: None,
            last_notice_dir: None,
            view_data: ReplayGameViewData {
                renderer: std::ptr::null_mut(),
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
        }
    }

    pub fn cancel_scan(&mut self) {
        self.scan_state = None;
    }

    pub fn is_scanning(&self) -> bool {
        self.scan_state.is_some()
    }

    pub fn load_replay_data(
        &mut self,
        game: &mut Game,
        replay: Replay,
        source_name: String,
        bin_savestate: Option<SaveState>,
        start_save_state: Option<SaveState>,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
        auto_play: bool,
    ) {
        for state in bin_savestate.iter().chain(start_save_state.iter()) {
            if let Err(message) = state.validate_game(game) {
                self.err_string = Some(message);
                return;
            }
        }
        self.playing = false;
        self.pending_seek = None;
        self.playback_accumulator = 0.0;
        self.err_string = None;
        self.keyframes.clear();
        self.near_checkpoints.clear();
        self.base_sim_snapshot = None;
        self.base_vfs_files = Shared::new(HashMap::new());
        self.seeds = ReplaySeeds::default();
        self.active_replay = replay;
        self.source_name = source_name;
        self.has_loaded_replay = true;
        self.is_project_tas = false;

        let total = self.active_replay.frame_count();
        self.trajectory = vec![None; total + 1];
        self.trajectory_version = self.trajectory_version.wrapping_add(1);

        game.audio.set_output_enabled(false);
        game.virtual_fs = true;
        game.vfs_files = Shared::new(HashMap::new());

        let mut init_from_start_save = false;
        if let Some(start_save) = start_save_state {
            let (rep, ren) = start_save.clone().load_into(game);
            if self.active_replay.contains_part(&rep) {
                let start_frame = rep.frame_count();
                *renderer_state = ren;
                game.renderer.resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), true);
                game.renderer.set_state(ui_renderer_state);
                self.base_savestate = start_save;
                self.current_frame = start_frame;
                self.record_trajectory_point(start_frame, game, classifier, settings);
                init_from_start_save = true;
            }
        }

        if !init_from_start_save {
            let _ = self.pre_init_state.clone().load_into(game);
            game.rand.set_seed(self.active_replay.start_seed);
            game.clock = GameClock::SpoofedNanos(self.active_replay.start_time);
            game.stored_events.clear();
            for ev in &self.active_replay.startup_events {
                game.stored_events.push_back(ev.clone());
            }

            game.replay_consume_events = true;
            let init_res = match game.init() {
                Ok(()) => match game.scene_change {
                    Some(SceneChange::Room(id)) => game.load_room(id),
                    Some(SceneChange::Restart) => game.restart(),
                    Some(SceneChange::End) => Ok(()),
                    Some(SceneChange::Load(ref mut path)) => {
                        let path = std::mem::take(path);
                        game.load_gm_save(path)
                    },
                    None => Ok(()),
                },
                Err(e) => Err(e),
            };
            game.replay_consume_events = false;
            game.stored_events.clear();

            if let Err(e) = init_res {
                self.err_string = Some(format!("Failed to initialize replay at frame 0: {}", e));
            }

            game.renderer.resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), true);
            *renderer_state = game.renderer.state();
            game.renderer.set_state(ui_renderer_state);

            let mut zero_rep = self.active_replay.clone();
            zero_rep.truncate_frames(0);
            self.base_savestate = SaveState::from(game, zero_rep, renderer_state.clone(), true);
            self.current_frame = 0;
            self.record_trajectory_point(0, game, classifier, settings);
        }

        if let Some(bin_state) = bin_savestate {
            self.keyframes.push((total, ReplayCheckpoint::Full(Rc::new(bin_state))));
        }
        self.base_vfs_files = game.vfs_files.clone();
        let cur_sim = Rc::new(SimSnapshot::capture(game, renderer_state.clone()));
        if !init_from_start_save {
            self.base_sim_snapshot = Some(Rc::clone(&cur_sim));
            self.keyframes.push((0, ReplayCheckpoint::CompressedSim(Rc::new(cur_sim.compress()))));
        }
        self.keyframes.sort_by_key(|(f, _)| *f);
        self.near_checkpoints
            .push_back((self.current_frame, ReplayCheckpoint::Sim(Rc::clone(&cur_sim))));

        self.scan_state = if total > 0 && !init_from_start_save {
            Some(ScanProgress {
                next_frame: 0,
                cursor: cur_sim,
            })
        } else {
            None
        };

        if settings.show_trajectory && self.scan_state.is_some() {
            self.tick_background_scan(
                game,
                renderer_state,
                ui_renderer_state,
                classifier,
                settings,
                Duration::from_millis(12),
            );
        }

        self.playing = auto_play && total > 0;
        if self.playing && self.audio_enabled {
            game.audio.set_output_enabled(true);
            game.sync_audio_to_mixer();
        }
        self.last_tick = Instant::now();
        self.last_step_instant = Instant::now();
        self.measured_fps = settings.effective_playback_fps(game.room.speed);
    }

    pub fn load_from_path(
        &mut self,
        path: &Path,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
        auto_play: bool,
    ) -> Result<(), String> {
        let path_buf = path.to_path_buf();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let (replay, bin_state) = if ext.eq_ignore_ascii_case("bin") {
            let state = SaveState::from_file_for_game(&path_buf, &mut savestate::Buffer::new(), game)
                .map_err(|e| format!("Failed to load {:?}: {:?}", path, e))?;
            let rep = state.clone().into_replay();
            (rep, Some(state))
        } else if ext.eq_ignore_ascii_case("gmtas") {
            let rep = Replay::from_file(&path_buf).map_err(|e| format!("Failed to load {:?}: {:?}", path, e))?;
            (rep, None)
        } else {
            return Err("Unsupported replay file extension (expected .gmtas or .bin)".to_owned());
        };

        if let Some(parent) = path.parent() {
            self.source_dir = Some(parent.to_path_buf());
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("replay")
            .to_owned();
        self.load_replay_data(
            game,
            replay,
            name,
            bin_state,
            None,
            renderer_state,
            ui_renderer_state,
            ui_width,
            ui_height,
            classifier,
            settings,
            auto_play,
        );
        Ok(())
    }

    pub fn open_file_dialog(
        &mut self,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        let was_playing = self.playing;
        self.playing = false;
        if let Some(picked) = win_dialogs::pick_replay_file(self.source_dir.as_deref()) {
            if let Err(err) = self.load_from_path(
                &picked,
                game,
                renderer_state,
                ui_renderer_state,
                ui_width,
                ui_height,
                classifier,
                settings,
                true,
            ) {
                self.err_string = Some(err);
            }
        } else {
            self.playing = was_playing;
        }
    }

    fn keyframe_interval(&self) -> usize {
        (self.active_replay.frame_count() / 64).max(150)
    }

    fn will_store_checkpoint(&self, frame_idx: usize, allow_near: bool) -> bool {
        let interval = self.keyframe_interval();
        (frame_idx > 0 && frame_idx % interval == 0 && !self.keyframes.iter().any(|(f, _)| *f == frame_idx))
            || (allow_near
                && frame_idx % 15 == 0
                && self.near_checkpoints.back().map(|(f, _)| *f != frame_idx).unwrap_or(true))
    }

    fn is_action_frame(&self, frame_idx: usize) -> bool {
        if let Some(f) = self.active_replay.get_frame(frame_idx) {
            f.inputs.iter().any(|inp| matches!(inp, replay::Input::KeyPress(_) | replay::Input::MousePress(_)))
        } else {
            false
        }
    }

    fn try_record_trajectory_point(
        &mut self,
        frame_idx: usize,
        game: &Game,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) -> bool {
        if frame_idx >= self.trajectory.len() {
            return false;
        }
        if let Some(message) = self.seeds.observe(frame_idx, game.rand.seed()) {
            self.err_string.get_or_insert(message);
        }
        if let Some((room_id, x, y)) = find_primary_player_position(game, classifier, settings) {
            let is_action_frame = frame_idx > 0 && self.is_action_frame(frame_idx - 1);
            self.trajectory[frame_idx] = Some(TrajectoryPoint {
                room_id,
                x,
                y,
                is_action_frame,
            });
            return true;
        }
        false
    }

    fn record_trajectory_point(
        &mut self,
        frame_idx: usize,
        game: &Game,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        if self.try_record_trajectory_point(frame_idx, game, classifier, settings) {
            self.trajectory_version = self.trajectory_version.wrapping_add(1);
        }
    }

    fn keyframe_compressed_bytes(ckpt: &ReplayCheckpoint) -> usize {
        match ckpt {
            ReplayCheckpoint::CompressedSim(cs) => cs.compressed_bytes(),
            ReplayCheckpoint::Sim(_) => 64 * 1024,
            ReplayCheckpoint::Full(_) => 256 * 1024,
        }
    }

    fn push_keyframe(&mut self, frame_idx: usize, ckpt: ReplayCheckpoint) {
        let out_of_order = self.keyframes.last().map(|(lf, _)| *lf > frame_idx).unwrap_or(false);
        self.keyframes.push((frame_idx, ckpt));
        if out_of_order {
            self.keyframes.sort_by_key(|(f, _)| *f);
        }
        let mut total_bytes: usize = self.keyframes.iter().map(|(_, c)| Self::keyframe_compressed_bytes(c)).sum();
        while total_bytes > MAX_REPLAY_KEYFRAME_BYTES && self.keyframes.len() > 2 {
            // Evict intermediate keyframe with smallest spacing between neighbors
            let mut best_idx = None;
            let mut best_gap = usize::MAX;
            for i in 1..(self.keyframes.len() - 1) {
                let gap = self.keyframes[i + 1].0.saturating_sub(self.keyframes[i - 1].0);
                if gap < best_gap {
                    best_gap = gap;
                    best_idx = Some(i);
                }
            }
            if let Some(idx) = best_idx {
                let (_, removed) = self.keyframes.remove(idx);
                total_bytes = total_bytes.saturating_sub(Self::keyframe_compressed_bytes(&removed));
            } else {
                break;
            }
        }
    }

    fn store_sim_checkpoint(
        &mut self,
        frame_idx: usize,
        game: &mut Game,
        renderer_state: Option<&RendererState>,
        allow_near: bool,
    ) {
        let interval = self.keyframe_interval();
        let need_kf =
            frame_idx > 0 && frame_idx % interval == 0 && !self.keyframes.iter().any(|(f, _)| *f == frame_idx);
        let need_near = allow_near
            && frame_idx % 15 == 0
            && self.near_checkpoints.back().map(|(f, _)| *f != frame_idx).unwrap_or(true);
        if !need_kf && !need_near {
            return;
        }
        let ren = renderer_state.cloned().unwrap_or_else(|| game.renderer.state());
        let snap = Rc::new(SimSnapshot::capture(game, ren));
        if need_kf {
            self.push_keyframe(frame_idx, ReplayCheckpoint::CompressedSim(Rc::new(snap.compress())));
        }
        if need_near {
            if self.near_checkpoints.len() >= 12 {
                self.near_checkpoints.pop_front();
            }
            self.near_checkpoints.push_back((frame_idx, ReplayCheckpoint::Sim(snap)));
        }
    }

    fn maybe_store_checkpoint(&mut self, frame_idx: usize, game: &mut Game, renderer_state: &RendererState) {
        if game.room.show_colour && game.auto_draw {
            self.store_sim_checkpoint(frame_idx, game, Some(renderer_state), true);
            return;
        }
        let interval = self.keyframe_interval();
        if frame_idx > 0 && frame_idx % interval == 0 && !self.keyframes.iter().any(|(f, _)| *f == frame_idx) {
            let mut rep = self.active_replay.clone();
            rep.truncate_frames(frame_idx);
            let st = Rc::new(SaveState::from(game, rep, renderer_state.clone(), true));
            self.push_keyframe(frame_idx, ReplayCheckpoint::Full(st));
        }

        if frame_idx % 15 == 0 {
            let should_push = self.near_checkpoints.back().map(|(f, _)| *f != frame_idx).unwrap_or(true);
            if should_push {
                let mut rep = self.active_replay.clone();
                rep.truncate_frames(frame_idx);
                let st = Rc::new(SaveState::from(game, rep, renderer_state.clone(), true));
                if self.near_checkpoints.len() >= 6 {
                    self.near_checkpoints.pop_front();
                }
                self.near_checkpoints.push_back((frame_idx, ReplayCheckpoint::Full(st)));
            }
        }
    }

    fn restore_checkpoint_before(
        &mut self,
        target: usize,
        allow_sim: bool,
        game: &mut Game,
        renderer_state: &mut RendererState,
    ) -> (usize, bool, bool) {
        let mut best_frame = if self.current_frame <= target { self.current_frame } else { 0 };
        let mut best_state: Option<ReplayCheckpoint> = None;

        for (f, st) in self.keyframes.iter().chain(self.near_checkpoints.iter()) {
            if *f <= target && *f > best_frame {
                if !allow_sim && matches!(st, ReplayCheckpoint::Sim(_) | ReplayCheckpoint::CompressedSim(_)) {
                    continue;
                }
                best_frame = *f;
                best_state = Some(st.clone());
            }
        }
        if allow_sim {
            if let Some(ref scan) = self.scan_state {
                if scan.next_frame <= target && scan.next_frame > best_frame {
                    best_frame = scan.next_frame;
                    best_state = Some(ReplayCheckpoint::Sim(Rc::clone(&scan.cursor)));
                }
            }
        }

        if best_state.is_none() && self.current_frame > target {
            best_frame = 0;
            best_state = if allow_sim {
                self.base_sim_snapshot
                    .as_ref()
                    .map(|s| ReplayCheckpoint::Sim(Rc::clone(s)))
                    .or_else(|| Some(ReplayCheckpoint::Full(Rc::new(self.base_savestate.clone()))))
            } else {
                Some(ReplayCheckpoint::Full(Rc::new(self.base_savestate.clone())))
            };
        }

        if let Some(ckpt) = best_state {
            let (ren, loaded_full) = match ckpt {
                ReplayCheckpoint::Full(st) => {
                    let (_, ren) = (*st).clone().load_into(game);
                    if best_frame == 0 {
                        game.vfs_files = self.base_vfs_files.clone();
                    }
                    (ren, true)
                },
                ReplayCheckpoint::Sim(snap) => (snap.restore(game), false),
                ReplayCheckpoint::CompressedSim(cs) => (cs.restore(game), false),
            };
            *renderer_state = ren;
            self.current_frame = best_frame;
            (best_frame, loaded_full, !loaded_full)
        } else {
            (self.current_frame, false, false)
        }
    }

    pub fn request_seek_to_frame(
        &mut self,
        target_frame: usize,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        let total = self.active_replay.frame_count();
        let target = target_frame.min(total);
        if target == self.current_frame {
            self.pending_seek = None;
            self.record_trajectory_point(target, game, classifier, settings);
            return;
        }

        // Restoring an intermediate target synchronously can replay the previous long gap twice.
        self.pending_seek = Some(target);
        self.step_pending_seek(target, Duration::from_millis(8), game, renderer_state,
            ui_renderer_state, ui_width, ui_height, classifier, settings);
    }

    fn step_pending_seek(
        &mut self,
        target: usize,
        budget: Duration,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        let total = self.active_replay.frame_count();
        let target = target.min(total);
        if self.current_frame == target {
            self.pending_seek = None;
            return;
        }

        let prev_audio = game.audio.output_enabled();
        game.audio.set_output_enabled(false);

        let seek_cap = target.saturating_sub(1);
        let (mut start, mut loaded_full, mut used_sim) =
            self.restore_checkpoint_before(seek_cap, target > 0, game, renderer_state);
        if used_sim && (!game.room.show_colour || !game.auto_draw) {
            self.current_frame = usize::MAX;
            let fallback = self.restore_checkpoint_before(target, false, game, renderer_state);
            start = fallback.0;
            loaded_full = fallback.1;
            used_sim = fallback.2;
        }

        if start >= target {
            if loaded_full {
                game.renderer
                    .resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), false);
            }
            game.renderer.set_suppress_draws(false);
            game.renderer.set_state(ui_renderer_state);
            self.record_trajectory_point(start, game, classifier, settings);
            self.pending_seek = None;
            game.audio.set_output_enabled(prev_audio);
            return;
        }

        let mut game_state_active = used_sim;
        let mut batch_open = false;
        let mut added_traj = false;
        let slice_start = Instant::now();
        let mut stepped = 0usize;

        for f in start..target {
            if self.active_replay.get_frame(f).is_none() {
                self.pending_seek = None;
                break;
            }
            let next_f = f + 1;
            stepped += 1;
            let slice_done =
                next_f == target || (stepped > 0 && (stepped & 3) == 0 && slice_start.elapsed() >= budget);
            let can_suppress = !slice_done && game.room.show_colour && game.auto_draw;

            if !can_suppress && !batch_open {
                let draw_stored_prev = !game_state_active || !game.room.show_colour || !game.auto_draw;
                prepare_replay_draw_frame(
                    game,
                    if game_state_active { None } else { Some(renderer_state) },
                    draw_stored_prev,
                );
                game_state_active = true;
                batch_open = true;
            } else if can_suppress && !game_state_active {
                game.renderer.set_state(renderer_state);
                game_state_active = true;
            }

            let step_err = {
                let Some(frame_data) = self.active_replay.get_frame(f) else {
                    self.pending_seek = None;
                    break;
                };
                step_replay_frame_in_batch(game, frame_data, can_suppress)
            };
            if let Some(err) = step_err {
                if batch_open {
                    end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                    batch_open = false;
                    game_state_active = false;
                } else {
                    game.renderer.set_suppress_draws(false);
                    game.renderer.set_state(ui_renderer_state);
                    game_state_active = false;
                }
                self.err_string = Some(format!("Frame {}: {err}", f));
                self.playing = false;
                self.pending_seek = None;
                break;
            }

            self.current_frame = next_f;
            if self.try_record_trajectory_point(next_f, game, classifier, settings) {
                added_traj = true;
            }

            let allow_near = next_f + 180 >= target;
            let needs_full_ckpt =
                (!game.room.show_colour || !game.auto_draw) && self.will_store_checkpoint(next_f, allow_near);

            if slice_done && batch_open {
                end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                batch_open = false;
                game_state_active = false;
            } else if needs_full_ckpt {
                if batch_open {
                    end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                    batch_open = false;
                    game_state_active = false;
                }
                self.maybe_store_checkpoint(self.current_frame, game, renderer_state);
            }

            if game.room.show_colour && game.auto_draw {
                let ren_opt = if slice_done || !game_state_active {
                    Some(&*renderer_state)
                } else {
                    None
                };
                self.store_sim_checkpoint(next_f, game, ren_opt, allow_near);
            }

            if slice_done {
                break;
            }
        }
        if added_traj {
            self.trajectory_version = self.trajectory_version.wrapping_add(1);
        }
        if batch_open {
            end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
        } else if game_state_active {
            game.renderer.set_suppress_draws(false);
            game.renderer.set_state(ui_renderer_state);
        }
        if self.current_frame >= target {
            self.pending_seek = None;
        }
        game.audio.set_output_enabled(prev_audio);
    }

    pub fn seek_to_frame(
        &mut self,
        target_frame: usize,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        self.pending_seek = None;
        let total = self.active_replay.frame_count();
        let target = target_frame.min(total);
        if target == self.current_frame {
            self.record_trajectory_point(target, game, classifier, settings);
            return;
        }

        let prev_audio = game.audio.output_enabled();
        game.audio.set_output_enabled(false);

        let seek_cap = target.saturating_sub(1);
        let (mut start, mut loaded_full, mut used_sim) =
            self.restore_checkpoint_before(seek_cap, target > 0, game, renderer_state);
        if used_sim && (!game.room.show_colour || !game.auto_draw) {
            self.current_frame = usize::MAX;
            let fallback = self.restore_checkpoint_before(target, false, game, renderer_state);
            start = fallback.0;
            loaded_full = fallback.1;
            used_sim = fallback.2;
        }

        if start == target {
            if loaded_full {
                game.renderer
                    .resize_framebuffer(u32::from(ui_width.max(1)), u32::from(ui_height.max(1)), false);
            }
            game.renderer.set_suppress_draws(false);
            game.renderer.set_state(ui_renderer_state);
            self.record_trajectory_point(target, game, classifier, settings);
            game.audio.set_output_enabled(prev_audio);
            if prev_audio && self.playing && self.audio_enabled {
                game.sync_audio_to_mixer();
            }
            return;
        }

        let mut game_state_active = used_sim;
        let mut batch_open = false;
        let mut added_traj = false;

        for f in start..target {
            if self.active_replay.get_frame(f).is_none() {
                break;
            }
            let next_f = f + 1;
            let is_last = next_f == target;
            let can_suppress = !is_last && game.room.show_colour && game.auto_draw;

            if !can_suppress && !batch_open {
                let draw_stored_prev = !game_state_active || !game.room.show_colour || !game.auto_draw;
                prepare_replay_draw_frame(
                    game,
                    if game_state_active { None } else { Some(renderer_state) },
                    draw_stored_prev,
                );
                game_state_active = true;
                batch_open = true;
            } else if can_suppress && !game_state_active {
                game.renderer.set_state(renderer_state);
                game_state_active = true;
            }

            let step_err = {
                let Some(frame_data) = self.active_replay.get_frame(f) else {
                    break;
                };
                step_replay_frame_in_batch(game, frame_data, can_suppress)
            };
            if let Some(err) = step_err {
                if batch_open {
                    end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                    batch_open = false;
                    game_state_active = false;
                } else {
                    game.renderer.set_suppress_draws(false);
                    game.renderer.set_state(ui_renderer_state);
                    game_state_active = false;
                }
                self.err_string = Some(format!("Frame {}: {err}", f));
                self.playing = false;
                break;
            }

            self.current_frame = next_f;
            if self.try_record_trajectory_point(self.current_frame, game, classifier, settings) {
                added_traj = true;
            }

            let allow_near = next_f + 180 >= target;
            let needs_full_ckpt =
                (!game.room.show_colour || !game.auto_draw) && self.will_store_checkpoint(next_f, allow_near);

            if is_last && batch_open {
                end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                batch_open = false;
                game_state_active = false;
            } else if needs_full_ckpt {
                if batch_open {
                    end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                    batch_open = false;
                    game_state_active = false;
                }
                self.maybe_store_checkpoint(self.current_frame, game, renderer_state);
            }

            if game.room.show_colour && game.auto_draw {
                let ren_opt = if is_last || !game_state_active {
                    Some(&*renderer_state)
                } else {
                    None
                };
                self.store_sim_checkpoint(next_f, game, ren_opt, allow_near);
            }
        }
        if added_traj {
            self.trajectory_version = self.trajectory_version.wrapping_add(1);
        }
        if batch_open {
            end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
        } else if game_state_active {
            game.renderer.set_suppress_draws(false);
            game.renderer.set_state(ui_renderer_state);
        }
        game.audio.set_output_enabled(prev_audio);
        if prev_audio && self.playing && self.audio_enabled {
            game.sync_audio_to_mixer();
        }
    }

    fn advance_one_playback_frame(
        &mut self,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        let total = self.active_replay.frame_count();
        if self.current_frame >= total {
            if self.loop_playback && total > 0 {
                self.seek_to_frame(
                    0,
                    game,
                    renderer_state,
                    ui_renderer_state,
                    ui_width,
                    ui_height,
                    classifier,
                    settings,
                );
            } else {
                self.playing = false;
                game.audio.set_output_enabled(false);
            }
            return;
        }

        let Some(frame_data) = self.active_replay.get_frame(self.current_frame).cloned() else {
            self.playing = false;
            game.audio.set_output_enabled(false);
            return;
        };

        game.audio.set_output_enabled(self.audio_enabled && !settings.unlimited_fps);
        if let Some(err) = step_replay_frame(
            game,
            &frame_data,
            renderer_state,
            ui_renderer_state,
            ui_width,
            ui_height,
            true,
        ) {
            self.err_string = Some(format!("Frame {}: {err}", self.current_frame));
            self.playing = false;
            game.audio.set_output_enabled(false);
            return;
        }

        self.current_frame += 1;
        self.record_trajectory_point(self.current_frame, game, classifier, settings);
        self.maybe_store_checkpoint(self.current_frame, game, renderer_state);

        let dt = self.last_step_instant.elapsed().as_secs_f32();
        self.last_step_instant = Instant::now();
        if dt > 0.0005 && dt < 1.0 {
            let inst_fps = 1.0 / dt;
            self.measured_fps = if self.measured_fps <= 0.1 {
                inst_fps
            } else {
                self.measured_fps * 0.8 + inst_fps * 0.2
            };
        }

        if self.current_frame >= total {
            if self.loop_playback && total > 0 {
                self.seek_to_frame(
                    0,
                    game,
                    renderer_state,
                    ui_renderer_state,
                    ui_width,
                    ui_height,
                    classifier,
                    settings,
                );
            } else {
                self.playing = false;
                game.audio.set_output_enabled(false);
            }
        }
    }

    fn advance_unlimited_playback_batch(
        &mut self,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
    ) {
        let total = self.active_replay.frame_count();
        if self.current_frame >= total {
            if self.loop_playback && total > 0 {
                self.seek_to_frame(
                    0,
                    game,
                    renderer_state,
                    ui_renderer_state,
                    ui_width,
                    ui_height,
                    classifier,
                    settings,
                );
            } else {
                self.playing = false;
                game.audio.set_output_enabled(false);
            }
            return;
        }

        if game.audio.output_enabled() {
            game.audio.set_output_enabled(false);
        }

        let batch_start = Instant::now();
        let mut steps = 0usize;
        let mut batch_open = false;
        let mut added_traj = false;
        let mut reached_end = false;

        while self.playing
            && self.current_frame < total
            && (steps == 0 || (steps < 32 && batch_start.elapsed() < Duration::from_millis(12)))
        {
            if !batch_open {
                begin_replay_batch(game, renderer_state);
                batch_open = true;
            }
            let step_err = {
                let Some(frame_data) = self.active_replay.get_frame(self.current_frame) else {
                    self.playing = false;
                    break;
                };
                step_replay_frame_in_batch(game, frame_data, false)
            };
            if let Some(err) = step_err {
                end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                batch_open = false;
                self.err_string = Some(format!("Frame {}: {err}", self.current_frame));
                self.playing = false;
                break;
            }

            steps += 1;
            self.current_frame += 1;
            if self.try_record_trajectory_point(self.current_frame, game, classifier, settings) {
                added_traj = true;
            }

            if self.current_frame >= total {
                reached_end = true;
            }

            let needs_full_ckpt =
                (!game.room.show_colour || !game.auto_draw) && self.will_store_checkpoint(self.current_frame, true);
            if needs_full_ckpt || reached_end {
                if batch_open {
                    end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
                    batch_open = false;
                }
                self.maybe_store_checkpoint(self.current_frame, game, renderer_state);
                if reached_end {
                    break;
                }
            } else if game.room.show_colour && game.auto_draw {
                self.store_sim_checkpoint(self.current_frame, game, None, true);
            }
        }

        if batch_open {
            end_replay_batch(game, renderer_state, ui_renderer_state, ui_width, ui_height);
        }
        if added_traj {
            self.trajectory_version = self.trajectory_version.wrapping_add(1);
        }

        if steps > 0 {
            let batch_dt = batch_start.elapsed().as_secs_f32();
            if batch_dt > 1e-5 && batch_dt < 1.0 {
                let inst_fps = steps as f32 / batch_dt;
                self.measured_fps = if self.measured_fps <= 0.1 {
                    inst_fps
                } else {
                    self.measured_fps * 0.8 + inst_fps * 0.2
                };
            }
            self.last_step_instant = Instant::now();
        }

        if reached_end {
            if self.loop_playback && total > 0 {
                self.seek_to_frame(
                    0,
                    game,
                    renderer_state,
                    ui_renderer_state,
                    ui_width,
                    ui_height,
                    classifier,
                    settings,
                );
            } else {
                self.playing = false;
                game.audio.set_output_enabled(false);
            }
        }
    }

    fn tick_background_scan(
        &mut self,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        settings: &ReplaySettings,
        budget: Duration,
    ) {
        let Some(mut scan) = self.scan_state.take() else {
            return;
        };
        let total = self.active_replay.frame_count();
        if total == 0 || scan.next_frame >= total {
            return;
        }

        let saved_user = SimSnapshot::capture(game, renderer_state.clone());
        let _ = scan.cursor.restore(game);
        let prev_sup = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.speculative_sim = true;

        let budget_start = Instant::now();
        let interval = self.keyframe_interval();
        let mut stepped = 0usize;
        let mut added_traj = false;

        while scan.next_frame < total && (stepped == 0 || (stepped & 3) != 0 || budget_start.elapsed() < budget) {
            let step_err = {
                let Some(frame_data) = self.active_replay.get_frame(scan.next_frame) else {
                    break;
                };
                step_replay_frame_in_batch(game, frame_data, true)
            };
            if let Some(err) = step_err {
                self.err_string = Some(format!("Frame {}: {err}", scan.next_frame));
                scan.next_frame = total;
                break;
            }
            let next_f = scan.next_frame + 1;
            scan.next_frame = next_f;
            stepped += 1;
            if self.try_record_trajectory_point(next_f, game, classifier, settings) {
                added_traj = true;
            }

            if next_f % interval == 0 && !self.keyframes.iter().any(|(f, _)| *f == next_f) {
                let snap = SimSnapshot::capture(game, game.renderer.state());
                self.push_keyframe(next_f, ReplayCheckpoint::CompressedSim(Rc::new(snap.compress())));
            }
        }

        if added_traj {
            self.trajectory_version = self.trajectory_version.wrapping_add(1);
        }
        if scan.next_frame < total {
            scan.cursor = Rc::new(SimSnapshot::capture(game, game.renderer.state()));
            self.scan_state = Some(scan);
        }

        let restored_ren = saved_user.restore(game);
        *renderer_state = restored_ren;
        game.speculative_sim = false;
        game.renderer.set_suppress_draws(prev_sup);
        game.audio.set_suppress_output(prev_sup_audio);
        game.renderer.set_state(ui_renderer_state);
    }

    pub fn tick_and_show(
        &mut self,
        frame: &imgui::Ui,
        game: &mut Game,
        renderer_state: &mut RendererState,
        ui_renderer_state: &RendererState,
        ui_width: u16,
        ui_height: u16,
        win_border_size: f32,
        win_frame_height: f32,
        project_replay: Option<&Replay>,
        settings: &mut ReplaySettings,
        settings_window: &mut ReplaySettingsWindow,
        classifier: &mut ObjectClassifier,
        mesh_cache: &mut ColliderMeshCache,
        client_settings: &mut ClientSettings,
    ) -> ReplayUiAction {
        let lang = client_settings.language;
        let mut ui_action = ReplayUiAction::None;

        if let Some(err) = self.err_string.clone() {
            if !frame.popup_notification(&err) {
                self.err_string = None;
            }
        }

        if let Some(target_seek) = self.pending_seek {
            let seek_budget = if client_settings.low_end_mode {
                Duration::from_millis(8)
            } else {
                Duration::from_millis(20)
            };
            self.step_pending_seek(
                target_seek,
                seek_budget,
                game,
                renderer_state,
                ui_renderer_state,
                ui_width,
                ui_height,
                classifier,
                settings,
            );
        } else if settings.show_trajectory
            && self.scan_state.is_some()
            && (!self.playing || !client_settings.low_end_mode)
        {
            // Background trajectory scan runs smoothly in SimSnapshot time slices without flicker
            let budget = if client_settings.low_end_mode {
                Duration::from_millis(2)
            } else if self.playing {
                Duration::from_millis(6)
            } else {
                Duration::from_millis(16)
            };
            self.tick_background_scan(game, renderer_state, ui_renderer_state, classifier, settings, budget);
        }

        // Real-time playback pacing
        let now = Instant::now();
        let elapsed = (now - self.last_tick).as_secs_f64();
        self.last_tick = now;

        let target_fps = settings.target_fps(game.room.speed);
        let eff_fps = settings.effective_playback_fps(game.room.speed);

        if self.playing && self.has_loaded_replay {
            if settings.unlimited_fps {
                self.playback_accumulator = 0.0;
                self.advance_unlimited_playback_batch(
                    game,
                    renderer_state,
                    ui_renderer_state,
                    ui_width,
                    ui_height,
                    classifier,
                    settings,
                );
            } else {
                if self.audio_enabled && !game.audio.output_enabled() {
                    game.audio.set_output_enabled(true);
                    game.sync_audio_to_mixer();
                }
                self.playback_accumulator += elapsed.min(0.25);
                let step_dt = 1.0 / f64::from(eff_fps);
                let mut steps = 0usize;
                while self.playback_accumulator >= step_dt && steps < 8 && self.playing {
                    self.playback_accumulator -= step_dt;
                    self.advance_one_playback_frame(
                        game,
                        renderer_state,
                        ui_renderer_state,
                        ui_width,
                        ui_height,
                        classifier,
                        settings,
                    );
                    steps += 1;
                }
                if steps >= 8 {
                    self.playback_accumulator = 0.0;
                }
            }
        } else {
            self.playback_accumulator = 0.0;
            self.measured_fps = if settings.unlimited_fps { 0.0 } else { eff_fps };
        }

        // Keyboard shortcuts when not typing in any text box
        if !frame.io().want_text_input && self.has_loaded_replay {
            let shift = frame.io().key_shift;
            let step = if shift { 10 } else { 1 };
            if frame.is_key_pressed(imgui::Key::Space) {
                self.pending_seek = None;
                if self.current_frame >= self.active_replay.frame_count() && !self.playing {
                    self.seek_to_frame(0, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                self.playing = !self.playing;
                self.last_step_instant = Instant::now();
                let should_play_audio = self.audio_enabled && self.playing && !settings.unlimited_fps;
                let was_enabled = game.audio.output_enabled();
                game.audio.set_output_enabled(should_play_audio);
                if should_play_audio && !was_enabled {
                    game.sync_audio_to_mixer();
                }
            } else if frame.is_key_pressed(imgui::Key::LeftArrow) || frame.is_key_pressed(imgui::Key::Comma) {
                self.playing = false;
                self.pending_seek = None;
                game.audio.set_output_enabled(false);
                let t = self.current_frame.saturating_sub(step);
                self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
            } else if frame.is_key_pressed(imgui::Key::RightArrow) || frame.is_key_pressed(imgui::Key::Period) {
                self.playing = false;
                self.pending_seek = None;
                game.audio.set_output_enabled(false);
                let t = (self.current_frame + step).min(self.active_replay.frame_count());
                self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
            } else if frame.is_key_pressed(imgui::Key::Home) {
                self.playing = false;
                self.pending_seek = None;
                game.audio.set_output_enabled(false);
                self.seek_to_frame(0, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
            } else if frame.is_key_pressed(imgui::Key::End) {
                self.playing = false;
                game.audio.set_output_enabled(false);
                let t = self.active_replay.frame_count();
                self.request_seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
            }
        }

        // 1. Game Viewport Window
        let (w, h) = game.renderer.stored_size();
        frame
            .window(format!("{}###ReplayGameView", game.get_window_title()))
            .position([f32::from(ui_width) - w as f32 - 8.0, 26.0], imgui::Condition::FirstUseEver)
            .size(
                [
                    w as f32 + (2.0 * win_border_size),
                    h as f32 + win_border_size + win_frame_height,
                ],
                imgui::Condition::Always,
            )
            .resizable(false)
            .menu_bar(false)
            .build(|| {
                let [wx, wy] = frame.window_pos();
                self.view_data = ReplayGameViewData {
                    renderer: (&mut game.renderer) as *mut _,
                    x: (wx + win_border_size) as i32,
                    y: (wy + win_frame_height) as i32,
                    w,
                    h,
                };
                unsafe extern "C" fn callback(
                    _draw_list: *const imgui::sys::ImDrawList,
                    ptr: *const imgui::sys::ImDrawCmd,
                ) {
                    let data = &*((*ptr).UserCallbackData as *mut ReplayGameViewData);
                    (*data.renderer).draw_stored(data.x, data.y, data.w, data.h);
                }
                frame.callback(callback, &mut self.view_data);

                let hud = OverlayHudInfo {
                    current_frame: self.current_frame,
                    total_frames: self.active_replay.frame_count(),
                    measured_fps: if self.playing { self.measured_fps } else { eff_fps },
                    target_fps,
                    playback_speed: settings.playback_speed,
                    trajectory: &self.trajectory,
                    trajectory_version: self.trajectory_version,
                };
                crate::game::recording::overlay::draw_overlays(
                    frame,
                    game,
                    [self.view_data.x as f32, self.view_data.y as f32],
                    [w as f32, h as f32],
                    settings,
                    classifier,
                    mesh_cache,
                    &hud,
                    &client_settings.visual_colors,
                    client_settings.low_end_mode,
                );
            });

        // 2. Replay Video-Player Window
        frame
            .window(format!("{}###Replay Player", tr(lang, "Replay Player", "Просмотр Replay")))
            .position([8.0, 28.0], imgui::Condition::FirstUseEver)
            .size([500.0, 215.0], imgui::Condition::FirstUseEver)
            .build(|| {
                frame.text(&format!("{}: {}", tr(lang, "Replay", "Реплей"), self.source_name));
                frame.same_line();
                if frame.small_button(format!("{}###btn_rp_open", tr(lang, "Load .gmtas / .bin...", "Открыть .gmtas / .bin..."))) {
                    self.open_file_dialog(
                        game,
                        renderer_state,
                        ui_renderer_state,
                        ui_width,
                        ui_height,
                        classifier,
                        settings,
                    );
                }
                if let Some(proj_rep) = project_replay {
                    frame.same_line();
                    if frame.small_button(format!("{}###btn_rp_use_proj", tr(lang, "Use Project TAS", "Взять TAS проекта"))) {
                        self.load_replay_data(
                            game,
                            proj_rep.clone(),
                            format!("{} ({} {})", tr(lang, "Project TAS", "TAS проекта"), proj_rep.frame_count(), tr(lang, "frames", "кадров")),
                            None,
                            None,
                            renderer_state,
                            ui_renderer_state,
                            ui_width,
                            ui_height,
                            classifier,
                            settings,
                            false,
                        );
                        self.is_project_tas = true;
                    }
                }

                let total = self.active_replay.frame_count();
                if let Some(target_seek) = self.pending_seek {
                    let frac = if target_seek > 0 {
                        (self.current_frame as f32 / target_seek as f32).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let avail = frame.content_region_avail()[0];
                    ProgressBar::new(frac)
                        .size([(avail - 68.0).max(120.0), 18.0])
                        .overlay_text(format!("{}: {}/{}", tr(lang, "Seeking", "Перемотка"), self.current_frame, target_seek))
                        .build(frame);
                    frame.same_line();
                    if frame.small_button(format!("{}###btn_rp_cancel_seek", tr(lang, "Cancel", "Отмена"))) {
                        self.pending_seek = None;
                    }
                } else if let Some(ref scan) = self.scan_state {
                    let frac = if total > 0 { scan.next_frame as f32 / total as f32 } else { 1.0 };
                    let avail = frame.content_region_avail()[0];
                    ProgressBar::new(frac)
                        .size([(avail - 68.0).max(120.0), 18.0])
                        .overlay_text(format!("{}: {}/{}", tr(lang, "Scanning path", "Скан пути"), scan.next_frame, total))
                        .build(frame);
                    frame.same_line();
                    if frame.small_button(format!("{}###btn_rp_stop_scan", tr(lang, "Stop", "Стоп"))) {
                        self.scan_state = None;
                    }
                }

                let cur_time = format_timecode(self.current_frame, target_fps);
                let tot_time = format_timecode(total, target_fps);
                let rate_label = if settings.unlimited_fps {
                    if self.playing && self.measured_fps > 0.1 {
                        format!("(Unlimited @ {:.0} fps)", self.measured_fps)
                    } else {
                        "(Unlimited)".to_owned()
                    }
                } else {
                    format!("({:.2}x @ {:.0} fps)", settings.playback_speed, target_fps)
                };
                frame.text(&format!(
                    "{}: {} / {}   |   {} / {}   {}",
                    tr(lang, "Frame", "Кадр"),
                    self.current_frame,
                    total,
                    cur_time,
                    tot_time,
                    rate_label
                ));

                // Timeline Scrubber
                let shown_frame = self.pending_seek.unwrap_or(self.current_frame);
                let mut scrub = shown_frame as i32;
                let max_f = total as i32;
                frame.set_next_item_width(-1.0);
                if frame
                    .slider_config("##timeline_scrubber", 0, max_f.max(0))
                    .display_format(format!("{} / {}", shown_frame, total))
                    .build(&mut scrub)
                {
                    if self.has_loaded_replay {
                        self.playing = false;
                        game.audio.set_output_enabled(false);
                        self.request_seek_to_frame(
                            scrub.max(0) as usize,
                            game,
                            renderer_state,
                            ui_renderer_state,
                            ui_width,
                            ui_height,
                            classifier,
                            settings,
                        );
                    }
                }

                // Video Player Transport Buttons
                let play_label = if self.playing {
                    format!("{}###btn_rp_play", tr(lang, "Pause", "Пауза"))
                } else {
                    format!("{}###btn_rp_play", tr(lang, "Play", "Играть"))
                };
                let btn_h = 26.0;
                if frame.button_with_size("|<", [32.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    self.seek_to_frame(0, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                frame.same_line();
                if frame.button_with_size("<< -10", [54.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    let t = self.current_frame.saturating_sub(10);
                    self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                frame.same_line();
                if frame.button_with_size("< -1", [46.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    let t = self.current_frame.saturating_sub(1);
                    self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                frame.same_line();
                let play_tok = if self.playing {
                    Some(frame.push_style_color(StyleColor::Button, [0.22, 0.56, 0.34, 1.0]))
                } else {
                    Some(frame.push_style_color(StyleColor::Button, [0.20, 0.42, 0.68, 1.0]))
                };
                if frame.button_with_size(&play_label, [68.0, btn_h]) && self.has_loaded_replay {
                    if self.current_frame >= total && !self.playing {
                        self.seek_to_frame(0, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                    }
                    self.playing = !self.playing;
                    self.last_step_instant = Instant::now();
                    let should_play_audio = self.audio_enabled && self.playing && !settings.unlimited_fps;
                    let was_enabled = game.audio.output_enabled();
                    game.audio.set_output_enabled(should_play_audio);
                    if should_play_audio && !was_enabled {
                        game.sync_audio_to_mixer();
                    }
                }
                if let Some(t) = play_tok {
                    t.end();
                }
                frame.same_line();
                if frame.button_with_size("+1 >", [46.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    let t = (self.current_frame + 1).min(total);
                    self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                frame.same_line();
                if frame.button_with_size("+10 >>", [54.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    let t = (self.current_frame + 10).min(total);
                    self.seek_to_frame(t, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }
                frame.same_line();
                if frame.button_with_size(">|", [32.0, btn_h]) && self.has_loaded_replay {
                    self.playing = false;
                    game.audio.set_output_enabled(false);
                    self.request_seek_to_frame(total, game, renderer_state, ui_renderer_state, ui_width, ui_height, classifier, settings);
                }

                // Secondary controls row
                frame.checkbox(format!("{}##rp_loop", tr(lang, "Loop", "Повтор")), &mut self.loop_playback);
                frame.same_line();
                if frame.checkbox(format!("{}##rp_audio", tr(lang, "Audio", "Звук")), &mut self.audio_enabled) {
                    let should_play_audio = self.audio_enabled && self.playing && !settings.unlimited_fps;
                    let was_enabled = game.audio.output_enabled();
                    game.audio.set_output_enabled(should_play_audio);
                    if should_play_audio && !was_enabled {
                        game.sync_audio_to_mixer();
                    }
                }
                frame.same_line();
                if frame.checkbox(
                    format!("{}##rp_unlim_fps", tr(lang, "Unlimited FPS", "Без лимита FPS")),
                    &mut settings.unlimited_fps,
                ) {
                    settings.mark_dirty();
                    settings.save();
                    let should_play_audio = self.audio_enabled && self.playing && !settings.unlimited_fps;
                    let was_enabled = game.audio.output_enabled();
                    game.audio.set_output_enabled(should_play_audio);
                    if should_play_audio && !was_enabled {
                        game.sync_audio_to_mixer();
                    }
                }
                if frame.is_item_hovered() {
                    frame.tooltip_text(tr(
                        lang,
                        "Removes all FPS limits for Replay playback & video recording and bypasses VSync completely (swap interval 0, no frame sleep).",
                        "Полностью снимает ограничения FPS для воспроизведения и записи видео реплея и не привязан к VSync (отключает swap interval и задержку кадра).",
                    ));
                }
                frame.same_line();
                if frame.small_button(format!("{}###btn_rp_rescan", tr(lang, "Re-scan Path", "Обновить путь")))
                    && self.has_loaded_replay
                    && total > 0
                {
                    if let Some(base_sim) = self.base_sim_snapshot.as_ref().map(Rc::clone) {
                        self.playing = false;
                        self.pending_seek = None;
                        game.audio.set_output_enabled(false);
                        self.trajectory = vec![None; total + 1];
                        self.trajectory_version = self.trajectory_version.wrapping_add(1);
                        self.scan_state = Some(ScanProgress {
                            next_frame: 0,
                            cursor: base_sim,
                        });
                    }
                }
                frame.same_line();
                frame.checkbox(
                    format!("{}##rp_settings", tr(lang, "Settings", "Настройки")),
                    &mut settings_window.is_open,
                );
                if self.has_loaded_replay {
                    frame.same_line();
                    let cont_tok = frame.push_style_color(StyleColor::Button, [0.18, 0.52, 0.32, 1.0]);
                    if frame.small_button(format!(
                        "{}###btn_cont_tas",
                        tr(lang, "Continue TAS from this frame", "Продолжить TAS с этого кадра")
                    )) {
                        self.playing = false;
                        game.audio.set_output_enabled(false);
                        ui_action = ReplayUiAction::RequestContinueTas;
                    }
                    cont_tok.end();
                }

                if self.has_loaded_replay && total > 0 {
                    frame.same_line();
                    let ig_tok = frame.push_style_color(StyleColor::Button, [0.20, 0.50, 0.34, 1.0]);
                    if frame.small_button(format!(
                        "{}###btn_rp_watch_game",
                        tr(lang, "Watch in Game", "Просмотр через игру")
                    )) {
                        self.playing = false;
                        game.audio.set_output_enabled(false);
                        ui_action = ReplayUiAction::LaunchInGame;
                    }
                    ig_tok.end();
                    if frame.is_item_hovered() {
                        frame.tooltip_text(tr(
                            lang,
                            "Launch a standalone game window and play this recorded TAS.",
                            "Запустить отдельное окно игры и проиграть этот TAS.",
                        ));
                    }

                    frame.same_line();
                    let rec_tok = frame.push_style_color(StyleColor::Button, [0.68, 0.24, 0.24, 1.0]);
                    if frame.small_button(format!(
                        "{}###btn_rp_rec_video",
                        tr(lang, "Record Video (.mp4/.mkv)", "Записать видео (.mp4/.mkv)")
                    )) {
                        self.playing = false;
                        game.audio.set_output_enabled(false);
                        ui_action = ReplayUiAction::RecordVideo;
                    }
                    rec_tok.end();
                    if frame.is_item_hovered() {
                        frame.tooltip_text(tr(
                            lang,
                            "Render this TAS to .mp4 or .mkv video with sound into the project folder.",
                            "Записать этот TAS в видеофайл .mp4 или .mkv со звуком в папку проекта.",
                        ));
                    }
                }

                if let Some(notice) = self.last_backup_notice.clone() {
                    frame.text_colored([0.45, 0.90, 0.62, 1.0], &notice);
                    if let Some(dir) = self.last_notice_dir.clone() {
                        frame.same_line();
                        if frame.small_button(format!(
                            "{}###btn_open_notice_dir",
                            tr(lang, "Open Folder", "Открыть папку")
                        )) {
                            crate::win_dialogs::open_folder_in_explorer(&dir);
                        }
                    }
                    frame.same_line();
                    if frame.small_button("x##dismiss_bkp_notice") {
                        self.last_backup_notice = None;
                        self.last_notice_dir = None;
                    }
                }

                // Current frame input readout
                if let Some(f) = self.active_replay.get_frame(self.current_frame) {
                    let mut input_summary = Vec::new();
                    for inp in &f.inputs {
                        match inp {
                            replay::Input::KeyPress(k) => {
                                let name = Button::try_from(*k)
                                    .map(|b| b.to_string())
                                    .unwrap_or_else(|_| format!("VK{}", k));
                                input_summary.push(format!("+{}", name));
                            },
                            replay::Input::KeyRelease(k) => {
                                let name = Button::try_from(*k)
                                    .map(|b| b.to_string())
                                    .unwrap_or_else(|_| format!("VK{}", k));
                                input_summary.push(format!("-{}", name));
                            },
                            replay::Input::MousePress(b) => input_summary.push(format!("+M{}", b)),
                            replay::Input::MouseRelease(b) => input_summary.push(format!("-M{}", b)),
                            replay::Input::MouseWheelUp => input_summary.push("WheelUp".to_owned()),
                            replay::Input::MouseWheelDown => input_summary.push("WheelDown".to_owned()),
                        }
                    }
                    let summary = if input_summary.is_empty() {
                        "-".to_owned()
                    } else {
                        input_summary.join(" ")
                    };
                    let wt_tag = match f.new_time {
                        Some(t_ns) => format!(" | [Window Trick -> {} ms]", t_ns / 1_000_000),
                        None => String::new(),
                    };
                    frame.text_disabled(&format!(
                        "{}: ({}, {}) | {}: {}{}",
                        tr(lang, "Next frame mouse", "Мышь сл. кадра"),
                        f.mouse_x,
                        f.mouse_y,
                        tr(lang, "Inputs", "Ввод"),
                        summary,
                        wt_tag
                    ));
                } else if self.has_loaded_replay {
                    if total == 0 {
                        frame.text_disabled(tr(lang, "Replay has 0 frames.", "В реплее 0 кадров."));
                    } else {
                        frame.text_colored(
                            [0.35, 0.95, 0.55, 1.0],
                            tr(lang, "TAS playback finished.", "Воспроизведение TAS завершено."),
                        );
                    }
                    frame.same_line();
                    let cont_tok = frame.push_style_color(StyleColor::Button, [0.18, 0.52, 0.32, 1.0]);
                    if frame.small_button(format!(
                        "{}###btn_cont_tas_end",
                        tr(lang, "Continue TAS from this frame", "Продолжить TAS с этого кадра")
                    )) {
                        self.playing = false;
                        game.audio.set_output_enabled(false);
                        ui_action = ReplayUiAction::RequestContinueTas;
                    }
                    cont_tok.end();
                } else {
                    frame.text_disabled(tr(
                        lang,
                        "Load a .gmtas / .bin replay file to play or inspect frames.",
                        "Откройте файл .gmtas / .bin для просмотра и анализа кадров.",
                    ));
                }
            });

        // 3. Replay Settings Window
        settings_window.draw(frame, game, settings, classifier, client_settings);

        ui_action
    }
}

fn format_timecode(frames: usize, fps: f32) -> String {
    let total_secs = frames as f64 / f64::from(fps.max(1.0));
    let mins = (total_secs / 60.0).floor() as u64;
    let secs = total_secs - (mins as f64 * 60.0);
    format!("{:02}:{:05.2}", mins, secs)
}

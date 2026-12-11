use crate::{
    client_settings::{tr, ClientSettings, Language},
    game::{
        recording::{
            overlay::{collect_viewports, compute_gm8_bbox_i32, resolve_player_mask_sprite, HitboxCategory, ObjectClassifier},
            record_settings::{GameKeySlot, RecordSettings},
            tas_assist::{has_death_or_gameover_object, inspect_player_basic, inspect_player_physics},
            KeyState, ProjectConfig,
        },
        replay::{self, Frame},
        savestate::SimSnapshot,
        Game, GameClock, GetAsset, SceneChange,
    },
    input,
    render::RendererState,
};
use imgui::{CollapsingHeader, ImColor32, ProgressBar, StyleColor};
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet},
    hash::{Hash, Hasher},
    rc::Rc,
    time::Instant,
};

// Bitmask encoding for per-frame shortcut actions
pub const MASK_LEFT: u8 = 1 << 0;
pub const MASK_RIGHT: u8 = 1 << 1;
pub const MASK_UP: u8 = 1 << 2;
pub const MASK_DOWN: u8 = 1 << 3;
pub const MASK_JUMP: u8 = 1 << 4;
pub const MASK_SHOOT: u8 = 1 << 5;
pub const MASK_JUMP_TAP: u8 = 1 << 6;
pub const MASK_SHOOT_TAP: u8 = 1 << 7;

#[derive(Clone, Copy, Debug)]
pub struct ShortcutVks {
    pub left: u8,
    pub right: u8,
    pub up: u8,
    pub down: u8,
    pub jump: u8,
    pub shoot: u8,
}

impl ShortcutVks {
    pub fn resolve() -> Self {
        Self {
            left: input::ramen2vk(GameKeySlot::Left.target_ramen_key()),
            right: input::ramen2vk(GameKeySlot::Right.target_ramen_key()),
            up: input::ramen2vk(GameKeySlot::Up.target_ramen_key()),
            down: input::ramen2vk(GameKeySlot::Down.target_ramen_key()),
            jump: input::ramen2vk(GameKeySlot::Jump.target_ramen_key()),
            shoot: input::ramen2vk(GameKeySlot::Shoot.target_ramen_key()),
        }
    }

    fn slot_pairs(&self) -> [(u8, u8, Option<u8>); 6] {
        let mut pairs = [
            (MASK_LEFT, self.left, None),
            (MASK_RIGHT, self.right, None),
            (MASK_UP, self.up, None),
            (MASK_DOWN, self.down, None),
            (MASK_JUMP, self.jump, Some(MASK_JUMP_TAP)),
            (MASK_SHOOT, self.shoot, Some(MASK_SHOOT_TAP)),
        ];
        pairs.sort_by_key(|&(_, vk, _)| vk);
        pairs
    }
}

pub fn read_held_mask_from_game(game: &Game, vks: &ShortcutVks) -> u8 {
    let mut held = 0u8;
    for (hold_bit, vk, _) in vks.slot_pairs() {
        if game.input.keyboard_check_direct(vk) {
            held |= hold_bit;
        }
    }
    held
}

/// Converts `(prev_held, step_mask)` into an exact `replay::Frame` and updated `next_held` bitmask.
/// Kept 100% synchronized with `apply_mask_to_keyboard_state`.
pub fn build_frame_from_mask(prev_held: u8, step_mask: u8, vks: &ShortcutVks, mouse_pos: (i32, i32)) -> (Frame, u8) {
    let mut inputs = Vec::with_capacity(8);
    let mut next_held = 0u8;

    for (hold_bit, vk, tap_bit_opt) in vks.slot_pairs() {
        let was_held = (prev_held & hold_bit) != 0;
        let want_tap = tap_bit_opt.is_some_and(|tb| (step_mask & tb) != 0);
        let want_hold = !want_tap && (step_mask & hold_bit) != 0;

        if want_tap {
            if was_held {
                inputs.push(replay::Input::KeyRelease(vk));
                inputs.push(replay::Input::KeyPress(vk));
                inputs.push(replay::Input::KeyRelease(vk));
            } else {
                inputs.push(replay::Input::KeyPress(vk));
                inputs.push(replay::Input::KeyRelease(vk));
            }
        } else if want_hold {
            if !was_held {
                inputs.push(replay::Input::KeyPress(vk));
            }
            next_held |= hold_bit;
        } else if was_held {
            inputs.push(replay::Input::KeyRelease(vk));
        }
    }

    let frame = Frame {
        mouse_x: mouse_pos.0,
        mouse_y: mouse_pos.1,
        inputs,
        events: Vec::new(),
        new_seed: None,
        new_time: None,
    };
    (frame, next_held)
}

/// Applies `step_mask` onto `keyboard_state` + `armed_special` for live playback in `ControlWindow`,
/// producing identical `Vec<replay::Input>` events to `build_frame_from_mask`.
pub fn apply_mask_to_keyboard_state(keyboard_state: &mut [KeyState; 256], armed_special: &mut [bool; 256], step_mask: u8) {
    let vks = ShortcutVks::resolve();
    for (hold_bit, vk, tap_bit_opt) in vks.slot_pairs() {
        let idx = usize::from(vk);
        let was_held = keyboard_state[idx].starts_with_press();
        let want_tap = tap_bit_opt.is_some_and(|tb| (step_mask & tb) != 0);
        let want_hold = !want_tap && (step_mask & hold_bit) != 0;

        keyboard_state[idx] = if want_tap {
            if was_held {
                KeyState::HeldWillTriple
            } else {
                KeyState::NeutralWillDouble
            }
        } else if want_hold {
            if was_held {
                KeyState::Held
            } else {
                KeyState::NeutralWillPress
            }
        } else if was_held {
            KeyState::HeldWillRelease
        } else {
            KeyState::Neutral
        };
        armed_special[idx] = want_tap;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EdgeDir {
    Right,
    Left,
    Top,
    Bottom,
}

impl EdgeDir {
    pub const ALL: [Self; 4] = [Self::Right, Self::Left, Self::Top, Self::Bottom];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Right => tr(lang, "Right Room Edge", "Правый край комнаты"),
            Self::Left => tr(lang, "Left Room Edge", "Левый край комнаты"),
            Self::Top => tr(lang, "Top Room Edge", "Верхний край комнаты"),
            Self::Bottom => tr(lang, "Bottom Room Edge", "Нижний край комнаты"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutGoalMode {
    Auto,
    SpecificObject(i32),
    RoomEdge(EdgeDir),
}

#[derive(Clone, Debug)]
pub struct ShortcutFinderConfig {
    pub goal_mode: ShortcutGoalMode,
    pub max_frames: usize,
    pub max_nodes: usize,
    pub allow_shoot: bool,
    pub allow_wait: bool,
    pub min_clearance_px: f64,
    pub strict_clearance: bool,
    pub playback_speed: usize,
    pub show_trajectory: bool,
    pub show_analysis_hints: bool,
}

impl Default for ShortcutFinderConfig {
    fn default() -> Self {
        Self {
            goal_mode: ShortcutGoalMode::Auto,
            max_frames: 480,
            max_nodes: 1600,
            allow_shoot: true,
            allow_wait: true,
            min_clearance_px: 1.5,
            strict_clearance: false,
            playback_speed: 4,
            show_trajectory: true,
            show_analysis_hints: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DetectedObjectTarget {
    pub object_index: i32,
    pub name: String,
    pub bbox: [i32; 4],
    pub center: (f32, f32),
}

#[derive(Clone, Debug)]
pub struct RoomAnalysis {
    pub room_id: i32,
    pub room_name: String,
    pub room_w: i32,
    pub room_h: i32,
    pub player_start: Option<(f64, f64)>,
    pub warps_and_exits: Vec<DetectedObjectTarget>,
    pub mechanics: Vec<DetectedObjectTarget>,
    pub all_non_hazard_objects: Vec<(i32, String)>,
    pub static_solids: Vec<[i32; 4]>,
    pub static_hazards: Vec<[i32; 4]>,
    pub moving_hazard_count: usize,
    pub moving_solid_count: usize,
    pub baseline_moving_ids: HashSet<i32>,
    pub open_edges: Vec<EdgeDir>,
}

const CELL_PX: i32 = 16;

#[derive(Clone, Debug)]
struct GuidanceField {
    cols: usize,
    rows: usize,
    goal_dist: Vec<f32>,
    mech_dist: Vec<f32>,
}

impl GuidanceField {
    fn cell_coords(&self, x: f64, y: f64) -> (usize, usize) {
        let cx = ((x as i32) / CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
        let cy = ((y as i32) / CELL_PX).clamp(0, self.rows.saturating_sub(1) as i32) as usize;
        (cx, cy)
    }

    fn heuristic_px(&self, x: f64, y: f64, fallback_targets: &[(f32, f32)], bias_mech: bool) -> f32 {
        let (cx, cy) = self.cell_coords(x, y);
        let idx = cy * self.cols + cx;
        let g = self.goal_dist.get(idx).copied().unwrap_or(f32::INFINITY);
        let m = self.mech_dist.get(idx).copied().unwrap_or(f32::INFINITY);

        if bias_mech && !g.is_finite() && m.is_finite() {
            return m + 160.0;
        }
        if g.is_finite() {
            if bias_mech && m.is_finite() && m + 96.0 < g {
                return (g * 0.72) + (m * 0.28);
            }
            return g;
        }
        if m.is_finite() {
            return m + 200.0;
        }
        if !fallback_targets.is_empty() {
            let fx = x as f32;
            let fy = y as f32;
            return fallback_targets
                .iter()
                .map(|&(tx, ty)| (tx - fx).hypot(ty - fy))
                .fold(f32::INFINITY, f32::min);
        }
        0.0
    }
}

#[derive(Clone, Debug)]
pub struct ShortcutTrajPoint {
    pub room_id: i32,
    pub x: f32,
    pub y: f32,
    pub is_jump: bool,
    pub is_shoot: bool,
    pub is_mechanic: bool,
}

#[derive(Clone, Debug)]
pub struct ShortcutSolution {
    pub anchor_frame: usize,
    pub anchor_room: i32,
    pub input_steps: Vec<u8>,
    pub trajectory: Vec<ShortcutTrajPoint>,
    pub total_frames: usize,
    pub room_speed: u32,
    pub min_hazard_px: Option<f64>,
    pub mechanics_triggered: usize,
    pub goal_label: String,
    pub reach_room: i32,
    pub attempt_number: usize,
    pub path_hash: u64,
}

#[derive(Clone, Debug)]
pub enum ShortcutUiAction {
    None,
    UsePath { steps: Vec<u8>, start_room: i32 },
}

pub enum ShortcutStatus {
    Idle,
    Scanning,
    Found(ShortcutSolution),
    NotFound {
        reason: String,
        explored_nodes: usize,
        attempt_number: usize,
        best_trail: Vec<ShortcutTrajPoint>,
    },
    Cancelled,
}

struct SearchNodeRecord {
    parent: Option<usize>,
    action_frames: Vec<u8>,
    g_frames: usize,
    min_hazard_px: Option<f64>,
    end_x: f64,
    end_y: f64,
    end_room: i32,
    held_mask: u8,
    mech_transitions: usize,
    last_mech_sig: u64,
}

#[derive(Clone, Copy)]
struct OpenEntry {
    node_idx: usize,
    score_neg: i64,
}

impl PartialEq for OpenEntry {
    fn eq(&self, other: &Self) -> bool {
        self.score_neg == other.score_neg && self.node_idx == other.node_idx
    }
}
impl Eq for OpenEntry {}
impl PartialOrd for OpenEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OpenEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score_neg
            .cmp(&other.score_neg)
            .then_with(|| other.node_idx.cmp(&self.node_idx))
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct StateVisitKey {
    room_id: i32,
    cx: i32,
    cy: i32,
    vx_sign: i8,
    vy_bucket: i8,
    grounded: u8,
    djump: u8,
    mech_sig: u64,
    time_bucket: u16,
}

struct CompleteCandidate {
    node_idx: usize,
    extra_frames: Vec<u8>,
    total_frames: usize,
    min_hazard_px: Option<f64>,
    goal_label: String,
    reach_room: i32,
    path_hash: u64,
}

struct ActiveShortcutSearch {
    base_snapshot: Rc<SimSnapshot>,
    anchor_frame: usize,
    anchor_room: i32,
    room_speed: u32,
    initial_mouse_pos: (i32, i32),
    vks: ShortcutVks,
    config: ShortcutFinderConfig,
    analysis: RoomAnalysis,
    guidance: GuidanceField,
    fallback_targets: Vec<(f32, f32)>,
    nodes: Vec<SearchNodeRecord>,
    open_heap: BinaryHeap<OpenEntry>,
    open_snapshots: HashMap<usize, Rc<SimSnapshot>>,
    visited: HashMap<StateVisitKey, usize>,
    best_candidate: Option<CompleteCandidate>,
    best_frontier_node: usize,
    best_frontier_heur: f32,
    live_trail: Vec<ShortcutTrajPoint>,
    explored_nodes: usize,
    polish_remaining: Option<usize>,
    attempt_number: usize,
    heuristic_weight: f32,
    avoid_corridor_cells: HashSet<(i32, i32)>,
    prev_solution_hashes: HashSet<u64>,
    started_at: Instant,
}

pub struct ShortcutFinderState {
    pub config: ShortcutFinderConfig,
    pub last_analysis: Option<RoomAnalysis>,
    pub status: ShortcutStatus,
    pub attempt_counter: usize,
    pub avoid_corridor_cells: HashSet<(i32, i32)>,
    pub prev_solution_hashes: HashSet<u64>,
    active_search: Option<ActiveShortcutSearch>,
}

impl ShortcutFinderState {
    pub fn new() -> Self {
        Self {
            config: ShortcutFinderConfig::default(),
            last_analysis: None,
            status: ShortcutStatus::Idle,
            attempt_counter: 0,
            avoid_corridor_cells: HashSet::new(),
            prev_solution_hashes: HashSet::new(),
            active_search: None,
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.active_search.is_some()
    }

    pub fn cancel_scan(&mut self) {
        if self.active_search.is_some() {
            self.active_search = None;
            self.status = ShortcutStatus::Cancelled;
        }
    }

    pub fn clear_all(&mut self) {
        self.active_search = None;
        self.status = ShortcutStatus::Idle;
        self.attempt_counter = 0;
        self.avoid_corridor_cells.clear();
        self.prev_solution_hashes.clear();
    }

    pub fn current_solution(&self) -> Option<&ShortcutSolution> {
        match &self.status {
            ShortcutStatus::Found(sol) => Some(sol),
            _ => None,
        }
    }

    pub fn live_trail(&self) -> &[ShortcutTrajPoint] {
        if let Some(search) = &self.active_search {
            &search.live_trail
        } else if let ShortcutStatus::NotFound { best_trail, .. } = &self.status {
            best_trail
        } else {
            &[]
        }
    }

    pub fn refresh_analysis(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
    ) {
        self.last_analysis = Some(RoomAnalysis::analyze(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_scan(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        config: &ProjectConfig,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        rescan: bool,
        lang: Language,
    ) {
        if rescan {
            if let ShortcutStatus::Found(prev) = &self.status {
                self.prev_solution_hashes.insert(prev.path_hash);
                for pt in &prev.trajectory {
                    if pt.room_id == prev.anchor_room {
                        self.avoid_corridor_cells
                            .insert(((pt.x as i32) / CELL_PX, (pt.y as i32) / CELL_PX));
                    }
                }
                if self.avoid_corridor_cells.len() > 240 {
                    // Keep corridor penalties bounded across many re-scans
                    self.avoid_corridor_cells.clear();
                    for pt in prev.trajectory.iter().step_by(2) {
                        if pt.room_id == prev.anchor_room {
                            self.avoid_corridor_cells
                                .insert(((pt.x as i32) / CELL_PX, (pt.y as i32) / CELL_PX));
                        }
                    }
                }
            }
            self.attempt_counter += 1;
        } else {
            self.attempt_counter = 1;
            self.avoid_corridor_cells.clear();
            self.prev_solution_hashes.clear();
        }

        let attempt = self.attempt_counter.max(1);
        let analysis = RoomAnalysis::analyze(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
        );
        self.last_analysis = Some(analysis.clone());

        if analysis.player_start.is_none() {
            self.active_search = None;
            self.status = ShortcutStatus::NotFound {
                reason: tr(
                    lang,
                    "Player instance not found in current room.",
                    "Объект игрока не найден в текущей комнате.",
                )
                .to_owned(),
                explored_nodes: 0,
                attempt_number: attempt,
                best_trail: Vec::new(),
            };
            return;
        }

        let base_snapshot = Rc::new(SimSnapshot::capture(game, game_renderer_state.clone()));
        let vks = ShortcutVks::resolve();
        let initial_held = read_held_mask_from_game(game, &vks);
        let initial_mouse_pos = (game.input.mouse_x(), game.input.mouse_y());

        let mut scan_cfg = self.config.clone();
        if rescan {
            let mult = 1.0 + ((attempt.saturating_sub(1).min(4)) as f32) * 0.30;
            scan_cfg.max_nodes = ((scan_cfg.max_nodes as f32) * mult).round().clamp(300.0, 5000.0) as usize;
        }

        let (guidance, fallback_targets) = build_guidance_field(&analysis, scan_cfg.goal_mode);
        let (px, py) = analysis.player_start.unwrap();
        let initial_heur = guidance.heuristic_px(px, py, &fallback_targets, !analysis.mechanics.is_empty());
        let mech_sig = compute_mechanic_sig(game, classifier, &analysis);

        let root = SearchNodeRecord {
            parent: None,
            action_frames: Vec::new(),
            g_frames: 0,
            min_hazard_px: None,
            end_x: px,
            end_y: py,
            end_room: game.room.id,
            held_mask: initial_held,
            mech_transitions: 0,
            last_mech_sig: mech_sig,
        };

        let mut open_heap = BinaryHeap::new();
        open_heap.push(OpenEntry {
            node_idx: 0,
            score_neg: -(initial_heur as i64 * 100),
        });
        let mut open_snapshots = HashMap::new();
        open_snapshots.insert(0, Rc::clone(&base_snapshot));

        const WEIGHTS: [f32; 5] = [1.55, 1.10, 2.05, 0.85, 1.35];
        let weight = WEIGHTS[(attempt - 1) % WEIGHTS.len()];

        self.active_search = Some(ActiveShortcutSearch {
            base_snapshot,
            anchor_frame: config.current_frame,
            anchor_room: game.room.id,
            room_speed: game.room.speed.max(1),
            initial_mouse_pos,
            vks,
            config: scan_cfg,
            analysis,
            guidance,
            fallback_targets,
            nodes: vec![root],
            open_heap,
            open_snapshots,
            visited: HashMap::new(),
            best_candidate: None,
            best_frontier_node: 0,
            best_frontier_heur: initial_heur,
            live_trail: Vec::new(),
            explored_nodes: 0,
            polish_remaining: None,
            attempt_number: attempt,
            heuristic_weight: weight,
            avoid_corridor_cells: self.avoid_corridor_cells.clone(),
            prev_solution_hashes: self.prev_solution_hashes.clone(),
            started_at: Instant::now(),
        });
        self.status = ShortcutStatus::Scanning;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tick_search(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        budget_us: u64,
        lang: Language,
    ) {
        let Some(search) = self.active_search.as_mut() else {
            return;
        };

        let prev_vfs = game.virtual_fs;
        let prev_spec = game.speculative_sim;
        let prev_suppress = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.virtual_fs = true;
        game.speculative_sim = true;
        game.renderer.set_state(game_renderer_state);

        let slice_start = Instant::now();
        let mut finished = false;

        loop {
            if slice_start.elapsed().as_micros() >= u128::from(budget_us) {
                break;
            }
            if search.explored_nodes >= search.config.max_nodes {
                finished = true;
                break;
            }
            if let Some(rem) = search.polish_remaining {
                if rem == 0 {
                    finished = true;
                    break;
                }
            }
            let Some(entry) = search.open_heap.pop() else {
                finished = true;
                break;
            };
            let Some(node_snap) = search.open_snapshots.remove(&entry.node_idx) else {
                continue;
            };

            let node_g = search.nodes[entry.node_idx].g_frames;
            if let Some(best) = &search.best_candidate {
                if node_g + 4 >= best.total_frames && search.prev_solution_hashes.is_empty() {
                    continue;
                }
                if node_g > best.total_frames + 24 {
                    continue;
                }
            }
            if node_g >= search.config.max_frames {
                continue;
            }

            let _ = node_snap.restore(game);
            search.explored_nodes += 1;
            if let Some(rem) = search.polish_remaining.as_mut() {
                *rem = rem.saturating_sub(1);
            }

            classifier.ensure_classified_with(
                game,
                record_settings.player_object_override,
                &record_settings.object_overrides,
                record_settings.revision,
                2,
            );
            let phys = inspect_player_physics(game, classifier, record_settings.player_mask_override);
            let Some(phys) = phys else {
                continue;
            };

            let grounded = phys.solid_clear[3] == 0 && phys.vspeed.abs() <= 0.1;
            let has_djump = phys.djump.map(|d| d > 0.0).unwrap_or(true);
            let near_target = search.guidance.heuristic_px(
                phys.x,
                phys.y,
                &search.fallback_targets,
                !search.analysis.mechanics.is_empty(),
            ) < 110.0;

            let macros = generate_macro_actions(
                grounded,
                has_djump,
                near_target,
                search.config.allow_shoot && !search.analysis.mechanics.is_empty(),
                search.config.allow_wait
                    && (search.analysis.moving_hazard_count > 0 || search.analysis.moving_solid_count > 0),
                search.attempt_number,
                &search.analysis.open_edges,
                phys.hspeed,
            );

            for m_steps in macros {
                if node_g >= search.config.max_frames {
                    break;
                }
                let _ = node_snap.restore(game);

                let mut cur_held = search.nodes[entry.node_idx].held_mask;
                let mut cur_min_haz = search.nodes[entry.node_idx].min_hazard_px;
                let mut cur_mech_count = search.nodes[entry.node_idx].mech_transitions;
                let mut cur_mech_sig = search.nodes[entry.node_idx].last_mech_sig;
                let mut taken_steps = Vec::with_capacity(m_steps.len());
                let mut survived = true;
                let mut reached_goal: Option<(String, i32)> = None;

                for &mask in &m_steps {
                    if node_g + taken_steps.len() >= search.config.max_frames {
                        break;
                    }
                    let (frame, next_held) =
                        build_frame_from_mask(cur_held, mask, &search.vks, search.initial_mouse_pos);
                    let sim_ok = step_sim_frame(game, &frame);
                    cur_held = next_held;
                    taken_steps.push(mask);

                    if !sim_ok {
                        survived = false;
                        break;
                    }

                    classifier.ensure_classified_with(
                        game,
                        record_settings.player_object_override,
                        &record_settings.object_overrides,
                        record_settings.revision,
                        2,
                    );

                    // Instant safe room transition
                    if game.room.id != search.anchor_room {
                        if has_death_or_gameover_object(game) {
                            survived = false;
                            break;
                        }
                        let rname = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(
                            game,
                            game.room.id,
                        );
                        reached_goal = Some((
                            format!("{} {} -> {} ({})", tr(lang, "Room", "Комната"), search.anchor_room, game.room.id, rname),
                            game.room.id,
                        ));
                        break;
                    }

                    let cur_phys = inspect_player_physics(game, classifier, record_settings.player_mask_override);
                    let Some(cp) = cur_phys else {
                        survived = false;
                        break;
                    };
                    if has_death_or_gameover_object(game) {
                        survived = false;
                        break;
                    }
                    if let Some(hd) = cp.nearest_hazard_px {
                        if hd <= 0.0 || (search.config.strict_clearance && hd < search.config.min_clearance_px) {
                            survived = false;
                            break;
                        }
                        cur_min_haz = Some(match cur_min_haz {
                            Some(prev) => prev.min(hd),
                            None => hd,
                        });
                    }

                    // Check mechanic state delta (buttons/switches/triggers/doors changing)
                    let new_msig = compute_mechanic_sig(game, classifier, &search.analysis);
                    if new_msig != cur_mech_sig {
                        cur_mech_sig = new_msig;
                        cur_mech_count += 1;
                    }

                    // Check overlap with detected warp/goal object or target edge
                    if let Some(goal_hit) = check_goal_in_same_room(
                        game,
                        classifier,
                        record_settings.player_mask_override,
                        &search.analysis,
                        search.config.goal_mode,
                        lang,
                    ) {
                        // Many GM8 doors/warps trigger room change when holding Up for 1 frame while overlapping
                        let warp_snap = SimSnapshot::capture(game, game_renderer_state.clone());
                        let (up_frame, _) = build_frame_from_mask(cur_held, MASK_UP, &search.vks, search.initial_mouse_pos);
                        let up_ok = step_sim_frame(game, &up_frame);
                        if up_ok && game.room.id != search.anchor_room && !has_death_or_gameover_object(game) {
                            taken_steps.push(MASK_UP);
                            let rname = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(
                                game,
                                game.room.id,
                            );
                            reached_goal = Some((
                                format!("{} ({} -> {})", goal_hit, search.anchor_room, game.room.id),
                                game.room.id,
                            ));
                            let _ = rname;
                        } else {
                            let _ = warp_snap.restore(game);
                            reached_goal = Some((goal_hit, game.room.id));
                        }
                        break;
                    }
                }

                if !survived || taken_steps.is_empty() {
                    continue;
                }

                if let Some((goal_label, reach_room)) = reached_goal {
                    let cand_total = node_g + taken_steps.len();
                    let full_seq = reconstruct_steps(&search.nodes, entry.node_idx, &taken_steps);
                    let phash = hash_steps(&full_seq);
                    let should_replace = match &search.best_candidate {
                        None => true,
                        Some(best) => {
                            let cand_novel = !search.prev_solution_hashes.contains(&phash);
                            let best_novel = !search.prev_solution_hashes.contains(&best.path_hash);
                            if cand_novel != best_novel {
                                cand_novel
                            } else if cand_total != best.total_frames {
                                cand_total < best.total_frames
                            } else {
                                cur_min_haz.unwrap_or(0.0) > best.min_hazard_px.unwrap_or(0.0)
                            }
                        },
                    };
                    if should_replace {
                        search.best_candidate = Some(CompleteCandidate {
                            node_idx: entry.node_idx,
                            extra_frames: taken_steps,
                            total_frames: cand_total,
                            min_hazard_px: cur_min_haz,
                            goal_label,
                            reach_room,
                            path_hash: phash,
                        });
                        if search.polish_remaining.is_none() {
                            search.polish_remaining = Some(if search.prev_solution_hashes.is_empty() { 140 } else { 240 });
                        }
                    }
                    continue;
                }

                let Some(end_p) = inspect_player_physics(game, classifier, record_settings.player_mask_override) else {
                    continue;
                };
                let new_g = node_g + taken_steps.len();
                let new_heur = search.guidance.heuristic_px(
                    end_p.x,
                    end_p.y,
                    &search.fallback_targets,
                    !search.analysis.mechanics.is_empty(),
                );

                let moving_time_bucket = if search.analysis.moving_hazard_count > 0 || search.analysis.moving_solid_count > 0
                {
                    (new_g / 8) as u16
                } else {
                    0
                };
                let visit_key = StateVisitKey {
                    room_id: game.room.id,
                    cx: (end_p.x as i32) / CELL_PX,
                    cy: (end_p.y as i32) / CELL_PX,
                    vx_sign: if end_p.hspeed > 0.25 {
                        1
                    } else if end_p.hspeed < -0.25 {
                        -1
                    } else {
                        0
                    },
                    vy_bucket: if end_p.vspeed < -3.0 {
                        -2
                    } else if end_p.vspeed < -0.15 {
                        -1
                    } else if end_p.vspeed <= 0.15 {
                        0
                    } else if end_p.vspeed <= 3.5 {
                        1
                    } else {
                        2
                    },
                    grounded: u8::from(end_p.solid_clear[3] == 0 && end_p.vspeed.abs() <= 0.1),
                    djump: u8::from(end_p.djump.map(|d| d > 0.0).unwrap_or(false)),
                    mech_sig: cur_mech_sig,
                    time_bucket: moving_time_bucket,
                };

                if let Some(&prev_g) = search.visited.get(&visit_key) {
                    if prev_g <= new_g {
                        continue;
                    }
                }
                search.visited.insert(visit_key, new_g);

                let corridor_pen = corridor_cell_penalty(&search.avoid_corridor_cells, end_p.x, end_p.y);
                let clearance_bonus = cur_min_haz.unwrap_or(6.0).min(12.0) * 0.65;
                let mech_bonus = (cur_mech_count.min(4) as f32) * 14.0;
                let f_score = (new_g as f32) + search.heuristic_weight * (new_heur / 3.0) + corridor_pen
                    - clearance_bonus as f32
                    - mech_bonus;

                let child_idx = search.nodes.len();
                search.nodes.push(SearchNodeRecord {
                    parent: Some(entry.node_idx),
                    action_frames: taken_steps,
                    g_frames: new_g,
                    min_hazard_px: cur_min_haz,
                    end_x: end_p.x,
                    end_y: end_p.y,
                    end_room: game.room.id,
                    held_mask: cur_held,
                    mech_transitions: cur_mech_count,
                    last_mech_sig: cur_mech_sig,
                });

                let child_snap = Rc::new(SimSnapshot::capture(game, game_renderer_state.clone()));
                search.open_snapshots.insert(child_idx, child_snap);
                search.open_heap.push(OpenEntry {
                    node_idx: child_idx,
                    score_neg: -(f_score * 100.0) as i64,
                });

                if new_heur + 2.0 < search.best_frontier_heur {
                    search.best_frontier_heur = new_heur;
                    search.best_frontier_node = child_idx;
                    search.live_trail = build_node_trail(&search.nodes, child_idx);
                }
            }

            if search.open_snapshots.len() > 700 {
                prune_open_snapshots(search, 550);
            }
        }

        if !finished {
            let _ = search.base_snapshot.restore(game);
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_suppress);
            game.audio.set_suppress_output(prev_sup_audio);
            game.renderer.set_state(ui_renderer_state);
            return;
        }

        // Finalize completed scan (while VFS/suppress guards are still active)
        let search = self.active_search.take().unwrap();
        let final_status = if let Some(cand) = search.best_candidate {
            let steps = reconstruct_steps(&search.nodes, cand.node_idx, &cand.extra_frames);
            match verify_and_trace_solution(
                game,
                &search.base_snapshot,
                &search.vks,
                search.initial_mouse_pos,
                &steps,
                search.anchor_frame,
                search.anchor_room,
                search.room_speed,
                &cand.goal_label,
                cand.reach_room,
                cand.path_hash,
                search.attempt_number,
                &search.analysis,
                classifier,
                record_settings,
                game_renderer_state,
            ) {
                Some(sol) => ShortcutStatus::Found(sol),
                None => ShortcutStatus::NotFound {
                    reason: tr(
                        lang,
                        "Candidate path failed verification; try Re-scan.",
                        "Найденный путь не прошёл проверку детерминизма; нажмите Пересканировать.",
                    )
                    .to_owned(),
                    explored_nodes: search.explored_nodes,
                    attempt_number: search.attempt_number,
                    best_trail: search.live_trail,
                },
            }
        } else {
            let _ = search.base_snapshot.restore(game);
            ShortcutStatus::NotFound {
                reason: tr(
                    lang,
                    "No safe shortcut to exit found within current frame/node budget. Try increasing Max Frames or clicking Re-scan.",
                    "Безопасный короткий путь к выходу не найден в текущем бюджете. Увеличьте макс. кадров/узлов или нажмите Пересканировать.",
                )
                .to_owned(),
                explored_nodes: search.explored_nodes,
                attempt_number: search.attempt_number,
                best_trail: search.live_trail,
            }
        };

        let _ = search.base_snapshot.restore(game);
        game.virtual_fs = prev_vfs;
        game.speculative_sim = prev_spec;
        game.renderer.set_suppress_draws(prev_suppress);
        game.audio.set_suppress_output(prev_sup_audio);
        game.renderer.set_state(ui_renderer_state);
        self.status = final_status;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_window(
        &mut self,
        frame: &imgui::Ui,
        game: &mut Game,
        game_running: bool,
        err_string: Option<&String>,
        config: &ProjectConfig,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &mut RecordSettings,
        client_settings: &ClientSettings,
        shortcut_playback_progress: Option<(usize, usize)>,
    ) -> ShortcutUiAction {
        if !record_settings.shortcut_finder_open {
            return ShortcutUiAction::None;
        }
        let lang = client_settings.language;
        let mut is_open = record_settings.shortcut_finder_open;
        let mut action = ShortcutUiAction::None;
        let title = format!("{}###FindShortcutWindow", tr(lang, "Find Shortcut", "Поиск шортката"));

        frame
            .window(title)
            .opened(&mut is_open)
            .position([320.0, 120.0], imgui::Condition::FirstUseEver)
            .size([420.0, 460.0], imgui::Condition::FirstUseEver)
            .build(|| {
                if !game_running || err_string.is_some() {
                    frame.text_colored(
                        [1.0, 0.45, 0.45, 1.0],
                        tr(lang, "Game is not running or has crashed.", "Игра не запущена или упала с ошибкой."),
                    );
                    return;
                }

                if self.last_analysis.as_ref().map_or(true, |a| a.room_id != game.room.id)
                    && !self.is_scanning()
                {
                    self.refresh_analysis(game, game_renderer_state, ui_renderer_state, classifier, record_settings);
                }

                // Active Auto-Clear Playback banner
                if let Some((cur, total)) = shortcut_playback_progress {
                    frame.text_colored(
                        [0.35, 1.0, 0.65, 1.0],
                        tr(
                            lang,
                            "Executing shortcut automatically (Press Escape to stop)...",
                            "Авто-прохождение комнаты по шорткату (Esc для остановки)...",
                        ),
                    );
                    let frac = (cur as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                    ProgressBar::new(frac)
                        .size([-1.0, 18.0])
                        .overlay_text(format!("{}/{} {}", cur, total, tr(lang, "frames", "кадров")))
                        .build(frame);
                    frame.separator();
                }

                // 1. Room analysis summary
                if let Some(an) = &self.last_analysis {
                    frame.text_colored(
                        [0.65, 0.88, 1.0, 1.0],
                        &format!("{}: #{} ({})", tr(lang, "Room", "Комната"), an.room_id, an.room_name),
                    );
                    if frame.small_button(format!("{}##sf_reanalyze", tr(lang, "Analyze Room", "Обновить анализ")))
                        && !self.is_scanning()
                    {
                        self.refresh_analysis(game, game_renderer_state, ui_renderer_state, classifier, record_settings);
                    }
                }
                if let Some(an) = &self.last_analysis {
                    frame.text(&format!(
                        "  {} {}  |  {} {}  |  {} {}",
                        tr(lang, "Exits/Warps:", "Выходы/варпы:"),
                        an.warps_and_exits.len(),
                        tr(lang, "Mechanics:", "Механики:"),
                        an.mechanics.len(),
                        tr(lang, "Moving:", "Движущ.:"),
                        an.moving_hazard_count + an.moving_solid_count,
                    ));
                    if !an.open_edges.is_empty() {
                        let edges_str: Vec<&str> = an
                            .open_edges
                            .iter()
                            .map(|e| match e {
                                EdgeDir::Right => "R",
                                EdgeDir::Left => "L",
                                EdgeDir::Top => "T",
                                EdgeDir::Bottom => "B",
                            })
                            .collect();
                        frame.same_line();
                        frame.text_disabled(&format!("[{}: {}]", tr(lang, "Edges", "Края"), edges_str.join(",")));
                    }
                }

                frame.separator();

                // 2. Goal & Search Options
                let current_goal_label = match self.config.goal_mode {
                    ShortcutGoalMode::Auto => tr(
                        lang,
                        "Auto (Next Room / Warp / Portal / Exit)",
                        "Авто (След. комната / Варп / Портал / Выход)",
                    )
                    .to_owned(),
                    ShortcutGoalMode::RoomEdge(e) => e.label(lang).to_owned(),
                    ShortcutGoalMode::SpecificObject(oid) => {
                        let name = self
                            .last_analysis
                            .as_ref()
                            .and_then(|a| a.all_non_hazard_objects.iter().find(|x| x.0 == oid))
                            .map(|x| x.1.as_str())
                            .unwrap_or("Object");
                        format!("{} ({} #{})", tr(lang, "Target", "Цель"), name, oid)
                    },
                };
                if let Some(_cb) = frame.begin_combo(
                    format!("{}##sf_goal", tr(lang, "Goal", "Цель")),
                    &current_goal_label,
                ) {
                    if frame
                        .selectable_config(tr(
                            lang,
                            "Auto (Next Room / Warp / Portal / Exit)",
                            "Авто (След. комната / Варп / Портал / Выход)",
                        ))
                        .selected(self.config.goal_mode == ShortcutGoalMode::Auto)
                        .build()
                    {
                        self.config.goal_mode = ShortcutGoalMode::Auto;
                    }
                    for edge in EdgeDir::ALL {
                        if frame
                            .selectable_config(edge.label(lang))
                            .selected(self.config.goal_mode == ShortcutGoalMode::RoomEdge(edge))
                            .build()
                        {
                            self.config.goal_mode = ShortcutGoalMode::RoomEdge(edge);
                        }
                    }
                    if let Some(an) = &self.last_analysis {
                        if !an.warps_and_exits.is_empty() {
                            frame.separator();
                            for w in &an.warps_and_exits {
                                let lbl = format!("[Warp] {} (#{})", w.name, w.object_index);
                                if frame
                                    .selectable_config(&lbl)
                                    .selected(self.config.goal_mode == ShortcutGoalMode::SpecificObject(w.object_index))
                                    .build()
                                {
                                    self.config.goal_mode = ShortcutGoalMode::SpecificObject(w.object_index);
                                }
                            }
                        }
                        if !an.all_non_hazard_objects.is_empty() {
                            frame.separator();
                            for (oid, name) in &an.all_non_hazard_objects {
                                let lbl = format!("{} (#{})", name, oid);
                                if frame
                                    .selectable_config(&lbl)
                                    .selected(self.config.goal_mode == ShortcutGoalMode::SpecificObject(*oid))
                                    .build()
                                {
                                    self.config.goal_mode = ShortcutGoalMode::SpecificObject(*oid);
                                }
                            }
                        }
                    }
                }

                if CollapsingHeader::new(format!("{}###sf_opts_hdr", tr(lang, "Search Options", "Параметры поиска")))
                    .default_open(false)
                    .build(frame)
                {
                    let mut max_f = self.config.max_frames as i32;
                    if frame
                        .slider_config(format!("{}##sf_mf", tr(lang, "Max Frames", "Макс. кадров")), 60, 1200)
                        .display_format("%d f")
                        .build(&mut max_f)
                    {
                        self.config.max_frames = max_f as usize;
                    }
                    let mut max_n = self.config.max_nodes as i32;
                    if frame
                        .slider_config(format!("{}##sf_mn", tr(lang, "Search Budget", "Бюджет узлов")), 300, 5000)
                        .display_format("%d nodes")
                        .build(&mut max_n)
                    {
                        self.config.max_nodes = max_n as usize;
                    }
                    let mut clr = self.config.min_clearance_px as f32;
                    if frame
                        .slider_config(
                            format!("{}##sf_clr", tr(lang, "Safety Margin", "Запас до шипов")),
                            0.0,
                            8.0,
                        )
                        .display_format("%.1f px")
                        .build(&mut clr)
                    {
                        self.config.min_clearance_px = f64::from(clr);
                    }
                    let mut speed = self.config.playback_speed as i32;
                    if frame
                        .slider_config(
                            format!("{}##sf_spd", tr(lang, "Playback Speed", "Скорость авто-прохода")),
                            1,
                            8,
                        )
                        .display_format("%d f/tick")
                        .build(&mut speed)
                    {
                        self.config.playback_speed = speed as usize;
                    }
                    frame.checkbox(
                        format!(
                            "{}##sf_shoot",
                            tr(lang, "Allow Shoot (Z) for triggers/buttons", "Стрельба (Z) по кнопкам/триггерам")
                        ),
                        &mut self.config.allow_shoot,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_wait",
                            tr(lang, "Allow Wait timing for moving spikes", "Ожидание для движущихся шипов")
                        ),
                        &mut self.config.allow_wait,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_strict",
                            tr(lang, "Reject tight paths below safety margin", "Отбрасывать пути ближе запаса")
                        ),
                        &mut self.config.strict_clearance,
                    );
                    frame.checkbox(
                        format!("{}##sf_draw", tr(lang, "Draw Trajectory Preview", "Рисовать траекторию")),
                        &mut self.config.show_trajectory,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_hints",
                            tr(lang, "Highlight Detected Goals & Mechanics", "Подсветить цели и механики")
                        ),
                        &mut self.config.show_analysis_hints,
                    );
                }

                frame.separator();

                // 3. Action Area depending on state
                if let Some(search) = &self.active_search {
                    let frac = (search.explored_nodes as f32 / search.config.max_nodes.max(1) as f32).clamp(0.0, 1.0);
                    frame.text_colored(
                        [1.0, 0.85, 0.30, 1.0],
                        &format!(
                            "{} (#{} · {:.1}s)...",
                            tr(lang, "Scanning room for shortcuts", "Поиск короткого пути по комнате"),
                            search.attempt_number,
                            search.started_at.elapsed().as_secs_f32()
                        ),
                    );
                    ProgressBar::new(frac)
                        .size([-1.0, 20.0])
                        .overlay_text(format!(
                            "{}/{} {} | {:.0}px",
                            search.explored_nodes,
                            search.config.max_nodes,
                            tr(lang, "nodes", "узл."),
                            search.best_frontier_heur
                        ))
                        .build(frame);
                    if let Some(best) = &search.best_candidate {
                        frame.text_colored(
                            [0.45, 1.0, 0.65, 1.0],
                            &format!(
                                "{}: {}f ({})",
                                tr(lang, "Found candidate; optimizing", "Найден путь; оптимизация"),
                                best.total_frames,
                                best.goal_label
                            ),
                        );
                    }
                    let stop_col = frame.push_style_color(StyleColor::Button, [0.65, 0.22, 0.22, 1.0]);
                    if frame.button_with_size(
                        format!("{}##sf_stop", tr(lang, "Stop Scan", "Остановить")),
                        [-1.0, 26.0],
                    ) {
                        self.cancel_scan();
                    }
                    stop_col.end();
                    return;
                }

                let mut trigger_scan: Option<bool> = None;
                let mut clear_status = false;

                match &self.status {
                    ShortcutStatus::Idle | ShortcutStatus::Cancelled => {
                        if matches!(self.status, ShortcutStatus::Cancelled) {
                            frame.text_disabled(tr(lang, "Scan cancelled.", "Поиск отменён."));
                        }
                        let btn_col = frame.push_style_color(StyleColor::Button, [0.18, 0.52, 0.36, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_start", tr(lang, "Find Shortcut", "Найти шорткат")),
                            [-1.0, 32.0],
                        ) {
                            trigger_scan = Some(false);
                        }
                        btn_col.end();
                    },
                    ShortcutStatus::Scanning => {},
                    ShortcutStatus::Found(sol) => {
                        frame.text_colored(
                            [0.35, 1.0, 0.62, 1.0],
                            &format!(
                                "{} (#{})",
                                tr(lang, "Shortcut Found — Choose Action", "Путь найден — выберите действие"),
                                sol.attempt_number
                            ),
                        );
                        frame.text(&format!("{}: {}", tr(lang, "Target", "Цель"), sol.goal_label));
                        let secs = sol.total_frames as f64 / f64::from(sol.room_speed.max(1));
                        frame.text(&format!(
                            "{}: {} f ({:.2}s)",
                            tr(lang, "Length", "Длина"),
                            sol.total_frames,
                            secs
                        ));
                        let haz_col = match sol.min_hazard_px {
                            Some(px) if px >= 3.0 => [0.40, 1.0, 0.55, 1.0],
                            Some(px) if px > 0.0 => [1.0, 0.82, 0.30, 1.0],
                            Some(_) => [1.0, 0.35, 0.35, 1.0],
                            None => [0.75, 0.85, 0.95, 1.0],
                        };
                        let haz_txt = sol
                            .min_hazard_px
                            .map(|d| format!("{:.1} px", d))
                            .unwrap_or_else(|| tr(lang, "no hazards nearby", "шипов рядом нет").to_owned());
                        frame.text_colored(
                            haz_col,
                            &format!("{}: {}", tr(lang, "Min Hitbox Clearance", "Мин. запас до шипов"), haz_txt),
                        );
                        if sol.mechanics_triggered > 0 {
                            frame.text_colored(
                                [0.85, 0.65, 1.0, 1.0],
                                &format!(
                                    "{}: {}",
                                    tr(lang, "Mechanics / triggers activated", "Активировано механик/триггеров"),
                                    sol.mechanics_triggered
                                ),
                            );
                        }

                        let state_matches =
                            config.current_frame == sol.anchor_frame && game.room.id == sol.anchor_room;
                        if !state_matches {
                            frame.text_colored(
                                [1.0, 0.45, 0.35, 1.0],
                                tr(
                                    lang,
                                    "Current frame/room changed since scan! Re-scan before using path.",
                                    "Кадр или комната изменились после сканирования! Нажмите Пересканировать.",
                                ),
                            );
                        }

                        frame.spacing();

                        // Choice 1: Use Path (Auto-Clear)
                        let use_col = frame.push_style_color(
                            StyleColor::Button,
                            if state_matches {
                                [0.16, 0.58, 0.32, 1.0]
                            } else {
                                [0.30, 0.30, 0.30, 1.0]
                            },
                        );
                        if frame.button_with_size(
                            format!(
                                "{}##sf_use",
                                tr(lang, "Use Path (Auto-Clear Room)", "Использовать путь (Пройти руму)")
                            ),
                            [-1.0, 30.0],
                        ) && state_matches
                            && shortcut_playback_progress.is_none()
                        {
                            action = ShortcutUiAction::UsePath {
                                steps: sol.input_steps.clone(),
                                start_room: sol.anchor_room,
                            };
                        }
                        use_col.end();

                        // Choice 2: Re-scan (diversified scan for another variation)
                        let rescan_col = frame.push_style_color(StyleColor::Button, [0.22, 0.44, 0.72, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_rescan", tr(lang, "Re-scan (Find Another)", "Пересканировать путь")),
                            [-1.0, 26.0],
                        ) {
                            trigger_scan = Some(true);
                        }
                        rescan_col.end();

                        // Choice 3: Cancel / Dismiss
                        let cancel_col = frame.push_style_color(StyleColor::Button, [0.55, 0.22, 0.22, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_cancel_found", tr(lang, "Cancel", "Отмена")),
                            [-1.0, 24.0],
                        ) {
                            clear_status = true;
                        }
                        cancel_col.end();
                    },
                    ShortcutStatus::NotFound {
                        reason,
                        explored_nodes,
                        attempt_number,
                        ..
                    } => {
                        frame.text_colored(
                            [1.0, 0.55, 0.35, 1.0],
                            &format!(
                                "{} (#{}, {} {})",
                                tr(lang, "No Shortcut Found", "Шорткат не найден"),
                                attempt_number,
                                explored_nodes,
                                tr(lang, "nodes", "узлов")
                            ),
                        );
                        frame.text_wrapped(reason);
                        frame.spacing();
                        let rescan_col = frame.push_style_color(StyleColor::Button, [0.22, 0.44, 0.72, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_retry", tr(lang, "Re-scan Deeper", "Пересканировать глубже")),
                            [-1.0, 28.0],
                        ) {
                            trigger_scan = Some(true);
                        }
                        rescan_col.end();
                        if frame.button_with_size(
                            format!("{}##sf_clear_nf", tr(lang, "Cancel", "Отмена")),
                            [-1.0, 24.0],
                        ) {
                            clear_status = true;
                        }
                    },
                }

                if let Some(rescan) = trigger_scan {
                    self.start_scan(
                        game,
                        game_renderer_state,
                        ui_renderer_state,
                        config,
                        classifier,
                        record_settings,
                        rescan,
                        lang,
                    );
                } else if clear_status {
                    self.clear_all();
                }
            });

        if record_settings.shortcut_finder_open != is_open {
            record_settings.shortcut_finder_open = is_open;
            record_settings.save();
        }
        action
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_shortcut_overlay(
    frame: &imgui::Ui,
    game: &Game,
    game_origin: [f32; 2],
    display_size: [f32; 2],
    record_settings: &RecordSettings,
    state: &ShortcutFinderState,
    playback_progress: Option<(usize, usize)>,
    lang: Language,
) {
    let show_hints = record_settings.shortcut_finder_open && state.config.show_analysis_hints;
    let solution = state.current_solution().filter(|_| state.config.show_trajectory);
    let live_trail = if state.config.show_trajectory && solution.is_none() {
        state.live_trail()
    } else {
        &[]
    };

    if !show_hints && solution.is_none() && live_trail.is_empty() {
        return;
    }

    let fb_w = game.unscaled_width.max(1) as f32;
    let fb_h = game.unscaled_height.max(1) as f32;
    let scale_x = display_size[0] / fb_w;
    let scale_y = display_size[1] / fb_h;
    let game_max = [game_origin[0] + display_size[0], game_origin[1] + display_size[1]];
    let viewports = collect_viewports(game);
    let draw_list = frame.get_window_draw_list();
    let cur_room = game.room.id;

    for vp in &viewports {
        let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
        let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
        let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
        if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
            continue;
        }

        draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
            if show_hints {
                if let Some(an) = &state.last_analysis {
                    if an.room_id == cur_room {
                        for w in &an.warps_and_exits {
                            let [l, t, r, b] = w.bbox;
                            let p0 = vp.room_to_screen(f64::from(l), f64::from(t), game_origin, scale_x, scale_y);
                            let p1 = vp.room_to_screen(f64::from(r + 1), f64::from(b + 1), game_origin, scale_x, scale_y);
                            draw_list
                                .add_rect(p0, p1, ImColor32::from_rgba(80, 255, 130, 210))
                                .thickness(1.6)
                                .build();
                        }
                        for m in &an.mechanics {
                            let [l, t, r, b] = m.bbox;
                            let p0 = vp.room_to_screen(f64::from(l), f64::from(t), game_origin, scale_x, scale_y);
                            let p1 = vp.room_to_screen(f64::from(r + 1), f64::from(b + 1), game_origin, scale_x, scale_y);
                            draw_list
                                .add_rect(p0, p1, ImColor32::from_rgba(205, 115, 255, 190))
                                .thickness(1.3)
                                .build();
                        }
                    }
                }
            }

            if !live_trail.is_empty() {
                let mut pts: Vec<[f32; 2]> = live_trail
                    .iter()
                    .filter(|pt| pt.room_id == cur_room)
                    .map(|pt| vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y))
                    .collect();
                if pts.len() >= 2 {
                    draw_list
                        .add_polyline(std::mem::take(&mut pts), ImColor32::from_rgba(255, 210, 70, 175))
                        .thickness(1.8)
                        .build();
                }
            }

            if let Some(sol) = solution {
                let played_idx = playback_progress.map(|(idx, _)| idx).unwrap_or(0);
                let mut past_pts: Vec<[f32; 2]> = Vec::new();
                let mut rem_pts: Vec<[f32; 2]> = Vec::new();
                let mut last_room_pt: Option<([f32; 2], &ShortcutTrajPoint)> = None;

                for (i, pt) in sol.trajectory.iter().enumerate() {
                    if pt.room_id != cur_room {
                        continue;
                    }
                    let scr = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
                    last_room_pt = Some((scr, pt));
                    if i <= played_idx && played_idx > 0 {
                        past_pts.push(scr);
                    } else {
                        if rem_pts.is_empty() && !past_pts.is_empty() {
                            rem_pts.push(*past_pts.last().unwrap());
                        }
                        rem_pts.push(scr);
                    }
                }

                if past_pts.len() >= 2 {
                    draw_list
                        .add_polyline(past_pts, ImColor32::from_rgba(110, 180, 140, 120))
                        .thickness(1.6)
                        .build();
                }
                if rem_pts.len() >= 2 {
                    draw_list
                        .add_polyline(rem_pts, ImColor32::from_rgba(55, 255, 145, 240))
                        .thickness(2.6)
                        .build();
                }

                for (i, pt) in sol.trajectory.iter().enumerate() {
                    if pt.room_id != cur_room || (played_idx > 0 && i < played_idx) {
                        continue;
                    }
                    let s = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
                    if pt.is_mechanic {
                        draw_list
                            .add_circle(s, 5.5, ImColor32::from_rgba(220, 110, 255, 245))
                            .thickness(1.8)
                            .build();
                    } else if pt.is_shoot {
                        draw_list
                            .add_rect([s[0] - 3.0, s[1] - 3.0], [s[0] + 3.0, s[1] + 3.0], ImColor32::from_rgba(255, 165, 50, 240))
                            .filled(true)
                            .build();
                    } else if pt.is_jump {
                        draw_list
                            .add_circle(s, 3.0, ImColor32::from_rgba(85, 235, 255, 240))
                            .filled(true)
                            .build();
                    }
                }

                if let Some((end_scr, _)) = last_room_pt {
                    let col = ImColor32::from_rgba(70, 255, 155, 250);
                    draw_list.add_circle(end_scr, 7.0, col).thickness(2.0).build();
                    draw_list
                        .add_line([end_scr[0] - 9.0, end_scr[1]], [end_scr[0] + 9.0, end_scr[1]], col)
                        .thickness(1.5)
                        .build();
                    draw_list
                        .add_line([end_scr[0], end_scr[1] - 9.0], [end_scr[0], end_scr[1] + 9.0], col)
                        .thickness(1.5)
                        .build();
                    let badge = format!(
                        "{} · {}f",
                        tr(lang, "EXIT", "ВЫХОД"),
                        sol.total_frames
                    );
                    let lx = (end_scr[0] + 10.0).min(clip_max[0] - 90.0);
                    let ly = (end_scr[1] - 18.0).max(clip_min[1] + 2.0);
                    draw_list
                        .add_rect(
                            [lx - 3.0, ly - 2.0],
                            [lx + badge.len() as f32 * 6.8 + 4.0, ly + 15.0],
                            ImColor32::from_rgba(12, 24, 18, 220),
                        )
                        .filled(true)
                        .build();
                    draw_list.add_text([lx, ly], col, &badge);
                }
            }
        });
    }
}

impl RoomAnalysis {
    pub fn analyze(
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
    ) -> Self {
        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );
        let room_id = game.room.id;
        let room_name = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(game, room_id);
        let room_w = game.room.width;
        let room_h = game.room.height;
        let player_start = inspect_player_basic(game, classifier).map(|b| (b.2, b.3));

        // Step neutrally for 6 frames on a guarded SimSnapshot to identify all moving hazards/solids
        let snap = SimSnapshot::capture(game, game_renderer_state.clone());
        let init_positions = snapshot_instance_positions(game);
        let mut baseline_moving_ids = HashSet::new();

        {
            let prev_vfs = game.virtual_fs;
            let prev_spec = game.speculative_sim;
            let prev_sup = game.renderer.set_suppress_draws(true);
            let prev_aud = game.audio.set_suppress_output(true);
            game.virtual_fs = true;
            game.speculative_sim = true;
            game.renderer.set_state(game_renderer_state);

            let vks = ShortcutVks::resolve();
            let mut held = read_held_mask_from_game(game, &vks);
            let mpos = (game.input.mouse_x(), game.input.mouse_y());
            for _ in 0..6 {
                let (f, nh) = build_frame_from_mask(held, 0, &vks, mpos);
                held = nh;
                if !step_sim_frame(game, &f) || game.room.id != room_id {
                    break;
                }
                let mut it = game.room.instance_list.iter_by_drawing();
                while let Some(h) = it.next(&game.room.instance_list) {
                    let inst = game.room.instance_list.get(h);
                    let iid = inst.id.get();
                    let cur = (inst.x.get().into_inner(), inst.y.get().into_inner());
                    if let Some(&prev) = init_positions.get(&iid) {
                        if (cur.0 - prev.0).abs() > 1e-4 || (cur.1 - prev.1).abs() > 1e-4 {
                            baseline_moving_ids.insert(iid);
                        }
                    } else {
                        baseline_moving_ids.insert(iid);
                    }
                }
            }

            let _ = snap.restore(game);
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_sup);
            game.audio.set_suppress_output(prev_aud);
            game.renderer.set_state(ui_renderer_state);
        }

        let mut warps_and_exits = Vec::new();
        let mut mechanics = Vec::new();
        let mut static_solids = Vec::new();
        let mut static_hazards = Vec::new();
        let mut moving_hazard_count = 0usize;
        let mut moving_solid_count = 0usize;
        let mut seen_non_hazard = HashMap::<i32, String>::new();

        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(h);
            let iid = inst.id.get();
            let oid = inst.object_index.get();
            let cat = classifier.category_of(oid);
            let obj_name = game
                .assets
                .objects
                .get_asset(oid)
                .map(|o| o.name.decode(game.encoding).into_owned())
                .unwrap_or_else(|| format!("obj_{}", oid));
            let lname = obj_name.to_ascii_lowercase();

            let mask_id = {
                let m = inst.mask_index.get();
                if m >= 0 { m } else { inst.sprite_index.get() }
            };
            let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
            let bbox_opt = compute_gm8_bbox_i32(inst, spr);
            let is_moving = baseline_moving_ids.contains(&iid)
                || inst.hspeed.get().into_inner().abs() > 1e-4
                || inst.vspeed.get().into_inner().abs() > 1e-4;

            if cat == HitboxCategory::Hazard {
                if is_moving {
                    moving_hazard_count += 1;
                } else if let Some(b) = bbox_opt {
                    static_hazards.push(b);
                }
                continue;
            }

            if cat == HitboxCategory::Solid || inst.solid.get() {
                if is_moving {
                    moving_solid_count += 1;
                } else if let Some(b) = bbox_opt {
                    static_solids.push(b);
                }
            }

            if cat != HitboxCategory::Player {
                seen_non_hazard.entry(oid).or_insert_with(|| obj_name.clone());
            }

            let is_warp = is_warp_object_name(&lname);
            let is_mech = cat == HitboxCategory::Trigger || is_mechanic_object_name(&lname);
            if let Some(b) = bbox_opt {
                let target = DetectedObjectTarget {
                    object_index: oid,
                    name: obj_name,
                    bbox: b,
                    center: ((b[0] + b[2]) as f32 * 0.5, (b[1] + b[3]) as f32 * 0.5),
                };
                if is_warp {
                    warps_and_exits.push(target);
                } else if is_mech {
                    mechanics.push(target);
                }
            }
        }

        let mut all_non_hazard_objects: Vec<(i32, String)> = seen_non_hazard.into_iter().collect();
        all_non_hazard_objects.sort_by(|a, b| a.1.cmp(&b.1));

        let open_edges = detect_open_edges(room_w, room_h, &static_solids);

        Self {
            room_id,
            room_name,
            room_w,
            room_h,
            player_start,
            warps_and_exits,
            mechanics,
            all_non_hazard_objects,
            static_solids,
            static_hazards,
            moving_hazard_count,
            moving_solid_count,
            baseline_moving_ids,
            open_edges,
        }
    }
}

fn is_warp_object_name(lname: &str) -> bool {
    if lname.contains("spike")
        || lname.contains("killer")
        || lname.contains("blood")
        || lname.contains("death")
        || lname.contains("save")
        || lname.contains("player")
    {
        return false;
    }
    const KEYS: [&str; 15] = [
        "warp",
        "portal",
        "teleport",
        "exit",
        "goal",
        "door",
        "nextroom",
        "next_room",
        "roomchange",
        "room_change",
        "clear",
        "finish",
        "flag",
        "stage",
        "transition",
    ];
    KEYS.iter().any(|k| lname.contains(k))
}

fn is_mechanic_object_name(lname: &str) -> bool {
    if lname.contains("player") || lname.contains("save") {
        return false;
    }
    const KEYS: [&str; 19] = [
        "button",
        "switch",
        "lever",
        "key",
        "lock",
        "gate",
        "orb",
        "refresh",
        "djump",
        "gravity",
        "water",
        "vine",
        "spring",
        "bounce",
        "pad",
        "target",
        "bridge",
        "trigger",
        "break",
    ];
    KEYS.iter().any(|k| lname.contains(k))
}

fn snapshot_instance_positions(game: &Game) -> HashMap<i32, (f64, f64)> {
    let mut map = HashMap::new();
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        map.insert(inst.id.get(), (inst.x.get().into_inner(), inst.y.get().into_inner()));
    }
    map
}

fn detect_open_edges(room_w: i32, room_h: i32, static_solids: &[[i32; 4]]) -> Vec<EdgeDir> {
    let mut open = Vec::new();
    let edge_has_gap = |dir: EdgeDir| -> bool {
        let samples = 12;
        let mut free_run = 0;
        for s in 1..samples {
            let (sx, sy) = match dir {
                EdgeDir::Right => (room_w - 6, (room_h * s) / samples),
                EdgeDir::Left => (6, (room_h * s) / samples),
                EdgeDir::Top => ((room_w * s) / samples, 6),
                EdgeDir::Bottom => ((room_w * s) / samples, room_h - 6),
            };
            let blocked = static_solids
                .iter()
                .any(|&[l, t, r, b]| sx >= l && sx <= r && sy >= t && sy <= b);
            if !blocked {
                free_run += 1;
                if free_run >= 1 {
                    return true;
                }
            }
        }
        false
    };
    for dir in EdgeDir::ALL {
        if edge_has_gap(dir) {
            open.push(dir);
        }
    }
    open
}

fn build_guidance_field(analysis: &RoomAnalysis, goal_mode: ShortcutGoalMode) -> (GuidanceField, Vec<(f32, f32)>) {
    let cols = ((analysis.room_w.max(CELL_PX) + CELL_PX - 1) / CELL_PX) as usize;
    let rows = ((analysis.room_h.max(CELL_PX) + CELL_PX - 1) / CELL_PX) as usize;
    let total = cols * rows;
    let mut cell_cost = vec![1.0f32; total];

    for &[l, t, r, b] in &analysis.static_solids {
        let c0 = (l / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let c1 = (r / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let r0 = (t / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        let r1 = (b / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        for cy in r0..=r1 {
            for cx in c0..=c1 {
                cell_cost[cy * cols + cx] = 0.0; // blocked wall
            }
        }
    }
    for &[l, t, r, b] in &analysis.static_hazards {
        let c0 = (l / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let c1 = (r / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let r0 = (t / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        let r1 = (b / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        for cy in r0..=r1 {
            for cx in c0..=c1 {
                let idx = cy * cols + cx;
                if cell_cost[idx] > 0.0 {
                    cell_cost[idx] = 14.0;
                }
            }
        }
    }

    let mut goal_seeds: Vec<usize> = Vec::new();
    let mut fallback_targets: Vec<(f32, f32)> = Vec::new();

    let push_bbox_seeds = |bbox: [i32; 4], seeds: &mut Vec<usize>, cell_cost: &mut [f32]| {
        let c0 = (bbox[0] / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let c1 = (bbox[2] / CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let r0 = (bbox[1] / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        let r1 = (bbox[3] / CELL_PX).clamp(0, rows as i32 - 1) as usize;
        for cy in r0..=r1 {
            for cx in c0..=c1 {
                let idx = cy * cols + cx;
                if cell_cost[idx] <= 0.0 {
                    cell_cost[idx] = 2.0;
                }
                seeds.push(idx);
            }
        }
    };

    let push_edge_seeds = |dir: EdgeDir, seeds: &mut Vec<usize>, targets: &mut Vec<(f32, f32)>, cell_cost: &[f32]| {
        match dir {
            EdgeDir::Right => {
                for r in 0..rows {
                    let idx = r * cols + (cols - 1);
                    if cell_cost[idx] > 0.0 {
                        seeds.push(idx);
                    }
                }
                targets.push((analysis.room_w as f32, analysis.room_h as f32 * 0.5));
            },
            EdgeDir::Left => {
                for r in 0..rows {
                    let idx = r * cols;
                    if cell_cost[idx] > 0.0 {
                        seeds.push(idx);
                    }
                }
                targets.push((0.0, analysis.room_h as f32 * 0.5));
            },
            EdgeDir::Top => {
                for c in 0..cols {
                    if cell_cost[c] > 0.0 {
                        seeds.push(c);
                    }
                }
                targets.push((analysis.room_w as f32 * 0.5, 0.0));
            },
            EdgeDir::Bottom => {
                for c in 0..cols {
                    let idx = (rows - 1) * cols + c;
                    if cell_cost[idx] > 0.0 {
                        seeds.push(idx);
                    }
                }
                targets.push((analysis.room_w as f32 * 0.5, analysis.room_h as f32));
            },
        }
    };

    match goal_mode {
        ShortcutGoalMode::Auto => {
            for w in &analysis.warps_and_exits {
                push_bbox_seeds(w.bbox, &mut goal_seeds, &mut cell_cost);
                fallback_targets.push(w.center);
            }
            if goal_seeds.is_empty() {
                for &edge in &analysis.open_edges {
                    push_edge_seeds(edge, &mut goal_seeds, &mut fallback_targets, &cell_cost);
                }
            }
        },
        ShortcutGoalMode::RoomEdge(edge) => {
            push_edge_seeds(edge, &mut goal_seeds, &mut fallback_targets, &cell_cost);
        },
        ShortcutGoalMode::SpecificObject(oid) => {
            for w in &analysis.warps_and_exits {
                if w.object_index == oid {
                    push_bbox_seeds(w.bbox, &mut goal_seeds, &mut cell_cost);
                    fallback_targets.push(w.center);
                }
            }
            for m in &analysis.mechanics {
                if m.object_index == oid {
                    push_bbox_seeds(m.bbox, &mut goal_seeds, &mut cell_cost);
                    fallback_targets.push(m.center);
                }
            }
        },
    }

    let mut mech_seeds = Vec::new();
    for m in &analysis.mechanics {
        push_bbox_seeds(m.bbox, &mut mech_seeds, &mut cell_cost);
    }

    let goal_dist = run_grid_dijkstra(cols, rows, &cell_cost, &goal_seeds);
    let mech_dist = run_grid_dijkstra(cols, rows, &cell_cost, &mech_seeds);

    (
        GuidanceField {
            cols,
            rows,
            goal_dist,
            mech_dist,
        },
        fallback_targets,
    )
}

fn run_grid_dijkstra(cols: usize, rows: usize, cell_cost: &[f32], seeds: &[usize]) -> Vec<f32> {
    #[derive(Clone, Copy)]
    struct QItem(i64, usize);
    impl PartialEq for QItem {
        fn eq(&self, o: &Self) -> bool {
            self.0 == o.0 && self.1 == o.1
        }
    }
    impl Eq for QItem {}
    impl PartialOrd for QItem {
        fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for QItem {
        fn cmp(&self, o: &Self) -> Ordering {
            o.0.cmp(&self.0).then_with(|| o.1.cmp(&self.1))
        }
    }

    let mut dist = vec![f32::INFINITY; cols * rows];
    if seeds.is_empty() {
        return dist;
    }
    let mut pq = BinaryHeap::new();
    for &s in seeds {
        if s < dist.len() && dist[s] > 0.0 {
            dist[s] = 0.0;
            pq.push(QItem(0, s));
        }
    }

    const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    while let Some(QItem(neg_q, cur)) = pq.pop() {
        let d = (neg_q as f32) / 100.0;
        if d > dist[cur] + 0.01 {
            continue;
        }
        let cx = (cur % cols) as i32;
        let cy = (cur / cols) as i32;
        for &(dx, dy) in &DIRS {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= cols as i32 || ny >= rows as i32 {
                continue;
            }
            let nidx = (ny as usize) * cols + (nx as usize);
            let mult = cell_cost[nidx];
            if mult <= 0.0 {
                continue;
            }
            let nd = d + (CELL_PX as f32) * mult;
            if nd + 0.01 < dist[nidx] {
                dist[nidx] = nd;
                pq.push(QItem((nd * 100.0) as i64, nidx));
            }
        }
    }
    dist
}

fn step_sim_frame(game: &mut Game, frame: &Frame) -> bool {
    game.input.mouse_step();
    game.set_input_from_frame(frame);
    game.replay_consume_events = false;

    let mut fatal_restart = false;
    let res = match game.frame() {
        Ok(()) => match game.scene_change {
            Some(SceneChange::Room(id)) => game.load_room(id),
            Some(SceneChange::Restart) | Some(SceneChange::End) => {
                fatal_restart = true;
                Ok(())
            },
            Some(SceneChange::Load(_)) => {
                fatal_restart = true;
                Ok(())
            },
            None => Ok(()),
        },
        Err(e) => Err(e.into()),
    };
    game.stored_events.clear();

    if let GameClock::SpoofedNanos(t) = &mut game.clock {
        *t += 1_000_000_000 / game.room.speed.max(1) as u128;
    }
    if game.frame_counter == game.room.speed {
        game.fps = game.room.speed;
        game.frame_counter = 0;
    }
    game.frame_counter += 1;

    res.is_ok() && !fatal_restart
}

fn compute_mechanic_sig(game: &Game, classifier: &ObjectClassifier, analysis: &RoomAnalysis) -> u64 {
    let mut solid_count = 0u32;
    let mut trigger_count = 0u32;
    let mut warp_count = 0u32;
    let mut pos_hash = 0u64;

    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let iid = inst.id.get();
        let oid = inst.object_index.get();
        let cat = classifier.category_of(oid);
        if cat == HitboxCategory::Trigger {
            trigger_count += 1;
        }
        if cat == HitboxCategory::Solid || inst.solid.get() {
            solid_count += 1;
            if !analysis.baseline_moving_ids.contains(&iid) {
                pos_hash = pos_hash
                    .wrapping_mul(1315423911)
                    .wrapping_add(((inst.x.get().into_inner() as i32) / 4) as u64);
                pos_hash = pos_hash
                    .wrapping_mul(1315423911)
                    .wrapping_add(((inst.y.get().into_inner() as i32) / 4) as u64);
            }
        }
        if analysis.warps_and_exits.iter().any(|w| w.object_index == oid) {
            warp_count += 1;
        }
    }

    let mut h = std::collections::hash_map::DefaultHasher::new();
    solid_count.hash(&mut h);
    trigger_count.hash(&mut h);
    warp_count.hash(&mut h);
    pos_hash.hash(&mut h);
    h.finish()
}

fn check_goal_in_same_room(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
    analysis: &RoomAnalysis,
    goal_mode: ShortcutGoalMode,
    lang: Language,
) -> Option<String> {
    let primary_id = classifier.primary_player_id();
    let mut player_bbox: Option<[i32; 4]> = None;
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if Some(oid) == primary_id || (player_bbox.is_none() && classifier.category_of(oid) == HitboxCategory::Player) {
            let mask_id = resolve_player_mask_sprite(game, inst, classifier, player_mask_override);
            let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
            player_bbox = compute_gm8_bbox_i32(inst, spr);
            if Some(oid) == primary_id {
                break;
            }
        }
    }
    let [pl, pt, pr, pb] = player_bbox?;

    match goal_mode {
        ShortcutGoalMode::RoomEdge(dir) => {
            let hit = match dir {
                EdgeDir::Right => pr >= analysis.room_w - 2,
                EdgeDir::Left => pl <= 2,
                EdgeDir::Top => pt <= 2,
                EdgeDir::Bottom => pb >= analysis.room_h - 2,
            };
            if hit {
                return Some(dir.label(lang).to_owned());
            }
        },
        ShortcutGoalMode::SpecificObject(target_oid) => {
            let mut it2 = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it2.next(&game.room.instance_list) {
                let oinst = game.room.instance_list.get(h);
                if oinst.object_index.get() != target_oid {
                    continue;
                }
                let omask = {
                    let m = oinst.mask_index.get();
                    if m >= 0 { m } else { oinst.sprite_index.get() }
                };
                let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
                if let Some([ol, ot, or, ob]) = compute_gm8_bbox_i32(oinst, ospr) {
                    if pl <= or && pr >= ol && pt <= ob && pb >= ot {
                        let name = game
                            .assets
                            .objects
                            .get_asset(target_oid)
                            .map(|o| o.name.decode(game.encoding).into_owned())
                            .unwrap_or_else(|| format!("obj_{}", target_oid));
                        return Some(format!("{}: {}", tr(lang, "Reached", "Цель достигнута"), name));
                    }
                }
            }
        },
        ShortcutGoalMode::Auto => {
            let mut it2 = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it2.next(&game.room.instance_list) {
                let oinst = game.room.instance_list.get(h);
                let oid = oinst.object_index.get();
                if let Some(w) = analysis.warps_and_exits.iter().find(|w| w.object_index == oid) {
                    let omask = {
                        let m = oinst.mask_index.get();
                        if m >= 0 { m } else { oinst.sprite_index.get() }
                    };
                    let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
                    if let Some([ol, ot, or, ob]) = compute_gm8_bbox_i32(oinst, ospr) {
                        if pl <= or && pr >= ol && pt <= ob && pb >= ot {
                            return Some(format!("{}: {}", tr(lang, "Warp", "Варп"), w.name));
                        }
                    }
                }
            }
        },
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn generate_macro_actions(
    grounded: bool,
    has_djump: bool,
    near_target: bool,
    allow_shoot: bool,
    allow_wait: bool,
    attempt: usize,
    open_edges: &[EdgeDir],
    hspeed: f64,
) -> Vec<Vec<u8>> {
    let mut list: Vec<Vec<u8>> = Vec::new();
    let short_step = if near_target { 4 } else { 8 };
    let long_step = if near_target { 8 } else { 14 + (attempt % 3) * 2 };

    if grounded {
        // Run Right / Left
        list.push(vec![MASK_RIGHT; short_step]);
        list.push(vec![MASK_LEFT; short_step]);
        list.push(vec![MASK_RIGHT; long_step]);
        list.push(vec![MASK_LEFT; long_step]);

        // Full & medium & micro jumps (for skips and tight gaps)
        for &(dir, hold_j, tail) in &[
            (MASK_RIGHT, 11usize, 3usize),
            (MASK_LEFT, 11, 3),
            (MASK_RIGHT, 5, 5),
            (MASK_LEFT, 5, 5),
            (MASK_RIGHT, 2, 5),
            (MASK_LEFT, 2, 5),
            (0u8, 10, 2),
            (0u8, 3, 4),
        ] {
            let mut seq = Vec::with_capacity(hold_j + tail);
            seq.resize(hold_j, dir | MASK_JUMP);
            seq.resize(hold_j + tail, dir);
            list.push(seq);
        }

        // Up/Down (doors/ladders/vines)
        if open_edges.contains(&EdgeDir::Top) || near_target {
            list.push(vec![MASK_UP; 6]);
        }
        if open_edges.contains(&EdgeDir::Bottom) {
            list.push(vec![MASK_DOWN; 6]);
        }
    } else {
        // Airborne drift & release shaping
        let coast = if near_target { 4 } else { 6 };
        list.push(vec![MASK_RIGHT; coast]);
        list.push(vec![MASK_LEFT; coast]);
        list.push(vec![0u8; coast]);

        // Keep holding jump if moving horizontally cleanly
        if hspeed >= -0.1 {
            list.push(vec![MASK_RIGHT | MASK_JUMP; coast]);
        }
        if hspeed <= 0.1 {
            list.push(vec![MASK_LEFT | MASK_JUMP; coast]);
        }

        // Air / double-jump tap + hold variations
        if has_djump {
            for &(dir, hold_j, tail) in &[
                (MASK_RIGHT, 9usize, 3usize),
                (MASK_LEFT, 9, 3),
                (MASK_RIGHT, 3, 4),
                (MASK_LEFT, 3, 4),
                (0u8, 8, 2),
            ] {
                let mut seq = Vec::with_capacity(1 + hold_j + tail);
                seq.push(dir | MASK_JUMP_TAP);
                seq.resize(1 + hold_j, dir | MASK_JUMP);
                seq.resize(1 + hold_j + tail, dir);
                list.push(seq);
            }
        }
    }

    if allow_shoot {
        // Shoot bursts while facing Right, Left, or stationary to activate shootable buttons/switches
        list.push(vec![MASK_RIGHT | MASK_SHOOT_TAP, MASK_RIGHT, MASK_RIGHT | MASK_SHOOT_TAP, MASK_RIGHT]);
        list.push(vec![MASK_LEFT | MASK_SHOOT_TAP, MASK_LEFT, MASK_LEFT | MASK_SHOOT_TAP, MASK_LEFT]);
        if grounded {
            list.push(vec![
                MASK_JUMP | MASK_SHOOT_TAP,
                MASK_JUMP,
                MASK_JUMP | MASK_SHOOT_TAP,
                MASK_JUMP,
            ]);
        }
    }

    if allow_wait {
        list.push(vec![0u8; 6]);
        list.push(vec![0u8; 13]);
    }

    list
}

fn reconstruct_steps(nodes: &[SearchNodeRecord], leaf_idx: usize, extra: &[u8]) -> Vec<u8> {
    let mut chain = Vec::new();
    let mut cur = Some(leaf_idx);
    while let Some(idx) = cur {
        chain.push(idx);
        cur = nodes[idx].parent;
    }
    chain.reverse();

    let mut out = Vec::new();
    for idx in chain {
        out.extend_from_slice(&nodes[idx].action_frames);
    }
    out.extend_from_slice(extra);
    out
}

fn build_node_trail(nodes: &[SearchNodeRecord], leaf_idx: usize) -> Vec<ShortcutTrajPoint> {
    let mut pts = Vec::new();
    let mut cur = Some(leaf_idx);
    while let Some(idx) = cur {
        let n = &nodes[idx];
        pts.push(ShortcutTrajPoint {
            room_id: n.end_room,
            x: n.end_x as f32,
            y: n.end_y as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        });
        cur = n.parent;
    }
    pts.reverse();
    pts
}

fn corridor_cell_penalty(avoid_cells: &HashSet<(i32, i32)>, x: f64, y: f64) -> f32 {
    if avoid_cells.contains(&((x as i32) / CELL_PX, (y as i32) / CELL_PX)) {
        18.0
    } else {
        0.0
    }
}

fn hash_steps(steps: &[u8]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    steps.hash(&mut h);
    h.finish()
}

fn prune_open_snapshots(search: &mut ActiveShortcutSearch, keep_max: usize) {
    let mut all: Vec<OpenEntry> = search.open_heap.drain().collect();
    all.sort_by(|a, b| b.cmp(a)); // highest score_neg first
    for item in all.iter().skip(keep_max) {
        search.open_snapshots.remove(&item.node_idx);
    }
    all.truncate(keep_max);
    search.open_heap = BinaryHeap::from(all);
}

#[allow(clippy::too_many_arguments)]
fn verify_and_trace_solution(
    game: &mut Game,
    base_snapshot: &SimSnapshot,
    vks: &ShortcutVks,
    initial_mouse_pos: (i32, i32),
    steps: &[u8],
    anchor_frame: usize,
    anchor_room: i32,
    room_speed: u32,
    goal_label: &str,
    reach_room: i32,
    path_hash: u64,
    attempt_number: usize,
    analysis: &RoomAnalysis,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    game_renderer_state: &RendererState,
) -> Option<ShortcutSolution> {
    let _ = base_snapshot.restore(game);
    game.renderer.set_state(game_renderer_state);
    let mut held = read_held_mask_from_game(game, vks);
    let mut prev_msig = compute_mechanic_sig(game, classifier, analysis);
    let mut mechanics_triggered = 0usize;
    let mut min_hazard_px: Option<f64> = None;
    let mut trajectory = Vec::with_capacity(steps.len() + 1);

    if let Some((sx, sy)) = analysis.player_start {
        trajectory.push(ShortcutTrajPoint {
            room_id: anchor_room,
            x: sx as f32,
            y: sy as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        });
    }

    for &mask in steps {
        let prev_held = held;
        let (frame, next_held) = build_frame_from_mask(held, mask, vks, initial_mouse_pos);
        held = next_held;
        if !step_sim_frame(game, &frame) {
            return None;
        }
        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );
        if has_death_or_gameover_object(game) {
            return None;
        }
        if game.room.id != anchor_room {
            break;
        }
        let phys = inspect_player_physics(game, classifier, record_settings.player_mask_override)?;
        if let Some(hd) = phys.nearest_hazard_px {
            if hd <= 0.0 {
                return None;
            }
            min_hazard_px = Some(match min_hazard_px {
                Some(p) => p.min(hd),
                None => hd,
            });
        }
        let new_msig = compute_mechanic_sig(game, classifier, analysis);
        let is_mech = new_msig != prev_msig;
        if is_mech {
            mechanics_triggered += 1;
            prev_msig = new_msig;
        }
        let is_jump = ((mask & MASK_JUMP_TAP) != 0) || ((mask & MASK_JUMP) != 0 && (prev_held & MASK_JUMP) == 0);
        let is_shoot = ((mask & MASK_SHOOT_TAP) != 0) || ((mask & MASK_SHOOT) != 0 && (prev_held & MASK_SHOOT) == 0);
        trajectory.push(ShortcutTrajPoint {
            room_id: game.room.id,
            x: phys.x as f32,
            y: phys.y as f32,
            is_jump,
            is_shoot,
            is_mechanic: is_mech,
        });
    }

    Some(ShortcutSolution {
        anchor_frame,
        anchor_room,
        input_steps: steps.to_vec(),
        trajectory,
        total_frames: steps.len(),
        room_speed,
        min_hazard_px,
        mechanics_triggered,
        goal_label: goal_label.to_owned(),
        reach_room,
        attempt_number,
        path_hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_to_frame_and_keystate_are_100_percent_identical() {
        let vks = ShortcutVks::resolve();
        let test_masks = [
            0u8,
            MASK_RIGHT,
            MASK_RIGHT | MASK_JUMP,
            MASK_RIGHT | MASK_JUMP_TAP,
            MASK_LEFT | MASK_SHOOT_TAP,
            MASK_LEFT | MASK_JUMP | MASK_SHOOT,
            MASK_UP | MASK_JUMP_TAP | MASK_SHOOT_TAP,
            MASK_DOWN | MASK_RIGHT,
            0u8,
        ];

        let mut kb = [KeyState::Neutral; 256];
        let mut armed = [false; 256];
        let mut prev_held = 0u8;

        for &mask in &test_masks {
            let (expected_frame, next_held) = build_frame_from_mask(prev_held, mask, &vks, (42, 84));
            apply_mask_to_keyboard_state(&mut kb, &mut armed, mask);

            let mut actual_inputs = Vec::new();
            for (i, state) in kb.iter().enumerate() {
                state.push_key_inputs(i as u8, &mut actual_inputs);
            }
            assert_eq!(actual_inputs, expected_frame.inputs, "mismatch on mask {:#x}", mask);

            // Simulate ControlWindow::advance_frame_internal key reset semantics
            for (hold_bit, vk, _) in vks.slot_pairs() {
                let ended_pressed = kb[usize::from(vk)].ends_in_press();
                assert_eq!(ended_pressed, (next_held & hold_bit) != 0);
                kb[usize::from(vk)] = if ended_pressed {
                    KeyState::Held
                } else {
                    KeyState::Neutral
                };
            }
            prev_held = next_held;
        }
    }

    #[test]
    fn guidance_field_routes_around_walls_and_hazards() {
        let analysis = RoomAnalysis {
            room_id: 1,
            room_name: "rTest".to_owned(),
            room_w: 160,
            room_h: 96,
            player_start: Some((24.0, 48.0)),
            warps_and_exits: vec![DetectedObjectTarget {
                object_index: 10,
                name: "objWarp".to_owned(),
                bbox: [128, 32, 144, 64],
                center: (136.0, 48.0),
            }],
            mechanics: vec![DetectedObjectTarget {
                object_index: 11,
                name: "objButton".to_owned(),
                bbox: [16, 16, 32, 32],
                center: (24.0, 24.0),
            }],
            all_non_hazard_objects: Vec::new(),
            // Vertical solid wall blocking x = 64..80 across rows 1..5 (leaving top row 0 open!)
            static_solids: vec![[64, 16, 80, 95]],
            // Hazard patch near bottom row at [96, 64, 112, 80]
            static_hazards: vec![[96, 64, 112, 80]],
            moving_hazard_count: 0,
            moving_solid_count: 0,
            baseline_moving_ids: HashSet::new(),
            open_edges: vec![EdgeDir::Right],
        };

        let (field, fallback) = build_guidance_field(&analysis, ShortcutGoalMode::Auto);
        let d_left = field.heuristic_px(24.0, 48.0, &fallback, true);
        let d_goal = field.heuristic_px(136.0, 48.0, &fallback, true);
        let d_top_gap = field.heuristic_px(72.0, 8.0, &fallback, true);

        assert_eq!(d_goal, 0.0);
        assert!(d_left.is_finite());
        assert!(d_left > d_top_gap, "must route via top gap around wall");

        // Now completely wall off the goal so only mechanic is reachable
        let mut sealed = analysis.clone();
        sealed.static_solids = vec![[64, 0, 80, 95]];
        let (sealed_field, sealed_fb) = build_guidance_field(&sealed, ShortcutGoalMode::Auto);
        let d_sealed = sealed_field.heuristic_px(24.0, 80.0, &sealed_fb, true);
        assert!(d_sealed.is_finite(), "should fall back to mechanic distance when goal is behind gate");
    }

    #[test]
    fn macro_actions_include_mechanics_and_wait_when_enabled() {
        let macros = generate_macro_actions(true, true, false, true, true, 1, &[EdgeDir::Right], 0.0);
        assert!(macros.iter().any(|m| m.iter().any(|&b| (b & MASK_SHOOT_TAP) != 0)));
        assert!(macros.iter().any(|m| m.iter().all(|&b| b == 0)));
        assert!(macros.iter().any(|m| m.iter().any(|&b| (b & MASK_JUMP) != 0)));

        let macros_plain = generate_macro_actions(false, false, false, false, false, 1, &[], 3.0);
        assert!(!macros_plain.iter().any(|m| m.iter().any(|&b| (b & MASK_SHOOT_TAP) != 0)));
        assert!(!macros_plain.iter().any(|m| m.iter().any(|&b| (b & MASK_JUMP_TAP) != 0)));
    }

    #[test]
    fn corridor_diversity_penalizes_previous_path() {
        let mut avoid = HashSet::new();
        avoid.insert((4, 3));
        avoid.insert((5, 3));
        assert_eq!(corridor_cell_penalty(&avoid, 68.0, 50.0), 18.0);
        assert_eq!(corridor_cell_penalty(&avoid, 128.0, 50.0), 0.0);
    }
}

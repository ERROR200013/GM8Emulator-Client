use crate::{
    client_settings::{tr, ClientSettings, Language},
    game::{
        recording::{
            overlay::{
                collect_viewports, compute_gm8_bbox_i32, resolve_player_mask_sprite, HitboxCategory, ObjectClassifier,
            },
            record_settings::{GameKeySlot, RecordSettings},
            tas_assist::{
                compute_min_hazard_distance, inspect_player_basic, inspect_player_physics,
            },
            KeyState, ProjectConfig,
        },
        replay::{self, Frame},
        savestate::{FastSearchSnapshot, SimSnapshot},
        Game, GameClock, GetAsset, SceneChange,
    },
    input,
    render::RendererState,
};
use imgui::{CollapsingHeader, ImColor32, ProgressBar, StyleColor};
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    rc::Rc,
    time::Instant,
};

// Bitmask encoding for per-frame shortcut actions (`u16`)
pub const MASK_LEFT: u16 = 1 << 0;
pub const MASK_RIGHT: u16 = 1 << 1;
pub const MASK_UP: u16 = 1 << 2;
pub const MASK_DOWN: u16 = 1 << 3;
pub const MASK_JUMP: u16 = 1 << 4;
pub const MASK_SHOOT: u16 = 1 << 5;
pub const MASK_JUMP_TAP: u16 = 1 << 6;
pub const MASK_SHOOT_TAP: u16 = 1 << 7;
/// Releases and immediately re-presses Jump in 1 frame (ending HELD) — essential for full-height double jumps!
pub const MASK_JUMP_REPRESS: u16 = 1 << 8;
/// Sends `KeyRelease(Jump)` while Jump is already neutral (GM8 cactus-release: halves upward `vspeed` again).
pub const MASK_JUMP_CACTUS: u16 = 1 << 9;

const GRID_CELL_PX: i32 = 8;
const MAX_CLIMB_BUDGET: u16 = 42; // ~168 px straight / 128x80 diagonal double-jump climb envelope
const CSPACE_EDGE_RIGHT: u8 = 1 << 0;
const CSPACE_EDGE_LEFT: u8 = 1 << 1;
const CSPACE_EDGE_DOWN: u8 = 1 << 2;
const CSPACE_EDGE_UP: u8 = 1 << 3;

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

    fn slot_pairs(&self) -> [(u16, u8, Option<u16>, Option<u16>, Option<u16>); 6] {
        let mut pairs = [
            (MASK_LEFT, self.left, None, None, None),
            (MASK_RIGHT, self.right, None, None, None),
            (MASK_UP, self.up, None, None, None),
            (MASK_DOWN, self.down, None, None, None),
            (MASK_JUMP, self.jump, Some(MASK_JUMP_TAP), Some(MASK_JUMP_REPRESS), Some(MASK_JUMP_CACTUS)),
            (MASK_SHOOT, self.shoot, Some(MASK_SHOOT_TAP), None, None),
        ];
        pairs.sort_by_key(|&(_, vk, _, _, _)| vk);
        pairs
    }
}

pub fn read_held_mask_from_game(game: &Game, vks: &ShortcutVks) -> u16 {
    let mut held = 0u16;
    for (hold_bit, vk, _, _, _) in vks.slot_pairs() {
        if game.input.keyboard_check_direct(vk) {
            held |= hold_bit;
        }
    }
    held
}

/// Converts `(prev_held, step_mask)` into an exact `replay::Frame` and updated `next_held` bitmask.
/// Kept 100% synchronized with `apply_mask_to_keyboard_state`.
pub fn build_frame_from_mask(prev_held: u16, step_mask: u16, vks: &ShortcutVks, mouse_pos: (i32, i32)) -> (Frame, u16) {
    let mut inputs = Vec::with_capacity(8);
    let mut next_held = 0u16;

    for (hold_bit, vk, tap_bit_opt, repress_bit_opt, cactus_bit_opt) in vks.slot_pairs() {
        let was_held = (prev_held & hold_bit) != 0;
        let want_repress = repress_bit_opt.is_some_and(|rb| (step_mask & rb) != 0);
        let want_tap = !want_repress && tap_bit_opt.is_some_and(|tb| (step_mask & tb) != 0);
        let want_cactus = !want_repress && !want_tap && cactus_bit_opt.is_some_and(|cb| (step_mask & cb) != 0);
        let want_hold = !want_repress && !want_tap && !want_cactus && (step_mask & hold_bit) != 0;

        if want_repress {
            if was_held {
                inputs.push(replay::Input::KeyRelease(vk));
                inputs.push(replay::Input::KeyPress(vk));
            } else {
                inputs.push(replay::Input::KeyPress(vk));
            }
            next_held |= hold_bit;
        } else if want_tap {
            if was_held {
                inputs.push(replay::Input::KeyRelease(vk));
                inputs.push(replay::Input::KeyPress(vk));
                inputs.push(replay::Input::KeyRelease(vk));
            } else {
                inputs.push(replay::Input::KeyPress(vk));
                inputs.push(replay::Input::KeyRelease(vk));
            }
        } else if want_cactus {
            inputs.push(replay::Input::KeyRelease(vk));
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
pub fn apply_mask_to_keyboard_state(keyboard_state: &mut [KeyState; 256], armed_special: &mut [bool; 256], step_mask: u16) {
    let vks = ShortcutVks::resolve();
    for (hold_bit, vk, tap_bit_opt, repress_bit_opt, cactus_bit_opt) in vks.slot_pairs() {
        let idx = usize::from(vk);
        let was_held = keyboard_state[idx].starts_with_press();
        let want_repress = repress_bit_opt.is_some_and(|rb| (step_mask & rb) != 0);
        let want_tap = !want_repress && tap_bit_opt.is_some_and(|tb| (step_mask & tb) != 0);
        let want_cactus = !want_repress && !want_tap && cactus_bit_opt.is_some_and(|cb| (step_mask & cb) != 0);
        let want_hold = !want_repress && !want_tap && !want_cactus && (step_mask & hold_bit) != 0;

        keyboard_state[idx] = if want_repress {
            if was_held {
                KeyState::HeldWillDouble
            } else {
                KeyState::NeutralWillPress
            }
        } else if want_tap {
            if was_held {
                KeyState::HeldWillTriple
            } else {
                KeyState::NeutralWillDouble
            }
        } else if want_cactus {
            if was_held {
                KeyState::HeldWillRelease
            } else {
                KeyState::NeutralWillCactus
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
        armed_special[idx] = keyboard_state[idx].badge().is_some();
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
            allow_shoot: true,
            allow_wait: true,
            min_clearance_px: 0.0,
            strict_clearance: false,
            playback_speed: 4,
            show_trajectory: true,
            show_analysis_hints: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandableLedge {
    pub x0: i32,
    pub x1: i32,
    pub y: i32,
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
    pub static_platforms: Vec<[i32; 4]>,
    pub platform_obj_flags: Vec<bool>,
    pub standable_ledges: Vec<StandableLedge>,
    /// Precise hazard sample density (0..=4 sub-pixels hit per 8x8 cell)
    pub grid_cols: usize,
    pub grid_rows: usize,
    pub hazard_density: Vec<u8>,
    pub moving_hazard_count: usize,
    pub moving_solid_count: usize,
    pub baseline_moving_ids: HashSet<i32>,
    pub open_edges: Vec<EdgeDir>,
    pub death_obj_flags: Vec<bool>,
    pub djump_field_ids: Vec<usize>,
    pub player_obj_id: Option<i32>,
    pub has_moving_warps: bool,
    pub player_bbox_rel: [i32; 4],
    pub cspace_safe_count: Vec<u8>,
    pub cspace_edges: Vec<u8>,
}

#[derive(Clone, Debug)]
struct GuidanceField {
    cols: usize,
    rows: usize,
    cell_cost: Vec<f32>,
    cspace_edges: Vec<u8>,
    can_ascend: Vec<bool>,
    goal_dist: Vec<f32>,
    mech_dist: Vec<f32>,
}

impl GuidanceField {
    fn cell_coords(&self, x: f64, y: f64) -> (usize, usize) {
        let cx = ((x as i32) / GRID_CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
        let cy = ((y as i32) / GRID_CELL_PX).clamp(0, self.rows.saturating_sub(1) as i32) as usize;
        (cx, cy)
    }

    fn compute_local_target_field(
        &self,
        x0: i32,
        x1: i32,
        ledge_y: i32,
        max_radius_px: f32,
    ) -> Vec<f32> {
        let stand_y = (ledge_y - 9).max(0);
        let c0 = (x0 / GRID_CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
        let c1 = (x1 / GRID_CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
        let cy = (stand_y / GRID_CELL_PX).clamp(0, self.rows.saturating_sub(1) as i32) as usize;
        let mut seeds = Vec::with_capacity(c1.saturating_sub(c0) + 1);
        for cx in c0..=c1 {
            let idx = cy * self.cols + cx;
            if self.cell_cost.get(idx).copied().unwrap_or(0.0) > 0.0 {
                seeds.push(idx);
            }
        }
        if seeds.is_empty() {
            let mid_cx = ((x0 + x1) / 2 / GRID_CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
            seeds.push(cy * self.cols + mid_cx);
        }
        run_gravity_aware_dijkstra_impl(
            self.cols,
            self.rows,
            &self.cell_cost,
            &self.cspace_edges,
            &self.can_ascend,
            &seeds,
            false,
            Some(max_radius_px),
            2.5,
        )
    }

    fn compute_local_forward_field(&self, start_x: f64, start_y: f64, max_radius_px: f32) -> Vec<f32> {
        let (cx, cy) = self.cell_coords(start_x, start_y);
        let seeds = [cy * self.cols + cx];
        run_gravity_aware_dijkstra_impl(
            self.cols,
            self.rows,
            &self.cell_cost,
            &self.cspace_edges,
            &self.can_ascend,
            &seeds,
            true,
            Some(max_radius_px),
            3.5,
        )
    }

    fn query_min_field_dist(&self, field: &[f32], x0: i32, x1: i32, stand_y: f32) -> f32 {
        let mid = ((x0 + x1) as f64) * 0.5;
        let left = f64::from((x0 + 4).min(x1));
        let right = f64::from((x1 - 4).max(x0));
        let sy = f64::from(stand_y);
        [left, mid, right]
            .into_iter()
            .map(|sx| {
                let (cx, cy) = self.cell_coords(sx, sy);
                field.get(cy * self.cols + cx).copied().unwrap_or(f32::INFINITY)
            })
            .fold(f32::INFINITY, f32::min)
    }

    fn sample_field_smooth(&self, field: &[f32], x: f64, y: f64) -> Option<f32> {
        let fx = ((x as f32) / (GRID_CELL_PX as f32) - 0.5).clamp(0.0, self.cols.saturating_sub(1) as f32);
        let fy = ((y as f32) / (GRID_CELL_PX as f32) - 0.5).clamp(0.0, self.rows.saturating_sub(1) as f32);
        let c0 = fx.floor() as usize;
        let r0 = fy.floor() as usize;
        let c1 = (c0 + 1).min(self.cols.saturating_sub(1));
        let r1 = (r0 + 1).min(self.rows.saturating_sub(1));
        let tx = fx - (c0 as f32);
        let ty = fy - (r0 as f32);
        let corners = [
            (c0, r0, (1.0 - tx) * (1.0 - ty)),
            (c1, r0, tx * (1.0 - ty)),
            (c0, r1, (1.0 - tx) * ty),
            (c1, r1, tx * ty),
        ];
        let mut wsum = 0.0f32;
        let mut vsum = 0.0f32;
        for &(c, r, w) in &corners {
            if w <= 0.0 {
                continue;
            }
            let v = field.get(r * self.cols + c).copied().unwrap_or(f32::INFINITY);
            if v.is_finite() {
                wsum += w;
                vsum += w * v;
            }
        }
        if wsum > 0.0 {
            return Some(vsum / wsum);
        }
        let (cx, cy) = self.cell_coords(x, y);
        field.get(cy * self.cols + cx).copied().filter(|v| v.is_finite())
    }

    fn heuristic_px(&self, x: f64, y: f64, fallback_targets: &[(f32, f32)], bias_mech: bool) -> f32 {
        let g = self
            .sample_field_smooth(&self.goal_dist, x, y)
            .unwrap_or(f32::INFINITY);
        let m = if bias_mech {
            self.sample_field_smooth(&self.mech_dist, x, y)
                .unwrap_or(f32::INFINITY)
        } else {
            f32::INFINITY
        };

        if bias_mech && !g.is_finite() && m.is_finite() {
            return m + 160.0;
        }
        if g.is_finite() {
            if bias_mech && m.is_finite() && m + 80.0 < g {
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
    pub input_steps: Vec<u16>,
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
    UsePath { steps: Vec<u16>, start_room: i32 },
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

#[derive(Clone, Copy, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn gen_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

struct ArchiveNode {
    parent: Option<usize>,
    action_frames: Vec<u16>,
    end_x: f64,
    end_y: f64,
    end_room: i32,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct ArchiveCellKey {
    cx: i32,
    cy: i32,
    grounded: u8,
    mech_sig: u64,
    time_bucket: u8,
}

struct CompleteCandidate {
    node_idx: usize,
    extra_frames: Vec<u16>,
    total_frames: usize,
    min_hazard_px: Option<f64>,
    goal_label: String,
    reach_room: i32,
    path_hash: u64,
}

struct ArchiveCell {
    node_idx: usize,
    snap: Rc<FastSearchSnapshot>,
    g_frames: usize,
    heur_px: f32,
    grounded: bool,
    held_mask: u16,
    end_x: f64,
    end_y: f64,
    end_vspeed: f64,
    end_djump: Option<f64>,
    mech_sig: u64,
    times_selected: u32,
    children_discovered: u32,
}

#[derive(Clone, Debug)]
pub struct PlatformTarget {
    pub x0: i32,
    pub x1: i32,
    pub y: i32,
    pub center_x: f32,
    pub stand_y: f32,
    pub heur_px: f32,
}

#[derive(Clone, Copy, Debug)]
enum BeamStrategy {
    TargetPlatform {
        tx: f32,
        ty: f32,
        x0: i32,
        x1: i32,
        ledge_y: i32,
    },
    GuidanceNovelty,
    PureExplore {
        bias_dx: f32,
        bias_dy: f32,
    },
    WaitThenGuidance {
        wait_frames: usize,
    },
}

struct LocalGbfsNode {
    parent: Option<usize>,
    mask: u16,
    snap: Rc<FastSearchSnapshot>,
    g_frames: usize,
    depth: usize,
    held_mask: u16,
    x: f64,
    y: f64,
    vspeed: f64,
    bbox: Option<[i32; 4]>,
    djump: Option<f64>,
    grounded: bool,
    mech_sig: u64,
    prev_pos: (f64, f64),
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct LocalVisitKey {
    bx: i32,
    by: i32,
    v_bucket: i8,
    djump_avail: bool,
    held_jump: bool,
    grounded: bool,
    mech_sig: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LocalQueueItem {
    priority: i64,
    node_idx: usize,
}

impl Ord for LocalQueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| other.node_idx.cmp(&self.node_idx))
    }
}

impl PartialOrd for LocalQueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct ActiveLocalGbfsBurst {
    source_key: ArchiveCellKey,
    cell_node_idx: usize,
    cell_mech_sig: u64,
    cell_end_x: f64,
    cell_end_y: f64,
    target_plat_key: Option<(i32, i32)>,
    started_grounded: bool,
    is_drop_in: bool,
    strategy: BeamStrategy,
    target_dist: Option<Rc<Vec<f32>>>,
    xy_div: i32,
    v_scale: f64,
    max_expansions: usize,
    expansions_done: usize,
    max_depth: usize,
    local_nodes: Vec<LocalGbfsNode>,
    open: BinaryHeap<LocalQueueItem>,
    open_fresh: BinaryHeap<LocalQueueItem>,
    open_escape: BinaryHeap<LocalQueueItem>,
    expanded: Vec<bool>,
    visited: HashMap<LocalVisitKey, (usize, i32)>,
    target_reached_countdown: Option<usize>,
    best_saved_td: f32,
    best_saved_dj_td: f32,
    best_td_val: f32,
    best_td_node_idx: Option<usize>,
    best_dj_td_val: f32,
    best_dj_td_node_idx: Option<usize>,
    #[cfg(test)]
    best_target_dist: f32,
    #[cfg(test)]
    best_target_pos: (f64, f64),
    #[cfg(test)]
    best_target_vspeed: f64,
    #[cfg(test)]
    best_target_djump: bool,
}

#[inline]
fn gm8_round(v: f64) -> i32 {
    crate::math::Real::from(v).round().to_i32()
}

fn build_pref_map(bits: &[u8], w: usize, h: usize) -> Vec<u32> {
    let pw = w + 1;
    let mut pref = vec![0u32; pw * (h + 1)];
    for y in 0..h {
        let mut row_acc = 0u32;
        let row_in = y * w;
        let row_out = (y + 1) * pw;
        let row_prev = y * pw;
        for x in 0..w {
            row_acc += u32::from(bits[row_in + x]);
            pref[row_out + x + 1] = pref[row_prev + x + 1] + row_acc;
        }
    }
    pref
}

#[inline]
fn rect_pref_positive(pref: &[u32], pw: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
    let sum = pref[(y1 + 1) * pw + (x1 + 1)]
        + pref[y0 * pw + x0]
        - pref[y0 * pw + (x1 + 1)]
        - pref[(y1 + 1) * pw + x0];
    sum > 0
}

#[inline]
fn rect_hit_solid(pref: &[u32], pw: usize, rel: [i32; 4], rw: i32, rh: i32, ox: i32, oy: i32) -> bool {
    let lx = ox + rel[0];
    let ty = oy + rel[1];
    let rx = ox + rel[2];
    let by = oy + rel[3];
    if rx < 0 || by < 0 || lx >= rw || ty >= rh {
        return false;
    }
    rect_pref_positive(
        pref,
        pw,
        lx.max(0) as usize,
        ty.max(0) as usize,
        rx.min(rw - 1) as usize,
        by.min(rh - 1) as usize,
    )
}

#[inline]
fn rect_hit_hazard(pref: &[u32], pw: usize, rel: [i32; 4], rw: i32, rh: i32, ox: i32, oy: i32) -> bool {
    let lx = ox + rel[0];
    let ty = oy + rel[1];
    let rx = ox + rel[2];
    let by = oy + rel[3];
    if lx < 0 || ty < 0 || rx >= rw || by >= rh {
        return true;
    }
    rect_pref_positive(pref, pw, lx as usize, ty as usize, rx as usize, by as usize)
}

#[derive(Clone, Copy, Debug)]
struct ExactPlat {
    y: i32,
    sy_i: i32,
    safe_x0: i32,
    safe_x1: i32,
}

#[derive(Clone, Copy)]
struct SurrogateNode {
    parent: u32,
    mask: u16,
    d: u8,
    x: f64,
    y: f64,
    v: f64,
    dj: bool,
    jh: bool,
    gr: bool,
    on_plat: bool,
    prev_dir: i8,
    smooth_pen: u16,
}

#[inline]
fn mask_horiz_dir(m: u16) -> i8 {
    match ((m & MASK_LEFT) != 0, (m & MASK_RIGHT) != 0) {
        (false, true) => 1,
        (true, false) => -1,
        _ => 0,
    }
}

#[derive(Clone, Debug)]
struct SurrogatePhysics {
    max_speed: f64,
    gravity: f64,
    max_vspeed: f64,
    jump1_v: f64,
    jump2_v: f64,
    vjump_mult: f64,
    has_djump: bool,
    supports_cactus: bool,
}

impl SurrogatePhysics {
    fn step_real_seq(
        game: &mut Game,
        snap: &FastSearchSnapshot,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        masks: &[u16],
    ) -> Option<Vec<(f64, f64, f64, bool)>> {
        snap.restore(game);
        let mut held = read_held_mask_from_game(game, vks);
        let mut out = Vec::with_capacity(masks.len());
        for &m in masks {
            let (fr, nh) = build_frame_from_mask(held, m, vks, mouse_pos);
            held = nh;
            if !step_sim_frame(game, &fr) || game.room.id != analysis.room_id {
                return None;
            }
            if has_death_obj_only(game, &analysis.death_obj_flags) {
                return None;
            }
            let si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
            out.push((si.x, si.y, si.vspeed, true));
        }
        Some(out)
    }

    #[allow(clippy::too_many_arguments)]
    fn sim_with_params(
        &self,
        solid_pref: &[u32],
        hazard_pref: &[u32],
        plat_pref: Option<&[u32]>,
        static_platforms: &[[i32; 4]],
        pw: usize,
        rel: [i32; 4],
        rw: i32,
        rh: i32,
        mut x: f64,
        mut y: f64,
        v: f64,
        dj: bool,
        prev_jh: bool,
        mask: u16,
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> Option<(f64, f64, f64, bool, bool, bool, bool)> {
        let is_solid = |ox: i32, oy: i32| rect_hit_solid(solid_pref, pw, rel, rw, rh, ox, oy);
        let is_hazard = |ox: i32, oy: i32| rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ox, oy);

        let dir: f64 = match ((mask & MASK_LEFT) != 0, (mask & MASK_RIGHT) != 0) {
            (false, true) => 1.0,
            (true, false) => -1.0,
            _ => 0.0,
        };
        let prev_y = y;
        let mut hspeed = self.max_speed * dir;
        let mut vspeed = v.clamp(-self.max_vspeed, self.max_vspeed);
        let mut ndj = dj;

        let (pressed, released, next_jh) = if (mask & MASK_JUMP_REPRESS) != 0 {
            (true, prev_jh, true)
        } else if (mask & MASK_JUMP_TAP) != 0 {
            (true, true, false)
        } else if (mask & MASK_JUMP_CACTUS) != 0 {
            (false, true, false)
        } else if (mask & MASK_JUMP) != 0 {
            (!prev_jh, false, true)
        } else {
            (false, prev_jh, false)
        };

        let ix0 = gm8_round(x);
        let iy0 = gm8_round(y);
        let touching_plat = plat_pref.is_some_and(|pp| rect_hit_solid(pp, pw, rel, rw, rh, ix0, iy0 + 1));
        let prev_grounded = is_solid(ix0, iy0 + 1) || touching_plat;
        if pressed {
            if prev_grounded {
                vspeed = self.jump1_v;
                ndj = true;
            } else if self.has_djump && ndj {
                vspeed = self.jump2_v;
                ndj = false;
            }
        }
        if released && vspeed < 0.0 {
            vspeed *= self.vjump_mult;
        }
        if vspeed > self.max_vspeed {
            vspeed = self.max_vspeed;
        }

        vspeed += self.gravity;
        let rounded_v = vspeed.round();
        if (rounded_v - vspeed).abs() < 0.0001 {
            vspeed = rounded_v;
        }

        let nx = x + hspeed;
        let ny = y + vspeed;
        if !is_solid(gm8_round(nx), gm8_round(ny)) {
            x = nx;
            y = ny;
        } else {
            if is_solid(gm8_round(x + hspeed), iy0) {
                let s = hspeed.signum();
                let max_px = gm8_round(hspeed.abs());
                for _ in 0..max_px {
                    if !is_solid(gm8_round(x + s), gm8_round(y)) {
                        x += s;
                    } else {
                        break;
                    }
                }
                hspeed = 0.0;
            }
            let ix_c = gm8_round(x);
            if is_solid(ix_c, gm8_round(y + vspeed)) {
                let s = vspeed.signum();
                let max_px = gm8_round(vspeed.abs()).max(1);
                for _ in 0..max_px {
                    if !is_solid(ix_c, gm8_round(y + s)) {
                        y += s;
                    } else {
                        break;
                    }
                }
                if vspeed > 0.0 {
                    ndj = true;
                }
                vspeed = 0.0;
            }
            if is_solid(gm8_round(x + hspeed), gm8_round(y + vspeed)) {
                hspeed = 0.0;
            }
            x += hspeed;
            y += vspeed;
            if is_solid(gm8_round(x), gm8_round(y)) {
                return None;
            }
        }

        if vspeed >= 0.0 && !static_platforms.is_empty() {
            let ix_p = gm8_round(x);
            for &[pl, pt, pr, _pb] in static_platforms {
                if ix_p + rel[2] >= pl && ix_p + rel[0] <= pr {
                    let stand_y = f64::from(pt - 1 - rel[3]);
                    if prev_y <= stand_y + 0.5 && y >= stand_y && !is_solid(ix_p, gm8_round(stand_y)) {
                        y = stand_y;
                        vspeed = 0.0;
                        ndj = true;
                        break;
                    }
                }
            }
        }

        let ix1 = gm8_round(x);
        let iy1 = gm8_round(y);
        if is_hazard(ix1, iy1) {
            return None;
        }
        if let Some(av) = avoid {
            if av.contains(&(ix1, iy1)) {
                return None;
            }
        }
        let next_on_plat = plat_pref.is_some_and(|pp| rect_hit_solid(pp, pw, rel, rw, rh, ix1, iy1 + 1));
        let on_plat_top = static_platforms
            .iter()
            .any(|&[pl, pt, pr, _]| pt - 1 - rel[3] == iy1 && ix1 + rel[2] >= pl && ix1 + rel[0] <= pr);
        let next_gr = vspeed >= -0.05 && vspeed <= self.gravity + 0.05 && (is_solid(ix1, iy1 + 1) || on_plat_top);
        Some((x, y, vspeed, ndj, next_jh, next_gr, next_on_plat))
    }

    #[allow(clippy::too_many_arguments)]
    fn probe(
        game: &mut Game,
        fast_root_snap: &FastSearchSnapshot,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        solid_pref: &[u32],
        hazard_pref: &[u32],
        plat_pref: Option<&[u32]>,
        static_platforms: &[[i32; 4]],
        pw: usize,
        rel: [i32; 4],
        rw: i32,
        rh: i32,
    ) -> Option<Self> {
        if analysis.moving_hazard_count > 0
            || analysis.moving_solid_count > 0
            || !analysis.mechanics.is_empty()
        {
            return None;
        }

        let prev_vfs = game.virtual_fs;
        let prev_spec = game.speculative_sim;
        let prev_suppress = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.virtual_fs = true;
        game.speculative_sim = true;

        let res = (|| -> Option<Self> {
            fast_root_snap.restore(game);
            let start_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
            let init_held = read_held_mask_from_game(game, vks);

            // 1. Walk probe
            let mut max_speed_opt: Option<f64> = None;
            let mut open_dir_mask = 0u16;
            for dir_m in [MASK_RIGHT, MASK_LEFT] {
                if let Some(frames) = Self::step_real_seq(
                    game,
                    fast_root_snap,
                    vks,
                    mouse_pos,
                    classifier,
                    record_settings,
                    analysis,
                    &[dir_m, dir_m, dir_m],
                ) {
                    let dx1 = frames[1].0 - frames[0].0;
                    let dx2 = frames[2].0 - frames[1].0;
                    if dx1.abs() >= 0.5 && dx1.abs() <= 12.0 && (dx1 - dx2).abs() < 0.05 {
                        max_speed_opt = Some(dx1.abs());
                        open_dir_mask = dir_m;
                        break;
                    }
                }
            }
            let max_speed = max_speed_opt?;

            // 2. Jump / gravity / vjump / djump / cactus probe
            let mut probed: Option<Self> = None;
            for dir_m in [0u16, open_dir_mask] {
                if dir_m == 0 && open_dir_mask == 0 {
                    continue;
                }
                let base_seq = [MASK_JUMP | dir_m, MASK_JUMP | dir_m, dir_m, MASK_JUMP | dir_m];
                let Some(frames) = Self::step_real_seq(
                    game,
                    fast_root_snap,
                    vks,
                    mouse_pos,
                    classifier,
                    record_settings,
                    analysis,
                    &base_seq,
                ) else {
                    continue;
                };
                let v0 = frames[0].2;
                let v1 = frames[1].2;
                let v2 = frames[2].2;
                let v3 = frames[3].2;
                if v0 >= -1.5 {
                    continue;
                }
                let gravity = v1 - v0;
                if gravity <= 0.05 || gravity >= 2.0 {
                    continue;
                }
                let jump1_v = v0 - gravity;
                let mut vjump_mult = if v1 < -1.0 {
                    ((v2 - gravity) / v1).clamp(0.05, 1.0)
                } else {
                    1.0
                };
                if (vjump_mult - 1.0).abs() < 0.03 {
                    vjump_mult = 1.0;
                }
                let (has_djump, jump2_v) = if v3 < v2 - 1.5 {
                    (true, v3 - gravity)
                } else {
                    (false, 0.0)
                };
                let mut supports_cactus = false;
                if has_djump && vjump_mult < 0.97 {
                    let cactus_seq = [
                        MASK_JUMP | dir_m,
                        MASK_JUMP | dir_m,
                        dir_m,
                        MASK_JUMP | dir_m,
                        MASK_JUMP_CACTUS | dir_m,
                    ];
                    if let Some(cf) = Self::step_real_seq(
                        game,
                        fast_root_snap,
                        vks,
                        mouse_pos,
                        classifier,
                        record_settings,
                        analysis,
                        &cactus_seq,
                    ) {
                        let expected_v4 = v3 * vjump_mult + gravity;
                        supports_cactus = (cf[4].2 - expected_v4).abs() < 0.08;
                    }
                }
                let max_vspeed = 9.0f64.max(jump1_v.abs());
                probed = Some(Self {
                    max_speed,
                    gravity,
                    max_vspeed,
                    jump1_v,
                    jump2_v,
                    vjump_mult,
                    has_djump,
                    supports_cactus,
                });
                break;
            }
            let phys = probed?;

            // 3. Self-verify surrogate against real engine across 5 frames
            let verify_seq = [
                MASK_JUMP | open_dir_mask,
                MASK_JUMP | open_dir_mask,
                open_dir_mask,
                if phys.has_djump {
                    MASK_JUMP | open_dir_mask
                } else {
                    open_dir_mask
                },
                open_dir_mask,
            ];
            let mut verified = false;
            for dm_alt in [true, false] {
                let seq_use: [u16; 5] = if dm_alt {
                    verify_seq
                } else {
                    [
                        MASK_JUMP,
                        MASK_JUMP,
                        0,
                        if phys.has_djump { MASK_JUMP } else { 0 },
                        0,
                    ]
                };
                fast_root_snap.restore(game);
                let mut h = init_held;
                let mut sx = start_si.x;
                let mut sy = start_si.y;
                let mut sv = start_si.vspeed;
                let mut sdj = start_si.djump.unwrap_or(1.0) > 0.0;
                let mut sjh = (init_held & MASK_JUMP) != 0;
                let mut alive_matched = 0usize;
                let mut diverged = false;
                for &m in &seq_use {
                    let (fr, nh) = build_frame_from_mask(h, m, vks, mouse_pos);
                    h = nh;
                    if !step_sim_frame(game, &fr) || game.room.id != analysis.room_id {
                        break;
                    }
                    if has_death_obj_only(game, &analysis.death_obj_flags) {
                        break;
                    }
                    let Some(rsi) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                        break;
                    };
                    let Some((nx, ny, nv, ndj, njh, _, _)) = phys.sim_with_params(
                        solid_pref, hazard_pref, plat_pref, static_platforms, pw, rel, rw, rh, sx, sy, sv, sdj, sjh, m, None,
                    ) else {
                        diverged = true;
                        break;
                    };
                    if (nx - rsi.x).abs() > 0.6 || (ny - rsi.y).abs() > 0.6 || (nv - rsi.vspeed).abs() > 0.25 {
                        diverged = true;
                        break;
                    }
                    sx = nx;
                    sy = ny;
                    sv = nv;
                    sdj = ndj;
                    sjh = njh;
                    alive_matched += 1;
                }
                if !diverged && alive_matched >= 2 {
                    verified = true;
                    break;
                }
            }

            if verified { Some(phys) } else { None }
        })();

        fast_root_snap.restore(game);
        game.virtual_fs = prev_vfs;
        game.speculative_sim = prev_spec;
        game.renderer.set_suppress_draws(prev_suppress);
        game.audio.set_suppress_output(prev_sup_audio);
        res
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PlatQueueItem {
    neg_dist: i32,
    pi: usize,
}

impl Ord for PlatQueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.neg_dist.cmp(&other.neg_dist).then_with(|| other.pi.cmp(&self.pi))
    }
}

impl PartialOrd for PlatQueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

enum SurrogateTickResult {
    Continue,
    Solved,
    Exhausted,
}

enum SurrogatePhase {
    BuildGraph {
        pass: u8,
        frontier: BinaryHeap<PlatQueueItem>,
        frontier_seen: Vec<bool>,
        expanded: Vec<bool>,
        cur_pi: Option<usize>,
        cand_neighbors: Vec<(f32, usize)>,
        cand_idx: usize,
        goal_tried_pass: Vec<bool>,
        found_any_goal_edge: bool,
    },
    Stitching {
        pass: u8,
        chain: Vec<(usize, usize)>,
        leg_idx: usize,
        cur_snap: Rc<FastSearchSnapshot>,
        cur_x: f64,
        cur_y: f64,
        cur_v: f64,
        cur_dj: bool,
        cur_jh: bool,
        cur_held: u16,
        full_seq: Vec<u16>,
        chain_retries: usize,
    },
    Exhausted,
}

struct FastSurrogatePlanner {
    phys: SurrogatePhysics,
    rw: i32,
    rh: i32,
    pw: usize,
    rel: [i32; 4],
    solid_pref: Vec<u32>,
    hazard_pref: Vec<u32>,
    static_platforms: Vec<[i32; 4]>,
    plat_pref: Vec<u32>,
    exact_plats: Vec<ExactPlat>,
    start_plat: usize,
    goal_id: usize,
    goal_mode: ShortcutGoalMode,
    goal_bboxes: Vec<[i32; 4]>,
    goal_center: (f64, f64),
    default_goal_label: String,
    cw: usize,
    ch: usize,
    open4: Vec<bool>,
    opt_fields: Vec<Option<Vec<f32>>>,
    dist1_goal: Vec<u16>,
    min_dist1_goal: Vec<u16>,
    dist1_plat_cache: HashMap<usize, Vec<u16>>,
    adj: Vec<Vec<(usize, usize)>>,
    banned_edges: HashSet<(usize, usize)>,
    pass1_completed: bool,
    root_snap: Rc<FastSearchSnapshot>,
    root_x: f64,
    root_y: f64,
    root_v: f64,
    root_dj: bool,
    root_jh: bool,
    root_held: u16,
    stand_y_off: f64,
    phase: SurrogatePhase,
}

impl FastSurrogatePlanner {
    #[allow(clippy::too_many_arguments)]
    fn try_new(
        game: &mut Game,
        fast_root_snap: &Rc<FastSearchSnapshot>,
        analysis: &RoomAnalysis,
        goal_mode: ShortcutGoalMode,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        lang: Language,
    ) -> Option<Self> {
        let rw = analysis.room_w;
        let rh = analysis.room_h;
        if rw <= 0 || rh <= 0 || rw > 2048 || rh > 2048 {
            return None;
        }
        let goal_warp_moving = match goal_mode {
            ShortcutGoalMode::Auto => analysis.has_moving_warps,
            ShortcutGoalMode::SpecificObject(target_oid) => {
                let mut moving = false;
                let mut itw = game.room.instance_list.iter_by_drawing();
                while let Some(h) = itw.next(&game.room.instance_list) {
                    let inst = game.room.instance_list.get(h);
                    if inst.object_index.get() == target_oid
                        && (analysis.baseline_moving_ids.contains(&inst.id.get())
                            || inst.hspeed.get().into_inner().abs() > 1e-4
                            || inst.vspeed.get().into_inner().abs() > 1e-4)
                    {
                        moving = true;
                        break;
                    }
                }
                moving
            },
            ShortcutGoalMode::RoomEdge(_) => false,
        };
        if analysis.moving_hazard_count > 0
            || analysis.moving_solid_count > 0
            || !analysis.mechanics.is_empty()
            || goal_warp_moving
        {
            return None;
        }

        let mut goal_bboxes: Vec<[i32; 4]> = Vec::new();
        let mut default_goal_label = tr(lang, "Goal", "Цель").to_owned();
        match goal_mode {
            ShortcutGoalMode::Auto => {
                for w in &analysis.warps_and_exits {
                    goal_bboxes.push(w.bbox);
                }
                if let Some(w) = analysis.warps_and_exits.first() {
                    default_goal_label = format!("{}: {}", tr(lang, "Warp", "Варп"), w.name);
                }
            },
            ShortcutGoalMode::SpecificObject(target_oid) => {
                let mut it = game.room.instance_list.iter_by_drawing();
                while let Some(h) = it.next(&game.room.instance_list) {
                    let oinst = game.room.instance_list.get(h);
                    if oinst.object_index.get() != target_oid {
                        continue;
                    }
                    let omask = {
                        let m = oinst.mask_index.get();
                        if m >= 0 { m } else { oinst.sprite_index.get() }
                    };
                    let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
                    if let Some(bb) = compute_gm8_bbox_i32(oinst, ospr) {
                        goal_bboxes.push(bb);
                    }
                }
                if let Some(obj) = game.assets.objects.get_asset(target_oid) {
                    default_goal_label = format!(
                        "{}: {}",
                        tr(lang, "Reached", "Цель достигнута"),
                        obj.name.decode(game.encoding)
                    );
                }
            },
            ShortcutGoalMode::RoomEdge(dir) => {
                let bb = match dir {
                    EdgeDir::Right => [rw - 2, 0, rw - 1, rh - 1],
                    EdgeDir::Left => [0, 0, 2, rh - 1],
                    EdgeDir::Top => [0, 0, rw - 1, 2],
                    EdgeDir::Bottom => [0, rh - 2, rw - 1, rh - 1],
                };
                goal_bboxes.push(bb);
                default_goal_label = dir.label(lang).to_owned();
            },
        }
        if goal_bboxes.is_empty() {
            return None;
        }

        let rel = analysis.player_bbox_rel;
        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let pw = rw_u + 1;

        let mut solid_px = vec![0u8; rw_u * rh_u];
        for &[l, t, r, b] in &analysis.static_solids {
            if r < 0 || b < 0 || l >= rw || t >= rh || l > r || t > b {
                continue;
            }
            let x0 = l.clamp(0, rw - 1) as usize;
            let x1 = r.clamp(0, rw - 1) as usize;
            let y0 = t.clamp(0, rh - 1) as usize;
            let y1 = b.clamp(0, rh - 1) as usize;
            for py in y0..=y1 {
                let row_off = py * rw_u;
                for px in x0..=x1 {
                    solid_px[row_off + px] = 1;
                }
            }
        }
        let solid_pref = build_pref_map(&solid_px, rw_u, rh_u);

        let mut hazard_px = vec![0u8; rw_u * rh_u];
        {
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                if classifier.category_of(oid) != HitboxCategory::Hazard {
                    continue;
                }
                let mask_id = {
                    let m = inst.mask_index.get();
                    if m >= 0 { m } else { inst.sprite_index.get() }
                };
                let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
                if let Some(bb) = compute_gm8_bbox_i32(inst, spr) {
                    rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut hazard_px);
                }
            }
        }
        let hazard_pref = build_pref_map(&hazard_px, rw_u, rh_u);

        let static_platforms = analysis.static_platforms.clone();
        let plat_pref = if static_platforms.is_empty() {
            Vec::new()
        } else {
            let mut plat_px = vec![0u8; rw_u * rh_u];
            for &[l, t, r, b] in &static_platforms {
                if r < 0 || b < 0 || l >= rw || t >= rh || l > r || t > b {
                    continue;
                }
                let x0 = l.clamp(0, rw - 1) as usize;
                let x1 = r.clamp(0, rw - 1) as usize;
                let y0 = t.clamp(0, rh - 1) as usize;
                let y1 = b.clamp(0, rh - 1) as usize;
                for py in y0..=y1 {
                    let row_off = py * rw_u;
                    for px in x0..=x1 {
                        plat_px[row_off + px] = 1;
                    }
                }
            }
            build_pref_map(&plat_px, rw_u, rh_u)
        };
        let plat_pref_opt = if plat_pref.is_empty() { None } else { Some(plat_pref.as_slice()) };

        let phys = SurrogatePhysics::probe(
            game,
            fast_root_snap,
            classifier,
            record_settings,
            analysis,
            vks,
            mouse_pos,
            &solid_pref,
            &hazard_pref,
            plat_pref_opt,
            &static_platforms,
            pw,
            rel,
            rw,
            rh,
        )?;

        fast_root_snap.restore(game);
        let start_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
        let root_held = read_held_mask_from_game(game, vks);
        let root_x = start_si.x;
        let root_y = start_si.y;
        let root_v = start_si.vspeed;
        let root_dj = start_si.djump.unwrap_or(1.0) > 0.0;
        let root_jh = (root_held & MASK_JUMP) != 0;

        let is_solid_fn = |ox: i32, oy: i32| rect_hit_solid(&solid_pref, pw, rel, rw, rh, ox, oy);
        let is_hazard_fn = |ox: i32, oy: i32| rect_hit_hazard(&hazard_pref, pw, rel, rw, rh, ox, oy);

        let mut top_ys: Vec<i32> = analysis
            .static_solids
            .iter()
            .chain(static_platforms.iter())
            .map(|s| s[1])
            .collect();
        top_ys.sort_unstable();
        top_ys.dedup();
        let mut exact_plats: Vec<ExactPlat> = Vec::new();
        for t in top_ys {
            let sy_i = t - 1 - rel[3];
            if sy_i < 0 || sy_i + 1 >= rh {
                continue;
            }
            let mut run_start: Option<i32> = None;
            for x in 0..rw {
                let on_top_plat = static_platforms
                    .iter()
                    .any(|&[pl, pt, pr, _]| pt == t && x + rel[2] >= pl && x + rel[0] <= pr);
                let ok = !is_solid_fn(x, sy_i) && !is_hazard_fn(x, sy_i) && (is_solid_fn(x, sy_i + 1) || on_top_plat);
                if ok {
                    if run_start.is_none() {
                        run_start = Some(x);
                    }
                } else if let Some(x0) = run_start.take() {
                    exact_plats.push(ExactPlat {
                        y: t,
                        sy_i,
                        safe_x0: x0,
                        safe_x1: x - 1,
                    });
                }
            }
            if let Some(x0) = run_start.take() {
                exact_plats.push(ExactPlat {
                    y: t,
                    sy_i,
                    safe_x0: x0,
                    safe_x1: rw - 1,
                });
            }
        }
        exact_plats.sort_by_key(|p| (p.y, p.safe_x0));
        if exact_plats.is_empty() {
            return None;
        }

        let start_ix = gm8_round(root_x);
        let start_iy = gm8_round(root_y);
        let start_plat = exact_plats
            .iter()
            .position(|p| p.sy_i == start_iy && start_ix >= p.safe_x0 && start_ix <= p.safe_x1)
            .or_else(|| {
                exact_plats
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.sy_i == start_iy)
                    .min_by_key(|(_, p)| {
                        if start_ix < p.safe_x0 {
                            p.safe_x0 - start_ix
                        } else if start_ix > p.safe_x1 {
                            start_ix - p.safe_x1
                        } else {
                            0
                        }
                    })
                    .filter(|&(_, p)| {
                        (start_ix < p.safe_x0 && p.safe_x0 - start_ix <= 4)
                            || (start_ix > p.safe_x1 && start_ix - p.safe_x1 <= 4)
                    })
                    .map(|(idx, _)| idx)
            })?;
        let stand_y_off = f64::from(rel[3]) + 0.56;

        let cw = ((rw + 3) / 4) as usize;
        let ch = ((rh + 3) / 4) as usize;
        let mut open4 = vec![false; cw * ch];
        for cy in 0..ch {
            let y0 = (cy as i32) * 4;
            let y1 = (y0 + 4).min(rh);
            for cx in 0..cw {
                let x0 = (cx as i32) * 4;
                let x1 = (x0 + 4).min(rw);
                let mut any_open = false;
                'cell: for py in y0..y1 {
                    for px in x0..x1 {
                        if !is_solid_fn(px, py) && !is_hazard_fn(px, py) {
                            any_open = true;
                            break 'cell;
                        }
                    }
                }
                open4[cy * cw + cx] = any_open;
            }
        }

        let mut goal_seeds = Vec::new();
        for &[ol, ot, or, ob] in &goal_bboxes {
            let x0 = (ol - rel[2]).clamp(0, rw - 1);
            let x1 = (or - rel[0]).clamp(0, rw - 1);
            let y0 = (ot - rel[3]).clamp(0, rh - 1);
            let y1 = (ob - rel[1]).clamp(0, rh - 1);
            for py in y0..=y1 {
                for px in x0..=x1 {
                    goal_seeds.push((px, py));
                }
            }
        }
        let dist1_goal = Self::bfs_1px_with(&solid_pref, &hazard_pref, pw, rel, rw, rh, &goal_seeds);

        let mut min_dist1_goal = vec![u16::MAX; exact_plats.len()];
        for (pi, p) in exact_plats.iter().enumerate() {
            let mut md = u16::MAX;
            let py = p.sy_i.clamp(0, rh - 1) as usize;
            for x in p.safe_x0..=p.safe_x1 {
                let px = x.clamp(0, rw - 1) as usize;
                md = md.min(dist1_goal[py * rw_u + px]);
            }
            min_dist1_goal[pi] = md;
        }

        let first_gb = goal_bboxes[0];
        let goal_center = (
            f64::from(first_gb[0] + first_gb[2]) * 0.5,
            f64::from(first_gb[1] + first_gb[3]) * 0.5,
        );

        let n_plats = exact_plats.len();
        let mut frontier = BinaryHeap::new();
        let mut frontier_seen = vec![false; n_plats];
        frontier_seen[start_plat] = true;
        frontier.push(PlatQueueItem {
            neg_dist: -i32::from(min_dist1_goal[start_plat].min(30_000)),
            pi: start_plat,
        });

        #[cfg(test)]
        println!(
            "SURROGATE PROBED: {:?} plats={} start_plat={} d1_start={}",
            phys, exact_plats.len(), start_plat, min_dist1_goal[start_plat]
        );

        Some(Self {
            phys,
            rw,
            rh,
            pw,
            rel,
            solid_pref,
            hazard_pref,
            static_platforms,
            plat_pref,
            exact_plats,
            start_plat,
            goal_id: n_plats,
            goal_mode,
            goal_bboxes,
            goal_center,
            default_goal_label,
            cw,
            ch,
            open4,
            opt_fields: vec![None; n_plats],
            dist1_goal,
            min_dist1_goal,
            dist1_plat_cache: HashMap::new(),
            adj: vec![Vec::new(); n_plats],
            banned_edges: HashSet::new(),
            pass1_completed: false,
            root_snap: Rc::clone(fast_root_snap),
            root_x,
            root_y,
            root_v,
            root_dj,
            root_jh,
            root_held,
            stand_y_off,
            phase: SurrogatePhase::BuildGraph {
                pass: 0,
                frontier,
                frontier_seen,
                expanded: vec![false; n_plats],
                cur_pi: None,
                cand_neighbors: Vec::new(),
                cand_idx: 0,
                goal_tried_pass: vec![false; n_plats],
                found_any_goal_edge: false,
            },
        })
    }

    #[inline]
    fn is_solid(&self, ox: i32, oy: i32) -> bool {
        rect_hit_solid(&self.solid_pref, self.pw, self.rel, self.rw, self.rh, ox, oy)
    }

    #[inline]
    #[allow(dead_code)]
    fn is_hazard(&self, ox: i32, oy: i32) -> bool {
        rect_hit_hazard(&self.hazard_pref, self.pw, self.rel, self.rw, self.rh, ox, oy)
    }

    #[inline]
    fn is_grounded_v(&self, v: f64) -> bool {
        v >= -0.05 && v <= self.phys.gravity + 0.05
    }

    #[inline]
    fn is_on_plat_top(&self, ix: i32, iy: i32) -> bool {
        self.static_platforms
            .iter()
            .any(|&[pl, pt, pr, _]| pt - 1 - self.rel[3] == iy && ix + self.rel[2] >= pl && ix + self.rel[0] <= pr)
    }

    #[inline]
    fn is_touching_plat(&self, ix: i32, iy: i32) -> bool {
        !self.plat_pref.is_empty()
            && rect_hit_solid(&self.plat_pref, self.pw, self.rel, self.rw, self.rh, ix, iy + 1)
    }

    #[inline]
    fn is_grounded_at(&self, ix: i32, iy: i32, v: f64) -> bool {
        self.is_grounded_v(v) && (self.is_solid(ix, iy + 1) || self.is_on_plat_top(ix, iy))
    }

    fn has_platform_between(&self, p: ExactPlat, q: ExactPlat) -> bool {
        if self.static_platforms.is_empty() {
            return false;
        }
        let x0 = p.safe_x0.min(q.safe_x0) - 140;
        let x1 = p.safe_x1.max(q.safe_x1) + 140;
        let y0 = p.sy_i.min(q.sy_i) - 140;
        let y1 = p.sy_i.max(q.sy_i) + 140;
        self.static_platforms
            .iter()
            .any(|&[pl, pt, pr, pb]| pr >= x0 && pl <= x1 && pb >= y0 && pt <= y1)
    }

    #[inline]
    fn sim_step(
        &self,
        x: f64,
        y: f64,
        v: f64,
        dj: bool,
        prev_jh: bool,
        mask: u16,
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> Option<(f64, f64, f64, bool, bool, bool, bool)> {
        let plat_opt = if self.plat_pref.is_empty() { None } else { Some(self.plat_pref.as_slice()) };
        self.phys.sim_with_params(
            &self.solid_pref,
            &self.hazard_pref,
            plat_opt,
            &self.static_platforms,
            self.pw,
            self.rel,
            self.rw,
            self.rh,
            x,
            y,
            v,
            dj,
            prev_jh,
            mask,
            avoid,
        )
    }

    fn fill_actions(&self, gr: bool, jh: bool, dj: bool, is_rising: bool, on_plat: bool, prev_dir: i8, buf: &mut [u16; 18]) -> usize {
        Self::fill_actions_for_phys(&self.phys, gr, jh, dj, is_rising, on_plat, prev_dir, buf)
    }

    fn fill_actions_for_phys(
        phys: &SurrogatePhysics,
        gr: bool,
        jh: bool,
        dj: bool,
        is_rising: bool,
        on_plat: bool,
        prev_dir: i8,
        buf: &mut [u16; 18],
    ) -> usize {
        let dir_order: [u16; 3] = match prev_dir {
            1 => [MASK_RIGHT, 0, MASK_LEFT],
            -1 => [MASK_LEFT, 0, MASK_RIGHT],
            _ => [0, MASK_RIGHT, MASK_LEFT],
        };
        let mut n = 0usize;
        if gr {
            for &dm in &dir_order {
                buf[n] = dm;
                n += 1;
            }
            if !jh {
                for &dm in &dir_order {
                    buf[n] = MASK_JUMP | dm;
                    n += 1;
                }
                if phys.vjump_mult < 0.97 {
                    buf[n] = MASK_JUMP_TAP | MASK_RIGHT;
                    n += 1;
                    buf[n] = MASK_JUMP_TAP | MASK_LEFT;
                    n += 1;
                }
            }
        } else if jh {
            for &dm in &dir_order {
                buf[n] = MASK_JUMP | dm;
                n += 1;
            }
            for &dm in &dir_order {
                buf[n] = dm;
                n += 1;
            }
            if on_plat {
                for &dm in &dir_order {
                    buf[n] = MASK_JUMP_REPRESS | dm;
                    n += 1;
                }
            }
        } else {
            for &dm in &dir_order {
                buf[n] = dm;
                n += 1;
            }
            if on_plat || (phys.has_djump && dj) {
                for &dm in &dir_order {
                    buf[n] = MASK_JUMP | dm;
                    n += 1;
                }
                if phys.vjump_mult < 0.97 {
                    buf[n] = MASK_JUMP_TAP | MASK_RIGHT;
                    n += 1;
                    buf[n] = MASK_JUMP_TAP | MASK_LEFT;
                    n += 1;
                }
            }
            if phys.supports_cactus && is_rising {
                for &dm in &dir_order {
                    buf[n] = MASK_JUMP_CACTUS | dm;
                    n += 1;
                }
            }
        }
        n
    }

    #[inline]
    fn pack_key(x: f64, y: f64, v: f64, dj: bool, jh: bool, gr: bool, on_plat: bool) -> u64 {
        let ix = gm8_round(x).clamp(0, 4095) as u64;
        let iy2 = gm8_round(y * 2.0).clamp(0, 8191) as u64;
        let iv2 = (gm8_round(v * 2.0) + 64).clamp(0, 255) as u64;
        ix | (iy2 << 12)
            | (iv2 << 25)
            | (u64::from(dj) << 33)
            | (u64::from(jh) << 34)
            | (u64::from(gr) << 35)
            | (u64::from(on_plat) << 36)
    }

    #[inline]
    fn is_goal_bbox_hit(&self, bbox: Option<[i32; 4]>) -> bool {
        let Some([pl, pt, pr, pb]) = bbox else {
            return false;
        };
        self.goal_bboxes
            .iter()
            .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
    }

    #[inline]
    fn is_goal_origin_hit(&self, ix: i32, iy: i32) -> bool {
        let pl = ix + self.rel[0];
        let pt = iy + self.rel[1];
        let pr = ix + self.rel[2];
        let pb = iy + self.rel[3];
        self.goal_bboxes
            .iter()
            .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
    }

    fn bfs_1px_with(
        solid_pref: &[u32],
        hazard_pref: &[u32],
        pw: usize,
        rel: [i32; 4],
        rw: i32,
        rh: i32,
        seeds: &[(i32, i32)],
    ) -> Vec<u16> {
        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let mut dist = vec![u16::MAX; rw_u * rh_u];
        let mut q = VecDeque::with_capacity(4096);
        for &(x, y) in seeds {
            if x >= 0
                && x < rw
                && y >= 0
                && y < rh
                && !rect_hit_solid(solid_pref, pw, rel, rw, rh, x, y)
                && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, x, y)
            {
                let idx = (y as usize) * rw_u + (x as usize);
                if dist[idx] == u16::MAX {
                    dist[idx] = 0;
                    q.push_back((x, y));
                }
            }
        }
        while let Some((x, y)) = q.pop_front() {
            let nd = dist[(y as usize) * rw_u + (x as usize)].saturating_add(1);
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0
                    && nx < rw
                    && ny >= 0
                    && ny < rh
                    && !rect_hit_solid(solid_pref, pw, rel, rw, rh, nx, ny)
                    && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, nx, ny)
                {
                    let nidx = (ny as usize) * rw_u + (nx as usize);
                    if dist[nidx] == u16::MAX {
                        dist[nidx] = nd;
                        q.push_back((nx, ny));
                    }
                }
            }
        }
        dist
    }

    fn ensure_opt_field(&mut self, pj: usize) -> &Vec<f32> {
        if self.opt_fields[pj].is_none() {
            let p = self.exact_plats[pj];
            let cy = (p.sy_i.clamp(0, self.rh - 1) / 4) as usize;
            let mut seeds = Vec::new();
            for x in p.safe_x0..=p.safe_x1 {
                let cx = (x.clamp(0, self.rw - 1) / 4) as usize;
                seeds.push((cx, cy));
            }
            seeds.sort_unstable();
            seeds.dedup();

            let mut dist = vec![f32::INFINITY; self.cw * self.ch];
            let mut q = VecDeque::with_capacity(1024);
            for (cx, cy) in seeds {
                if cx < self.cw && cy < self.ch && self.open4[cy * self.cw + cx] && dist[cy * self.cw + cx].is_infinite() {
                    dist[cy * self.cw + cx] = 0.0;
                    q.push_back((cx, cy));
                }
            }
            const DIRS: [(i32, i32); 8] = [
                (-1, 0), (1, 0), (0, -1), (0, 1),
                (-1, -1), (1, -1), (-1, 1), (1, 1),
            ];
            while let Some((cx, cy)) = q.pop_front() {
                let next_d = dist[cy * self.cw + cx] + 4.0;
                for (dx, dy) in DIRS {
                    let nx = cx as i32 + dx;
                    let ny = cy as i32 + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < self.cw && (ny as usize) < self.ch {
                        let idx = (ny as usize) * self.cw + (nx as usize);
                        if self.open4[idx] && next_d < dist[idx] {
                            dist[idx] = next_d;
                            q.push_back((nx as usize, ny as usize));
                        }
                    }
                }
            }
            self.opt_fields[pj] = Some(dist);
        }
        self.opt_fields[pj].as_ref().unwrap()
    }

    fn ensure_dist1_plat(&mut self, pj: usize) -> &Vec<u16> {
        if !self.dist1_plat_cache.contains_key(&pj) {
            let q = self.exact_plats[pj];
            let seeds: Vec<(i32, i32)> = (q.safe_x0..=q.safe_x1).map(|x| (x, q.sy_i)).collect();
            let d = Self::bfs_1px_with(&self.solid_pref, &self.hazard_pref, self.pw, self.rel, self.rw, self.rh, &seeds);
            self.dist1_plat_cache.insert(pj, d);
        }
        self.dist1_plat_cache.get(&pj).unwrap()
    }

    fn sample_opt4(&self, field: &[f32], x: f64, y: f64) -> f32 {
        let cx = (gm8_round(x).clamp(0, self.rw - 1) / 4) as usize;
        let cy = (gm8_round(y).clamp(0, self.rh - 1) / 4) as usize;
        let d0 = field[cy * self.cw + cx];
        if d0.is_finite() {
            return d0;
        }
        let mut best = f32::INFINITY;
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = cx as i32 + dx;
                let ny = cy as i32 + dy;
                if nx >= 0 && ny >= 0 && (nx as usize) < self.cw && (ny as usize) < self.ch {
                    let d = field[(ny as usize) * self.cw + (nx as usize)];
                    if d + 4.0 < best {
                        best = d + 4.0;
                    }
                }
            }
        }
        if best.is_finite() { best } else { 9999.0 }
    }

    fn starts_for_ep(&self, pi: usize, max_count: usize) -> Vec<f64> {
        let p = &self.exact_plats[pi];
        let count = (p.safe_x1 - p.safe_x0 + 1) as usize;
        if max_count == 0 || count <= max_count {
            return (p.safe_x0..=p.safe_x1).map(f64::from).collect();
        }
        if max_count == 1 {
            return vec![f64::from((p.safe_x0 + p.safe_x1) / 2)];
        }
        let mut out = Vec::with_capacity(max_count);
        for i in 0..max_count {
            let x = p.safe_x0 + ((i as i32) * (count as i32 - 1)) / (max_count as i32 - 1);
            out.push(f64::from(x));
        }
        out
    }

    fn fast_gbfs_init(
        &self,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        opt_field: Option<&[f32]>,
        max_exp: usize,
        max_depth: u8,
        use_direct_xy: bool,
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        if init_states.is_empty() {
            return (None, 0);
        }
        let (tx, ty) = if target_pj == self.goal_id {
            self.goal_center
        } else {
            let q = &self.exact_plats[target_pj];
            (f64::from(q.safe_x0 + q.safe_x1) * 0.5, f64::from(q.sy_i))
        };
        let score_fn = |nx: f64, ny: f64, ndj: bool, non_plat: bool, nd: usize, sm_pen: u16| -> f32 {
            let plat_bonus = if !ndj && non_plat { 20.0 } else { 0.0 };
            let smooth_cost = (sm_pen as f32) * 1.2;
            if use_direct_xy || opt_field.is_none() {
                let d_eucl = ((nx - tx).abs() * 1.5 + (ny - ty).abs() * 1.2) as f32;
                -d_eucl * 2.0 + if ndj && d_eucl > 40.0 { 60.0 } else { 0.0 } + plat_bonus - (nd as f32) * 0.25 - smooth_cost
            } else {
                let d_field = self.sample_opt4(opt_field.unwrap(), nx, ny);
                -d_field * 2.0 + if ndj && d_field > 40.0 { 45.0 } else { 0.0 } + plat_bonus - (nd as f32) * 0.25 - smooth_cost
            }
        };

        let mut nodes: Vec<SurrogateNode> = Vec::with_capacity(4096);
        let mut roots_of: Vec<usize> = Vec::with_capacity(4096);
        let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
        let mut vis: HashSet<u64> = HashSet::with_capacity(16384);

        for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
            let son_plat = self.is_touching_plat(gm8_round(sx), gm8_round(sy));
            let k = Self::pack_key(sx, sy, sv, sdj, sjh, sgr, son_plat);
            if vis.insert(k) {
                let idx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: u32::MAX, mask: 0, d: 0, x: sx, y: sy, v: sv, dj: sdj, jh: sjh, gr: sgr, on_plat: son_plat, prev_dir: 0, smooth_pen: 0,
                });
                roots_of.push(si_idx);
                let sc = score_fn(sx, sy, sdj, son_plat, 0, 0);
                heap.push(LocalQueueItem {
                    priority: (sc * 100.0) as i64,
                    node_idx: idx,
                });
            }
        }

        let mut exp = 0usize;
        let mut act_buf = [0u16; 18];
        while let Some(item) = heap.pop() {
            if exp >= max_exp {
                break;
            }
            exp += 1;
            let ni = item.node_idx;
            let n = nodes[ni];
            if n.d >= max_depth {
                continue;
            }
            let act_cnt = self.fill_actions(n.gr, n.jh, n.dj, n.v < -1.0, n.on_plat, n.prev_dir, &mut act_buf);
            for ai in 0..act_cnt {
                let m = act_buf[ai];
                let Some((nx, ny, nv, ndj, njh, ngr, non_plat)) = self.sim_step(n.x, n.y, n.v, n.dj, n.jh, m, avoid) else {
                    continue;
                };
                let nd = (n.d as usize) + 1;
                let ix = gm8_round(nx);
                let iy = gm8_round(ny);
                let hit = if target_pj == self.goal_id {
                    self.is_goal_origin_hit(ix, iy)
                } else {
                    let q = &self.exact_plats[target_pj];
                    ngr && iy == q.sy_i && ix >= q.safe_x0 && ix <= q.safe_x1
                };
                if hit {
                    let mut seq = Vec::with_capacity(nd);
                    seq.push(m);
                    let mut cur = ni;
                    let mut root_idx = 0usize;
                    while cur != usize::MAX {
                        let nd_ref = &nodes[cur];
                        if nd_ref.parent == u32::MAX {
                            root_idx = roots_of[cur];
                            break;
                        }
                        seq.push(nd_ref.mask);
                        cur = nd_ref.parent as usize;
                    }
                    seq.reverse();
                    return (Some((root_idx, seq, nx, ny)), exp);
                }
                let k = Self::pack_key(nx, ny, nv, ndj, njh, ngr, non_plat);
                if !vis.insert(k) {
                    continue;
                }
                let ndir = mask_horiz_dir(m);
                let next_dir = if ndir != 0 { ndir } else { n.prev_dir };
                let mut step_pen: u16 = 0;
                if n.prev_dir != 0 && ndir != 0 && ndir != n.prev_dir {
                    step_pen += 5;
                } else if n.prev_dir == 0 && ndir != 0 {
                    step_pen += 1;
                }
                if (m & (MASK_JUMP_TAP | MASK_JUMP_CACTUS)) != 0 {
                    step_pen += 1;
                }
                let new_sm_pen = n.smooth_pen.saturating_add(step_pen);
                let sc = score_fn(nx, ny, ndj, non_plat, nd, new_sm_pen);
                let cidx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: ni as u32,
                    mask: m,
                    d: nd as u8,
                    x: nx,
                    y: ny,
                    v: nv,
                    dj: ndj,
                    jh: njh,
                    gr: ngr,
                    on_plat: non_plat,
                    prev_dir: next_dir,
                    smooth_pen: new_sm_pen,
                });
                roots_of.push(0);
                heap.push(LocalQueueItem {
                    priority: (sc * 100.0) as i64,
                    node_idx: cidx,
                });
            }
        }
        (None, exp)
    }

    fn fast_astar_1px(
        &self,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        dist1: &[u16],
        w_h: f32,
        w_g: f32,
        max_exp: usize,
        max_depth: u8,
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        Self::run_astar_core(
            &self.phys,
            self.rw,
            self.rh,
            self.pw,
            self.rel,
            &self.solid_pref,
            &self.hazard_pref,
            &self.plat_pref,
            &self.static_platforms,
            &self.exact_plats,
            self.goal_id,
            &self.goal_bboxes,
            init_states,
            target_pj,
            dist1,
            w_h,
            w_g,
            max_exp,
            max_depth,
            avoid,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn run_astar_core(
        phys: &SurrogatePhysics,
        rw: i32,
        rh: i32,
        pw: usize,
        rel: [i32; 4],
        solid_pref: &[u32],
        hazard_pref: &[u32],
        plat_pref: &[u32],
        static_platforms: &[[i32; 4]],
        exact_plats: &[ExactPlat],
        goal_id: usize,
        goal_bboxes: &[[i32; 4]],
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        dist1: &[u16],
        w_h: f32,
        w_g: f32,
        max_exp: usize,
        max_depth: u8,
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        if init_states.is_empty() {
            return (None, 0);
        }
        let rw_u = rw as usize;
        let plat_opt = if plat_pref.is_empty() { None } else { Some(plat_pref) };
        let lookup_d1 = |x: f64, y: f64| -> u16 {
            let ix = gm8_round(x).clamp(0, rw - 1) as usize;
            let iy = gm8_round(y).clamp(0, rh - 1) as usize;
            dist1[iy * rw_u + ix]
        };
        let score_fn = |nx: f64, ny: f64, ndj: bool, non_plat: bool, nd: usize, sm_pen: u16| -> f32 {
            let d1 = lookup_d1(nx, ny);
            let d1_f = if d1 == u16::MAX { 9999.0 } else { f32::from(d1) };
            let plat_bonus = if !ndj && non_plat { 20.0 } else { 0.0 };
            -d1_f * w_h - (nd as f32) * w_g + if ndj && d1 > 28 { 35.0 } else { 0.0 } + plat_bonus - (sm_pen as f32) * 1.2
        };

        let mut nodes: Vec<SurrogateNode> = Vec::with_capacity(8192);
        let mut roots_of: Vec<usize> = Vec::with_capacity(8192);
        let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
        let mut vis: HashSet<u64> = HashSet::with_capacity(32768);

        for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
            let son_plat = plat_opt.is_some_and(|pp| rect_hit_solid(pp, pw, rel, rw, rh, gm8_round(sx), gm8_round(sy) + 1));
            let k = Self::pack_key(sx, sy, sv, sdj, sjh, sgr, son_plat);
            if vis.insert(k) {
                let idx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: u32::MAX, mask: 0, d: 0, x: sx, y: sy, v: sv, dj: sdj, jh: sjh, gr: sgr, on_plat: son_plat, prev_dir: 0, smooth_pen: 0,
                });
                roots_of.push(si_idx);
                let sc = score_fn(sx, sy, sdj, son_plat, 0, 0);
                heap.push(LocalQueueItem {
                    priority: (sc * 100.0) as i64,
                    node_idx: idx,
                });
            }
        }

        let mut exp = 0usize;
        let mut act_buf = [0u16; 18];
        while let Some(item) = heap.pop() {
            if exp >= max_exp {
                break;
            }
            exp += 1;
            let ni = item.node_idx;
            let n = nodes[ni];
            if n.d >= max_depth {
                continue;
            }
            let act_cnt = Self::fill_actions_for_phys(phys, n.gr, n.jh, n.dj, n.v < -1.0, n.on_plat, n.prev_dir, &mut act_buf);
            for ai in 0..act_cnt {
                let m = act_buf[ai];
                let Some((nx, ny, nv, ndj, njh, ngr, non_plat)) = phys.sim_with_params(
                    solid_pref,
                    hazard_pref,
                    plat_opt,
                    static_platforms,
                    pw,
                    rel,
                    rw,
                    rh,
                    n.x,
                    n.y,
                    n.v,
                    n.dj,
                    n.jh,
                    m,
                    avoid,
                ) else {
                    continue;
                };
                let nd = (n.d as usize) + 1;
                let ix = gm8_round(nx);
                let iy = gm8_round(ny);
                let hit = if target_pj == goal_id {
                    let pl = ix + rel[0];
                    let pt = iy + rel[1];
                    let pr = ix + rel[2];
                    let pb = iy + rel[3];
                    goal_bboxes
                        .iter()
                        .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
                } else {
                    let q = &exact_plats[target_pj];
                    ngr && iy == q.sy_i && ix >= q.safe_x0 && ix <= q.safe_x1
                };
                if hit {
                    let mut seq = Vec::with_capacity(nd);
                    seq.push(m);
                    let mut cur = ni;
                    let mut root_idx = 0usize;
                    while cur != usize::MAX {
                        let nd_ref = &nodes[cur];
                        if nd_ref.parent == u32::MAX {
                            root_idx = roots_of[cur];
                            break;
                        }
                        seq.push(nd_ref.mask);
                        cur = nd_ref.parent as usize;
                    }
                    seq.reverse();
                    return (Some((root_idx, seq, nx, ny)), exp);
                }
                let k = Self::pack_key(nx, ny, nv, ndj, njh, ngr, non_plat);
                if !vis.insert(k) {
                    continue;
                }
                let ndir = mask_horiz_dir(m);
                let next_dir = if ndir != 0 { ndir } else { n.prev_dir };
                let mut step_pen: u16 = 0;
                if n.prev_dir != 0 && ndir != 0 && ndir != n.prev_dir {
                    step_pen += 5;
                } else if n.prev_dir == 0 && ndir != 0 {
                    step_pen += 1;
                }
                if (m & (MASK_JUMP_TAP | MASK_JUMP_CACTUS)) != 0 {
                    step_pen += 1;
                }
                let new_sm_pen = n.smooth_pen.saturating_add(step_pen);
                let sc = score_fn(nx, ny, ndj, non_plat, nd, new_sm_pen);
                let cidx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: ni as u32,
                    mask: m,
                    d: nd as u8,
                    x: nx,
                    y: ny,
                    v: nv,
                    dj: ndj,
                    jh: njh,
                    gr: ngr,
                    on_plat: non_plat,
                    prev_dir: next_dir,
                    smooth_pen: new_sm_pen,
                });
                roots_of.push(0);
                heap.push(LocalQueueItem {
                    priority: (sc * 100.0) as i64,
                    node_idx: cidx,
                });
            }
        }
        (None, exp)
    }

    fn shortest_chain(
        &self,
        banned_edges: &HashSet<(usize, usize)>,
        attempt_number: usize,
        avoid_corridor_cells: &HashSet<(i32, i32)>,
        prng: &mut SplitMix64,
    ) -> Option<Vec<(usize, usize)>> {
        let n_nodes = self.exact_plats.len() + 1;
        let mut dist = vec![u64::MAX; n_nodes];
        let mut prev: Vec<Option<usize>> = vec![None; n_nodes];
        dist[self.start_plat] = 0;
        let mut pq: BinaryHeap<std::cmp::Reverse<(u64, usize)>> = BinaryHeap::new();
        pq.push(std::cmp::Reverse((0, self.start_plat)));

        while let Some(std::cmp::Reverse((du, u))) = pq.pop() {
            if du > dist[u] || u == self.goal_id {
                continue;
            }
            for &(v, w) in &self.adj[u] {
                if banned_edges.contains(&(u, v)) {
                    continue;
                }
                let mut eff_w = (w as u64) * 100;
                if attempt_number > 1 {
                    let target_pt = if v == self.goal_id {
                        (self.goal_center.0 as i32, self.goal_center.1 as i32)
                    } else {
                        let pv = &self.exact_plats[v];
                        ((pv.safe_x0 + pv.safe_x1) / 2, pv.sy_i)
                    };
                    if avoid_corridor_cells.contains(&(target_pt.0 / GRID_CELL_PX, target_pt.1 / GRID_CELL_PX)) {
                        eff_w = (eff_w * 5) / 2;
                    }
                    eff_w = eff_w.saturating_add((prng.next_u64() % 350) as u64);
                }
                let nd = du.saturating_add(eff_w.max(1));
                if nd < dist[v] {
                    dist[v] = nd;
                    prev[v] = Some(u);
                    pq.push(std::cmp::Reverse((nd, v)));
                }
            }
        }

        prev[self.goal_id]?;
        let mut chain = Vec::new();
        let mut cur = self.goal_id;
        while let Some(p) = prev[cur] {
            chain.push((p, cur));
            cur = p;
        }
        chain.reverse();
        Some(chain)
    }

    #[allow(clippy::too_many_arguments)]
    fn bridge_leg_real_engine(
        &mut self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        anchor_room: i32,
        cur_snap: &Rc<FastSearchSnapshot>,
        cur_held: u16,
        v: usize,
        budget_ms: u128,
        rollouts_run: &mut usize,
        simulated_frames: &mut u64,
    ) -> Option<(Vec<u16>, f64, f64, f64, bool, bool, u16, FastSearchSnapshot, Vec<ShortcutTrajPoint>)> {
        struct RealBridgeNode {
            snap: Rc<FastSearchSnapshot>,
            parent: u32,
            mask: u16,
            d: u8,
            held: u16,
            x: f64,
            y: f64,
            v: f64,
            dj: bool,
            gr: bool,
            on_plat: bool,
            prev_dir: i8,
        }

        if v != self.goal_id {
            let _ = self.ensure_dist1_plat(v);
        }
        let dist1: &[u16] = if v == self.goal_id {
            &self.dist1_goal
        } else {
            self.dist1_plat_cache.get(&v)?
        };
        let rw_u = self.rw as usize;
        let lookup_d1 = |x: f64, y: f64| -> u16 {
            let ix = gm8_round(x).clamp(0, self.rw - 1) as usize;
            let iy = gm8_round(y).clamp(0, self.rh - 1) as usize;
            dist1[iy * rw_u + ix]
        };

        cur_snap.restore(game);
        let si0 = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
        let ix0 = gm8_round(si0.x);
        let iy0 = gm8_round(si0.y);
        let dj0 = si0.djump.unwrap_or(1.0) > 0.0;
        let jh0 = (cur_held & MASK_JUMP) != 0;
        let gr0 = self.is_grounded_at(ix0, iy0, si0.vspeed);
        let op0 = self.is_touching_plat(ix0, iy0);

        let mut nodes: Vec<RealBridgeNode> = Vec::with_capacity(1280);
        let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
        let mut vis: HashSet<u64> = HashSet::with_capacity(4096);

        let k0 = Self::pack_key(si0.x, si0.y, si0.vspeed, dj0, jh0, gr0, op0);
        vis.insert(k0);
        nodes.push(RealBridgeNode {
            snap: Rc::clone(cur_snap),
            parent: u32::MAX,
            mask: 0,
            d: 0,
            held: cur_held,
            x: si0.x,
            y: si0.y,
            v: si0.vspeed,
            dj: dj0,
            gr: gr0,
            on_plat: op0,
            prev_dir: 0,
        });
        let d0 = lookup_d1(si0.x, si0.y);
        let d0_f = if d0 == u16::MAX { 9999.0 } else { f32::from(d0) };
        heap.push(LocalQueueItem {
            priority: ((-d0_f * 1.5) * 100.0) as i64,
            node_idx: 0,
        });

        let mut exp = 0usize;
        let mut frames_sim = 0u64;
        let mut act_buf = [0u16; 18];
        let t_bridge = Instant::now();
        while let Some(item) = heap.pop() {
            if exp >= 1_200 || t_bridge.elapsed().as_millis() >= budget_ms {
                break;
            }
            exp += 1;
            let ni = item.node_idx;
            let (snap, d, held, x, y, v_cur, dj, gr, op, pdir) = {
                let n = &nodes[ni];
                (Rc::clone(&n.snap), n.d, n.held, n.x, n.y, n.v, n.dj, n.gr, n.on_plat, n.prev_dir)
            };
            if d >= 220 {
                continue;
            }
            let jh = (held & MASK_JUMP) != 0;
            let act_cnt = self.fill_actions(gr, jh, dj, v_cur < -1.0, op, pdir, &mut act_buf);
            for ai in 0..act_cnt {
                let m = act_buf[ai];
                snap.restore(game);
                let (fr, nh) = build_frame_from_mask(held, m, vks, mouse_pos);
                frames_sim += 1;
                if !step_sim_frame(game, &fr) {
                    continue;
                }
                if game.room.id != anchor_room {
                    if v == self.goal_id {
                        let snap_end = FastSearchSnapshot::capture(game);
                        let mut leg_seq = Vec::with_capacity((d as usize) + 1);
                        let mut leg_pts = Vec::with_capacity((d as usize) + 1);
                        leg_seq.push(m);
                        leg_pts.push(ShortcutTrajPoint {
                            room_id: anchor_room,
                            x: x as f32,
                            y: y as f32,
                            is_jump: (m & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0 || ((m & MASK_JUMP) != 0 && !jh),
                            is_shoot: false,
                            is_mechanic: false,
                        });
                        let mut cur = ni;
                        while cur != usize::MAX {
                            let nd_ref = &nodes[cur];
                            if nd_ref.parent == u32::MAX {
                                break;
                            }
                            let p_jh = (nodes[nd_ref.parent as usize].held & MASK_JUMP) != 0;
                            leg_seq.push(nd_ref.mask);
                            leg_pts.push(ShortcutTrajPoint {
                                room_id: anchor_room,
                                x: nd_ref.x as f32,
                                y: nd_ref.y as f32,
                                is_jump: (nd_ref.mask & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0
                                    || ((nd_ref.mask & MASK_JUMP) != 0 && !p_jh),
                                is_shoot: false,
                                is_mechanic: false,
                            });
                            cur = nd_ref.parent as usize;
                        }
                        leg_seq.reverse();
                        leg_pts.reverse();
                        *rollouts_run += 1;
                        *simulated_frames += frames_sim;
                        return Some((leg_seq, x, y, 0.0, false, (nh & MASK_JUMP) != 0, nh, snap_end, leg_pts));
                    }
                    continue;
                }
                if has_death_obj_only(game, &analysis.death_obj_flags) {
                    continue;
                }
                let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                    continue;
                };
                let ix = gm8_round(si.x);
                let iy = gm8_round(si.y);
                let ndj = si.djump.unwrap_or(1.0) > 0.0;
                let njh = (nh & MASK_JUMP) != 0;
                let ngr = self.is_grounded_at(ix, iy, si.vspeed);
                let nop = self.is_touching_plat(ix, iy);
                let nd = (d as usize) + 1;

                let hit = if v == self.goal_id {
                    self.is_goal_bbox_hit(si.bbox)
                } else {
                    let pv = self.exact_plats[v];
                    ngr && iy == pv.sy_i && ix >= pv.safe_x0 && ix <= pv.safe_x1
                };
                if hit {
                    let snap_end = FastSearchSnapshot::capture(game);
                    let mut leg_seq = Vec::with_capacity(nd);
                    let mut leg_pts = Vec::with_capacity(nd);
                    leg_seq.push(m);
                    leg_pts.push(ShortcutTrajPoint {
                        room_id: anchor_room,
                        x: si.x as f32,
                        y: si.y as f32,
                        is_jump: (m & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0 || ((m & MASK_JUMP) != 0 && !jh),
                        is_shoot: false,
                        is_mechanic: false,
                    });
                    let mut cur = ni;
                    while cur != usize::MAX {
                        let nd_ref = &nodes[cur];
                        if nd_ref.parent == u32::MAX {
                            break;
                        }
                        let p_jh = (nodes[nd_ref.parent as usize].held & MASK_JUMP) != 0;
                        leg_seq.push(nd_ref.mask);
                        leg_pts.push(ShortcutTrajPoint {
                            room_id: anchor_room,
                            x: nd_ref.x as f32,
                            y: nd_ref.y as f32,
                            is_jump: (nd_ref.mask & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0
                                || ((nd_ref.mask & MASK_JUMP) != 0 && !p_jh),
                            is_shoot: false,
                            is_mechanic: false,
                        });
                        cur = nd_ref.parent as usize;
                    }
                    leg_seq.reverse();
                    leg_pts.reverse();
                    *rollouts_run += 1;
                    *simulated_frames += frames_sim;
                    return Some((leg_seq, si.x, si.y, si.vspeed, ndj, njh, nh, snap_end, leg_pts));
                }

                let k = Self::pack_key(si.x, si.y, si.vspeed, ndj, njh, ngr, nop);
                if !vis.insert(k) {
                    continue;
                }
                let d1 = lookup_d1(si.x, si.y);
                let d1_f = if d1 == u16::MAX { 9999.0 } else { f32::from(d1) };
                let ndir = mask_horiz_dir(m);
                let next_dir = if ndir != 0 { ndir } else { pdir };
                let mut rev_pen = 0.0f32;
                if pdir != 0 && ndir != 0 && ndir != pdir {
                    rev_pen = 3.0;
                }
                let sc = -d1_f * 1.5 - (nd as f32) * 3.0 + if ndj && d1 > 28 { 35.0 } else { 0.0 } - rev_pen;
                let cidx = nodes.len();
                nodes.push(RealBridgeNode {
                    snap: Rc::new(FastSearchSnapshot::capture(game)),
                    parent: ni as u32,
                    mask: m,
                    d: nd as u8,
                    held: nh,
                    x: si.x,
                    y: si.y,
                    v: si.vspeed,
                    dj: ndj,
                    gr: ngr,
                    on_plat: nop,
                    prev_dir: next_dir,
                });
                heap.push(LocalQueueItem {
                    priority: (sc * 100.0) as i64,
                    node_idx: cidx,
                });
            }
        }
        *rollouts_run += 1;
        *simulated_frames += frames_sim;
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn try_replay_smoothed_leg(
        &self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        anchor_room: i32,
        cur_snap: &FastSearchSnapshot,
        cur_held: u16,
        v: usize,
        cand: &[u16],
        target_end_x: f64,
    ) -> Option<(Vec<u16>, f64, f64, f64, bool, bool, u16, FastSearchSnapshot, Vec<ShortcutTrajPoint>)> {
        cur_snap.restore(game);
        let mut h = cur_held;
        let mut leg_pts = Vec::with_capacity(cand.len());
        let mut last_alive = (self.root_x, self.root_y);
        for (fi, &m) in cand.iter().enumerate() {
            let prev_h = h;
            let (fr, nh) = build_frame_from_mask(h, m, vks, mouse_pos);
            h = nh;
            if !step_sim_frame(game, &fr) {
                return None;
            }
            let is_jump = (m & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0
                || ((m & MASK_JUMP) != 0 && (prev_h & MASK_JUMP) == 0);
            if game.room.id != anchor_room {
                if v != self.goal_id || has_death_obj_only(game, &analysis.death_obj_flags) {
                    return None;
                }
                leg_pts.push(ShortcutTrajPoint {
                    room_id: anchor_room,
                    x: last_alive.0 as f32,
                    y: last_alive.1 as f32,
                    is_jump,
                    is_shoot: false,
                    is_mechanic: false,
                });
                let snap_end = FastSearchSnapshot::capture(game);
                return Some((
                    cand[..=fi].to_vec(),
                    last_alive.0,
                    last_alive.1,
                    0.0,
                    false,
                    (h & MASK_JUMP) != 0,
                    h,
                    snap_end,
                    leg_pts,
                ));
            }
            if has_death_obj_only(game, &analysis.death_obj_flags) {
                return None;
            }
            let si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
            last_alive = (si.x, si.y);
            leg_pts.push(ShortcutTrajPoint {
                room_id: anchor_room,
                x: si.x as f32,
                y: si.y as f32,
                is_jump,
                is_shoot: false,
                is_mechanic: false,
            });
            if v == self.goal_id && self.is_goal_bbox_hit(si.bbox) {
                let snap_end = FastSearchSnapshot::capture(game);
                return Some((
                    cand[..=fi].to_vec(),
                    si.x,
                    si.y,
                    si.vspeed,
                    si.djump.unwrap_or(0.0) > 0.0,
                    (h & MASK_JUMP) != 0,
                    h,
                    snap_end,
                    leg_pts,
                ));
            }
            if fi + 1 == cand.len() {
                if v == self.goal_id {
                    return None;
                }
                let pv = self.exact_plats[v];
                let ix = gm8_round(si.x);
                let iy = gm8_round(si.y);
                let gr = self.is_grounded_at(ix, iy, si.vspeed);
                if !gr || iy != pv.sy_i || ix < pv.safe_x0 || ix > pv.safe_x1 || (si.x - target_end_x).abs() > 0.6 {
                    return None;
                }
                let snap_end = FastSearchSnapshot::capture(game);
                return Some((
                    cand.to_vec(),
                    si.x,
                    si.y,
                    si.vspeed,
                    si.djump.unwrap_or(1.0) > 0.0,
                    (h & MASK_JUMP) != 0,
                    h,
                    snap_end,
                    leg_pts,
                ));
            }
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn smooth_leg_real_engine(
        &self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        anchor_room: i32,
        cur_snap: &FastSearchSnapshot,
        cur_held: u16,
        v: usize,
        best: (Vec<u16>, f64, f64, f64, bool, bool, u16, FastSearchSnapshot, Vec<ShortcutTrajPoint>),
    ) -> (Vec<u16>, f64, f64, f64, bool, bool, u16, FastSearchSnapshot, Vec<ShortcutTrajPoint>) {
        let target_end_x = best.1;
        let (init_steps, init_tail) = (best.0, (best.1, best.2, best.3, best.4, best.5, best.6, best.7, best.8));
        let (final_steps, final_tail) = smooth_steps_with_oracle(&init_steps, init_tail, 50, |cand| {
            let res = self.try_replay_smoothed_leg(
                game,
                classifier,
                record_settings,
                analysis,
                vks,
                mouse_pos,
                anchor_room,
                cur_snap,
                cur_held,
                v,
                cand,
                target_end_x,
            )?;
            Some((res.0, (res.1, res.2, res.3, res.4, res.5, res.6, res.7, res.8)))
        });
        (
            final_steps,
            final_tail.0,
            final_tail.1,
            final_tail.2,
            final_tail.3,
            final_tail.4,
            final_tail.5,
            final_tail.6,
            final_tail.7,
        )
    }

    fn smooth_leg_surrogate(
        &self,
        cur_x: f64,
        cur_y: f64,
        cur_v: f64,
        cur_dj: bool,
        cur_jh: bool,
        v: usize,
        leg_seq: &[u16],
        avoid: Option<&HashSet<(i32, i32)>>,
    ) -> Vec<u16> {
        if leg_seq.len() < 3 {
            return leg_seq.to_vec();
        }
        let mut sx = cur_x;
        let mut sy = cur_y;
        let mut sv = cur_v;
        let mut sdj = cur_dj;
        let mut sjh = cur_jh;
        let mut landed_orig = false;
        for (fi, &m) in leg_seq.iter().enumerate() {
            let Some((nx, ny, nv, ndj, njh, ngr, _)) = self.sim_step(sx, sy, sv, sdj, sjh, m, avoid) else {
                return leg_seq.to_vec();
            };
            sx = nx;
            sy = ny;
            sv = nv;
            sdj = ndj;
            sjh = njh;
            if v == self.goal_id && self.is_goal_origin_hit(gm8_round(sx), gm8_round(sy)) {
                landed_orig = true;
                break;
            }
            if fi + 1 == leg_seq.len() && v != self.goal_id {
                let pv = self.exact_plats[v];
                let ix = gm8_round(sx);
                let iy = gm8_round(sy);
                if ngr && iy == pv.sy_i && ix >= pv.safe_x0 && ix <= pv.safe_x1 {
                    landed_orig = true;
                }
            }
        }
        if !landed_orig {
            return leg_seq.to_vec();
        }
        let target_end_x = sx;
        let (smoothed, _) = smooth_steps_with_oracle(leg_seq, (), 12, |cand| {
            let mut x = cur_x;
            let mut y = cur_y;
            let mut vel = cur_v;
            let mut dj = cur_dj;
            let mut jh = cur_jh;
            for (fi, &m) in cand.iter().enumerate() {
                let (nx, ny, nv, ndj, njh, ngr, _) = self.sim_step(x, y, vel, dj, jh, m, avoid)?;
                x = nx;
                y = ny;
                vel = nv;
                dj = ndj;
                jh = njh;
                let ix = gm8_round(x);
                let iy = gm8_round(y);
                if v == self.goal_id {
                    if self.is_goal_origin_hit(ix, iy) {
                        return Some((cand[..=fi].to_vec(), ()));
                    }
                } else if fi + 1 == cand.len() {
                    let pv = self.exact_plats[v];
                    if ngr && iy == pv.sy_i && ix >= pv.safe_x0 && ix <= pv.safe_x1 && (x - target_end_x).abs() <= 0.6 {
                        return Some((cand.to_vec(), ()));
                    }
                    return None;
                }
            }
            None
        });
        smoothed
    }

    fn insert_edge(adj: &mut [Vec<(usize, usize)>], u: usize, v: usize, w: usize) {
        if let Some(pos) = adj[u].iter().position(|&(to, _)| to == v) {
            if w < adj[u][pos].1 {
                adj[u][pos].1 = w;
            }
        } else {
            adj[u].push((v, w));
        }
    }

    fn make_stitching_phase(&self, pass: u8) -> SurrogatePhase {
        SurrogatePhase::Stitching {
            pass,
            chain: Vec::new(),
            leg_idx: 0,
            cur_snap: Rc::clone(&self.root_snap),
            cur_x: self.root_x,
            cur_y: self.root_y,
            cur_v: self.root_v,
            cur_dj: self.root_dj,
            cur_jh: self.root_jh,
            cur_held: self.root_held,
            full_seq: Vec::new(),
            chain_retries: 0,
        }
    }

    fn make_pass1_phase(&self) -> SurrogatePhase {
        let n_plats = self.exact_plats.len();
        let mut frontier = BinaryHeap::new();
        let mut frontier_seen = vec![false; n_plats];
        let mut q = VecDeque::new();
        frontier_seen[self.start_plat] = true;
        q.push_back(self.start_plat);
        frontier.push(PlatQueueItem {
            neg_dist: -i32::from(self.min_dist1_goal[self.start_plat].min(30_000)),
            pi: self.start_plat,
        });
        while let Some(u) = q.pop_front() {
            for &(v, _) in &self.adj[u] {
                if v < n_plats && !self.banned_edges.contains(&(u, v)) && !frontier_seen[v] {
                    frontier_seen[v] = true;
                    q.push_back(v);
                    frontier.push(PlatQueueItem {
                        neg_dist: -i32::from(self.min_dist1_goal[v].min(30_000)),
                        pi: v,
                    });
                }
            }
        }
        SurrogatePhase::BuildGraph {
            pass: 1,
            frontier,
            frontier_seen,
            expanded: vec![false; n_plats],
            cur_pi: None,
            cand_neighbors: Vec::new(),
            cand_idx: 0,
            goal_tried_pass: vec![false; n_plats],
            found_any_goal_edge: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tick(
        &mut self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        initial_mouse_pos: (i32, i32),
        anchor_room: i32,
        attempt_number: usize,
        avoid_corridor_cells: &HashSet<(i32, i32)>,
        best_candidate: &mut Option<CompleteCandidate>,
        best_frontier_heur: &mut f32,
        best_landmark_dots: &mut Vec<(i32, f32, f32)>,
        live_trail: &mut Vec<ShortcutTrajPoint>,
        rollouts_run: &mut usize,
        simulated_frames: &mut u64,
        prng: &mut SplitMix64,
        slice_start: Instant,
        budget_us: u64,
        lang: Language,
    ) -> SurrogateTickResult {
        loop {
            if slice_start.elapsed().as_micros() >= u128::from(budget_us) {
                return SurrogateTickResult::Continue;
            }

            let step_action = match &mut self.phase {
                SurrogatePhase::Exhausted => return SurrogateTickResult::Exhausted,
                SurrogatePhase::BuildGraph { .. } => 0u8,
                SurrogatePhase::Stitching { .. } => 1u8,
            };

            if step_action == 0 {
                // Take cur_pi or pop next frontier platform
                let (pass, popped_opt) = match &mut self.phase {
                    SurrogatePhase::BuildGraph { pass, cur_pi, frontier, .. } => {
                        if let Some(pi) = *cur_pi {
                            (*pass, Some((pi, false)))
                        } else if let Some(item) = frontier.pop() {
                            *cur_pi = Some(item.pi);
                            (*pass, Some((item.pi, true)))
                        } else {
                            (*pass, None)
                        }
                    },
                    _ => unreachable!(),
                };

                let Some((pi, just_popped)) = popped_opt else {
                    // Frontier exhausted for current pass
                    let has_chain = self
                        .shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                        .is_some();
                    if pass >= 1 {
                        self.pass1_completed = true;
                    }
                    if has_chain {
                        self.phase = self.make_stitching_phase(pass);
                        continue;
                    }
                    if pass == 0 {
                        self.phase = self.make_pass1_phase();
                        continue;
                    }
                    self.phase = SurrogatePhase::Exhausted;
                    return SurrogateTickResult::Exhausted;
                };

                if just_popped {
                    // Build sorted candidate neighbor list for `pi`
                    let p = self.exact_plats[pi];
                    let n_plats = self.exact_plats.len();
                    let mut raw_cands = Vec::new();
                    for pj in 0..n_plats {
                        if pj == pi
                            || self.banned_edges.contains(&(pi, pj))
                            || self.adj[pi].iter().any(|&(to, _)| to == pj)
                        {
                            continue;
                        }
                        let q = self.exact_plats[pj];
                        let has_plat = self.has_platform_between(p, q);
                        let long_drop = q.y > p.y + 120;
                        let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                        let max_dx = if has_plat { 480 } else { 260 };
                        let max_up = if has_plat { 320 } else { 165 };
                        let max_opt = if has_plat || long_drop { 950.0 } else { 700.0 };
                        if dx_gap > max_dx || p.y - q.y > max_up {
                            continue;
                        }
                        let mut min_opt = 9999.0f32;
                        {
                            let _ = self.ensure_opt_field(pj);
                            let field = self.opt_fields[pj].as_ref().unwrap();
                            for x in p.safe_x0..=p.safe_x1 {
                                min_opt = min_opt.min(self.sample_opt4(field, f64::from(x), f64::from(p.sy_i)));
                            }
                        }
                        if min_opt < max_opt {
                            raw_cands.push((min_opt, pj));
                        }
                    }
                    raw_cands.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    if let SurrogatePhase::BuildGraph { cand_neighbors, cand_idx, expanded, .. } = &mut self.phase {
                        expanded[pi] = true;
                        *cand_neighbors = raw_cands;
                        *cand_idx = 0;
                    }
                }

                // 1. Check direct goal reachability from `pi` if close enough and not yet tried on this pass
                let try_goal = match &mut self.phase {
                    SurrogatePhase::BuildGraph { goal_tried_pass, .. } => {
                        if !goal_tried_pass[pi]
                            && self.min_dist1_goal[pi] < 1_000
                            && !self.banned_edges.contains(&(pi, self.goal_id))
                        {
                            goal_tried_pass[pi] = true;
                            true
                        } else {
                            false
                        }
                    },
                    _ => false,
                };
                if try_goal {
                    let starts = self.starts_for_ep(pi, 0);
                    let sy = f64::from(self.exact_plats[pi].y) - self.stand_y_off;
                    let init: Vec<(f64, f64, f64, bool, bool, bool)> =
                        starts.iter().map(|&sx| (sx, sy, 0.0, true, false, true)).collect();
                    let goal_depth = if self.min_dist1_goal[pi] >= 500 { 220 } else { 160 };
                    let (mut win, mut exp) = self.fast_astar_1px(
                        &init,
                        self.goal_id,
                        &self.dist1_goal,
                        1.5,
                        3.0,
                        if pass == 0 { 60_000 } else { 350_000 },
                        goal_depth,
                        None,
                    );
                    if win.is_none() && pass >= 1 {
                        let (w2, e2) = self.fast_astar_1px(
                            &init,
                            self.goal_id,
                            &self.dist1_goal,
                            1.0,
                            3.0,
                            500_000,
                            goal_depth,
                            None,
                        );
                        win = w2;
                        exp += e2;
                    }
                    *rollouts_run += 1;
                    *simulated_frames += exp as u64;
                    if let Some((_, seq, _, _)) = win {
                        Self::insert_edge(&mut self.adj, pi, self.goal_id, seq.len());
                        *best_frontier_heur = 0.0;
                        if let SurrogatePhase::BuildGraph { found_any_goal_edge, cur_pi, .. } = &mut self.phase {
                            *found_any_goal_edge = true;
                            *cur_pi = None;
                        }
                        if self
                            .shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                            .is_some()
                        {
                            self.phase = self.make_stitching_phase(pass);
                        }
                        continue;
                    }
                    continue;
                }

                // 2. Test next neighbor candidate (min_opt, pj) for `cur_pi`
                let next_pair = match &mut self.phase {
                    SurrogatePhase::BuildGraph { cand_neighbors, cand_idx, .. } => {
                        if *cand_idx < cand_neighbors.len() {
                            let item = cand_neighbors[*cand_idx];
                            *cand_idx += 1;
                            Some(item)
                        } else {
                            None
                        }
                    },
                    _ => None,
                };

                let Some((min_opt, pj)) = next_pair else {
                    if let SurrogatePhase::BuildGraph { cur_pi, .. } = &mut self.phase {
                        *cur_pi = None;
                    }
                    continue;
                };

                let p = self.exact_plats[pi];
                let q = self.exact_plats[pj];
                let has_plat = self.has_platform_between(p, q);
                let sy = f64::from(p.y) - self.stand_y_off;
                let starts = self.starts_for_ep(pi, 7);
                let init: Vec<(f64, f64, f64, bool, bool, bool)> =
                    starts.iter().map(|&sx| (sx, sy, 0.0, true, false, true)).collect();
                let max_exp = if pass == 0 { 25_000 } else { 60_000 };
                let max_d = if has_plat || q.y > p.y + 160 { 200 } else { 130 };
                let (mut win, mut exp) = self.fast_gbfs_init(
                    &init,
                    pj,
                    self.opt_fields[pj].as_deref(),
                    max_exp,
                    max_d,
                    false,
                    None,
                );
                if win.is_none() && pass >= 1 {
                    let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                    let max_dx2 = if has_plat { 420 } else { 220 };
                    let max_up2 = if has_plat { 280 } else { 155 };
                    let max_opt2 = if has_plat || q.y > p.y + 120 { 900.0 } else { 650.0 };
                    if dx_gap <= max_dx2 && p.y - q.y <= max_up2 && min_opt < max_opt2 {
                        let (w2, e2) = self.fast_gbfs_init(&init, pj, None, 40_000, max_d, true, None);
                        win = w2;
                        exp += e2;
                    }
                }
                *rollouts_run += 1;
                *simulated_frames += exp as u64;

                if let Some((_, seq, _, _)) = win {
                    Self::insert_edge(&mut self.adj, pi, pj, seq.len());
                    let d1_q = f32::from(self.min_dist1_goal[pj]);
                    if d1_q < *best_frontier_heur {
                        *best_frontier_heur = d1_q;
                    }
                    let lm = (
                        anchor_room,
                        ((q.safe_x0 + q.safe_x1) as f32) * 0.5,
                        q.sy_i as f32,
                    );
                    if !best_landmark_dots.iter().any(|&(r, x, y)| r == lm.0 && (x - lm.1).abs() < 4.0 && (y - lm.2).abs() < 4.0) {
                        best_landmark_dots.push(lm);
                    }
                    if let SurrogatePhase::BuildGraph { frontier, frontier_seen, .. } = &mut self.phase {
                        if !frontier_seen[pj] {
                            frontier_seen[pj] = true;
                            frontier.push(PlatQueueItem {
                                neg_dist: -i32::from(self.min_dist1_goal[pj].min(30_000)),
                                pi: pj,
                            });
                        }
                    }
                    if self
                        .shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                        .is_some()
                    {
                        self.phase = self.make_stitching_phase(pass);
                    }
                }
                continue;
            }

            // Phase == Stitching
            let (_pass, need_chain, chain_retries) = match &self.phase {
                SurrogatePhase::Stitching { pass, chain, chain_retries, .. } => (*pass, chain.is_empty(), *chain_retries),
                _ => unreachable!(),
            };

            if need_chain {
                let chain_opt = if chain_retries < 8 {
                    self.shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                } else {
                    None
                };
                if let Some(new_chain) = chain_opt {
                    #[cfg(test)]
                    println!(
                        "SURROGATE STITCH CHAIN (retry={}, {} hops): {:?}",
                        chain_retries,
                        new_chain.len(),
                        new_chain
                    );
                    if let SurrogatePhase::Stitching {
                        chain,
                        leg_idx,
                        cur_snap,
                        cur_x,
                        cur_y,
                        cur_v,
                        cur_dj,
                        cur_jh,
                        cur_held,
                        full_seq,
                        ..
                    } = &mut self.phase
                    {
                        *chain = new_chain;
                        *leg_idx = 0;
                        *cur_snap = Rc::clone(&self.root_snap);
                        *cur_x = self.root_x;
                        *cur_y = self.root_y;
                        *cur_v = self.root_v;
                        *cur_dj = self.root_dj;
                        *cur_jh = self.root_jh;
                        *cur_held = self.root_held;
                        full_seq.clear();
                        live_trail.clear();
                        live_trail.push(ShortcutTrajPoint {
                            room_id: anchor_room,
                            x: self.root_x as f32,
                            y: self.root_y as f32,
                            is_jump: false,
                            is_shoot: false,
                            is_mechanic: false,
                        });
                    }
                    continue;
                }
                // No valid chain right now: resume BuildGraph Pass 1 if not yet completed, else Exhausted
                if !self.pass1_completed {
                    self.phase = self.make_pass1_phase();
                    continue;
                }
                self.phase = SurrogatePhase::Exhausted;
                return SurrogateTickResult::Exhausted;
            }

            // Extract current leg parameters
            let (u, v, cur_snap, cur_x, cur_y, cur_v, cur_dj, cur_jh, cur_held, finished_legs) = match &self.phase {
                SurrogatePhase::Stitching {
                    chain,
                    leg_idx,
                    cur_snap,
                    cur_x,
                    cur_y,
                    cur_v,
                    cur_dj,
                    cur_jh,
                    cur_held,
                    ..
                } => {
                    if *leg_idx >= chain.len() {
                        (0, 0, Rc::clone(cur_snap), *cur_x, *cur_y, *cur_v, *cur_dj, *cur_jh, *cur_held, true)
                    } else {
                        let (uu, vv) = chain[*leg_idx];
                        (uu, vv, Rc::clone(cur_snap), *cur_x, *cur_y, *cur_v, *cur_dj, *cur_jh, *cur_held, false)
                    }
                },
                _ => unreachable!(),
            };

            if finished_legs {
                let full_seq = match &self.phase {
                    SurrogatePhase::Stitching { full_seq, .. } => full_seq.clone(),
                    _ => Vec::new(),
                };
                if full_seq.is_empty() {
                    self.phase = SurrogatePhase::Exhausted;
                    return SurrogateTickResult::Exhausted;
                }
                let reach_room = game.room.id;
                let goal_label = if reach_room != anchor_room {
                    self.default_goal_label.clone()
                } else {
                    check_goal_in_same_room(
                        game,
                        classifier,
                        record_settings.player_mask_override,
                        analysis,
                        self.goal_mode,
                        lang,
                    )
                    .unwrap_or_else(|| self.default_goal_label.clone())
                };
                let phash = hash_steps(&full_seq);
                *best_candidate = Some(CompleteCandidate {
                    node_idx: 0,
                    extra_frames: full_seq.clone(),
                    total_frames: full_seq.len(),
                    min_hazard_px: None,
                    goal_label,
                    reach_room,
                    path_hash: phash,
                });
                return SurrogateTickResult::Solved;
            }

            // Stitch ONE leg (u -> v) using real-engine walkable initial states + up to 5 avoidance retries
            let pu = self.exact_plats[u];
            let mut init_states: Vec<(f64, f64, f64, bool, bool, bool)> = Vec::new();
            let mut walk_seqs: Vec<Vec<u16>> = Vec::new();
            init_states.push((cur_x, cur_y, cur_v, cur_dj, cur_jh, true));
            walk_seqs.push(Vec::new());

            // 1 idle settle option if Jump is held or vspeed nonzero
            cur_snap.restore(game);
            {
                let mut hw = cur_held;
                let (fr, nh) = build_frame_from_mask(hw, 0, vks, initial_mouse_pos);
                hw = nh;
                if step_sim_frame(game, &fr) && game.room.id == anchor_room && !has_death_obj_only(game, &analysis.death_obj_flags) {
                    if let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) {
                        let ix = gm8_round(si.x);
                        let iy = gm8_round(si.y);
                        if self.is_grounded_at(ix, iy, si.vspeed) && iy == pu.sy_i && ix >= pu.safe_x0 && ix <= pu.safe_x1 {
                            init_states.push((
                                si.x,
                                si.y,
                                si.vspeed,
                                si.djump.unwrap_or(1.0) > 0.0,
                                (hw & MASK_JUMP) != 0,
                                true,
                            ));
                            walk_seqs.push(vec![0]);
                        }
                    }
                }
            }
            // Real-engine walk left / right states across platform `u`
            for dir_m in [MASK_RIGHT, MASK_LEFT] {
                cur_snap.restore(game);
                let mut hw = cur_held;
                let mut wseq = Vec::new();
                let mut prev_ix = gm8_round(cur_x);
                for _ in 0..45 {
                    let (fr, nh) = build_frame_from_mask(hw, dir_m, vks, initial_mouse_pos);
                    hw = nh;
                    if !step_sim_frame(game, &fr) || game.room.id != anchor_room || has_death_obj_only(game, &analysis.death_obj_flags) {
                        break;
                    }
                    let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                        break;
                    };
                    let ix = gm8_round(si.x);
                    let iy = gm8_round(si.y);
                    if !self.is_grounded_at(ix, iy, si.vspeed) || iy != pu.sy_i || ix < pu.safe_x0 || ix > pu.safe_x1 || ix == prev_ix {
                        break;
                    }
                    prev_ix = ix;
                    wseq.push(dir_m);
                    init_states.push((
                        si.x,
                        si.y,
                        si.vspeed,
                        si.djump.unwrap_or(1.0) > 0.0,
                        (hw & MASK_JUMP) != 0,
                        true,
                    ));
                    walk_seqs.push(wseq.clone());
                }
            }

            if v != self.goal_id {
                let _ = self.ensure_opt_field(v);
            }

            let mut leg_avoid: HashSet<(i32, i32)> = HashSet::new();
            let mut verified_leg: Option<(Vec<u16>, f64, f64, f64, bool, bool, u16, FastSearchSnapshot, Vec<ShortcutTrajPoint>)> = None;
            let mut had_surrogate_candidate = false;

            for retry in 0..5usize {
                let av_opt = if leg_avoid.is_empty() { None } else { Some(&leg_avoid) };
                let (win, exp) = if v == self.goal_id {
                    let (mut w, mut e) = self.fast_astar_1px(&init_states, v, &self.dist1_goal, 1.5, 3.0, 350_000, 220, av_opt);
                    if w.is_none() {
                        let (w2, e2) = self.fast_astar_1px(&init_states, v, &self.dist1_goal, 1.0, 3.0, 500_000, 220, av_opt);
                        w = w2;
                        e += e2;
                    }
                    (w, e)
                } else if retry == 0 {
                    let max_d = if v < self.exact_plats.len()
                        && (self.has_platform_between(pu, self.exact_plats[v]) || self.exact_plats[v].y > pu.y + 160)
                    {
                        200
                    } else {
                        140
                    };
                    let (mut w, mut e) = self.fast_gbfs_init(
                        &init_states,
                        v,
                        self.opt_fields[v].as_deref(),
                        150_000,
                        max_d,
                        false,
                        av_opt,
                    );
                    if w.is_none() {
                        let (w2, e2) = self.fast_gbfs_init(&init_states, v, None, 120_000, max_d, true, av_opt);
                        w = w2;
                        e += e2;
                    }
                    (w, e)
                } else {
                    let _ = self.ensure_dist1_plat(v);
                    let dist1_v = self.dist1_plat_cache.get(&v).unwrap();
                    let astar_d = if v < self.exact_plats.len() && self.exact_plats[v].y > pu.y + 160 {
                        200
                    } else {
                        150
                    };
                    let (mut w, mut e) = self.fast_astar_1px(&init_states, v, dist1_v, 1.5, 3.0, 250_000, astar_d, av_opt);
                    if w.is_none() {
                        let (w2, e2) = self.fast_astar_1px(&init_states, v, dist1_v, 1.0, 3.0, 350_000, astar_d, av_opt);
                        w = w2;
                        e += e2;
                    }
                    (w, e)
                };
                *rollouts_run += 1;
                *simulated_frames += exp as u64;

                let Some((ridx, jseq, _, _)) = win else {
                    #[cfg(test)]
                    println!("  STITCH FAIL EP{}->{} retry={}: win=None (exp={})", u, v, retry, exp);
                    if retry == 0 && v != self.goal_id {
                        continue;
                    }
                    break;
                };
                had_surrogate_candidate = true;
                let mut leg_seq = walk_seqs[ridx].clone();
                leg_seq.extend_from_slice(&jseq);
                leg_seq = self.smooth_leg_surrogate(cur_x, cur_y, cur_v, cur_dj, cur_jh, v, &leg_seq, av_opt);

                // Compute surrogate trace for fallback pinpoint + diff diagnostics if real engine diverges
                let mut surr_pts = Vec::with_capacity(leg_seq.len());
                let mut surr_fpts = Vec::with_capacity(leg_seq.len());
                {
                    let mut sx = cur_x;
                    let mut sy = cur_y;
                    let mut sv = cur_v;
                    let mut sdj = cur_dj;
                    let mut sjh = cur_jh;
                    for &m in &leg_seq {
                        if let Some((nx, ny, nv, ndj, njh, _, _)) = self.sim_step(sx, sy, sv, sdj, sjh, m, None) {
                            sx = nx;
                            sy = ny;
                            sv = nv;
                            sdj = ndj;
                            sjh = njh;
                        }
                        surr_pts.push((gm8_round(sx), gm8_round(sy)));
                        surr_fpts.push((sx, sy));
                    }
                }

                // Replay `leg_seq` in REAL GM8 engine
                cur_snap.restore(game);
                let mut h = cur_held;
                let mut died_at: Option<(usize, i32, i32)> = None;
                let mut first_div: Option<(usize, f64, f64, f64, f64)> = None;
                let mut last_alive = (gm8_round(cur_x), gm8_round(cur_y));
                let mut hit_goal_at: Option<usize> = None;
                let mut end_info: Option<(FastStepInfo, bool)> = None;
                let mut leg_pts: Vec<ShortcutTrajPoint> = Vec::with_capacity(leg_seq.len());

                for (fi, &m) in leg_seq.iter().enumerate() {
                    let prev_h = h;
                    let (fr, nh) = build_frame_from_mask(h, m, vks, initial_mouse_pos);
                    h = nh;
                    if !step_sim_frame(game, &fr) {
                        died_at = Some((fi, last_alive.0, last_alive.1));
                        break;
                    }
                    let is_jump = (m & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0
                        || ((m & MASK_JUMP) != 0 && (prev_h & MASK_JUMP) == 0);
                    if game.room.id != anchor_room {
                        hit_goal_at = Some(fi);
                        leg_pts.push(ShortcutTrajPoint {
                            room_id: anchor_room,
                            x: last_alive.0 as f32,
                            y: last_alive.1 as f32,
                            is_jump,
                            is_shoot: false,
                            is_mechanic: false,
                        });
                        break;
                    }
                    if has_death_obj_only(game, &analysis.death_obj_flags) {
                        died_at = Some((fi, last_alive.0, last_alive.1));
                        break;
                    }
                    let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                        died_at = Some((fi, last_alive.0, last_alive.1));
                        break;
                    };
                    if first_div.is_none() {
                        let (sx_f, sy_f) = surr_fpts[fi];
                        if (si.x - sx_f).abs() > 0.5 || (si.y - sy_f).abs() > 0.5 {
                            first_div = Some((fi, si.x, si.y, sx_f, sy_f));
                        }
                    }
                    last_alive = (gm8_round(si.x), gm8_round(si.y));
                    leg_pts.push(ShortcutTrajPoint {
                        room_id: anchor_room,
                        x: si.x as f32,
                        y: si.y as f32,
                        is_jump,
                        is_shoot: false,
                        is_mechanic: false,
                    });
                    if v == self.goal_id && self.is_goal_bbox_hit(si.bbox) {
                        hit_goal_at = Some(fi);
                        let gr = self.is_grounded_at(last_alive.0, last_alive.1, si.vspeed);
                        end_info = Some((si, gr));
                        break;
                    }
                    if fi + 1 == leg_seq.len() {
                        let gr = self.is_grounded_at(last_alive.0, last_alive.1, si.vspeed);
                        end_info = Some((si, gr));
                    }
                }

                if let Some(hfi) = hit_goal_at {
                    leg_seq.truncate(hfi + 1);
                    let snap_end = FastSearchSnapshot::capture(game);
                    let (ex, ey, ev, edj) = end_info
                        .map(|(si, _)| (si.x, si.y, si.vspeed, si.djump.unwrap_or(0.0) > 0.0))
                        .unwrap_or((last_alive.0 as f64, last_alive.1 as f64, 0.0, false));
                    verified_leg = Some((leg_seq, ex, ey, ev, edj, (h & MASK_JUMP) != 0, h, snap_end, leg_pts));
                    break;
                }

                if let Some((fi, rx, ry)) = died_at {
                    #[cfg(test)]
                    println!(
                        "  STITCH FAIL EP{}->{} retry={}: died_at={} ({},{}) surr={:?} div={:?}",
                        u, v, retry, fi, rx, ry, surr_pts[fi.min(surr_pts.len() - 1)], first_div
                    );
                    let (sx, sy) = surr_pts[fi.min(surr_pts.len() - 1)];
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            leg_avoid.insert((rx + dx, ry + dy));
                            leg_avoid.insert((sx + dx, sy + dy));
                        }
                    }
                    continue;
                }

                // Target platform `v` (not goal): verify landed on `exact_plats[v]` (allow up to 2 idle settle frames)
                if v != self.goal_id {
                    let pv = self.exact_plats[v];
                    let mut landed = false;
                    let end_gr = end_info.as_ref().map(|(_, gr)| *gr).unwrap_or(false);
                    let mut final_si_opt = end_info.map(|(si, _)| si);
                    if let Some(ref si) = final_si_opt {
                        let ix = gm8_round(si.x);
                        let iy = gm8_round(si.y);
                        if end_gr && iy == pv.sy_i && ix >= pv.safe_x0 && ix <= pv.safe_x1 {
                            landed = true;
                        } else if ix >= pv.safe_x0 && ix <= pv.safe_x1 && (iy - pv.sy_i).abs() <= 2 && si.vspeed >= -0.2 {
                            for _ in 0..2 {
                                let (fr, nh) = build_frame_from_mask(h, 0, vks, initial_mouse_pos);
                                h = nh;
                                if !step_sim_frame(game, &fr) || game.room.id != anchor_room || has_death_obj_only(game, &analysis.death_obj_flags) {
                                    break;
                                }
                                let Some(si2) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                                    break;
                                };
                                leg_seq.push(0);
                                leg_pts.push(ShortcutTrajPoint {
                                    room_id: anchor_room,
                                    x: si2.x as f32,
                                    y: si2.y as f32,
                                    is_jump: false,
                                    is_shoot: false,
                                    is_mechanic: false,
                                });
                                let ix2 = gm8_round(si2.x);
                                let iy2 = gm8_round(si2.y);
                                let gr2 = self.is_grounded_at(ix2, iy2, si2.vspeed);
                                final_si_opt = Some(si2);
                                if gr2 && iy2 == pv.sy_i && ix2 >= pv.safe_x0 && ix2 <= pv.safe_x1 {
                                    landed = true;
                                    break;
                                }
                            }
                        }
                    }
                    if landed {
                        let si = final_si_opt.unwrap();
                        let snap_end = FastSearchSnapshot::capture(game);
                        verified_leg = Some((
                            leg_seq,
                            si.x,
                            si.y,
                            si.vspeed,
                            si.djump.unwrap_or(1.0) > 0.0,
                            (h & MASK_JUMP) != 0,
                            h,
                            snap_end,
                            leg_pts,
                        ));
                        break;
                    }
                    #[cfg(test)]
                    println!(
                        "  STITCH FAIL EP{}->{} retry={}: landed=false last={:?} target=[{}..{},sy={}] div={:?}",
                        u, v, retry, final_si_opt.as_ref().map(|s| (s.x, s.y, s.vspeed)), pv.safe_x0, pv.safe_x1, pv.sy_i, first_div
                    );
                    // Missed landing platform slightly: avoid terminal surrogate/real region and retry
                    let (sx, sy) = *surr_pts.last().unwrap_or(&(gm8_round(cur_x), gm8_round(cur_y)));
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            leg_avoid.insert((sx + dx, sy + dy));
                            leg_avoid.insert((last_alive.0 + dx, last_alive.1 + dy));
                        }
                    }
                }
            }

            if verified_leg.is_none() && (had_surrogate_candidate || v == self.goal_id) {
                let bridge_budget_ms = if v == self.goal_id { 6_000 } else { 2_500 };
                verified_leg = self.bridge_leg_real_engine(
                    game,
                    classifier,
                    record_settings,
                    analysis,
                    vks,
                    initial_mouse_pos,
                    anchor_room,
                    &cur_snap,
                    cur_held,
                    v,
                    bridge_budget_ms,
                    rollouts_run,
                    simulated_frames,
                );
                #[cfg(test)]
                println!("  STITCH BRIDGE REAL EP{}->{}: ok={}", u, v, verified_leg.is_some());
            }

            if let Some(raw_leg) = verified_leg {
                let (leg_seq, nx, ny, nv, ndj, njh, nh, snap_end, leg_pts) = self.smooth_leg_real_engine(
                    game,
                    classifier,
                    record_settings,
                    analysis,
                    vks,
                    initial_mouse_pos,
                    anchor_room,
                    &cur_snap,
                    cur_held,
                    v,
                    raw_leg,
                );
                let is_goal_leg = v == self.goal_id;
                let leg_len = leg_seq.len();
                #[cfg(test)]
                println!(
                    "  STITCH OK EP{}->{} ({}f) -> ({:.1},{:.1}, v={:.2})",
                    u, v, leg_len, nx, ny, nv
                );
                live_trail.extend(leg_pts);
                if let SurrogatePhase::Stitching {
                    leg_idx,
                    cur_snap,
                    cur_x,
                    cur_y,
                    cur_v,
                    cur_dj,
                    cur_jh,
                    cur_held,
                    full_seq,
                    ..
                } = &mut self.phase
                {
                    full_seq.extend_from_slice(&leg_seq);
                    *cur_snap = Rc::new(snap_end);
                    *cur_x = nx;
                    *cur_y = ny;
                    *cur_v = nv;
                    *cur_dj = ndj;
                    *cur_jh = njh;
                    *cur_held = nh;
                    *leg_idx += 1;
                    if v < self.exact_plats.len() {
                        Self::insert_edge(&mut self.adj, u, v, leg_len);
                        let d1_v = f32::from(self.min_dist1_goal[v]);
                        if d1_v < *best_frontier_heur {
                            *best_frontier_heur = d1_v;
                        }
                    } else if is_goal_leg {
                        *best_frontier_heur = 0.0;
                    }
                }
            } else {
                // Ban edge `(u, v)` and force chain recomputation from root
                self.banned_edges.insert((u, v));
                if let SurrogatePhase::Stitching {
                    chain,
                    chain_retries,
                    ..
                } = &mut self.phase
                {
                    chain.clear();
                    *chain_retries += 1;
                }
            }
        }
    }
}

struct ActiveShortcutSearch {
    surrogate_planner: Option<FastSurrogatePlanner>,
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
    platforms: Vec<PlatformTarget>,
    platform_attempts: HashMap<(i32, i32), u32>,
    drop_in_attempts: HashMap<(i32, i32), u32>,
    platform_best_td: HashMap<(i32, i32), f32>,
    forward_field_cache: HashMap<(usize, usize), Vec<f32>>,
    local_target_cache: HashMap<(i32, i32), Rc<Vec<f32>>>,
    initial_heur_px: f32,
    nodes: Vec<ArchiveNode>,
    archive: HashMap<ArchiveCellKey, ArchiveCell>,
    active_burst: Option<ActiveLocalGbfsBurst>,
    prng: SplitMix64,
    best_candidate: Option<CompleteCandidate>,
    best_frontier_heur: f32,
    best_landmark_dots: Vec<(i32, f32, f32)>,
    live_trail: Vec<ShortcutTrajPoint>,
    rollouts_run: usize,
    simulated_frames: u64,
    polish_remaining: Option<usize>,
    attempt_number: usize,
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

    pub fn landmark_dots(&self) -> &[(i32, f32, f32)] {
        self.active_search
            .as_ref()
            .map(|s| s.best_landmark_dots.as_slice())
            .unwrap_or(&[])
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
                            .insert(((pt.x as i32) / GRID_CELL_PX, (pt.y as i32) / GRID_CELL_PX));
                    }
                }
                if self.avoid_corridor_cells.len() > 320 {
                    self.avoid_corridor_cells.clear();
                    for pt in prev.trajectory.iter().step_by(2) {
                        if pt.room_id == prev.anchor_room {
                            self.avoid_corridor_cells
                                .insert(((pt.x as i32) / GRID_CELL_PX, (pt.y as i32) / GRID_CELL_PX));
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
        let fast_root_snap = Rc::new(FastSearchSnapshot::capture(game));
        let vks = ShortcutVks::resolve();
        let initial_held = read_held_mask_from_game(game, &vks);
        let initial_mouse_pos = (game.input.mouse_x(), game.input.mouse_y());

        let (guidance, fallback_targets) = build_guidance_field(&analysis, self.config.goal_mode);
        let platforms = build_platform_targets(&analysis, &guidance, &fallback_targets);
        let (px, py) = analysis.player_start.unwrap();
        let initial_heur = guidance.heuristic_px(px, py, &fallback_targets, !analysis.mechanics.is_empty());
        let mech_sig = compute_mechanic_sig(game, classifier, &analysis);
        let init_phys = inspect_player_physics(game, classifier, record_settings.player_mask_override);

        let init_grounded = init_phys
            .as_ref()
            .map(|p| p.solid_clear[3] == 0 && p.vspeed.abs() <= 0.1)
            .unwrap_or(true);
        let init_djump = init_phys.as_ref().and_then(|p| p.djump);
        let init_vspeed = init_phys.as_ref().map(|p| p.vspeed).unwrap_or(0.0);

        let root = ArchiveNode {
            parent: None,
            action_frames: Vec::new(),
            end_x: px,
            end_y: py,
            end_room: game.room.id,
        };

        let mut archive = HashMap::new();
        let root_key = archive_key_for(px, py, init_grounded, init_djump.is_some_and(|d| d > 0.0), mech_sig, 0);
        archive.insert(
            root_key,
            ArchiveCell {
                node_idx: 0,
                snap: Rc::clone(&fast_root_snap),
                g_frames: 0,
                heur_px: initial_heur,
                grounded: init_grounded,
                held_mask: initial_held,
                end_x: px,
                end_y: py,
                end_vspeed: init_vspeed,
                end_djump: init_djump,
                mech_sig,
                times_selected: 0,
                children_discovered: 0,
            },
        );

        let prng_seed = (attempt as u64)
            .wrapping_mul(0x517C_C1B7_2722_0A95)
            ^ ((game.room.id as u64) << 16)
            ^ (config.current_frame as u64);

        let surrogate_planner = FastSurrogatePlanner::try_new(
            game,
            &fast_root_snap,
            &analysis,
            self.config.goal_mode,
            classifier,
            record_settings,
            &vks,
            initial_mouse_pos,
            lang,
        );
        let _ = base_snapshot.restore(game);
        game.renderer.set_state(ui_renderer_state);

        self.active_search = Some(ActiveShortcutSearch {
            surrogate_planner,
            base_snapshot,
            anchor_frame: config.current_frame,
            anchor_room: game.room.id,
            room_speed: game.room.speed.max(1),
            initial_mouse_pos,
            vks,
            config: self.config.clone(),
            analysis,
            guidance,
            fallback_targets,
            platforms,
            platform_attempts: HashMap::new(),
            drop_in_attempts: HashMap::new(),
            platform_best_td: HashMap::new(),
            forward_field_cache: HashMap::new(),
            local_target_cache: HashMap::new(),
            initial_heur_px: initial_heur.max(1.0),
            nodes: vec![root],
            archive,
            active_burst: None,
            prng: SplitMix64::new(prng_seed),
            best_candidate: None,
            best_frontier_heur: initial_heur,
            best_landmark_dots: vec![(game.room.id, px as f32, py as f32)],
            live_trail: Vec::new(),
            rollouts_run: 0,
            simulated_frames: 0,
            polish_remaining: None,
            attempt_number: attempt,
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

        classifier.ensure_classified_with(
            game,
            record_settings.player_object_override,
            &record_settings.object_overrides,
            record_settings.revision,
            2,
        );

        let prev_vfs = game.virtual_fs;
        let prev_spec = game.speculative_sim;
        let prev_suppress = game.renderer.set_suppress_draws(true);
        let prev_sup_audio = game.audio.set_suppress_output(true);
        game.virtual_fs = true;
        game.speculative_sim = true;

        let slice_start = Instant::now();
        let mut finished = false;
        let has_mechanics = !search.analysis.mechanics.is_empty();
        let has_moving = search.analysis.moving_hazard_count > 0 || search.analysis.moving_solid_count > 0;
        let start_pos = search.analysis.player_start.unwrap_or((0.0, 0.0));

        loop {
            if slice_start.elapsed().as_micros() >= u128::from(budget_us) {
                break;
            }
            if let Some(planner) = search.surrogate_planner.as_mut() {
                match planner.tick(
                    game,
                    classifier,
                    record_settings,
                    &search.analysis,
                    &search.vks,
                    search.initial_mouse_pos,
                    search.anchor_room,
                    search.attempt_number,
                    &search.avoid_corridor_cells,
                    &mut search.best_candidate,
                    &mut search.best_frontier_heur,
                    &mut search.best_landmark_dots,
                    &mut search.live_trail,
                    &mut search.rollouts_run,
                    &mut search.simulated_frames,
                    &mut search.prng,
                    slice_start,
                    budget_us,
                    lang,
                ) {
                    SurrogateTickResult::Continue => continue,
                    SurrogateTickResult::Solved => {
                        finished = true;
                        break;
                    },
                    SurrogateTickResult::Exhausted => {
                        search.surrogate_planner = None;
                        let _ = search.base_snapshot.restore(game);
                    },
                }
            }
            if let Some(rem) = search.polish_remaining {
                if rem == 0 {
                    finished = true;
                    break;
                }
            }

            // Prepare next Adaptive C-Space Local GBFS burst if needed
            let need_new_burst = search.active_burst.as_ref().map_or(true, |b| {
                (b.open.is_empty() && b.open_fresh.is_empty() && b.open_escape.is_empty())
                    || b.expansions_done >= b.max_expansions
                    || b.target_reached_countdown == Some(0)
            });
            if need_new_burst {
                if let Some(prev) = search.active_burst.take() {
                    if prev.target_reached_countdown.is_none() {
                        let relay_indices = [
                            prev.best_td_node_idx,
                            if prev.best_dj_td_node_idx != prev.best_td_node_idx {
                                prev.best_dj_td_node_idx
                            } else {
                                None
                            },
                        ];
                        for bidx in relay_indices.into_iter().flatten() {
                            let n = &prev.local_nodes[bidx];
                            if !n.grounded && n.depth >= 3 {
                                let tb = if has_moving { ((n.g_frames / 16) % 24) as u8 } else { 0 };
                                let n_dj = n.djump.is_some_and(|d| d > 0.0);
                                let akey = archive_key_for(n.x, n.y, false, n_dj, n.mech_sig, tb);
                                let new_heur = search.guidance.heuristic_px(
                                    n.x,
                                    n.y,
                                    &search.fallback_targets,
                                    has_mechanics,
                                );
                                if akey != prev.source_key
                                    && search.archive.get(&akey).map_or(true, |ex| {
                                        !ex.grounded
                                            && !(n_dj
                                                && ex.times_selected == 0
                                                && n.vspeed > ex.end_vspeed + 1.0
                                                && new_heur >= ex.heur_px - 4.0)
                                            && (new_heur + 0.5 < ex.heur_px
                                                || n.g_frames < ex.g_frames
                                                || (n_dj
                                                    && ex.times_selected > 0
                                                    && n.vspeed + 0.8 < ex.end_vspeed))
                                    })
                                {
                                    let taken = reconstruct_local_steps(&prev.local_nodes, bidx, None);
                                    insert_archive_discovery(
                                        search,
                                        prev.source_key,
                                        prev.cell_node_idx,
                                        akey,
                                        Rc::clone(&n.snap),
                                        taken,
                                        n.g_frames,
                                        new_heur,
                                        false,
                                        n.held_mask,
                                        n.x,
                                        n.y,
                                        n.vspeed,
                                        n.djump,
                                        n.mech_sig,
                                        search.anchor_room,
                                    );
                                }
                            }
                        }
                    }
                    if let Some(pkey) = prev.target_plat_key {
                        if prev.is_drop_in {
                            if prev.expansions_done >= 10 {
                                *search.drop_in_attempts.entry(pkey).or_insert(0) += 1;
                            }
                        } else if prev.started_grounded || prev.expansions_done >= 250 {
                            let burst_td = if prev.target_reached_countdown.is_some() {
                                0.0
                            } else {
                                prev.best_td_val
                            };
                            let best_td = search.platform_best_td.entry(pkey).or_insert(f32::INFINITY);
                            if burst_td < *best_td {
                                *best_td = burst_td;
                            }
                            let att_ref = search.platform_attempts.entry(pkey).or_insert(0);
                            *att_ref += 1;
                            if *att_ref == 3 && *best_td > 85.0 {
                                *att_ref = 4;
                            }
                        }
                    }
                }
                let best_frame_cap = search.best_candidate.as_ref().map(|b| b.total_frames);
                let Some(next_burst) = select_next_gbfs_burst(search, best_frame_cap) else {
                    finished = true;
                    break;
                };
                search.rollouts_run += 1;
                if let Some(rem) = search.polish_remaining.as_mut() {
                    *rem = rem.saturating_sub(1);
                }
                search.active_burst = Some(next_burst);
            }

            let pop_opt = {
                let burst = search.active_burst.as_mut().unwrap();
                let mut picked = None;
                loop {
                    let slot = burst.expansions_done % 4;
                    let item_opt = match slot {
                        1 => burst
                            .open_fresh
                            .pop()
                            .or_else(|| burst.open_escape.pop())
                            .or_else(|| burst.open.pop()),
                        3 => burst
                            .open_escape
                            .pop()
                            .or_else(|| burst.open.pop())
                            .or_else(|| burst.open_fresh.pop()),
                        _ => burst
                            .open
                            .pop()
                            .or_else(|| burst.open_escape.pop())
                            .or_else(|| burst.open_fresh.pop()),
                    };
                    let Some(item) = item_opt else {
                        break;
                    };
                    if burst.expanded[item.node_idx] {
                        continue;
                    }
                    burst.expanded[item.node_idx] = true;
                    burst.expansions_done += 1;
                    if let Some(cd) = burst.target_reached_countdown.as_mut() {
                        *cd = cd.saturating_sub(1);
                    }
                    let p = &burst.local_nodes[item.node_idx];
                    picked = Some((
                        burst.source_key,
                        burst.cell_node_idx,
                        burst.cell_mech_sig,
                        burst.cell_end_x,
                        burst.cell_end_y,
                        burst.strategy,
                        burst.xy_div,
                        burst.v_scale,
                        burst.max_depth,
                        item.node_idx,
                        Rc::clone(&p.snap),
                        p.g_frames,
                        p.depth,
                        p.held_mask,
                        p.x,
                        p.y,
                        p.djump,
                        p.grounded,
                        p.mech_sig,
                        p.prev_pos,
                        p.vspeed,
                        p.bbox,
                    ));
                    break;
                }
                picked
            };

            let Some((
                source_key,
                cell_node_idx,
                cell_mech_sig,
                source_x,
                source_y,
                strategy,
                xy_div,
                v_scale,
                max_depth,
                parent_idx,
                parent_snap,
                parent_g,
                parent_depth,
                parent_held,
                parent_x,
                parent_y,
                parent_djump,
                parent_grounded,
                parent_mech_sig,
                parent_prev_pos,
                parent_vspeed,
                parent_bbox,
            )) = pop_opt
            else {
                continue;
            };

            if parent_depth >= max_depth {
                continue;
            }
            let next_g = parent_g + 1;
            let child_depth = parent_depth + 1;
            let frame_capped = search.best_candidate.as_ref().is_some_and(|best| {
                (next_g >= best.total_frames && search.prev_solution_hashes.is_empty())
                    || next_g > best.total_frames + 16
            });
            if frame_capped {
                continue;
            }

            let actions = if matches!(strategy, BeamStrategy::WaitThenGuidance { wait_frames } if parent_depth < wait_frames)
            {
                vec![0u16]
            } else {
                let near_haz = has_local_hazard(&search.analysis, parent_x, parent_y - 12.0)
                    || has_local_hazard(&search.analysis, parent_x, parent_y);
                let near_goal = search.guidance.heuristic_px(parent_x, parent_y, &search.fallback_targets, has_mechanics)
                    < 96.0;
                let allow_up_down = near_goal
                    || search.analysis.open_edges.contains(&EdgeDir::Top)
                    || search.analysis.open_edges.contains(&EdgeDir::Bottom);
                let on_platform = !parent_grounded
                    && if search.analysis.moving_solid_count > 0 {
                        is_touching_platform_real(game, &search.analysis, parent_bbox)
                    } else {
                        parent_bbox.is_some_and(|[pl, pt, pr, pb]| {
                            search.analysis.static_platforms.iter().any(|&[ol, ot, or, ob]| {
                                ol <= pr && or >= pl && ot <= pb + 1 && ob >= pt + 1
                            })
                        })
                    };
                let near_solid_top = !parent_grounded
                    && parent_bbox.is_some_and(|[pl, _pt, pr, pb]| {
                        search.analysis.static_solids.iter().any(|s| {
                            pb + 2 >= s[1] && pb <= s[1] + 1 && pl <= s[2] + 1 && pr >= s[0] - 1
                        })
                    });
                let allow_cactus = near_haz && parent_vspeed < -1.0;
                enumerate_beam_actions(
                    parent_grounded,
                    (parent_held & MASK_JUMP) != 0,
                    parent_djump.map(|d| d > 0.0).unwrap_or(false),
                    near_haz,
                    search.config.allow_shoot,
                    has_mechanics,
                    allow_up_down,
                    allow_cactus,
                    near_solid_top,
                    on_platform,
                )
            };

            let in_wait_phase =
                matches!(strategy, BeamStrategy::WaitThenGuidance { wait_frames } if child_depth <= wait_frames);

            for &mask in &actions {
                parent_snap.restore(game);
                let (frame, next_held) =
                    build_frame_from_mask(parent_held, mask, &search.vks, search.initial_mouse_pos);
                let sim_ok = step_sim_frame(game, &frame);
                search.simulated_frames += 1;
                if !sim_ok {
                    continue;
                }

                // 1. Safe room transition check
                if game.room.id != search.anchor_room {
                    if has_death_obj_only(game, &search.analysis.death_obj_flags) {
                        continue;
                    }
                    let rname = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(
                        game,
                        game.room.id,
                    );
                    let goal_label = format!(
                        "{} {} -> {} ({})",
                        tr(lang, "Room", "Комната"),
                        search.anchor_room,
                        game.room.id,
                        rname
                    );
                    let full_extra =
                        reconstruct_local_steps(&search.active_burst.as_ref().unwrap().local_nodes, parent_idx, Some(mask));
                    record_complete_candidate(
                        search,
                        cell_node_idx,
                        full_extra,
                        next_g,
                        None,
                        goal_label,
                        game.room.id,
                    );
                    continue;
                }

                // 2. Zero-allocation GM8 death + player state check
                let Some(sinfo) = fast_step_check(
                    game,
                    classifier,
                    record_settings.player_mask_override,
                    &search.analysis,
                ) else {
                    continue;
                };

                let step_jump = (sinfo.x - parent_prev_pos.0).hypot(sinfo.y - parent_prev_pos.1);
                if step_jump > 130.0
                    && (sinfo.x - start_pos.0).hypot(sinfo.y - start_pos.1) < 4.5
                    && check_goal_fast(
                        game,
                        classifier,
                        record_settings.player_mask_override,
                        &search.analysis,
                        search.config.goal_mode,
                        sinfo.bbox,
                        lang,
                    )
                    .is_none()
                {
                    continue;
                }

                if search.config.strict_clearance && search.config.min_clearance_px > 0.0 {
                    if let Some(cp) = inspect_player_physics(game, classifier, record_settings.player_mask_override) {
                        if let Some(hd) = cp.nearest_hazard_px {
                            if hd < search.config.min_clearance_px {
                                continue;
                            }
                        }
                    }
                }

                // 3. Goal / Warp / Portal touch check
                if let Some(goal_hit) = check_goal_fast(
                    game,
                    classifier,
                    record_settings.player_mask_override,
                    &search.analysis,
                    search.config.goal_mode,
                    sinfo.bbox,
                    lang,
                ) {
                    let warp_snap = FastSearchSnapshot::capture(game);
                    let (up_frame, _) =
                        build_frame_from_mask(next_held, MASK_UP, &search.vks, search.initial_mouse_pos);
                    let up_ok = step_sim_frame(game, &up_frame);
                    search.simulated_frames += 1;
                    let mut extra =
                        reconstruct_local_steps(&search.active_burst.as_ref().unwrap().local_nodes, parent_idx, Some(mask));
                    let (final_label, final_room) = if up_ok
                        && game.room.id != search.anchor_room
                        && !has_death_obj_only(game, &search.analysis.death_obj_flags)
                    {
                        extra.push(MASK_UP);
                        (
                            format!("{} ({} -> {})", goal_hit, search.anchor_room, game.room.id),
                            game.room.id,
                        )
                    } else {
                        warp_snap.restore(game);
                        (goal_hit, game.room.id)
                    };
                    let total_f = next_g + usize::from(extra.len() > child_depth);
                    record_complete_candidate(
                        search,
                        cell_node_idx,
                        extra,
                        total_f,
                        None,
                        final_label,
                        final_room,
                    );
                    continue;
                }

                // 4. Local GBFS visited filter + Go-Explore Archive harvest (single-pass zero wasted captures)
                let cur_grounded = check_grounded_fast(
                    game,
                    classifier,
                    &search.analysis,
                    sinfo.bbox,
                    sinfo.vspeed,
                );
                let mut cur_mech_sig = parent_mech_sig;
                if has_mechanics && (cur_grounded || child_depth % 4 == 0) {
                    cur_mech_sig = compute_mechanic_sig(game, classifier, &search.analysis);
                }

                let djump_avail = sinfo.djump.map(|d| d > 0.0).unwrap_or(false);
                let v_bucket = if cur_grounded {
                    (sinfo.y.rem_euclid(1.0) * 3.0).floor().clamp(0.0, 2.0) as i8
                } else {
                    ((sinfo.vspeed * v_scale).round() as i32).clamp(-20, 20) as i8
                };
                let vkey = LocalVisitKey {
                    bx: (sinfo.x as i32).div_euclid(xy_div),
                    by: (sinfo.y as i32).div_euclid(xy_div),
                    v_bucket,
                    djump_avail,
                    held_jump: (next_held & MASK_JUMP) != 0,
                    grounded: cur_grounded,
                    mech_sig: cur_mech_sig,
                };

                let v_up_f = (-sinfo.vspeed).max(0.0);
                let apex_i32 = ((sinfo.y - (v_up_f * v_up_f) / 0.8) * 10.0).round() as i32;
                let apex_tol = if xy_div == 1 { 2 } else { 4 };
                let gbfs_novel = in_wait_phase
                    || search
                        .active_burst
                        .as_ref()
                        .unwrap()
                        .visited
                        .get(&vkey)
                        .map_or(true, |&(prev_d, prev_apex)| child_depth < prev_d || apex_i32 + apex_tol < prev_apex);

                let smooth_ld = search
                    .active_burst
                    .as_ref()
                    .and_then(|b| b.target_dist.as_ref().map(|v| v.as_slice()))
                    .and_then(|td_slice| search.guidance.sample_field_smooth(td_slice, sinfo.x, sinfo.y));

                let mut target_milestone = false;
                let mut dj_milestone = false;
                if let Some(ld) = smooth_ld {
                    let burst_mut = search.active_burst.as_mut().unwrap();
                    #[cfg(test)]
                    if ld < burst_mut.best_target_dist {
                        burst_mut.best_target_dist = ld;
                        burst_mut.best_target_pos = (sinfo.x, sinfo.y);
                        burst_mut.best_target_vspeed = sinfo.vspeed;
                        burst_mut.best_target_djump = djump_avail;
                    }
                    let step_thresh = if ld < 100.0 { 6.0 } else if ld < 160.0 { 12.0 } else { 20.0 };
                    if !cur_grounded && ld + step_thresh < burst_mut.best_saved_td {
                        target_milestone = true;
                    }
                    if !cur_grounded && djump_avail && ld + step_thresh < burst_mut.best_saved_dj_td {
                        dj_milestone = true;
                    }
                }

                let new_heur = search.guidance.heuristic_px(
                    sinfo.x,
                    sinfo.y,
                    &search.fallback_targets,
                    has_mechanics,
                );

                let time_bucket = if has_moving { ((next_g / 16) % 24) as u8 } else { 0 };
                let akey = archive_key_for(sinfo.x, sinfo.y, cur_grounded, djump_avail, cur_mech_sig, time_bucket);
                let existing_archive = search
                    .archive
                    .get(&akey)
                    .map(|ex| (ex.g_frames, ex.grounded, ex.heur_px, ex.times_selected, ex.end_vspeed));
                let is_brand_new_cell = existing_archive.is_none();
                let is_faster_or_cleaner = existing_archive.is_some_and(|(eg, eground, eheur, esel, evspeed)| {
                    if cur_grounded {
                        !eground || next_g < eg
                    } else if !eground {
                        if djump_avail && esel == 0 && sinfo.vspeed > evspeed + 1.0 && new_heur >= eheur - 4.0 {
                            false
                        } else if djump_avail && esel > 0 && sinfo.vspeed + 0.8 < evspeed {
                            true
                        } else {
                            new_heur + 2.0 < eheur || (new_heur <= eheur + 2.0 && next_g < eg)
                        }
                    } else {
                        false
                    }
                });
                let archive_worthy = (cur_grounded
                    || cur_mech_sig != cell_mech_sig
                    || target_milestone
                    || dj_milestone
                    || (!cur_grounded && new_heur + 2.0 < search.best_frontier_heur)
                    || (child_depth >= 10 && child_depth % 10 == 0 && djump_avail))
                    && !(akey == source_key && child_depth < 3)
                    && (is_brand_new_cell || is_faster_or_cleaner);

                if !gbfs_novel && !archive_worthy {
                    continue;
                }

                let snap = Rc::new(FastSearchSnapshot::capture(game));

                if archive_worthy {
                    if let (true, Some(ld)) = (target_milestone, smooth_ld) {
                        search.active_burst.as_mut().unwrap().best_saved_td = ld;
                    }
                    if let (true, Some(ld)) = (dj_milestone, smooth_ld) {
                        search.active_burst.as_mut().unwrap().best_saved_dj_td = ld;
                    }
                    let taken = reconstruct_local_steps(
                        &search.active_burst.as_ref().unwrap().local_nodes,
                        parent_idx,
                        Some(mask),
                    );
                    insert_archive_discovery(
                        search,
                        source_key,
                        cell_node_idx,
                        akey,
                        Rc::clone(&snap),
                        taken,
                        next_g,
                        new_heur,
                        cur_grounded,
                        next_held,
                        sinfo.x,
                        sinfo.y,
                        sinfo.vspeed,
                        sinfo.djump,
                        cur_mech_sig,
                        game.room.id,
                    );
                    if let BeamStrategy::TargetPlatform { x0, x1, ledge_y, .. } = strategy {
                        if cur_grounded {
                            if let Some([pl, _, pr, pb]) = sinfo.bbox {
                                if pb + 1 == ledge_y && pl <= x1 && pr >= x0 {
                                    if let Some(b) = search.active_burst.as_mut() {
                                        b.target_reached_countdown =
                                            Some(b.target_reached_countdown.map_or(40, |c| c.min(40)));
                                    }
                                }
                            }
                        }
                    }
                }

                if child_depth < max_depth && gbfs_novel {
                    let novelty_bonus = {
                        let base_nov = if is_brand_new_cell {
                            if cur_grounded { 140.0 } else { 55.0 }
                        } else if is_faster_or_cleaner {
                            25.0
                        } else {
                            0.0
                        };
                        let spread = ((sinfo.x - source_x).hypot(sinfo.y - source_y) as f32) * 0.12;
                        base_nov + spread
                    };
                    let in_avoid = search
                        .avoid_corridor_cells
                        .contains(&((sinfo.x as i32) / GRID_CELL_PX, (sinfo.y as i32) / GRID_CELL_PX));

                    let b_td = search
                        .active_burst
                        .as_ref()
                        .and_then(|b| b.target_dist.as_ref().map(|v| v.as_slice()));
                    let score = score_local_gbfs_node(
                        strategy,
                        &search.guidance,
                        b_td,
                        source_x as f32,
                        source_y as f32,
                        sinfo.x as f32,
                        sinfo.y as f32,
                        sinfo.vspeed as f32,
                        sinfo.bbox,
                        cur_grounded,
                        djump_avail,
                        new_heur,
                        novelty_bonus,
                        child_depth,
                        in_avoid,
                    );

                    let burst = search.active_burst.as_mut().unwrap();
                    if !in_wait_phase {
                        let entry = burst.visited.entry(vkey).or_insert((child_depth, apex_i32));
                        if child_depth < entry.0 {
                            entry.0 = child_depth;
                        }
                        if apex_i32 < entry.1 {
                            entry.1 = apex_i32;
                        }
                    }
                    let node_idx = burst.local_nodes.len();
                    burst.local_nodes.push(LocalGbfsNode {
                        parent: Some(parent_idx),
                        mask,
                        snap,
                        g_frames: next_g,
                        depth: child_depth,
                        held_mask: next_held,
                        x: sinfo.x,
                        y: sinfo.y,
                        vspeed: sinfo.vspeed,
                        bbox: sinfo.bbox,
                        djump: sinfo.djump,
                        grounded: cur_grounded,
                        mech_sig: cur_mech_sig,
                        prev_pos: (sinfo.x, sinfo.y),
                    });
                    if !cur_grounded {
                        if let Some(ld) = smooth_ld {
                            if ld < burst.best_td_val {
                                burst.best_td_val = ld;
                                burst.best_td_node_idx = Some(node_idx);
                            }
                            if djump_avail && ld < burst.best_dj_td_val {
                                burst.best_dj_td_val = ld;
                                burst.best_dj_td_node_idx = Some(node_idx);
                            }
                        }
                    }
                    burst.expanded.push(false);
                    burst.open.push(LocalQueueItem {
                        priority: (score * 100.0) as i64,
                        node_idx,
                    });
                    let climb_res = useful_climb_reserve(
                        strategy,
                        source_y as f32,
                        sinfo.y as f32,
                        sinfo.vspeed as f32,
                        cur_grounded,
                        djump_avail,
                    );
                    if cur_grounded || djump_avail {
                        let djump_score = match strategy {
                            BeamStrategy::TargetPlatform { x0, x1, ty, .. } => {
                                let ld = smooth_ld.unwrap_or(new_heur);
                                let src_dx_edge = if (source_x as f32) < x0 as f32 {
                                    (x0 as f32) - (source_x as f32)
                                } else if (source_x as f32) > x1 as f32 {
                                    (source_x as f32) - (x1 as f32)
                                } else {
                                    0.0
                                };
                                let wide_horiz = src_dx_edge > 130.0 && ty >= (source_y as f32) - 16.0;
                                if climb_res > 0.0 {
                                    -ld * 2.2 + climb_res * 2.15 - (child_depth as f32) * 0.45
                                } else if wide_horiz {
                                    -ld * 2.2 - (child_depth as f32) * 0.35
                                } else if ty > (source_y as f32) + 48.0 {
                                    -ld * 2.2 - (child_depth as f32) * 0.6
                                } else {
                                    -ld * 1.4 - (child_depth as f32) * 2.5 - (sinfo.y as f32 - source_y as f32) * 0.25
                                }
                            },
                            _ => score - (child_depth as f32) * 2.0,
                        };
                        burst.open_fresh.push(LocalQueueItem {
                            priority: (djump_score * 100.0) as i64,
                            node_idx,
                        });
                    }
                    let v_up = (-sinfo.vspeed as f32).max(0.0);
                    let esc_score = match strategy {
                        BeamStrategy::TargetPlatform { ty, .. } => {
                            let ld = smooth_ld.unwrap_or(new_heur);
                            if climb_res > 0.0 {
                                let sy = sinfo.y as f32;
                                let climb_pen = if ty < (source_y as f32) - 12.0 && sy > ty - 6.0 {
                                    (sy - (ty - 6.0)) * 0.8
                                } else {
                                    0.0
                                };
                                -ld * 1.8 + climb_res * 2.0 - (child_depth as f32) * 0.6 - climb_pen
                            } else {
                                let sy = sinfo.y as f32;
                                let climb_pen = if ty < (source_y as f32) - 12.0 && sy > ty - 6.0 {
                                    (sy - (ty - 6.0)) * 1.2
                                } else {
                                    0.0
                                };
                                -ld * 1.6 - (child_depth as f32) * 3.8 - climb_pen + v_up * 5.0 + if djump_avail { 18.0 } else { 0.0 }
                            }
                        },
                        _ => score - (child_depth as f32) * 3.0 + v_up * 4.0,
                    };
                    burst.open_escape.push(LocalQueueItem {
                        priority: (esc_score * 100.0) as i64,
                        node_idx,
                    });
                }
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

        let search = self.active_search.take().unwrap();
        let final_status = if let Some(cand) = search.best_candidate {
            let raw_steps = reconstruct_steps(&search.nodes, cand.node_idx, &cand.extra_frames);
            let steps = if search.surrogate_planner.is_none() && raw_steps.len() >= 3 {
                smooth_steps_real_engine(
                    game,
                    &search.base_snapshot,
                    &search.vks,
                    search.initial_mouse_pos,
                    &raw_steps,
                    search.anchor_room,
                    search.config.goal_mode,
                    &search.analysis,
                    classifier,
                    record_settings,
                    lang,
                )
            } else {
                raw_steps
            };
            let path_hash = hash_steps(&steps);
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
                path_hash,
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
                    explored_nodes: search.rollouts_run,
                    attempt_number: search.attempt_number,
                    best_trail: search.live_trail,
                },
            }
        } else {
            let _ = search.base_snapshot.restore(game);
            ShortcutStatus::NotFound {
                reason: tr(
                    lang,
                    "All reachable states explored without reaching the target. Try selecting a specific Goal object or moving to a closer ledge.",
                    "Все достижимые состояния проверены без касания цели. Попробуйте вручную выбрать целевой объект в списке 'Цель'.",
                )
                .to_owned(),
                explored_nodes: search.rollouts_run,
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
            .size([430.0, 470.0], imgui::Condition::FirstUseEver)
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
                frame.text_disabled(tr(
                    lang,
                    "Frame limit: Unlimited (scans until goal touch; Esc/Stop to abort)",
                    "Лимит кадров: Без ограничений (ищет до касания цели; Esc/Стоп)",
                ));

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
                    let mut clr = self.config.min_clearance_px as f32;
                    if frame
                        .slider_config(
                            format!("{}##sf_clr", tr(lang, "Extra Safety Margin", "Доп. запас от шипов")),
                            0.0,
                            8.0,
                        )
                        .display_format("%.1f px")
                        .build(&mut clr)
                    {
                        self.config.min_clearance_px = f64::from(clr);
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
                            tr(lang, "Reject tight AABB squeezes below margin", "Строгий отсев по запасу AABB")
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
                    let frac = (1.0 - (search.best_frontier_heur / search.initial_heur_px)).clamp(0.02, 0.99);
                    let elapsed_s = search.started_at.elapsed().as_secs_f32().max(0.05);
                    let rollouts_per_s = (search.rollouts_run as f32 / elapsed_s).round() as usize;
                    let sim_per_s = (search.simulated_frames as f32 / elapsed_s).round() as usize;
                    let plat_cnt = search.archive.values().filter(|c| c.grounded).count();
                    frame.text_colored(
                        [1.0, 0.85, 0.30, 1.0],
                        &format!(
                            "{} (#{} · {:.1}s · {})",
                            tr(lang, "Scanning", "Сканирование"),
                            search.attempt_number,
                            elapsed_s,
                            if search.surrogate_planner.is_some() { "Fast Graph" } else { "GBFS+Explore" },
                        ),
                    );
                    ProgressBar::new(frac)
                        .size([-1.0, 20.0])
                        .overlay_text(format!(
                            "{} {} ({}p) | {} b/s | {} f/s | ~{:.0}px",
                            search.archive.len(),
                            tr(lang, "cells", "яч."),
                            plat_cnt,
                            rollouts_per_s,
                            sim_per_s,
                            search.best_frontier_heur
                        ))
                        .build(frame);
                    if let Some(best) = &search.best_candidate {
                        frame.text_colored(
                            [0.45, 1.0, 0.65, 1.0],
                            &format!(
                                "{}: {}f ({})",
                                tr(lang, "Goal reached! Polishing", "Цель достигнута! Доработка"),
                                best.total_frames,
                                best.goal_label
                            ),
                        );
                    }
                    let stop_col = frame.push_style_color(StyleColor::Button, [0.65, 0.22, 0.22, 1.0]);
                    if frame.button_with_size(
                        format!("{}##sf_stop", tr(lang, "Stop Scan (Esc)", "Остановить (Esc)")),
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
                            Some(_) => [0.80, 0.90, 0.45, 1.0],
                            None => [0.75, 0.85, 0.95, 1.0],
                        };
                        let haz_txt = sol
                            .min_hazard_px
                            .map(|d| format!("{:.1} px", d))
                            .unwrap_or_else(|| tr(lang, "no hazards nearby", "шипов рядом нет").to_owned());
                        frame.text_colored(
                            haz_col,
                            &format!("{}: {}", tr(lang, "Min AABB Clearance", "Мин. дистанция AABB"), haz_txt),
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
                            format!("{}##sf_retry", tr(lang, "Re-scan", "Пересканировать")),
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
    let landmarks = if state.config.show_trajectory && solution.is_none() {
        state.landmark_dots()
    } else {
        &[]
    };

    if !show_hints && solution.is_none() && live_trail.is_empty() && landmarks.is_empty() {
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

            for &(r, lx, ly) in landmarks {
                if r == cur_room {
                    let s = vp.room_to_screen(f64::from(lx), f64::from(ly), game_origin, scale_x, scale_y);
                    draw_list
                        .add_circle(s, 2.2, ImColor32::from_rgba(90, 220, 255, 155))
                        .filled(true)
                        .build();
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
                        .add_polyline(std::mem::take(&mut pts), ImColor32::from_rgba(255, 210, 70, 200))
                        .thickness(2.0)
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

        let grid_cols = ((room_w.max(GRID_CELL_PX) + GRID_CELL_PX - 1) / GRID_CELL_PX) as usize;
        let grid_rows = ((room_h.max(GRID_CELL_PX) + GRID_CELL_PX - 1) / GRID_CELL_PX) as usize;
        let mut hazard_density = vec![0u8; grid_cols * grid_rows];
        let scale: i32 = if i64::from(room_w.max(1)) * i64::from(room_h.max(1)) <= 1_600_000 { 1 } else { 2 };
        let sw = ((room_w.max(scale) + scale - 1) / scale) as usize;
        let sh = ((room_h.max(scale) + scale - 1) / scale) as usize;
        let mut blocked_px = vec![0u8; sw * sh];
        let mut player_bbox_rel = [-5, -12, 5, 8];
        let mut captured_player_bbox = false;
        let primary_player_id = classifier.primary_player_id();

        let mut warps_and_exits = Vec::new();
        let mut mechanics = Vec::new();
        let mut static_solids = Vec::new();
        let mut static_platforms = Vec::new();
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

            if !captured_player_bbox && (Some(oid) == primary_player_id || cat == HitboxCategory::Player) {
                let pmask = resolve_player_mask_sprite(game, inst, classifier, record_settings.player_mask_override);
                if let Some(pspr) = game.assets.sprites.get_asset(pmask).map(|s| s.as_ref()) {
                    if pspr.width > 0
                        && pspr.height > 0
                        && pspr.bbox_left <= pspr.bbox_right
                        && pspr.bbox_top <= pspr.bbox_bottom
                    {
                        let xs = inst.image_xscale.get().into_inner().abs().max(1e-3);
                        let ys = inst.image_yscale.get().into_inner().abs().max(1e-3);
                        let rl = ((pspr.bbox_left as i32 - pspr.origin_x) as f64 * xs).round() as i32;
                        let rt = ((pspr.bbox_top as i32 - pspr.origin_y) as f64 * ys).round() as i32;
                        let rr = ((pspr.bbox_right as i32 - pspr.origin_x) as f64 * xs).round() as i32;
                        let rb = ((pspr.bbox_bottom as i32 - pspr.origin_y) as f64 * ys).round() as i32;
                        player_bbox_rel = [rl.min(rr), rt.min(rb), rl.max(rr), rt.max(rb)];
                        if Some(oid) == primary_player_id {
                            captured_player_bbox = true;
                        }
                    }
                }
            }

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
                    rasterize_static_hazard(
                        inst,
                        spr,
                        b,
                        grid_cols,
                        grid_rows,
                        &mut hazard_density,
                    );
                    rasterize_static_hazard_px(inst, spr, b, sw, sh, scale, &mut blocked_px);
                }
                continue;
            }

            if !inst.solid.get() && is_platform_object_name(&lname) {
                if is_moving {
                    moving_solid_count += 1;
                } else if let Some(b) = bbox_opt {
                    static_platforms.push(b);
                }
            } else if cat == HitboxCategory::Solid || inst.solid.get() {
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
            let is_mech = !is_non_mechanic_object_name(&lname)
                && (cat == HitboxCategory::Trigger || is_mechanic_object_name(&lname));
            if let Some(b) = bbox_opt {
                let in_room = b[2] >= 0 && b[0] < room_w && b[3] >= 0 && b[1] < room_h;
                let fullscreen_overlay = (b[2] - b[0]) >= (room_w * 3) / 4 && (b[3] - b[1]) >= (room_h * 3) / 4;
                if in_room {
                    let target = DetectedObjectTarget {
                        object_index: oid,
                        name: obj_name,
                        bbox: b,
                        center: ((b[0] + b[2]) as f32 * 0.5, (b[1] + b[3]) as f32 * 0.5),
                    };
                    if is_warp && !fullscreen_overlay {
                        warps_and_exits.push(target);
                    } else if is_mech {
                        mechanics.push(target);
                    }
                }
            }
        }

        let mut all_non_hazard_objects: Vec<(i32, String)> = seen_non_hazard.into_iter().collect();
        all_non_hazard_objects.sort_by(|a, b| a.1.cmp(&b.1));

        let open_edges = detect_open_edges(room_w, room_h, &static_solids);
        let standable_ledges = if static_platforms.is_empty() {
            compute_standable_ledges(&static_solids, room_w, room_h)
        } else {
            let mut all_standable = Vec::with_capacity(static_solids.len() + static_platforms.len());
            all_standable.extend_from_slice(&static_solids);
            all_standable.extend_from_slice(&static_platforms);
            compute_standable_ledges(&all_standable, room_w, room_h)
        };

        // Compute pixel-exact Configuration-Space occupancy and seam edges from static solids & hazards
        let (cspace_safe_count, cspace_edges) = compute_cspace_grid(
            room_w,
            room_h,
            grid_cols,
            grid_rows,
            sw,
            sh,
            scale,
            &mut blocked_px,
            &static_solids,
            player_start,
            &mut player_bbox_rel,
        );
        let platform_obj_flags: Vec<bool> = game
            .assets
            .objects
            .iter()
            .map(|slot| {
                slot.as_ref().is_some_and(|obj| {
                    let name = obj.name.decode(game.encoding).to_ascii_lowercase();
                    is_platform_object_name(&name)
                })
            })
            .collect();
        let mut death_obj_flags: Vec<bool> = game
            .assets
            .objects
            .iter()
            .map(|slot| {
                slot.as_ref().is_some_and(|obj| {
                    let name = obj.name.decode(game.encoding).to_ascii_lowercase();
                    name.contains("gameover")
                        || name.contains("game_over")
                        || name.contains("death")
                        || name.contains("dead")
                        || name.contains("bloodemitter")
                        || name.contains("blood_emitter")
                })
            })
            .collect();
        // Exclude persistent objects already live at room start so a controller named *death* never triggers false death
        {
            let mut it_alive = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it_alive.next(&game.room.instance_list) {
                let oid = game.room.instance_list.get(h).object_index.get();
                if oid >= 0 {
                    if let Some(flag) = death_obj_flags.get_mut(oid as usize) {
                        *flag = false;
                    }
                }
            }
        }

        let player_obj_id = classifier.primary_player_id();
        let mut djump_field_ids = Vec::new();
        {
            let mut pit = game.room.instance_list.iter_by_drawing();
            while let Some(h) = pit.next(&game.room.instance_list) {
                let pinst = game.room.instance_list.get(h);
                let oid = pinst.object_index.get();
                if Some(oid) == player_obj_id || classifier.category_of(oid) == HitboxCategory::Player {
                    for (&fid, _) in pinst.fields.borrow().iter() {
                        if let Some(fname) = game.compiler.get_field_name(fid) {
                            if is_djump_field_name(&fname) {
                                djump_field_ids.push(fid);
                            }
                        }
                    }
                    break;
                }
            }
        }
        let has_moving_warps = warps_and_exits.iter().any(|w| {
            let mut itw = game.room.instance_list.iter_by_drawing();
            while let Some(h) = itw.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                if inst.object_index.get() == w.object_index
                    && (baseline_moving_ids.contains(&inst.id.get())
                        || inst.hspeed.get().into_inner().abs() > 1e-4
                        || inst.vspeed.get().into_inner().abs() > 1e-4)
                {
                    return true;
                }
            }
            false
        });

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
            static_platforms,
            standable_ledges,
            grid_cols,
            grid_rows,
            hazard_density,
            moving_hazard_count,
            moving_solid_count,
            baseline_moving_ids,
            open_edges,
            death_obj_flags,
            platform_obj_flags,
            djump_field_ids,
            player_obj_id,
            has_moving_warps,
            player_bbox_rel,
            cspace_safe_count,
            cspace_edges,
        }
    }
}

/// Samples exact GM8 collider mask across overlapping 8x8 cells (4 sub-points per cell)
/// so needle tips/empty corners inside spike AABBs stay passable in guidance!
fn rasterize_static_hazard(
    inst: &crate::instance::Instance,
    spr_opt: Option<&crate::asset::sprite::Sprite>,
    bbox: [i32; 4],
    cols: usize,
    rows: usize,
    density: &mut [u8],
) {
    let c0 = (bbox[0] / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
    let c1 = (bbox[2] / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
    let r0 = (bbox[1] / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
    let r1 = (bbox[3] / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;

    let collider_info = spr_opt.and_then(|spr| {
        let idx = if spr.per_frame_colliders {
            let len = spr.colliders.len();
            if len == 0 {
                return None;
            }
            (inst.image_index.get().floor().to_i32().rem_euclid(len as i32)) as usize
        } else {
            0
        };
        spr.colliders.get(idx).map(|c| (spr, c))
    });

    if let Some((spr, collider)) = collider_info {
        let inst_x = inst.x.get().round().to_i32();
        let inst_y = inst.y.get().round().to_i32();
        let xscale = inst.image_xscale.get();
        let yscale = inst.image_yscale.get();
        let angle = inst.image_angle.get().to_radians();
        let sin_a = angle.sin().into_inner();
        let cos_a = angle.cos().into_inner();

        for cy in r0..=r1 {
            let y0 = (cy as i32) * GRID_CELL_PX;
            for cx in c0..=c1 {
                let x0 = (cx as i32) * GRID_CELL_PX;
                let mut hits = 0u8;
                for &(ox, oy) in &[(2, 2), (6, 2), (2, 6), (6, 6)] {
                    if collider.check_collision_point_precise(
                        x0 + ox,
                        y0 + oy,
                        inst_x,
                        inst_y,
                        spr.origin_x,
                        spr.origin_y,
                        xscale,
                        yscale,
                        sin_a,
                        cos_a,
                    ) {
                        hits += 1;
                    }
                }
                if hits > 0 {
                    let slot = &mut density[cy * cols + cx];
                    *slot = (*slot).max(hits);
                }
            }
        }
    } else {
        for cy in r0..=r1 {
            for cx in c0..=c1 {
                let slot = &mut density[cy * cols + cx];
                *slot = 4;
            }
        }
    }
}

fn rasterize_static_hazard_px(
    inst: &crate::instance::Instance,
    spr_opt: Option<&crate::asset::sprite::Sprite>,
    bbox: [i32; 4],
    sw: usize,
    sh: usize,
    scale: i32,
    blocked_px: &mut [u8],
) {
    if sw == 0 || sh == 0 || bbox[2] < 0 || bbox[3] < 0 || bbox[0] > bbox[2] || bbox[1] > bbox[3] {
        return;
    }
    let x0 = (bbox[0] / scale).clamp(0, sw as i32 - 1) as usize;
    let x1 = (bbox[2] / scale).clamp(0, sw as i32 - 1) as usize;
    let y0 = (bbox[1] / scale).clamp(0, sh as i32 - 1) as usize;
    let y1 = (bbox[3] / scale).clamp(0, sh as i32 - 1) as usize;
    if x0 > x1 || y0 > y1 {
        return;
    }

    let collider_info = spr_opt.and_then(|spr| {
        let idx = if spr.per_frame_colliders {
            let len = spr.colliders.len();
            if len == 0 {
                return None;
            }
            (inst.image_index.get().floor().to_i32().rem_euclid(len as i32)) as usize
        } else {
            0
        };
        spr.colliders.get(idx).map(|c| (spr, c))
    });

    if let Some((spr, collider)) = collider_info {
        let inst_x = inst.x.get().round().to_i32();
        let inst_y = inst.y.get().round().to_i32();
        let xscale = inst.image_xscale.get();
        let yscale = inst.image_yscale.get();
        let angle = inst.image_angle.get().to_radians();
        let sin_a = angle.sin().into_inner();
        let cos_a = angle.cos().into_inner();

        for py in y0..=y1 {
            let sy = (py as i32) * scale;
            let row_off = py * sw;
            for px in x0..=x1 {
                if blocked_px[row_off + px] != 0 {
                    continue;
                }
                let sx = (px as i32) * scale;
                if collider.check_collision_point_precise(
                    sx,
                    sy,
                    inst_x,
                    inst_y,
                    spr.origin_x,
                    spr.origin_y,
                    xscale,
                    yscale,
                    sin_a,
                    cos_a,
                ) {
                    blocked_px[row_off + px] = 1;
                }
            }
        }
    } else {
        for py in y0..=y1 {
            let row_off = py * sw;
            for px in x0..=x1 {
                blocked_px[row_off + px] = 1;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn keep_largest_cc_8x8(mut m: u64) -> u64 {
    if m == 0 {
        return 0;
    }
    const NOT_LEFT: u64 = 0xFEFE_FEFE_FEFE_FEFE;
    const NOT_RIGHT: u64 = 0x7F7F_7F7F_7F7F_7F7F;
    let mut best = 0u64;
    let mut best_cnt = 0u32;
    while m != 0 {
        let mut comp = m & m.wrapping_neg();
        loop {
            let horiz = comp | ((comp & NOT_RIGHT) << 1) | ((comp & NOT_LEFT) >> 1);
            let next = (horiz | (horiz << 8) | (horiz >> 8)) & m;
            if next == comp {
                break;
            }
            comp = next;
        }
        let cnt = comp.count_ones();
        if cnt > best_cnt {
            best_cnt = cnt;
            best = comp;
        }
        m &= !comp;
    }
    best
}

fn compute_cspace_grid(
    room_w: i32,
    room_h: i32,
    grid_cols: usize,
    grid_rows: usize,
    sw: usize,
    sh: usize,
    scale: i32,
    blocked_px: &mut [u8],
    static_solids: &[[i32; 4]],
    player_start: Option<(f64, f64)>,
    player_bbox_rel: &mut [i32; 4],
) -> (Vec<u8>, Vec<u8>) {
    for &[l, t, r, b] in static_solids {
        if r < 0 || b < 0 || l >= room_w || t >= room_h || l > r || t > b {
            continue;
        }
        let x0 = (l / scale).clamp(0, sw as i32 - 1) as usize;
        let x1 = (r / scale).clamp(0, sw as i32 - 1) as usize;
        let y0 = (t / scale).clamp(0, sh as i32 - 1) as usize;
        let y1 = (b / scale).clamp(0, sh as i32 - 1) as usize;
        for py in y0..=y1 {
            let row_off = py * sw;
            for px in x0..=x1 {
                blocked_px[row_off + px] = 1;
            }
        }
    }
    let pw = sw + 1;
    let mut pref = vec![0u32; pw * (sh + 1)];
    for y in 0..sh {
        let mut row_acc = 0u32;
        let row_in = y * sw;
        let row_out = (y + 1) * pw;
        let row_prev = y * pw;
        for x in 0..sw {
            row_acc += u32::from(blocked_px[row_in + x]);
            pref[row_out + x + 1] = pref[row_prev + x + 1] + row_acc;
        }
    }
    let is_bbox_clear = |ox: i32, oy: i32, rel: [i32; 4]| -> bool {
        let lx = ox + rel[0];
        let ty = oy + rel[1];
        let rx = ox + rel[2];
        let by = oy + rel[3];
        if rx < 0 || by < 0 || lx >= room_w || ty >= room_h {
            return false;
        }
        let x0 = (lx / scale).clamp(0, sw as i32 - 1) as usize;
        let x1 = (rx / scale).clamp(0, sw as i32 - 1) as usize;
        let y0 = (ty / scale).clamp(0, sh as i32 - 1) as usize;
        let y1 = (by / scale).clamp(0, sh as i32 - 1) as usize;
        if x0 > x1 || y0 > y1 {
            return true;
        }
        let sum = pref[(y1 + 1) * pw + (x1 + 1)]
            + pref[y0 * pw + x0]
            - pref[y0 * pw + (x1 + 1)]
            - pref[(y1 + 1) * pw + x0];
        sum == 0
    };
    if let Some((px, py)) = player_start {
        let ix = px.round() as i32;
        let iy = py.round() as i32;
        if !is_bbox_clear(ix, iy, *player_bbox_rel) {
            let shrunk = [
                (player_bbox_rel[0] + 1).min(player_bbox_rel[2]),
                (player_bbox_rel[1] + 1).min(player_bbox_rel[3]),
                (player_bbox_rel[2] - 1).max(player_bbox_rel[0] + 1),
                (player_bbox_rel[3] - 1).max(player_bbox_rel[1] + 1),
            ];
            if is_bbox_clear(ix, iy, shrunk) {
                *player_bbox_rel = shrunk;
            }
        }
    }
    let mut cell_masks = vec![0u64; grid_cols * grid_rows];
    let mut cspace_safe_count = vec![0u8; grid_cols * grid_rows];
    for cy in 0..grid_rows {
        let y_start = (cy as i32) * GRID_CELL_PX;
        let y_end = ((cy as i32 + 1) * GRID_CELL_PX).min(room_h);
        for cx in 0..grid_cols {
            let x_start = (cx as i32) * GRID_CELL_PX;
            let x_end = ((cx as i32 + 1) * GRID_CELL_PX).min(room_w);
            let mut mask = 0u64;
            let mut oy = y_start;
            while oy < y_end {
                let mut ox = x_start;
                while ox < x_end {
                    if is_bbox_clear(ox, oy, *player_bbox_rel) {
                        let dy0 = oy - y_start;
                        let dx0 = ox - x_start;
                        for dy in dy0..(dy0 + scale).min(8) {
                            for dx in dx0..(dx0 + scale).min(8) {
                                mask |= 1u64 << (dy * 8 + dx);
                            }
                        }
                    }
                    ox += scale;
                }
                oy += scale;
            }
            mask = keep_largest_cc_8x8(mask);
            let idx = cy * grid_cols + cx;
            cell_masks[idx] = mask;
            cspace_safe_count[idx] = mask.count_ones().min(64) as u8;
        }
    }
    let mut cspace_edges = vec![0u8; grid_cols * grid_rows];
    for cy in 0..grid_rows {
        for cx in 0..grid_cols {
            let idx = cy * grid_cols + cx;
            if cx + 1 < grid_cols {
                let left_col = (cell_masks[idx] >> 7) & 0x0101_0101_0101_0101;
                let right_col = cell_masks[idx + 1] & 0x0101_0101_0101_0101;
                let l_dil = left_col | (left_col << 8) | (left_col >> 8);
                if (l_dil & right_col) != 0 {
                    cspace_edges[idx] |= CSPACE_EDGE_RIGHT;
                    cspace_edges[idx + 1] |= CSPACE_EDGE_LEFT;
                }
            }
            if cy + 1 < grid_rows {
                let bot_row = cell_masks[idx] >> 56;
                let top_row = cell_masks[idx + grid_cols] & 0xFF;
                let b_dil = bot_row | ((bot_row & 0x7F) << 1) | ((bot_row & 0xFE) >> 1);
                if (b_dil & top_row) != 0 {
                    cspace_edges[idx] |= CSPACE_EDGE_DOWN;
                    cspace_edges[idx + grid_cols] |= CSPACE_EDGE_UP;
                }
            }
        }
    }
    (cspace_safe_count, cspace_edges)
}

fn is_djump_field_name(fname: &str) -> bool {
    matches!(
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
    )
}

pub fn has_local_hazard(analysis: &RoomAnalysis, x: f64, y: f64) -> bool {
    if analysis.moving_hazard_count > 0 {
        return true;
    }
    if analysis.grid_cols == 0 || analysis.grid_rows == 0 || analysis.hazard_density.is_empty() {
        return false;
    }
    let cx = ((x as i32) / GRID_CELL_PX).clamp(0, analysis.grid_cols as i32 - 1);
    let cy = ((y as i32) / GRID_CELL_PX).clamp(0, analysis.grid_rows as i32 - 1);
    for dy in -1..=1 {
        let ny = cy + dy;
        if ny < 0 || ny >= analysis.grid_rows as i32 {
            continue;
        }
        let row_off = (ny as usize) * analysis.grid_cols;
        for dx in -1..=1 {
            let nx = cx + dx;
            if nx < 0 || nx >= analysis.grid_cols as i32 {
                continue;
            }
            if analysis.hazard_density[row_off + (nx as usize)] > 0 {
                return true;
            }
        }
    }
    false
}

struct FastStepInfo {
    x: f64,
    y: f64,
    vspeed: f64,
    bbox: Option<[i32; 4]>,
    djump: Option<f64>,
}

fn has_death_obj_only(game: &Game, death_flags: &[bool]) -> bool {
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let oid = game.room.instance_list.get(h).object_index.get();
        if oid >= 0 && death_flags.get(oid as usize).copied().unwrap_or(false) {
            return true;
        }
    }
    false
}

fn fast_step_check(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
    analysis: &RoomAnalysis,
) -> Option<FastStepInfo> {
    let primary_id = analysis.player_obj_id.or_else(|| classifier.primary_player_id());
    let mut player_handle = None;
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if oid >= 0 && analysis.death_obj_flags.get(oid as usize).copied().unwrap_or(false) {
            return None;
        }
        if Some(oid) == primary_id {
            player_handle = Some(h);
        } else if player_handle.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
            player_handle = Some(h);
        }
    }
    let h = player_handle?;
    let p_inst = game.room.instance_list.get(h);
    let mask_id = resolve_player_mask_sprite(game, p_inst, classifier, player_mask_override);
    let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
    let bbox = compute_gm8_bbox_i32(p_inst, spr);
    let mut djump: Option<f64> = None;
    if !analysis.djump_field_ids.is_empty() {
        let fields = p_inst.fields.borrow();
        for &fid in &analysis.djump_field_ids {
            if let Some(crate::instance::Field::Single(crate::gml::Value::Real(r))) = fields.get(&fid) {
                djump = Some(r.into_inner());
                break;
            }
        }
    }
    Some(FastStepInfo {
        x: p_inst.x.get().into_inner(),
        y: p_inst.y.get().into_inner(),
        vspeed: p_inst.vspeed.get().into_inner(),
        bbox,
        djump,
    })
}

fn is_touching_platform_real(
    game: &Game,
    analysis: &RoomAnalysis,
    player_bbox: Option<[i32; 4]>,
) -> bool {
    let Some([pl, pt, pr, pb]) = player_bbox else {
        return false;
    };
    if analysis
        .static_platforms
        .iter()
        .any(|&[ol, ot, or, ob]| ol <= pr && or >= pl && ot <= pb + 1 && ob >= pt + 1)
    {
        return true;
    }
    if analysis.moving_solid_count > 0 && !analysis.platform_obj_flags.is_empty() {
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(oh) = it.next(&game.room.instance_list) {
            let oinst = game.room.instance_list.get(oh);
            let oid = oinst.object_index.get();
            if oid < 0 || !analysis.platform_obj_flags.get(oid as usize).copied().unwrap_or(false) {
                continue;
            }
            let omask = {
                let m = oinst.mask_index.get();
                if m >= 0 { m } else { oinst.sprite_index.get() }
            };
            let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
            if let Some([ol, ot, or, ob]) = compute_gm8_bbox_i32(oinst, ospr) {
                if ol <= pr && or >= pl && ot <= pb + 1 && ob >= pt + 1 {
                    return true;
                }
            }
        }
    }
    false
}

fn check_grounded_fast(
    game: &Game,
    classifier: &ObjectClassifier,
    analysis: &RoomAnalysis,
    player_bbox: Option<[i32; 4]>,
    vspeed: f64,
) -> bool {
    if vspeed.abs() > 0.1 {
        return false;
    }
    let Some([pl, _pt, pr, pb]) = player_bbox else {
        return false;
    };
    for ledge in &analysis.standable_ledges {
        if ledge.y == pb + 1 && ledge.x0 <= pr && ledge.x1 >= pl {
            return true;
        }
    }
    if analysis.moving_solid_count > 0 {
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(oh) = it.next(&game.room.instance_list) {
            let oinst = game.room.instance_list.get(oh);
            let oid = oinst.object_index.get();
            if classifier.category_of(oid) != HitboxCategory::Solid && !oinst.solid.get() {
                continue;
            }
            let iid = oinst.id.get();
            if !analysis.baseline_moving_ids.contains(&iid)
                && oinst.hspeed.get().into_inner().abs() <= 1e-4
                && oinst.vspeed.get().into_inner().abs() <= 1e-4
            {
                continue;
            }
            let omask = {
                let m = oinst.mask_index.get();
                if m >= 0 { m } else { oinst.sprite_index.get() }
            };
            let ospr = game.assets.sprites.get_asset(omask).map(|s| s.as_ref());
            if let Some([sl, st, sr, _sb]) = compute_gm8_bbox_i32(oinst, ospr) {
                if sl <= pr && sr >= pl && st == pb + 1 {
                    let ov_l = sl.max(pl);
                    let ov_r = sr.min(pr);
                    let mid_x = (ov_l + ov_r) / 2;
                    let occluded = analysis
                        .static_solids
                        .iter()
                        .any(|&[al, at, ar, ab]| at <= st - 1 && ab >= st - 1 && al <= mid_x && ar >= mid_x);
                    if !occluded {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn check_goal_fast(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
    analysis: &RoomAnalysis,
    goal_mode: ShortcutGoalMode,
    player_bbox: Option<[i32; 4]>,
    lang: Language,
) -> Option<String> {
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
                Some(dir.label(lang).to_owned())
            } else {
                None
            }
        },
        ShortcutGoalMode::Auto if !analysis.has_moving_warps => {
            for w in &analysis.warps_and_exits {
                let [ol, ot, or, ob] = w.bbox;
                if pl <= or && pr >= ol && pt <= ob && pb >= ot {
                    return Some(format!("{}: {}", tr(lang, "Warp", "Варп"), w.name));
                }
            }
            None
        },
        _ => check_goal_in_same_room(game, classifier, player_mask_override, analysis, goal_mode, lang),
    }
}

fn is_warp_object_name(lname: &str) -> bool {
    if lname.contains("spike")
        || lname.contains("killer")
        || lname.contains("blood")
        || lname.contains("death")
        || lname.contains("save")
        || lname.contains("player")
        || lname.contains("fade")
        || lname.contains("loading")
        || lname.contains("transition")
        || lname.contains("hud")
        || lname.contains("menu")
        || lname.contains("backto")
        || lname.contains("controller")
        || lname.contains("ui_")
        || lname.contains("overlay")
        || lname.contains("pause")
    {
        return false;
    }
    const KEYS: [&str; 14] = [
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
    ];
    KEYS.iter().any(|k| lname.contains(k))
}

fn contains_lock_not_block(lname: &str) -> bool {
    let b = lname.as_bytes();
    let pat = b"lock";
    if b.len() < pat.len() {
        return false;
    }
    for i in 0..=b.len() - pat.len() {
        if &b[i..i + pat.len()] == pat {
            let prev = if i > 0 { b[i - 1] } else { 0 };
            if prev != b'b' && prev != b'c' {
                return true;
            }
        }
    }
    false
}

fn is_platform_object_name(lname: &str) -> bool {
    !lname.contains("spawner")
        && !lname.contains("controller")
        && (lname.contains("platform") || lname.contains("plat_") || lname.ends_with("plat") || lname.contains("oneway"))
}

fn is_non_mechanic_object_name(lname: &str) -> bool {
    lname.contains("save")
        || lname.contains("player")
        || lname.contains("spike")
        || lname.contains("killer")
        || lname.contains("deco")
        || lname.contains("fade")
        || lname.contains("loading")
        || lname.contains("transition")
        || lname.contains("camera")
        || lname.contains("music")
        || lname.contains("bgm")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("hud")
        || lname.contains("menu")
        || lname.contains("controller")
        || lname.contains("warp")
        || is_platform_object_name(lname)
}

fn is_mechanic_object_name(lname: &str) -> bool {
    if is_non_mechanic_object_name(lname) {
        return false;
    }
    if contains_lock_not_block(lname) {
        return true;
    }
    const KEYS: [&str; 18] = [
        "button",
        "switch",
        "lever",
        "key",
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

/// Computes true standable top surfaces by subtracting any occluded regions directly above (`y = st - 1`)
/// so vertical wall seams never register as grounded ledges, then merges adjacent collinear segments.
pub fn compute_standable_ledges(static_solids: &[[i32; 4]], room_w: i32, room_h: i32) -> Vec<StandableLedge> {
    let mut by_y: HashMap<i32, Vec<(i32, i32)>> = HashMap::new();
    let max_x = (room_w - 1).max(0);

    for &[raw_sl, st, raw_sr, _sb] in static_solids {
        if st <= 0 || st >= room_h {
            continue;
        }
        let sl = raw_sl.clamp(0, max_x);
        let sr = raw_sr.clamp(0, max_x);
        if sl > sr {
            continue;
        }
        let mut intervals = vec![(sl, sr)];
        for &[al, at, ar, ab] in static_solids {
            if at <= st - 1 && ab >= st - 1 && ar >= sl && al <= sr {
                let mut next = Vec::with_capacity(intervals.len());
                for (x0, x1) in intervals {
                    if ar < x0 || al > x1 {
                        next.push((x0, x1));
                    } else {
                        if x0 < al {
                            next.push((x0, al - 1));
                        }
                        if ar < x1 {
                            next.push((ar + 1, x1));
                        }
                    }
                }
                intervals = next;
                if intervals.is_empty() {
                    break;
                }
            }
        }
        if !intervals.is_empty() {
            by_y.entry(st).or_default().extend(intervals);
        }
    }

    let mut ledges = Vec::new();
    for (y, mut segs) in by_y {
        segs.sort_unstable_by_key(|&(x0, x1)| (x0, x1));
        let mut cur: Option<(i32, i32)> = None;
        for (x0, x1) in segs {
            match cur {
                Some((c0, c1)) if x0 <= c1 + 1 => {
                    cur = Some((c0, c1.max(x1)));
                },
                Some((c0, c1)) => {
                    ledges.push(StandableLedge { x0: c0, x1: c1, y });
                    cur = Some((x0, x1));
                },
                None => cur = Some((x0, x1)),
            }
        }
        if let Some((c0, c1)) = cur {
            ledges.push(StandableLedge { x0: c0, x1: c1, y });
        }
    }
    ledges.sort_unstable_by_key(|l| (l.y, l.x0));
    ledges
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
                return true;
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
    let cols = analysis.grid_cols.max(1);
    let rows = analysis.grid_rows.max(1);
    let total = cols * rows;
    let use_cspace = analysis.cspace_safe_count.len() == total;
    let mut is_solid = vec![false; total];
    let mut cell_cost = vec![1.0f32; total];

    if use_cspace {
        for idx in 0..total {
            let sc = analysis.cspace_safe_count[idx];
            cell_cost[idx] = match sc {
                0 => 0.0,
                1..=4 => 2.6,
                5..=12 => 1.7,
                13..=28 => 1.25,
                _ => 1.0,
            };
        }
    } else {
        for &[l, t, r, b] in &analysis.static_solids {
            let c0 = (l / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let c1 = (r / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let r0 = (t / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            let r1 = (b / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            for cy in r0..=r1 {
                for cx in c0..=c1 {
                    let idx = cy * cols + cx;
                    is_solid[idx] = true;
                    cell_cost[idx] = 0.0;
                }
            }
        }

        // Apply pixel-exact hazard densities so grazing spike corners are cheap while spike cores are penalized
        for idx in 0..total {
            if cell_cost[idx] <= 0.0 {
                continue;
            }
            let d = analysis.hazard_density.get(idx).copied().unwrap_or(0);
            cell_cost[idx] = match d {
                0 => 1.0,
                1 => 1.6,
                2 => 5.5,
                3 => 80.0,
                _ => 450.0,
            };
        }
    }

    let mut goal_seeds: Vec<usize> = Vec::new();
    let mut fallback_targets: Vec<(f32, f32)> = Vec::new();

    let push_bbox_seeds = |bbox: [i32; 4], seeds: &mut Vec<usize>, cell_cost: &mut [f32]| {
        let mut pushed = 0usize;
        if use_cspace {
            let rel = analysis.player_bbox_rel;
            let dc0 = ((bbox[0] - rel[2]).max(0) / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let dc1 =
                ((bbox[2] - rel[0]).min(analysis.room_w - 1) / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let dr0 = ((bbox[1] - rel[3]).max(0) / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            let dr1 =
                ((bbox[3] - rel[1]).min(analysis.room_h - 1) / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            for cy in dr0..=dr1 {
                for cx in dc0..=dc1 {
                    let idx = cy * cols + cx;
                    if cell_cost[idx] > 0.0 {
                        seeds.push(idx);
                        pushed += 1;
                    }
                }
            }
        }
        if pushed == 0 {
            let c0 = (bbox[0] / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let c1 = (bbox[2] / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let r0 = (bbox[1] / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            let r1 = (bbox[3] / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
            for cy in r0..=r1 {
                for cx in c0..=c1 {
                    let idx = cy * cols + cx;
                    if cell_cost[idx] <= 0.0 {
                        cell_cost[idx] = 2.0;
                    }
                    seeds.push(idx);
                }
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

    let nav_cost = if use_cspace {
        cell_cost
    } else {
        // Adjust costs for 11x21 player clearance so 8px cracks & spike pinches are strongly penalized
        let mut nc = cell_cost.clone();
        for cy in 0..rows {
            for cx in 0..cols {
                let idx = cy * cols + cx;
                if cell_cost[idx] <= 0.0 {
                    continue;
                }
                let up_solid = cy > 0 && cell_cost[(cy - 1) * cols + cx] <= 0.0;
                let dn_solid = cy + 1 < rows && cell_cost[(cy + 1) * cols + cx] <= 0.0;
                if up_solid && dn_solid {
                    nc[idx] *= 40.0;
                }
                let left_blocked = cx == 0 || {
                    let c = cell_cost[cy * cols + (cx - 1)];
                    c <= 0.0 || c >= 75.0
                };
                let right_blocked = cx + 1 >= cols || {
                    let c = cell_cost[cy * cols + (cx + 1)];
                    c <= 0.0 || c >= 75.0
                };
                if left_blocked && right_blocked {
                    nc[idx] *= 25.0;
                }
                if cy > 0 && cell_cost[(cy - 1) * cols + cx] >= 400.0 {
                    nc[idx] += 25.0;
                }
            }
        }
        nc
    };

    let cspace_edges: &[u8] = if use_cspace && analysis.cspace_edges.len() == total {
        &analysis.cspace_edges
    } else {
        &[]
    };
    let can_ascend = compute_climb_envelope(
        cols,
        rows,
        &is_solid,
        &nav_cost,
        cspace_edges,
        &mech_seeds,
        analysis,
        use_cspace,
    );
    let goal_dist = run_gravity_aware_dijkstra_impl(
        cols,
        rows,
        &nav_cost,
        cspace_edges,
        &can_ascend,
        &goal_seeds,
        false,
        None,
        260.0,
    );
    let mech_dist = run_gravity_aware_dijkstra_impl(
        cols,
        rows,
        &nav_cost,
        cspace_edges,
        &can_ascend,
        &mech_seeds,
        false,
        None,
        260.0,
    );

    (
        GuidanceField {
            cols,
            rows,
            cell_cost: nav_cost,
            cspace_edges: cspace_edges.to_vec(),
            can_ascend,
            goal_dist,
            mech_dist,
        },
        fallback_targets,
    )
}

/// Computes which grid cells are reachable upward from real platforms/mechanics within a GM8 double-jump envelope.
fn compute_climb_envelope(
    cols: usize,
    rows: usize,
    is_solid: &[bool],
    cell_cost: &[f32],
    cspace_edges: &[u8],
    mech_seeds: &[usize],
    analysis: &RoomAnalysis,
    use_cspace: bool,
) -> Vec<bool> {
    let climb_budget = if use_cspace { MAX_CLIMB_BUDGET } else { 38 };
    let total = cols * rows;
    let mut best_budget = vec![0u16; total];
    let mut queue = VecDeque::new();

    if use_cspace {
        for ledge in &analysis.standable_ledges {
            let stand_y = (ledge.y - 1 - analysis.player_bbox_rel[3]).clamp(0, analysis.room_h.saturating_sub(1));
            let cy = ((stand_y / GRID_CELL_PX) as usize).min(rows.saturating_sub(1));
            let c0 = (ledge.x0 / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            let c1 = (ledge.x1 / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
            for cx in c0..=c1 {
                let idx = cy * cols + cx;
                if cell_cost[idx] > 0.0 && best_budget[idx] < climb_budget {
                    best_budget[idx] = climb_budget;
                    queue.push_back(idx);
                }
            }
        }
    } else {
        for cy in 0..rows {
            for cx in 0..cols {
                let idx = cy * cols + cx;
                if is_solid[idx] || cell_cost[idx] <= 0.0 {
                    continue;
                }
                let standing = (cy + 1 < rows && is_solid[(cy + 1) * cols + cx]) || cy + 1 == rows;
                if standing {
                    best_budget[idx] = climb_budget;
                    queue.push_back(idx);
                }
            }
        }
    }

    if let Some((px, py)) = analysis.player_start {
        let sx = ((px as i32) / GRID_CELL_PX).clamp(0, cols as i32 - 1) as usize;
        let sy = ((py as i32) / GRID_CELL_PX).clamp(0, rows as i32 - 1) as usize;
        let sidx = sy * cols + sx;
        if best_budget[sidx] < climb_budget {
            best_budget[sidx] = climb_budget;
            queue.push_back(sidx);
        }
    }

    for &midx in mech_seeds {
        if midx < total && best_budget[midx] < climb_budget {
            best_budget[midx] = climb_budget;
            queue.push_back(midx);
        }
    }

    const MOVES: [(i32, i32, u16); 5] = [
        (0, -1, 2),
        (-1, -1, 3),
        (1, -1, 3),
        (-1, 0, 2),
        (1, 0, 2),
    ];

    while let Some(cur) = queue.pop_front() {
        let cur_b = best_budget[cur];
        let cx = (cur % cols) as i32;
        let cy = (cur / cols) as i32;

        for &(dx, dy, base_drain) in &MOVES {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= cols as i32 || ny >= rows as i32 {
                continue;
            }
            if !cspace_edges.is_empty() {
                let ok = match (dx, dy) {
                    (0, -1) => (cspace_edges[cur] & CSPACE_EDGE_UP) != 0,
                    (-1, 0) => (cspace_edges[cur] & CSPACE_EDGE_LEFT) != 0,
                    (1, 0) => (cspace_edges[cur] & CSPACE_EDGE_RIGHT) != 0,
                    (-1, -1) => {
                        ((cspace_edges[cur] & CSPACE_EDGE_UP) != 0
                            && (cspace_edges[cur - cols] & CSPACE_EDGE_LEFT) != 0)
                            || ((cspace_edges[cur] & CSPACE_EDGE_LEFT) != 0
                                && (cspace_edges[cur - 1] & CSPACE_EDGE_UP) != 0)
                    },
                    (1, -1) => {
                        ((cspace_edges[cur] & CSPACE_EDGE_UP) != 0
                            && (cspace_edges[cur - cols] & CSPACE_EDGE_RIGHT) != 0)
                            || ((cspace_edges[cur] & CSPACE_EDGE_RIGHT) != 0
                                && (cspace_edges[cur + 1] & CSPACE_EDGE_UP) != 0)
                    },
                    _ => true,
                };
                if !ok {
                    continue;
                }
            }
            let nidx = (ny as usize) * cols + (nx as usize);
            if use_cspace {
                if cell_cost[nidx] <= 0.0 {
                    continue;
                }
            } else if is_solid[nidx] || cell_cost[nidx] <= 0.0 || cell_cost[nidx] >= 400.0 {
                continue;
            }
            let extra_haz = if !use_cspace && cell_cost[nidx] >= 75.0 { 10 } else { 0 };
            let drain = base_drain + extra_haz;
            if cur_b <= drain {
                continue;
            }
            let new_b = cur_b - drain;
            if new_b > best_budget[nidx] {
                best_budget[nidx] = new_b;
                queue.push_back(nidx);
            }
        }
    }

    best_budget.into_iter().map(|b| b > 0).collect()
}

/// Gravity-aware grid Dijkstra (`forward = false`: backward from goal seeds; `forward = true`: forward from start).
fn run_gravity_aware_dijkstra_impl(
    cols: usize,
    rows: usize,
    cell_cost: &[f32],
    cspace_edges: &[u8],
    can_ascend: &[bool],
    seeds: &[usize],
    forward: bool,
    max_radius_px: Option<f32>,
    unascend_up_mult: f32,
) -> Vec<f32> {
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

    const DIRS: [(i32, i32, u8); 4] = [
        (1, 0, CSPACE_EDGE_RIGHT),
        (-1, 0, CSPACE_EDGE_LEFT),
        (0, 1, CSPACE_EDGE_DOWN),
        (0, -1, CSPACE_EDGE_UP),
    ];
    while let Some(QItem(neg_q, cur)) = pq.pop() {
        let d = (neg_q as f32) / 100.0;
        if max_radius_px.is_some_and(|mr| d > mr) {
            break;
        }
        if d > dist[cur] + 0.01 {
            continue;
        }
        let cx = (cur % cols) as i32;
        let cy = (cur / cols) as i32;
        for &(dx, dy, ebit) in &DIRS {
            if !cspace_edges.is_empty() && (cspace_edges[cur] & ebit) == 0 {
                continue;
            }
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx >= cols as i32 || ny >= rows as i32 {
                continue;
            }
            let next = (ny as usize) * cols + (nx as usize);
            let mult = cell_cost[next];
            if mult <= 0.0 {
                continue;
            }
            let grav_mult = if forward {
                if dy < 0 {
                    if can_ascend[next] { 1.15 } else { unascend_up_mult }
                } else if dy > 0 {
                    0.90
                } else if can_ascend[cur] {
                    1.0
                } else {
                    2.5
                }
            } else if dy > 0 {
                // Reverse step: `next` is BELOW `cur`, meaning forward travel `next -> cur` goes UP
                if can_ascend[cur] { 1.15 } else { unascend_up_mult }
            } else if dy < 0 {
                0.90
            } else if can_ascend[next] || unascend_up_mult < 50.0 {
                1.0
            } else {
                2.5
            };
            let nd = d + (GRID_CELL_PX as f32) * mult * grav_mult;
            if nd + 0.01 < dist[next] {
                dist[next] = nd;
                pq.push(QItem((nd * 100.0) as i64, next));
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

fn archive_key_for(
    x: f64,
    y: f64,
    grounded: bool,
    djump_avail: bool,
    mech_sig: u64,
    time_bucket: u8,
) -> ArchiveCellKey {
    let (cw, ch) = if grounded { (6, 16) } else { (12, 12) };
    ArchiveCellKey {
        cx: (x as i32).div_euclid(cw),
        cy: (y as i32).div_euclid(ch),
        grounded: if grounded { 2 } else if djump_avail { 1 } else { 0 },
        mech_sig,
        time_bucket,
    }
}

fn build_platform_targets(
    analysis: &RoomAnalysis,
    guidance: &GuidanceField,
    fallback_targets: &[(f32, f32)],
) -> Vec<PlatformTarget> {
    let has_mech = !analysis.mechanics.is_empty();
    let mut platforms = Vec::new();
    let cols = analysis.grid_cols;
    let rows = analysis.grid_rows;
    let use_cspace = cols > 0 && rows > 0 && analysis.cspace_safe_count.len() == cols * rows;

    for ledge in &analysis.standable_ledges {
        let width = ledge.x1 - ledge.x0 + 1;
        if width < 6 {
            continue;
        }
        let stand_y = (ledge.y - 1 - analysis.player_bbox_rel[3]) as f32;
        let cy = if use_cspace {
            ((stand_y as i32).clamp(0, analysis.room_h.saturating_sub(1)) / GRID_CELL_PX) as usize
        } else {
            let y_above = (ledge.y - 6).clamp(0, analysis.room_h.saturating_sub(1));
            (y_above / GRID_CELL_PX) as usize
        }
        .min(rows.saturating_sub(1));

        // Split ledge into safe spans using C-Space clearance (or hazard density fallback)
        let mut sx = ledge.x0;
        let mut open_start: Option<i32> = None;
        while sx <= ledge.x1 {
            let cx = ((sx / GRID_CELL_PX) as usize).min(cols.saturating_sub(1));
            let safe = if use_cspace {
                analysis.cspace_safe_count.get(cy * cols + cx).copied().unwrap_or(0) > 0
            } else if cols > 0 && rows > 0 {
                analysis.hazard_density.get(cy * cols + cx).copied().unwrap_or(0) <= 2
            } else {
                true
            };
            if safe {
                if open_start.is_none() {
                    open_start = Some(sx);
                }
            } else if let Some(s0) = open_start.take() {
                if sx - 1 - s0 >= 4 {
                    let s1 = sx - 1;
                    let cx_f = ((s0 + s1) as f32) * 0.5;
                    let heur_px = guidance.heuristic_px(f64::from(cx_f), f64::from(stand_y), fallback_targets, has_mech);
                    platforms.push(PlatformTarget {
                        x0: s0,
                        x1: s1,
                        y: ledge.y,
                        center_x: cx_f,
                        stand_y,
                        heur_px,
                    });
                }
            }
            sx += 4;
        }
        if let Some(s0) = open_start {
            let s1 = ledge.x1;
            if s1 - s0 >= 4 {
                let cx_f = ((s0 + s1) as f32) * 0.5;
                let heur_px = guidance.heuristic_px(f64::from(cx_f), f64::from(stand_y), fallback_targets, has_mech);
                platforms.push(PlatformTarget {
                    x0: s0,
                    x1: s1,
                    y: ledge.y,
                    center_x: cx_f,
                    stand_y,
                    heur_px,
                });
            }
        }
    }

    if platforms.iter().any(|p| p.heur_px.is_finite()) {
        platforms.retain(|p| p.heur_px.is_finite());
    }
    platforms.sort_by(|a, b| a.heur_px.total_cmp(&b.heur_px));
    platforms
}

fn score_archive_cell(
    times_selected: u32,
    grounded: bool,
    heur_px: f32,
    max_heur_px: f32,
    in_avoid_corridor: bool,
    jitter: f32,
) -> f32 {
    let novelty = 1.0 / (1.0 + (times_selected as f32).powf(1.6));
    let ground_mult = if grounded { 2.2 } else { 0.85 };
    let prog = 1.0 - (heur_px / max_heur_px.max(1.0)).clamp(0.0, 1.0);
    let heur_mult = 1.0 + 1.8 * prog;
    let corridor_mult = if in_avoid_corridor { 0.25 } else { 1.0 };
    novelty * ground_mult * heur_mult * corridor_mult + jitter * 0.08
}

/// Clean 1-frame legal actions strictly respecting `held_jump` so Jump never releases+represses on the same frame
/// (unless touching a one-way platform mid-air with Jump held, where a 1-frame repress triggers platform jump & djump refresh).
pub fn enumerate_beam_actions(
    grounded: bool,
    held_jump: bool,
    has_djump: bool,
    near_hazard: bool,
    allow_shoot: bool,
    has_mechanics: bool,
    allow_up_down: bool,
    is_rising: bool,
    near_solid_top: bool,
    on_platform: bool,
) -> Vec<u16> {
    let mut out = Vec::with_capacity(16);
    if grounded {
        out.push(0);
        out.push(MASK_RIGHT);
        out.push(MASK_LEFT);
        if !held_jump {
            out.push(MASK_JUMP);
            out.push(MASK_JUMP | MASK_RIGHT);
            out.push(MASK_JUMP | MASK_LEFT);
            if near_hazard {
                out.push(MASK_JUMP_TAP | MASK_RIGHT);
                out.push(MASK_JUMP_TAP | MASK_LEFT);
            }
        }
    } else if held_jump {
        out.push(MASK_JUMP);
        out.push(MASK_JUMP | MASK_RIGHT);
        out.push(MASK_JUMP | MASK_LEFT);
        out.push(0);
        out.push(MASK_RIGHT);
        out.push(MASK_LEFT);
        if on_platform {
            out.push(MASK_JUMP_REPRESS);
            out.push(MASK_JUMP_REPRESS | MASK_RIGHT);
            out.push(MASK_JUMP_REPRESS | MASK_LEFT);
        }
    } else {
        out.push(0);
        out.push(MASK_RIGHT);
        out.push(MASK_LEFT);
        if has_djump || near_solid_top || on_platform {
            out.push(MASK_JUMP);
            out.push(MASK_JUMP | MASK_RIGHT);
            out.push(MASK_JUMP | MASK_LEFT);
            if near_hazard && (has_djump || on_platform) {
                out.push(MASK_JUMP_TAP | MASK_RIGHT);
                out.push(MASK_JUMP_TAP | MASK_LEFT);
            }
        }
        if is_rising && near_hazard {
            out.push(MASK_JUMP_CACTUS);
            out.push(MASK_JUMP_CACTUS | MASK_RIGHT);
            out.push(MASK_JUMP_CACTUS | MASK_LEFT);
        }
    }

    if allow_shoot && has_mechanics {
        out.push(MASK_RIGHT | MASK_SHOOT_TAP);
        out.push(MASK_LEFT | MASK_SHOOT_TAP);
    }
    if allow_up_down {
        out.push(MASK_UP);
        out.push(MASK_DOWN);
    }
    out
}

fn reconstruct_local_steps(local_nodes: &[LocalGbfsNode], leaf_idx: usize, last_mask: Option<u16>) -> Vec<u16> {
    let mut seq = Vec::new();
    if let Some(m) = last_mask {
        seq.push(m);
    }
    let mut cur = Some(leaf_idx);
    while let Some(idx) = cur {
        let n = &local_nodes[idx];
        if n.parent.is_some() {
            seq.push(n.mask);
        }
        cur = n.parent;
    }
    seq.reverse();
    seq
}

/// Smooth, discontinuity-free climb potential remaining (ballistic jump1 + djump reserve)
/// clamped to `y - goal_ceil_y`, preventing premature jump-release and early double-jumps.
#[inline]
fn useful_climb_reserve(
    strategy: BeamStrategy,
    source_y: f32,
    y: f32,
    vspeed: f32,
    grounded: bool,
    djump_avail: bool,
) -> f32 {
    match strategy {
        BeamStrategy::TargetPlatform { ty, .. } if ty < source_y - 88.0 => {
            let v_up = (-vspeed).max(0.0);
            let rem_ballistic = (v_up * v_up) / 0.8;
            let rem_djump = if djump_avail { 61.25 } else { 0.0 };
            let cap = if grounded {
                86.1 + 61.25
            } else {
                rem_ballistic + rem_djump
            };
            let goal_ceil_y = ty - 22.0;
            let needed_up = (y - goal_ceil_y).max(0.0);
            cap.min(needed_up)
        },
        _ => 0.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn score_local_gbfs_node(
    strategy: BeamStrategy,
    guidance: &GuidanceField,
    target_dist: Option<&[f32]>,
    source_x: f32,
    source_y: f32,
    x: f32,
    y: f32,
    vspeed: f32,
    bbox: Option<[i32; 4]>,
    grounded: bool,
    djump_avail: bool,
    heur_px: f32,
    novelty_bonus: f32,
    depth: usize,
    in_avoid: bool,
) -> f32 {
    let djump_bonus = if !grounded && djump_avail { 2.0 } else { 0.0 };
    let avoid_pen = if in_avoid { 35.0 } else { 0.0 };
    let new_ground_bonus = if grounded && novelty_bonus >= 100.0 { 120.0 } else { 0.0 };
    let depth_f = depth as f32;
    let climb_res = useful_climb_reserve(strategy, source_y, y, vspeed, grounded, djump_avail);

    match strategy {
        BeamStrategy::TargetPlatform { tx, ty, x0, x1, ledge_y } => {
            let landed_on_target = grounded
                && bbox.is_some_and(|[pl, _, pr, pb]| pb + 1 == ledge_y && pl <= x1 && pr >= x0);
            let target_bonus = if landed_on_target { 240.0 } else { 0.0 };
            let local_d = target_dist.and_then(|td| guidance.sample_field_smooth(td, f64::from(x), f64::from(y)));
            let dist_term = if let Some(ld) = local_d {
                ld
            } else {
                let dx = if x < x0 as f32 {
                    (x0 as f32) - x
                } else if x > x1 as f32 {
                    x - (x1 as f32)
                } else {
                    0.0
                };
                let dy = if ty < source_y - 12.0 {
                    if y > ty { (y - ty) * 1.4 } else { (ty - y) * 0.45 }
                } else {
                    (y - ty).abs() * 1.15
                };
                dx.hypot(dy) * 1.1
            };
            let _ = tx;
            let depth_w = if climb_res > 0.0 { 0.25 } else { 0.35 };
            target_bonus + new_ground_bonus - dist_term * 2.6 + climb_res * 2.55 - depth_f * depth_w - heur_px * 0.02
                + djump_bonus - avoid_pen + novelty_bonus * 0.08
        },
        BeamStrategy::GuidanceNovelty | BeamStrategy::WaitThenGuidance { .. } => {
            new_ground_bonus - heur_px * 2.4 - depth_f * 0.35 + novelty_bonus * 0.35 + djump_bonus - avoid_pen
        },
        BeamStrategy::PureExplore { bias_dx, bias_dy } => {
            let dir_prog = bias_dx * (x - source_x) + bias_dy * (y - source_y);
            new_ground_bonus + dir_prog * 1.8 + novelty_bonus * 1.0 - depth_f * 0.35 + djump_bonus - avoid_pen
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_archive_discovery(
    search: &mut ActiveShortcutSearch,
    source_key: ArchiveCellKey,
    parent_node_idx: usize,
    akey: ArchiveCellKey,
    snap: Rc<FastSearchSnapshot>,
    taken_steps: Vec<u16>,
    cur_g: usize,
    new_heur: f32,
    cur_grounded: bool,
    cur_held: u16,
    end_x: f64,
    end_y: f64,
    end_vspeed: f64,
    end_djump: Option<f64>,
    cur_mech_sig: u64,
    room_id: i32,
) {
    let is_new_grounded_ledge = cur_grounded
        && !search.archive.values().any(|c| {
            c.grounded && (c.end_y - end_y).abs() <= 14.0 && (c.end_x - end_x).abs() <= 40.0
        });
    let best_prev_grounded_heur = search
        .archive
        .values()
        .filter(|c| c.grounded)
        .map(|c| c.heur_px)
        .fold(f32::INFINITY, f32::min);
    let (prev_sel, prev_children) = if !cur_grounded {
        search
            .archive
            .get(&akey)
            .and_then(|ex| {
                if !ex.grounded
                    && (end_x - ex.end_x).abs() < 0.5
                    && (end_y - ex.end_y).abs() < 0.5
                    && (end_vspeed - ex.end_vspeed).abs() < 0.15
                    && (cur_held & MASK_JUMP) == (ex.held_mask & MASK_JUMP)
                {
                    Some((ex.times_selected, ex.children_discovered))
                } else {
                    None
                }
            })
            .unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    let child_idx = search.nodes.len();
    search.nodes.push(ArchiveNode {
        parent: Some(parent_node_idx),
        action_frames: taken_steps,
        end_x,
        end_y,
        end_room: room_id,
    });
    search.archive.insert(
        akey,
        ArchiveCell {
            node_idx: child_idx,
            snap,
            g_frames: cur_g,
            heur_px: new_heur,
            grounded: cur_grounded,
            held_mask: cur_held,
            end_x,
            end_y,
            end_vspeed,
            end_djump,
            mech_sig: cur_mech_sig,
            times_selected: prev_sel,
            children_discovered: prev_children,
        },
    );
    if is_new_grounded_ledge {
        let ex = end_x as f32;
        let ey = end_y as f32;
        let is_near_new = |px0: i32, py: i32| -> bool {
            search.platforms.iter().any(|p| {
                p.x0 == px0
                    && p.y == py
                    && (!best_prev_grounded_heur.is_finite() || p.heur_px <= best_prev_grounded_heur + 25.0)
                    && {
                        let dx = if ex < p.x0 as f32 {
                            (p.x0 as f32) - ex
                        } else if ex > p.x1 as f32 {
                            ex - (p.x1 as f32)
                        } else {
                            0.0
                        };
                        let dy = p.stand_y - ey;
                        dx <= 200.0 && (-150.0..=300.0).contains(&dy) && dx.hypot(dy) <= 210.0
                    }
            })
        };
        search.platform_attempts.retain(|&(px0, py), _| !is_near_new(px0, py));
        search.drop_in_attempts.retain(|&(px0, py), _| !is_near_new(px0, py));
        search.platform_best_td.retain(|&(px0, py), _| !is_near_new(px0, py));
    }
    if let Some(src_cell) = search.archive.get_mut(&source_key) {
        src_cell.children_discovered = src_cell.children_discovered.saturating_add(1);
    }

    if search.archive.len() > 1200 {
        prune_archive_cells(&mut search.archive, source_key, 900);
    }
    search.best_landmark_dots = search
        .archive
        .values()
        .filter(|c| c.grounded)
        .take(160)
        .map(|c| {
            let n = &search.nodes[c.node_idx];
            (n.end_room, n.end_x as f32, n.end_y as f32)
        })
        .collect();

    if new_heur + 1.5 < search.best_frontier_heur {
        search.best_frontier_heur = new_heur;
        search.live_trail = build_node_trail(&search.nodes, child_idx);
    }
}

fn select_next_gbfs_burst(
    search: &mut ActiveShortcutSearch,
    best_frame_cap: Option<usize>,
) -> Option<ActiveLocalGbfsBurst> {
    let seed = search.prng.next_u64();
    let has_moving = search.analysis.moving_hazard_count > 0 || search.analysis.moving_solid_count > 0;

    let cell_eligible = |cell: &ArchiveCell| -> bool {
        if let Some(cap) = best_frame_cap {
            if cell.g_frames + 2 >= cap && search.prev_solution_hashes.is_empty() {
                return false;
            }
            if cell.g_frames > cap + 16 {
                return false;
            }
        }
        true
    };

    // (source_key, strategy, target_dist, xy_div, v_scale, max_expansions, max_depth, is_drop_in)
    let mut chosen: Option<(ArchiveCellKey, BeamStrategy, Option<Rc<Vec<f32>>>, i32, f64, usize, usize, bool)> = None;

    // Tier 1: Goal-adjacent direct strike from physics-reachable cells
    let tier1_mod = if search.best_frontier_heur <= 145.0 { 2 } else { 3 };
    if !search.fallback_targets.is_empty() && search.rollouts_run % tier1_mod == 0 {
        let mut best_goal_key: Option<(ArchiveCellKey, f32, u32)> = None;
        for (&key, cell) in &search.archive {
            if !cell_eligible(cell) {
                continue;
            }
            let cx = cell.end_x as f32;
            let cy = cell.end_y as f32;
            let mut straight = f32::INFINITY;
            let mut up_need = f32::INFINITY;
            for &(tx, ty) in &search.fallback_targets {
                let d = (tx - cx).hypot(ty - cy);
                if d < straight {
                    straight = d;
                    up_need = (cy - ty).max(0.0);
                }
            }
            let has_dj = cell.end_djump.is_some_and(|d| d > 0.0);
            let reachable_goal = if cell.grounded {
                up_need <= 148.0 && straight <= 175.0 && cell.heur_px <= 210.0 && cell.times_selected < 4
            } else if has_dj {
                up_need <= 90.0 && straight <= 145.0 && cell.heur_px <= 165.0 && cell.times_selected < 2
            } else {
                up_need <= 32.0 && straight <= 96.0 && cell.heur_px <= 110.0 && cell.times_selected < 2
            };
            if !reachable_goal {
                continue;
            }
            let score_key = cell.heur_px + (cell.times_selected as f32) * 35.0;
            if best_goal_key.map_or(true, |(_, bs, _)| score_key < bs) {
                best_goal_key = Some((key, score_key, cell.times_selected));
            }
        }
        if let Some((gk, _, sel)) = best_goal_key {
            let t1_xy_div = if sel >= 2 { 1 } else { 2 };
            let (v_scale, max_exp, max_d) = match sel {
                0 => (1.00, 1600, 96),
                1 => (1.40, 2600, 108),
                _ => (1.80, 3400, 116),
            };
            chosen = Some((gk, BeamStrategy::GuidanceNovelty, None, t1_xy_div, v_scale, max_exp, max_d, false));
        }
    }

    // Tier 2: Global best C-Space-reachable platform-hop (obstacle-aware forward Dijkstra)
    if chosen.is_none() && (search.rollouts_run % 12 != 11) {
        let grounded_cells: Vec<(ArchiveCellKey, f64, f64, f32, u32)> = search
            .archive
            .iter()
            .filter(|(_, c)| c.grounded && cell_eligible(c))
            .map(|(&k, c)| (k, c.end_x, c.end_y, c.heur_px, c.times_selected))
            .collect();
        let airborne_cells: Vec<(ArchiveCellKey, f64, f64, f32, u32, bool, f64)> = search
            .archive
            .iter()
            .filter(|(_, c)| !c.grounded && cell_eligible(c))
            .map(|(&k, c)| {
                (
                    k,
                    c.end_x,
                    c.end_y,
                    c.heur_px,
                    c.times_selected,
                    c.end_djump.is_some_and(|d| d > 0.0),
                    c.end_vspeed,
                )
            })
            .collect();

        if search.forward_field_cache.len() > 256 {
            search.forward_field_cache.clear();
        }
        let mut best_hop: Option<(ArchiveCellKey, usize, u32, f32, bool)> = None;
        let use_cspace = !search.analysis.cspace_safe_count.is_empty();
        let best_grounded_heur = grounded_cells
            .iter()
            .map(|c| c.3)
            .fold(f32::INFINITY, f32::min);

        for (p_idx, p) in search.platforms.iter().enumerate() {
            let att = search.platform_attempts.get(&(p.x0, p.y)).copied().unwrap_or(0);
            if att >= 3 {
                continue;
            }
            let drop_att = search.drop_in_attempts.get(&(p.x0, p.y)).copied().unwrap_or(0);
            let already_on_ledge = grounded_cells.iter().any(|&(_, gx, gy, _, _)| {
                (gy as f32 - p.stand_y).abs() <= 14.0
                    && (gx as i32) >= p.x0 - 8
                    && (gx as i32) <= p.x1 + 8
            });
            if already_on_ledge {
                continue;
            }
            let prev_best_td = search.platform_best_td.get(&(p.x0, p.y)).copied().unwrap_or(f32::INFINITY);

            // Pick closest reachable cell `c` in jump/fall envelope, ranked by C-Space distance `od`:
            // - Grounded cells always allowed
            // - Drop-in airborne relays near/above the ledge (`eff_dy >= 0.5`, `dx_edge <= 88`, `asel == 0`) allowed on ANY `att` even with `djump == false`
            // - Double-jump airborne relays (`has_dj`, `asel < 2`) allowed on `att >= 2`
            let mut closest_src: Option<(ArchiveCellKey, f64, f64, f32, u32, f32, bool, f32)> = None;
            let include_air = att >= 2;
            let consider_sources = grounded_cells
                .iter()
                .map(|&(k, gx, gy, gh, gsel)| (k, gx, gy, gh, gsel, false, true, 0.0))
                .chain(
                    airborne_cells
                        .iter()
                        .filter(|&&(_, _, _, _, asel, _, _)| asel == 0)
                        .map(|&(k, ax, ay, ah, asel, has_dj, avspeed)| {
                            (k, ax, ay, ah, asel, true, has_dj, avspeed)
                        }),
                );
            for (gk, gx, gy, gheur, gsel, is_air, has_dj, avspeed) in consider_sources {
                let cx = gx as f32;
                let cy = gy as f32;
                let dx_edge = if cx < p.x0 as f32 {
                    (p.x0 as f32) - cx
                } else if cx > p.x1 as f32 {
                    cx - (p.x1 as f32)
                } else {
                    0.0
                };
                let dy = p.stand_y - cy;
                let max_dx = if dy > 0.0 { 220.0 } else { 195.0 };
                if dx_edge > max_dx || !(-160.0..=460.0).contains(&dy) {
                    continue;
                }
                if !is_air && cy - p.stand_y > 142.0 {
                    continue;
                }
                let v_up = (-avspeed as f32).max(0.0);
                let apex_y = cy - (v_up * v_up) / 0.8;
                let eff_dy = p.stand_y - apex_y;
                let max_drop_dx = if has_dj { 56.0 } else { 42.0 };
                let maybe_drop =
                    is_air && drop_att < 2 && gsel == 0 && eff_dy >= 0.5 && dx_edge <= max_drop_dx && (dy <= 96.0 || has_dj);
                let maybe_air_dj =
                    (include_air || (att >= 1 && dy > 120.0 && prev_best_td > 180.0)) && has_dj && eff_dy >= -75.0;
                if is_air && !maybe_drop && !maybe_air_dj {
                    continue;
                }
                let st = dx_edge.hypot(dy);
                let od = if use_cspace {
                    let bkey = search.guidance.cell_coords(gx, gy);
                    let ff = search
                        .forward_field_cache
                        .entry(bkey)
                        .or_insert_with(|| search.guidance.compute_local_forward_field(gx, gy, 960.0));
                    search.guidance.query_min_field_dist(ff, p.x0, p.x1, p.stand_y)
                } else {
                    st
                };
                let is_drop_in = maybe_drop && (!use_cspace || (od.is_finite() && od <= st * 1.45 + 28.0));
                if is_air && !is_drop_in && !maybe_air_dj {
                    continue;
                }
                if use_cspace && (!od.is_finite() || od > 480.0 + dy.max(0.0) * 1.1) {
                    continue;
                }
                let air_bias = if is_drop_in {
                    0.0
                } else if is_air {
                    15.0
                } else {
                    0.0
                };
                let gsel_w = if prev_best_td <= 50.0 && gsel <= 1 {
                    4.0
                } else if att == 1 {
                    26.0
                } else {
                    18.0
                };
                let src_up_pen = if !is_drop_in {
                    ((cy - p.stand_y).max(0.0) - 115.0).max(0.0) * 6.0
                } else {
                    0.0
                };
                let edge_rank = if is_drop_in {
                    od + dy * 0.15 + dx_edge * 0.15 + (gsel as f32) * 40.0
                } else if include_air {
                    od + dx_edge * 0.15 + src_up_pen + (gsel as f32) * if is_air { 16.0 } else { gsel_w } + air_bias
                } else {
                    od + dx_edge * 0.15 + src_up_pen + (gsel as f32) * gsel_w
                };
                if closest_src.map_or(true, |s| edge_rank < s.5) {
                    closest_src = Some((gk, gx, gy, gheur, gsel, edge_rank, is_drop_in, od));
                }
            }

            let Some((sk, sx, sy, _sheur, ssel, _, is_drop, obs_dist)) = closest_src else {
                continue;
            };
            let cx = sx as f32;
            let cy = sy as f32;
            let dx_edge = if cx < p.x0 as f32 {
                (p.x0 as f32) - cx
            } else if cx > p.x1 as f32 {
                cx - (p.x1 as f32)
            } else {
                0.0
            };
            let dy = p.stand_y - cy;
            let straight = dx_edge.hypot(dy);
            let reach_cost = if obs_dist.is_finite() { obs_dist } else { 560.0 + straight };
            let up_px = (cy - p.stand_y).max(0.0);
            let hopeless_up_skip = att >= 1 && dy <= 48.0 && prev_best_td > 165.0;
            let max_att = if up_px > 142.0 || obs_dist > 380.0 + dy.max(0.0) * 1.25 || hopeless_up_skip {
                1
            } else {
                3
            };
            if att >= max_att {
                continue;
            }
            let steep_climb_pen = if up_px > 136.0 { (up_px - 136.0) * 9.0 } else { 0.0 };
            let far_thresh = 250.0 - up_px * 0.55 + (p.stand_y - cy).max(0.0) * 0.8;
            let far_pen = if obs_dist > far_thresh {
                320.0 + (obs_dist - far_thresh) * 2.0
            } else {
                0.0
            };
            let frontier_pen = if best_grounded_heur.is_finite() {
                (p.heur_px - best_grounded_heur).max(0.0) * 1.15
            } else {
                0.0
            };
            let progress_bonus = if best_grounded_heur.is_finite() {
                (best_grounded_heur - p.heur_px).max(0.0).min(260.0) * 0.55
            } else {
                0.0
            };
            let drop_bonus = if is_drop { 320.0 } else { 0.0 };
            let att_step = if prev_best_td <= 85.0 { 190.0 } else { 380.0 };
            let hop_cost = (att as f32) * att_step
                + reach_cost
                + steep_climb_pen
                + far_pen
                + frontier_pen
                - progress_bonus
                - drop_bonus
                + (ssel as f32) * 18.0;

            if best_hop.map_or(true, |b| hop_cost < b.3) {
                best_hop = Some((sk, p_idx, att, hop_cost, is_drop));
            }
        }

        if let Some((sk, p_idx, att, _, is_drop)) = best_hop {
            let p = &search.platforms[p_idx];
            let strat = BeamStrategy::TargetPlatform {
                tx: p.center_x,
                ty: p.stand_y,
                x0: p.x0,
                x1: p.x1,
                ledge_y: p.y,
            };
            let td = Some(Rc::clone(
                search
                    .local_target_cache
                    .entry((p.x0, p.y))
                    .or_insert_with(|| Rc::new(search.guidance.compute_local_target_field(p.x0, p.x1, p.y, 900.0))),
            ));
            let hop_straight = search.archive.get(&sk).map_or(f32::INFINITY, |sc| {
                let scx = sc.end_x as f32;
                let scy = sc.end_y as f32;
                let dx = if scx < p.x0 as f32 {
                    (p.x0 as f32) - scx
                } else if scx > p.x1 as f32 {
                    scx - (p.x1 as f32)
                } else {
                    0.0
                };
                dx.hypot(p.stand_y - scy)
            });
            let (xy_div, v_scale, max_expansions, max_depth) = if is_drop {
                (1, 2.00, 500, 56)
            } else {
                match att {
                    0 => (2, 1.00, 1600, 96),
                    1 => (2, 1.35, 2800, 104),
                    _ => (if hop_straight <= 160.0 { 1 } else { 2 }, 1.80, 3400, 116),
                }
            };
            chosen = Some((sk, strat, td, xy_div, v_scale, max_expansions, max_depth, is_drop));
        } else if !search.platform_attempts.is_empty() && search.rollouts_run % 3 == 2 {
            if search.platform_attempts.values().any(|&a| a == 2 || a == 3) {
                for v in search.platform_attempts.values_mut() {
                    if *v == 2 || *v == 3 {
                        *v = v.saturating_sub(2);
                    }
                }
                search.drop_in_attempts.clear();
            } else {
                search.platform_attempts.clear();
                search.drop_in_attempts.clear();
                search.platform_best_td.clear();
            }
        }
    }

    // Tier 3: Safety-net GuidanceNovelty / PureExplore / airborne djump relays / moving-hazard waits
    if chosen.is_none() {
        let mut best_key: Option<ArchiveCellKey> = None;
        let mut best_score = f32::NEG_INFINITY;
        for (&key, cell) in &search.archive {
            if !cell_eligible(cell) {
                continue;
            }
            let in_avoid = search
                .avoid_corridor_cells
                .contains(&((cell.end_x as i32) / GRID_CELL_PX, (cell.end_y as i32) / GRID_CELL_PX));
            let jitter = search.prng.gen_f32();
            let base_sc = score_archive_cell(
                cell.times_selected,
                cell.grounded,
                cell.heur_px,
                search.initial_heur_px,
                in_avoid,
                jitter,
            );
            let tier3_mult = if cell.grounded {
                1.0
            } else if cell.end_djump.is_some_and(|d| d > 0.0) {
                0.75
            } else {
                0.35
            };
            let repeat_decay = 1.0 / (1.0 + (cell.times_selected as f32) * 1.5);
            let sc = base_sc * tier3_mult * repeat_decay;
            if sc > best_score {
                best_score = sc;
                best_key = Some(key);
            }
        }

        let key = best_key?;
        let cell = search.archive.get(&key)?;
        let cx = cell.end_x as f32;
        let cy = cell.end_y as f32;
        let (mut sum_x, mut sum_y, mut cnt) = (0.0f32, 0.0f32, 0.0f32);
        for ac in search.archive.values() {
            sum_x += ac.end_x as f32;
            sum_y += ac.end_y as f32;
            cnt += 1.0;
        }
        let away_ang = if cnt > 1.0 {
            (cy - sum_y / cnt).atan2(cx - sum_x / cnt)
        } else {
            0.0
        };
        let jitter_ang = ((seed & 0xFFFF) as f32 / 65535.0) * std::f32::consts::TAU;
        let strat = if has_moving && search.config.allow_wait && search.rollouts_run % 6 == 5 {
            BeamStrategy::WaitThenGuidance {
                wait_frames: 6 + ((seed as usize) % 20),
            }
        } else if search.rollouts_run % 2 == 0 {
            BeamStrategy::GuidanceNovelty
        } else {
            let ang = if search.rollouts_run % 3 == 1 {
                away_ang + (jitter_ang - std::f32::consts::PI) * 0.35
            } else {
                jitter_ang
            };
            BeamStrategy::PureExplore {
                bias_dx: ang.cos(),
                bias_dy: ang.sin(),
            }
        };
        let max_depth = match strat {
            BeamStrategy::WaitThenGuidance { wait_frames } => wait_frames + 68,
            _ => 72,
        };
        chosen = Some((key, strat, None, 4, 0.45, 900, max_depth, false));
    }

    let (key, strategy, target_dist, xy_div, v_scale, max_expansions, max_depth, is_drop_in) = chosen?;
    let (
        cell_node_idx,
        cell_snap,
        cell_g_frames,
        cell_held_mask,
        cell_mech_sig,
        cell_end_x,
        cell_end_y,
        cell_end_vspeed,
        cell_djump,
        cell_grounded,
    ) = {
        let cell = search.archive.get_mut(&key)?;
        cell.times_selected = cell.times_selected.saturating_add(1);
        let _ = cell.children_discovered;
        (
            cell.node_idx,
            Rc::clone(&cell.snap),
            cell.g_frames,
            cell.held_mask,
            cell.mech_sig,
            cell.end_x,
            cell.end_y,
            cell.end_vspeed,
            cell.end_djump,
            cell.grounded,
        )
    };

    let root_node = LocalGbfsNode {
        parent: None,
        mask: 0,
        snap: cell_snap,
        g_frames: cell_g_frames,
        depth: 0,
        held_mask: cell_held_mask,
        x: cell_end_x,
        y: cell_end_y,
        vspeed: cell_end_vspeed,
        bbox: None,
        djump: cell_djump,
        grounded: cell_grounded,
        mech_sig: cell_mech_sig,
        prev_pos: (cell_end_x, cell_end_y),
    };
    let root_v_bucket = if cell_grounded {
        (cell_end_y.rem_euclid(1.0) * 3.0).floor().clamp(0.0, 2.0) as i8
    } else {
        ((cell_end_vspeed * v_scale).round() as i32).clamp(-20, 20) as i8
    };
    let root_vkey = LocalVisitKey {
        bx: (cell_end_x as i32).div_euclid(xy_div),
        by: (cell_end_y as i32).div_euclid(xy_div),
        v_bucket: root_v_bucket,
        djump_avail: cell_djump.map(|d| d > 0.0).unwrap_or(false),
        held_jump: (cell_held_mask & MASK_JUMP) != 0,
        grounded: cell_grounded,
        mech_sig: cell_mech_sig,
    };
    let mut visited = HashMap::with_capacity(max_expansions * 2);
    let rv_up = (-cell_end_vspeed).max(0.0);
    let init_apex = ((cell_end_y - (rv_up * rv_up) / 0.8) * 10.0).round() as i32;
    visited.insert(root_vkey, (0, init_apex));
    let mut open = BinaryHeap::with_capacity(max_expansions);
    open.push(LocalQueueItem {
        priority: 0,
        node_idx: 0,
    });
    let mut open_fresh = BinaryHeap::with_capacity(max_expansions);
    open_fresh.push(LocalQueueItem {
        priority: 0,
        node_idx: 0,
    });
    let mut open_escape = BinaryHeap::with_capacity(max_expansions);
    open_escape.push(LocalQueueItem {
        priority: 0,
        node_idx: 0,
    });

    let target_plat_key = match strategy {
        BeamStrategy::TargetPlatform { x0, ledge_y, .. } => Some((x0, ledge_y)),
        _ => None,
    };

    Some(ActiveLocalGbfsBurst {
        source_key: key,
        cell_node_idx,
        cell_mech_sig,
        cell_end_x,
        cell_end_y,
        target_plat_key,
        started_grounded: cell_grounded,
        is_drop_in,
        strategy,
        target_dist,
        xy_div,
        v_scale,
        max_expansions,
        expansions_done: 0,
        max_depth,
        local_nodes: vec![root_node],
        open,
        open_fresh,
        open_escape,
        expanded: vec![false],
        visited,
        target_reached_countdown: None,
        best_saved_td: f32::INFINITY,
        best_saved_dj_td: f32::INFINITY,
        best_td_val: f32::INFINITY,
        best_td_node_idx: None,
        best_dj_td_val: f32::INFINITY,
        best_dj_td_node_idx: None,
        #[cfg(test)]
        best_target_dist: f32::INFINITY,
        #[cfg(test)]
        best_target_pos: (cell_end_x, cell_end_y),
        #[cfg(test)]
        best_target_vspeed: 0.0,
        #[cfg(test)]
        best_target_djump: false,
    })
}

fn record_complete_candidate(
    search: &mut ActiveShortcutSearch,
    node_idx: usize,
    taken_steps: Vec<u16>,
    cand_total: usize,
    cur_min_haz: Option<f64>,
    goal_label: String,
    reach_room: i32,
) {
    let full_seq = reconstruct_steps(&search.nodes, node_idx, &taken_steps);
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
            node_idx,
            extra_frames: taken_steps,
            total_frames: cand_total,
            min_hazard_px: cur_min_haz,
            goal_label,
            reach_room,
            path_hash: phash,
        });
        if search.polish_remaining.is_none() {
            search.polish_remaining = Some(if search.prev_solution_hashes.is_empty() { 4 } else { 10 });
        }
    }
}

fn prune_archive_cells(archive: &mut HashMap<ArchiveCellKey, ArchiveCell>, protected: ArchiveCellKey, keep_max: usize) {
    let mut scored: Vec<(ArchiveCellKey, f32)> = archive
        .iter()
        .filter(|(&k, _)| k != protected)
        .map(|(&k, c)| {
            let s = c.heur_px + (c.times_selected as f32) * 35.0 - if c.grounded { 120.0 } else { 0.0 };
            (k, s)
        })
        .collect();
    scored.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut keep: HashSet<ArchiveCellKey> = scored.into_iter().take(keep_max.saturating_sub(1)).map(|x| x.0).collect();
    keep.insert(protected);
    archive.retain(|k, _| keep.contains(k));
}

fn reconstruct_steps(nodes: &[ArchiveNode], leaf_idx: usize, extra: &[u16]) -> Vec<u16> {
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

fn build_node_trail(nodes: &[ArchiveNode], leaf_idx: usize) -> Vec<ShortcutTrajPoint> {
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

fn hash_steps(steps: &[u16]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    steps.hash(&mut h);
    h.finish()
}

fn smooth_steps_with_oracle<T>(
    init_steps: &[u16],
    init_state: T,
    budget_ms: u128,
    mut try_cand: impl FnMut(&[u16]) -> Option<(Vec<u16>, T)>,
) -> (Vec<u16>, T) {
    let mut best_steps = init_steps.to_vec();
    let mut best_state = init_state;
    let t_smooth = Instant::now();

    // Pass 1: Cancel opposite horizontal zigzags (`Left <-> Right` within 1..=8 frames)
    loop {
        if t_smooth.elapsed().as_millis() >= budget_ms {
            break;
        }
        let mut improved = false;
        let n = best_steps.len();
        'gap_loop: for gap in 1usize..=16usize {
            if gap >= n {
                break;
            }
            for i in 0..(n - gap) {
                if t_smooth.elapsed().as_millis() >= budget_ms {
                    break 'gap_loop;
                }
                let d1 = mask_horiz_dir(best_steps[i]);
                let d2 = mask_horiz_dir(best_steps[i + gap]);
                if d1 != 0 && d1 == -d2 {
                    let mut cand = best_steps.clone();
                    cand[i] &= !(MASK_LEFT | MASK_RIGHT);
                    cand[i + gap] &= !(MASK_LEFT | MASK_RIGHT);
                    if let Some((accepted_steps, st)) = try_cand(&cand) {
                        best_steps = accepted_steps;
                        best_state = st;
                        improved = true;
                        break 'gap_loop;
                    }
                }
            }
        }
        if !improved {
            break;
        }
    }

    // Pass 2: Clean isolated 1-frame `[0, dir, 0]` and 2-frame `[0, dir, dir, 0]` horizontal twitches
    let mut idx = 0usize;
    while idx < best_steps.len() && t_smooth.elapsed().as_millis() < budget_ms {
        let d = mask_horiz_dir(best_steps[idx]);
        let left_zero = idx == 0 || mask_horiz_dir(best_steps[idx - 1]) == 0;
        let right_zero_1 = idx + 1 >= best_steps.len() || mask_horiz_dir(best_steps[idx + 1]) == 0;
        if d != 0 && left_zero && right_zero_1 {
            let mut cand = best_steps.clone();
            cand[idx] &= !(MASK_LEFT | MASK_RIGHT);
            if let Some((accepted_steps, st)) = try_cand(&cand) {
                best_steps = accepted_steps;
                best_state = st;
            }
        } else if d != 0
            && left_zero
            && idx + 1 < best_steps.len()
            && mask_horiz_dir(best_steps[idx + 1]) == d
            && (idx + 2 >= best_steps.len() || mask_horiz_dir(best_steps[idx + 2]) == 0)
        {
            let mut cand = best_steps.clone();
            cand[idx] &= !(MASK_LEFT | MASK_RIGHT);
            cand[idx + 1] &= !(MASK_LEFT | MASK_RIGHT);
            if let Some((accepted_steps, st)) = try_cand(&cand) {
                best_steps = accepted_steps;
                best_state = st;
            }
        }
        idx += 1;
    }

    (best_steps, best_state)
}

#[allow(clippy::too_many_arguments)]
fn smooth_steps_real_engine(
    game: &mut Game,
    base_snapshot: &SimSnapshot,
    vks: &ShortcutVks,
    initial_mouse_pos: (i32, i32),
    steps: &[u16],
    anchor_room: i32,
    goal_mode: ShortcutGoalMode,
    analysis: &RoomAnalysis,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    lang: Language,
) -> Vec<u16> {
    let (smoothed, _) = smooth_steps_with_oracle(steps, (), 40, |cand| {
        let _ = base_snapshot.restore(game);
        let mut held = read_held_mask_from_game(game, vks);
        for (fi, &mask) in cand.iter().enumerate() {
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
            if has_death_obj_only(game, &analysis.death_obj_flags) {
                return None;
            }
            if game.room.id != anchor_room {
                return Some((cand[..=fi].to_vec(), ()));
            }
            let si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
            if check_goal_fast(
                game,
                classifier,
                record_settings.player_mask_override,
                analysis,
                goal_mode,
                si.bbox,
                lang,
            )
            .is_some()
            {
                return Some((cand[..=fi].to_vec(), ()));
            }
        }
        None
    });
    smoothed
}

#[allow(clippy::too_many_arguments)]
fn verify_and_trace_solution(
    game: &mut Game,
    base_snapshot: &SimSnapshot,
    vks: &ShortcutVks,
    initial_mouse_pos: (i32, i32),
    steps: &[u16],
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
        if has_death_obj_only(game, &analysis.death_obj_flags) {
            return None;
        }
        if game.room.id != anchor_room {
            break;
        }
        let phys = inspect_player_physics(game, classifier, record_settings.player_mask_override)?;
        if let Some(hd) = phys.nearest_hazard_px {
            min_hazard_px = Some(min_hazard_px.map_or(hd, |p| p.min(hd)));
        }
        let new_msig = compute_mechanic_sig(game, classifier, analysis);
        let is_mech = new_msig != prev_msig;
        if is_mech {
            mechanics_triggered += 1;
            prev_msig = new_msig;
        }
        let is_jump = (mask & (MASK_JUMP_TAP | MASK_JUMP_REPRESS)) != 0
            || ((mask & MASK_JUMP) != 0 && (prev_held & MASK_JUMP) == 0);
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

    let _ = compute_min_hazard_distance;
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
            0u16,
            MASK_RIGHT | MASK_JUMP_CACTUS,
            MASK_RIGHT,
            MASK_RIGHT | MASK_JUMP_REPRESS,
            MASK_RIGHT | MASK_JUMP,
            MASK_RIGHT | MASK_JUMP_CACTUS, // cactus/release while Jump is held!
            MASK_RIGHT | MASK_JUMP_REPRESS, // double-jump repress while Jump is already held!
            MASK_RIGHT | MASK_JUMP_TAP,
            MASK_LEFT | MASK_SHOOT_TAP,
            MASK_LEFT | MASK_JUMP | MASK_SHOOT,
            MASK_UP | MASK_JUMP_TAP | MASK_SHOOT_TAP,
            MASK_DOWN | MASK_RIGHT,
            0u16,
        ];

        let mut kb = [KeyState::Neutral; 256];
        let mut armed = [false; 256];
        let mut prev_held = 0u16;

        for &mask in &test_masks {
            let (expected_frame, next_held) = build_frame_from_mask(prev_held, mask, &vks, (42, 84));
            apply_mask_to_keyboard_state(&mut kb, &mut armed, mask);

            let mut actual_inputs = Vec::new();
            for (i, state) in kb.iter().enumerate() {
                state.push_key_inputs(i as u8, &mut actual_inputs);
            }
            assert_eq!(actual_inputs, expected_frame.inputs, "mismatch on mask {:#x}", mask);

            for (hold_bit, vk, _, _, _) in vks.slot_pairs() {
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
    fn surrogate_oob_solid_never_creates_fake_floor_while_hazard_blocks_pit() {
        let (rw, rh) = (64, 64);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let solid_px = vec![0u8; (rw * rh) as usize];
        let hazard_px = vec![0u8; (rw * rh) as usize];
        let solid_pref = build_pref_map(&solid_px, rw as usize, rh as usize);
        let hazard_pref = build_pref_map(&hazard_px, rw as usize, rh as usize);

        assert!(!rect_hit_solid(&solid_pref, pw, rel, rw, rh, 32, 56));
        assert!(!rect_hit_hazard(&hazard_pref, pw, rel, rw, rh, 32, 55));
        assert!(rect_hit_hazard(&hazard_pref, pw, rel, rw, rh, 32, 56));

        let phys = SurrogatePhysics {
            max_speed: 3.0,
            gravity: 0.4,
            max_vspeed: 9.0,
            jump1_v: -8.5,
            jump2_v: -7.0,
            vjump_mult: 0.45,
            has_djump: true,
            supports_cactus: true,
        };
        let (_nx, _ny, nv, ndj, _njh, ngr, nop) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                None,
                &[],
                pw,
                rel,
                rw,
                rh,
                32.0,
                55.0,
                0.0,
                true,
                false,
                MASK_JUMP,
                None,
            )
            .expect("djump over bottom pit stays alive");
        assert!((nv - (-6.6)).abs() < 1e-6, "expected jump2_v + gravity = -6.6, got {}", nv);
        assert!(!ndj);
        assert!(!ngr);
        assert!(!nop);
    }

    #[test]
    fn surrogate_grounded_vspeed_accepts_gravity_oscillation_and_clamps_before_gravity() {
        let (rw, rh) = (64, 64);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let mut solid_px = vec![0u8; (rw * rh) as usize];
        for py in 48..rh {
            for px in 0..rw {
                solid_px[(py * rw + px) as usize] = 1;
            }
        }
        let hazard_px = vec![0u8; (rw * rh) as usize];
        let solid_pref = build_pref_map(&solid_px, rw as usize, rh as usize);
        let hazard_pref = build_pref_map(&hazard_px, rw as usize, rh as usize);

        let phys = SurrogatePhysics {
            max_speed: 3.0,
            gravity: 0.4,
            max_vspeed: 9.0,
            jump1_v: -8.5,
            jump2_v: -7.0,
            vjump_mult: 0.45,
            has_djump: true,
            supports_cactus: true,
        };
        let (_nx, _ny, nv, _ndj, _njh, ngr, _nop) = phys
            .sim_with_params(&solid_pref, &hazard_pref, None, &[], pw, rel, rw, rh, 32.0, 39.0, 0.0, true, false, 0, None)
            .expect("standing idle on solid stays alive");
        assert!((nv - 0.4).abs() < 1e-6, "expected gravity-oscillating vspeed 0.4, got {}", nv);
        assert!(ngr, "gravity-oscillating standing state must stay grounded");

        let (_fx, _fy, fv, _fdj, _fjh, fgr, _fop) = phys
            .sim_with_params(&solid_pref, &hazard_pref, None, &[], pw, rel, rw, rh, 32.0, 10.0, 12.0, true, false, 0, None)
            .expect("free fall stays alive");
        assert!((fv - 9.4).abs() < 1e-6, "expected terminal velocity 9.0 + 0.4 = 9.4, got {}", fv);
        assert!(!fgr);
    }

    #[test]
    fn gravity_aware_guidance_prevents_vertical_air_flight_and_routes_around_spikes() {
        // Room 240x400 (30x50 cells of 8px).
        // Floor along bottom rows y=384..399; portal at top-left [8, 8, 32, 32] with an open empty shaft
        // below it on the left, and a stepped platform climb on the right/center with a tight spike choke.
        let cols = 30;
        let rows = 50;
        let mut density = vec![0u8; cols * rows];
        // Tight dense spike barrier at row 34 right above mid-right platform — climb envelope must NOT break across it
        for cx in 18..28 {
            density[34 * cols + cx] = 4;
        }
        let analysis = RoomAnalysis {
            room_id: 1,
            room_name: "rNeedle".to_owned(),
            room_w: 240,
            room_h: 400,
            player_start: Some((20.0, 376.0)),
            warps_and_exits: vec![DetectedObjectTarget {
                object_index: 10,
                name: "objWarp".to_owned(),
                bbox: [8, 8, 32, 32],
                center: (20.0, 20.0),
            }],
            mechanics: Vec::new(),
            all_non_hazard_objects: Vec::new(),
            static_solids: vec![
                [0, 384, 239, 399],   // bottom floor
                [160, 280, 239, 295], // mid-right platform
                [140, 168, 220, 183], // upper-right platform
                [64, 64, 128, 79],    // upper-left approach platform
            ],
            static_platforms: Vec::new(),
            standable_ledges: Vec::new(),
            grid_cols: cols,
            grid_rows: rows,
            hazard_density: density,
            moving_hazard_count: 0,
            moving_solid_count: 0,
            baseline_moving_ids: HashSet::new(),
            open_edges: Vec::new(),
            death_obj_flags: Vec::new(),
            platform_obj_flags: Vec::new(),
            djump_field_ids: Vec::new(),
            player_obj_id: None,
            has_moving_warps: false,
            player_bbox_rel: [-5, -12, 5, 8],
            cspace_safe_count: Vec::new(),
            cspace_edges: Vec::new(),
        };

        // Check has_local_hazard around dense spike row 34 vs open air
        assert!(has_local_hazard(&analysis, 160.0, 272.0));
        assert!(!has_local_hazard(&analysis, 20.0, 20.0));

        let (field, fallback) = build_guidance_field(&analysis, ShortcutGoalMode::Auto);
        let d_left_midair = field.heuristic_px(16.0, 220.0, &fallback, false);
        let d_mid_plat = field.heuristic_px(184.0, 272.0, &fallback, false);
        let d_upper_plat = field.heuristic_px(176.0, 160.0, &fallback, false);
        assert!(d_upper_plat.is_finite());
        assert!(d_mid_plat.is_finite());
        assert!(d_upper_plat < d_mid_plat);
        assert!(d_left_midair > d_upper_plat, "open air shaft must be penalized over real platform climb");
    }

    #[test]
    fn cspace_seals_impossible_pinch_and_preserves_valid_needle_gap() {
        let room_w = 160;
        let room_h = 120;
        let cols = (room_w / GRID_CELL_PX) as usize;
        let rows = (room_h / GRID_CELL_PX) as usize;
        // Solid ceiling [40, 20, 80, 40] + floor across y=104..119 + 16px pinch under y=40 via solid/spike top at y=57
        // On right half (x=88..159), open a 26px vertical gap between [96, 20, 144, 40] and [96, 67, 144, 103] (or y=67..80)
        let solids = vec![
            [0, 104, 159, 119], // bottom floor
            [40, 20, 80, 40],   // ceiling over left pinch (bottom = 40)
            [40, 57, 80, 103],  // obstacle top at 57 -> 16px empty gap y=41..56 (< 21px player height!)
            [96, 20, 144, 40],  // ceiling over right gap (bottom = 40)
            [96, 67, 144, 80],  // platform top at 67 -> 26px gap y=41..66 (player fits at oy=53..58!)
        ];
        let mut blocked_px = vec![0u8; (room_w * room_h) as usize];
        let mut rel = [-5, -12, 5, 8];
        let (cspace, cspace_edges) = compute_cspace_grid(
            room_w,
            room_h,
            cols,
            rows,
            room_w as usize,
            room_h as usize,
            1,
            &mut blocked_px,
            &solids,
            Some((16.0, 95.0)),
            &mut rel,
        );
        // Inside the 16px pinch (x=56..63, y=40..55 -> cy=5..6, cx=7): safe count must be 0
        assert_eq!(cspace[6 * cols + 7], 0, "16px gap must be sealed in C-Space for 21px tall player");
        // Inside the 26px gap (x=112..119, y=48..55 -> cy=6, cx=14): player at oy=53 has bbox [41..61] cleanly inside [41..66]
        assert!(cspace[6 * cols + 14] > 0, "26px gap must remain open in C-Space");
        assert_eq!(
            keep_largest_cc_8x8((1u64 << 0) | (1u64 << 63) | (1u64 << 62)),
            (1u64 << 63) | (1u64 << 62),
            "isolated 1px opposite corner must be stripped from 8x8 C-Space mask"
        );
        let diag = (1u64 << 0) | (1u64 << 9) | (1u64 << 18);
        assert_eq!(keep_largest_cc_8x8(diag), diag, "45-degree diagonal needle gap must stay 8-connected");

        let ledges = compute_standable_ledges(&solids, room_w, room_h);
        let analysis = RoomAnalysis {
            room_id: 2,
            room_name: "rPinch".to_owned(),
            room_w,
            room_h,
            player_start: Some((16.0, 95.0)),
            warps_and_exits: vec![DetectedObjectTarget {
                object_index: 10,
                name: "objWarp".to_owned(),
                bbox: [136, 48, 152, 64],
                center: (144.0, 56.0),
            }],
            mechanics: Vec::new(),
            all_non_hazard_objects: Vec::new(),
            static_solids: solids,
            static_platforms: Vec::new(),
            standable_ledges: ledges,
            grid_cols: cols,
            grid_rows: rows,
            hazard_density: vec![0u8; cols * rows],
            moving_hazard_count: 0,
            moving_solid_count: 0,
            baseline_moving_ids: HashSet::new(),
            open_edges: Vec::new(),
            death_obj_flags: Vec::new(),
            platform_obj_flags: Vec::new(),
            djump_field_ids: Vec::new(),
            player_obj_id: None,
            has_moving_warps: false,
            player_bbox_rel: rel,
            cspace_safe_count: cspace,
            cspace_edges,
        };
        let (field, _) = build_guidance_field(&analysis, ShortcutGoalMode::Auto);
        // The pinch cell itself must have zero cost (impassable) so guidance cannot route through it
        assert_eq!(field.cell_cost[6 * cols + 7], 0.0);
        assert!(field.cell_cost[6 * cols + 14] > 0.0);
    }

    #[test]
    fn standable_ledges_filter_wall_seams_and_clean_jump_actions_never_repress() {
        let solids = vec![
            [0, 544, 31, 575],
            [0, 576, 31, 607],
            [32, 576, 63, 607],
            [64, 464, 79, 479],
        ];
        let ledges = compute_standable_ledges(&solids, 800, 608);
        assert!(
            !ledges.iter().any(|l| l.x0 <= 31 && l.y == 576),
            "occluded vertical wall seam [0..31, 576] must not be a standable ledge"
        );
        assert!(ledges.contains(&StandableLedge { x0: 32, x1: 63, y: 576 }));
        assert!(ledges.contains(&StandableLedge { x0: 64, x1: 79, y: 464 }));

        for grounded in [false, true] {
            for held_jump in [false, true] {
                for has_djump in [false, true] {
                    let actions =
                        enumerate_beam_actions(grounded, held_jump, has_djump, true, true, true, true, true, true, false);
                    assert!(!actions.is_empty());
                    assert!(
                        actions.iter().all(|&m| (m & MASK_JUMP_REPRESS) == 0),
                        "beam solver must never emit same-frame MASK_JUMP_REPRESS when off platform"
                    );
                }
            }
        }
        let plat_held = enumerate_beam_actions(false, true, false, false, false, false, false, false, false, true);
        assert!(
            plat_held.contains(&MASK_JUMP_REPRESS),
            "mid-air held_jump on platform must emit MASK_JUMP_REPRESS for platform jump"
        );
    }

    #[test]
    fn warp_and_mechanic_filters_reject_save_triggers_and_fade_overlays() {
        assert!(is_warp_object_name("o_venuswarp"));
        assert!(!is_warp_object_name("oloadingfadedoor"));
        assert!(!is_warp_object_name("o_backtoexit"));
        assert!(is_non_mechanic_object_name("o_venussave"));
        assert!(is_mechanic_object_name("objbutton"));
        assert!(!crate::game::recording::overlay::is_hazard_name("bulletblock"));
    }

    #[test]
    fn surrogate_oneway_platform_allows_pass_through_and_side_touch_djump_refresh() {
        let (rw, rh) = (128, 128);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let solid_px = vec![0u8; (rw * rh) as usize];
        let mut hazard_px = vec![0u8; (rw * rh) as usize];
        // One-way platform at [48, 64, 79, 79]
        let plats = vec![[48, 64, 79, 79]];
        let mut plat_px = vec![0u8; (rw * rh) as usize];
        for py in 64..=79 {
            for px in 48..=79 {
                plat_px[(py * rw + px) as usize] = 1;
            }
        }
        // Cover the entire top of the platform with spikes [48, 48, 79, 63] so standing on top is lethal,
        // while side-brushing the lower side of the platform (y = 70, x = 42 -> right edge 47 touches 48!) is safe.
        for py in 48..=63 {
            for px in 48..=79 {
                hazard_px[(py * rw + px) as usize] = 1;
            }
        }
        let solid_pref = build_pref_map(&solid_px, rw as usize, rh as usize);
        let hazard_pref = build_pref_map(&hazard_px, rw as usize, rh as usize);
        let plat_pref = build_pref_map(&plat_px, rw as usize, rh as usize);
        let phys = SurrogatePhysics {
            max_speed: 3.0,
            gravity: 0.4,
            max_vspeed: 9.0,
            jump1_v: -8.5,
            jump2_v: -7.0,
            vjump_mult: 0.45,
            has_djump: true,
            supports_cactus: true,
        };

        // (a) Rising from below passes through the one-way platform cleanly
        let (_rx, ry, rv, _rdj, _rjh, rgr, _rop) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                Some(&plat_pref),
                &plats,
                pw,
                rel,
                rw,
                rh,
                20.0,
                76.0,
                -5.0,
                true,
                true,
                MASK_JUMP | MASK_RIGHT,
                None,
            )
            .expect("rising sideways/upwards near platform must not be blocked");
        assert!(ry < 76.0 && rv < 0.0 && !rgr);

        // (b) Falling onto an un-spiked platform from above lands on top (`stand_y = 64 - 1 - 8 = 55`)
        let empty_haz = vec![0u32; pw * (rh as usize + 1)];
        let (_lx, ly, lv, ldj, _ljh, lgr, _lop) = phys
            .sim_with_params(
                &solid_pref,
                &empty_haz,
                Some(&plat_pref),
                &plats,
                pw,
                rel,
                rw,
                rh,
                64.0,
                54.0,
                3.0,
                false,
                false,
                0,
                None,
            )
            .expect("falling onto platform top from above must land safely");
        assert!((ly - 55.0).abs() < 1e-6 && lv.abs() < 1e-6 && lgr && ldj);

        // (c) Side-brushing platform at x=43, y=85 (bbox [38, 73, 48, 93], overlapping platform [48..79, 64..79]
        // while staying safely below spikes [48..79, 48..63]) with djump ALREADY spent (`dj = false`):
        // pressing jump executes full jump1 (-8.5 + 0.4 = -8.1) and restores djump!
        let (sx, _sy, sv, sdj, sjh, sgr, _sop) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                Some(&plat_pref),
                &plats,
                pw,
                rel,
                rw,
                rh,
                43.0,
                85.0,
                1.0,
                false,
                false,
                MASK_RIGHT | MASK_JUMP,
                None,
            )
            .expect("side-brushing spiked-top platform mid-air must survive and refresh djump");
        assert!(sx > 43.0);
        assert!((sv - (-8.1)).abs() < 1e-6, "expected full jump1_v + gravity = -8.1, got {}", sv);
        assert!(sdj, "platform jump must restore double jump");
        assert!(sjh && !sgr);
    }

    #[test]
    fn surrogate_anti_zigzag_avoids_horizontal_wobble_on_vertical_climb() {
        let (rw, rh) = (96, 160);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let mut solid_px = vec![0u8; (rw * rh) as usize];
        // Bottom floor y=144..159
        for py in 144..rh {
            for px in 0..rw {
                solid_px[(py * rw + px) as usize] = 1;
            }
        }
        let hazard_px = vec![0u8; (rw * rh) as usize];
        let solid_pref = build_pref_map(&solid_px, rw as usize, rh as usize);
        let hazard_pref = build_pref_map(&hazard_px, rw as usize, rh as usize);
        let phys = SurrogatePhysics {
            max_speed: 3.0,
            gravity: 0.4,
            max_vspeed: 9.0,
            jump1_v: -8.5,
            jump2_v: -7.0,
            vjump_mult: 0.45,
            has_djump: true,
            supports_cactus: true,
        };
        let goal_bboxes = vec![[40, 20, 56, 36]];
        // Simple Euclidean-to-goal distance map on 1px grid
        let mut dist1 = vec![u16::MAX; (rw * rh) as usize];
        for py in 0..rh {
            for px in 0..rw {
                let d = (((px - 48_i32).pow(2) + (py - 28_i32).pow(2)) as f64).sqrt().round() as u16;
                dist1[(py * rw + px) as usize] = d;
            }
        }
        let (res_opt, _) = FastSurrogatePlanner::run_astar_core(
            &phys,
            rw,
            rh,
            pw,
            rel,
            &solid_pref,
            &hazard_pref,
            &[],
            &[],
            &[],
            1,
            &goal_bboxes,
            &[(48.0, 135.0, 0.0, true, false, true)],
            1,
            &dist1,
            1.4,
            1.0,
            8000,
            90,
            None,
        );
        let (_root_idx, seq, _ex, ey) = res_opt.expect("vertical climb A* must reach overhead goal");
        assert!(ey <= 50.0, "expected end y near overhead goal, got {}", ey);

        let mut reversals = 0usize;
        let mut last_dir = 0i8;
        for &m in &seq {
            let d = mask_horiz_dir(m);
            if d != 0 {
                if last_dir != 0 && d != last_dir {
                    reversals += 1;
                }
                last_dir = d;
            }
        }
        assert_eq!(reversals, 0, "vertical climb must have zero zigzags, seq={:?}", seq);
    }

    #[test]
    fn archive_cell_priority_decays_dead_ends() {
        let dead_end = score_archive_cell(8, true, 200.0, 600.0, false, 0.0);
        let fresh_far_plat = score_archive_cell(0, true, 480.0, 600.0, false, 0.0);
        let fresh_close_plat = score_archive_cell(0, true, 180.0, 600.0, false, 0.0);
        assert!(fresh_far_plat > dead_end, "heavily retried dead end must decay below unvisited platforms");
        assert!(fresh_close_plat > fresh_far_plat);

        let normal = score_archive_cell(0, true, 200.0, 600.0, false, 0.0);
        let rescan_pen = score_archive_cell(0, true, 200.0, 600.0, true, 0.0);
        assert!(normal > rescan_pen);
    }

    #[test]
    #[ignore]
    fn diag_aleph_needle() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I Wanna Aleph Needle\I Wanna Aleph Needle.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\shortcut finder test\save1.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("SKIP diag_aleph_needle: files missing");
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_diag_aleph");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut exe_bytes = std::fs::read(&exe_path).expect("read exe");
        let assets = gm8exe::reader::from_exe(&mut exe_bytes, None::<fn(&str)>, false, true).expect("parse exe");

        // Dump matching scripts & player object events before launching game
        println!("=== SCRIPTS matching player/jump/move/align/shoot/kill ===");
        for (sid, s) in assets.scripts.iter().enumerate() {
            let Some(s) = s else { continue; };
            let sname = String::from_utf8_lossy(&s.name.0);
            let sl = sname.to_lowercase();
            if sl.contains("player") || sl.contains("jump") || sl.contains("move") || sl.contains("align") || sl.contains("shoot") || sl.contains("kill") {
                let src = String::from_utf8_lossy(&s.source.0);
                let trunc: String = src.chars().take(2500).collect();
                println!("--- SCRIPT #{} '{}' (len={}) ---\n{}", sid, sname, src.len(), trunc);
            }
        }
        println!("=== PLAYER OBJECT EVENTS ===");
        for (oid, obj) in assets.objects.iter().enumerate() {
            let Some(obj) = obj else { continue; };
            let oname = String::from_utf8_lossy(&obj.name.0);
            let ol = oname.to_lowercase();
            if ol == "player" || ol.starts_with("player") {
                println!("--- OBJECT #{} '{}' (parent={}) ---", oid, oname, obj.parent_index);
                for (ev_type, ev_list) in obj.events.iter().enumerate() {
                    for (ev_sub, actions) in ev_list {
                        for (ai, act) in actions.iter().enumerate() {
                            for (pi, ps) in act.param_strings.iter().enumerate() {
                                let txt = String::from_utf8_lossy(&ps.0);
                                if !txt.trim().is_empty() {
                                    println!("  ev=({},{}) act={}#{} kind={} p[{}]:\n{}", ev_type, ev_sub, ai, act.id, act.action_kind, pi, txt);
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut game = crate::game::Game::launch(
            assets,
            exe_path,
            Vec::new(),
            Some(temp_dir.clone()),
            encoding_rs::SHIFT_JIS,
            false,
            0,
            None,
            crate::game::PlayType::Record,
        )
        .expect("launch game");

        let save = crate::game::savestate::SaveState::from_file(
            &save_path,
            &mut crate::game::savestate::Buffer::new(),
        )
        .expect("load save1.bin");
        let (_rep, game_renderer_state) = save.load_into(&mut game);
        let ui_renderer_state = game.renderer.state();

        let record_settings = RecordSettings::load_or_default(std::path::Path::new(r"C:\TAS Emulator"));
        let mut classifier = ObjectClassifier::new();
        let analysis = RoomAnalysis::analyze(
            &mut game,
            &game_renderer_state,
            &ui_renderer_state,
            &mut classifier,
            &record_settings,
        );

        println!("=== ROOM ANALYSIS ===");
        println!(
            "room={} ({}) {}x{} start={:?} solids={} moving_haz={} moving_sol={} djump_fids={:?}",
            analysis.room_id,
            analysis.room_name,
            analysis.room_w,
            analysis.room_h,
            analysis.player_start,
            analysis.static_solids.len(),
            analysis.moving_hazard_count,
            analysis.moving_solid_count,
            analysis.djump_field_ids,
        );
        for w in &analysis.warps_and_exits {
            println!("  WARP: obj={} '{}' bbox={:?}", w.object_index, w.name, w.bbox);
        }
        for m in &analysis.mechanics {
            println!("  MECH: obj={} '{}' bbox={:?}", m.object_index, m.name, m.bbox);
        }
        {
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                if oid >= 0 && analysis.death_obj_flags.get(oid as usize).copied().unwrap_or(false) {
                    let nm = game
                        .assets
                        .objects
                        .get_asset(oid)
                        .map(|o| o.name.decode(game.encoding).into_owned())
                        .unwrap_or_default();
                    println!("  LIVE DEATH-FLAGGED OBJ at start: oid={} name={}", oid, nm);
                }
            }
        }
        println!("Solids near start (x<=128, y>=440):");
        for b in &analysis.static_solids {
            if b[0] <= 128 && b[3] >= 440 {
                println!("  solid bbox={:?}", b);
            }
        }

        if let Some(sinfo) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) {
            println!("Initial player: x={} y={} bbox={:?} djump={:?}", sinfo.x, sinfo.y, sinfo.bbox, sinfo.djump);
        }
        // Print all objPlayer fields
        {
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                if Some(oid) == analysis.player_obj_id || classifier.category_of(oid) == HitboxCategory::Player {
                    let mut fnames: Vec<(String, String)> = inst
                        .fields
                        .borrow()
                        .iter()
                        .filter_map(|(&fid, val)| {
                            let fnm = game.compiler.get_field_name(fid)?;
                            Some((fnm, format!("{:?}", val)))
                        })
                        .collect();
                    fnames.sort_by(|a, b| a.0.cmp(&b.0));
                    println!("Player fields ({}): {:?}", fnames.len(), fnames);
                    break;
                }
            }
        }

        let root_fast = FastSearchSnapshot::capture(&game);
        let vks = ShortcutVks::resolve();
        let mpos = (game.input.mouse_x(), game.input.mouse_y());
        game.virtual_fs = true;
        game.speculative_sim = true;
        game.renderer.set_suppress_draws(true);
        game.audio.set_suppress_output(true);

        // Test 1: walk LEFT into left wall
        println!("=== TEST 1: Walk LEFT 12 frames ===");
        root_fast.restore(&mut game);
        let mut held = 0u16;
        for f in 1..=12 {
            let (fr, nh) = build_frame_from_mask(held, MASK_LEFT, &vks, mpos);
            held = nh;
            let ok = step_sim_frame(&mut game, &fr);
            let s = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis);
            if let Some(si) = s {
                let g = check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed);
                println!("  f={}: ok={} x={:.2} y={:.2} bbox={:?} vspd={:.2} ground={}", f, ok, si.x, si.y, si.bbox, si.vspeed, g);
            } else {
                println!("  f={}: DIED/MISSING", f);
                break;
            }
        }

        // Test 2: Single full jump LEFT/neutral for 25 frames + climb left wall check
        println!("=== TEST 2: Hold JUMP for 25 frames (neutral) ===");
        root_fast.restore(&mut game);
        held = 0;
        for f in 1..=25 {
            let (fr, nh) = build_frame_from_mask(held, MASK_JUMP, &vks, mpos);
            held = nh;
            let ok = step_sim_frame(&mut game, &fr);
            if let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) {
                let g = check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed);
                println!("  f={}: ok={} x={:.2} y={:.2} bbox={:?} vspd={:.3} dj={:?} g={}", f, ok, si.x, si.y, si.bbox, si.vspeed, si.djump, g);
            } else {
                println!("  f={}: DIED/MISSING", f);
                break;
            }
        }

        // Test 3: Compare MASK_JUMP_REPRESS vs clean 1-frame release + press
        println!("=== TEST 3a: Hold JUMP 12f then MASK_JUMP_REPRESS + hold 12f ===");
        root_fast.restore(&mut game);
        held = 0;
        for f in 1..=24 {
            let mask = if f == 13 { MASK_JUMP_REPRESS } else { MASK_JUMP };
            let (fr, nh) = build_frame_from_mask(held, mask, &vks, mpos);
            held = nh;
            let _ = step_sim_frame(&mut game, &fr);
            if f >= 11 {
                if let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) {
                    println!("  f={}: y={:.2} vspd={:.3} dj={:?}", f, si.y, si.vspeed, si.djump);
                }
            }
        }

        println!("=== TEST 3b: Hold JUMP 12f, 1f release (0), then MASK_JUMP 12f ===");
        root_fast.restore(&mut game);
        held = 0;
        for f in 1..=25 {
            let mask = if f == 13 { 0 } else { MASK_JUMP };
            let (fr, nh) = build_frame_from_mask(held, mask, &vks, mpos);
            held = nh;
            let _ = step_sim_frame(&mut game, &fr);
            if f >= 11 {
                if let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) {
                    println!("  f={}: y={:.2} vspd={:.3} dj={:?}", f, si.y, si.vspeed, si.djump);
                }
            }
        }

        // Test 4: Microbenchmark FastSearchSnapshot capture/restore/step
        println!("=== TEST 4: Benchmark 500 iterations ===");
        let t0 = Instant::now();
        for _ in 0..500 {
            root_fast.restore(&mut game);
        }
        let restore_us = t0.elapsed().as_micros() as f64 / 500.0;

        let t1 = Instant::now();
        for _ in 0..500 {
            let _c = FastSearchSnapshot::capture(&game);
        }
        let capture_us = t1.elapsed().as_micros() as f64 / 500.0;

        root_fast.restore(&mut game);
        let (fr0, _) = build_frame_from_mask(0, MASK_RIGHT, &vks, mpos);
        let t2 = Instant::now();
        for _ in 0..500 {
            let _ = step_sim_frame(&mut game, &fr0);
        }
        let step_us = t2.elapsed().as_micros() as f64 / 500.0;
        println!(
            "TIMINGS: restore={:.1} us | capture={:.1} us | step_sim_frame={:.1} us",
            restore_us, capture_us, step_us
        );

        // === HOP 2 GEOMETRY & PHYSICS DIAGNOSTIC ===
        println!("=== HOP 2 OBJECTS (x in 144..336, y in 440..608) ===");
        {
            let mut objs: Vec<(i32, i32, String, String, [i32; 4])> = Vec::new();
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                let cat = classifier.category_of(oid);
                if matches!(cat, HitboxCategory::Ignore) && !inst.solid.get() {
                    continue;
                }
                let mask_id = {
                    let m = inst.mask_index.get();
                    if m >= 0 { m } else { inst.sprite_index.get() }
                };
                let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
                if let Some(bb) = compute_gm8_bbox_i32(inst, spr) {
                    if bb[2] >= 144 && bb[0] <= 336 && bb[3] >= 440 && bb[1] <= 608 {
                        let nm = game
                            .assets
                            .objects
                            .get_asset(oid)
                            .map(|o| o.name.decode(game.encoding).into_owned())
                            .unwrap_or_default();
                        objs.push((bb[0], bb[1], format!("{:?}", cat), nm, bb));
                    }
                }
            }
            objs.sort_by_key(|o| (o.0, o.1));
            for (_, _, cat, nm, bb) in objs {
                println!("  OBJ [{}] '{}' bbox={:?}", cat, nm, bb);
            }
        }
        println!("=== HOP 2 STANDABLE LEDGES (x in 144..360, y in 430..608) ===");
        for l in &analysis.standable_ledges {
            if l.x1 >= 144 && l.x0 <= 360 && l.y >= 430 && l.y <= 608 {
                println!("  LEDGE x=[{}..{}] y={}", l.x0, l.x1, l.y);
            }
        }

        // === TEST A: Cactus Corner on block [240, 528, 271, 559] ===
        println!("=== TEST A: CACTUS CORNER [240,528,271,559] ===");
        let set_player_pos = |game: &mut Game, px: f64, py: f64| {
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                if Some(inst.object_index.get()) == analysis.player_obj_id {
                    inst.x.set(px.into());
                    inst.y.set(py.into());
                    inst.xprevious.set(px.into());
                    inst.yprevious.set(py.into());
                    inst.vspeed.set(0.0.into());
                    inst.hspeed.set(0.0.into());
                    break;
                }
            }
        };
        for &tx in &[234.0f64, 234.5, 235.0, 235.5, 236.0, 237.0] {
            for &ty in &[518.5f64, 519.0, 519.4] {
                for &(label, mask) in &[("0", 0u16), ("J+R", MASK_JUMP | MASK_RIGHT)] {
                    root_fast.restore(&mut game);
                    set_player_pos(&mut game, tx, ty);
                    let (fr, _) = build_frame_from_mask(0, mask, &vks, mpos);
                    if step_sim_frame(&mut game, &fr) {
                        if let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) {
                            let gr = check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed);
                            println!(
                                "  ALIVE ({:.1},{:.1}) mask={}: -> ({:.2},{:.2}) v={:+.2} dj={:?} g={}",
                                tx, ty, label, si.x, si.y, si.vspeed, si.djump, gr
                            );
                        }
                    }
                }
            }
        }

        // === TEST B: Subpixel-Y on [144..175, 576] ===
        println!("=== TEST B: SUBPIXEL-Y on (175.0, sy) ===");
        for &sy in &[566.51f64, 566.55, 566.60, 566.70, 566.90] {
            for &pause_len in &[0usize, 3, 4, 5] {
                root_fast.restore(&mut game);
                set_player_pos(&mut game, 175.0, sy);
                let mut hmask = 0u16;
                let mut max_x = 175.0f64;
                let mut min_y_at_max_x = 999.0f64;
                let mut cur_x = 175.0f64;
                let mut pause_rem = pause_len;
                let mut pause_trig = false;
                let mut landed_pos: Option<(f64, f64, usize)> = None;
                let mut steps = 0usize;
                for f in 0..(12 + pause_len + 46) {
                    let mask = if f == 0 {
                        MASK_JUMP | MASK_RIGHT
                    } else if f < 12 {
                        MASK_RIGHT
                    } else {
                        if !pause_trig && pause_rem > 0 && cur_x >= 247.0 {
                            pause_trig = true;
                        }
                        if pause_trig && pause_rem > 0 {
                            pause_rem -= 1;
                            MASK_JUMP
                        } else {
                            MASK_JUMP | MASK_RIGHT
                        }
                    };
                    let (fr, nh) = build_frame_from_mask(hmask, mask, &vks, mpos);
                    hmask = nh;
                    if !step_sim_frame(&mut game, &fr) {
                        break;
                    }
                    let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) else {
                        break;
                    };
                    steps = f + 1;
                    cur_x = si.x;
                    if si.x > max_x || (si.x == max_x && si.y < min_y_at_max_x) {
                        max_x = si.x;
                        min_y_at_max_x = si.y;
                    }
                    if check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed) && si.x >= 280.0 {
                        landed_pos = Some((si.x, si.y, steps));
                        break;
                    }
                }
                if let Some((lx, ly, lf)) = landed_pos {
                    println!(
                        "  LANDED! sy={:.2} pause_len={} -> ({:.1},{:.1}) frames={}",
                        sy, pause_len, lx, ly, lf
                    );
                } else {
                    println!(
                        "  sy={:.2} pause_len={} -> max_x={:.1} y={:.2} len={}",
                        sy, pause_len, max_x, min_y_at_max_x, steps
                    );
                }
            }
        }

        // === TEST C: Cactus-Release on j1_hold=2 ===
        println!("=== TEST C: CACTUS-RELEASE on j1_hold=2 ===");
        root_fast.restore(&mut game);
        set_player_pos(&mut game, 175.0, 566.9);
        let snap_c = FastSearchSnapshot::capture(&game);
        let mut c_landed = 0usize;
        let mut c_misses: Vec<(f64, f64, usize, usize, usize, Vec<(f64, f64, f64, bool)>)> = Vec::new();
        for cac_f in 3usize..=7 {
            for dj_f in 10usize..=14 {
                for &pause_len in &[0usize, 3, 5] {
                    snap_c.restore(&mut game);
                    let mut hmask = 0u16;
                    let mut trace: Vec<(f64, f64, f64, bool)> = Vec::with_capacity(64);
                    let mut max_x = 175.0f64;
                    let mut min_y_at_max_x = 999.0f64;
                    let mut cur_x = 175.0f64;
                    let mut pause_rem = pause_len;
                    let mut pause_trig = false;
                    let mut landed = false;
                    for f in 0..(dj_f + pause_len + 46) {
                        let mask = if f < 2 {
                            MASK_JUMP | MASK_RIGHT
                        } else if f < dj_f {
                            MASK_RIGHT
                        } else {
                            if !pause_trig && pause_rem > 0 && cur_x >= 247.0 {
                                pause_trig = true;
                            }
                            if pause_trig && pause_rem > 0 {
                                pause_rem -= 1;
                                MASK_JUMP
                            } else {
                                MASK_JUMP | MASK_RIGHT
                            }
                        };
                        let (mut fr, nh) = build_frame_from_mask(hmask, mask, &vks, mpos);
                        if f == cac_f {
                            fr.inputs.push(replay::Input::KeyRelease(vks.jump));
                        }
                        hmask = nh;
                        if !step_sim_frame(&mut game, &fr) {
                            break;
                        }
                        let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) else {
                            break;
                        };
                        cur_x = si.x;
                        let dj = si.djump.map(|d| d > 0.0).unwrap_or(false);
                        trace.push((si.x, si.y, si.vspeed, dj));
                        if si.x > max_x || (si.x == max_x && si.y < min_y_at_max_x) {
                            max_x = si.x;
                            min_y_at_max_x = si.y;
                        }
                        if check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed) && si.x >= 280.0 {
                            landed = true;
                            c_landed += 1;
                            if c_landed <= 3 {
                                println!(
                                    "  C-LANDED! cac_f={} dj_f={} pause_len={} -> ({:.1},{:.1}) frames={}",
                                    cac_f, dj_f, pause_len, si.x, si.y, trace.len()
                                );
                                for (i, &(tx, ty, tv, tdj)) in trace.iter().enumerate() {
                                    println!("    f={:2}: ({:.1},{:.1}) v={:+.2} dj={}", i + 1, tx, ty, tv, tdj);
                                }
                            }
                            break;
                        }
                    }
                    if !landed && max_x >= 230.0 {
                        c_misses.push((max_x, min_y_at_max_x, cac_f, dj_f, pause_len, trace));
                    }
                }
            }
        }
        c_misses.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.total_cmp(&b.1)));
        println!("Test C done: landed={}, near_misses={}", c_landed, c_misses.len());
        for (mx, my, cf, df, pl, tr) in c_misses.into_iter().take(3) {
            println!(
                "  C-MISS: max_x={:.1} y={:.2} (cac_f={} dj_f={} pause_len={}) len={}",
                mx, my, cf, df, pl, tr.len()
            );
            for (i, &(tx, ty, tv, tdj)) in tr.iter().enumerate().skip(tr.len().saturating_sub(12)) {
                println!("    f={:2}: ({:.1},{:.1}) v={:+.2} dj={}", i + 1, tx, ty, tv, tdj);
            }
        }

        // === TEST D: Exact safe y band at x = 247..262 ===
        println!("=== TEST D: SAFE Y BAND (y in 476..=492) ===");
        for &tx in &[247.0f64, 250.0, 253.0, 256.0, 259.0, 262.0] {
            let mut safe_ys = Vec::new();
            for ty_i in 476i32..=492 {
                root_fast.restore(&mut game);
                set_player_pos(&mut game, tx, f64::from(ty_i));
                let (fr, _) = build_frame_from_mask(0, 0, &vks, mpos);
                if step_sim_frame(&mut game, &fr)
                    && fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis).is_some()
                {
                    safe_ys.push(ty_i);
                }
            }
            println!("  x={:.0}: safe y = {:?}", tx, safe_ys);
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }

    #[test]
    #[ignore]
    fn diag_upper_left() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I Wanna Aleph Needle\I Wanna Aleph Needle.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\shortcut finder test\save1.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("SKIP diag_upper_left: files missing");
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_diag_ul");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut exe_bytes = std::fs::read(&exe_path).expect("read exe");
        let assets = gm8exe::reader::from_exe(&mut exe_bytes, None::<fn(&str)>, false, true).expect("parse exe");
        let mut game = crate::game::Game::launch(
            assets,
            exe_path,
            Vec::new(),
            Some(temp_dir.clone()),
            encoding_rs::SHIFT_JIS,
            false,
            0,
            None,
            crate::game::PlayType::Record,
        )
        .expect("launch game");

        let save = crate::game::savestate::SaveState::from_file(
            &save_path,
            &mut crate::game::savestate::Buffer::new(),
        )
        .expect("load save1.bin");
        let (_rep, game_renderer_state) = save.load_into(&mut game);
        let ui_renderer_state = game.renderer.state();

        let record_settings = RecordSettings::load_or_default(std::path::Path::new(r"C:\TAS Emulator"));
        let mut classifier = ObjectClassifier::new();
        let analysis = RoomAnalysis::analyze(
            &mut game,
            &game_renderer_state,
            &ui_renderer_state,
            &mut classifier,
            &record_settings,
        );

        let root_fast = FastSearchSnapshot::capture(&game);
        let vks = ShortcutVks::resolve();
        let mpos = (game.input.mouse_x(), game.input.mouse_y());
        game.virtual_fs = true;
        game.speculative_sim = true;
        game.renderer.set_suppress_draws(true);
        game.audio.set_suppress_output(true);

        let set_player_pos = |game: &mut Game, px: f64, py: f64| {
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                if Some(inst.object_index.get()) == analysis.player_obj_id {
                    inst.x.set(px.into());
                    inst.y.set(py.into());
                    inst.xprevious.set(px.into());
                    inst.yprevious.set(py.into());
                    inst.vspeed.set(0.0.into());
                    inst.hspeed.set(0.0.into());
                    break;
                }
            }
        };

        // Step 1: Build exact 1px prefix-sum solid & hazard maps and compute full room platform graph
        {
            let t_all = Instant::now();
            let (guidance, _) = build_guidance_field(&analysis, ShortcutGoalMode::Auto);
            let platforms = build_platform_targets(&analysis, &guidance, &[]);

            let rw = analysis.room_w as usize;
            let rh = analysis.room_h as usize;
            let pw = rw + 1;
            let rel = analysis.player_bbox_rel;

            let build_pref = |grid: &[u8]| -> Vec<u32> {
                let mut pref = vec![0u32; pw * (rh + 1)];
                for y in 0..rh {
                    let mut row_acc = 0u32;
                    let row_in = y * rw;
                    let row_out = (y + 1) * pw;
                    let row_prev = y * pw;
                    for x in 0..rw {
                        row_acc += u32::from(grid[row_in + x]);
                        pref[row_out + x + 1] = pref[row_prev + x + 1] + row_acc;
                    }
                }
                pref
            };

            let mut solid_px = vec![0u8; rw * rh];
            for &[l, t, r, b] in &analysis.static_solids {
                if r < 0 || b < 0 || l >= rw as i32 || t >= rh as i32 || l > r || t > b {
                    continue;
                }
                let x0 = l.clamp(0, rw as i32 - 1) as usize;
                let x1 = r.clamp(0, rw as i32 - 1) as usize;
                let y0 = t.clamp(0, rh as i32 - 1) as usize;
                let y1 = b.clamp(0, rh as i32 - 1) as usize;
                for py in y0..=y1 {
                    let row_off = py * rw;
                    for px in x0..=x1 {
                        solid_px[row_off + px] = 1;
                    }
                }
            }
            let solid_pref = build_pref(&solid_px);

            let mut hazard_px = vec![0u8; rw * rh];
            {
                let mut it = game.room.instance_list.iter_by_drawing();
                while let Some(h) = it.next(&game.room.instance_list) {
                    let inst = game.room.instance_list.get(h);
                    let oid = inst.object_index.get();
                    if classifier.category_of(oid) != HitboxCategory::Hazard {
                        continue;
                    }
                    let mask_id = {
                        let m = inst.mask_index.get();
                        if m >= 0 { m } else { inst.sprite_index.get() }
                    };
                    let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
                    if let Some(bb) = compute_gm8_bbox_i32(inst, spr) {
                        rasterize_static_hazard_px(inst, spr, bb, rw, rh, 1, &mut hazard_px);
                    }
                }
            }
            let hazard_pref = build_pref(&hazard_px);

            let rect_hit = |pref: &[u32], ox: i32, oy: i32| -> bool {
                let lx = ox + rel[0];
                let ty = oy + rel[1];
                let rx = ox + rel[2];
                let by = oy + rel[3];
                if lx < 0 || ty < 0 || rx >= rw as i32 || by >= rh as i32 {
                    return true;
                }
                let x0 = lx as usize;
                let x1 = rx as usize;
                let y0 = ty as usize;
                let y1 = by as usize;
                let sum = pref[(y1 + 1) * pw + (x1 + 1)]
                    + pref[y0 * pw + x0]
                    - pref[y0 * pw + (x1 + 1)]
                    - pref[(y1 + 1) * pw + x0];
                sum > 0
            };

            let is_solid = |ox: i32, oy: i32| -> bool { rect_hit(&solid_pref, ox, oy) };
            let is_hazard = |ox: i32, oy: i32| -> bool { rect_hit(&hazard_pref, ox, oy) };

            // Sanity check (<20ms): compare solid+hazard map vs 1-frame step_sim_frame across 75 points
            {
                let mut mismatches = 0usize;
                let mut sample_mm: Vec<(i32, i32, bool, bool)> = Vec::new();
                for tx in (560i32..=752).step_by(8) {
                    for &ty in &[252i32, 264, 280] {
                        let sim_fast_safe = !is_solid(tx, ty) && !is_hazard(tx, ty);
                        let in_sol = is_solid(tx, ty);
                        let engine_safe = if in_sol {
                            false
                        } else {
                            root_fast.restore(&mut game);
                            set_player_pos(&mut game, f64::from(tx), f64::from(ty));
                            let (fr, _) = build_frame_from_mask(0, 0, &vks, mpos);
                            step_sim_frame(&mut game, &fr)
                                && fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis)
                                    .is_some_and(|si| {
                                        (si.x - f64::from(tx)).abs() <= 0.5 && (si.y - f64::from(ty)).abs() <= 1.2
                                    })
                        };
                        if sim_fast_safe != engine_safe {
                            mismatches += 1;
                            if sample_mm.len() < 8 {
                                sample_mm.push((tx, ty, sim_fast_safe, engine_safe));
                            }
                        }
                    }
                }
                println!("=== MAP SANITY CHECK (75 pts): mismatches={} sample={:?} ===", mismatches, sample_mm);
            }

            let sim_yuutu_step = |mut x: f64, mut y: f64, v: f64, dj: bool, prev_jh: bool, mask: u16| -> Option<(f64, f64, f64, bool, bool, bool)> {
                let dir: f64 = match ((mask & MASK_LEFT) != 0, (mask & MASK_RIGHT) != 0) {
                    (false, true) => 1.0,
                    (true, false) => -1.0,
                    _ => 0.0,
                };
                let mut hspeed = 3.0 * dir;
                let mut vspeed = v.clamp(-9.0, 9.0);
                let mut ndj = dj;

                let (pressed, released, next_jh) = if (mask & MASK_JUMP_REPRESS) != 0 {
                    (true, prev_jh, true)
                } else if (mask & MASK_JUMP_TAP) != 0 {
                    (true, true, false)
                } else if (mask & MASK_JUMP_CACTUS) != 0 {
                    (false, true, false)
                } else if (mask & MASK_JUMP) != 0 {
                    (!prev_jh, false, true)
                } else {
                    (false, prev_jh, false)
                };

                let ix0 = x.round() as i32;
                let iy0 = y.round() as i32;
                let prev_grounded = is_solid(ix0, iy0 + 1);
                if pressed {
                    if prev_grounded {
                        vspeed = -8.5;
                        ndj = true;
                    } else if ndj {
                        vspeed = -7.0;
                        ndj = false;
                    }
                }
                if released && vspeed < 0.0 {
                    vspeed *= 0.45;
                }

                // Gravity applies during Step->Movement
                vspeed += 0.4;

                let nx = x + hspeed;
                let ny = y + vspeed;
                if !is_solid(nx.round() as i32, ny.round() as i32) {
                    x = nx;
                    y = ny;
                } else {
                    if is_solid((x + hspeed).round() as i32, iy0) {
                        let s = hspeed.signum();
                        let max_px = hspeed.abs().floor() as i32;
                        for _ in 0..max_px {
                            if !is_solid((x + s).round() as i32, y.round() as i32) {
                                x += s;
                            } else {
                                break;
                            }
                        }
                        hspeed = 0.0;
                    }
                    let ix_c = x.round() as i32;
                    if is_solid(ix_c, (y + vspeed).round() as i32) {
                        let s = vspeed.signum();
                        let max_px = vspeed.abs().ceil() as i32;
                        for _ in 0..max_px {
                            if !is_solid(ix_c, (y + s).round() as i32) {
                                y += s;
                            } else {
                                break;
                            }
                        }
                        if vspeed > 0.0 {
                            ndj = true;
                        }
                        vspeed = 0.0;
                    }
                    if is_solid((x + hspeed).round() as i32, (y + vspeed).round() as i32) {
                        hspeed = 0.0;
                    }
                    x += hspeed;
                    y += vspeed;
                    if is_solid(x.round() as i32, y.round() as i32) {
                        return None;
                    }
                }

                let ix1 = x.round() as i32;
                let iy1 = y.round() as i32;
                if is_hazard(ix1, iy1) {
                    return None;
                }
                let next_gr = vspeed.abs() <= 0.1 && is_solid(ix1, iy1 + 1);
                Some((x, y, vspeed, ndj, next_jh, next_gr))
            };

            let fill_actions = |gr: bool, jh: bool, dj: bool, is_rising: bool, buf: &mut [u16; 14]| -> usize {
                let mut n = 0usize;
                if gr {
                    buf[n] = MASK_RIGHT; n += 1;
                    buf[n] = MASK_LEFT; n += 1;
                    buf[n] = 0; n += 1;
                    if !jh {
                        buf[n] = MASK_JUMP | MASK_RIGHT; n += 1;
                        buf[n] = MASK_JUMP | MASK_LEFT; n += 1;
                        buf[n] = MASK_JUMP; n += 1;
                        buf[n] = MASK_JUMP_TAP | MASK_RIGHT; n += 1;
                        buf[n] = MASK_JUMP_TAP | MASK_LEFT; n += 1;
                    }
                } else if jh {
                    buf[n] = MASK_JUMP | MASK_RIGHT; n += 1;
                    buf[n] = MASK_JUMP | MASK_LEFT; n += 1;
                    buf[n] = MASK_JUMP; n += 1;
                    buf[n] = MASK_RIGHT; n += 1;
                    buf[n] = MASK_LEFT; n += 1;
                    buf[n] = 0; n += 1;
                } else {
                    buf[n] = MASK_RIGHT; n += 1;
                    buf[n] = MASK_LEFT; n += 1;
                    buf[n] = 0; n += 1;
                    if dj {
                        buf[n] = MASK_JUMP | MASK_RIGHT; n += 1;
                        buf[n] = MASK_JUMP | MASK_LEFT; n += 1;
                        buf[n] = MASK_JUMP; n += 1;
                        buf[n] = MASK_JUMP_TAP | MASK_RIGHT; n += 1;
                        buf[n] = MASK_JUMP_TAP | MASK_LEFT; n += 1;
                    }
                    if is_rising {
                        buf[n] = MASK_JUMP_CACTUS | MASK_RIGHT; n += 1;
                        buf[n] = MASK_JUMP_CACTUS | MASK_LEFT; n += 1;
                        buf[n] = MASK_JUMP_CACTUS; n += 1;
                    }
                }
                n
            };

            let pack_key = |x: f64, y: f64, v: f64, dj: bool, jh: bool, gr: bool| -> u64 {
                let ix = (x.round() as i32).clamp(0, 1023) as u64;
                let iy2 = ((y * 2.0).round() as i32).clamp(0, 2047) as u64;
                let iv2 = (((v * 2.0).round() as i32) + 32).clamp(0, 127) as u64;
                ix | (iy2 << 10) | (iv2 << 21) | (u64::from(dj) << 28) | (u64::from(jh) << 29) | (u64::from(gr) << 30)
            };

            #[derive(Clone, Copy)]
            struct FastNode {
                parent: u32,
                mask: u16,
                d: u8,
                x: f64,
                y: f64,
                v: f64,
                dj: bool,
                jh: bool,
                gr: bool,
            }

            #[derive(Clone, Copy, Debug)]
            struct ExactPlat {
                y: i32,
                sy_i: i32,
                safe_x0: i32,
                safe_x1: i32,
            }

            let rw = analysis.room_w;
            let rh = analysis.room_h;

            // 1. Exact 1px Standable Ledges
            let mut top_ys: Vec<i32> = analysis.static_solids.iter().map(|s| s[1]).collect();
            top_ys.sort_unstable();
            top_ys.dedup();
            let mut exact_plats: Vec<ExactPlat> = Vec::new();
            for t in top_ys {
                let sy_i = t - 1 - rel[3];
                if sy_i < 0 || sy_i + 1 >= rh {
                    continue;
                }
                let mut run_start: Option<i32> = None;
                for x in 0..rw {
                    let ok = !is_solid(x, sy_i) && !is_hazard(x, sy_i) && is_solid(x, sy_i + 1);
                    if ok {
                        if run_start.is_none() {
                            run_start = Some(x);
                        }
                    } else if let Some(x0) = run_start.take() {
                        exact_plats.push(ExactPlat {
                            y: t,
                            sy_i,
                            safe_x0: x0,
                            safe_x1: x - 1,
                        });
                    }
                }
                if let Some(x0) = run_start.take() {
                    exact_plats.push(ExactPlat {
                        y: t,
                        sy_i,
                        safe_x0: x0,
                        safe_x1: rw - 1,
                    });
                }
            }
            exact_plats.sort_by_key(|p| (p.y, p.safe_x0));

            let n_plats = exact_plats.len();
            let warp_id = n_plats;
            println!(
                "=== EXACT 1PX PLATFORMS: count={} (old build_platform_targets={}) ===",
                n_plats,
                platforms.len()
            );
            for (i, ep) in exact_plats.iter().enumerate() {
                let in_old = platforms
                    .iter()
                    .any(|op| op.y == ep.y && ep.safe_x0 <= op.x1 - rel[0] && ep.safe_x1 >= op.x0 - rel[2]);
                println!(
                    "  EP #{:2}: y={:3} sy_i={:3} safe_x=[{:3}..={:3}] (w={:2}){}",
                    i,
                    ep.y,
                    ep.sy_i,
                    ep.safe_x0,
                    ep.safe_x1,
                    ep.safe_x1 - ep.safe_x0 + 1,
                    if in_old { "" } else { "  <-- MISSING FROM OLD!" }
                );
            }

            root_fast.restore(&mut game);
            let start_si = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis)
                .expect("start_si alive");
            let start_ix = start_si.x.round() as i32;
            let start_iy = start_si.y.round() as i32;
            let start_plat = exact_plats
                .iter()
                .position(|p| p.sy_i == start_iy && start_ix >= p.safe_x0 && start_ix <= p.safe_x1);
            println!(
                "  Start state: pos=({:.2}, {:.2}) ix={} iy={} vspeed={:.2} start_plat={:?}",
                start_si.x, start_si.y, start_ix, start_iy, start_si.vspeed, start_plat
            );

            // 2. 4px-Optimistic 8-Neighbor C-Space BFS (opt4)
            let cw = ((rw + 3) / 4) as usize;
            let ch = ((rh + 3) / 4) as usize;
            let mut open4 = vec![false; cw * ch];
            for cy in 0..ch {
                let y0 = (cy as i32) * 4;
                let y1 = (y0 + 4).min(rh);
                for cx in 0..cw {
                    let x0 = (cx as i32) * 4;
                    let x1 = (x0 + 4).min(rw);
                    let mut any_open = false;
                    'cell: for py in y0..y1 {
                        for px in x0..x1 {
                            if !is_solid(px, py) && !is_hazard(px, py) {
                                any_open = true;
                                break 'cell;
                            }
                        }
                    }
                    open4[cy * cw + cx] = any_open;
                }
            }

            let bfs_opt4 = |seeds: &[(usize, usize)]| -> Vec<f32> {
                let mut dist = vec![f32::INFINITY; cw * ch];
                let mut q = VecDeque::with_capacity(1024);
                for &(cx, cy) in seeds {
                    if cx < cw && cy < ch && open4[cy * cw + cx] && dist[cy * cw + cx].is_infinite() {
                        dist[cy * cw + cx] = 0.0;
                        q.push_back((cx, cy));
                    }
                }
                const DIRS: [(i32, i32); 8] = [
                    (-1, 0),
                    (1, 0),
                    (0, -1),
                    (0, 1),
                    (-1, -1),
                    (1, -1),
                    (-1, 1),
                    (1, 1),
                ];
                while let Some((cx, cy)) = q.pop_front() {
                    let next_d = dist[cy * cw + cx] + 4.0;
                    for (dx, dy) in DIRS {
                        let nx = cx as i32 + dx;
                        let ny = cy as i32 + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < cw && (ny as usize) < ch {
                            let idx = (ny as usize) * cw + (nx as usize);
                            if open4[idx] && next_d < dist[idx] {
                                dist[idx] = next_d;
                                q.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                dist
            };

            let mut opt_fields: Vec<Vec<f32>> = Vec::with_capacity(n_plats);
            for p in &exact_plats {
                let mut seeds = Vec::new();
                let cy = (p.sy_i.clamp(0, rh - 1) / 4) as usize;
                for x in p.safe_x0..=p.safe_x1 {
                    let cx = (x.clamp(0, rw - 1) / 4) as usize;
                    seeds.push((cx, cy));
                }
                seeds.sort_unstable();
                seeds.dedup();
                opt_fields.push(bfs_opt4(&seeds));
            }
            let mut warp_seeds = Vec::new();
            for y in (34 - rel[3]).clamp(0, rh - 1)..=(60 - rel[1]).clamp(0, rh - 1) {
                for x in (34 - rel[2]).clamp(0, rw - 1)..=(59 - rel[0]).clamp(0, rw - 1) {
                    warp_seeds.push(((x / 4) as usize, (y / 4) as usize));
                }
            }
            warp_seeds.sort_unstable();
            warp_seeds.dedup();
            let opt_warp = bfs_opt4(&warp_seeds);

            let sample_opt4 = |field: &[f32], x: f64, y: f64| -> f32 {
                let cx = ((x.round() as i32).clamp(0, rw - 1) / 4) as usize;
                let cy = ((y.round() as i32).clamp(0, rh - 1) / 4) as usize;
                let d0 = field[cy * cw + cx];
                if d0.is_finite() {
                    return d0;
                }
                let mut best = f32::INFINITY;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = cx as i32 + dx;
                        let ny = cy as i32 + dy;
                        if nx >= 0 && ny >= 0 && (nx as usize) < cw && (ny as usize) < ch {
                            let d = field[(ny as usize) * cw + (nx as usize)];
                            if d + 4.0 < best {
                                best = d + 4.0;
                            }
                        }
                    }
                }
                if best.is_finite() {
                    best
                } else {
                    9999.0
                }
            };

            let start_opt_warp = sample_opt4(&opt_warp, start_si.x, start_si.y);
            println!("  opt4 distance Start -> WARP: {:.1}px", start_opt_warp);

            let starts_for_ep = |pi: usize, max_count: usize| -> Vec<f64> {
                let p = &exact_plats[pi];
                let count = (p.safe_x1 - p.safe_x0 + 1) as usize;
                if max_count == 0 || count <= max_count {
                    return (p.safe_x0..=p.safe_x1).map(f64::from).collect();
                }
                if max_count == 1 {
                    return vec![f64::from((p.safe_x0 + p.safe_x1) / 2)];
                }
                let mut out = Vec::with_capacity(max_count);
                for i in 0..max_count {
                    let x = p.safe_x0 + ((i as i32) * (count as i32 - 1)) / (max_count as i32 - 1);
                    out.push(f64::from(x));
                }
                out
            };

            // 3. Exact 1px BFS + Weighted A* Entry Probe for EP6 & WARP, followed by Check 1/2
            let bfs_1px = |seeds: &[(i32, i32)]| -> Vec<u16> {
                let mut dist = vec![u16::MAX; (rw * rh) as usize];
                let mut q: VecDeque<(i32, i32)> = VecDeque::with_capacity(4096);
                for &(x, y) in seeds {
                    if x >= 0 && x < rw && y >= 0 && y < rh && !is_solid(x, y) && !is_hazard(x, y) {
                        let idx = (y * rw + x) as usize;
                        if dist[idx] == u16::MAX {
                            dist[idx] = 0;
                            q.push_back((x, y));
                        }
                    }
                }
                while let Some((x, y)) = q.pop_front() {
                    let nd = dist[(y * rw + x) as usize].saturating_add(1);
                    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = x + dx;
                        let ny = y + dy;
                        if nx >= 0 && nx < rw && ny >= 0 && ny < rh && !is_solid(nx, ny) && !is_hazard(nx, ny) {
                            let nidx = (ny * rw + nx) as usize;
                            if dist[nidx] == u16::MAX {
                                dist[nidx] = nd;
                                q.push_back((nx, ny));
                            }
                        }
                    }
                }
                dist
            };

            let mut warp_px_seeds = Vec::new();
            for y in (34 - rel[3]).clamp(0, rh - 1)..=(60 - rel[1]).clamp(0, rh - 1) {
                for x in (34 - rel[2]).clamp(0, rw - 1)..=(59 - rel[0]).clamp(0, rw - 1) {
                    warp_px_seeds.push((x, y));
                }
            }
            let dist1_warp = bfs_1px(&warp_px_seeds);
            let ep6_idx = exact_plats
                .iter()
                .position(|p| p.y == 192 && p.safe_x0 <= 79 && p.safe_x1 >= 64)
                .expect("EP6 must exist");
            let ep6 = exact_plats[ep6_idx];
            let ep6_px_seeds: Vec<(i32, i32)> = (ep6.safe_x0..=ep6.safe_x1).map(|x| (x, ep6.sy_i)).collect();
            let dist1_ep6 = bfs_1px(&ep6_px_seeds);

            let d1_at_39_163_idx = (163 * rw + 39) as usize;
            println!(
                "=== EXACT 1PX BFS DIST TO EP{} & WARP (at (39,163): ep6={} warp={}) ===",
                ep6_idx, dist1_ep6[d1_at_39_163_idx], dist1_warp[d1_at_39_163_idx]
            );
            let mut ep_d1_rows: Vec<(u16, usize, u16, u16)> = Vec::new();
            for (pi, p) in exact_plats.iter().enumerate() {
                if pi == ep6_idx {
                    continue;
                }
                let mut md6 = u16::MAX;
                let mut mdw = u16::MAX;
                for x in p.safe_x0..=p.safe_x1 {
                    let idx = (p.sy_i.clamp(0, rh - 1) * rw + x.clamp(0, rw - 1)) as usize;
                    md6 = md6.min(dist1_ep6[idx]);
                    mdw = mdw.min(dist1_warp[idx]);
                }
                ep_d1_rows.push((md6.min(mdw), pi, md6, mdw));
            }
            ep_d1_rows.sort_by_key(|r| (r.0, r.1));
            for &(mmin, pi, md6, mdw) in &ep_d1_rows {
                if mmin < u16::MAX {
                    let p = &exact_plats[pi];
                    println!(
                        "  EP#{:2} [{:3}..={:3}, y={:3}]: dist1_ep6={} dist1_warp={}",
                        pi, p.safe_x0, p.safe_x1, p.y, md6, mdw
                    );
                }
            }

            let fast_astar_1px = |init_states: &[(f64, f64, f64, bool, bool, bool)],
                                  target_pj: usize,
                                  dist1: &[u16],
                                  w_h: f32,
                                  w_g: f32,
                                  max_exp: usize,
                                  max_depth: u8|
             -> (Option<(usize, Vec<u16>, f64, f64, f64, bool, bool)>, usize, u16, (f64, f64)) {
                let lookup_d1 = |x: f64, y: f64| -> u16 {
                    let ix = (x.round() as i32).clamp(0, rw - 1);
                    let iy = (y.round() as i32).clamp(0, rh - 1);
                    dist1[(iy * rw + ix) as usize]
                };
                let score_fn = |nx: f64, ny: f64, ndj: bool, nd: usize| -> (f32, u16) {
                    let d1 = lookup_d1(nx, ny);
                    let d1_f = if d1 == u16::MAX { 9999.0 } else { f32::from(d1) };
                    let sc = -d1_f * w_h - (nd as f32) * w_g + if ndj && d1 > 28 { 35.0 } else { 0.0 };
                    (sc, d1)
                };

                let mut nodes: Vec<FastNode> = Vec::with_capacity(8192);
                let mut roots_of: Vec<usize> = Vec::with_capacity(8192);
                let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
                let mut vis: HashSet<u64> = HashSet::with_capacity(32768);
                let mut best_d1 = u16::MAX;
                let mut best_pos = (init_states[0].0, init_states[0].1);

                for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
                    let k = pack_key(sx, sy, sv, sdj, sjh, sgr);
                    if vis.insert(k) {
                        let idx = nodes.len();
                        nodes.push(FastNode {
                            parent: u32::MAX,
                            mask: 0,
                            d: 0,
                            x: sx,
                            y: sy,
                            v: sv,
                            dj: sdj,
                            jh: sjh,
                            gr: sgr,
                        });
                        roots_of.push(si_idx);
                        let (sc, d1) = score_fn(sx, sy, sdj, 0);
                        if d1 < best_d1 {
                            best_d1 = d1;
                            best_pos = (sx, sy);
                        }
                        heap.push(LocalQueueItem {
                            priority: (sc * 100.0) as i64,
                            node_idx: idx,
                        });
                    }
                }

                let mut exp = 0usize;
                let mut act_buf = [0u16; 14];
                while let Some(item) = heap.pop() {
                    if exp >= max_exp {
                        break;
                    }
                    exp += 1;
                    let ni = item.node_idx;
                    let n = nodes[ni];
                    if n.d >= max_depth {
                        continue;
                    }
                    let act_cnt = fill_actions(n.gr, n.jh, n.dj, n.v < -1.0, &mut act_buf);
                    for ai in 0..act_cnt {
                        let m = act_buf[ai];
                        let Some((nx, ny, nv, ndj, njh, ngr)) = sim_yuutu_step(n.x, n.y, n.v, n.dj, n.jh, m) else {
                            continue;
                        };
                        let nd = (n.d as usize) + 1;
                        let ix = nx.round() as i32;
                        let iy = ny.round() as i32;
                        let hit = if target_pj == warp_id {
                            ix + rel[2] >= 34 && ix + rel[0] <= 59 && iy + rel[3] >= 34 && iy + rel[1] <= 60
                        } else {
                            let q = &exact_plats[target_pj];
                            ngr && iy == q.sy_i && ix >= q.safe_x0 && ix <= q.safe_x1
                        };
                        if hit {
                            let mut seq = Vec::with_capacity(nd);
                            seq.push(m);
                            let mut cur = ni;
                            let mut root_idx = 0usize;
                            while cur != usize::MAX {
                                let nd_ref = &nodes[cur];
                                if nd_ref.parent == u32::MAX {
                                    root_idx = roots_of[cur];
                                    break;
                                }
                                seq.push(nd_ref.mask);
                                cur = nd_ref.parent as usize;
                            }
                            seq.reverse();
                            return (Some((root_idx, seq, nx, ny, nv, ndj, njh)), exp, 0, (nx, ny));
                        }

                        let k = pack_key(nx, ny, nv, ndj, njh, ngr);
                        if !vis.insert(k) {
                            continue;
                        }
                        let (sc, d1) = score_fn(nx, ny, ndj, nd);
                        if d1 < best_d1 {
                            best_d1 = d1;
                            best_pos = (nx, ny);
                        }
                        let cidx = nodes.len();
                        nodes.push(FastNode {
                            parent: ni as u32,
                            mask: m,
                            d: nd as u8,
                            x: nx,
                            y: ny,
                            v: nv,
                            dj: ndj,
                            jh: njh,
                            gr: ngr,
                        });
                        roots_of.push(0);
                        heap.push(LocalQueueItem {
                            priority: (sc * 100.0) as i64,
                            node_idx: cidx,
                        });
                    }
                }
                (None, exp, best_d1, best_pos)
            };

            let mut extra_entry_edges: Vec<(usize, usize, f64, Vec<u16>)> = Vec::new();
            let closest_entries: Vec<(u16, usize, u16, u16)> = ep_d1_rows
                .iter()
                .copied()
                .filter(|r| r.0 < 600)
                .take(12)
                .collect();
            println!(
                "=== WEIGHTED A* 1PX ENTRY PROBE ({} closest platforms) ===",
                closest_entries.len()
            );
            for &(_, pi, md6, mdw) in &closest_entries {
                let starts = starts_for_ep(pi, 0);
                let sy = exact_plats[pi].y as f64 - 8.56;
                let init: Vec<(f64, f64, f64, bool, bool, bool)> =
                    starts.iter().map(|&sx| (sx, sy, 0.0, true, false, true)).collect();

                for (tgt, tgt_lbl, d1_val, dist1) in [
                    (ep6_idx, format!("EP{}", ep6_idx), md6, &dist1_ep6),
                    (warp_id, "WARP".to_string(), mdw, &dist1_warp),
                ] {
                    if d1_val >= 600 {
                        continue;
                    }
                    let (mut win, mut exp, mut best_d1, mut best_pos) =
                        fast_astar_1px(&init, tgt, dist1, 1.5, 3.0, 350_000, 160);
                    let mut sched = "A(1.5,3.0)";
                    if win.is_none() {
                        let (w2, e2, bd2, bp2) = fast_astar_1px(&init, tgt, dist1, 1.0, 3.0, 500_000, 160);
                        win = w2;
                        exp += e2;
                        if bd2 < best_d1 {
                            best_d1 = bd2;
                            best_pos = bp2;
                        }
                        sched = "B(1.0,3.0)";
                    }
                    println!(
                        "  PROBE EP#{:2} -> {:4} (d1={}, {}): hit={:?} total_exp={} best_d1={} best_pos={:?}",
                        pi,
                        tgt_lbl,
                        d1_val,
                        sched,
                        win.as_ref().map(|w| (starts[w.0], w.1.len(), w.2, w.3)),
                        exp,
                        best_d1,
                        best_pos
                    );
                    if let Some((ridx, seq, _, _, _, _, _)) = win {
                        extra_entry_edges.push((pi, tgt, starts[ridx], seq));
                    }
                }
            }

            // Targeted GBFS using opt4 + direct_xy fallback
            let fast_gbfs_init = |init_states: &[(f64, f64, f64, bool, bool, bool)],
                                  target_pj: usize,
                                  max_exp: usize,
                                  max_depth: u8,
                                  use_direct_xy: bool|
             -> (Option<(usize, Vec<u16>, f64, f64, f64, bool, bool)>, usize, (f64, f64)) {
                let field: &[f32] = if target_pj == warp_id {
                    &opt_warp
                } else {
                    &opt_fields[target_pj]
                };
                let (tx, ty) = if target_pj == warp_id {
                    (46.5, 47.0)
                } else {
                    let q = &exact_plats[target_pj];
                    ((q.safe_x0 + q.safe_x1) as f64 * 0.5, q.sy_i as f64)
                };
                let score_fn = |nx: f64, ny: f64, ndj: bool, nd: usize| -> f32 {
                    if use_direct_xy {
                        let d_eucl = ((nx - tx).abs() * 1.5 + (ny - ty).abs() * 1.2) as f32;
                        -d_eucl * 2.0 + if ndj && d_eucl > 40.0 { 60.0 } else { 0.0 } - (nd as f32) * 0.25
                    } else {
                        let d_field = sample_opt4(field, nx, ny);
                        -d_field * 2.0 + if ndj && d_field > 40.0 { 45.0 } else { 0.0 } - (nd as f32) * 0.25
                    }
                };

                let mut nodes: Vec<FastNode> = Vec::with_capacity(4096);
                let mut roots_of: Vec<usize> = Vec::with_capacity(4096);
                let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
                let mut vis: HashSet<u64> = HashSet::with_capacity(16384);
                let mut best_sc = f32::NEG_INFINITY;
                let mut best_pos = (init_states[0].0, init_states[0].1);

                for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
                    let k = pack_key(sx, sy, sv, sdj, sjh, sgr);
                    if vis.insert(k) {
                        let idx = nodes.len();
                        nodes.push(FastNode {
                            parent: u32::MAX,
                            mask: 0,
                            d: 0,
                            x: sx,
                            y: sy,
                            v: sv,
                            dj: sdj,
                            jh: sjh,
                            gr: sgr,
                        });
                        roots_of.push(si_idx);
                        let sc = score_fn(sx, sy, sdj, 0);
                        if sc > best_sc {
                            best_sc = sc;
                            best_pos = (sx, sy);
                        }
                        heap.push(LocalQueueItem {
                            priority: (sc * 100.0) as i64,
                            node_idx: idx,
                        });
                    }
                }

                let mut exp = 0usize;
                let mut act_buf = [0u16; 14];
                while let Some(item) = heap.pop() {
                    if exp >= max_exp {
                        break;
                    }
                    exp += 1;
                    let ni = item.node_idx;
                    let n = nodes[ni];
                    if n.d >= max_depth {
                        continue;
                    }
                    let act_cnt = fill_actions(n.gr, n.jh, n.dj, n.v < -1.0, &mut act_buf);
                    for ai in 0..act_cnt {
                        let m = act_buf[ai];
                        let Some((nx, ny, nv, ndj, njh, ngr)) = sim_yuutu_step(n.x, n.y, n.v, n.dj, n.jh, m) else {
                            continue;
                        };
                        let nd = (n.d as usize) + 1;
                        let ix = nx.round() as i32;
                        let iy = ny.round() as i32;
                        let hit = if target_pj == warp_id {
                            ix + rel[2] >= 34 && ix + rel[0] <= 59 && iy + rel[3] >= 34 && iy + rel[1] <= 60
                        } else {
                            let q = &exact_plats[target_pj];
                            ngr && iy == q.sy_i && ix >= q.safe_x0 && ix <= q.safe_x1
                        };
                        if hit {
                            let mut seq = Vec::with_capacity(nd);
                            seq.push(m);
                            let mut cur = ni;
                            let mut root_idx = 0usize;
                            while cur != usize::MAX {
                                let nd_ref = &nodes[cur];
                                if nd_ref.parent == u32::MAX {
                                    root_idx = roots_of[cur];
                                    break;
                                }
                                seq.push(nd_ref.mask);
                                cur = nd_ref.parent as usize;
                            }
                            seq.reverse();
                            return (Some((root_idx, seq, nx, ny, nv, ndj, njh)), exp, best_pos);
                        }

                        let k = pack_key(nx, ny, nv, ndj, njh, ngr);
                        if !vis.insert(k) {
                            continue;
                        }
                        let sc = score_fn(nx, ny, ndj, nd);
                        if sc > best_sc {
                            best_sc = sc;
                            best_pos = (nx, ny);
                        }
                        let cidx = nodes.len();
                        nodes.push(FastNode {
                            parent: ni as u32,
                            mask: m,
                            d: nd as u8,
                            x: nx,
                            y: ny,
                            v: nv,
                            dj: ndj,
                            jh: njh,
                            gr: ngr,
                        });
                        roots_of.push(0);
                        heap.push(LocalQueueItem {
                            priority: (sc * 100.0) as i64,
                            node_idx: cidx,
                        });
                    }
                }
                (None, exp, best_pos)
            };

            let fast_gbfs_to_target = |pi: usize,
                                       target_pj: usize,
                                       starts: &[f64],
                                       max_exp: usize,
                                       max_depth: u8,
                                       use_direct_xy: bool|
             -> (Option<(f64, Vec<u16>, f64, f64)>, usize, (f64, f64)) {
                let sy = exact_plats[pi].y as f64 - 8.56;
                let init: Vec<(f64, f64, f64, bool, bool, bool)> =
                    starts.iter().map(|&sx| (sx, sy, 0.0, true, false, true)).collect();
                let (win, exp, best_pos) = fast_gbfs_init(&init, target_pj, max_exp, max_depth, use_direct_xy);
                let mapped = win.map(|(ridx, seq, nx, ny, _, _, _)| (starts[ridx], seq, nx, ny));
                (mapped, exp, best_pos)
            };

            if !extra_entry_edges.is_empty() {
                println!("=== VERIFYING {} DISCOVERED ENTRY EDGES IN REAL ENGINE ===", extra_entry_edges.len());
                for (u, v, sx, seq) in &extra_entry_edges {
                    let pu = &exact_plats[*u];
                    let sy = pu.y as f64 - 8.56;
                    root_fast.restore(&mut game);
                    set_player_pos(&mut game, *sx, sy);
                    let mut h = 0u16;
                    let mut ok = true;
                    let mut end_pos = (0.0, 0.0, 0.0, false);
                    for (fi, &m) in seq.iter().enumerate() {
                        let (fr, nh) = build_frame_from_mask(h, m, &vks, mpos);
                        h = nh;
                        if !step_sim_frame(&mut game, &fr) {
                            println!("  VERIFY ENTRY EP{}->{}: failed step at f={}", u, v, fi + 1);
                            ok = false;
                            break;
                        }
                        if game.room.id != analysis.room_id {
                            end_pos = (46.0, 46.0, 0.0, true);
                            break;
                        }
                        let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) else {
                            println!("  VERIFY ENTRY EP{}->{}: DIED at f={}", u, v, fi + 1);
                            ok = false;
                            break;
                        };
                        let gr = check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed);
                        end_pos = (si.x, si.y, si.vspeed, gr);
                    }
                    let v_lbl = if *v == warp_id { "WARP".to_string() } else { format!("EP{}", v) };
                    println!("  VERIFY ENTRY EDGE EP{} -> {} ({}f, sx={:.1}): engine_ok={} end={:?}", u, v_lbl, seq.len(), sx, ok, end_pos);
                }

                // 4. Check 1: Full Exact-Platform Graph (max_exp=60_000, max_d=130)
                let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n_plats];
                let mut stored_edges: HashMap<(usize, usize), (f64, Vec<u16>)> = HashMap::new();
                let mut min_opt_mat = vec![9999.0f32; n_plats * (n_plats + 1)];

                println!("=== CHECK 1: EXACT-PLAT + OPT4 GRAPH (plats={}, max_exp=60000, max_d=130) ===", n_plats);
                for (pi, p) in exact_plats.iter().enumerate() {
                    let starts = starts_for_ep(pi, 7);
                    if starts.is_empty() {
                        continue;
                    }
                    let mut edges_sorted: Vec<(usize, usize)> = Vec::new();
                    for (pj, q) in exact_plats.iter().enumerate() {
                        if pj == pi {
                        continue;
                    }
                    let mut min_opt = 9999.0f32;
                    for x in p.safe_x0..=p.safe_x1 {
                        min_opt = min_opt.min(sample_opt4(&opt_fields[pj], f64::from(x), f64::from(p.sy_i)));
                    }
                    min_opt_mat[pi * (n_plats + 1) + pj] = min_opt;
                    let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                    if dx_gap > 260 || p.y - q.y > 165 || min_opt >= 700.0 {
                        continue;
                    }
                    let (mut win, _, _) = fast_gbfs_to_target(pi, pj, &starts, 60_000, 130, false);
                    if win.is_none() && dx_gap <= 220 && p.y - q.y <= 155 && min_opt < 450.0 {
                        let (win2, _, _) = fast_gbfs_to_target(pi, pj, &starts, 40_000, 130, true);
                        win = win2;
                    }
                    if let Some((sx, seq, _, _)) = win {
                        let d = seq.len();
                        edges_sorted.push((pj, d));
                        adj[pi].push((pj, d));
                        stored_edges.insert((pi, pj), (sx, seq));
                    }
                }
                let mut min_opt_w = 9999.0f32;
                for x in p.safe_x0..=p.safe_x1 {
                    min_opt_w = min_opt_w.min(sample_opt4(&opt_warp, f64::from(x), f64::from(p.sy_i)));
                }
                min_opt_mat[pi * (n_plats + 1) + warp_id] = min_opt_w;
                if min_opt_w < 450.0 {
                    let (mut win, _, _) = fast_gbfs_to_target(pi, warp_id, &starts, 60_000, 130, false);
                    if win.is_none() {
                        let (win2, _, _) = fast_gbfs_to_target(pi, warp_id, &starts, 40_000, 130, true);
                        win = win2;
                    }
                    if let Some((sx, seq, _, _)) = win {
                        let d = seq.len();
                        edges_sorted.push((warp_id, d));
                        adj[pi].push((warp_id, d));
                        stored_edges.insert((pi, warp_id), (sx, seq));
                    }
                }
                edges_sorted.sort_by_key(|e| (e.1, e.0));
                let ed_fmt: Vec<String> = edges_sorted
                    .iter()
                    .map(|&(pj, d)| {
                        if pj == warp_id {
                            format!("WARP:{}f", d)
                        } else {
                            format!("EP{}:{}f", pj, d)
                        }
                    })
                    .collect();
                println!(
                    "  EP #{:2} [{:3}..={:3}, y={:3}] (starts={}): [{}]",
                    pi,
                    p.safe_x0,
                    p.safe_x1,
                    p.y,
                    starts.len(),
                    ed_fmt.join(", ")
                );
            }

            for (u, v, sx, seq) in extra_entry_edges {
                let d = seq.len();
                let existing = adj[u].iter().position(|&(to, _)| to == v);
                if let Some(pos) = existing {
                    if d < adj[u][pos].1 {
                        adj[u][pos].1 = d;
                        stored_edges.insert((u, v), (sx, seq));
                    }
                } else {
                    adj[u].push((v, d));
                    stored_edges.insert((u, v), (sx, seq));
                }
            }

            let compute_reach = |adj_ref: &Vec<Vec<(usize, usize)>>, sp_opt: Option<usize>| -> (HashSet<usize>, HashSet<usize>) {
                let mut reached: HashSet<usize> = HashSet::new();
                if let Some(sp) = sp_opt {
                    let mut gq = VecDeque::new();
                    gq.push_back(sp);
                    reached.insert(sp);
                    while let Some(u) = gq.pop_front() {
                        if u == warp_id {
                            continue;
                        }
                        for &(v, _) in &adj_ref[u] {
                            if reached.insert(v) && v != warp_id {
                                gq.push_back(v);
                            }
                        }
                    }
                }
                let mut can_warp: HashSet<usize> = HashSet::new();
                let mut rq = VecDeque::new();
                can_warp.insert(warp_id);
                rq.push_back(warp_id);
                while let Some(v) = rq.pop_front() {
                    for u in 0..n_plats {
                        if adj_ref[u].iter().any(|&(to, _)| to == v) && can_warp.insert(u) {
                            rq.push_back(u);
                        }
                    }
                }
                (reached, can_warp)
            };

            let (reached, can_warp) = compute_reach(&adj, start_plat);
            let mut reached_list: Vec<usize> = reached.iter().copied().collect();
            reached_list.sort();
            let mut can_warp_list: Vec<usize> = can_warp.iter().copied().collect();
            can_warp_list.sort();
            println!(
                "=== GRAPH REACHABILITY ({:.2}s): start_plat={:?} reached={} can_warp={} ===",
                t_all.elapsed().as_secs_f64(),
                start_plat,
                reached_list.len(),
                can_warp_list.len()
            );

            // 5. Check 2: If connected -> shortest frame Dijkstra + unteleported E2E real-engine verify; else boundary diagnostics
            if reached.contains(&warp_id) {
                let sp = start_plat.unwrap();
                let mut dist_f = vec![usize::MAX; n_plats + 1];
                let mut prev_hop: Vec<Option<(usize, usize)>> = vec![None; n_plats + 1];
                dist_f[sp] = 0;
                let mut pq: BinaryHeap<std::cmp::Reverse<(usize, usize)>> = BinaryHeap::new();
                pq.push(std::cmp::Reverse((0, sp)));
                while let Some(std::cmp::Reverse((du, u))) = pq.pop() {
                    if du > dist_f[u] || u == warp_id {
                        continue;
                    }
                    for &(v, w) in &adj[u] {
                        let nd = du + w;
                        if nd < dist_f[v] {
                            dist_f[v] = nd;
                            prev_hop[v] = Some((u, w));
                            pq.push(std::cmp::Reverse((nd, v)));
                        }
                    }
                }
                let mut chain = Vec::new();
                let mut cur = warp_id;
                while let Some((prev, w)) = prev_hop[cur] {
                    chain.push((prev, cur, w));
                    cur = prev;
                }
                chain.reverse();
                println!(
                    "=== CONNECTED! SHORTEST FRAME CHAIN ({} hops, ~{} jump frames): {:?} ===",
                    chain.len(),
                    dist_f[warp_id],
                    chain
                );

                // Stitch unteleported end-to-end input sequence starting directly from save1.bin start_si
                let mut full_seq: Vec<u16> = Vec::new();
                let mut cur_x = start_si.x;
                let mut cur_y = start_si.y;
                let mut cur_v = start_si.vspeed;
                let mut cur_dj = true;
                let mut cur_jh = false;
                let mut stitch_ok = true;

                for &(u, v, _) in &chain {
                    let pu = &exact_plats[u];
                    let mut init_states: Vec<(f64, f64, f64, bool, bool, bool)> = Vec::new();
                    let mut walk_seqs: Vec<Vec<u16>> = Vec::new();
                    init_states.push((cur_x, cur_y, cur_v, cur_dj, cur_jh, true));
                    walk_seqs.push(Vec::new());
                    for dir_mask in [MASK_RIGHT, MASK_LEFT] {
                        let mut wx = cur_x;
                        let mut wy = cur_y;
                        let mut wv = cur_v;
                        let mut wdj = cur_dj;
                        let mut wjh = cur_jh;
                        let mut wseq = Vec::new();
                        for _ in 0..45 {
                            let Some((nx, ny, nv, ndj, njh, ngr)) = sim_yuutu_step(wx, wy, wv, wdj, wjh, dir_mask) else {
                                break;
                            };
                            let ix = nx.round() as i32;
                            let iy = ny.round() as i32;
                            if !ngr || iy != pu.sy_i || ix < pu.safe_x0 || ix > pu.safe_x1 {
                                break;
                            }
                            wseq.push(dir_mask);
                            wx = nx;
                            wy = ny;
                            wv = nv;
                            wdj = ndj;
                            wjh = njh;
                            init_states.push((wx, wy, wv, wdj, wjh, true));
                            walk_seqs.push(wseq.clone());
                        }
                    }

                    let (win, best_pos) = if v == ep6_idx || v == warp_id {
                        let d1_ref = if v == warp_id { &dist1_warp } else { &dist1_ep6 };
                        let (w1, _, _, bp1) = fast_astar_1px(&init_states, v, d1_ref, 1.0, 3.0, 500_000, 160);
                        if w1.is_some() {
                            (w1, bp1)
                        } else {
                            let (w2, _, _, bp2) = fast_astar_1px(&init_states, v, d1_ref, 1.5, 3.0, 350_000, 160);
                            (w2, bp2)
                        }
                    } else {
                        let (mut w, _, bp) = fast_gbfs_init(&init_states, v, 250_000, 140, false);
                        if w.is_none() {
                            let (w2, _, _) = fast_gbfs_init(&init_states, v, 200_000, 140, true);
                            w = w2;
                        }
                        (w, bp)
                    };
                    let Some((ridx, jseq, ex, ey, ev, edj, ejh)) = win else {
                        println!(
                            "  STITCH FAIL EP{} -> {}: from cur=({:.2},{:.2}) best_pos={:?}",
                            u, v, cur_x, cur_y, best_pos
                        );
                        stitch_ok = false;
                        break;
                    };
                    let wseq = &walk_seqs[ridx];
                    let chosen_sx = init_states[ridx].0;
                    let v_lbl = if v == warp_id { "WARP".to_string() } else { format!("EP{}", v) };
                    println!(
                        "  LEG EP{} -> {}: walk={}f + jump={}f | {:.2} -> {:.2} -> ({:.2}, {:.2})",
                        u,
                        v_lbl,
                        wseq.len(),
                        jseq.len(),
                        cur_x,
                        chosen_sx,
                        ex,
                        ey
                    );
                    full_seq.extend_from_slice(wseq);
                    full_seq.extend_from_slice(&jseq);
                    cur_x = ex;
                    cur_y = ey;
                    cur_v = ev;
                    cur_dj = edj;
                    cur_jh = ejh;
                }

                if stitch_ok {
                    root_fast.restore(&mut game);
                    let mut h = 0u16;
                    let mut ok = true;
                    let mut room_changed = false;
                    let mut end_pos = (0.0, 0.0, 0.0, false);
                    let mut frames_run = 0usize;
                    for (fi, &m) in full_seq.iter().enumerate() {
                        let (fr, nh) = build_frame_from_mask(h, m, &vks, mpos);
                        h = nh;
                        if !step_sim_frame(&mut game, &fr) {
                            println!("  FULL E2E FAIL step_sim_frame at f={}/{}", fi + 1, full_seq.len());
                            ok = false;
                            break;
                        }
                        frames_run = fi + 1;
                        if game.room.id != analysis.room_id {
                            room_changed = true;
                            break;
                        }
                        let Some(si) = fast_step_check(&game, &classifier, record_settings.player_mask_override, &analysis) else {
                            println!("  FULL E2E DIED at f={}/{} (last={:?})", fi + 1, full_seq.len(), end_pos);
                            ok = false;
                            break;
                        };
                        let gr = check_grounded_fast(&game, &classifier, &analysis, si.bbox, si.vspeed);
                        end_pos = (si.x, si.y, si.vspeed, gr);
                    }
                    println!(
                        "  FULL E2E REAL-ENGINE VERIFY ({:.2}s): ok={} room_changed={} frames={}/{} end_pos={:?}",
                        t_all.elapsed().as_secs_f64(),
                        ok,
                        room_changed,
                        frames_run,
                        full_seq.len(),
                        end_pos
                    );
                }
            } else {
                println!("=== CHECK 2: DISCONNECTED! BOUNDARY DIAGNOSTICS ===");
                let reached_fmt: Vec<String> = reached_list
                    .iter()
                    .map(|&i| format!("EP{}([{},{}],y={})", i, exact_plats[i].safe_x0, exact_plats[i].safe_x1, exact_plats[i].y))
                    .collect();
                let warp_fmt: Vec<String> = can_warp_list
                    .iter()
                    .map(|&i| {
                        if i == warp_id {
                            "WARP".to_string()
                        } else {
                            format!("EP{}([{},{}],y={})", i, exact_plats[i].safe_x0, exact_plats[i].safe_x1, exact_plats[i].y)
                        }
                    })
                    .collect();
                println!("  reached_from_start ({}): {}", reached_fmt.len(), reached_fmt.join(", "));
                println!("  can_reach_WARP ({}): {}", warp_fmt.len(), warp_fmt.join(", "));

                let mut cand_pairs: Vec<(f32, usize, usize)> = Vec::new();
                for &u in &reached_list {
                    if u == warp_id {
                        continue;
                    }
                    let pu = &exact_plats[u];
                    for v in 0..=n_plats {
                        if reached.contains(&v) {
                            continue;
                        }
                        if v < n_plats {
                            let pv = &exact_plats[v];
                            let dx_gap = (pv.safe_x0 - pu.safe_x1).max(pu.safe_x0 - pv.safe_x1).max(0);
                            if dx_gap > 260 || pu.y - pv.y > 165 {
                                continue;
                            }
                        }
                        let d_opt = min_opt_mat[u * (n_plats + 1) + v];
                        if d_opt < 700.0 {
                            cand_pairs.push((d_opt, u, v));
                        }
                    }
                }
                for u in 0..n_plats {
                    if can_warp.contains(&u) {
                        continue;
                    }
                    let pu = &exact_plats[u];
                    for &v in &can_warp_list {
                        if v < n_plats {
                            let pv = &exact_plats[v];
                            let dx_gap = (pv.safe_x0 - pu.safe_x1).max(pu.safe_x0 - pv.safe_x1).max(0);
                            if dx_gap > 260 || pu.y - pv.y > 165 {
                                continue;
                            }
                        }
                        let d_opt = min_opt_mat[u * (n_plats + 1) + v];
                        if d_opt < 700.0 {
                            cand_pairs.push((d_opt, u, v));
                        }
                    }
                }
                cand_pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
                cand_pairs.dedup_by(|a, b| a.1 == b.1 && a.2 == b.2);
                cand_pairs.truncate(12);

                for (d_opt, u, v) in cand_pairs {
                    let all_starts = starts_for_ep(u, 0);
                    let (win, exp, best_pos) = fast_gbfs_to_target(u, v, &all_starts, 400_000, 140, false);
                    let v_lbl = if v == warp_id { "WARP".to_string() } else { format!("EP{}", v) };
                    println!(
                        "  DEEP BOUNDARY EP{} -> {}: opt4={:.1} exp={} hit={:?} best_pos={:?}",
                        u,
                        v_lbl,
                        d_opt,
                        exp,
                        win.as_ref().map(|w| (w.0, w.1.len(), w.2, w.3)),
                        best_pos
                    );
                }
            }
            } else {
                println!("=== NO ENTRY EDGE FOUND: RUNNING UNWEIGHTED BFS (500k, d<=150) FOR EP10 & EP2 + 4PX MAP ===");
                let ep10_idx = exact_plats.iter().position(|p| p.y == 240 && p.safe_x0 <= 116 && p.safe_x1 >= 75);
                let ep2_idx = exact_plats.iter().position(|p| p.y == 112 && p.safe_x0 <= 308 && p.safe_x1 >= 277);
                for (lbl, pi_opt) in [("EP10", ep10_idx), ("EP2", ep2_idx)] {
                    let Some(pi) = pi_opt else { continue; };
                    let p = &exact_plats[pi];
                    let sy = p.y as f64 - 8.56;
                    let starts = starts_for_ep(pi, 0);
                    let mut nodes: Vec<FastNode> = Vec::with_capacity(65536);
                    let mut q: VecDeque<usize> = VecDeque::new();
                    let mut vis: HashSet<u64> = HashSet::with_capacity(65536);
                    for &sx in &starts {
                        let k = pack_key(sx, sy, 0.0, true, false, true);
                        if vis.insert(k) {
                            let idx = nodes.len();
                            nodes.push(FastNode {
                                parent: u32::MAX, mask: 0, d: 0, x: sx, y: sy, v: 0.0, dj: true, jh: false, gr: true,
                            });
                            q.push_back(idx);
                        }
                    }
                    let mut exp = 0usize;
                    let mut min_x = f64::INFINITY;
                    let mut max_x = f64::NEG_INFINITY;
                    let mut min_y = f64::INFINITY;
                    let mut max_y = f64::NEG_INFINITY;
                    let mut min_d6 = u16::MAX;
                    let mut best6 = (0.0, 0.0, 0.0, false, 0u8);
                    let mut min_dw = u16::MAX;
                    let mut bestw = (0.0, 0.0, 0.0, false, 0u8);
                    let mut act_buf = [0u16; 14];
                    while let Some(ni) = q.pop_front() {
                        if exp >= 500_000 { break; }
                        exp += 1;
                        let n = nodes[ni];
                        if n.d >= 150 { continue; }
                        let act_cnt = fill_actions(n.gr, n.jh, n.dj, n.v < -1.0, &mut act_buf);
                        for ai in 0..act_cnt {
                            let m = act_buf[ai];
                            let Some((nx, ny, nv, ndj, njh, ngr)) = sim_yuutu_step(n.x, n.y, n.v, n.dj, n.jh, m) else {
                                continue;
                            };
                            let nd = n.d + 1;
                            min_x = min_x.min(nx);
                            max_x = max_x.max(nx);
                            min_y = min_y.min(ny);
                            max_y = max_y.max(ny);
                            let ix = (nx.round() as i32).clamp(0, rw - 1);
                            let iy = (ny.round() as i32).clamp(0, rh - 1);
                            let d6 = dist1_ep6[(iy * rw + ix) as usize];
                            if d6 < min_d6 {
                                min_d6 = d6;
                                best6 = (nx, ny, nv, ndj, nd);
                            }
                            let dw = dist1_warp[(iy * rw + ix) as usize];
                            if dw < min_dw {
                                min_dw = dw;
                                bestw = (nx, ny, nv, ndj, nd);
                            }
                            let k = pack_key(nx, ny, nv, ndj, njh, ngr);
                            if !vis.insert(k) { continue; }
                            let cidx = nodes.len();
                            nodes.push(FastNode {
                                parent: ni as u32, mask: m, d: nd, x: nx, y: ny, v: nv, dj: ndj, jh: njh, gr: ngr,
                            });
                            q.push_back(cidx);
                        }
                    }
                    println!(
                        "  UNWEIGHTED BFS {} [{}..{},y={}] exp={} states={}: x=[{:.1}..{:.1}] y=[{:.1}..{:.1}] min_d6={} {:?} min_dw={} {:?}",
                        lbl, p.safe_x0, p.safe_x1, p.y, exp, vis.len(), min_x, max_x, min_y, max_y, min_d6, best6, min_dw, bestw
                    );
                }
                println!("=== 4PX-STEP ASCII MAP x=32..320 y=32..256 ===");
                let ep10 = ep10_idx.map(|i| exact_plats[i]);
                let ep2 = ep2_idx.map(|i| exact_plats[i]);
                for y in (32..256).step_by(4) {
                    let mut row = String::with_capacity(73);
                    for x in (32..320).step_by(4) {
                        let mut ch_c = '#';
                        let mut has_pass_warp = false;
                        let mut has_pass_disc = false;
                        let mut is_w = false;
                        let mut is_6 = false;
                        let mut is_a = false;
                        let mut is_2 = false;
                        for py in y..(y + 4).min(rh) {
                            for px in x..(x + 4).min(rw) {
                                if !is_solid(px, py) && !is_hazard(px, py) {
                                    if dist1_warp[(py * rw + px) as usize] < u16::MAX {
                                        has_pass_warp = true;
                                    } else {
                                        has_pass_disc = true;
                                    }
                                    if px + rel[2] >= 34 && px + rel[0] <= 59 && py + rel[3] >= 34 && py + rel[1] <= 60 {
                                        is_w = true;
                                    }
                                    if py == ep6.sy_i && px >= ep6.safe_x0 && px <= ep6.safe_x1 {
                                        is_6 = true;
                                    }
                                    if let Some(p10) = ep10 {
                                        if py == p10.sy_i && px >= p10.safe_x0 && px <= p10.safe_x1 {
                                            is_a = true;
                                        }
                                    }
                                    if let Some(p2) = ep2 {
                                        if py == p2.sy_i && px >= p2.safe_x0 && px <= p2.safe_x1 {
                                            is_2 = true;
                                        }
                                    }
                                }
                            }
                        }
                        if is_w { ch_c = 'W'; }
                        else if is_6 { ch_c = '6'; }
                        else if is_a { ch_c = 'A'; }
                        else if is_2 { ch_c = '2'; }
                        else if has_pass_warp { ch_c = '.'; }
                        else if has_pass_disc { ch_c = ':'; }
                        row.push(ch_c);
                    }
                    println!("y={:3} {}", y, row);
                }
            }
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }

    #[test]
    #[ignore]
    fn solve_aleph_needle_e2e() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I Wanna Aleph Needle\I Wanna Aleph Needle.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\shortcut finder test\save1.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("SKIP solve_aleph_needle_e2e: files missing");
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_e2e_aleph");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut exe_bytes = std::fs::read(&exe_path).expect("read exe");
        let assets = gm8exe::reader::from_exe(&mut exe_bytes, None::<fn(&str)>, false, true).expect("parse exe");
        let mut game = crate::game::Game::launch(
            assets,
            exe_path,
            Vec::new(),
            Some(temp_dir.clone()),
            encoding_rs::SHIFT_JIS,
            false,
            0,
            None,
            crate::game::PlayType::Record,
        )
        .expect("launch game");

        let save = crate::game::savestate::SaveState::from_file(
            &save_path,
            &mut crate::game::savestate::Buffer::new(),
        )
        .expect("load save1.bin");
        let (rep, game_renderer_state) = save.load_into(&mut game);
        let ui_renderer_state = game.renderer.state();

        let record_settings = RecordSettings::load_or_default(std::path::Path::new(r"C:\TAS Emulator"));
        let mut proj_cfg = ProjectConfig::from_file_or_default(&temp_dir.join("project.cfg"));
        proj_cfg.current_frame = rep.frame_count();
        let mut classifier = ObjectClassifier::new();
        let mut sf = ShortcutFinderState::new();

        sf.start_scan(
            &mut game,
            &game_renderer_state,
            &ui_renderer_state,
            &proj_cfg,
            &mut classifier,
            &record_settings,
            false,
            Language::English,
        );

        if let Some(an) = &sf.last_analysis {
            let goal_dist_start = sf
                .active_search
                .as_ref()
                .map(|s| s.initial_heur_px)
                .unwrap_or(f32::INFINITY);
            println!(
                "START E2E: room={} start={:?} bbox_rel={:?} goal_dist_at_start={:.1} warps={} mech={} ledges={} platforms={}",
                an.room_id,
                an.player_start,
                an.player_bbox_rel,
                goal_dist_start,
                an.warps_and_exits.len(),
                an.mechanics.len(),
                an.standable_ledges.len(),
                sf.active_search.as_ref().map(|s| s.platforms.len()).unwrap_or(0),
            );
            if let Some(s) = &sf.active_search {
                for (idx, p) in s.platforms.iter().enumerate() {
                    println!(
                        "  PLAT #{:2}: x=[{}..{}] y={} stand_y={:.1} heur={:.1}",
                        idx, p.x0, p.x1, p.y, p.stand_y, p.heur_px
                    );
                }
            }
            println!("C-SPACE ASCII MAP TOP-LEFT (8x8 cells, x=0..256, y=0..272; #=0, .=1..8, o=9..31, ' '>=32):");
            for cy in 0usize..34usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut row = String::with_capacity(32);
                for cx in 0usize..32usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    let ch = match sc {
                        0 => '#',
                        1..=8 => '.',
                        9..=31 => 'o',
                        _ => ' ',
                    };
                    row.push(ch);
                }
                println!("y={:3} |{}|", cy * 8, row);
            }
            println!("C-SPACE SAFE COUNTS TOP-LEFT DETAIL (x=32..80, y=120..184):");
            for cy in 15usize..24usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut line = format!("y={:3}:", cy * 8);
                for cx in 4usize..11usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    line.push_str(&format!(" {:2}", sc));
                }
                println!("{}", line);
            }
            println!("C-SPACE ASCII MAP (8x8 cells, x=0..336, y=416..608; #=0, .=1..8, o=9..31, ' '>=32):");
            for cy in 52usize..76usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut row = String::with_capacity(42);
                for cx in 0usize..42usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    let ch = match sc {
                        0 => '#',
                        1..=8 => '.',
                        9..=31 => 'o',
                        _ => ' ',
                    };
                    row.push(ch);
                }
                println!("y={:3} |{}|", cy * 8, row);
            }
            if let Some(s) = &sf.active_search {
                let ff_p5 = s.guidance.compute_local_forward_field(267.0, 279.1, 1200.0);
                println!("PLAT #5 (267.0,279.1) forward od (<=1200) to all finite platforms:");
                for (idx, p) in s.platforms.iter().enumerate() {
                    let od = s.guidance.query_min_field_dist(&ff_p5, p.x0, p.x1, p.stand_y);
                    if od.is_finite() {
                        println!(
                            "  from P5 -> PLAT #{:2} [{}..{}] y={} stand_y={:.1} od={:.1} heur={:.1}",
                            idx, p.x0, p.x1, p.y, p.stand_y, od, p.heur_px
                        );
                    }
                }
            }
            println!("C-SPACE ASCII MAP MID-ROOM (8x8 cells, x=240..448, y=192..368; #=0, .=1..8, o=9..31, ' '>=32):");
            for cy in 24usize..46usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut row = String::with_capacity(26);
                for cx in 30usize..56usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    let ch = match sc {
                        0 => '#',
                        1..=8 => '.',
                        9..=31 => 'o',
                        _ => ' ',
                    };
                    row.push(ch);
                }
                println!("y={:3} |{}|", cy * 8, row);
            }
            println!("C-SPACE ASCII MAP LOWER-MID (8x8 cells, x=240..480, y=352..496; #=0, .=1..8, o=9..31, ' '>=32):");
            for cy in 44usize..62usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut row = String::with_capacity(30);
                for cx in 30usize..60usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    let ch = match sc {
                        0 => '#',
                        1..=8 => '.',
                        9..=31 => 'o',
                        _ => ' ',
                    };
                    row.push(ch);
                }
                println!("y={:3} |{}|", cy * 8, row);
            }
            println!("C-SPACE ASCII MAP RIGHT-HALF (8x8 cells, x=400..800, y=128..480; #=0, .=1..8, o=9..31, ' '>=32):");
            for cy in 16usize..60usize {
                if cy >= an.grid_rows {
                    break;
                }
                let mut row = String::with_capacity(50);
                for cx in 50usize..100usize {
                    if cx >= an.grid_cols {
                        break;
                    }
                    let sc = an.cspace_safe_count.get(cy * an.grid_cols + cx).copied().unwrap_or(0);
                    let ch = match sc {
                        0 => '#',
                        1..=8 => '.',
                        9..=31 => 'o',
                        _ => ' ',
                    };
                    row.push(ch);
                }
                println!("y={:3} |{}|", cy * 8, row);
            }
            if let Some(s) = &sf.active_search {
                for &(label, px, py) in &[("P16", 434.0, 358.8), ("P13", 646.0, 439.2)] {
                    let ff = s.guidance.compute_local_forward_field(px, py, 700.0);
                    println!("PLAT {} ({:.1},{:.1}) forward od (<=700) to PLAT #0..#16:", label, px, py);
                    for (idx, p) in s.platforms.iter().enumerate() {
                        if idx > 16 {
                            break;
                        }
                        let od = s.guidance.query_min_field_dist(&ff, p.x0, p.x1, p.stand_y);
                        if od.is_finite() {
                            println!(
                                "  from {} -> PLAT #{:2} [{}..{}] y={} stand_y={:.1} od={:.1} heur={:.1}",
                                label, idx, p.x0, p.x1, p.y, p.stand_y, od, p.heur_px
                            );
                        }
                    }
                }
            }
        }

        let t0 = Instant::now();
        let mut next_log_s = 2.0f32;
        let mut prev_burst = 0usize;
        let mut prev_plats = 0usize;
        let mut last_td = f32::INFINITY;
        let mut last_pos = (0.0f64, 0.0f64);
        let mut last_v = 0.0f64;
        let mut last_dj = false;
        let mut last_exp = 0usize;
        let mut had_prev_target = false;
        while sf.is_scanning() {
            sf.tick_search(
                &mut game,
                &game_renderer_state,
                &ui_renderer_state,
                &mut classifier,
                &record_settings,
                35_000,
                Language::English,
            );
            if let Some(s) = &sf.active_search {
                let cur_plats = s.archive.values().filter(|c| c.grounded).count();
                if let Some(b) = &s.active_burst {
                    if s.rollouts_run != prev_burst {
                        if had_prev_target && prev_burst <= 160 {
                            println!(
                                "    -> prev burst exp_done={} best_target_dist={:.1} at ({:.1},{:.1}) v={:+.1} dj={}",
                                last_exp, last_td, last_pos.0, last_pos.1, last_v, last_dj
                            );
                        }
                        if s.rollouts_run <= 160 || cur_plats > prev_plats {
                            prev_burst = s.rollouts_run;
                            prev_plats = cur_plats;
                            had_prev_target = matches!(b.strategy, BeamStrategy::TargetPlatform { .. });
                            last_td = b.best_target_dist;
                            last_pos = b.best_target_pos;
                            last_v = b.best_target_vspeed;
                            last_dj = b.best_target_djump;
                            last_exp = b.expansions_done;
                            println!(
                                "  BURST #{} (plats={}) from ({:.1},{:.1}) strat={:?} xy={} exp={} d={}",
                                s.rollouts_run,
                                cur_plats,
                                b.cell_end_x,
                                b.cell_end_y,
                                b.strategy,
                                b.xy_div,
                                b.max_expansions,
                                b.max_depth,
                            );
                        } else {
                            prev_burst = s.rollouts_run;
                            had_prev_target = false;
                        }
                    } else {
                        last_td = b.best_target_dist;
                        last_pos = b.best_target_pos;
                        last_v = b.best_target_vspeed;
                        last_dj = b.best_target_djump;
                        last_exp = b.expansions_done;
                    }
                }
            }
            let elapsed_s = t0.elapsed().as_secs_f32();
            if elapsed_s >= next_log_s || !sf.is_scanning() {
                if let Some(s) = &sf.active_search {
                    let plats = s.archive.values().filter(|c| c.grounded).count();
                    let min_y = s.archive.values().map(|c| c.end_y).fold(f64::INFINITY, f64::min);
                    let max_x = s.archive.values().map(|c| c.end_x).fold(f64::NEG_INFINITY, f64::max);
                    println!(
                        "[{:.1}s] cells={} ({}p) | bursts={} | sim={} ({:.0} f/s) | best_heur={:.1}px | min_y={:.1} max_x={:.1}",
                        elapsed_s,
                        s.archive.len(),
                        plats,
                        s.rollouts_run,
                        s.simulated_frames,
                        s.simulated_frames as f32 / elapsed_s.max(0.01),
                        s.best_frontier_heur,
                        min_y,
                        max_x,
                    );
                }
                next_log_s += 2.0;
            }
            if elapsed_s >= 120.0 {
                println!("TIMEOUT at 120s!");
                if let Some(s) = &sf.active_search {
                    let mut all_c: Vec<_> = s
                        .archive
                        .values()
                        .filter(|c| c.grounded)
                        .map(|c| (c.heur_px, c.end_x, c.end_y, c.g_frames, c.times_selected))
                        .collect();
                    all_c.sort_by(|a, b| a.0.total_cmp(&b.0));
                    println!("Top 15 grounded cells ({}): {:?}", all_c.len(), &all_c[..all_c.len().min(15)]);
                }
                break;
            }
        }

        match &sf.status {
            ShortcutStatus::Found(sol) => {
                let mut reversals = 0usize;
                let mut zigzags = 0usize;
                let mut last_dir = 0i8;
                let mut last_rev_frame: Option<usize> = None;
                for (fi, &m) in sol.input_steps.iter().enumerate() {
                    let d = mask_horiz_dir(m);
                    if d != 0 {
                        if last_dir != 0 && d != last_dir {
                            reversals += 1;
                            if last_rev_frame.is_some_and(|rf| fi - rf <= 12) {
                                zigzags += 1;
                            }
                            last_rev_frame = Some(fi);
                        }
                        last_dir = d;
                    }
                }
                println!(
                    "FOUND SOLUTION in {:.2}s! frames={} ({:.2}s) reversals={} zigzags={} goal='{}' min_haz={:?} traj_len={} mech={}",
                    t0.elapsed().as_secs_f32(),
                    sol.total_frames,
                    sol.total_frames as f64 / f64::from(sol.room_speed.max(1)),
                    reversals,
                    zigzags,
                    sol.goal_label,
                    sol.min_hazard_px,
                    sol.trajectory.len(),
                    sol.mechanics_triggered,
                );
            },
            ShortcutStatus::NotFound { reason, explored_nodes, .. } => {
                panic!("NotFound after {} bursts: {}", explored_nodes, reason);
            },
            _ => panic!("Scan did not finish in 90s"),
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }

    #[test]
    #[ignore]
    fn diag_cultured2_rvenus1() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I wanna get Cultured 2\I Wanna Get Cultured 2 v1.5.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\I wanna get cultured 2\save6.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("MISSING FILES: exe={} save={}", exe_path.exists(), save_path.exists());
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_diag_cultured2");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut exe_bytes = std::fs::read(&exe_path).expect("read exe");
        let assets = gm8exe::reader::from_exe(&mut exe_bytes, None::<fn(&str)>, false, true).expect("parse exe");
        let mut game = crate::game::Game::launch(
            assets,
            exe_path,
            Vec::new(),
            Some(temp_dir.clone()),
            encoding_rs::SHIFT_JIS,
            false,
            0,
            None,
            crate::game::PlayType::Record,
        )
        .expect("launch game");

        let save = crate::game::savestate::SaveState::from_file(
            &save_path,
            &mut crate::game::savestate::Buffer::new(),
        )
        .expect("load save1.bin");
        let (rep, game_renderer_state) = save.load_into(&mut game);
        let ui_renderer_state = game.renderer.state();

        let record_settings = RecordSettings::load_or_default(std::path::Path::new(r"C:\TAS Emulator"));
        let mut proj_cfg = ProjectConfig::from_file_or_default(&temp_dir.join("project.cfg"));
        proj_cfg.current_frame = rep.frame_count();
        let mut classifier = ObjectClassifier::new();
        let mut sf = ShortcutFinderState::new();

        sf.start_scan(
            &mut game,
            &game_renderer_state,
            &ui_renderer_state,
            &proj_cfg,
            &mut classifier,
            &record_settings,
            false,
            Language::English,
        );

        if let Some(an) = &sf.last_analysis {
            println!(
                "ANALYSIS: room_id={} room_name='{}' size={}x{} start={:?} bbox_rel={:?} moving_haz={} moving_solid={} has_moving_warps={} static_solids={} static_platforms={} standable_ledges={} open_edges={:?}",
                an.room_id,
                an.room_name,
                an.room_w,
                an.room_h,
                an.player_start,
                an.player_bbox_rel,
                an.moving_hazard_count,
                an.moving_solid_count,
                an.has_moving_warps,
                an.static_solids.len(),
                an.static_platforms.len(),
                an.standable_ledges.len(),
                an.open_edges,
            );
            println!("WARPS ({}):", an.warps_and_exits.len());
            for w in &an.warps_and_exits {
                println!("  warp oid={} name='{}' bbox={:?}", w.object_index, w.name, w.bbox);
            }
            println!("MECHANICS ({}):", an.mechanics.len());
            for m in &an.mechanics {
                println!("  mech oid={} name='{}' bbox={:?}", m.object_index, m.name, m.bbox);
            }
            println!("MOVING INSTANCES (baseline_ids={}):", an.baseline_moving_ids.len());
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let iid = inst.id.get();
                let hs = inst.hspeed.get().into_inner();
                let vs = inst.vspeed.get().into_inner();
                if an.baseline_moving_ids.contains(&iid) || hs.abs() > 1e-4 || vs.abs() > 1e-4 {
                    let oid = inst.object_index.get();
                    let name = game
                        .assets
                        .objects
                        .get_asset(oid)
                        .map(|o| o.name.decode(game.encoding).into_owned())
                        .unwrap_or_else(|| format!("obj_{}", oid));
                    let cat = classifier.category_of(oid);
                    let mask_id = {
                        let m = inst.mask_index.get();
                        if m >= 0 { m } else { inst.sprite_index.get() }
                    };
                    let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
                    let bb = compute_gm8_bbox_i32(inst, spr);
                    println!(
                        "  moving iid={} oid={} name='{}' cat={:?} solid={} hs={:.4} vs={:.4} bbox={:?}",
                        iid,
                        oid,
                        name,
                        cat,
                        inst.solid.get(),
                        hs,
                        vs,
                        bb
                    );
                }
            }
        } else {
            println!("ANALYSIS IS NONE!");
        }

        if let Some(s) = &sf.active_search {
            println!(
                "SEARCH INIT: initial_heur={:.1} beam_platforms={} surrogate_some={}",
                s.initial_heur_px,
                s.platforms.len(),
                s.surrogate_planner.is_some(),
            );
            if let Some(sp) = &s.surrogate_planner {
                println!(
                    "SURROGATE SOME: exact_plats={} start_plat={} d1_start={}",
                    sp.exact_plats.len(),
                    sp.start_plat,
                    sp.min_dist1_goal[sp.start_plat]
                );
                for (pi, ep) in sp.exact_plats.iter().enumerate() {
                    println!(
                        "  EP {:2}: x=[{}..{}] y={} sy_i={} d1_goal={}",
                        pi, ep.safe_x0, ep.safe_x1, ep.y, ep.sy_i, sp.min_dist1_goal[pi]
                    );
                }
            } else if let Some(an) = &sf.last_analysis {
                let reason = if an.room_w <= 0 || an.room_h <= 0 || an.room_w > 2048 || an.room_h > 2048 {
                    "room dimensions out of bounds"
                } else if an.moving_hazard_count > 0 || an.moving_solid_count > 0 || !an.mechanics.is_empty() || an.has_moving_warps {
                    "blocked by moving_haz/moving_solid/mechanics/moving_warps"
                } else if an.warps_and_exits.is_empty() {
                    "empty goal_bboxes (no warps_and_exits)"
                } else {
                    "SurrogatePhysics::probe or start_plat lookup failed (e.g. player mid-air / crouch / custom speed / blocked probe dir)"
                };
                let pphys = inspect_player_physics(&game, &classifier, record_settings.player_mask_override);
                println!("SURROGATE NONE reason: {} | start_phys={:?}", reason, pphys.as_ref().map(|p| (p.x, p.y, p.hspeed, p.vspeed, p.gravity, p.djump, p.solid_clear)));
            }
        } else {
            println!("ACTIVE SEARCH IS NONE! status={:?}", std::mem::discriminant(&sf.status));
        }

        let t0 = Instant::now();
        let mut next_log_s = 2.0f32;
        while sf.is_scanning() {
            sf.tick_search(
                &mut game,
                &game_renderer_state,
                &ui_renderer_state,
                &mut classifier,
                &record_settings,
                35_000,
                Language::English,
            );
            let elapsed_s = t0.elapsed().as_secs_f32();
            if elapsed_s >= next_log_s {
                next_log_s += 2.0;
                if let Some(s) = &sf.active_search {
                    let g_cells = s.archive.values().filter(|c| c.grounded).count();
                    let min_heur = s.archive.values().map(|c| c.heur_px).fold(f32::INFINITY, f32::min);
                    println!(
                        "[{:.1}s] cells={} (grounded={}) bursts={} sim={} best_frontier_heur={:.1} min_cell_heur={:.1} surrogate={}",
                        elapsed_s,
                        s.archive.len(),
                        g_cells,
                        s.rollouts_run,
                        s.simulated_frames,
                        s.best_frontier_heur,
                        min_heur,
                        s.surrogate_planner.is_some(),
                    );
                }
            }
            if elapsed_s >= 30.0 {
                println!("DIAG 30s cap reached.");
                break;
            }
        }

        match &sf.status {
            ShortcutStatus::Found(sol) => {
                let mut reversals = 0usize;
                let mut zigzags = 0usize;
                let mut last_dir = 0i8;
                let mut last_rev_frame: Option<usize> = None;
                for (fi, &m) in sol.input_steps.iter().enumerate() {
                    let d = mask_horiz_dir(m);
                    if d != 0 {
                        if last_dir != 0 && d != last_dir {
                            reversals += 1;
                            if last_rev_frame.is_some_and(|rf| fi - rf <= 12) {
                                zigzags += 1;
                            }
                            last_rev_frame = Some(fi);
                        }
                        last_dir = d;
                    }
                }
                println!(
                    "FOUND SOLUTION in {:.2}s! frames={} ({:.2}s) reversals={} zigzags={} goal='{}' min_haz={:?} traj_len={} mech={}",
                    t0.elapsed().as_secs_f32(),
                    sol.total_frames,
                    sol.total_frames as f64 / f64::from(sol.room_speed.max(1)),
                    reversals,
                    zigzags,
                    sol.goal_label,
                    sol.min_hazard_px,
                    sol.trajectory.len(),
                    sol.mechanics_triggered,
                );
                assert!(
                    sol.goal_label.to_ascii_lowercase().contains("venuswarp"),
                    "expected real warp o_venusWarp, got '{}'",
                    sol.goal_label
                );
            },
            ShortcutStatus::NotFound { reason, explored_nodes, .. } => {
                panic!("DIAG STATUS: NotFound ({}): {}", explored_nodes, reason);
            },
            ShortcutStatus::Scanning { .. } => {
                panic!("DIAG STATUS: Still scanning at 30s.");
            },
            other => {
                panic!("DIAG STATUS: {:?}", std::mem::discriminant(other));
            },
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }

    #[test]
    #[ignore]
    fn diag_cultured2_rkale2() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I wanna get Cultured 2\I Wanna Get Cultured 2 v1.5.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\I wanna get cultured 2\save9.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("MISSING FILES: exe={} save={}", exe_path.exists(), save_path.exists());
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_diag_rkale2");
        let _ = std::fs::remove_dir_all(&temp_dir);
        let _ = std::fs::create_dir_all(&temp_dir);

        let mut exe_bytes = std::fs::read(&exe_path).expect("read exe");
        let assets = gm8exe::reader::from_exe(&mut exe_bytes, None::<fn(&str)>, false, true).expect("parse exe");
        let mut game = crate::game::Game::launch(
            assets,
            exe_path,
            Vec::new(),
            Some(temp_dir.clone()),
            encoding_rs::SHIFT_JIS,
            false,
            0,
            None,
            crate::game::PlayType::Record,
        )
        .expect("launch game");

        let save = crate::game::savestate::SaveState::from_file(
            &save_path,
            &mut crate::game::savestate::Buffer::new(),
        )
        .expect("load save9.bin");
        let (rep, game_renderer_state) = save.load_into(&mut game);
        let ui_renderer_state = game.renderer.state();

        let record_settings = RecordSettings::load_or_default(std::path::Path::new(r"C:\TAS Emulator"));
        let mut proj_cfg = ProjectConfig::from_file_or_default(&temp_dir.join("project.cfg"));
        proj_cfg.current_frame = rep.frame_count();
        let mut classifier = ObjectClassifier::new();
        let mut sf = ShortcutFinderState::new();

        sf.start_scan(
            &mut game,
            &game_renderer_state,
            &ui_renderer_state,
            &proj_cfg,
            &mut classifier,
            &record_settings,
            false,
            Language::English,
        );

        if let Some(an) = &sf.last_analysis {
            println!(
                "ANALYSIS: room_id={} room_name='{}' size={}x{} start={:?} bbox_rel={:?} moving_haz={} moving_solid={} has_moving_warps={} static_solids={} static_platforms={} standable_ledges={} open_edges={:?}",
                an.room_id,
                an.room_name,
                an.room_w,
                an.room_h,
                an.player_start,
                an.player_bbox_rel,
                an.moving_hazard_count,
                an.moving_solid_count,
                an.has_moving_warps,
                an.static_solids.len(),
                an.static_platforms.len(),
                an.standable_ledges.len(),
                an.open_edges,
            );
            println!("WARPS ({}):", an.warps_and_exits.len());
            for w in &an.warps_and_exits {
                println!("  warp oid={} name='{}' bbox={:?}", w.object_index, w.name, w.bbox);
            }
            println!("MECHANICS ({}):", an.mechanics.len());
            for m in &an.mechanics {
                println!("  mech oid={} name='{}' bbox={:?}", m.object_index, m.name, m.bbox);
            }
        }

        // Dump all unique object types present in the room
        {
            #[allow(clippy::type_complexity)]
            let mut by_oid: std::collections::BTreeMap<i32, (String, HitboxCategory, bool, bool, bool, usize, Vec<[i32; 4]>)> =
                std::collections::BTreeMap::new();
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                let name = game
                    .assets
                    .objects
                    .get_asset(oid)
                    .map(|o| o.name.decode(game.encoding).into_owned())
                    .unwrap_or_else(|| format!("obj_{}", oid));
                let cat = classifier.category_of(oid);
                let solid = inst.solid.get();
                let vis = inst.visible.get();
                let pers = inst.persistent.get();
                let mask_id = {
                    let m = inst.mask_index.get();
                    if m >= 0 { m } else { inst.sprite_index.get() }
                };
                let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
                let bb = compute_gm8_bbox_i32(inst, spr);
                let entry = by_oid
                    .entry(oid)
                    .or_insert_with(|| (name, cat, solid, vis, pers, 0, Vec::new()));
                entry.5 += 1;
                if let Some(b) = bb {
                    if entry.6.len() < 3 {
                        entry.6.push(b);
                    }
                }
            }
            println!("UNIQUE OBJECTS IN ROOM ({}):", by_oid.len());
            for (oid, (name, cat, solid, vis, pers, cnt, bbs)) in &by_oid {
                println!(
                    "  oid={:4} cnt={:3} cat={:<7?} solid={:<5} vis={:<5} pers={:<5} name='{}' sample_bb={:?}",
                    oid, cnt, cat, solid, vis, pers, name, bbs
                );
            }
        }

        if let Some(s) = &sf.active_search {
            println!(
                "SEARCH INIT: initial_heur={:.1} beam_platforms={} surrogate_some={}",
                s.initial_heur_px,
                s.platforms.len(),
                s.surrogate_planner.is_some(),
            );
            if let Some(sp) = &s.surrogate_planner {
                println!(
                    "SURROGATE SOME: exact_plats={} start_plat={} d1_start={}",
                    sp.exact_plats.len(),
                    sp.start_plat,
                    sp.min_dist1_goal[sp.start_plat]
                );
                for (pi, ep) in sp.exact_plats.iter().enumerate() {
                    println!(
                        "  EP {:2}: x=[{}..{}] y={} sy_i={} d1_goal={}",
                        pi, ep.safe_x0, ep.safe_x1, ep.y, ep.sy_i, sp.min_dist1_goal[pi]
                    );
                }
            } else if let Some(an) = &sf.last_analysis {
                let pphys = inspect_player_physics(&game, &classifier, record_settings.player_mask_override);
                println!(
                    "SURROGATE NONE: moving_haz={} moving_solid={} mech={} moving_warps={} warps={} start_phys={:?}",
                    an.moving_hazard_count,
                    an.moving_solid_count,
                    an.mechanics.len(),
                    an.has_moving_warps,
                    an.warps_and_exits.len(),
                    pphys.as_ref().map(|p| (p.x, p.y, p.hspeed, p.vspeed, p.gravity, p.djump, p.solid_clear)),
                );
            }
        }

        let t0 = Instant::now();
        let mut next_log_s = 2.0f32;
        while sf.is_scanning() {
            sf.tick_search(
                &mut game,
                &game_renderer_state,
                &ui_renderer_state,
                &mut classifier,
                &record_settings,
                35_000,
                Language::English,
            );
            let elapsed_s = t0.elapsed().as_secs_f32();
            if elapsed_s >= next_log_s {
                next_log_s += 2.0;
                if let Some(s) = &sf.active_search {
                    let g_cells = s.archive.values().filter(|c| c.grounded).count();
                    let min_heur = s.archive.values().map(|c| c.heur_px).fold(f32::INFINITY, f32::min);
                    println!(
                        "[{:.1}s] cells={} (grounded={}) bursts={} sim={} best_frontier_heur={:.1} min_cell_heur={:.1} surrogate={}",
                        elapsed_s,
                        s.archive.len(),
                        g_cells,
                        s.rollouts_run,
                        s.simulated_frames,
                        s.best_frontier_heur,
                        min_heur,
                        s.surrogate_planner.is_some(),
                    );
                }
            }
            if elapsed_s >= 30.0 {
                println!("DIAG 30s cap reached.");
                break;
            }
        }

        match &sf.status {
            ShortcutStatus::Found(sol) => {
                let mut reversals = 0usize;
                let mut zigzags = 0usize;
                let mut last_dir = 0i8;
                let mut last_rev_frame: Option<usize> = None;
                for (fi, &m) in sol.input_steps.iter().enumerate() {
                    let d = mask_horiz_dir(m);
                    if d != 0 {
                        if last_dir != 0 && d != last_dir {
                            reversals += 1;
                            if last_rev_frame.is_some_and(|rf| fi - rf <= 12) {
                                zigzags += 1;
                            }
                            last_rev_frame = Some(fi);
                        }
                        last_dir = d;
                    }
                }
                println!(
                    "FOUND SOLUTION in {:.2}s! frames={} ({:.2}s) reversals={} zigzags={} goal='{}' min_haz={:?} traj_len={} mech={}",
                    t0.elapsed().as_secs_f32(),
                    sol.total_frames,
                    sol.total_frames as f64 / f64::from(sol.room_speed.max(1)),
                    reversals,
                    zigzags,
                    sol.goal_label,
                    sol.min_hazard_px,
                    sol.trajectory.len(),
                    sol.mechanics_triggered,
                );
                assert!(
                    sol.goal_label.to_ascii_lowercase().contains("owarp"),
                    "expected warp oWarp, got '{}'",
                    sol.goal_label
                );
            },
            ShortcutStatus::NotFound { reason, explored_nodes, .. } => {
                panic!("DIAG STATUS: NotFound ({}): {}", explored_nodes, reason);
            },
            ShortcutStatus::Scanning { .. } => {
                panic!("DIAG STATUS: Still scanning at 30s.");
            },
            other => {
                panic!("DIAG STATUS: {:?}", std::mem::discriminant(other));
            },
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }
}

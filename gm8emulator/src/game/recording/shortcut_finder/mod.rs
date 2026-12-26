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


mod analysis;
mod bruteforcer;
mod combat_brute;
mod go_explore;
pub mod segment_opt;
mod surrogate;
mod ui;
#[cfg(test)]
mod tests;

use analysis::*;
use bruteforcer::*;
use go_explore::*;
use surrogate::*;
pub use ui::draw_shortcut_overlay;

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
/// Holds alternate Shift (`RightShift` when primary Jump is `LeftShift`) so `vk_shift` triggers a clean `keyboard_check_pressed` without releasing primary Shift.
pub const MASK_JUMP_RSHIFT: u16 = 1 << 10;

const GRID_CELL_PX: i32 = 8;
const MAX_CLIMB_BUDGET: u16 = 42; // ~168 px straight / 128x80 diagonal double-jump climb envelope
const MAX_BURST_SNAP_BYTES: usize = 48 * 1024 * 1024;
const MAX_BRIDGE_SNAP_BYTES: usize = 32 * 1024 * 1024;
const MAX_ARCHIVE_SNAP_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIST1_PLAT_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_OPT_FIELDS_CACHED: usize = 32;
const MAX_FORWARD_FIELD_CACHE: usize = 64;
const MAX_LOCAL_TARGET_CACHE: usize = 48;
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
    pub jump_alt: u8,
    pub shoot: u8,
}

impl ShortcutVks {
    pub fn resolve() -> Self {
        let jump = input::ramen2vk(GameKeySlot::Jump.target_ramen_key());
        let rshift = input::Button::RightShift as u8;
        let lshift = input::Button::LeftShift as u8;
        let jump_alt = if jump == rshift { lshift } else { rshift };
        Self {
            left: input::ramen2vk(GameKeySlot::Left.target_ramen_key()),
            right: input::ramen2vk(GameKeySlot::Right.target_ramen_key()),
            up: input::ramen2vk(GameKeySlot::Up.target_ramen_key()),
            down: input::ramen2vk(GameKeySlot::Down.target_ramen_key()),
            jump,
            jump_alt,
            shoot: input::ramen2vk(GameKeySlot::Shoot.target_ramen_key()),
        }
    }

    fn slot_pairs(&self) -> [(u16, u8, Option<u16>, Option<u16>, Option<u16>); 7] {
        let mut pairs = [
            (MASK_LEFT, self.left, None, None, None),
            (MASK_RIGHT, self.right, None, None, None),
            (MASK_UP, self.up, None, None, None),
            (MASK_DOWN, self.down, None, None, None),
            (MASK_JUMP, self.jump, Some(MASK_JUMP_TAP), Some(MASK_JUMP_REPRESS), Some(MASK_JUMP_CACTUS)),
            (MASK_JUMP_RSHIFT, self.jump_alt, None, None, None),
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

fn try_activate_up_entry(
    game: &mut Game,
    analysis: &RoomAnalysis,
    goal: ShortcutGoalMode,
    vks: &ShortcutVks,
    mouse_pos: (i32, i32),
    held: u16,
) -> (Option<Vec<u16>>, u64) {
    try_activate_up_entry_while(game, analysis, goal, vks, mouse_pos, held, 0, false)
}

// The Bruteforcer can press Up on the movement frame which enters a door.
// Outside confirmed contact, only an alarm newly armed on the chosen native
// door may identify the exit; an incidental room change is not success.
fn try_activate_up_entry_while(
    game: &mut Game, analysis: &RoomAnalysis, goal: ShortcutGoalMode, vks: &ShortcutVks,
    mouse_pos: (i32,i32), mut held: u16, motion: u16, require_armed: bool,
) -> (Option<Vec<u16>>, u64) {
    // Some entries arm a short transition alarm instead of changing rooms on Up's keypress.
    // Wait only on a door whose alarm was newly armed: never accept a mere overlap,
    // a decorative fade, or a stale timer as a completed transition.
    let door_ids: Vec<_> = analysis
        .warps_and_exits
        .iter()
        .filter(|w| w.name.eq_ignore_ascii_case("warpdoor"))
        .map(|w| w.object_index)
        .collect();
    let entry_alarm = |g: &Game| -> Vec<(i32, i32)> {
        if door_ids.is_empty() { return Vec::new(); }
        let mut alarms=Vec::new();
        let mut it=g.room.instance_list.iter_by_drawing();
        while let Some(h)=it.next(&g.room.instance_list) {
            let inst=g.room.instance_list.get(h);
            if door_ids.contains(&inst.object_index.get()) {
                match goal {
                    ShortcutGoalMode::SpecificEntry { object_index, bbox, .. } => {
                        if inst.object_index.get() != object_index { continue; }
                        let mask = if inst.mask_index.get() >= 0 { inst.mask_index.get() } else { inst.sprite_index.get() };
                        let spr = g.assets.sprites.get_asset(mask).map(|s| s.as_ref());
                        if compute_gm8_bbox_i32(inst, spr) != Some(bbox) { continue; }
                    }
                    ShortcutGoalMode::WarpDestination { object_index, .. }
                        if inst.object_index.get() != object_index => continue,
                    ShortcutGoalMode::SpecificObject(id) if inst.object_index.get() != id => continue,
                    _ => {}
                }
                alarms.push((inst.id.get(),inst.alarms.borrow().get(&0).copied().unwrap_or(-1)));
            }
        }
        alarms
    };
    let accepted_room = |room_id: i32| match goal {
        ShortcutGoalMode::WarpDestination { from, to, .. } => analysis.room_id == from && room_id == to,
        _ => room_id != analysis.room_id,
    };
    let before=entry_alarm(game);
    let snap = FastSearchSnapshot::capture(game);
    let sequence = [motion & !MASK_UP, motion | MASK_UP];
    let plan = if held & MASK_UP == 0 { &sequence[1..] } else { &sequence[..] };
    for (i, &mask) in plan.iter().enumerate() {
        let (frame, next_held) = build_frame_from_mask(held, mask, vks, mouse_pos);
        held = next_held;
        if !step_sim_frame(game, &frame) || has_death_obj_only(game, &analysis.death_obj_flags) {
            snap.restore(game);
            return (None, i as u64 + 1);
        }
        if game.room.id != analysis.room_id {
            if require_armed || !accepted_room(game.room.id) {
                snap.restore(game);
                return (None, i as u64 + 1);
            }
            return (Some(plan[..=i].to_vec()), i as u64 + 1);
        }
    }
    let armed=entry_alarm(game).into_iter().filter(|&(id,t)| (1..=30).contains(&t)
        && before.iter().any(|&(old_id,old_t)|old_id==id && old_t<=0)).max_by_key(|(_,t)|*t);
    let delay=armed.map_or(0,|(_,t)|t);
    let same_landing=armed.and_then(|(id,_)|{
        let mut it=game.room.instance_list.iter_by_drawing();
        while let Some(h)=it.next(&game.room.instance_list){
            let i=game.room.instance_list.get(h);if i.id.get()!=id {continue;}
            let fields=i.fields.borrow();
            let field=|k:&[u8]| fields.get(&game.compiler.find_field_id(k)?)?.get(0)?.as_real().map(|n|n.into_inner());
            if field(b"roomTo")? as i32 == analysis.room_id {return Some((field(b"warpx")?,field(b"warpy")?));}
        }
        None
    });
    let position=|g:&Game| {
        let h=g.room.instance_list.iter_by_identity(analysis.player_obj_id?).next(&g.room.instance_list)?;
        let i=g.room.instance_list.get(h);Some((i.x.get().into_inner(),i.y.get().into_inner()))
    };
    let mut simulated=plan.len() as u64;
    for _ in 0..delay {
        let old_pos=if same_landing.is_some(){position(game)}else{None};
        let (frame, next)=build_frame_from_mask(held,0,vks,mouse_pos);
        held=next; simulated+=1;
        if !step_sim_frame(game,&frame) || has_death_obj_only(game,&analysis.death_obj_flags) { break; }
        // A door may reload its own map at a different checkpoint. Require
        // both the newly armed native alarm and an actual discontinuous jump
        // to the destination specified on that exact door instance.
        let jumped=old_pos.zip(position(game)).zip(same_landing).is_some_and(|(((x,y),(nx,ny)),(tx,ty))|
            (x-nx).hypot(y-ny)>32. && (nx-tx).abs()<=4. && (ny-ty).abs()<=4.);
        let allow_same = !matches!(goal, ShortcutGoalMode::WarpDestination { .. });
        if game.room.id != analysis.room_id {
            if !accepted_room(game.room.id) {
                break;
            }
            let mut verified = plan.to_vec();
            verified.resize(simulated as usize, 0);
            return (Some(verified), simulated);
        }
        if allow_same && jumped {
            let mut verified=plan.to_vec(); verified.resize(simulated as usize,0);
            return (Some(verified),simulated);
        }
    }
    snap.restore(game);
    (None, simulated)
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
    /// A collision portal family with an explicit native destination. All matching tiles are interchangeable.
    WarpDestination { from: i32, to: i32, object_index: i32 },
    SwitchContact { room_id:i32, channel:i32, bbox:[i32;4] },
    /// A later passage is sealed until a real projectile removes this instance.
    ShotBarrier {room_id:i32, oid:i32, iid:i32, bbox:[i32;4], station:[i32;2]},
    SpecificEntry { room_id: i32, object_index: i32, bbox: [i32; 4] },
    RoomEdge(EdgeDir),
    CustomPoint(i32, i32),
}

impl ShortcutGoalMode {
    /// Room changes caused by an unrelated exit must not satisfy a pinned target.
    fn accepts_transition(self, from: i32, to: i32) -> bool {
        match self {
            Self::WarpDestination { from: f, to: t, .. } => f == from && t == to && f != t,
            Self::ShotBarrier{..} | Self::SwitchContact { .. } | Self::SpecificEntry { .. } | Self::CustomPoint(_, _) => false,
            Self::Auto => from != to,
            // A room number alone does not identify which exit fired.
            Self::SpecificObject(_) | Self::RoomEdge(_) => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShortcutPickMode {
    None,
    PickGoal,
    PickWaypoint,
}

#[derive(Clone, Debug)]
pub struct PartialShortcutPath {
    pub anchor_frame: usize,
    pub anchor_room: i32,
    pub steps: Vec<u16>,
    pub trajectory: Vec<ShortcutTrajPoint>,
    pub label: String,
    pub heur_px: f32,
}

// A modeled frontier can be much farther than its real living prefix. Never
// let an estimated position/unsafe tail become the user's playable recording.
fn verify_native_partial(game:&mut Game, analysis:&RoomAnalysis, classifier:&ObjectClassifier,
    record:&RecordSettings, vks:&ShortcutVks, mouse:(i32,i32), partial:&mut PartialShortcutPath) {
    if game.room.id!=partial.anchor_room {partial.steps.clear();partial.trajectory.clear();return;}
    let snapshot=FastSearchSnapshot::capture(game);
    let mut held=read_held_mask_from_game(game,vks);
    partial.trajectory.clear();
    let mut count=0;
    for &mask in &partial.steps {
        let (f,now)=build_frame_from_mask(held,mask,vks,mouse);held=now;
        if !step_sim_frame(game,&f) || game.room.id!=partial.anchor_room {break;}
        let Some(p)=fast_step_check(game,classifier,record.player_mask_override,analysis) else {break;};
        count+=1;
        partial.trajectory.push(ShortcutTrajPoint{room_id:game.room.id,
            x:p.x as f32,y:p.y as f32,is_jump:mask&(MASK_JUMP|MASK_JUMP_TAP|MASK_JUMP_REPRESS)!=0,
            is_shoot:mask&(MASK_SHOOT|MASK_SHOOT_TAP)!=0,is_mechanic:false});
    }
    partial.steps.truncate(count);
    snapshot.restore(game);
}

// A point a few frames before an inevitable fall is not a useful new search
// anchor, even when it is alive and has a lower geometric distance. Test a
// small set of real evasive continuations; none becomes part of the solution.
fn frontier_has_continuation(game:&mut Game, analysis:&RoomAnalysis, vks:&ShortcutVks, mouse:(i32,i32)) -> bool {
    let snap=FastSearchSnapshot::capture(game);
    let held0=read_held_mask_from_game(game,vks);
    for dir in [0,MASK_LEFT,MASK_RIGHT] {
        for jump in [false,true] {
            snap.restore(game);
            let mut held=held0;
            let mut live=true;
            for t in 0..24 {
                let key=dir | if jump && t==0 {MASK_JUMP_REPRESS} else if jump && t<12 {MASK_JUMP} else {0};
                let (frame,next)=build_frame_from_mask(held,key,vks,mouse);held=next;
                if !step_sim_frame(game,&frame) || game.room.id!=analysis.room_id || has_death_obj_only(game,&analysis.death_obj_flags) {
                    live=false;break;
                }
            }
            if live {snap.restore(game);return true;}
        }
    }
    snap.restore(game);false
}

#[derive(Clone, Debug)]
pub struct ShortcutFinderConfig {
    pub goal_mode: ShortcutGoalMode,
    pub allow_shoot: bool,
    pub allow_wait: bool,
    pub min_clearance_px: f64,
    pub strict_clearance: bool,
    pub enable_tas_polish: bool,
    pub allow_cactus: bool,
    pub allow_dual_shift: bool,
    pub use_water_gravity_offset: bool,
    pub wrap_horizontal: bool,
    pub wrap_vertical: bool,
    pub show_heatmap: bool,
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
            enable_tas_polish: true,
            allow_cactus: true,
            allow_dual_shift: true,
            use_water_gravity_offset: false,
            wrap_horizontal: false,
            wrap_vertical: false,
            show_heatmap: false,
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
    /// Present only on recognised passive portals with an explicit valid roomTo field.
    pub destination_room: Option<i32>,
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
    pub static_refreshers: Vec<[i32; 4]>,
    pub static_waters: Vec<(WaterKind, [i32; 4])>,
    pub static_vines: Vec<(VineSide, [i32; 4])>,
    pub static_vine_behaviors: Vec<VineBehavior>,
    pub static_grav_arrows: Vec<(bool, [i32; 4])>,
    pub static_env_effects: Vec<(EnvEffectKind, [i32; 4])>,
    pub platform_obj_flags: Vec<bool>,
    pub refresher_obj_flags: Vec<bool>,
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
    pub saved_frames: usize,
    pub room_speed: u32,
    pub min_hazard_px: Option<f64>,
    pub mechanics_triggered: usize,
    pub goal_label: String,
    pub reach_room: i32,
    pub attempt_number: usize,
    pub path_hash: u64,
    pub notation_vertical: String,
    pub notation_horizontal: String,
}

#[derive(Clone, Debug)]
pub enum ShortcutUiAction {
    None,
    UsePath { steps: Vec<u16>, start_room: i32, scan_revision: u64 },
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


#[derive(Default)]
struct CachedBruteRoom {
    physics: Option<BrutePhysicsParams>,
    spikes: Option<Vec<SpikeTrack>>,
}

fn brute_model_cache_key(
    game: &Game,
    analysis: &RoomAnalysis,
    settings: &RecordSettings,
    frame: usize,
    initial_held: u16,
    initial_mouse_pos: (i32, i32),
    config: &ShortcutFinderConfig,
    classifier: &ObjectClassifier,
) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    analysis.room_id.hash(&mut hash);
    analysis.room_w.hash(&mut hash);
    analysis.room_h.hash(&mut hash);
    frame.hash(&mut hash);
    initial_held.hash(&mut hash);
    initial_mouse_pos.hash(&mut hash);
    game.rand.seed().hash(&mut hash);
    settings.revision.hash(&mut hash);
    settings.player_mask_override.hash(&mut hash);
    analysis.player_obj_id.hash(&mut hash);
    config.allow_shoot.hash(&mut hash);
    config.allow_wait.hash(&mut hash);
    config.allow_cactus.hash(&mut hash);
    config.allow_dual_shift.hash(&mut hash);
    config.use_water_gravity_offset.hash(&mut hash);
    config.wrap_horizontal.hash(&mut hash);
    config.wrap_vertical.hash(&mut hash);
    game.room.speed.hash(&mut hash);
    game.frame_counter.hash(&mut hash);
    analysis.player_start.map(|(x, y)| (x.to_bits(), y.to_bits())).hash(&mut hash);
    compute_mechanic_sig(game, classifier, analysis).hash(&mut hash);
    let mut global_fields: Vec<_> = game.globals.fields.iter().collect();
    global_fields.sort_unstable_by_key(|(id, _)| **id);
    for (&id, field) in global_fields {
        id.hash(&mut hash);
        hash_gml_field(field, &mut hash);
    }
    let mut instances = Vec::new();
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let mut alarms: Vec<_> = inst.alarms.borrow().iter().map(|(&id, &timer)| (id, timer)).collect();
        alarms.sort_unstable();
        instances.push((
            inst.id.get(), inst.object_index.get(), inst.x.get().into_inner().to_bits(),
            inst.y.get().into_inner().to_bits(), inst.hspeed.get().into_inner().to_bits(),
            inst.vspeed.get().into_inner().to_bits(), inst.gravity.get().into_inner().to_bits(),
            inst.image_index.get().into_inner().to_bits(), inst.image_speed.get().into_inner().to_bits(),
            inst.image_xscale.get().into_inner().to_bits(), inst.image_yscale.get().into_inner().to_bits(),
        ));
        inst.gravity_direction.get().into_inner().to_bits().hash(&mut hash);
        inst.direction.get().into_inner().to_bits().hash(&mut hash);
        inst.friction.get().into_inner().to_bits().hash(&mut hash);
        inst.visible.get().hash(&mut hash);
        inst.image_angle.get().into_inner().to_bits().hash(&mut hash);
        inst.solid.get().hash(&mut hash);
        inst.sprite_index.get().hash(&mut hash);
        inst.mask_index.get().hash(&mut hash);
        alarms.hash(&mut hash);
        let fields = inst.fields.borrow();
        let mut fields: Vec<_> = fields.iter().collect();
        fields.sort_unstable_by_key(|(id, _)| **id);
        for (&id, field) in fields {
            id.hash(&mut hash);
            hash_gml_field(field, &mut hash);
        }
    }
    instances.hash(&mut hash);
    hash.finish()
}

fn hash_gml_field(field: &crate::instance::Field, hash: &mut impl Hasher) {
    match field {
        crate::instance::Field::Single(value) => {
            0u8.hash(hash);
            hash_gml_value(value, hash);
        }
        crate::instance::Field::Array(values) => {
            1u8.hash(hash);
            let mut values: Vec<_> = values.iter().collect();
            values.sort_unstable_by_key(|(index, _)| **index);
            for (&index, value) in values {
                index.hash(hash);
                hash_gml_value(value, hash);
            }
        }
    }
}

fn hash_gml_value(value: &crate::gml::Value, hash: &mut impl Hasher) {
    match value {
        crate::gml::Value::Real(value) => {
            0u8.hash(hash);
            value.into_inner().to_bits().hash(hash);
        }
        crate::gml::Value::Str(value) => {
            1u8.hash(hash);
            value.as_ref().hash(hash);
        }
    }
}

struct ActiveShortcutSearch {
    model_cache_key: Option<u64>,
    cached_forecast: bool,
    cached_physics_attempts: u8,
    combat_brute: Option<combat_brute::NativeBrute>,
    native_frontier_restarts: u8,
    bruteforcer: Option<BruteforcerPlanner>,
    fast_root_snap: Rc<FastSearchSnapshot>,
    surrogate_planner: Option<FastSurrogatePlanner>,
    original_base_snapshot: Rc<SimSnapshot>,
    base_snapshot: Rc<SimSnapshot>,
    anchor_frame: usize,
    anchor_room: i32,
    room_speed: u32,
    initial_mouse_pos: (i32, i32),
    vks: ShortcutVks,
    config: ShortcutFinderConfig,
    stage_goals: Vec<ShortcutGoalMode>,
    stage_idx: usize,
    prefix_steps: Vec<u16>,
    prefix_traj: Vec<ShortcutTrajPoint>,
    prefix_saved_frames: usize,
    analysis: RoomAnalysis,
    guidance: GuidanceField,
    fallback_targets: Vec<(f32, f32)>,
    platforms: Vec<PlatformTarget>,
    pickup_attempts: [u16; 64],
    platform_attempts: HashMap<(i32, i32), u32>,
    drop_in_attempts: HashMap<(i32, i32), u32>,
    platform_best_td: HashMap<(i32, i32), f32>,
    forward_field_cache: HashMap<(usize, usize), Vec<f32>>,
    local_target_cache: HashMap<(i32, i32), Rc<Vec<f32>>>,
    initial_heur_px: f32,
    nodes: Vec<ArchiveNode>,
    archive: HashMap<ArchiveCellKey, ArchiveCell>,
    max_archive_cells: usize,
    keep_archive_cells: usize,
    active_burst: Option<ActiveLocalGbfsBurst>,
    prng: SplitMix64,
    best_candidate: Option<CompleteCandidate>,
    best_frontier_heur: f32,
    best_landmark_dots: Vec<(i32, f32, f32)>,
    live_trail: Vec<ShortcutTrajPoint>,
    rollouts_run: usize,
    simulated_frames: u64,
    explore_heatmap_started: bool,
    polish_remaining: Option<usize>,
    attempt_number: usize,
    avoid_corridor_cells: HashSet<(i32, i32)>,
    prev_solution_hashes: HashSet<u64>,
    started_at: Instant,
}

pub struct ShortcutFinderState {
    pub config: ShortcutFinderConfig,
    pub pick_mode: ShortcutPickMode,
    pub waypoints: Vec<(i32, i32)>,
    waypoints_room_id: Option<i32>,
    pub last_analysis: Option<RoomAnalysis>,
    pub status: ShortcutStatus,
    // Snapshot when the UI starts this search, not when the user applies a result.
    scan_revision: Option<u64>,
    pub last_partial: Option<PartialShortcutPath>,
    cached_surrogate: Option<CachedSurrogateRoom>,
    brute_room_cache: HashMap<u64, CachedBruteRoom>,
    brute_room_cache_order: VecDeque<u64>,
    #[cfg(test)]
    brute_room_cache_hits: usize,
    pub attempt_counter: usize,
    pub avoid_corridor_cells: HashSet<(i32, i32)>,
    pub prev_solution_hashes: HashSet<u64>,
    active_search: Option<ActiveShortcutSearch>,
    force_explore: bool,
    pub last_heatmap: Option<BruteHeatmapSnapshot>,
    pub last_segment_opt: Option<segment_opt::SegmentOptResult>,
    pub last_segment_opt_err: Option<String>,
}

fn touch_brute_room_cache_order(order: &mut VecDeque<u64>, cache: &mut HashMap<u64, CachedBruteRoom>, key: u64) {
    if let Some(index) = order.iter().position(|&k| k == key) {
        order.remove(index);
    }
    order.push_back(key);
    while order.len() > 4 {
        if let Some(stale) = order.pop_front() {
            cache.remove(&stale);
        }
    }
}

impl ShortcutFinderState {
    pub fn new() -> Self {
        Self {
            config: ShortcutFinderConfig::default(),
            pick_mode: ShortcutPickMode::None,
            waypoints: Vec::new(),
            waypoints_room_id: None,
            last_analysis: None,
            status: ShortcutStatus::Idle,
            scan_revision: None,
            last_partial: None,
            cached_surrogate: None,
            brute_room_cache: HashMap::new(),
            brute_room_cache_order: VecDeque::new(),
            #[cfg(test)]
            brute_room_cache_hits: 0,
            attempt_counter: 0,
            avoid_corridor_cells: HashSet::new(),
            prev_solution_hashes: HashSet::new(),
            active_search: None,
            force_explore: false,
            last_heatmap: None,
            last_segment_opt: None,
            last_segment_opt_err: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_segment_optimizer(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        record_history: &crate::game::recording::record_settings::RecordFrameHistory,
        replay: &crate::game::replay::Replay,
        current_frame: usize,
        start_frame: usize,
        end_frame: usize,
    ) {
        self.last_segment_opt = None;
        self.last_segment_opt_err = None;
        match segment_opt::optimize_recorded_segment(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
            record_history,
            replay,
            current_frame,
            start_frame,
            end_frame,
            &mut self.cached_surrogate,
        ) {
            Ok(res) => self.last_segment_opt = Some(res),
            Err(err) => self.last_segment_opt_err = Some(err),
        }
    }

    pub fn scan_budget_us(&self, low_end: bool) -> u64 {
        match (self.force_explore, low_end) {
            (false, true) => 4_000,
            (false, false) => 8_000,
            (true, true) => 12_000,
            (true, false) => 35_000,
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.active_search.is_some()
    }

    pub fn cancel_scan(&mut self) {
        if let Some(search) = self.active_search.take() {
            if let Some(planner) = &search.surrogate_planner {
                if self.cached_surrogate.as_ref().map_or(true, |c| c.room_id != search.analysis.room_id) {
                    let mut tmp_rs = RecordSettings::default_with_path(std::path::PathBuf::new());
                    if let Some(c) = &self.cached_surrogate {
                        tmp_rs.player_object_override = c.player_obj_override;
                        tmp_rs.player_mask_override = c.player_mask_override;
                        tmp_rs.revision = c.record_settings_rev;
                    }
                    self.cached_surrogate = Some(planner.export_cache(&search.analysis, &tmp_rs));
                }
            }
            self.status = ShortcutStatus::Cancelled;
        }
    }

    pub(super) fn discard_stale_scan(&mut self, live_revision: u64) {
        if self.scan_revision.is_some_and(|anchor| anchor != live_revision) {
            // Invalidate active, partial, and completed paths together. In particular an
            // active simulation must not restore its origin into a newly loaded game.
            self.clear_all();
            self.last_analysis = None;
            self.brute_room_cache.clear();
            self.brute_room_cache_order.clear();
        }
    }

    pub fn clear_all(&mut self) {
        self.scan_revision = None;
        self.active_search = None;
        self.status = ShortcutStatus::Idle;
        self.pick_mode = ShortcutPickMode::None;
        self.last_partial = None;
        self.last_heatmap = None;
        self.cached_surrogate = None;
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
        let cur_room = game.room.id;
        if self.waypoints_room_id != Some(cur_room) {
            self.waypoints.clear();
            self.waypoints_room_id = Some(cur_room);
            self.pick_mode = ShortcutPickMode::None;
            self.last_partial = None;
            if matches!(self.config.goal_mode, ShortcutGoalMode::CustomPoint(_, _) | ShortcutGoalMode::SpecificEntry { .. } | ShortcutGoalMode::WarpDestination { .. }) {
                self.config.goal_mode = ShortcutGoalMode::Auto;
            }
            if self.cached_surrogate.as_ref().map_or(false, |c| c.room_id != cur_room) {
                self.cached_surrogate = None;
            }
        }
        self.last_analysis = Some(RoomAnalysis::analyze(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn restage_with_goals(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        search: &ActiveShortcutSearch,
        updated_goals: Vec<ShortcutGoalMode>,
        stage_idx: usize,
        lang: Language,
    ) -> Option<ActiveShortcutSearch> {
        self.build_stage_search(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
            Rc::clone(&search.original_base_snapshot),
            Rc::clone(&search.base_snapshot),
            search.anchor_frame,
            search.anchor_room,
            search.room_speed,
            search.initial_mouse_pos,
            search.vks,
            updated_goals,
            stage_idx,
            search.prefix_steps.clone(),
            search.prefix_traj.clone(),
            search.prefix_saved_frames,
            search.attempt_number,
            search.rollouts_run,
            search.simulated_frames,
            search.started_at,
            lang,
        )
        .ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn maybe_inject_chute_goals(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        search: ActiveShortcutSearch,
        only_unseen: bool,
        lang: Language,
    ) -> ActiveShortcutSearch {
        let cur_goal = search.stage_goals.get(search.stage_idx);
        if !self.waypoints.is_empty()
            || !matches!(
                cur_goal,
                Some(
                    ShortcutGoalMode::Auto
                        | ShortcutGoalMode::SpecificEntry { .. }
                        | ShortcutGoalMode::WarpDestination { .. }
                        | ShortcutGoalMode::SpecificObject(_)
                )
            )
        {
            return search;
        }
        if only_unseen {
            let _ = search.base_snapshot.restore(game);
        }
        let raw_legs = search
            .bruteforcer
            .as_ref()
            .map(|b| b.breakblock_chute_plan(game))
            .unwrap_or_default();
        if raw_legs.is_empty() {
            return search;
        }
        if only_unseen {
            let seen_barriers: HashSet<i32> = search.stage_goals[..search.stage_idx]
                .iter()
                .filter_map(|g| match g {
                    ShortcutGoalMode::ShotBarrier { iid, .. } => Some(*iid),
                    _ => None,
                })
                .collect();
            let has_unseen = raw_legs.iter().any(|g| match g {
                ShortcutGoalMode::ShotBarrier { iid, .. } => !seen_barriers.contains(iid),
                _ => false,
            });
            if !has_unseen {
                return search;
            }
            #[cfg(test)]
            println!("BRUTE CHUTE BARRIER PLAN: {:?}", raw_legs);
        } else {
            #[cfg(test)]
            println!("BRUTE CHECKPOINT CORRIDOR: {:?}", raw_legs);
        }
        let mut updated_goals = search.stage_goals.clone();
        let ins = search.stage_idx;
        updated_goals.splice(ins..ins, raw_legs);
        self.restage_with_goals(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
            &search,
            updated_goals,
            ins,
            lang,
        )
        .unwrap_or(search)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_stage_search(
        &mut self,
        game: &mut Game,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        original_base_snapshot: Rc<SimSnapshot>,
        mut stage_base_snapshot: Rc<SimSnapshot>,
        anchor_frame: usize,
        anchor_room: i32,
        room_speed: u32,
        initial_mouse_pos: (i32, i32),
        vks: ShortcutVks,
        mut stage_goals: Vec<ShortcutGoalMode>,
        stage_idx: usize,
        mut prefix_steps: Vec<u16>,
        mut prefix_traj: Vec<ShortcutTrajPoint>,
        prefix_saved_frames: usize,
        attempt: usize,
        rollouts_run: usize,
        simulated_frames: u64,
        started_at: Instant,
        lang: Language,
    ) -> Result<ActiveShortcutSearch, String> {
        let _ = stage_base_snapshot.restore(game);
        let mut analysis = RoomAnalysis::analyze(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
        );
        if stage_idx == 0 {
            self.last_analysis = Some(analysis.clone());
        }
        let Some((mut px, mut py)) = analysis.player_start else {
            let _ = original_base_snapshot.restore(game);
            game.renderer.set_state(ui_renderer_state);
            return Err(tr(
                lang,
                "Player instance not found in current room.",
                "Объект игрока не найден в текущей комнате.",
            )
            .to_owned());
        };

        if pending_native_traps(game,None){
            // A previously saved replay may end mid-cascade, after the switch
            // has fired. Let the original alarms run with real neutral input,
            // retaining those frames; never skip or directly change a timer.
            let (vfs,spec,draw,sound)=(game.virtual_fs,game.speculative_sim,game.renderer.set_suppress_draws(true),game.audio.set_suppress_output(true));
            game.virtual_fs=true;game.speculative_sim=true;
            let mut held=read_held_mask_from_game(game,&vks);let mut waited=Vec::new();let mut safe=true;
            while waited.len()<160 && pending_native_traps(game,None){
                let (fr,n)=build_frame_from_mask(held,0,&vks,initial_mouse_pos);held=n;
                if !step_sim_frame(game,&fr) || game.room.id!=anchor_room || has_death_obj_only(game,&analysis.death_obj_flags){safe=false;break;}
                let Some((_,_,x,y,_,_))=inspect_player_basic(game,classifier)else{safe=false;break;};
                waited.push(ShortcutTrajPoint{room_id:anchor_room,x:x as f32,y:y as f32,is_jump:false,is_shoot:false,is_mechanic:false});
            }
            game.virtual_fs=vfs;game.speculative_sim=spec;game.renderer.set_suppress_draws(draw);game.audio.set_suppress_output(sound);
            if safe && !pending_native_traps(game,None){
                prefix_steps.resize(prefix_steps.len()+waited.len(),0);prefix_traj.extend(waited);
                stage_base_snapshot=Rc::new(SimSnapshot::capture(game,game_renderer_state.clone()));
                analysis=RoomAnalysis::analyze(game,game_renderer_state,ui_renderer_state,classifier,record_settings);
                if let Some(pos) = analysis.player_start {
                    (px, py) = pos;
                }
            }else{let _=stage_base_snapshot.restore(game);}
        }
        if let [warp] = analysis.warps_and_exits.as_slice() {
            let goal = stage_goals[stage_idx];
            let destination = warp.goal_mode(analysis.room_id);
            // A room may also have an off-screen scripted exit. For a single
            // passive warp with an explicit destination, do not accept that
            // unrelated transition or a mere overlap with the portal sprite.
            if !self.force_explore {
                stage_goals[stage_idx] = warp.bind_passive_goal(analysis.room_id, goal);
            }
            if !self.force_explore && warp.name.eq_ignore_ascii_case("o_neonWarp")
                && (goal == ShortcutGoalMode::Auto || goal == ShortcutGoalMode::SpecificObject(warp.object_index)
                    || goal == destination)
            {
                stage_goals[stage_idx] = destination;
                // Replay the switch first so the next search measures the restored player mask.
                if stage_goals.len() == 1 {
                    if let Some((_, switch)) = analysis.neon_dot_controls() {
                        let (x, y) = switch.center;
                        stage_goals.insert(0, ShortcutGoalMode::CustomPoint(x as i32, y as i32));
                    }
                }
            }
        }
        let stage_goal = stage_goals[stage_idx];
        let mut stage_cfg = self.config.clone();
        stage_cfg.goal_mode = stage_goal;

        let mut fast_root_snap = Rc::new(FastSearchSnapshot::capture(game));
        let mut initial_held = read_held_mask_from_game(game, &vks);
        let (mut guidance, mut fallback_targets) = build_guidance_field(&analysis, stage_goal);
        let mut platforms = build_platform_targets(&analysis, &guidance, &fallback_targets);
        let mut initial_heur = guidance.heuristic_px(px, py, &fallback_targets, !analysis.mechanics.is_empty());
        let mut mech_sig = compute_mechanic_sig(game, classifier, &analysis);
        let mut init_phys = inspect_player_physics(game, classifier, record_settings.player_mask_override);

        let prng_seed = (attempt as u64)
            .wrapping_mul(0x517C_C1B7_2722_0A95)
            ^ ((game.room.id as u64) << 16)
            ^ ((stage_idx as u64) << 8)
            ^ (anchor_frame as u64);

        let force_explore = self.force_explore;
        let combat_brute = if force_explore { None } else {
            combat_brute::NativeBrute::detect(game, stage_goal, Rc::clone(&fast_root_snap), initial_held, (px,py), stage_cfg.allow_shoot, &analysis)
        };
        let mut model_cache_key: Option<u64> = None;
        let mut used_cached_spikes = false;
        let mut brute_init_error = None;
        let mut bruteforcer = if force_explore || combat_brute.is_some() {
            None
        } else {
            let key = brute_model_cache_key(
                game,
                &analysis,
                record_settings,
                anchor_frame,
                initial_held,
                initial_mouse_pos,
                &stage_cfg,
                classifier,
            );
            let (cached_physics, cached_spikes) = self
                .brute_room_cache
                .get(&key)
                .map(|m| (m.physics, m.spikes.as_deref()))
                .unwrap_or((None, None));
            let hit = cached_physics.is_some() || cached_spikes.is_some();
            if hit {
                #[cfg(test)]
                {
                    self.brute_room_cache_hits += 1;
                }
                if let Some(index) = self.brute_room_cache_order.iter().position(|&k| k == key) {
                    self.brute_room_cache_order.remove(index);
                }
                self.brute_room_cache_order.push_back(key);
            }
            used_cached_spikes = cached_spikes.is_some();
            model_cache_key = Some(key);
            let mut planner = BruteforcerPlanner::try_new(
                game, &fast_root_snap, &analysis, stage_goal, classifier, record_settings,
                &vks, initial_mouse_pos, &stage_cfg, self.cached_surrogate.as_ref(),
                cached_spikes, lang,
            ).map_err(|why| brute_init_error = Some(why)).ok();
            if let (Some(b), Some(physics)) = (planner.as_mut(), cached_physics) {
                if physics != b.phys {
                    let _ = b.restart_with_physics(physics);
                }
            }
            planner
        };
        if let (Some(b),Some(ShortcutGoalMode::ShotBarrier{bbox,station,..}))=(bruteforcer.as_mut(),stage_goals.get(stage_idx+1)){
            // At a nearby layer of destructible bricks a doomed first arrival
            // cannot be repaired by any firing pattern from that snapshot.
            b.require_viable_station=((bbox[0]+bbox[2])/2-station[0]).abs()<150;
        }

        // Auto-skip temporary spawn-freeze (e.g. `stopmove` objects holding player for N frames)
        if !force_explore && bruteforcer.is_none() && combat_brute.is_none()
            && stage_idx == 0
            && analysis.moving_hazard_count == 0
            && analysis.moving_solid_count == 0
            && analysis.mechanics.is_empty()
        {
            let prev_vfs = game.virtual_fs;
            let prev_spec = game.speculative_sim;
            let prev_suppress = game.renderer.set_suppress_draws(true);
            let prev_sup_audio = game.audio.set_suppress_output(true);
            game.virtual_fs = true;
            game.speculative_sim = true;
            let _ = stage_base_snapshot.restore(game);

            let check_unlocked = |g: &mut Game, cls: &ObjectClassifier, mp: (i32, i32)| -> bool {
                let Some(p0) = inspect_player_basic(g, cls) else {
                    return false;
                };
                let s0 = FastSearchSnapshot::capture(g);
                let mut walk_ok = false;
                for test_m in [MASK_RIGHT, MASK_LEFT] {
                    s0.restore(g);
                    let (fr1, h1) = build_frame_from_mask(0, test_m, &vks, mp);
                    if step_sim_frame(g, &fr1)
                        && g.room.id == anchor_room
                        && !has_death_obj_only(g, &analysis.death_obj_flags)
                    {
                        if let Some(p1) = inspect_player_basic(g, cls) {
                            let (fr2, _) = build_frame_from_mask(h1, test_m, &vks, mp);
                            if step_sim_frame(g, &fr2)
                                && g.room.id == anchor_room
                                && !has_death_obj_only(g, &analysis.death_obj_flags)
                            {
                                if let Some(p2) = inspect_player_basic(g, cls) {
                                    if (p1.2 - p0.2).abs() >= 0.5 && (p2.2 - p1.2).abs() >= 0.5 {
                                        walk_ok = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                let mut jump_ok = false;
                if walk_ok {
                    s0.restore(g);
                    let (frj, _) = build_frame_from_mask(0, MASK_JUMP, &vks, mp);
                    if step_sim_frame(g, &frj)
                        && g.room.id == anchor_room
                        && !has_death_obj_only(g, &analysis.death_obj_flags)
                    {
                        if let Some(pj) = inspect_player_basic(g, cls) {
                            if (pj.3 - p0.3).abs() >= 1.5 || pj.5.abs() >= 1.5 {
                                jump_ok = true;
                            }
                        }
                    }
                }
                s0.restore(g);
                walk_ok && jump_ok
            };

            if !check_unlocked(game, classifier, initial_mouse_pos) {
                let mut idle_pts: Vec<(f32, f32)> = Vec::new();
                let mut unlocked = false;
                for _ in 0..90 {
                    let (idle_fr, _) = build_frame_from_mask(0, 0, &vks, initial_mouse_pos);
                    if !step_sim_frame(game, &idle_fr)
                        || game.room.id != anchor_room
                        || has_death_obj_only(game, &analysis.death_obj_flags)
                    {
                        break;
                    }
                    let Some(pi) = inspect_player_basic(game, classifier) else {
                        break;
                    };
                    idle_pts.push((pi.2 as f32, pi.3 as f32));
                    if check_unlocked(game, classifier, initial_mouse_pos) {
                        unlocked = true;
                        break;
                    }
                }
                if unlocked && !idle_pts.is_empty() {
                    let next_stage_snap = Rc::new(SimSnapshot::capture(game, game_renderer_state.clone()));
                    let next_fast_snap = Rc::new(FastSearchSnapshot::capture(game));
                    let next_analysis = RoomAnalysis::analyze(
                        game,
                        game_renderer_state,
                        ui_renderer_state,
                        classifier,
                        record_settings,
                    );
                    if let Some((npx, npy)) = next_analysis.player_start {
                        let post_held = read_held_mask_from_game(game, &vks);
                        let post_key = brute_model_cache_key(
                            game,
                            &next_analysis,
                            record_settings,
                            anchor_frame + idle_pts.len(),
                            post_held,
                            initial_mouse_pos,
                            &stage_cfg,
                            classifier,
                        );
                        model_cache_key = Some(post_key);
                        used_cached_spikes = false;
                        bruteforcer = BruteforcerPlanner::try_new(
                            game,
                            &next_fast_snap,
                            &next_analysis,
                            stage_goal,
                            classifier,
                            record_settings,
                            &vks,
                            initial_mouse_pos,
                            &stage_cfg,
                            self.cached_surrogate.as_ref(),
                            None,
                            lang,
                        ).map_err(|why| brute_init_error = Some(why)).ok();
                        stage_base_snapshot = next_stage_snap;
                        fast_root_snap = next_fast_snap;
                        analysis = next_analysis;
                        self.last_analysis = Some(analysis.clone());
                        initial_held = post_held;
                        let (ng, nf) = build_guidance_field(&analysis, stage_goal);
                        guidance = ng;
                        fallback_targets = nf;
                        platforms = build_platform_targets(&analysis, &guidance, &fallback_targets);
                        initial_heur = guidance.heuristic_px(npx, npy, &fallback_targets, !analysis.mechanics.is_empty());
                        mech_sig = compute_mechanic_sig(game, classifier, &analysis);
                        init_phys = inspect_player_physics(game, classifier, record_settings.player_mask_override);
                        if prefix_traj.is_empty() {
                            prefix_traj.push(ShortcutTrajPoint {
                                room_id: anchor_room,
                                x: px as f32,
                                y: py as f32,
                                is_jump: false,
                                is_shoot: false,
                                is_mechanic: false,
                            });
                        }
                        for (ix, iy) in idle_pts {
                            prefix_steps.push(0);
                            prefix_traj.push(ShortcutTrajPoint {
                                room_id: anchor_room,
                                x: ix,
                                y: iy,
                                is_jump: false,
                                is_shoot: false,
                                is_mechanic: false,
                            });
                        }
                        px = npx;
                        py = npy;
                    }
                }
            }
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_suppress);
            game.audio.set_suppress_output(prev_sup_audio);
        }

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
        let root_key = archive_key_for(px, py, init_grounded, init_djump.is_some_and(|d| d > 0.0), mech_sig, 0, None);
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

        let surrogate_planner = None;
        let _ = original_base_snapshot.restore(game);
        game.renderer.set_state(ui_renderer_state);
        if !force_explore && bruteforcer.is_none() && combat_brute.is_none() {
            return Err(brute_init_error.unwrap_or_else(|| tr(lang, "Bruteforcer initialization failed", "Брутфорсер не смог начать поиск").to_owned()));
        }

        let snap_bytes = fast_root_snap.approx_bytes().max(1);
        let max_archive_cells = (MAX_ARCHIVE_SNAP_BYTES / snap_bytes).clamp(64, 420);
        let keep_archive_cells = (max_archive_cells * 3 / 4).max(48);

        let initial_trail = if !prefix_traj.is_empty() {
            prefix_traj.clone()
        } else {
            Vec::new()
        };
        let initial_heur_val = bruteforcer
            .as_ref()
            .map_or(initial_heur.max(1.0), |b| b.initial_h_frames.max(1.0));
        let start_frontier_heur = bruteforcer
            .as_ref()
            .map_or(initial_heur, |b| b.initial_h_frames);
        if stage_idx == 0 {
            self.last_heatmap = None;
        }

        Ok(ActiveShortcutSearch {
            model_cache_key,
            cached_forecast: used_cached_spikes,
            cached_physics_attempts: 0,
            native_frontier_restarts: 0,
            combat_brute,
            bruteforcer,
            fast_root_snap,
            surrogate_planner,
            original_base_snapshot,
            base_snapshot: stage_base_snapshot,
            anchor_frame,
            anchor_room,
            room_speed,
            initial_mouse_pos,
            vks,
            config: stage_cfg,
            stage_goals,
            stage_idx,
            prefix_steps,
            prefix_traj,
            prefix_saved_frames,
            analysis,
            guidance,
            fallback_targets,
            platforms,
            pickup_attempts: [0; 64],
            platform_attempts: HashMap::new(),
            drop_in_attempts: HashMap::new(),
            platform_best_td: HashMap::new(),
            forward_field_cache: HashMap::new(),
            local_target_cache: HashMap::new(),
            initial_heur_px: initial_heur_val,
            nodes: vec![root],
            archive,
            max_archive_cells,
            keep_archive_cells,
            active_burst: None,
            prng: SplitMix64::new(prng_seed),
            best_candidate: None,
            best_frontier_heur: start_frontier_heur,
            best_landmark_dots: vec![(game.room.id, px as f32, py as f32)],
            live_trail: initial_trail,
            rollouts_run,
            simulated_frames,
            explore_heatmap_started: false,
            polish_remaining: None,
            attempt_number: attempt,
            avoid_corridor_cells: if stage_idx == 0 {
                self.avoid_corridor_cells.clone()
            } else {
                HashSet::new()
            },
            prev_solution_hashes: if stage_idx == 0 {
                self.prev_solution_hashes.clone()
            } else {
                HashSet::new()
            },
            started_at,
        })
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
        self.pick_mode = ShortcutPickMode::None;
        if self.waypoints_room_id != Some(game.room.id) {
            self.waypoints.clear();
            self.waypoints_room_id = Some(game.room.id);
        }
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
        self.last_partial = None;

        let attempt = self.attempt_counter.max(1);
        let base_snapshot = Rc::new(SimSnapshot::capture(game, game_renderer_state.clone()));
        let vks = ShortcutVks::resolve();
        let initial_mouse_pos = (game.input.mouse_x(), game.input.mouse_y());
        let mut stage_goals: Vec<ShortcutGoalMode> =
            self.waypoints.iter().map(|&(wx, wy)| ShortcutGoalMode::CustomPoint(wx, wy)).collect();
        if !self.force_explore && stage_goals.is_empty() && self.config.allow_shoot
            && matches!(self.config.goal_mode, ShortcutGoalMode::Auto | ShortcutGoalMode::SpecificObject(_)) {
            let mut pickup = None;
            let mut death_block = false;
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                if let Some(obj) = game.assets.objects.get_asset(inst.object_index.get()) {
                    let name = obj.name.decode(game.encoding);
                    if name.eq_ignore_ascii_case("objFireflower") {
                        pickup = Some((inst.x.get().round().to_i32()+17, inst.y.get().round().to_i32()-6));
                    }
                    death_block |= name.eq_ignore_ascii_case("objDeathblock");
                }
            }
            if let Some((x,y)) = pickup.filter(|_| death_block) {
                stage_goals.push(ShortcutGoalMode::CustomPoint(x,y));
            }
        }
        // A typed switch channel is a gameplay prerequisite, not a room
        // change. Subgoals are verified from the game's real trigger array.
        // Leave user-supplied waypoints and other search modes untouched.
        if !self.force_explore && stage_goals.is_empty() &&
            matches!(self.config.goal_mode,ShortcutGoalMode::Auto|ShortcutGoalMode::WarpDestination{..}|ShortcutGoalMode::SpecificEntry{..}|ShortcutGoalMode::SpecificObject(_)) {
            let mut switches=native_switch_stages(game);
            // Separate screens can have their own doors and independent
            // switches. Do not send the player through a sealed wall to
            // activate the switch on the far side of the selected door.
            if let ShortcutGoalMode::SpecificEntry{object_index,bbox,..}=self.config.goal_mode {
                if let Some(view)=game.room.views.iter().find(|v|v.visible && v.source_w>0 && v.source_h>0) {
                    let cell=|x:i32,y:i32|(x.div_euclid(view.source_w),y.div_euclid(view.source_h));
                    let goal=cell((bbox[0]+bbox[2])/2,(bbox[1]+bbox[3])/2);
                    let mut doors=game.room.instance_list.iter_by_identity(object_index);
                    while let Some(h)=doors.next(&game.room.instance_list){
                        let d=game.room.instance_list.get(h);
                        let other=cell(d.x.get().to_i32(),d.y.get().to_i32()-1);
                        if other!=goal {
                            switches.retain(|s| !matches!(s,ShortcutGoalMode::SwitchContact{bbox:b,..}
                                if cell((b[0]+b[2])/2,(b[1]+b[3])/2)==other));
                        }
                    }
                }
            }
            stage_goals.extend(switches);
        }
        stage_goals.push(self.config.goal_mode);

        match self.build_stage_search(
            game,
            game_renderer_state,
            ui_renderer_state,
            classifier,
            record_settings,
            Rc::clone(&base_snapshot),
            base_snapshot,
            config.current_frame,
            game.room.id,
            game.room.speed.max(1),
            initial_mouse_pos,
            vks,
            stage_goals,
            0,
            Vec::new(),
            Vec::new(),
            0,
            attempt,
            0,
            0,
            Instant::now(),
            lang,
        ) {
            Ok(mut search) => {
                if self.waypoints.is_empty()
                    && matches!(
                        self.config.goal_mode,
                        ShortcutGoalMode::Auto
                            | ShortcutGoalMode::SpecificEntry { .. }
                            | ShortcutGoalMode::WarpDestination { .. }
                            | ShortcutGoalMode::SpecificObject(_)
                    )
                {
                    let mut legs = search
                        .bruteforcer
                        .as_ref()
                        .map(|b| {
                            let mut p = b.checkpoint_corridor(game);
                            p.extend(b.high_switch_approach(game));
                            p
                        })
                        .unwrap_or_default();
                    if !legs.is_empty() {
                        #[cfg(test)]
                        println!("BRUTE CHECKPOINT CORRIDOR: {:?}", legs);
                        // Retain every mandatory switch and the original goal after these landmarks.
                        legs.extend_from_slice(&search.stage_goals);
                        if let Some(staged) = self.restage_with_goals(
                            game,
                            game_renderer_state,
                            ui_renderer_state,
                            classifier,
                            record_settings,
                            &search,
                            legs,
                            0,
                            lang,
                        ) {
                            search = staged;
                        }
                    } else {
                        search = self.maybe_inject_chute_goals(
                            game,
                            game_renderer_state,
                            ui_renderer_state,
                            classifier,
                            record_settings,
                            search,
                            false,
                            lang,
                        );
                    }
                }
                self.active_search = Some(search);
                self.status = ShortcutStatus::Scanning;
            },
            Err(reason) => {
                self.active_search = None;
                self.status = ShortcutStatus::NotFound {
                    reason,
                    explored_nodes: 0,
                    attempt_number: attempt,
                    best_trail: Vec::new(),
                };
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply_best_partial(
        &mut self,
        game: &mut Game,
        ui_renderer_state: &RendererState,
        config: &ProjectConfig,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        lang: Language,
    ) -> Option<ShortcutUiAction> {
        if let Some(search) = self.active_search.as_mut() {
            if let Some(brute) = &search.bruteforcer {
                if let Some((stage_steps, stage_trail, heur)) =
                    brute.extract_best_partial(search.anchor_room, &search.prefix_traj)
                {
                    let mut full_steps = search.prefix_steps.clone();
                    full_steps.extend_from_slice(&stage_steps);
                    let mut full_trail = search.prefix_traj.clone();
                    full_trail.extend(stage_trail);
                    self.last_partial = Some(PartialShortcutPath {
                        anchor_frame: search.anchor_frame,
                        anchor_room: search.anchor_room,
                        steps: full_steps,
                        trajectory: full_trail,
                        label: format!("{} (~{:.0}f)", tr(lang, "Progress", "Участок"), heur),
                        heur_px: heur,
                    });
                }
            } else if let Some(planner) = search.surrogate_planner.as_mut() {
                if matches!(planner.phase, SurrogatePhase::BuildGraph { .. })
                    && (!planner.root_grounded || planner.best_reached_plat != planner.start_plat)
                {
                    let prev_vfs = game.virtual_fs;
                    let prev_spec = game.speculative_sim;
                    let prev_suppress = game.renderer.set_suppress_draws(true);
                    let prev_sup_audio = game.audio.set_suppress_output(true);
                    game.virtual_fs = true;
                    game.speculative_sim = true;
                    let target_pi = planner.best_reached_plat;
                    let res = planner.stitch_best_effort_to_platform(
                        game,
                        classifier,
                        record_settings,
                        &search.analysis,
                        &search.vks,
                        search.initial_mouse_pos,
                        search.anchor_room,
                        target_pi,
                        400,
                    );
                    let _ = search.original_base_snapshot.restore(game);
                    game.virtual_fs = prev_vfs;
                    game.speculative_sim = prev_spec;
                    game.renderer.set_suppress_draws(prev_suppress);
                    game.audio.set_suppress_output(prev_sup_audio);
                    game.renderer.set_state(ui_renderer_state);

                    if let Some((stage_steps, stage_trail, heur)) = res {
                        let mut full_steps = search.prefix_steps.clone();
                        full_steps.extend_from_slice(&stage_steps);
                        let mut full_trail = search.prefix_traj.clone();
                        full_trail.extend(stage_trail);
                        self.last_partial = Some(PartialShortcutPath {
                            anchor_frame: search.anchor_frame,
                            anchor_room: search.anchor_room,
                            steps: full_steps,
                            trajectory: full_trail,
                            label: format!("{} (~{:.0}px)", tr(lang, "Progress", "Участок"), heur),
                            heur_px: heur,
                        });
                    }
                }
            }
            if let Some(search_ro) = &self.active_search {
                if let Some(planner) = &search_ro.surrogate_planner {
                    self.cached_surrogate = Some(planner.export_cache(&search_ro.analysis, record_settings));
                }
            }
        }

        let mut partial = self.last_partial.as_ref()?.clone();
        if config.current_frame != partial.anchor_frame || game.room.id != partial.anchor_room || partial.steps.is_empty() {
            return None;
        }
        {
            let analysis=self.last_analysis.as_ref()?;
            let vks=ShortcutVks::resolve();
            let mouse=(game.input.mouse_x(),game.input.mouse_y());
            let flags=(game.virtual_fs,game.speculative_sim,game.renderer.set_suppress_draws(true),game.audio.set_suppress_output(true));
            game.virtual_fs=true;game.speculative_sim=true;
            verify_native_partial(game,analysis,classifier,record_settings,&vks,mouse,&mut partial);
            game.virtual_fs=flags.0;game.speculative_sim=flags.1;game.renderer.set_suppress_draws(flags.2);
            game.audio.set_suppress_output(flags.3);game.renderer.set_state(ui_renderer_state);
            self.last_partial=Some(partial.clone());
        }
        if partial.steps.is_empty(){return None;}
        if self.active_search.is_some() {
            self.cancel_scan();
        }
        Some(ShortcutUiAction::UsePath {
            steps: partial.steps,
            start_room: partial.anchor_room,
            scan_revision: self.scan_revision?,
        })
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
        let show_heatmap = self.config.show_heatmap;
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
        let mut new_partial: Option<PartialShortcutPath> = None;

        loop {
            if slice_start.elapsed().as_micros() >= u128::from(budget_us) {
                break;
            }
            if let Some(combat) = search.combat_brute.as_mut() {
                match combat.step(game, &search.analysis, classifier, &search.vks, search.initial_mouse_pos,
                    &mut search.simulated_frames, &mut search.rollouts_run) {
                    combat_brute::CombatResult::Searching => continue,
                    combat_brute::CombatResult::Exhausted => { finished=true; break; },
                    combat_brute::CombatResult::Cleared(inputs,to) => {
                        let goal_label = combat.goal_label(search.anchor_room, to);
                        let notation_vertical = combat.notation().to_owned();
                        search.best_candidate = Some(CompleteCandidate {
                            node_idx: 0, total_frames: inputs.len(), min_hazard_px: None,
                            goal_label, reach_room: to,
                            path_hash: hash_steps(&inputs), extra_frames: inputs,
                            notation_vertical, notation_horizontal: String::new(),
                        });
                        finished=true;break;
                    }
                }
            }
            if let Some(brute) = search.bruteforcer.as_mut() {
                let mut brute_partial: Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)> = None;
                let bres = brute.tick(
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
                    &mut search.live_trail,
                    &mut search.rollouts_run,
                    &mut search.simulated_frames,
                    slice_start,
                    budget_us,
                    &search.prefix_traj,
                    &mut brute_partial,
                    show_heatmap,
                );
                // Candidate validation can now yield mid-replay. Keep the editor at the anchor.
                if matches!(bres, BruteforcerTickResult::Continue | BruteforcerTickResult::Recalibrated) {
                    search.fast_root_snap.restore(game);
                }
                if show_heatmap {
                    self.last_heatmap = brute.snapshot_heatmap(search.anchor_room);
                }
                if let Some((stage_steps, stage_trail, heur)) = brute_partial {
                    let mut full_steps = search.prefix_steps.clone();
                    full_steps.extend_from_slice(&stage_steps);
                    new_partial = Some(PartialShortcutPath {
                        anchor_frame: search.anchor_frame,
                        anchor_room: search.anchor_room,
                        steps: full_steps,
                        trajectory: stage_trail,
                        label: format!("{} (~{:.0}f)", tr(lang, "Progress", "Участок"), heur),
                        heur_px: heur,
                    });
                }
                if let Some(cache_key) = search.model_cache_key {
                    let store_physics = brute.calibrated && brute.calibration_attempts > search.cached_physics_attempts;
                    let store_spikes = !search.cached_forecast && brute.forecast_complete() && !brute.spikes.is_empty();
                    if store_physics || store_spikes {
                        let phys = brute.phys;
                        let attempts = brute.calibration_attempts;
                        let spikes_clone = store_spikes.then(|| brute.spikes.clone());
                        touch_brute_room_cache_order(&mut self.brute_room_cache_order, &mut self.brute_room_cache, cache_key);
                        let entry = self.brute_room_cache.entry(cache_key).or_default();
                        if store_physics {
                            entry.physics = Some(phys);
                            search.cached_physics_attempts = attempts;
                        }
                        if let Some(spikes) = spikes_clone {
                            entry.spikes = Some(spikes);
                            search.cached_forecast = true;
                        }
                    }
                }
                match bres {
                    BruteforcerTickResult::Recalibrated => {
                        search.initial_heur_px = brute.initial_h_frames;
                        new_partial = None;
                        self.last_partial = None;
                        continue;
                    },
                    BruteforcerTickResult::Continue => continue,
                    BruteforcerTickResult::Solved => {
                        finished = true;
                        break;
                    },
                    BruteforcerTickResult::NeedsRealPhysics | BruteforcerTickResult::Exhausted => {
                        finished = true;
                        break;
                    },
                }
            }
            if let Some(planner) = search.surrogate_planner.as_mut() {
                let mut stitched_partial: Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)> = None;
                let tick_res = planner.tick(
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
                    &search.prefix_traj,
                    &mut stitched_partial,
                    lang,
                );
                if let Some((stage_steps, stage_trail, heur)) = stitched_partial {
                    let mut full_steps = search.prefix_steps.clone();
                    full_steps.extend_from_slice(&stage_steps);
                    new_partial = Some(PartialShortcutPath {
                        anchor_frame: search.anchor_frame,
                        anchor_room: search.anchor_room,
                        steps: full_steps,
                        trajectory: stage_trail,
                        label: format!("{} (~{:.0}px)", tr(lang, "Progress", "Участок"), heur),
                        heur_px: heur,
                    });
                }
                match tick_res {
                    SurrogateTickResult::Continue => continue,
                    SurrogateTickResult::Solved => {
                        finished = true;
                        break;
                    },
                    SurrogateTickResult::Exhausted => {
                        self.cached_surrogate = Some(planner.export_cache(&search.analysis, record_settings));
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
                                let akey = archive_key_for(n.x, n.y, false, n_dj, n.mech_sig, tb,
                                    (!search.analysis.static_refreshers.is_empty()).then_some(n.vspeed));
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
                                    let relay_snap_opt = n
                                        .snap
                                        .clone()
                                        .or_else(|| {
                                            if Some(bidx) == prev.best_td_node_idx {
                                                prev.best_td_snap.clone()
                                            } else if Some(bidx) == prev.best_dj_td_node_idx {
                                                prev.best_dj_td_snap.clone()
                                            } else {
                                                None
                                            }
                                        })
                                        .or_else(|| {
                                            reconstruct_burst_snap(
                                                &prev.local_nodes,
                                                bidx,
                                                game,
                                                &search.vks,
                                                search.initial_mouse_pos,
                                                &mut search.simulated_frames,
                                            )
                                        });
                                    if let Some(relay_snap) = relay_snap_opt {
                                        let taken = reconstruct_local_steps(&prev.local_nodes, bidx, None);
                                        insert_archive_discovery(
                                            search,
                                            prev.source_key,
                                            prev.cell_node_idx,
                                            akey,
                                            relay_snap,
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
                    if let Some(rem) = search.polish_remaining.as_mut() {
                        *rem = rem.saturating_sub(1);
                    }
                    if let Some(cd) = burst.target_reached_countdown.as_mut() {
                        *cd = cd.saturating_sub(1);
                    }
                    let cached_snap = if item.node_idx == 0 {
                        burst.local_nodes[0].snap.clone()
                    } else {
                        burst.local_nodes[item.node_idx].snap.take()
                    };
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
                        cached_snap,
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
                parent_cached_snap,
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
            let parent_snap = match parent_cached_snap {
                Some(s) => s,
                None => {
                    let burst_ref = search.active_burst.as_ref().unwrap();
                    match reconstruct_burst_snap(
                        &burst_ref.local_nodes,
                        parent_idx,
                        game,
                        &search.vks,
                        search.initial_mouse_pos,
                        &mut search.simulated_frames,
                    ) {
                        Some(s) => s,
                        None => continue,
                    }
                },
            };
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
                let on_solid_corner = !parent_grounded
                    && parent_bbox.is_some_and(|[pl, _pt, pr, pb]| {
                        search.analysis.static_solids.iter().any(|&[sl, st, sr, _sb]| {
                            pb + 1 == st && pl <= sr && pr >= sl
                        })
                    });
                let on_jump_surface = on_platform || on_solid_corner;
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
                    on_jump_surface,
                )
            };

            let in_wait_phase =
                matches!(strategy, BeamStrategy::WaitThenGuidance { wait_frames } if child_depth <= wait_frames);

            for &mask in &actions {
                parent_snap.restore(game);
                let (frame, next_held) =
                    build_frame_from_mask(parent_held, mask, &search.vks, search.initial_mouse_pos);
                let sim_ok = step_goal_frame(game, &frame, classifier, record_settings, &search.analysis, search.config.goal_mode, lang);
                search.simulated_frames += 1;
                if !sim_ok {
                    continue;
                }

                // 1. Safe room transition check
                if game.room.id != search.anchor_room {
                    if has_death_obj_only(game, &search.analysis.death_obj_flags)
                    {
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

                // Count simulated, surviving visits before deduplication. Repeated
                // samples show where the fallback keeps trying similar routes.
                if show_heatmap {
                    let (w, h) = (search.analysis.room_w, search.analysis.room_h);
                    if !search.explore_heatmap_started {
                        self.last_heatmap = BruteHeatmapSnapshot::for_explore(search.anchor_room, w, h);
                        search.explore_heatmap_started = true;
                    }
                    if let Some(hm) = self.last_heatmap.as_mut() {
                        hm.record_visit(sinfo.x, sinfo.y, w, h);
                    }
                }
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
                    let needs_up = goal_has_up_activated_entry(&search.analysis, search.config.goal_mode, sinfo.bbox);
                    let activation = if needs_up {
                        let (inputs, simulated) = try_activate_up_entry(
                            game, &search.analysis, search.config.goal_mode, &search.vks, search.initial_mouse_pos, next_held,
                        );
                        search.simulated_frames += simulated;
                        inputs
                    } else {
                        Some(Vec::new())
                    };
                    if let Some(activation) = activation {
                        let mut extra = reconstruct_local_steps(
                            &search.active_burst.as_ref().unwrap().local_nodes, parent_idx, Some(mask),
                        );
                        let final_label = if game.room.id != search.anchor_room {
                            format!("{} ({} -> {})", goal_hit, search.anchor_room, game.room.id)
                        } else {
                            goal_hit
                        };
                        let total_f = next_g + activation.len();
                        extra.extend(activation);
                        record_complete_candidate(search, cell_node_idx, extra, total_f, None, final_label, game.room.id);
                        continue;
                    }
                }

                // 4. Local GBFS visited filter + Go-Explore Archive harvest (single-pass zero wasted captures)
                let mut cur_grounded = check_grounded_fast(
                    game,
                    classifier,
                    &search.analysis,
                    sinfo.bbox,
                    sinfo.vspeed,
                );
                if !cur_grounded && !search.analysis.static_refreshers.is_empty() && (0.0..=1.2).contains(&sinfo.vspeed) {
                    cur_grounded = sinfo.bbox.is_some_and(|[l, _, r, b]| search.analysis.standable_ledges.iter()
                        .any(|ledge| b + 1 == ledge.y && r >= ledge.x0 && l <= ledge.x1));
                }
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
                    phase: local_phase(has_moving, next_g),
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
                let akey = archive_key_for(sinfo.x, sinfo.y, cur_grounded, djump_avail, cur_mech_sig, time_bucket,
                    (!search.analysis.static_refreshers.is_empty()).then_some(sinfo.vspeed));
                let existing_archive = search
                    .archive
                    .get(&akey)
                    .map(|ex| (ex.g_frames, ex.grounded, ex.heur_px, ex.times_selected, ex.end_vspeed));
                let is_brand_new_cell = existing_archive.is_none();
                let is_faster_or_cleaner = existing_archive.is_some_and(|(eg, eground, eheur, esel, evspeed)| {
                    if cur_grounded {
                        !eground || next_g < eg
                    } else if !eground {
                        if !search.analysis.static_refreshers.is_empty() && djump_avail && sinfo.vspeed + 0.6 < evspeed {
                            true
                        } else if djump_avail && esel == 0 && sinfo.vspeed > evspeed + 1.0 && new_heur >= eheur - 4.0 {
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
                // Keep real, in-air jump restores even between archive milestones.
                let restored_jump = !cur_grounded && djump_avail && parent_djump.is_some_and(|d| d <= 0.0);
                let archive_worthy = (cur_grounded
                    || restored_jump
                    || (matches!(strategy, BeamStrategy::Pickup { .. }) && sinfo.vspeed < -2.0 && child_depth % 8 == 0)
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

                    let climb_res = useful_climb_reserve(
                        strategy,
                        source_y as f32,
                        sinfo.y as f32,
                        sinfo.vspeed as f32,
                        cur_grounded,
                        djump_avail,
                    );
                    // Prefer a verified refresh and smooth motion at similar route costs.
                    let horizontal = MASK_LEFT | MASK_RIGHT;
                    let turn = parent_held & horizontal != 0 && mask & horizontal != 0
                        && parent_held & horizontal != mask & horizontal;
                    let score = score + if restored_jump { 14.0 } else { 0.0 }
                        - if turn { 1.5 } else { 0.0 };
                    let main_prio = (score * 100.0) as i64;
                    let djump_prio = if cur_grounded || djump_avail {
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
                        Some((djump_score * 100.0) as i64)
                    } else {
                        None
                    };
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
                    let esc_prio = (esc_score * 100.0) as i64;
                    let best_prio = main_prio.max(esc_prio).max(djump_prio.unwrap_or(i64::MIN));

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
                    if !cur_grounded {
                        if let Some(ld) = smooth_ld {
                            if ld < burst.best_td_val {
                                burst.best_td_val = ld;
                                burst.best_td_node_idx = Some(burst.local_nodes.len());
                                burst.best_td_snap = Some(Rc::clone(&snap));
                            }
                            if djump_avail && ld < burst.best_dj_td_val {
                                burst.best_dj_td_val = ld;
                                burst.best_dj_td_node_idx = Some(burst.local_nodes.len());
                                burst.best_dj_td_snap = Some(Rc::clone(&snap));
                            }
                        }
                    }
                    if burst.snap_holders.len() >= burst.max_live_snaps {
                        evict_worst_burst_snaps(burst);
                    }
                    let node_idx = burst.local_nodes.len();
                    burst.local_nodes.push(LocalGbfsNode {
                        parent: Some(parent_idx),
                        mask,
                        snap: Some(snap),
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
                        best_prio,
                    });
                    burst.snap_holders.push(node_idx);
                    burst.expanded.push(false);
                    burst.open.push(LocalQueueItem {
                        priority: main_prio,
                        node_idx,
                    });
                    if let Some(dp) = djump_prio {
                        burst.open_fresh.push(LocalQueueItem {
                            priority: dp,
                            node_idx,
                        });
                    }
                    burst.open_escape.push(LocalQueueItem {
                        priority: esc_prio,
                        node_idx,
                    });
                }
            }
        }

        if !finished {
            let prev_best = search.best_frontier_heur;
            let cur_archive_partial = if search.surrogate_planner.is_none() && !search.live_trail.is_empty() {
                search
                    .archive
                    .values()
                    .filter(|c| c.grounded && c.node_idx > 0)
                    .min_by(|a, b| a.heur_px.total_cmp(&b.heur_px))
                    .filter(|c| {
                        self.last_partial
                            .as_ref()
                            .map_or(true, |p| c.heur_px + 0.5 < p.heur_px && p.anchor_frame == search.anchor_frame)
                    })
                    .map(|c| {
                        let mut full_steps = search.prefix_steps.clone();
                        full_steps.extend_from_slice(&reconstruct_steps(&search.nodes, c.node_idx, &[]));
                        PartialShortcutPath {
                            anchor_frame: search.anchor_frame,
                            anchor_room: search.anchor_room,
                            steps: full_steps,
                            trajectory: search.live_trail.clone(),
                            label: format!("{} (~{:.0}px)", tr(lang, "Progress", "Участок"), c.heur_px),
                            heur_px: c.heur_px,
                        }
                    })
            } else {
                None
            };
            let _ = prev_best;
            let _ = search.original_base_snapshot.restore(game);
            if let Some(p) = new_partial.or(cur_archive_partial) {
                if self
                    .last_partial
                    .as_ref()
                    .map_or(true, |old| p.heur_px <= old.heur_px || old.anchor_frame != p.anchor_frame)
                {
                    self.last_partial = Some(p);
                }
            }
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_suppress);
            game.audio.set_suppress_output(prev_sup_audio);
            game.renderer.set_state(ui_renderer_state);
            return;
        }

        if let Some(p) = new_partial {
            self.last_partial = Some(p);
        }

        let search = self.active_search.take().unwrap();
        if let Some(planner) = &search.surrogate_planner {
            self.cached_surrogate = Some(planner.export_cache(&search.analysis, record_settings));
        }

        if let Some(cand) = search.best_candidate {
            let from_bruteforcer = !cand.notation_vertical.is_empty();
            let raw_stage_steps = reconstruct_steps(&search.nodes, cand.node_idx, &cand.extra_frames);
            let before_polish_len = raw_stage_steps.len();
            let pinned_entry = matches!(search.config.goal_mode, ShortcutGoalMode::SpecificEntry { .. } | ShortcutGoalMode::WarpDestination { .. });
            let mut stage_steps = if !pinned_entry && !from_bruteforcer && search.surrogate_planner.is_none() && raw_stage_steps.len() >= 3 {
                smooth_steps_real_engine(
                    game,
                    &search.base_snapshot,
                    &search.vks,
                    search.initial_mouse_pos,
                    &raw_stage_steps,
                    search.anchor_room,
                    search.config.goal_mode,
                    &search.analysis,
                    classifier,
                    record_settings,
                    lang,
                )
            } else {
                raw_stage_steps
            };
            if !pinned_entry && !from_bruteforcer && search.config.enable_tas_polish && stage_steps.len() >= 3 {
                stage_steps = shave_frames_real_engine(
                    game,
                    &search.base_snapshot,
                    &search.vks,
                    search.initial_mouse_pos,
                    &stage_steps,
                    search.anchor_room,
                    search.config.goal_mode,
                    &search.analysis,
                    classifier,
                    record_settings,
                    150,
                    lang,
                );
            }
            let total_saved_frames = search.prefix_saved_frames + before_polish_len.saturating_sub(stage_steps.len());

            // Advance to next waypoint stage if more stages remain
            if search.stage_idx + 1 < search.stage_goals.len() {
                let stage_sol_opt = verify_and_trace_solution(
                    game,
                    &search.base_snapshot,
                    &search.vks,
                    search.initial_mouse_pos,
                    &stage_steps,
                    search.anchor_frame,
                    search.anchor_room,
                    search.room_speed,
                    &cand.goal_label,
                    cand.reach_room,
                    0,
                    total_saved_frames,
                    search.attempt_number,
                    &search.analysis,
                    classifier,
                    record_settings,
                    game_renderer_state,
                );
                let next_snap = Rc::new(SimSnapshot::capture(game, game_renderer_state.clone()));
                let mut replan_failure=None;
                if let Some(stage_sol) = stage_sol_opt {
                    let mut next_prefix_steps = search.prefix_steps;
                    next_prefix_steps.extend_from_slice(&stage_steps);
                    let mut next_prefix_traj = search.prefix_traj;
                    let skip_dup = usize::from(!next_prefix_traj.is_empty() && !stage_sol.trajectory.is_empty());
                    next_prefix_traj.extend(stage_sol.trajectory.into_iter().skip(skip_dup));

                    self.last_partial = Some(PartialShortcutPath {
                        anchor_frame: search.anchor_frame,
                        anchor_room: search.anchor_room,
                        steps: next_prefix_steps.clone(),
                        trajectory: next_prefix_traj.clone(),
                        label: format!("WP {} ({})", search.stage_idx + 1, stage_sol.goal_label),
                        heur_px: 0.0,
                    });

                    #[cfg(test)]
                    println!("BRUTE STAGE DONE {:?}: inputs={} next={:?}",search.stage_goals[search.stage_idx],stage_steps.len(),search.stage_goals.get(search.stage_idx+1));
                    let next_result = self.build_stage_search(
                        game,
                        game_renderer_state,
                        ui_renderer_state,
                        classifier,
                        record_settings,
                        Rc::clone(&search.original_base_snapshot),
                        next_snap,
                        search.anchor_frame,
                        search.anchor_room,
                        search.room_speed,
                        search.initial_mouse_pos,
                        search.vks,
                        search.stage_goals,
                        search.stage_idx + 1,
                        next_prefix_steps,
                        next_prefix_traj,
                        total_saved_frames,
                        search.attempt_number,
                        search.rollouts_run,
                        search.simulated_frames,
                        search.started_at,
                        lang,
                    );
                    #[cfg(test)]
                    if let Err(why)=&next_result {println!("BRUTE STAGE REPLAN FAILED {why}");}
                    replan_failure=next_result.as_ref().err().cloned();
                    if let Ok(mut next_search) = next_result {
                        next_search = self.maybe_inject_chute_goals(
                            game,
                            game_renderer_state,
                            ui_renderer_state,
                            classifier,
                            record_settings,
                            next_search,
                            true,
                            lang,
                        );
                        // Chute detection sampled the next stage. The editor must always
                        // resume at the TAS anchor, including when no barrier was found.
                        let _ = next_search.original_base_snapshot.restore(game);
                        self.active_search = Some(next_search);
                        game.virtual_fs = prev_vfs;
                        game.speculative_sim = prev_spec;
                        game.renderer.set_suppress_draws(prev_suppress);
                        game.audio.set_suppress_output(prev_sup_audio);
                        game.renderer.set_state(ui_renderer_state);
                        return;
                    }
                }
                // Stage replay failed unexpectedly
                let _ = search.original_base_snapshot.restore(game);
                game.virtual_fs = prev_vfs;
                game.speculative_sim = prev_spec;
                game.renderer.set_suppress_draws(prev_suppress);
                game.audio.set_suppress_output(prev_sup_audio);
                game.renderer.set_state(ui_renderer_state);
                self.status = ShortcutStatus::NotFound {
                    reason: match replan_failure {
                        Some(why)=>format!("{} {why}",tr(lang,"Previous stage verified; next search could not start:","Предыдущий этап подтверждён. Следующий поиск не начался:")),
                        None=>tr(
                        lang,
                        "Waypoint stage failed determinism check; try Re-scan.",
                        "Этап waypoint не прошёл проверку детерминизма; нажмите Пересканировать.",
                    )
                    .to_owned()
                    },
                    explored_nodes: search.rollouts_run,
                    attempt_number: search.attempt_number,
                    best_trail: search.live_trail,
                };
                return;
            }

            let mut full_steps = search.prefix_steps;
            full_steps.extend_from_slice(&stage_steps);
            let path_hash = hash_steps(&full_steps);
            // A staged route starts at the original player position, not at the last switch.
            let verified = verify_and_trace_solution(
                game,
                &search.original_base_snapshot,
                &search.vks,
                search.initial_mouse_pos,
                &full_steps,
                search.anchor_frame,
                search.anchor_room,
                search.room_speed,
                &cand.goal_label,
                cand.reach_room,
                path_hash,
                total_saved_frames,
                search.attempt_number,
                self.last_analysis.as_ref().unwrap_or(&search.analysis),
                classifier,
                record_settings,
                game_renderer_state,
            );
            let _ = search.original_base_snapshot.restore(game);
            let final_status = match verified {
                Some(mut sol) => {
                    (sol.notation_vertical, sol.notation_horizontal) = if search.stage_idx > 0 && search.bruteforcer.is_some() {
                        bruteforcer::format_route_inputs(&full_steps, read_held_mask_from_game(game, &search.vks))
                    } else {
                        (cand.notation_vertical, cand.notation_horizontal)
                    };
                    ShortcutStatus::Found(sol)
                },
                None => ShortcutStatus::NotFound {
                    reason: if let Some(brute) = &search.bruteforcer {
                        format!("{} {}", tr(lang,
                            "Candidate path failed verification.",
                            "Найденный путь не прошёл проверку."), brute.failure_diagnostic(lang))
                    } else {
                        tr(lang,
                            "Candidate path failed verification; try Re-scan.",
                            "Найденный путь не прошёл проверку детерминизма; нажмите Пересканировать.").to_owned()
                    },
                    explored_nodes: search.rollouts_run,
                    attempt_number: search.attempt_number,
                    best_trail: search.live_trail,
                },
            };
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_suppress);
            game.audio.set_suppress_output(prev_sup_audio);
            game.renderer.set_state(ui_renderer_state);
            self.status = final_status;
            return;
        } else {
            // Long, branching paths may exhaust the frontier even though part
            // of the route was found. Replay that part in the real engine and
            // restart the SAME goal at its actual endpoint, retaining every input.
            // Never promote reaching a partial coordinate to winning a level.
            if let Some(brute)=&search.bruteforcer {
                let mutable=brute.has_breakables();
                if search.native_frontier_restarts<if mutable{10}else{4} {
                    let mut choices=Vec::new();
                    if let Some((score,steps))=&brute.break_prefix{choices.push((steps.clone(),f32::from(*score)));}
                    if let Some((masks,_,h))=brute.extract_best_partial(search.anchor_room,&[]){choices.push((masks,h));}
                    for (masks,h) in choices {
                        if masks.len()>=64 && (mutable || brute.initial_h_frames-h>=24.) {
                            let mut ends=Vec::new();
                            if mutable{
                                // In a destructible room the trace can approach the goal
                                // then physically drift away or die while the model keeps
                                // walking. Rank the actual living prefix, not its last row.
                                let _=search.base_snapshot.restore(game);
                                let mut live=PartialShortcutPath{anchor_frame:search.anchor_frame,anchor_room:search.anchor_room,
                                    steps:masks.clone(),trajectory:Vec::new(),label:String::new(),heur_px:h};
                                verify_native_partial(game,&search.analysis,classifier,record_settings,&search.vks,search.initial_mouse_pos,&mut live);
                                let mut ranked=Vec::new();
                                for (i,p) in live.trajectory.iter().enumerate(){
                                    if i<47 || (i%4!=3 && i+1!=live.trajectory.len()){continue;}
                                    if let Some((old,dist))=brute.actual_frontier_scores(f64::from(p.x),f64::from(p.y)){
                                        if dist!=u16::MAX && old.saturating_sub(dist)>=24{
                                            ranked.push((dist,i+1,p.x as i32,p.y as i32));
                                        }
                                    }
                                }
                                ranked.sort_unstable();
                                let mut sites:Vec<(i32,i32)>=Vec::new();
                                for (_,n,x,y) in ranked {
                                    if sites.iter().any(|&(sx,sy)|(sx-x).abs()+(sy-y).abs()<10){continue;}
                                    sites.push((x,y));ends.push(n);
                                    if ends.len()>=10{break;}
                                }
                            }else{
                                ends.extend([0,12,24,48,96].into_iter().filter_map(|t|masks.len().checked_sub(t)).filter(|n|*n>24));
                            }
                            for end in ends{
                                let steps=&masks[..end];
                                let Some(stage)=verify_and_trace_solution(game,&search.base_snapshot,&search.vks,
                                    search.initial_mouse_pos,steps,search.anchor_frame,search.anchor_room,search.room_speed,
                                    "Native frontier",search.anchor_room,0,search.prefix_saved_frames,search.attempt_number,
                                    &search.analysis,classifier,record_settings,game_renderer_state) else {continue;};
                                let Some(last)=stage.trajectory.last() else {continue;};
                                if !search.analysis.player_start.is_some_and(|(x,y)|(x-f64::from(last.x)).hypot(y-f64::from(last.y))>=32.) {continue;}
                                if let Some((old,real))=brute.actual_frontier_scores(f64::from(last.x),f64::from(last.y)){
                                    if real==u16::MAX || old.saturating_sub(real)<24 {continue;}
                                    #[cfg(test)] println!("BRUTE CONFIRMED FRONTIER: root_h={} native_h={} predicted_h={}",old,real,h);
                                }
                                if !mutable && !inspect_player_physics(game, classifier, record_settings.player_mask_override)
                                    .is_some_and(|p| p.vspeed.abs() < 0.05 || p.djump.unwrap_or(0.0) > 0.5)
                                {
                                    continue;
                                }
                                if !frontier_has_continuation(game,&search.analysis,&search.vks,search.initial_mouse_pos) {continue;}
                                let snap=Rc::new(SimSnapshot::capture(game,game_renderer_state.clone()));
                                let mut inputs=search.prefix_steps.clone(); inputs.extend_from_slice(steps);
                                let mut trail=search.prefix_traj.clone();
                                let skip=usize::from(!trail.is_empty());
                                trail.extend(stage.trajectory.into_iter().skip(skip));
                                let res=self.build_stage_search(game,game_renderer_state,ui_renderer_state,classifier,record_settings,
                                    Rc::clone(&search.original_base_snapshot),snap,search.anchor_frame,search.anchor_room,
                                    search.room_speed,search.initial_mouse_pos,search.vks,search.stage_goals.clone(),search.stage_idx,
                                    inputs,trail,search.prefix_saved_frames,search.attempt_number,search.rollouts_run,
                                    search.simulated_frames,search.started_at,lang);
                                if let Ok(mut next)=res {
                                    next.native_frontier_restarts=search.native_frontier_restarts+1;
                                    #[cfg(test)]
                                    println!("BRUTE NATIVE FRONTIER {}: inputs={} h0={} h={}",next.native_frontier_restarts,steps.len(),brute.initial_h_frames,h);
                                    self.active_search=Some(next);
                                    let _=search.original_base_snapshot.restore(game);
                                    game.virtual_fs=prev_vfs;game.speculative_sim=prev_spec;
                                    game.renderer.set_suppress_draws(prev_suppress);game.audio.set_suppress_output(prev_sup_audio);
                                    game.renderer.set_state(ui_renderer_state);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            let _ = search.original_base_snapshot.restore(game);
            if let Some(p)=self.last_partial.as_mut().filter(|p|p.anchor_room==search.anchor_room && p.anchor_frame==search.anchor_frame) {
                verify_native_partial(game,&search.analysis,classifier,record_settings,&search.vks,search.initial_mouse_pos,p);
            }
            self.status = ShortcutStatus::NotFound {
                reason: if let Some(brute) = &search.bruteforcer {
                    format!("{} {}", tr(lang, "Bruteforcer found no verified route.",
                        "Bruteforcer не подтвердил маршрут."), brute.failure_diagnostic(lang))
                } else if search.combat_brute.is_some() {
                    tr(lang, "Bruteforcer found no verified route. Add a waypoint or select A* + Explore.",
                        "Bruteforcer не подтвердил маршрут. Добавьте точку или выберите A* + Explore.").to_owned()
                } else { tr(
                    lang,
                    "All reachable states explored without reaching the target. Try selecting a specific Goal object or moving to a closer ledge.",
                    "Все достижимые состояния проверены без касания цели. Попробуйте вручную выбрать целевой объект в списке 'Цель'.",
                )
                .to_owned() },
                explored_nodes: search.rollouts_run,
                attempt_number: search.attempt_number,
                best_trail: search.live_trail,
            };
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_suppress);
            game.audio.set_suppress_output(prev_sup_audio);
            game.renderer.set_state(ui_renderer_state);
            return;
        }
    }
}

#[cfg(test)]
mod recording_revision_tests {
    use super::*;
    #[test]
    fn only_a_new_revision_invalidates_scan_results() {
        let mut finder = ShortcutFinderState::new();
        finder.scan_revision = Some(7);
        finder.status = ShortcutStatus::Cancelled;
        finder.discard_stale_scan(7);
        assert!(matches!(finder.status, ShortcutStatus::Cancelled));
        finder.discard_stale_scan(8);
        assert!(matches!(finder.status, ShortcutStatus::Idle));
        assert_eq!(finder.scan_revision, None);
    }
}

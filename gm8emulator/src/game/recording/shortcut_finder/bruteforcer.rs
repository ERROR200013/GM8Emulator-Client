use super::*;
use std::collections::BTreeMap;
use std::time::Duration;

// Collision bitflags ordered by ascending GM8 priority (highest bit resolved first)
pub(super) const COL_NONE: u16 = 0;
pub(super) const COL_TRIPLE_REMOVE: u16 = 1 << 0;
pub(super) const COL_TRIPLE_ADD: u16 = 1 << 1;
pub(super) const COL_ELEVATOR_DOWN: u16 = 1 << 2;
pub(super) const COL_ELEVATOR_UP: u16 = 1 << 3;
pub(super) const COL_BOOSTER: u16 = 1 << 4;
pub(super) const COL_CATHARSIS_WATER: u16 = 1 << 5;
pub(super) const COL_WATER2: u16 = 1 << 6;
pub(super) const COL_WATER_RESET: u16 = 1 << 7;
pub(super) const COL_WATER3: u16 = 1 << 8;
pub(super) const COL_WATER1: u16 = 1 << 9;
pub(super) const COL_GRAV_DOWN: u16 = 1 << 10;
pub(super) const COL_GRAV_UP: u16 = 1 << 11;
pub(super) const COL_WARP: u16 = 1 << 12;
pub(super) const COL_PLATFORM: u16 = 1 << 13;
pub(super) const COL_KILLER: u16 = 1 << 14;
pub(super) const COL_SOLID: u16 = 1 << 15;

const SINGLE_JUMP_COLS: u16 = COL_SOLID | COL_WATER1 | COL_PLATFORM;
const ANY_JUMP_COLS: u16 = SINGLE_JUMP_COLS | COL_WATER2 | COL_WATER_RESET | COL_WATER3;
const JUMP_WATER_COLS: u16 = COL_WATER1 | COL_WATER2 | COL_WATER_RESET | COL_WATER3;

// Pixel-exact 8-bit vine table flags
const VINE_L_FR: u8 = 1 << 0; // place_meeting(x - 1, y, vineL) while facing right
const VINE_L_FL: u8 = 1 << 1; // place_meeting(x - 1, y, vineL) while facing left
const VINE_R_FR: u8 = 1 << 2; // place_meeting(x + 1, y, vineR) while facing right
const VINE_R_FL: u8 = 1 << 3; // place_meeting(x + 1, y, vineR) while facing left
const VINE_ANY_LEFT: u8 = VINE_L_FR | VINE_L_FL;
const VINE_ANY_RIGHT: u8 = VINE_R_FR | VINE_R_FL;
const VINE_BH_ICE: u8 = 1 << 4;
const VINE_BH_RISE: u8 = 1 << 5;
const VINE_BH_STICK: u8 = 1 << 6;
const VINE_BH_FLIP: u8 = 1 << 7;

// Bruteforcer input bitmask (`BruteInput`: 4 bits so (input << 28) | parent fits in u32)
pub(super) const BIN_NEUTRAL: u8 = 0;
pub(super) const BIN_LEFT: u8 = 1 << 0;
pub(super) const BIN_RIGHT: u8 = 1 << 1;
pub(super) const BIN_JUMP: u8 = 1 << 2;
pub(super) const BIN_RELEASE: u8 = 1 << 3;

// Player state flags
pub(super) const FL_CAN_DJUMP: u8 = 1 << 0;
pub(super) const FL_ON_PLATFORM: u8 = 1 << 1;
pub(super) const FL_FACING_RIGHT: u8 = 1 << 2;
pub(super) const FL_INV_GRAV: u8 = 1 << 3;
pub(super) const FL_PARENT_INV_GRAV: u8 = 1 << 4;
pub(super) const FL_JUMP_HELD: u8 = 1 << 5;
pub(super) const FL_JUMP_HELD2: u8 = 1 << 6;
pub(super) const FL_SKIP_INITIAL_GRAVITY: u8 = 1 << 7;

const MAX_VISITED_BITMAP_BYTES: usize = 256 * 1024 * 1024;
const MAX_TOTAL_BRUTE_BYTES: usize = 400 * 1024 * 1024;
const ROOM_ROUTE_EPS: i32 = 2;
const VINE_ROUTE_EPS: i32 = 1;
const ROUTE_WINDOW: usize = 1_000_000;
const PASS1_MAX_VISITED: usize = 1_800_000;
const RELAY_W1_MAX_VISITED: usize = 1_200_000;
const RELAY_W2_MAX_VISITED: usize = 350_000;
const RELAY_EPS25_MAX_VISITED: usize = 1_100_000;
const RELAY_SETTLE_STATES: usize = 45_000;
const RELAY_SETTLE_MIN_DIVERSITY: usize = 12_000;
const MAX_RELAY_HOPS: usize = 256;
const MAX_RELAY_TOTAL_VISITED: usize = 250_000_000;
const MAX_RELAY_ELAPSED_SECS: u64 = 180;
const MAX_RELAY_ARCHIVED_LEDGES: usize = 256;
const RELAY_DETOUR_SETTLE_STATES: usize = 120_000;
const RELAY_STALL_ESCAPE_HOPS: usize = 4;
const RELAY_AIR_W1_MAX_VISITED: usize = 300_000;
const RELAY_AIR_W2_MAX_VISITED: usize = 250_000;
const MAX_RELAY_AIR_ANCHORS: usize = 64;
const MAX_DEAD_ZONES: usize = 16;
const DEAD_ZONE_STEP_PENALTY: u16 = 120;
const PASS3_MAX_VISITED: usize = 4_500_000;
const PASS4_MAX_VISITED: usize = 3_000_000;
pub(super) const HEATMAP_CELL: usize = 1;

#[inline]
pub(super) fn snap_clean_f64(v: f64) -> f64 {
    let q = (v * 1000.0).round() / 1000.0;
    if (v - q).abs() < 1e-9 {
        q
    } else {
        v
    }
}

#[inline(always)]
pub(super) fn highest_priority_col(bits: u16) -> u16 {
    if bits == 0 {
        0
    } else {
        1u16 << (15 - bits.leading_zeros())
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub(super) struct BrutePhysicsParams {
    pub(super) walk_speed: f64,
    pub(super) gravity: f64,
    pub(super) max_vspeed: f64,
    pub(super) release_mult: f64,
    pub(super) first_jump: f64,  // positive magnitude
    pub(super) second_jump: f64, // positive magnitude
    pub(super) max_jumps: i16,   // 2 = double jump, <0 = infinite
    pub(super) booster_vspeed: f64,
    pub(super) elevator_vspeed: f64,
    pub(super) supports_cactus: bool,
    pub(super) supports_rshift: bool,
    pub(super) allow_cactus: bool,
    pub(super) allow_dual_shift: bool,
    pub(super) use_water_gravity_offset: bool,
    pub(super) goal_priority_over_spike: bool,
    pub(super) kill_on_platform_snap_into_spike: bool,
}

impl BrutePhysicsParams {
    pub(super) fn from_surrogate(
        p: &SurrogatePhysics,
        allow_cactus: bool,
        allow_dual_shift: bool,
    ) -> Self {
        Self {
            walk_speed: snap_clean_f64(p.max_speed),
            gravity: snap_clean_f64(p.gravity),
            max_vspeed: snap_clean_f64(p.max_vspeed),
            release_mult: snap_clean_f64(p.vjump_mult),
            first_jump: snap_clean_f64(p.jump1_v.abs()),
            second_jump: snap_clean_f64(p.jump2_v.abs()),
            max_jumps: if p.has_djump { 2 } else { 1 },
            booster_vspeed: 12.0,
            elevator_vspeed: 4.0,
            supports_cactus: p.supports_cactus,
            supports_rshift: p.supports_rshift,
            allow_cactus: allow_cactus && p.supports_cactus,
            allow_dual_shift: allow_dual_shift && p.supports_rshift,
            use_water_gravity_offset: false,
            goal_priority_over_spike: false,
            kill_on_platform_snap_into_spike: false,
        }
    }

    #[inline(always)]
    pub(super) fn air_jumps_after_ground(self) -> u8 {
        if self.max_jumps < 0 {
            255
        } else {
            (self.max_jumps - 1).clamp(0, 254) as u8
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BrutePlatform {
    pub(super) instance_num: usize,
    pub(super) top_y: i32,
    pub(super) origin_bbox: [i32; 4],
    pub(super) stand_y_normal: i32,
    pub(super) stand_y_upside: i32,
    pub(super) upside_check_y: i32,
}

#[allow(dead_code)]
pub(super) struct BruteCollisionMap {
    pub(super) rw: i32,
    pub(super) rh: i32,
    pub(super) wrap_h: bool,
    pub(super) wrap_v: bool,
    pub(super) inv_y_offset: i32,
    pub(super) top_pad: i32,
    pub(super) top_cells: Vec<u16>,
    pub(super) cells: Vec<u16>,
    pub(super) vine_cells: Vec<u8>,
    pub(super) has_vines: bool,
    pub(super) has_waters: bool,
    pub(super) has_grav_arrows: bool,
    pub(super) has_boosters: bool,
    pub(super) has_elevators: bool,
    pub(super) has_triple_add: bool,
    pub(super) platforms: Vec<BrutePlatform>,
    pub(super) refreshers_origin_bboxes: Vec<[i32; 4]>,
    pub(super) refresher_is_water: Vec<bool>,
    refresher_contacts: Vec<Vec<bool>>,
    pub(super) goal_pixels: Vec<(i32, i32)>,
    pub(super) has_boundary_goal: bool,
    pub(super) rel: [i32; 4],
}

// A lower heuristic alone misses productive detours. Count new landing sites
// as progress too. Sample by work, not wall clock, so FPS cannot affect tuning.
struct RouteProgress {
    best_h: u16,
    ledges: usize,
    next_sample: usize,
    last_gain: usize,
}

impl RouteProgress {
    fn new(h: u16) -> Self {
        Self { best_h: h, ledges: 0, next_sample: ROUTE_WINDOW, last_gain: 0 }
    }

    // A batch can cross the nominal limit by several states. Sample that
    // batch before deciding whether to discard the open set and path links.
    fn should_stop(&mut self, visited: usize, h: u16, ledges: usize, budget: usize) -> bool {
        if visited < self.next_sample {
            return false;
        }
        self.next_sample = (visited / ROUTE_WINDOW + 1) * ROUTE_WINDOW;
        if h < self.best_h || ledges > self.ledges {
            self.last_gain = self.next_sample - ROUTE_WINDOW;
            self.best_h = self.best_h.min(h);
            self.ledges = self.ledges.max(ledges);
        }
        let stalled = visited.saturating_sub(self.last_gain) >= 2 * ROUTE_WINDOW;
        let stop = stalled || visited >= budget + 3 * ROUTE_WINDOW;
        #[cfg(test)]
        if visited >= budget && !stop {
            println!("BRUTEFORCER EXTEND: visited={visited} best_h={h} ledges={ledges}");
        }
        stop
    }
}

// At most one alternate coarse pass. After that always return to the precise
// search and its landing archive; never cycle between resolutions.
fn route_retry(eps: i32, weight_num: usize, capped: bool, start: u16, best: u16) -> (i32, usize, usize, usize) {
    if weight_num == 1 {
        let close = best <= (start / 4).max(12);
        if eps == VINE_ROUTE_EPS && (!capped || close) {
            return (ROOM_ROUTE_EPS, 5, 4, 3 * ROUTE_WINDOW);
        }
        if eps == ROOM_ROUTE_EPS && capped {
            let (wn, wd) = if close { (3, 2) } else { (5, 4) };
            return (VINE_ROUTE_EPS, wn, wd, 4 * ROUTE_WINDOW);
        }
    }
    (10, 1, 1, PASS1_MAX_VISITED)
}

#[cfg(test)]
mod tuning_tests {
    use super::*;

    #[test]
    fn detours_count_as_progress_but_repeated_landings_stop() {
        let mut progress = RouteProgress::new(300);
        let budget = 3 * ROUTE_WINDOW;
        assert!(!progress.should_stop(ROUTE_WINDOW, 220, 2, budget));
        assert!(!progress.should_stop(2 * ROUTE_WINDOW, 220, 4, budget));
        assert!(!progress.should_stop(3 * ROUTE_WINDOW, 220, 4, budget));
        assert!(progress.should_stop(4 * ROUTE_WINDOW, 220, 4, budget));
    }

    #[test]
    fn keep_the_frontier_across_a_budget_boundary_but_bound_extensions() {
        let mut progress = RouteProgress::new(151);
        let budget = 4 * ROUTE_WINDOW;
        for i in 1..=6 {
            assert!(!progress.should_stop(i * ROUTE_WINDOW + 1, 96, i, budget));
        }
        assert!(progress.should_stop(7 * ROUTE_WINDOW, 80, 7, budget));
    }

    #[test]
    fn retuning_terminates_in_precise_search() {
        for (eps, capped, best, expected) in [(2, true, 200, 1), (1, false, 30, 2), (2, false, 25, 10)] {
            let (next, wn, _, _) = route_retry(eps, 1, capped, 300, best);
            assert_eq!(next, expected);
            if next != 10 {
                assert_eq!(route_retry(next, wn, true, 300, 10), (10, 1, 1, PASS1_MAX_VISITED));
            }
        }
    }
}

impl BruteCollisionMap {
    #[inline]
    fn pickup_contact(&self, ri: usize, x: i32, y: i32) -> bool {
        let [l, t, r, b] = self.refreshers_origin_bboxes[ri];
        if x < l || x > r || y < t || y > b { return false; }
        self.refresher_contacts.get(ri).filter(|v| !v.is_empty()).map_or(true, |v| {
            v[(y - t) as usize * (r - l + 1) as usize + (x - l) as usize]
        })
    }

    // Resolve large detours before committing to a particular landing. Only merge
    // nearby states for the visited set. All motion and contacts stay exact.
    pub(super) fn initial_search_resolution(&self, root_h: u16) -> (i32, usize) {
        // Facing, held jump and consumed items multiply the state space.
        let branching = self.has_vines || self.has_triple_add || self.refreshers_origin_bboxes.len() > 1;
        let eps = if branching { VINE_ROUTE_EPS } else { ROOM_ROUTE_EPS };
        let special = self.has_waters || self.has_grav_arrows || self.has_boosters
            || self.has_elevators || self.has_triple_add || !self.refreshers_origin_bboxes.is_empty();
        // root_h estimates travel through the actual collision map, including detours.
        let windows = 3 + (usize::from(root_h) / 100).min(5);
        let limit = if special { windows.min(4) } else { windows };
        (eps, limit * ROUTE_WINDOW)
    }


    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_from_game(
        game: &Game,
        classifier: &ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        goal_bboxes: &[[i32; 4]],
        goal_mode: ShortcutGoalMode,
        min_clearance_px: f64,
        wrap_h: bool,
        wrap_v: bool,
        top_pad: i32,
        blocked_override: &[(i32, i32)],
        water_overrides: &BTreeMap<i32, WaterKind>,
        skipped_ice: &[[i32; 4]],
    ) -> Self {
        let rw = analysis.room_w.max(1);
        let rh = analysis.room_h.max(1);
        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let rel = analysis.player_bbox_rel;
        let inv_y_offset = (-(rel[1] + rel[3]) - 1).clamp(-8, 8);
        let top_pad = if wrap_v { 0 } else { top_pad.max(0) };
        let strip_below = (rel[3].max(0) + 16).min(rh);
        let strip_h = top_pad + strip_below;
        let strip_h_u = strip_h as usize;

        // Extract exact player dilation offsets if player mask is non-rectangular; otherwise use fast rectangle prefix sums.
        let player_offsets_nonrect = extract_player_nonrect_offsets(game, classifier, record_settings, analysis);

        let mut solid_layer = vec![0u8; rw_u * rh_u];
        let mut killer_layer = vec![0u8; rw_u * rh_u];
        let mut plat_layer = vec![0u8; rw_u * rh_u];
        let mut w1_layer = vec![0u8; rw_u * rh_u];
        let mut w2_layer = vec![0u8; rw_u * rh_u];
        let mut wr_layer = vec![0u8; rw_u * rh_u];
        let mut w3_layer = vec![0u8; rw_u * rh_u];
        let mut cw_layer = vec![0u8; rw_u * rh_u];
        let mut gu_layer = vec![0u8; rw_u * rh_u];
        let mut gd_layer = vec![0u8; rw_u * rh_u];
        let mut booster_layer = vec![0u8; rw_u * rh_u];
        let mut elev_up_layer = vec![0u8; rw_u * rh_u];
        let mut elev_dn_layer = vec![0u8; rw_u * rh_u];
        let mut triple_add_layer = vec![0u8; rw_u * rh_u];
        let mut triple_rem_layer = vec![0u8; rw_u * rh_u];
        let mut vine_l_layers: [Vec<u8>; 5] = std::array::from_fn(|_| Vec::new());
        let mut vine_r_layers: [Vec<u8>; 5] = std::array::from_fn(|_| Vec::new());
        let mut warp_layer = vec![0u8; rw_u * rh_u];
        let mut top_solid_layer = if top_pad > 0 { vec![0u8; rw_u * strip_h_u] } else { Vec::new() };
        let mut top_killer_layer = if top_pad > 0 { vec![0u8; rw_u * strip_h_u] } else { Vec::new() };
        let mut top_warp_layer = if top_pad > 0 { vec![0u8; rw_u * strip_h_u] } else { Vec::new() };
        let mut any_warp_rasterized = false;

        let mut refresher_contacts = vec![Vec::new(); analysis.static_refreshers.len().min(64)];
        let vine_bh_idx = |vb: VineBehavior| -> usize {
            match vb {
                VineBehavior::Normal => 0,
                VineBehavior::Ice => 1,
                VineBehavior::Rise => 2,
                VineBehavior::Stick => 3,
                VineBehavior::Flip => 4,
            }
        };

        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(h);
            let oid = inst.object_index.get();
            let cat = classifier.category_of(oid);
            if cat == HitboxCategory::Player {
                continue;
            }
            let mask_id = {
                let m = inst.mask_index.get();
                if m >= 0 { m } else { inst.sprite_index.get() }
            };
            let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
            let Some(bb) = compute_gm8_bbox_i32(inst, spr) else {
                continue;
            };
            // The corners of a pickup sprite can be transparent. Cache exact
            // contacts in its small local coordinate space, once per room.
            if let Some(ri) = analysis.refresher_obj_flags.get(oid as usize).copied().unwrap_or(false)
                .then(|| analysis.static_refreshers.iter().take(64).position(|&b| b == bb)).flatten()
            {
                let [l, t, r, b] = bb;
                let w = i64::from(r) - i64::from(l) + 1 + i64::from(rel[2]) - i64::from(rel[0]);
                let ht = i64::from(b) - i64::from(t) + 1 + i64::from(rel[3]) - i64::from(rel[1]);
                if (1..=128).contains(&w) && (1..=128).contains(&ht) {
                    if let Some((s, c)) = spr.and_then(|s| s.colliders.first().map(|c| (s, c)))
                        .filter(|(s, _)| !s.per_frame_colliders || s.colliders.len() == 1)
                    {
                        let (ix, iy) = (inst.x.get().round().to_i32(), inst.y.get().round().to_i32());
                        let angle = inst.image_angle.get().to_radians();
                        let (sin, cos) = (angle.sin().into_inner(), angle.cos().into_inner());
                        let mut pixels = vec![0u8; (w * ht) as usize];
                        for sy in t..=b {
                            for sx in l..=r {
                                if c.check_collision_point_precise(sx, sy, ix, iy, s.origin_x, s.origin_y,
                                    inst.image_xscale.get(), inst.image_yscale.get(), sin, cos)
                                {
                                    pixels[((sy-t) as usize) * w as usize + (sx-l) as usize] = 1;
                                }
                            }
                        }
                        let mut contacts = vec![0u16; pixels.len()];
                        let local = [rel[0] - rel[2], rel[1] - rel[3], 0, 0];
                        let offsets = player_offsets_nonrect.as_ref().map(|v| v.iter()
                            .map(|&(x, y)| (x + rel[2], y + rel[3])).collect::<Vec<_>>());
                        dilate_layer_into(&pixels, &mut contacts, w as i32, ht as i32,
                            local, 1, offsets.as_deref(), false, false);
                        refresher_contacts[ri] = contacts.into_iter().map(|c| c != 0).collect();
                    }
                }
            }
            if skipped_ice.contains(&bb) && game.assets.objects.get_asset(oid).is_some_and(|o|
                o.name.decode(game.encoding).eq_ignore_ascii_case("objDeathblock")) {continue;}
            if cat == HitboxCategory::Hazard {
                if game.assets.objects.get_asset(oid).is_some_and(|o| o.name.decode(game.encoding).eq_ignore_ascii_case("objMovespike")) {continue}
                rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut killer_layer);
                if top_pad > 0 && bb[3] >= -top_pad && bb[1] < strip_below {
                    rasterize_shifted_y_px(inst, spr, bb, rw_u, strip_h_u, top_pad, &mut top_killer_layer);
                }
                continue;
            }

            let is_moving = analysis.baseline_moving_ids.contains(&inst.id.get())
                || inst.hspeed.get().into_inner().abs() > 1e-4
                || inst.vspeed.get().into_inner().abs() > 1e-4;
            let obj_name = game
                .assets
                .objects
                .get_asset(oid)
                .map(|o| o.name.decode(game.encoding).to_ascii_lowercase())
                .unwrap_or_default();
            let parent_names: Vec<String> = if !inst.solid.get() {
                game.assets
                    .objects
                    .get_asset(oid)
                    .map(|o| {
                        o.parents
                            .borrow()
                            .iter()
                            .filter_map(|&pid| {
                                game.assets
                                    .objects
                                    .get_asset(pid)
                                    .map(|po| po.name.decode(game.encoding).to_ascii_lowercase())
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            let overlaps_goal = goal_bboxes
                .iter()
                .any(|&gb| bb[0] <= gb[2] && bb[2] >= gb[0] && bb[1] <= gb[3] && bb[3] >= gb[1]);
            // A nearby trigger must not replace the rectangle picked by the user.
            if !matches!(goal_mode, ShortcutGoalMode::CustomPoint(_, _))
                && overlaps_goal && (is_warp_object_name(&obj_name) || cat == HitboxCategory::Trigger)
            {
                rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut warp_layer);
                if top_pad > 0 && bb[3] >= -top_pad && bb[1] < strip_below {
                    rasterize_shifted_y_px(inst, spr, bb, rw_u, strip_h_u, top_pad, &mut top_warp_layer);
                }
                any_warp_rasterized = true;
            }

            if !is_moving && !inst.solid.get() {
                if is_platform_object_name(&obj_name) || parent_names.iter().any(|p| is_platform_object_name(p)) {
                    rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut plat_layer);
                    continue;
                }
                if let Some(wk) = water_overrides.get(&oid).copied().or_else(|| {
                    classify_water_object_name(&obj_name)
                        .or_else(|| parent_names.iter().find_map(|p| classify_water_object_name(p)))
                }) {
                    match wk {
                        WaterKind::Water1 => rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut w1_layer),
                        WaterKind::Water2 => rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut w2_layer),
                        WaterKind::WaterReset => rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut wr_layer),
                        WaterKind::Water3 => rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut w3_layer),
                        WaterKind::CatharsisWater => rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut cw_layer),
                        WaterKind::WaterDisappear => {}
                    }
                    continue;
                }
                if let Some((vs, vb)) = classify_vine_object_name_full(&obj_name)
                    .or_else(|| parent_names.iter().find_map(|p| classify_vine_object_name_full(p)))
                {
                    let bi = vine_bh_idx(vb);
                    let target = match vs {
                        VineSide::Left => &mut vine_l_layers[bi],
                        VineSide::Right => &mut vine_r_layers[bi],
                    };
                    if target.is_empty() {
                        target.resize(rw_u * rh_u, 0);
                    }
                    rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, target);
                    continue;
                }
                if let Some(up) = classify_grav_arrow_object_name(&obj_name)
                    .or_else(|| parent_names.iter().find_map(|p| classify_grav_arrow_object_name(p)))
                {
                    if up {
                        rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut gu_layer);
                    } else {
                        rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut gd_layer);
                    }
                    continue;
                }
                if let Some(ek) = classify_env_effect_object_name(&obj_name)
                    .or_else(|| parent_names.iter().find_map(|p| classify_env_effect_object_name(p)))
                {
                    let dst = match ek {
                        EnvEffectKind::Booster => &mut booster_layer,
                        EnvEffectKind::ElevatorUp => &mut elev_up_layer,
                        EnvEffectKind::ElevatorDown => &mut elev_dn_layer,
                        EnvEffectKind::TripleAdd => &mut triple_add_layer,
                        EnvEffectKind::TripleRemove => &mut triple_rem_layer,
                    };
                    rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, dst);
                    continue;
                }
            }

            if skipped_ice.contains(&bb) && obj_name == "objiceblock" {continue;}
            if cat == HitboxCategory::Solid || inst.solid.get() {
                rasterize_static_hazard_px(inst, spr, bb, rw_u, rh_u, 1, &mut solid_layer);
                if top_pad > 0 && bb[3] >= -top_pad && bb[1] < strip_below {
                    rasterize_shifted_y_px(inst, spr, bb, rw_u, strip_h_u, top_pad, &mut top_solid_layer);
                }
            }
        }

        let fill_rect_layer = |layer: &mut [u8], bb: [i32; 4]| {
            if bb[2] < 0 || bb[0] >= rw || bb[3] < 0 || bb[1] >= rh || bb[0] > bb[2] || bb[1] > bb[3] {
                return;
            }
            let x0 = bb[0].clamp(0, rw - 1) as usize;
            let x1 = bb[2].clamp(0, rw - 1) as usize;
            let y0 = bb[1].clamp(0, rh - 1) as usize;
            let y1 = bb[3].clamp(0, rh - 1) as usize;
            for py in y0..=y1 {
                let off = py * rw_u;
                for px in x0..=x1 {
                    layer[off + px] = 1;
                }
            }
        };
        let fill_rect_shifted = |layer: &mut [u8], bb: [i32; 4]| {
            if top_pad <= 0
                || bb[2] < 0
                || bb[0] >= rw
                || bb[3] < -top_pad
                || bb[1] >= strip_below
                || bb[0] > bb[2]
                || bb[1] > bb[3]
            {
                return;
            }
            let x0 = bb[0].clamp(0, rw - 1) as usize;
            let x1 = bb[2].clamp(0, rw - 1) as usize;
            let y0 = (bb[1] + top_pad).clamp(0, strip_h - 1) as usize;
            let y1 = (bb[3] + top_pad).clamp(0, strip_h - 1) as usize;
            for py in y0..=y1 {
                let off = py * rw_u;
                for px in x0..=x1 {
                    layer[off + px] = 1;
                }
            }
        };

        for &bb in &analysis.static_solids {
            if skipped_ice.contains(&bb) { continue; }
            fill_rect_layer(&mut solid_layer, bb);
            if top_pad > 0 {
                fill_rect_shifted(&mut top_solid_layer, bb);
            }
        }
        for &bb in &analysis.static_platforms {
            fill_rect_layer(&mut plat_layer, bb);
        }
        let mut has_boundary_goal = false;
        for &bb in goal_bboxes {
            if bb[0] <= 2 || bb[1] <= 2 || bb[2] >= rw - 2 || bb[3] >= rh - 2 {
                has_boundary_goal = true;
            }
            if !any_warp_rasterized {
                fill_rect_layer(&mut warp_layer, bb);
                if top_pad > 0 {
                    fill_rect_shifted(&mut top_warp_layer, bb);
                }
            }
        }

        let mut cells = vec![0u16; rw_u * rh_u];
        let killer_pad = if min_clearance_px > 0.05 {
            min_clearance_px.ceil() as i32
        } else {
            0
        };
        let killer_rel = [
            rel[0] - killer_pad,
            rel[1] - killer_pad,
            rel[2] + killer_pad,
            rel[3] + killer_pad,
        ];

        dilate_layer_into(&solid_layer, &mut cells, rw, rh, rel, COL_SOLID, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        if killer_pad == 0 {
            dilate_layer_into(&killer_layer, &mut cells, rw, rh, rel, COL_KILLER, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        } else {
            dilate_layer_into(&killer_layer, &mut cells, rw, rh, killer_rel, COL_KILLER, None, wrap_h, wrap_v);
        }
        dilate_layer_into(&plat_layer, &mut cells, rw, rh, rel, COL_PLATFORM, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&w1_layer, &mut cells, rw, rh, rel, COL_WATER1, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&w2_layer, &mut cells, rw, rh, rel, COL_WATER2, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&wr_layer, &mut cells, rw, rh, rel, COL_WATER_RESET, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&w3_layer, &mut cells, rw, rh, rel, COL_WATER3, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&cw_layer, &mut cells, rw, rh, rel, COL_CATHARSIS_WATER, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&gu_layer, &mut cells, rw, rh, rel, COL_GRAV_UP, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&gd_layer, &mut cells, rw, rh, rel, COL_GRAV_DOWN, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&booster_layer, &mut cells, rw, rh, rel, COL_BOOSTER, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&elev_up_layer, &mut cells, rw, rh, rel, COL_ELEVATOR_UP, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&elev_dn_layer, &mut cells, rw, rh, rel, COL_ELEVATOR_DOWN, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&triple_add_layer, &mut cells, rw, rh, rel, COL_TRIPLE_ADD, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&triple_rem_layer, &mut cells, rw, rh, rel, COL_TRIPLE_REMOVE, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);
        dilate_layer_into(&warp_layer, &mut cells, rw, rh, rel, COL_WARP, player_offsets_nonrect.as_deref(), wrap_h, wrap_v);

        let mut top_cells = if top_pad > 0 {
            let mut strip_cells = vec![0u16; rw_u * strip_h_u];
            dilate_layer_into(
                &top_solid_layer,
                &mut strip_cells,
                rw,
                strip_h,
                rel,
                COL_SOLID,
                player_offsets_nonrect.as_deref(),
                wrap_h,
                false,
            );
            if killer_pad == 0 {
                dilate_layer_into(
                    &top_killer_layer,
                    &mut strip_cells,
                    rw,
                    strip_h,
                    rel,
                    COL_KILLER,
                    player_offsets_nonrect.as_deref(),
                    wrap_h,
                    false,
                );
            } else {
                dilate_layer_into(
                    &top_killer_layer,
                    &mut strip_cells,
                    rw,
                    strip_h,
                    killer_rel,
                    COL_KILLER,
                    None,
                    wrap_h,
                    false,
                );
            }
            dilate_layer_into(
                &top_warp_layer,
                &mut strip_cells,
                rw,
                strip_h,
                rel,
                COL_WARP,
                player_offsets_nonrect.as_deref(),
                wrap_h,
                false,
            );
            let down_rows = ((-rel[1]).max(0).min(strip_below).min(rh)) as usize;
            let top_pad_u = top_pad as usize;
            for y in 0..down_rows {
                let dst_off = y * rw_u;
                let src_off = (top_pad_u + y) * rw_u;
                for x in 0..rw_u {
                    cells[dst_off + x] |= strip_cells[src_off + x];
                }
            }
            strip_cells[0..(top_pad_u * rw_u)].to_vec()
        } else {
            Vec::new()
        };

        // Apply manual blocked-pixel overrides (used on real-engine desync retry)
        for &(bx, by) in blocked_override {
            if bx >= 0 && bx < rw {
                if by >= 0 && by < rh {
                    cells[(by as usize) * rw_u + (bx as usize)] |= COL_KILLER;
                } else if !wrap_v && top_pad > 0 && by < 0 && by >= -top_pad && !top_cells.is_empty() {
                    top_cells[((by + top_pad) as usize) * rw_u + (bx as usize)] |= COL_KILLER;
                }
            }
        }

        // Build pixel-exact vine table (handles scaling, arbitrary offsets, and VineBehavior variants)
        let has_vines = !analysis.static_vines.is_empty()
            || vine_l_layers.iter().any(|v| !v.is_empty())
            || vine_r_layers.iter().any(|v| !v.is_empty());
        let vine_cells = if has_vines {
            if vine_l_layers.iter().all(|v| v.is_empty()) && vine_r_layers.iter().all(|v| v.is_empty()) {
                for (vi, &(side, bb)) in analysis.static_vines.iter().enumerate() {
                    let vb = analysis.static_vine_behaviors.get(vi).copied().unwrap_or(VineBehavior::Normal);
                    let bi = vine_bh_idx(vb);
                    let dst = match side {
                        VineSide::Left => &mut vine_l_layers[bi],
                        VineSide::Right => &mut vine_r_layers[bi],
                    };
                    if dst.is_empty() {
                        dst.resize(rw_u * rh_u, 0);
                    }
                    fill_rect_layer(dst, bb);
                }
            }
            build_vine_table_from_layers(
                &vine_l_layers,
                &vine_r_layers,
                rw,
                rh,
                rel,
                player_offsets_nonrect.as_deref(),
                wrap_h,
                wrap_v,
            )
        } else {
            Vec::new()
        };

        // Precompute player-origin platform boxes
        let mut platforms = Vec::with_capacity(analysis.static_platforms.len());
        for (idx, &[pl, pt, pr, pb]) in analysis.static_platforms.iter().enumerate() {
            let plat_h = (pb - pt + 1).max(1);
            let origin_bbox = [pl - rel[2], pt - rel[3], pr - rel[0], pb - rel[1]];
            let stand_y_normal = pt - 1 - rel[3];
            let upside_check_y = pt + plat_h - 1;
            let stand_y_upside = pt + plat_h - 1 + rel[3];
            platforms.push(BrutePlatform {
                instance_num: idx,
                top_y: pt,
                origin_bbox,
                stand_y_normal,
                stand_y_upside,
                upside_check_y,
            });
        }

        // Precompute dilated player-origin refresher + disappearing water bboxes (up to 64 slots)
        let mut refreshers_origin_bboxes: Vec<[i32; 4]> = analysis
            .static_refreshers
            .iter()
            .take(64)
            .map(|&[rl, rt, rr, rb]| [rl - rel[2], rt - rel[3], rr - rel[0], rb - rel[1]])
            .collect();
        let mut refresher_is_water = vec![false; refreshers_origin_bboxes.len()];
        for &(wk, [wl, wt, wr, wb]) in &analysis.static_waters {
            if wk == WaterKind::WaterDisappear && refreshers_origin_bboxes.len() < 64 {
                refreshers_origin_bboxes.push([wl - rel[2], wt - rel[3], wr - rel[0], wb - rel[1]]);
                refresher_is_water.push(true);
            }
        }

        // Collect all valid goal origin pixels
        let mut goal_pixels = Vec::new();
        for y in 0..rh_u {
            let row_off = y * rw_u;
            for x in 0..rw_u {
                if (cells[row_off + x] & COL_WARP) != 0 {
                    goal_pixels.push((x as i32, y as i32));
                }
            }
        }
        // For edge goals that lie just outside [0..rw, 0..rh], include the outermost edge band inside the room
        if goal_pixels.is_empty() && !goal_bboxes.is_empty() {
            for &[ol, ot, or, ob] in goal_bboxes {
                let x0 = (ol - rel[2]).clamp(0, rw - 1);
                let x1 = (or - rel[0]).clamp(0, rw - 1);
                let y0 = (ot - rel[3]).clamp(0, rh - 1);
                let y1 = (ob - rel[1]).clamp(0, rh - 1);
                for py in y0..=y1 {
                    for px in x0..=x1 {
                        goal_pixels.push((px, py));
                        cells[(py as usize) * rw_u + (px as usize)] |= COL_WARP;
                    }
                }
            }
        }

        let has_waters = analysis
            .static_waters
            .iter()
            .any(|&(wk, _)| wk != WaterKind::WaterDisappear);
        let has_boosters = !booster_layer.iter().all(|&v| v == 0);
        let has_elevators = !elev_up_layer.iter().all(|&v| v == 0) || !elev_dn_layer.iter().all(|&v| v == 0);
        let has_triple_add = !triple_add_layer.iter().all(|&v| v == 0);

        Self {
            rw,
            rh,
            wrap_h,
            wrap_v,
            inv_y_offset,
            top_pad,
            top_cells,
            cells,
            vine_cells,
            has_vines,
            has_waters,
            has_grav_arrows: !analysis.static_grav_arrows.is_empty()
                || !vine_l_layers[4].is_empty()
                || !vine_r_layers[4].is_empty(),
            has_boosters,
            has_elevators,
            has_triple_add,
            platforms,
            refreshers_origin_bboxes,
            refresher_is_water,
            refresher_contacts,
            goal_pixels,
            has_boundary_goal,
            rel,
        }
    }

    #[cfg(test)]
    pub(super) fn from_layers_for_test(
        rw: i32,
        rh: i32,
        rel: [i32; 4],
        solids: &[[i32; 4]],
        killers: &[[i32; 4]],
        platforms: &[[i32; 4]],
        waters: &[(WaterKind, [i32; 4])],
        vines: &[(VineSide, [i32; 4])],
        grav_arrows: &[(bool, [i32; 4])],
        refreshers: &[[i32; 4]],
        goals: &[[i32; 4]],
        wrap_h: bool,
        wrap_v: bool,
    ) -> Self {
        let vines_full: Vec<(VineSide, VineBehavior, [i32; 4])> =
            vines.iter().map(|&(s, b)| (s, VineBehavior::Normal, b)).collect();
        Self::from_layers_full_for_test(
            rw,
            rh,
            rel,
            solids,
            killers,
            platforms,
            waters,
            &vines_full,
            grav_arrows,
            refreshers,
            &[],
            goals,
            wrap_h,
            wrap_v,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_layers_for_test_with_top_pad(
        rw: i32,
        rh: i32,
        rel: [i32; 4],
        solids: &[[i32; 4]],
        killers: &[[i32; 4]],
        platforms: &[[i32; 4]],
        waters: &[(WaterKind, [i32; 4])],
        vines: &[(VineSide, VineBehavior, [i32; 4])],
        grav_arrows: &[(bool, [i32; 4])],
        refreshers: &[[i32; 4]],
        env_effects: &[(EnvEffectKind, [i32; 4])],
        goals: &[[i32; 4]],
        wrap_h: bool,
        wrap_v: bool,
        top_pad: i32,
    ) -> Self {
        Self::from_layers_full_for_test_impl(
            rw,
            rh,
            rel,
            solids,
            killers,
            platforms,
            waters,
            vines,
            grav_arrows,
            refreshers,
            env_effects,
            goals,
            wrap_h,
            wrap_v,
            top_pad,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_layers_full_for_test(
        rw: i32,
        rh: i32,
        rel: [i32; 4],
        solids: &[[i32; 4]],
        killers: &[[i32; 4]],
        platforms: &[[i32; 4]],
        waters: &[(WaterKind, [i32; 4])],
        vines: &[(VineSide, VineBehavior, [i32; 4])],
        grav_arrows: &[(bool, [i32; 4])],
        refreshers: &[[i32; 4]],
        env_effects: &[(EnvEffectKind, [i32; 4])],
        goals: &[[i32; 4]],
        wrap_h: bool,
        wrap_v: bool,
    ) -> Self {
        Self::from_layers_full_for_test_impl(
            rw,
            rh,
            rel,
            solids,
            killers,
            platforms,
            waters,
            vines,
            grav_arrows,
            refreshers,
            env_effects,
            goals,
            wrap_h,
            wrap_v,
            0,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn from_layers_full_for_test_impl(
        rw: i32,
        rh: i32,
        rel: [i32; 4],
        solids: &[[i32; 4]],
        killers: &[[i32; 4]],
        platforms: &[[i32; 4]],
        waters: &[(WaterKind, [i32; 4])],
        vines: &[(VineSide, VineBehavior, [i32; 4])],
        grav_arrows: &[(bool, [i32; 4])],
        refreshers: &[[i32; 4]],
        env_effects: &[(EnvEffectKind, [i32; 4])],
        goals: &[[i32; 4]],
        wrap_h: bool,
        wrap_v: bool,
        top_pad: i32,
    ) -> Self {
        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let inv_y_offset = (-(rel[1] + rel[3]) - 1).clamp(-8, 8);
        let top_pad = if wrap_v { 0 } else { top_pad.max(0) };
        let fill = |layer: &mut [u8], rects: &[[i32; 4]]| {
            for &[l, t, r, b] in rects {
                if r < 0 || l >= rw || b < 0 || t >= rh || l > r || t > b {
                    continue;
                }
                let x0 = l.clamp(0, rw - 1) as usize;
                let x1 = r.clamp(0, rw - 1) as usize;
                let y0 = t.clamp(0, rh - 1) as usize;
                let y1 = b.clamp(0, rh - 1) as usize;
                for py in y0..=y1 {
                    for px in x0..=x1 {
                        layer[py * rw_u + px] = 1;
                    }
                }
            }
        };
        let mut s_l = vec![0u8; rw_u * rh_u];
        let mut k_l = vec![0u8; rw_u * rh_u];
        let mut p_l = vec![0u8; rw_u * rh_u];
        let mut w1_l = vec![0u8; rw_u * rh_u];
        let mut w2_l = vec![0u8; rw_u * rh_u];
        let mut wr_l = vec![0u8; rw_u * rh_u];
        let mut w3_l = vec![0u8; rw_u * rh_u];
        let mut cw_l = vec![0u8; rw_u * rh_u];
        let mut gu_l = vec![0u8; rw_u * rh_u];
        let mut gd_l = vec![0u8; rw_u * rh_u];
        let mut b_l = vec![0u8; rw_u * rh_u];
        let mut eu_l = vec![0u8; rw_u * rh_u];
        let mut ed_l = vec![0u8; rw_u * rh_u];
        let mut ta_l = vec![0u8; rw_u * rh_u];
        let mut tr_l = vec![0u8; rw_u * rh_u];
        let mut warp_l = vec![0u8; rw_u * rh_u];
        fill(&mut s_l, solids);
        fill(&mut k_l, killers);
        fill(&mut p_l, platforms);
        fill(&mut warp_l, goals);
        let mut has_waters = false;
        let mut disappear_waters = Vec::new();
        for &(wk, bb) in waters {
            match wk {
                WaterKind::Water1 => {
                    fill(&mut w1_l, &[bb]);
                    has_waters = true;
                },
                WaterKind::Water2 => {
                    fill(&mut w2_l, &[bb]);
                    has_waters = true;
                },
                WaterKind::WaterReset => {
                    fill(&mut wr_l, &[bb]);
                    has_waters = true;
                },
                WaterKind::Water3 => {
                    fill(&mut w3_l, &[bb]);
                    has_waters = true;
                },
                WaterKind::CatharsisWater => {
                    fill(&mut cw_l, &[bb]);
                    has_waters = true;
                },
                WaterKind::WaterDisappear => disappear_waters.push(bb),
            }
        }
        for &(up, bb) in grav_arrows {
            if up { fill(&mut gu_l, &[bb]); } else { fill(&mut gd_l, &[bb]); }
        }
        let mut has_boosters = false;
        let mut has_elevators = false;
        let mut has_triple_add = false;
        for &(ek, bb) in env_effects {
            match ek {
                EnvEffectKind::Booster => {
                    fill(&mut b_l, &[bb]);
                    has_boosters = true;
                },
                EnvEffectKind::ElevatorUp => {
                    fill(&mut eu_l, &[bb]);
                    has_elevators = true;
                },
                EnvEffectKind::ElevatorDown => {
                    fill(&mut ed_l, &[bb]);
                    has_elevators = true;
                },
                EnvEffectKind::TripleAdd => {
                    fill(&mut ta_l, &[bb]);
                    has_triple_add = true;
                },
                EnvEffectKind::TripleRemove => fill(&mut tr_l, &[bb]),
            }
        }
        let mut cells = vec![0u16; rw_u * rh_u];
        dilate_layer_into(&s_l, &mut cells, rw, rh, rel, COL_SOLID, None, wrap_h, wrap_v);
        dilate_layer_into(&k_l, &mut cells, rw, rh, rel, COL_KILLER, None, wrap_h, wrap_v);
        dilate_layer_into(&p_l, &mut cells, rw, rh, rel, COL_PLATFORM, None, wrap_h, wrap_v);
        dilate_layer_into(&w1_l, &mut cells, rw, rh, rel, COL_WATER1, None, wrap_h, wrap_v);
        dilate_layer_into(&w2_l, &mut cells, rw, rh, rel, COL_WATER2, None, wrap_h, wrap_v);
        dilate_layer_into(&wr_l, &mut cells, rw, rh, rel, COL_WATER_RESET, None, wrap_h, wrap_v);
        dilate_layer_into(&w3_l, &mut cells, rw, rh, rel, COL_WATER3, None, wrap_h, wrap_v);
        dilate_layer_into(&cw_l, &mut cells, rw, rh, rel, COL_CATHARSIS_WATER, None, wrap_h, wrap_v);
        dilate_layer_into(&gu_l, &mut cells, rw, rh, rel, COL_GRAV_UP, None, wrap_h, wrap_v);
        dilate_layer_into(&gd_l, &mut cells, rw, rh, rel, COL_GRAV_DOWN, None, wrap_h, wrap_v);
        dilate_layer_into(&b_l, &mut cells, rw, rh, rel, COL_BOOSTER, None, wrap_h, wrap_v);
        dilate_layer_into(&eu_l, &mut cells, rw, rh, rel, COL_ELEVATOR_UP, None, wrap_h, wrap_v);
        dilate_layer_into(&ed_l, &mut cells, rw, rh, rel, COL_ELEVATOR_DOWN, None, wrap_h, wrap_v);
        dilate_layer_into(&ta_l, &mut cells, rw, rh, rel, COL_TRIPLE_ADD, None, wrap_h, wrap_v);
        dilate_layer_into(&tr_l, &mut cells, rw, rh, rel, COL_TRIPLE_REMOVE, None, wrap_h, wrap_v);
        dilate_layer_into(&warp_l, &mut cells, rw, rh, rel, COL_WARP, None, wrap_h, wrap_v);

        let top_cells = if top_pad > 0 {
            let strip_below = (rel[3].max(0) + 16).min(rh);
            let strip_h = top_pad + strip_below;
            let strip_h_u = strip_h as usize;
            let fill_shifted = |layer: &mut [u8], rects: &[[i32; 4]]| {
                for &[l, t, r, b] in rects {
                    if r < 0 || l >= rw || b < -top_pad || t >= strip_below || l > r || t > b {
                        continue;
                    }
                    let x0 = l.clamp(0, rw - 1) as usize;
                    let x1 = r.clamp(0, rw - 1) as usize;
                    let y0 = (t + top_pad).clamp(0, strip_h - 1) as usize;
                    let y1 = (b + top_pad).clamp(0, strip_h - 1) as usize;
                    for py in y0..=y1 {
                        for px in x0..=x1 {
                            layer[py * rw_u + px] = 1;
                        }
                    }
                }
            };
            let mut ts_l = vec![0u8; rw_u * strip_h_u];
            let mut tk_l = vec![0u8; rw_u * strip_h_u];
            let mut tw_l = vec![0u8; rw_u * strip_h_u];
            fill_shifted(&mut ts_l, solids);
            fill_shifted(&mut tk_l, killers);
            fill_shifted(&mut tw_l, goals);
            let mut strip_cells = vec![0u16; rw_u * strip_h_u];
            dilate_layer_into(&ts_l, &mut strip_cells, rw, strip_h, rel, COL_SOLID, None, wrap_h, false);
            dilate_layer_into(&tk_l, &mut strip_cells, rw, strip_h, rel, COL_KILLER, None, wrap_h, false);
            dilate_layer_into(&tw_l, &mut strip_cells, rw, strip_h, rel, COL_WARP, None, wrap_h, false);
            let down_rows = ((-rel[1]).max(0).min(strip_below).min(rh)) as usize;
            let top_pad_u = top_pad as usize;
            for y in 0..down_rows {
                let dst_off = y * rw_u;
                let src_off = (top_pad_u + y) * rw_u;
                for x in 0..rw_u {
                    cells[dst_off + x] |= strip_cells[src_off + x];
                }
            }
            strip_cells[0..(top_pad_u * rw_u)].to_vec()
        } else {
            Vec::new()
        };

        let has_vines = !vines.is_empty();
        let vine_cells = if has_vines {
            let mut vl: [Vec<u8>; 5] = std::array::from_fn(|_| Vec::new());
            let mut vr: [Vec<u8>; 5] = std::array::from_fn(|_| Vec::new());
            for &(side, vb, bb) in vines {
                let bi = match vb {
                    VineBehavior::Normal => 0,
                    VineBehavior::Ice => 1,
                    VineBehavior::Rise => 2,
                    VineBehavior::Stick => 3,
                    VineBehavior::Flip => 4,
                };
                let dst = match side {
                    VineSide::Left => &mut vl[bi],
                    VineSide::Right => &mut vr[bi],
                };
                if dst.is_empty() {
                    dst.resize(rw_u * rh_u, 0);
                }
                fill(dst, &[bb]);
            }
            build_vine_table_from_layers(&vl, &vr, rw, rh, rel, None, wrap_h, wrap_v)
        } else {
            Vec::new()
        };

        let mut brute_plats = Vec::with_capacity(platforms.len());
        for (idx, &[pl, pt, pr, pb]) in platforms.iter().enumerate() {
            let plat_h = (pb - pt + 1).max(1);
            brute_plats.push(BrutePlatform {
                instance_num: idx,
                top_y: pt,
                origin_bbox: [pl - rel[2], pt - rel[3], pr - rel[0], pb - rel[1]],
                stand_y_normal: pt - 1 - rel[3],
                upside_check_y: pt + plat_h - 1,
                stand_y_upside: pt + plat_h - 1 + rel[3],
            });
        }
        let mut refreshers_origin_bboxes: Vec<[i32; 4]> = refreshers
            .iter()
            .take(64)
            .map(|&[rl, rt, rr, rb]| [rl - rel[2], rt - rel[3], rr - rel[0], rb - rel[1]])
            .collect();
        let mut refresher_is_water = vec![false; refreshers_origin_bboxes.len()];
        for [wl, wt, wr, wb] in disappear_waters {
            if refreshers_origin_bboxes.len() < 64 {
                refreshers_origin_bboxes.push([wl - rel[2], wt - rel[3], wr - rel[0], wb - rel[1]]);
                refresher_is_water.push(true);
            }
        }
        let mut goal_pixels = Vec::new();
        for y in 0..rh_u {
            for x in 0..rw_u {
                if (cells[y * rw_u + x] & COL_WARP) != 0 {
                    goal_pixels.push((x as i32, y as i32));
                }
            }
        }
        Self {
            rw,
            rh,
            wrap_h,
            wrap_v,
            inv_y_offset,
            top_pad,
            top_cells,
            cells,
            vine_cells,
            has_vines,
            has_waters,
            has_grav_arrows: !grav_arrows.is_empty() || vines.iter().any(|&(_, vb, _)| vb == VineBehavior::Flip),
            has_boosters,
            has_elevators,
            has_triple_add,
            platforms: brute_plats,
            refreshers_origin_bboxes,
            refresher_is_water,
            refresher_contacts: Vec::new(),
            goal_pixels,
            has_boundary_goal: false,
            rel,
        }
    }

    #[inline(always)]
    pub(super) fn wrap_x(&self, x: i32) -> i32 {
        if self.wrap_h { x.rem_euclid(self.rw) } else { x }
    }

    #[inline(always)]
    pub(super) fn wrap_y_i32(&self, y: i32) -> i32 {
        if self.wrap_v { y.rem_euclid(self.rh) } else { y }
    }

    #[inline(always)]
    pub(super) fn wrap_y_f64(&self, y: f64) -> f64 {
        if self.wrap_v { y.rem_euclid(f64::from(self.rh)) } else { y }
    }

    #[inline(always)]
    pub(super) fn in_bounds(&self, x: i32, y: i32) -> bool {
        (self.wrap_h || (x >= 0 && x < self.rw)) && (self.wrap_v || (y >= -self.top_pad && y < self.rh))
    }

    #[inline(always)]
    pub(super) fn pixel_y(&self, y: f64) -> i32 {
        let r = gm8_round(y);
        if self.wrap_v {
            r.rem_euclid(self.rh)
        } else {
            r.clamp(0, self.rh - 1)
        }
    }

    #[inline(always)]
    pub(super) fn get_cols(&self, x: i32, y: f64, inverted_grav: bool) -> u16 {
        let wx = self.wrap_x(x);
        let ry = self.wrap_y_i32(gm8_round(y) + if inverted_grav { self.inv_y_offset } else { 0 });
        if wx < 0 || wx >= self.rw || ry >= self.rh {
            return COL_NONE;
        }
        if ry < 0 {
            if !self.wrap_v && ry >= -self.top_pad && !self.top_cells.is_empty() {
                return self.top_cells[((ry + self.top_pad) as usize) * (self.rw as usize) + (wx as usize)];
            }
            return COL_NONE;
        }
        self.cells[(ry as usize) * (self.rw as usize) + (wx as usize)]
    }

    #[inline(always)]
    pub(super) fn place_free(&self, x: i32, y: f64, inverted_grav: bool) -> bool {
        (self.get_cols(x, y, inverted_grav) & COL_SOLID) == 0
    }

    #[inline(always)]
    pub(super) fn on_warp(&self, x: i32, y: f64) -> bool {
        self.on_warp_grav(x, y, false)
    }

    #[inline(always)]
    pub(super) fn on_warp_grav(&self, x: i32, y: f64, kid_upside: bool) -> bool {
        (self.get_cols(x, y, kid_upside) & COL_WARP) != 0
    }

    #[inline(always)]
    pub(super) fn vine_bits(&self, x: i32, y: f64, kid_upside: bool) -> u8 {
        if !self.has_vines {
            return 0;
        }
        let wx = self.wrap_x(x);
        let ry = self.wrap_y_i32(gm8_round(y) + if kid_upside { self.inv_y_offset } else { 0 });
        if wx < 0 || wx >= self.rw || ry < 0 || ry >= self.rh {
            return 0;
        }
        self.vine_cells[(ry as usize) * (self.rw as usize) + (wx as usize)]
    }

    #[inline(always)]
    pub(super) fn has_vine_l(bits: u8, facing_right: bool) -> bool {
        (bits & if facing_right { VINE_L_FR } else { VINE_L_FL }) != 0
    }

    #[inline(always)]
    pub(super) fn has_vine_r(bits: u8, facing_right: bool) -> bool {
        (bits & if facing_right { VINE_R_FR } else { VINE_R_FL }) != 0
    }

    #[inline(always)]
    pub(super) fn vine_behavior(bits: u8) -> VineBehavior {
        if (bits & VINE_BH_RISE) != 0 {
            VineBehavior::Rise
        } else if (bits & VINE_BH_STICK) != 0 {
            VineBehavior::Stick
        } else if (bits & VINE_BH_ICE) != 0 {
            VineBehavior::Ice
        } else if (bits & VINE_BH_FLIP) != 0 {
            VineBehavior::Flip
        } else {
            VineBehavior::Normal
        }
    }

    #[inline]
    pub(super) fn next_colliding_platform(&self, x: i32, y: i32, min_inst: usize) -> Option<&BrutePlatform> {
        let wx = self.wrap_x(x);
        let wy = self.wrap_y_i32(y);
        if wx < 0 || wx >= self.rw || wy < 0 || wy >= self.rh {
            return None;
        }
        for p in self.platforms.iter().skip(min_inst) {
            let [l, t, r, b] = p.origin_bbox;
            let hit = (wx >= l && wx <= r && wy >= t && wy <= b)
                || (self.wrap_h && ((wx - self.rw >= l && wx - self.rw <= r) || (wx + self.rw >= l && wx + self.rw <= r)) && wy >= t && wy <= b)
                || (self.wrap_v && ((wy - self.rh >= t && wy - self.rh <= b) || (wy + self.rh >= t && wy + self.rh <= b)) && wx >= l && wx <= r);
            if hit {
                return Some(p);
            }
        }
        None
    }
}

fn extract_player_nonrect_offsets(
    game: &Game,
    classifier: &ObjectClassifier,
    record_settings: &RecordSettings,
    analysis: &RoomAnalysis,
) -> Option<Vec<(i32, i32)>> {
    let primary_id = analysis.player_obj_id.or_else(|| classifier.primary_player_id());
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        if Some(oid) == primary_id || classifier.category_of(oid) == HitboxCategory::Player {
            let pmask = resolve_player_mask_sprite(game, inst, classifier, record_settings.player_mask_override);
            let pspr = game.assets.sprites.get_asset(pmask).map(|s| s.as_ref())?;
            let coll = pspr.colliders.first()?;
            let rel = analysis.player_bbox_rel;
            let xs = inst.image_xscale.get();
            let ys = inst.image_yscale.get();
            let mut offsets = Vec::new();
            let mut all_solid = true;
            for ry in rel[1]..=rel[3] {
                for rx in rel[0]..=rel[2] {
                    if coll.check_collision_point_precise(
                        rx,
                        ry,
                        0,
                        0,
                        pspr.origin_x,
                        pspr.origin_y,
                        xs,
                        ys,
                        0.0,
                        1.0,
                    ) {
                        offsets.push((-rx, -ry));
                    } else {
                        all_solid = false;
                    }
                }
            }
            if !all_solid && !offsets.is_empty() {
                return Some(offsets);
            }
            return None;
        }
    }
    None
}

fn rasterize_shifted_y_px(
    inst: &crate::instance::Instance,
    spr_opt: Option<&crate::asset::sprite::Sprite>,
    bbox: [i32; 4],
    sw: usize,
    sh: usize,
    y_shift: i32,
    dst: &mut [u8],
) {
    if sw == 0
        || sh == 0
        || bbox[2] < 0
        || bbox[0] >= sw as i32
        || bbox[3] + y_shift < 0
        || bbox[1] + y_shift >= sh as i32
        || bbox[0] > bbox[2]
        || bbox[1] > bbox[3]
    {
        return;
    }
    let x0 = bbox[0].clamp(0, sw as i32 - 1) as usize;
    let x1 = bbox[2].clamp(0, sw as i32 - 1) as usize;
    let y0 = (bbox[1] + y_shift).clamp(0, sh as i32 - 1) as usize;
    let y1 = (bbox[3] + y_shift).clamp(0, sh as i32 - 1) as usize;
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
            let sy = (py as i32) - y_shift;
            let row_off = py * sw;
            for px in x0..=x1 {
                if dst[row_off + px] != 0 {
                    continue;
                }
                if collider.check_collision_point_precise(
                    px as i32,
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
                    dst[row_off + px] = 1;
                }
            }
        }
    } else {
        for py in y0..=y1 {
            let row_off = py * sw;
            for px in x0..=x1 {
                dst[row_off + px] = 1;
            }
        }
    }
}

fn dilate_layer_into(
    layer: &[u8],
    cells: &mut [u16],
    rw: i32,
    rh: i32,
    rel: [i32; 4],
    bit: u16,
    nonrect_offsets: Option<&[(i32, i32)]>,
    wrap_h: bool,
    wrap_v: bool,
) {
    let rw_u = rw as usize;
    let rh_u = rh as usize;
    if let Some(offs) = nonrect_offsets {
        for sy in 0..rh {
            let row_in = (sy as usize) * rw_u;
            for sx in 0..rw {
                if layer[row_in + (sx as usize)] == 0 {
                    continue;
                }
                for &(dx, dy) in offs {
                    let mut ox = sx + dx;
                    let mut oy = sy + dy;
                    if wrap_h {
                        ox = ox.rem_euclid(rw);
                    } else if ox < 0 || ox >= rw {
                        continue;
                    }
                    if wrap_v {
                        oy = oy.rem_euclid(rh);
                    } else if oy < 0 || oy >= rh {
                        continue;
                    }
                    cells[(oy as usize) * rw_u + (ox as usize)] |= bit;
                }
            }
        }
        return;
    }

    if !layer.iter().any(|&v| v != 0) {
        return;
    }
    let pw = rw_u + 1;
    let pref = build_pref_map(layer, rw_u, rh_u);
    for oy in 0..rh {
        let ty = oy + rel[1];
        let by = oy + rel[3];
        if !wrap_v && (by < 0 || ty >= rh) {
            continue;
        }
        let y_ranges: [(i32, i32); 2] = if wrap_v && ty < 0 {
            [(ty + rh, rh - 1), (0, by.min(rh - 1))]
        } else if wrap_v && by >= rh {
            [(ty.max(0), rh - 1), (0, (by - rh).min(rh - 1))]
        } else {
            [(ty.max(0), by.min(rh - 1)), (1, 0)]
        };
        let row_out = (oy as usize) * rw_u;
        for ox in 0..rw {
            let lx = ox + rel[0];
            let rx = ox + rel[2];
            if !wrap_h && (rx < 0 || lx >= rw) {
                continue;
            }
            let x_ranges: [(i32, i32); 2] = if wrap_h && lx < 0 {
                [(lx + rw, rw - 1), (0, rx.min(rw - 1))]
            } else if wrap_h && rx >= rw {
                [(lx.max(0), rw - 1), (0, (rx - rw).min(rw - 1))]
            } else {
                [(lx.max(0), rx.min(rw - 1)), (1, 0)]
            };
            let mut hit = false;
            for &(y0, y1) in &y_ranges {
                if y0 > y1 {
                    continue;
                }
                for &(x0, x1) in &x_ranges {
                    if x0 <= x1 && rect_pref_positive(&pref, pw, x0 as usize, y0 as usize, x1 as usize, y1 as usize) {
                        hit = true;
                        break;
                    }
                }
                if hit {
                    break;
                }
            }
            if hit {
                cells[row_out + (ox as usize)] |= bit;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dilate_vine_layer_into(
    layer: &[u8],
    vine_cells: &mut [u8],
    rw: i32,
    rh: i32,
    rel: [i32; 4],
    bit: u8,
    nonrect_offsets: Option<&[(i32, i32)]>,
    x_shift_nonrect: i32,
    flip_nonrect_x: bool,
    rel_flip_x_sum: i32,
    wrap_h: bool,
    wrap_v: bool,
) {
    if layer.is_empty() || !layer.iter().any(|&v| v != 0) {
        return;
    }
    let rw_u = rw as usize;
    let rh_u = rh as usize;
    if let Some(offs) = nonrect_offsets {
        for sy in 0..rh {
            let row_in = (sy as usize) * rw_u;
            for sx in 0..rw {
                if layer[row_in + (sx as usize)] == 0 {
                    continue;
                }
                for &(dx, dy) in offs {
                    let eff_dx = if flip_nonrect_x {
                        rel_flip_x_sum - dx
                    } else {
                        dx
                    } + x_shift_nonrect;
                    let mut ox = sx + eff_dx;
                    let mut oy = sy + dy;
                    if wrap_h {
                        ox = ox.rem_euclid(rw);
                    } else if ox < 0 || ox >= rw {
                        continue;
                    }
                    if wrap_v {
                        oy = oy.rem_euclid(rh);
                    } else if oy < 0 || oy >= rh {
                        continue;
                    }
                    vine_cells[(oy as usize) * rw_u + (ox as usize)] |= bit;
                }
            }
        }
        return;
    }

    let pw = rw_u + 1;
    let pref = build_pref_map(layer, rw_u, rh_u);
    for oy in 0..rh {
        let ty = oy + rel[1];
        let by = oy + rel[3];
        if !wrap_v && (by < 0 || ty >= rh) {
            continue;
        }
        let y_ranges: [(i32, i32); 2] = if wrap_v && ty < 0 {
            [(ty + rh, rh - 1), (0, by.min(rh - 1))]
        } else if wrap_v && by >= rh {
            [(ty.max(0), rh - 1), (0, (by - rh).min(rh - 1))]
        } else {
            [(ty.max(0), by.min(rh - 1)), (1, 0)]
        };
        let row_out = (oy as usize) * rw_u;
        for ox in 0..rw {
            let lx = ox + rel[0];
            let rx = ox + rel[2];
            if !wrap_h && (rx < 0 || lx >= rw) {
                continue;
            }
            let x_ranges: [(i32, i32); 2] = if wrap_h && lx < 0 {
                [(lx + rw, rw - 1), (0, rx.min(rw - 1))]
            } else if wrap_h && rx >= rw {
                [(lx.max(0), rw - 1), (0, (rx - rw).min(rw - 1))]
            } else {
                [(lx.max(0), rx.min(rw - 1)), (1, 0)]
            };
            let mut hit = false;
            for &(y0, y1) in &y_ranges {
                if y0 > y1 {
                    continue;
                }
                for &(x0, x1) in &x_ranges {
                    if x0 <= x1 && rect_pref_positive(&pref, pw, x0 as usize, y0 as usize, x1 as usize, y1 as usize) {
                        hit = true;
                        break;
                    }
                }
                if hit {
                    break;
                }
            }
            if hit {
                vine_cells[row_out + (ox as usize)] |= bit;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_vine_table_from_layers(
    vine_l_layers: &[Vec<u8>; 5],
    vine_r_layers: &[Vec<u8>; 5],
    rw: i32,
    rh: i32,
    rel: [i32; 4],
    nonrect_offsets: Option<&[(i32, i32)]>,
    wrap_h: bool,
    wrap_v: bool,
) -> Vec<u8> {
    let rw_u = rw as usize;
    let rh_u = rh as usize;
    let mut table = vec![0u8; rw_u * rh_u];
    let rel_fl = [-rel[2] - 2, rel[1], -rel[0], rel[3]];
    let rel_flip_x_sum = -(rel[0] + rel[2] + 2);
    let bh_bits = [0u8, VINE_BH_ICE, VINE_BH_RISE, VINE_BH_STICK, VINE_BH_FLIP];

    for (bi, &bh_bit) in bh_bits.iter().enumerate() {
        let vl = &vine_l_layers[bi];
        if !vl.is_empty() {
            // place_meeting(x - 1, y, objVineL)
            let rel_l_fr = [rel[0] - 1, rel[1], rel[2] - 1, rel[3]];
            let rel_l_fl = [rel_fl[0] - 1, rel_fl[1], rel_fl[2] - 1, rel_fl[3]];
            dilate_vine_layer_into(vl, &mut table, rw, rh, rel_l_fr, VINE_L_FR | bh_bit, nonrect_offsets, 1, false, rel_flip_x_sum, wrap_h, wrap_v);
            dilate_vine_layer_into(vl, &mut table, rw, rh, rel_l_fl, VINE_L_FL | bh_bit, nonrect_offsets, 1, true, rel_flip_x_sum, wrap_h, wrap_v);
        }
        let vr = &vine_r_layers[bi];
        if !vr.is_empty() {
            // place_meeting(x + 1, y, objVineR)
            let rel_r_fr = [rel[0] + 1, rel[1], rel[2] + 1, rel[3]];
            let rel_r_fl = [rel_fl[0] + 1, rel_fl[1], rel_fl[2] + 1, rel_fl[3]];
            dilate_vine_layer_into(vr, &mut table, rw, rh, rel_r_fr, VINE_R_FR | bh_bit, nonrect_offsets, -1, false, rel_flip_x_sum, wrap_h, wrap_v);
            dilate_vine_layer_into(vr, &mut table, rw, rh, rel_r_fl, VINE_R_FL | bh_bit, nonrect_offsets, -1, true, rel_flip_x_sum, wrap_h, wrap_v);
        }
    }
    table
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BruteState {
    pub(super) x: i32,
    pub(super) y: f64,
    pub(super) vspeed: f64,
    pub(super) flags: u8,
    pub(super) jumps_left: u8,
    pub(super) used_ref: u64,
}

impl BruteState {
    #[inline(always)]
    pub(super) fn state_key(&self, eps: i32, has_vines: bool, allow_cactus: bool) -> u64 {
        let qy = (self.y * f64::from(eps)).round() as i32;
        let qv = (self.vspeed * f64::from(eps)).round() as i32;
        let mut f = self.flags;
        if !has_vines {
            f |= FL_FACING_RIGHT;
        }
        // A held Shift permits a vine launch without spending the remaining air jump.
        if allow_cactus && !(has_vines && self.jumps_left > 0) {
            f &= !FL_JUMP_HELD;
        }
        let jl: u64 = if self.jumps_left == 255 {
            31
        } else {
            u64::from(self.jumps_left.min(30))
        };
        // Preserve signed 16-bit x: wide rooms and their left padding must not alias.
        u64::from(self.x as u16)
            | (((qy as u32 as u64) & 0x3_FFFF) << 16)
            | (((qv as u32 as u64) & 0x1FFF) << 34)
            | ((jl & 0x1F) << 47)
            | (u64::from(f) << 52)
    }
}

#[derive(Clone, Copy, Debug)]
struct SearchNode {
    y: f64,
    vspeed: f64,
    x: i16,
    flags: u8,
    jumps_left: u8,
    node_idx: u32,
}

impl SearchNode {
    #[inline(always)]
    fn from_state(s: &BruteState, node_idx: u32) -> Self {
        Self {
            y: s.y,
            vspeed: s.vspeed,
            x: s.x as i16,
            flags: s.flags,
            jumps_left: s.jumps_left,
            node_idx,
        }
    }

    #[inline(always)]
    fn to_state(self, used_ref: u64) -> BruteState {
        BruteState {
            x: i32::from(self.x),
            y: self.y,
            vspeed: self.vspeed,
            flags: self.flags,
            jumps_left: self.jumps_left,
            used_ref,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct UpdateContext {
    vine_bits: u8,
    on_platform_col: bool,
    jump_col: u16,
    vine_space_free: bool,
    on_disappear_water: bool,
}

#[derive(Clone, Copy)]
struct NeighborCandidate {
    state: BruteState,
    input: u8,
    key: u64,
}

#[inline]
fn touching_disappear_water(state: &BruteState, map: &BruteCollisionMap, kid_upside: bool) -> Option<usize> {
    if !map.refresher_is_water.iter().any(|&w| w) {
        return None;
    }
    let rx = map.wrap_x(state.x);
    let ry = map.wrap_y_i32(gm8_round(state.y) + if kid_upside { map.inv_y_offset } else { 0 });
    for (ri, &[l, t, r, b]) in map.refreshers_origin_bboxes.iter().enumerate() {
        if !map.refresher_is_water[ri] {
            continue;
        }
        let bit = 1u64 << ri;
        if (state.used_ref & bit) == 0 && rx >= l && rx <= r && ry >= t && ry <= b {
            return Some(ri);
        }
    }
    None
}

#[inline(always)]
fn is_safe_silent_shift_release(st: &BruteState, map: &BruteCollisionMap) -> bool {
    let inv = (st.flags & FL_INV_GRAV) != 0;
    if (!inv && st.vspeed >= 0.05) || (inv && st.vspeed <= -0.05) {
        return true;
    }
    if st.vspeed == 0.0 {
        let kid_upside = (st.flags & FL_PARENT_INV_GRAV) != 0;
        let check_off = if inv { -1.0 } else { 1.0 };
        if (st.flags & FL_ON_PLATFORM) != 0
            || !map.place_free(st.x, st.y + check_off, kid_upside)
            || !map.place_free(st.x, st.y - check_off, kid_upside)
        {
            return true;
        }
    }
    false
}

// Both the solver and the GM8 encoder must release on the same frame. A later
// press to grab a vine would otherwise spend an air jump before playerWallJump runs.
#[inline]
fn can_auto_release_shift(st: &BruteState, map: &BruteCollisionMap, on_vine: bool) -> bool {
    !on_vine && !(map.has_vines && st.jumps_left > 0) && is_safe_silent_shift_release(st, map)
}

fn prepare_update_context(state: &BruteState, map: &BruteCollisionMap, phys: &BrutePhysicsParams) -> UpdateContext {
    let global_inv = (state.flags & FL_INV_GRAV) != 0;
    let kid_upside = (state.flags & FL_PARENT_INV_GRAV) != 0;
    let on_plat_off = if kid_upside { -4.0 } else { 4.0 };
    let check_off = if global_inv { -1.0 } else { 1.0 };

    let vine_bits = map.vine_bits(state.x, state.y, kid_upside);
    let on_platform_col = (map.get_cols(state.x, state.y + on_plat_off, kid_upside) & COL_PLATFORM) != 0;
    let offset_col = map.get_cols(state.x, state.y + check_off, kid_upside);
    let cur_col = map.get_cols(state.x, state.y, kid_upside);
    let water_src = if phys.use_water_gravity_offset { offset_col } else { cur_col };
    let jump_col = (offset_col & (COL_SOLID | COL_PLATFORM)) | (water_src & JUMP_WATER_COLS);
    let vine_space_free = map.place_free(state.x, state.y + check_off, kid_upside);
    let on_disappear_water = touching_disappear_water(state, map, kid_upside).is_some();

    UpdateContext {
        vine_bits,
        on_platform_col,
        jump_col,
        vine_space_free,
        on_disappear_water,
    }
}

#[inline(always)]
fn jump_can_change_state(state: &BruteState, ctx: &UpdateContext) -> bool {
    let global_inv = (state.flags & FL_INV_GRAV) != 0;
    let kid_upside = (state.flags & FL_PARENT_INV_GRAV) != 0;
    if global_inv && !kid_upside {
        return true;
    }
    let keeps_on_plat = ctx.on_platform_col && (state.flags & FL_ON_PLATFORM) != 0;
    keeps_on_plat
        || ctx.on_disappear_water
        || (state.flags & FL_CAN_DJUMP) != 0
        || (ctx.jump_col & ANY_JUMP_COLS) != 0
}

// Turning changes the GM8 bounding box. Keep the previous facing while
// attached, otherwise test the new facing before deciding on a vine launch.
#[inline]
fn vine_contact(bits: u8, mut facing_right: bool, h: i32) -> (bool, bool, bool) {
    if h != 0 && !BruteCollisionMap::has_vine_l(bits, facing_right)
        && !BruteCollisionMap::has_vine_r(bits, facing_right)
    {
        facing_right = h == 1;
    }
    (facing_right, BruteCollisionMap::has_vine_l(bits, facing_right),
     BruteCollisionMap::has_vine_r(bits, facing_right))
}

pub(super) fn step_brute_player(
    state: &BruteState,
    input: u8,
    map: &BruteCollisionMap,
    phys: &BrutePhysicsParams,
    prepared: Option<UpdateContext>,
) -> Option<BruteState> {
    let mut x = state.x;
    let mut y = state.y;
    let mut vspeed = state.vspeed;
    let mut hspeed: f64;
    let mut flags = state.flags;
    let mut jumps_left = state.jumps_left;
    let mut used_ref = state.used_ref;
    let (mut x_prev, mut y_prev) = (x, y);

    let global_inv = (flags & FL_INV_GRAV) != 0;
    let mut kid_upside = (flags & FL_PARENT_INV_GRAV) != 0;
    let mut use_prepared = prepared.is_some();

    let vspeed_dir: i32 = if global_inv { -1 } else { 1 };
    let vspeed_dir_f: f64 = f64::from(vspeed_dir);

    for _pass in 0..2 {
        hspeed = 0.0;
        let h: i32 = match ((input & BIN_LEFT) != 0, (input & BIN_RIGHT) != 0) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        };

        let check_off = if global_inv { -1.0 } else { 1.0 };
        let vbits = if use_prepared {
            prepared.unwrap().vine_bits
        } else {
            map.vine_bits(x, y, kid_upside)
        };
        let vine_space_free = if use_prepared {
            prepared.unwrap().vine_space_free
        } else {
            map.place_free(x, y + check_off, kid_upside)
        };

        let (facing_right, on_vl, on_vr) = vine_contact(
            if vine_space_free { vbits } else { 0 }, flags & FL_FACING_RIGHT != 0, h,
        );
        if facing_right {
            flags |= FL_FACING_RIGHT;
        } else {
            flags &= !FL_FACING_RIGHT;
        }
        if (h == -1 && !on_vr) || (h == 1 && !on_vl) {
            hspeed = f64::from(h) * phys.walk_speed;
        }

        let on_plat_off = if kid_upside { -4.0 } else { 4.0 };
        let on_plat_col = if use_prepared {
            prepared.unwrap().on_platform_col
        } else {
            (map.get_cols(x, y + on_plat_off, kid_upside) & COL_PLATFORM) != 0
        };
        if !on_plat_col {
            flags &= !FL_ON_PLATFORM;
        }

        vspeed = vspeed.clamp(-phys.max_vspeed, phys.max_vspeed);

        if (input & BIN_JUMP) != 0 {
            let jump_col = if use_prepared {
                prepared.unwrap().jump_col
            } else {
                let off_col = map.get_cols(x, y + check_off, kid_upside);
                let cur_col = map.get_cols(x, y, kid_upside);
                let w_src = if phys.use_water_gravity_offset { off_col } else { cur_col };
                (off_col & (COL_SOLID | COL_PLATFORM)) | (w_src & JUMP_WATER_COLS)
            };
            let infinite = phys.max_jumps < 0;
            let allow_water = phys.max_jumps < 0 || phys.max_jumps >= 2;
            let on_ground = (jump_col & SINGLE_JUMP_COLS) != 0 || (flags & FL_ON_PLATFORM) != 0;
            let cur_state_tmp = BruteState {
                x,
                y,
                vspeed,
                flags,
                jumps_left,
                used_ref,
            };
            let disappear_water_idx = if allow_water && (!use_prepared || prepared.unwrap().on_disappear_water) {
                touching_disappear_water(&cur_state_tmp, map, kid_upside)
            } else {
                None
            };

            if on_ground && phys.max_jumps != 0 {
                vspeed = vspeed_dir_f * -phys.first_jump;
                jumps_left = phys.air_jumps_after_ground();
            } else if allow_water && (jump_col & (COL_WATER2 | COL_WATER_RESET)) != 0 {
                vspeed = vspeed_dir_f * -phys.second_jump;
                if !infinite {
                    jumps_left = jumps_left.saturating_sub(1);
                }
            } else if allow_water && (jump_col & COL_WATER3) != 0 {
                vspeed = vspeed_dir_f * -phys.second_jump;
                jumps_left = phys.air_jumps_after_ground();
            } else if let Some(dw_ri) = disappear_water_idx {
                vspeed = vspeed_dir_f * -phys.second_jump;
                jumps_left = phys.air_jumps_after_ground();
                used_ref |= 1u64 << dw_ri;
            } else if jumps_left > 0 {
                vspeed = vspeed_dir_f * -phys.second_jump;
                if !infinite {
                    jumps_left -= 1;
                }
            }
            if jumps_left > 0 {
                flags |= FL_CAN_DJUMP;
            } else {
                flags &= !FL_CAN_DJUMP;
            }
        }

        let want_j = (input & BIN_JUMP) != 0;
        let want_release = (input & BIN_RELEASE) != 0;
        let forced_repress = _pass == 0
            && want_j
            && !want_release
            && (flags & FL_JUMP_HELD) != 0
            && (!phys.allow_dual_shift || (flags & FL_JUMP_HELD2) != 0);
        let allow_this_release = phys.allow_cactus
            || (flags & FL_JUMP_HELD) != 0
            || want_j;
        if ((want_release && allow_this_release) || forced_repress)
            && ((!global_inv && vspeed < 0.0) || (global_inv && vspeed > 0.0))
        {
            vspeed *= phys.release_mult;
        }
        if _pass == 0 {
            let on_vine_now = map.has_vines && vine_space_free && (on_vl || on_vr);
            if want_j && want_release {
                flags &= !(FL_JUMP_HELD | FL_JUMP_HELD2);
            } else if want_j {
                if (flags & FL_JUMP_HELD) == 0 {
                    flags |= FL_JUMP_HELD;
                } else if phys.allow_dual_shift && (flags & FL_JUMP_HELD2) == 0 {
                    flags |= FL_JUMP_HELD2;
                } else {
                    // Forced MASK_JUMP_REPRESS: releases both, represses LShift (held=1)
                    flags |= FL_JUMP_HELD;
                    flags &= !FL_JUMP_HELD2;
                }
            } else if want_release {
                flags &= !(FL_JUMP_HELD | FL_JUMP_HELD2);
            } else if can_auto_release_shift(state, map, on_vine_now) {
                flags &= !(FL_JUMP_HELD | FL_JUMP_HELD2);
            }
        }

        if map.has_vines && vine_space_free && (on_vl || on_vr) {
            let bh = BruteCollisionMap::vine_behavior(vbits);
            let slide_v = |cur_v: f64| -> f64 {
                match bh {
                    VineBehavior::Normal | VineBehavior::Flip => 2.0 * vspeed_dir_f,
                    VineBehavior::Stick => 0.0,
                    VineBehavior::Rise => -2.0 * vspeed_dir_f,
                    VineBehavior::Ice => cur_v,
                }
            };
            let soft_walk_off = want_release && (input & BIN_JUMP) == 0;
            let launching = (on_vl && h == 1) || (on_vr && h == -1);
            if launching && !soft_walk_off && _pass == 0 {
                // A tap ends with Shift up, so it cannot also launch from a vine.
                if want_release {
                    return None;
                }
                // The encoder synthesizes a fresh Shift press for a neutral launch.
                if !want_j && flags & FL_JUMP_HELD == 0 && phys.max_jumps >= 0 {
                    jumps_left = jumps_left.saturating_sub(1);
                    if jumps_left == 0 {
                        flags &= !FL_CAN_DJUMP;
                    }
                }
            }
            if on_vl {
                vspeed = slide_v(vspeed);
                flags |= FL_FACING_RIGHT;
                if h == 1 {
                    if soft_walk_off {
                        hspeed = phys.walk_speed;
                    } else {
                        vspeed = -9.0 * vspeed_dir_f;
                        hspeed = 15.0;
                        if bh == VineBehavior::Flip {
                            flags ^= FL_INV_GRAV;
                        }
                        if _pass == 0 && !want_j && (flags & FL_JUMP_HELD) == 0 {
                            flags |= FL_JUMP_HELD;
                        }
                    }
                }
            }
            if on_vr {
                vspeed = slide_v(vspeed);
                flags &= !FL_FACING_RIGHT;
                if h == -1 {
                    if soft_walk_off {
                        hspeed = -phys.walk_speed;
                    } else {
                        vspeed = -9.0 * vspeed_dir_f;
                        hspeed = -15.0;
                        if bh == VineBehavior::Flip {
                            flags ^= FL_INV_GRAV;
                        }
                        if _pass == 0 && !want_j && (flags & FL_JUMP_HELD) == 0 {
                            flags |= FL_JUMP_HELD;
                        }
                    }
                }
            }
        }

        if (state.flags & FL_INV_GRAV) != 0 {
            flags |= FL_PARENT_INV_GRAV;
        }
        if global_inv && !kid_upside {
            y -= 4.0;
            x_prev = x;
            y_prev = y;
            vspeed = 0.0;
            let keep = flags & (FL_FACING_RIGHT | FL_INV_GRAV | FL_JUMP_HELD | FL_JUMP_HELD2);
            flags = keep | FL_CAN_DJUMP | FL_PARENT_INV_GRAV;
            jumps_left = phys.air_jumps_after_ground();
            kid_upside = true;
            use_prepared = false;
            continue;
        }
        if !global_inv && kid_upside {
            y += 4.0;
            x_prev = x;
            y_prev = y;
            vspeed = 0.0;
            let keep = flags & (FL_FACING_RIGHT | FL_INV_GRAV | FL_JUMP_HELD | FL_JUMP_HELD2);
            flags = keep | FL_CAN_DJUMP;
            jumps_left = phys.air_jumps_after_ground();
            kid_upside = false;
        }

        if state.flags & FL_SKIP_INITIAL_GRAVITY == 0 {
            vspeed += if kid_upside { -phys.gravity } else { phys.gravity };
        }
        flags &= !FL_SKIP_INITIAL_GRAVITY;
        x += gm8_round(hspeed);
        y += vspeed;

        let initial_cols = map.get_cols(x, y, kid_upside);
        let mut cur_x = x;
        let mut cur_y = y;
        let mut min_inst = 0usize;
        let mut cur_col = highest_priority_col(initial_cols);
        let mut cur_cols_mask = initial_cols;

        while cur_col != 0 {
            match cur_col {
                COL_SOLID => {
                    x = x_prev;
                    y = y_prev;
                    let hs_i = gm8_round(hspeed);
                    if !map.place_free(x + hs_i, y, kid_upside) {
                        let sign = hs_i.signum();
                        if sign != 0 {
                            let max_steps = gm8_round(hspeed.abs());
                            for _ in 0..max_steps {
                                if map.place_free(x + sign, y, kid_upside) {
                                    x += sign;
                                } else {
                                    break;
                                }
                            }
                            hspeed = 0.0;
                        }
                    }
                    if !map.place_free(x, y + vspeed, kid_upside) {
                        let sign: i32 = if vspeed > 0.0 { 1 } else if vspeed < 0.0 { -1 } else { 0 };
                        if sign != 0 {
                            if sign == vspeed_dir {
                                flags |= FL_CAN_DJUMP;
                                jumps_left = phys.air_jumps_after_ground();
                            }
                            let max_steps = gm8_round(vspeed.abs());
                            for _ in 0..max_steps {
                                if map.place_free(x, y + f64::from(sign), kid_upside) {
                                    y += f64::from(sign);
                                } else {
                                    break;
                                }
                            }
                            vspeed = 0.0;
                        }
                    }
                    let hs_after = gm8_round(hspeed);
                    if !map.place_free(x + hs_after, y + vspeed, kid_upside) {
                        hspeed = 0.0;
                    }
                    x += gm8_round(hspeed);
                    y += vspeed;
                    if !map.place_free(x, y, kid_upside) {
                        x = x_prev;
                        y = y_prev;
                    }
                },
                COL_KILLER => {
                    if phys.goal_priority_over_spike && map.on_warp_grav(x, y, kid_upside) {
                        // goal takes priority
                    } else {
                        return None;
                    }
                },
                COL_PLATFORM => {
                    let mut p_opt = map.next_colliding_platform(x, gm8_round(y), min_inst);
                    while let Some(plat) = p_opt {
                        if kid_upside {
                            if y - vspeed * 0.5 >= f64::from(plat.upside_check_y) {
                                y = f64::from(plat.stand_y_upside);
                                vspeed = 0.0;
                                flags |= FL_CAN_DJUMP | FL_ON_PLATFORM;
                                jumps_left = phys.air_jumps_after_ground();
                            }
                        } else if y - vspeed * 0.5 <= f64::from(plat.top_y) {
                            y = f64::from(plat.stand_y_normal);
                            vspeed = 0.0;
                            flags |= FL_CAN_DJUMP | FL_ON_PLATFORM;
                            jumps_left = phys.air_jumps_after_ground();
                        }
                        if phys.kill_on_platform_snap_into_spike
                            && (map.get_cols(x, y, kid_upside) & COL_KILLER) != 0
                        {
                            return None;
                        }
                        min_inst = plat.instance_num + 1;
                        p_opt = map.next_colliding_platform(x, gm8_round(y), min_inst);
                    }
                },
                COL_GRAV_UP => {
                    flags |= FL_INV_GRAV;
                },
                COL_GRAV_DOWN => {
                    flags &= !FL_INV_GRAV;
                },
                COL_WATER1 | COL_WATER3 | COL_WATER_RESET => {
                    flags |= FL_CAN_DJUMP;
                    jumps_left = jumps_left.max(1).min(phys.air_jumps_after_ground());
                    vspeed = if kid_upside { vspeed.max(-2.0) } else { vspeed.min(2.0) };
                },
                COL_WATER2 | COL_CATHARSIS_WATER => {
                    vspeed = if kid_upside { vspeed.max(-2.0) } else { vspeed.min(2.0) };
                },
                COL_BOOSTER => {
                    vspeed = -phys.booster_vspeed * vspeed_dir_f;
                    flags |= FL_CAN_DJUMP;
                    jumps_left = phys.air_jumps_after_ground();
                },
                COL_ELEVATOR_UP => {
                    vspeed = -phys.elevator_vspeed;
                },
                COL_ELEVATOR_DOWN => {
                    vspeed = phys.elevator_vspeed;
                },
                COL_TRIPLE_ADD => {
                    flags |= FL_CAN_DJUMP;
                    jumps_left = jumps_left.max(2);
                },
                COL_TRIPLE_REMOVE => {
                    jumps_left = jumps_left.min(1);
                    if jumps_left == 0 {
                        flags &= !FL_CAN_DJUMP;
                    }
                },
                _ => {},
            }

            let lower_mask = cur_col - 1;
            if x != cur_x || y != cur_y {
                cur_cols_mask = map.get_cols(x, y, kid_upside);
                cur_x = x;
                cur_y = y;
            }
            cur_col = highest_priority_col(cur_cols_mask & lower_mask);
        }

        // Static jump refreshers & disappearing water (preserve single-use mechanics)
        if !map.refreshers_origin_bboxes.is_empty() {
            let rx = map.wrap_x(x);
            let ry = map.wrap_y_i32(gm8_round(y) + if kid_upside { map.inv_y_offset } else { 0 });
            for ri in 0..map.refreshers_origin_bboxes.len() {
                let bit = 1u64 << ri;
                if (used_ref & bit) == 0 && map.pickup_contact(ri, rx, ry) {
                    used_ref |= bit;
                    flags |= FL_CAN_DJUMP;
                    jumps_left = phys.air_jumps_after_ground();
                    if map.refresher_is_water.get(ri).copied().unwrap_or(false) {
                        vspeed = if kid_upside { vspeed.max(-2.0) } else { vspeed.min(2.0) };
                    }
                }
            }
        }

        let wx = map.wrap_x(x);
        let wy_round = map.wrap_y_i32(gm8_round(y));
        if !map.in_bounds(wx, wy_round) {
            if !(map.has_boundary_goal
                && map.on_warp_grav(x.clamp(0, map.rw - 1), y.clamp(0.0, f64::from(map.rh - 1)), kid_upside))
            {
                return None;
            }
        }

        return Some(BruteState {
            x: wx,
            y: map.wrap_y_f64(y),
            vspeed,
            flags,
            jumps_left,
            used_ref,
        });
    }
    None
}

fn get_neighbor_candidates(
    cur: &BruteState,
    map: &BruteCollisionMap,
    phys: &BrutePhysicsParams,
    eps: i32,
    out: &mut [NeighborCandidate; 12],
) -> usize {
    const BASE_INPUTS: [u8; 3] = [BIN_NEUTRAL, BIN_LEFT, BIN_RIGHT];
    const RELEASE_INPUTS: [u8; 3] = [BIN_RELEASE, BIN_LEFT | BIN_RELEASE, BIN_RIGHT | BIN_RELEASE];
    const JUMP_INPUTS: [u8; 6] = [
        BIN_JUMP,
        BIN_LEFT | BIN_JUMP,
        BIN_RIGHT | BIN_JUMP,
        BIN_JUMP | BIN_RELEASE,
        BIN_LEFT | BIN_JUMP | BIN_RELEASE,
        BIN_RIGHT | BIN_JUMP | BIN_RELEASE,
    ];

    let mut count = 0usize;
    let ctx = prepare_update_context(cur, map, phys);

    let mut push_group = |inputs: &[u8]| {
        for &inp in inputs {
            let Some(next) = step_brute_player(cur, inp, map, phys, Some(ctx)) else {
                continue;
            };
            let key = next.state_key(eps, map.has_vines, phys.allow_cactus);
            let mut dup = false;
            for i in 0..count {
                if out[i].key == key && out[i].state.used_ref == next.used_ref {
                    dup = true;
                    break;
                }
            }
            if !dup {
                out[count] = NeighborCandidate {
                    state: next,
                    input: inp,
                    key,
                };
                count += 1;
            }
        }
    };

    push_group(&BASE_INPUTS);

    let global_inv = (cur.flags & FL_INV_GRAV) != 0;
    let is_rising = (!global_inv && cur.vspeed < 0.0) || (global_inv && cur.vspeed > 0.0);
    let need_release_clear = !phys.allow_cactus && (cur.flags & FL_JUMP_HELD) != 0;
    let facing_right = (cur.flags & FL_FACING_RIGHT) != 0;
    let on_vine_soft = map.has_vines
        && ctx.vine_space_free
        && (BruteCollisionMap::has_vine_l(ctx.vine_bits, facing_right)
            || BruteCollisionMap::has_vine_r(ctx.vine_bits, facing_right));
    if (is_rising && (phys.allow_cactus || need_release_clear))
        || (!is_rising && need_release_clear)
        || (cur.flags & FL_JUMP_HELD2) != 0
        || on_vine_soft
    {
        push_group(&RELEASE_INPUTS);
    }

    if jump_can_change_state(cur, &ctx) {
        push_group(&JUMP_INPUTS);
    }
    count
}

// ============================================================================
// Admissible Frame-Step Flood-Fill Heuristic
// ============================================================================

#[allow(dead_code)]
pub(super) const RESET_NONE: u8 = 0;
pub(super) const RESET_REF: u8 = 1;
pub(super) const RESET_FULL: u8 = 2;
pub(super) const RESET_VINE: u8 = 3;

#[derive(Clone, Copy, Debug)]
pub(super) struct DeadZone {
    pub(super) bbox: [i32; 4],
    pub(super) hard: bool,
    pub(super) created_at_g: usize,
}

#[inline]
fn discrete_jump_height(v: f64, g: f64) -> f64 {
    if v <= 0.0 || g <= 0.0 {
        return 0.0;
    }
    let k = (v / g).floor();
    (k * v - g * k * (k + 1.0) * 0.5).max(0.0)
}

pub(super) struct BruteHeuristicLayer {
    pub(super) dist_full: Vec<u16>,
    pub(super) dist_air: Vec<u16>,
    pub(super) dist_low: Vec<u16>,
    pub(super) dist_single: Vec<u16>,
    pub(super) dist_fall: Vec<u16>,
    pub(super) reset_mask: Vec<u8>,
    pub(super) top_row_dist: Vec<u16>,
    pub(super) max_air_rise: u8,
    pub(super) max_low_rise: u8,
    pub(super) max_single_rise: u8,
    pub(super) h2_single: f64,
    pub(super) has_gravity_tiers: bool,
}

impl BruteHeuristicLayer {
    fn unconstrained(dist_full: Vec<u16>, top_row_dist: Vec<u16>) -> Self {
        Self {
            dist_full,
            dist_air: Vec::new(),
            dist_low: Vec::new(),
            dist_single: Vec::new(),
            dist_fall: Vec::new(),
            reset_mask: Vec::new(),
            top_row_dist,
            max_air_rise: 0,
            max_low_rise: 0,
            max_single_rise: 0,
            h2_single: 0.0,
            has_gravity_tiers: false,
        }
    }
}

fn build_top_row_dist(map: &BruteCollisionMap, dist_full: &[u16], max_h: i32) -> Vec<u16> {
    if map.top_pad <= 0 || map.wrap_v || map.rw <= 0 {
        return Vec::new();
    }
    let rw_u = map.rw as usize;
    let mut row = dist_full[..rw_u].to_vec();
    for ty in 0..(map.top_pad as usize) {
        let r_off = ty * rw_u;
        for x in 0..rw_u {
            if (map.top_cells[r_off + x] & COL_WARP) != 0 {
                row[x] = 0;
            }
        }
    }
    let mh = max_h.max(1) as usize;
    for x in 1..rw_u {
        let lo = x.saturating_sub(mh);
        let mut best = row[x];
        for &d in &row[lo..x] {
            best = best.min(d.saturating_add(1));
        }
        row[x] = best;
    }
    for x in (0..rw_u.saturating_sub(1)).rev() {
        let hi = (x + mh).min(rw_u - 1);
        let mut best = row[x];
        for &d in &row[(x + 1)..=hi] {
            best = best.min(d.saturating_add(1));
        }
        row[x] = best;
    }
    row
}

pub(super) struct BruteHeuristic {
    pub(super) rw: usize,
    pub(super) normal: BruteHeuristicLayer,
    pub(super) inverted: Option<BruteHeuristicLayer>,
    pub(super) gravity_restricted: bool,
    pub(super) tier_label: &'static str,
}

impl BruteHeuristic {
    fn is_start_reachable(grid: &[u16], map: &BruteCollisionMap, start_pos: Option<(i32, i32)>) -> bool {
        if let Some((sx, sy)) = start_pos {
            let wx = map.wrap_x(sx);
            let wy = map.wrap_y_i32(sy);
            if wx >= 0 && wx < map.rw && wy >= 0 && wy < map.rh {
                return grid[(wy as usize) * (map.rw as usize) + (wx as usize)] != u16::MAX;
            }
        }
        grid.iter().any(|&v| v != u16::MAX && v > 0)
    }

    pub(super) fn build_unconstrained_box(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_vspeed: f64,
        start_inverted: bool,
    ) -> Self {
        let (max_h, with, against) = Self::compute_step_bounds(map, phys, start_vspeed);
        let box_h = if map.has_vines { max_h.max(15) } else { max_h };
        let seeds = Self::collect_goal_seeds(map, phys);
        // Normal gravity: prev above `pos` falls by `+with` (prev.y >= pos.y - with), prev below `pos` jumps by `-against` (prev.y <= pos.y + against).
        let normal_d = fill_distance(map, &seeds, box_h, with, against);
        let normal_top = build_top_row_dist(map, &normal_d, box_h);
        let normal = BruteHeuristicLayer::unconstrained(normal_d, normal_top);
        let inverted = if map.has_grav_arrows || start_inverted {
            let inv_d = fill_distance(map, &seeds, box_h, against, with);
            let inv_top = build_top_row_dist(map, &inv_d, box_h);
            Some(BruteHeuristicLayer::unconstrained(inv_d, inv_top))
        } else {
            None
        };
        Self {
            rw: map.rw as usize,
            normal,
            inverted,
            gravity_restricted: false,
            tier_label: "box_fallback",
        }
    }

    fn compute_step_bounds(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_vspeed: f64,
    ) -> (i32, i32, i32) {
        let max_h = phys.walk_speed.ceil().max(1.0) as i32;

        let mut jump_bound = 0i32;
        if phys.max_jumps != 0 {
            jump_bound = phys.first_jump.abs().ceil() as i32;
            if phys.max_jumps < 0 || phys.max_jumps >= 2 {
                jump_bound = jump_bound.max(phys.second_jump.abs().ceil() as i32);
            }
        }
        let fall_bound = (phys.max_vspeed + phys.gravity).ceil().max(1.0) as i32;
        let vine_against = if map.has_vines { 9 } else { 0 };
        let booster_against = if map.has_boosters { phys.booster_vspeed.abs().ceil() as i32 } else { 0 };
        let elev_against = if map.has_elevators { phys.elevator_vspeed.abs().ceil() as i32 } else { 0 };
        let start_against = start_vspeed.abs().ceil() as i32;
        let flip_pad = if map.has_grav_arrows { 4 } else { 0 };
        let against = jump_bound
            .max(vine_against)
            .max(booster_against)
            .max(elev_against)
            .max(start_against)
            + flip_pad;
        let with = fall_bound.max(elev_against) + flip_pad;
        (max_h, with, against)
    }

    #[inline(always)]
    fn layer_py(map: &BruteCollisionMap, y: f64, inv: bool) -> i32 {
        map.pixel_y(y + if inv { f64::from(map.inv_y_offset) } else { 0.0 })
    }

    fn collect_goal_seeds(map: &BruteCollisionMap, phys: &BrutePhysicsParams) -> Vec<(i32, i32)> {
        let rw_u = map.rw as usize;
        let mut seeds = Vec::with_capacity(map.goal_pixels.len());
        for &(gx, gy) in &map.goal_pixels {
            if gx < 0 || gx >= map.rw || gy < 0 || gy >= map.rh {
                continue;
            }
            let col = map.cells[(gy as usize) * rw_u + (gx as usize)];
            if (col & COL_SOLID) != 0 {
                continue;
            }
            if !phys.goal_priority_over_spike && (col & COL_KILLER) != 0 {
                continue;
            }
            seeds.push((gx, gy));
        }
        seeds
    }

    pub(super) fn build(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_pos: Option<(i32, i32)>,
        start_vspeed: f64,
        start_inverted: bool,
    ) -> Self {
        Self::build_with_dead_zones(map, phys, start_pos, start_vspeed, start_inverted, &[])
    }

    pub(super) fn build_with_dead_zones(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_pos: Option<(i32, i32)>,
        start_vspeed: f64,
        start_inverted: bool,
        dead_zones: &[DeadZone],
    ) -> Self {
        Self::build_with_dead_zones_inner(map, phys, start_pos, start_vspeed, start_inverted, dead_zones, true)
            .expect("box fallback build cannot return None")
    }

    pub(super) fn try_build_strict_with_dead_zones(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_pos: Option<(i32, i32)>,
        start_vspeed: f64,
        start_inverted: bool,
        dead_zones: &[DeadZone],
    ) -> Option<Self> {
        Self::build_with_dead_zones_inner(map, phys, start_pos, start_vspeed, start_inverted, dead_zones, false)
    }

    fn build_with_dead_zones_inner(
        map: &BruteCollisionMap,
        phys: &BrutePhysicsParams,
        start_pos: Option<(i32, i32)>,
        start_vspeed: f64,
        start_inverted: bool,
        dead_zones: &[DeadZone],
        allow_box_fallback: bool,
    ) -> Option<Self> {
        let rw_u = map.rw as usize;
        let rh_u = map.rh as usize;
        let (max_h, with, against) = Self::compute_step_bounds(map, phys, start_vspeed);
        let seeds = Self::collect_goal_seeds(map, phys);

        let restrict_gravity = !map.has_grav_arrows && phys.max_jumps >= 1 && (rw_u * rh_u) <= (1 << 24);
        if !allow_box_fallback && !restrict_gravity {
            return None;
        }
        let build_for_gravity =
            |inv: bool, allow_restrict: bool, force_box: bool| -> Option<(BruteHeuristicLayer, bool, &'static str)> {
                let shifted_start = start_pos.map(|(sx, sy)| {
                    let sy_off = sy + if inv { map.inv_y_offset } else { 0 };
                    let wy = if map.wrap_v {
                        sy_off.rem_euclid(map.rh)
                    } else {
                        sy_off.clamp(0, map.rh - 1)
                    };
                    (sx, wy)
                });
                if force_box {
                    let box_h = if map.has_vines { max_h.max(15) } else { max_h };
                    let (up_b, down_b) = if inv { (against, with) } else { (with, against) };
                    let grid = fill_distance(map, &seeds, box_h, up_b, down_b);
                    let top_row = build_top_row_dist(map, &grid, box_h);
                    return Some((
                        BruteHeuristicLayer::unconstrained(grid, top_row),
                        false,
                        "box_fallback",
                    ));
                }
                if !allow_restrict {
                    let (up_b, down_b) = if inv { (against, with) } else { (with, against) };
                    let grid = fill_distance_box_free(map, &seeds, max_h, up_b, down_b, inv, dead_zones);
                    let top_row = build_top_row_dist(map, &grid, max_h);
                    return Some((BruteHeuristicLayer::unconstrained(grid, top_row), false, "dial_free"));
                }
                let (up_b, down_b) = if inv { (against, with) } else { (with, against) };
                let layer =
                    fill_distance_gravity_exact(map, phys, &seeds, max_h, up_b, down_b, inv, shifted_start, dead_zones);
                if Self::is_start_reachable(&layer.dist_full, map, shifted_start) {
                    return Some((layer, true, "grav_strict"));
                }
                if !allow_box_fallback {
                    return None;
                }
                #[cfg(test)]
                println!(
                    "BRUTEFORCER HEURISTIC: grav_strict unreachable at start={:?}, falling back to box_fallback",
                    shifted_start
                );
                let box_h = if map.has_vines { max_h.max(15) } else { max_h };
                let grid = fill_distance(map, &seeds, box_h, up_b, down_b);
                let top_row = build_top_row_dist(map, &grid, box_h);
                Some((
                    BruteHeuristicLayer::unconstrained(grid, top_row),
                    false,
                    "box_fallback",
                ))
            };

        let (normal, inverted, gravity_restricted, tier_label) = if !start_inverted {
            let (norm_layer, norm_restr, norm_tier) = build_for_gravity(false, restrict_gravity, false)?;
            let inv_layer = if map.has_grav_arrows {
                let (ig, _, _) = build_for_gravity(true, false, norm_tier == "box_fallback")?;
                Some(ig)
            } else {
                None
            };
            (norm_layer, inv_layer, norm_restr, norm_tier)
        } else {
            let (inv_layer, inv_restr, inv_tier) = build_for_gravity(true, restrict_gravity, false)?;
            let (norm_layer, _, _) = build_for_gravity(false, false, inv_tier == "box_fallback")?;
            (norm_layer, Some(inv_layer), inv_restr, inv_tier)
        };

        Some(Self {
            rw: rw_u,
            normal,
            inverted,
            gravity_restricted,
            tier_label,
        })
    }

    #[inline(always)]
    pub(super) fn at(&self, map: &BruteCollisionMap, x: i32, y: f64, inverted_grav: bool) -> u16 {
        let wx = map.wrap_x(x);
        let raw_ry = map.wrap_y_i32(gm8_round(y) + if inverted_grav { map.inv_y_offset } else { 0 });
        if !map.wrap_v && raw_ry < 0 {
            if raw_ry >= -map.top_pad && wx >= 0 && wx < map.rw {
                if (map.get_cols(x, y, inverted_grav) & COL_WARP) != 0 {
                    return 0;
                }
                let layer = if inverted_grav {
                    self.inverted.as_ref().unwrap_or(&self.normal)
                } else {
                    &self.normal
                };
                if !layer.top_row_dist.is_empty() {
                    let base = layer.top_row_dist[wx as usize];
                    if base != u16::MAX {
                        return base.max(((-raw_ry) / 10) as u16);
                    }
                }
            }
            return u16::MAX;
        }
        let py = Self::layer_py(map, y, inverted_grav);
        if wx < 0 || wx >= map.rw || py < 0 || py >= map.rh {
            return u16::MAX;
        }
        let idx = (py as usize) * self.rw + (wx as usize);
        if inverted_grav {
            self.inverted.as_ref().map_or(self.normal.dist_full[idx], |v| v.dist_full[idx])
        } else {
            self.normal.dist_full[idx]
        }
    }

    #[inline(always)]
    pub(super) fn at_state(&self, map: &BruteCollisionMap, phys: &BrutePhysicsParams, state: &BruteState) -> u16 {
        let inv = (state.flags & FL_INV_GRAV) != 0;
        let kid_upside = (state.flags & FL_PARENT_INV_GRAV) != 0;
        let wx = map.wrap_x(state.x);
        let raw_ry = map.wrap_y_i32(gm8_round(state.y) + if kid_upside { map.inv_y_offset } else { 0 });
        let py = Self::layer_py(map, state.y, kid_upside);
        if wx < 0 || wx >= map.rw || py < 0 || py >= map.rh {
            return u16::MAX;
        }
        let idx = (py as usize) * self.rw + (wx as usize);
        let layer = if inv {
            self.inverted.as_ref().unwrap_or(&self.normal)
        } else {
            &self.normal
        };
        if !map.wrap_v && raw_ry < 0 {
            if raw_ry < -map.top_pad {
                return u16::MAX;
            }
            if (map.get_cols(state.x, state.y, kid_upside) & COL_WARP) != 0 {
                return 0;
            }
            if layer.dist_full[wx as usize] == u16::MAX {
                if !layer.top_row_dist.is_empty() {
                    let base = layer.top_row_dist[wx as usize];
                    if base != u16::MAX {
                        return base.max(((-raw_ry) / 10) as u16);
                    }
                }
                return u16::MAX;
            }
        }
        let d_full = layer.dist_full[idx];
        if d_full == u16::MAX || !layer.has_gravity_tiers {
            return d_full;
        }
        let cell_col = map.cells[idx];
        let rkind = layer.reset_mask[idx];
        if rkind == RESET_FULL
            || (state.flags & FL_ON_PLATFORM) != 0
            || (cell_col & (COL_WATER1 | COL_WATER3 | COL_BOOSTER | COL_ELEVATOR_UP | COL_TRIPLE_ADD)) != 0
        {
            return d_full;
        }
        let air_j = if (state.flags & FL_CAN_DJUMP) != 0 {
            state.jumps_left.max(1)
        } else {
            state.jumps_left
        };
        if rkind == RESET_VINE {
            if phys.max_jumps < 0 {
                return d_full;
            }
            if air_j == 0 {
                return if layer.dist_fall[idx] != u16::MAX { layer.dist_fall[idx] } else { d_full };
            }
            return if layer.dist_air[idx] != u16::MAX { layer.dist_air[idx] } else { d_full };
        }
        if (cell_col & (COL_WATER2 | COL_WATER_RESET)) != 0 && layer.dist_air[idx] != u16::MAX {
            return layer.dist_air[idx];
        }
        let v_up = if inv { state.vspeed.max(0.0) } else { (-state.vspeed).max(0.0) };
        let g = phys.gravity.abs().max(0.05);
        if v_up <= g && air_j == 0 {
            return if layer.dist_fall[idx] != u16::MAX { layer.dist_fall[idx] } else { d_full };
        }
        if phys.max_jumps < 0 {
            return d_full;
        }
        let mom = if v_up > 0.0 { discrete_jump_height(v_up, g) } else { 0.0 };
        let raw_rise = mom + f64::from(air_j) * layer.h2_single;
        if layer.max_low_rise > 0
            && raw_rise + 2.0 <= f64::from(layer.max_low_rise)
            && layer.dist_low[idx] != u16::MAX
        {
            layer.dist_low[idx]
        } else if raw_rise + 2.0 <= f64::from(layer.max_air_rise) && layer.dist_air[idx] != u16::MAX {
            layer.dist_air[idx]
        } else if layer.max_single_rise > layer.max_air_rise
            && raw_rise + 2.0 <= f64::from(layer.max_single_rise)
            && layer.dist_single[idx] != u16::MAX
        {
            layer.dist_single[idx]
        } else {
            d_full
        }
    }
}

fn compute_reset_and_avail(
    map: &BruteCollisionMap,
    phys: &BrutePhysicsParams,
    inverted: bool,
    start_pos: Option<(i32, i32)>,
) -> (Vec<u8>, Vec<u8>, u8, u8, u8, u8, f64) {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let rh_u = rh as usize;
    let total = rw_u * rh_u;

    let g = phys.gravity.abs().max(0.05);
    let h1 = discrete_jump_height(phys.first_jump.abs(), g);
    let h2_single = discrete_jump_height(phys.second_jump.abs(), g);
    let extra_jumps = if phys.max_jumps >= 2 { (phys.max_jumps - 1) as f64 } else { 0.0 };
    let h2 = h2_single * extra_jumps;
    let floor_rise: u8 = ((h1 + h2).ceil() as u16 + 5).min(250) as u8;
    let vine_rise: u8 = if map.has_vines {
        ((discrete_jump_height(9.0, g) + h2).ceil() as u16 + 5).min(250) as u8
    } else {
        floor_rise
    };
    let booster_rise: u8 = if map.has_boosters {
        ((discrete_jump_height(phys.booster_vspeed.abs(), g) + h2).ceil() as u16 + 5).min(250) as u8
    } else {
        floor_rise
    };
    let triple_rise: u8 = if map.has_triple_add {
        ((h1 + h2_single * 2.0).ceil() as u16 + 5).min(250) as u8
    } else {
        floor_rise
    };
    let max_rise: u8 = floor_rise.max(vine_rise).max(booster_rise).max(triple_rise);
    let max_air_rise: u8 = if phys.max_jumps >= 2 {
        let base_air = if map.has_triple_add { h2_single * 2.0 } else { h2 };
        (base_air.ceil() as u16 + 4).min(u16::from(max_rise)) as u8
    } else {
        2
    };
    let ref_rise: u8 = (h2_single.max(h1.min(64.0)).ceil() as u16 + 4).min(u16::from(max_rise)) as u8;
    let vine_only_rise: u8 = if map.has_vines {
        (discrete_jump_height(9.0, g).ceil() as u16 + 4).min(u16::from(max_rise)) as u8
    } else {
        0
    };

    let mut reset_mask = vec![RESET_NONE; total];
    let mut best_avail = vec![0u8; total];
    let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); usize::from(max_rise) + 1];

    let floor_dy: i32 = if inverted { -1 } else { 1 };
    let ascend_dy: i32 = -floor_dy;

    let seed_avail = |best_avail: &mut [u8], buckets: &mut [Vec<u32>], x: i32, y: i32, avail: u8| {
        let wx = map.wrap_x(x);
        let wy = map.wrap_y_i32(y);
        if wx < 0 || wx >= rw || wy < 0 || wy >= rh {
            return;
        }
        let idx = (wy as usize) * rw_u + (wx as usize);
        if (map.cells[idx] & (COL_SOLID | COL_KILLER)) != 0 {
            return;
        }
        let clamped_a = avail.min(max_rise);
        if clamped_a > best_avail[idx] {
            best_avail[idx] = clamped_a;
            buckets[usize::from(max_rise - clamped_a)].push(idx as u32);
        }
    };

    for y in 0..rh {
        let ny = y + floor_dy;
        let wy_floor = if map.wrap_v { Some(ny.rem_euclid(rh)) } else if ny >= 0 && ny < rh { Some(ny) } else { None };
        let row_off = (y as usize) * rw_u;
        for x in 0..rw {
            let idx = row_off + (x as usize);
            let col = map.cells[idx];
            if (col & (COL_SOLID | COL_KILLER)) != 0 {
                continue;
            }
            // Note: COL_CATHARSIS_WATER does NOT reset double jump! COL_WATER2 gives ref_rise (Water2 climb) only.
            let on_solid_or_plat = wy_floor
                .is_some_and(|fy| (map.cells[(fy as usize) * rw_u + (x as usize)] & (COL_SOLID | COL_PLATFORM)) != 0);
            let in_reset_water = (col & (COL_WATER1 | COL_WATER3)) != 0;
            let on_vine = map.has_vines && (map.vine_cells[idx] & (VINE_ANY_LEFT | VINE_ANY_RIGHT)) != 0;
            let on_booster = (col & COL_BOOSTER) != 0;
            let on_elev_up = (col & COL_ELEVATOR_UP) != 0;
            let on_triple_add = (col & COL_TRIPLE_ADD) != 0;

            let mut full_seed_a = 0u8;
            if on_solid_or_plat || in_reset_water || on_elev_up {
                full_seed_a = full_seed_a.max(floor_rise);
            }
            if on_booster {
                full_seed_a = full_seed_a.max(booster_rise);
            }
            if on_triple_add {
                full_seed_a = full_seed_a.max(triple_rise);
            }
            if full_seed_a > 0 {
                let seed_a = if on_vine { full_seed_a.max(vine_rise) } else { full_seed_a };
                reset_mask[idx] = RESET_FULL;
                best_avail[idx] = seed_a;
                buckets[usize::from(max_rise - seed_a)].push(idx as u32);
            } else if on_vine {
                reset_mask[idx] = RESET_VINE;
                best_avail[idx] = vine_rise;
                buckets[usize::from(max_rise - vine_rise)].push(idx as u32);
            } else if (col & (COL_WATER2 | COL_WATER_RESET)) != 0 {
                reset_mask[idx] = RESET_REF;
                if ref_rise > best_avail[idx] {
                    best_avail[idx] = ref_rise;
                    buckets[usize::from(max_rise - ref_rise)].push(idx as u32);
                }
            }
        }
    }

    for p in &map.platforms {
        let py0 = if inverted { p.stand_y_upside } else { p.stand_y_normal };
        let py1 = py0 - floor_dy;
        let x0 = p.origin_bbox[0].clamp(0, rw - 1);
        let x1 = p.origin_bbox[2].clamp(0, rw - 1);
        for x in x0..=x1 {
            for py in [py0, py1] {
                let wx = map.wrap_x(x);
                let wy = map.wrap_y_i32(py);
                if wx >= 0 && wx < rw && wy >= 0 && wy < rh {
                    let idx = (wy as usize) * rw_u + (wx as usize);
                    if (map.cells[idx] & (COL_SOLID | COL_KILLER)) == 0 {
                        reset_mask[idx] = RESET_FULL;
                        if max_rise > best_avail[idx] {
                            best_avail[idx] = max_rise;
                            buckets[0].push(idx as u32);
                        }
                    }
                }
            }
        }
    }

    for &[l, t, r, b] in &map.refreshers_origin_bboxes {
        let x0 = l.clamp(0, rw - 1);
        let x1 = r.clamp(0, rw - 1);
        let y0 = t.clamp(0, rh - 1);
        let y1 = b.clamp(0, rh - 1);
        for ry in y0..=y1 {
            for rx in x0..=x1 {
                let idx = (ry as usize) * rw_u + (rx as usize);
                if (map.cells[idx] & (COL_SOLID | COL_KILLER)) == 0 {
                    if reset_mask[idx] == RESET_NONE {
                        reset_mask[idx] = RESET_REF;
                    }
                    if ref_rise > best_avail[idx] {
                        best_avail[idx] = ref_rise;
                        buckets[usize::from(max_rise - ref_rise)].push(idx as u32);
                    }
                }
            }
        }
    }

    if let Some((sx, sy)) = start_pos {
        seed_avail(&mut best_avail, &mut buckets, sx, sy, max_rise);
    }

    const MOVES: [(i32, i32); 5] = [(0, 1), (-1, 1), (1, 1), (-1, 0), (1, 0)];

    for bi in 0..buckets.len() {
        let cur_a = max_rise - (bi as u8);
        if cur_a == 0 {
            break;
        }
        let bucket = std::mem::take(&mut buckets[bi]);
        let next_a = cur_a - 1;
        let next_bi = usize::from(max_rise - next_a);
        for cur_u32 in bucket {
            let cur_idx = cur_u32 as usize;
            if best_avail[cur_idx] != cur_a {
                continue;
            }
            let cx = (cur_idx % rw_u) as i32;
            let cy = (cur_idx / rw_u) as i32;
            for &(dx, raw_dy) in &MOVES {
                let dy = if raw_dy != 0 { ascend_dy } else { 0 };
                let nx = cx + dx;
                let ny = cy + dy;
                let wx = if map.wrap_h { nx.rem_euclid(rw) } else if nx >= 0 && nx < rw { nx } else { continue };
                let wy = if map.wrap_v { ny.rem_euclid(rh) } else if ny >= 0 && ny < rh { ny } else { continue };
                let nidx = (wy as usize) * rw_u + (wx as usize);
                if (map.cells[nidx] & (COL_SOLID | COL_KILLER)) != 0 {
                    continue;
                }
                if dx != 0 && dy != 0 {
                    let h_idx = (cy as usize) * rw_u + (wx as usize);
                    let v_idx = (wy as usize) * rw_u + (cx as usize);
                    if (map.cells[h_idx] & COL_SOLID) != 0 && (map.cells[v_idx] & COL_SOLID) != 0 {
                        continue;
                    }
                }
                if next_a > best_avail[nidx] {
                    best_avail[nidx] = next_a;
                    if next_a > 0 {
                        buckets[next_bi].push(nidx as u32);
                    }
                }
            }
        }
    }

    (reset_mask, best_avail, max_rise, max_air_rise, ref_rise, vine_only_rise, h2_single)
}

#[inline]
fn sample_row_masks(map: &BruteCollisionMap, row_y: i32, px: i32, mh: i32, width_mask: u32) -> (u32, u32) {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    if !map.wrap_v && (row_y < 0 || row_y >= rh) {
        return (0, width_mask);
    }
    let wy = if map.wrap_v { row_y.rem_euclid(rh) } else { row_y };
    let row_off = (wy as usize) * rw_u;
    let mut safe = 0u32;
    let mut solid = 0u32;
    for i in 0..(2 * mh + 1) {
        let bit = 1u32 << (i as u32);
        let nx = px + (i - mh);
        if !map.wrap_h && (nx < 0 || nx >= rw) {
            solid |= bit;
            continue;
        }
        let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
        let col = map.cells[row_off + (wx as usize)];
        if (col & COL_SOLID) != 0 {
            solid |= bit;
        } else if (col & COL_KILLER) == 0 {
            safe |= bit;
        }
    }
    (safe, solid)
}

#[inline(always)]
fn advance_row_mask(prev_reach: u32, prev_solid: u32, cur_allow: u32, cur_solid: u32, mh: i32, width_mask: u32) -> u32 {
    let diag_r = ((prev_reach << 1) & width_mask) & !(prev_solid & ((cur_solid << 1) & width_mask));
    let diag_l = (prev_reach >> 1) & !(prev_solid & (cur_solid >> 1));
    let mut next_r = (prev_reach | diag_r | diag_l) & cur_allow;
    if next_r != 0 {
        for _ in 0..mh {
            let slid = ((next_r << 1) | (next_r >> 1)) & width_mask;
            let expanded = (next_r | slid) & cur_allow;
            if expanded == next_r {
                break;
            }
            next_r = expanded;
        }
    }
    next_r
}

#[inline]
fn horizontal_row_reach(safe0: u32, mh: i32) -> u32 {
    let mid = mh as u32;
    let mut row0 = 1u32 << mid;
    for dx in 1..=mh {
        let bit = 1u32 << (mid + dx as u32);
        if (safe0 & bit) == 0 {
            break;
        }
        row0 |= bit;
    }
    for dx in 1..=mh {
        let bit = 1u32 << (mid - dx as u32);
        if (safe0 & bit) == 0 {
            break;
        }
        row0 |= bit;
    }
    row0
}

fn build_vine_launch_dst(map: &BruteCollisionMap, inverted: bool) -> Vec<u8> {
    if !map.has_vines {
        return Vec::new();
    }
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let mut dst = vec![0u8; rw_u * (rh as usize)];
    let (dy0, dy1) = if !inverted { (-10i32, 0i32) } else { (0i32, 10i32) };
    for vy in 0..rh {
        let v_off = (vy as usize) * rw_u;
        for vx in 0..rw {
            let vb = map.vine_cells[v_off + (vx as usize)];
            if (vb & (VINE_ANY_LEFT | VINE_ANY_RIGHT)) == 0 {
                continue;
            }
            if (vb & VINE_ANY_LEFT) != 0 {
                for dy in dy0..=dy1 {
                    let wy = if map.wrap_v {
                        (vy + dy).rem_euclid(rh)
                    } else if vy + dy >= 0 && vy + dy < rh {
                        vy + dy
                    } else {
                        continue;
                    };
                    let d_off = (wy as usize) * rw_u;
                    for dx in 1..=15 {
                        let wx = if map.wrap_h {
                            (vx + dx).rem_euclid(rw)
                        } else if vx + dx >= 0 && vx + dx < rw {
                            vx + dx
                        } else {
                            break;
                        };
                        dst[d_off + (wx as usize)] |= 1;
                    }
                }
            }
            if (vb & VINE_ANY_RIGHT) != 0 {
                for dy in dy0..=dy1 {
                    let wy = if map.wrap_v {
                        (vy + dy).rem_euclid(rh)
                    } else if vy + dy >= 0 && vy + dy < rh {
                        vy + dy
                    } else {
                        continue;
                    };
                    let d_off = (wy as usize) * rw_u;
                    for dx in 1..=15 {
                        let wx = if map.wrap_h {
                            (vx - dx).rem_euclid(rw)
                        } else if vx - dx >= 0 && vx - dx < rw {
                            vx - dx
                        } else {
                            break;
                        };
                        dst[d_off + (wx as usize)] |= 2;
                    }
                }
            }
        }
    }
    dst
}

fn fill_distance_box_free(
    map: &BruteCollisionMap,
    seeds: &[(i32, i32)],
    max_h: i32,
    up_bound: i32,
    down_bound: i32,
    inverted: bool,
    dead_zones: &[DeadZone],
) -> Vec<u16> {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let total = rw_u * (rh as usize);

    let vine_launch_dst = build_vine_launch_dst(map, inverted);
    let mh = max_h.clamp(1, 15);
    let mid = mh as u32;
    let width = (2 * mh + 1) as u32;
    let width_mask: u32 = ((1u64 << width) - 1) as u32;

    let mut dist = vec![u16::MAX; total];

    let expand_box = |cur_idx: usize, emit: &mut dyn FnMut(u32, i32, i32)| {
        let px = (cur_idx % rw_u) as i32;
        let py = (cur_idx / rw_u) as i32;
        let (safe0, solid0) = sample_row_masks(map, py, px, mh, width_mask);
        let row0 = horizontal_row_reach(safe0, mh);
        emit(row0 & !(1u32 << mid), py, px);

        for dir in [-1i32, 1i32] {
            let bound = if dir < 0 { up_bound } else { down_bound };
            let mut reach = row0;
            let mut prev_solid = solid0;
            for step in 1..=bound {
                let wy = py + dir * step;
                let (safe_y, solid_y) = sample_row_masks(map, wy, px, mh, width_mask);
                reach = advance_row_mask(reach, prev_solid, safe_y, solid_y, mh, width_mask);
                if reach == 0 {
                    break;
                }
                emit(reach, wy, px);
                prev_solid = solid_y;
            }
        }

        if !vine_launch_dst.is_empty() {
            let vmask = vine_launch_dst[cur_idx];
            if vmask != 0 {
                let dy_sign = if inverted { -1i32 } else { 1i32 };
                let mut emit_vine = |req_vine_bit: u8, dx_sign: i32| {
                    for dy_abs in 0..=10 {
                        let ny = py + dy_sign * dy_abs;
                        if !map.wrap_v && (ny < 0 || ny >= rh) {
                            continue;
                        }
                        let wy = if map.wrap_v { ny.rem_euclid(rh) } else { ny };
                        let row_off = (wy as usize) * rw_u;
                        for dx in 1..=15 {
                            let nx = px + dx_sign * dx;
                            if !map.wrap_h && (nx < 0 || nx >= rw) {
                                break;
                            }
                            let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                            let nidx = row_off + (wx as usize);
                            if (map.vine_cells[nidx] & req_vine_bit) != 0
                                && (map.cells[nidx] & (COL_SOLID | COL_KILLER)) == 0
                            {
                                emit(1u32 << mid, wy, wx);
                            }
                        }
                    }
                };
                if (vmask & 1) != 0 {
                    emit_vine(VINE_ANY_LEFT, -1);
                }
                if (vmask & 2) != 0 {
                    emit_vine(VINE_ANY_RIGHT, 1);
                }
            }
        }
    };

    if dead_zones.is_empty() {
        let mut frontier = Vec::with_capacity(seeds.len().max(256));
        let mut next_frontier = Vec::with_capacity(1024);

        for &(sx, sy) in seeds {
            if sx < 0 || sx >= rw || sy < 0 || sy >= rh {
                continue;
            }
            let idx = (sy as usize) * rw_u + (sx as usize);
            if dist[idx] != 0 {
                dist[idx] = 0;
                frontier.push(idx as u32);
            }
        }

        let mut cur_d = 0u16;
        while !frontier.is_empty() && cur_d < u16::MAX - 2 {
            let nd = cur_d + 1;
            next_frontier.clear();
            for &cur_u32 in &frontier {
                let mut emit = |mask: u32, row_y: i32, px: i32| {
                    if mask == 0 {
                        return;
                    }
                    let wy = if map.wrap_v { row_y.rem_euclid(rh) } else { row_y };
                    let row_off = (wy as usize) * rw_u;
                    let mut m = mask;
                    while m != 0 {
                        let b = m.trailing_zeros() as i32;
                        m &= m - 1;
                        let nx = px + (b - mh);
                        let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                        let nidx = row_off + (wx as usize);
                        if dist[nidx] == u16::MAX {
                            dist[nidx] = nd;
                            next_frontier.push(nidx as u32);
                        }
                    }
                };
                expand_box(cur_u32 as usize, &mut emit);
            }
            std::mem::swap(&mut frontier, &mut next_frontier);
            cur_d = nd;
        }
    } else {
        const DIAL_BUCKETS: usize = 256;
        let mut dead_mask = vec![0u8; total];
        for dz in dead_zones {
            let [x0, y0, x1, y1] = dz.bbox;
            let mark = if dz.hard { 2u8 } else { 1u8 };
            for py in y0.clamp(0, rh - 1)..=y1.clamp(0, rh - 1) {
                let off = (py as usize) * rw_u;
                for px in x0.clamp(0, rw - 1)..=x1.clamp(0, rw - 1) {
                    let idx = off + (px as usize);
                    dead_mask[idx] = dead_mask[idx].max(mark);
                }
            }
        }
        let mut queued = vec![u16::MAX; total];
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); DIAL_BUCKETS];
        let mut remaining = 0usize;
        for &(sx, sy) in seeds {
            if sx < 0 || sx >= rw || sy < 0 || sy >= rh {
                continue;
            }
            let idx = (sy as usize) * rw_u + (sx as usize);
            if queued[idx] != 0 {
                queued[idx] = 0;
                buckets[0].push(idx as u32);
                remaining += 1;
            }
        }
        let mut cur_d = 0u16;
        let mut bucket_buf = Vec::with_capacity(1024);
        while remaining > 0 && cur_d < u16::MAX - 400 {
            let b = (cur_d as usize) & (DIAL_BUCKETS - 1);
            if buckets[b].is_empty() {
                cur_d += 1;
                continue;
            }
            std::mem::swap(&mut bucket_buf, &mut buckets[b]);
            remaining -= bucket_buf.len();
            let base_d = cur_d + 1;
            for &cur_u32 in &bucket_buf {
                let cur_idx = cur_u32 as usize;
                if dist[cur_idx] != u16::MAX {
                    continue;
                }
                dist[cur_idx] = cur_d;
                let mut emit = |mask: u32, row_y: i32, px: i32| {
                    if mask == 0 {
                        return;
                    }
                    let wy = if map.wrap_v { row_y.rem_euclid(rh) } else { row_y };
                    let row_off = (wy as usize) * rw_u;
                    let mut m = mask;
                    while m != 0 {
                        let bit = m.trailing_zeros() as i32;
                        m &= m - 1;
                        let nx = px + (bit - mh);
                        let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                        let nidx = row_off + (wx as usize);
                        if dist[nidx] != u16::MAX || dead_mask[nidx] == 2 {
                            continue;
                        }
                        let pen = if dead_mask[nidx] == 1 {
                            if dead_mask[cur_idx] == 0 {
                                DEAD_ZONE_STEP_PENALTY
                            } else {
                                4
                            }
                        } else {
                            0
                        };
                        let nd = base_d.saturating_add(pen);
                        if nd < u16::MAX - 400 && nd < queued[nidx] {
                            queued[nidx] = nd;
                            buckets[(nd as usize) & (DIAL_BUCKETS - 1)].push(nidx as u32);
                            remaining += 1;
                        }
                    }
                };
                expand_box(cur_idx, &mut emit);
            }
            bucket_buf.clear();
            cur_d += 1;
        }
        if dead_zones.iter().any(|dz| dz.hard) && dist.iter().any(|&v| v != u16::MAX && v > 0) {
            fill_hard_dead_zone_interiors(map, &dead_mask, dead_zones, &mut dist, None, None, None, None);
        }
    }

    dist
}

#[allow(clippy::too_many_arguments)]
fn fill_distance_gravity_exact(
    map: &BruteCollisionMap,
    phys: &BrutePhysicsParams,
    seeds: &[(i32, i32)],
    max_h: i32,
    up_bound: i32,
    down_bound: i32,
    inverted: bool,
    start_pos: Option<(i32, i32)>,
    dead_zones: &[DeadZone],
) -> BruteHeuristicLayer {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let total = rw_u * (rh as usize);

    let (reset_mask, avail_from_floor, max_rise, max_air_rise, ref_rise, vine_only_rise, h2_single) =
        compute_reset_and_avail(map, phys, inverted, start_pos);
    let max_low_rise: u8 = (max_air_rise / 2).min(28);
    let max_single_rise: u8 = if vine_only_rise > max_air_rise { vine_only_rise } else { 0 };
    let vine_launch_dst = build_vine_launch_dst(map, inverted);

    let mh = max_h.clamp(1, 15);
    let mid = mh as u32;
    let width = (2 * mh + 1) as u32;
    let width_mask: u32 = ((1u64 << width) - 1) as u32;

    let mut dist_full = vec![u16::MAX; total];
    let mut dist_air = vec![u16::MAX; total];
    let mut dist_low = vec![u16::MAX; total];
    let mut dist_single = if max_single_rise > 0 { vec![u16::MAX; total] } else { Vec::new() };
    let mut dist_fall = vec![u16::MAX; total];
    let mut best_used = vec![u8::MAX; total];

    let expand_cell = |cur_idx: usize,
                       cur_used: u8,
                       emit: &mut dyn FnMut(u32, i32, i32, u8)| {
        let px = (cur_idx % rw_u) as i32;
        let py = (cur_idx / rw_u) as i32;

        let (safe0, solid0) = sample_row_masks(map, py, px, mh, width_mask);
        let row0 = horizontal_row_reach(safe0, mh);
        emit(row0 & !(1u32 << mid), py, px, cur_used);

        // dir=-1 sweeps UP (wy = py - step): backward-UP == forward FALLING (normal) or RISING (inverted)
        // dir=+1 sweeps DOWN (wy = py + step): backward-DOWN == forward RISING (normal) or FALLING (inverted)
        for (dir, bound, is_rising) in [(-1i32, up_bound, inverted), (1i32, down_bound, !inverted)] {
            if !is_rising {
                if cur_used <= max_air_rise {
                    let mut reach = row0;
                    let mut prev_solid = solid0;
                    for step in 1..=bound {
                        let wy = py + dir * step;
                        let (safe_y, solid_y) = sample_row_masks(map, wy, px, mh, width_mask);
                        reach = advance_row_mask(reach, prev_solid, safe_y, solid_y, mh, width_mask);
                        if reach == 0 {
                            break;
                        }
                        emit(reach, wy, px, cur_used);
                        prev_solid = solid_y;
                    }
                }
            } else {
                let max_step = (i32::from(max_rise) - i32::from(cur_used)).min(bound);
                if max_step >= 1 {
                    let mut reach = row0;
                    let mut prev_solid = solid0;
                    for step in 1..=max_step {
                        let wy = py + dir * step;
                        let (safe_y, solid_y) = sample_row_masks(map, wy, px, mh, width_mask);
                        reach = advance_row_mask(reach, prev_solid, safe_y, solid_y, mh, width_mask);
                        if reach == 0 {
                            break;
                        }
                        emit(reach, wy, px, cur_used + (step as u8));
                        prev_solid = solid_y;
                    }
                }
            }
        }

        if !vine_launch_dst.is_empty() {
            let vmask = vine_launch_dst[cur_idx];
            if vmask != 0 {
                let dy_sign = if inverted { -1i32 } else { 1i32 };
                let mut emit_vine = |req_vine_bit: u8, dx_sign: i32| {
                    for dy_abs in 0..=10 {
                        let ny = py + dy_sign * dy_abs;
                        if !map.wrap_v && (ny < 0 || ny >= rh) {
                            continue;
                        }
                        let wy = if map.wrap_v { ny.rem_euclid(rh) } else { ny };
                        let row_off = (wy as usize) * rw_u;
                        for dx in 1..=15 {
                            let nx = px + dx_sign * dx;
                            if !map.wrap_h && (nx < 0 || nx >= rw) {
                                break;
                            }
                            let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                            let nidx = row_off + (wx as usize);
                            if (map.vine_cells[nidx] & req_vine_bit) != 0
                                && (map.cells[nidx] & (COL_SOLID | COL_KILLER)) == 0
                            {
                                emit(1u32 << mid, wy, wx, cur_used);
                            }
                        }
                    }
                };
                if (vmask & 1) != 0 {
                    emit_vine(VINE_ANY_LEFT, -1);
                }
                if (vmask & 2) != 0 {
                    emit_vine(VINE_ANY_RIGHT, 1);
                }
            }
        }
    };

    if dead_zones.is_empty() {
        let mut frontier: Vec<u32> = Vec::with_capacity(seeds.len().max(256));
        let mut next_frontier: Vec<u32> = Vec::with_capacity(1024);

        for &(sx, sy) in seeds {
            if sx < 0 || sx >= rw || sy < 0 || sy >= rh {
                continue;
            }
            let idx = (sy as usize) * rw_u + (sx as usize);
            if dist_full[idx] != 0 {
                dist_full[idx] = 0;
                dist_air[idx] = 0;
                dist_low[idx] = 0;
                if max_single_rise > 0 {
                    dist_single[idx] = 0;
                }
                dist_fall[idx] = 0;
                best_used[idx] = 0;
                frontier.push((idx as u32) << 8);
            }
        }

        let mut cur_d = 0u16;
        while !frontier.is_empty() && cur_d < u16::MAX - 2 {
            let nd = cur_d + 1;
            next_frontier.clear();
            for &packed in &frontier {
                let cur_idx = (packed >> 8) as usize;
                let cur_used = (packed & 0xFF) as u8;
                if cur_used > best_used[cur_idx] {
                    continue;
                }
                let mut emit = |mask: u32, row_y: i32, px: i32, raw_used: u8| {
                    if mask == 0 {
                        return;
                    }
                    let wy = if map.wrap_v { row_y.rem_euclid(rh) } else { row_y };
                    let row_off = (wy as usize) * rw_u;
                    let mut m = mask;
                    while m != 0 {
                        let b = m.trailing_zeros() as i32;
                        m &= m - 1;
                        let nx = px + (b - mh);
                        let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                        let nidx = row_off + (wx as usize);
                        let max_a = avail_from_floor[nidx].max(max_air_rise);
                        if raw_used > max_a {
                            continue;
                        }
                        let rkind = reset_mask[nidx];
                        let eff_used = if rkind == RESET_FULL || (rkind == RESET_REF && raw_used <= ref_rise) {
                            0u8
                        } else if rkind == RESET_VINE {
                            raw_used.saturating_sub(vine_only_rise)
                        } else {
                            raw_used
                        };
                        if nd < dist_full[nidx] {
                            dist_full[nidx] = nd;
                        }
                        if eff_used <= max_air_rise && nd < dist_air[nidx] {
                            dist_air[nidx] = nd;
                        }
                        if eff_used <= max_low_rise && nd < dist_low[nidx] {
                            dist_low[nidx] = nd;
                        }
                        if max_single_rise > 0 && eff_used <= max_single_rise && nd < dist_single[nidx] {
                            dist_single[nidx] = nd;
                        }
                        if eff_used == 0 && nd < dist_fall[nidx] {
                            dist_fall[nidx] = nd;
                        }
                        let prev_u = best_used[nidx];
                        let should_push = prev_u == u8::MAX
                            || (eff_used == 0 && prev_u > 0)
                            || (eff_used <= max_low_rise && prev_u > max_low_rise)
                            || (eff_used <= max_air_rise && prev_u > max_air_rise)
                            || (max_single_rise > 0 && eff_used <= max_single_rise && prev_u > max_single_rise)
                            || eff_used.saturating_add(3) <= prev_u;
                        if should_push {
                            best_used[nidx] = eff_used;
                            next_frontier.push(((nidx as u32) << 8) | u32::from(eff_used));
                        }
                    }
                };
                expand_cell(cur_idx, cur_used, &mut emit);
            }
            std::mem::swap(&mut frontier, &mut next_frontier);
            cur_d = nd;
        }
    } else {
        // 256-bucket Dial's Dijkstra settling dist_* and best_used at pop time so
        // hard-blocked / penalized dead-zone routes yield cleanly to lower-cost detours.
        const DIAL_BUCKETS: usize = 256;
        let low_top_rank = if max_low_rise == 0 { 0u8 } else { 1 + (max_low_rise - 1) / 3 };
        let air_top_rank = if max_air_rise <= max_low_rise {
            low_top_rank
        } else {
            low_top_rank + 1 + (max_air_rise - max_low_rise - 1) / 3
        };
        let single_top_rank = if max_single_rise <= max_air_rise {
            air_top_rank
        } else {
            air_top_rank + 1 + (max_single_rise - max_air_rise - 1) / 3
        };
        let used_rank = |u: u8| -> u8 {
            if u == 0 {
                0
            } else if u <= max_low_rise {
                1 + (u - 1) / 3
            } else if u <= max_air_rise {
                low_top_rank + 1 + (u - max_low_rise - 1) / 3
            } else if max_single_rise > max_air_rise && u <= max_single_rise {
                air_top_rank + 1 + (u - max_air_rise - 1) / 3
            } else {
                let base_u = if max_single_rise > max_air_rise { max_single_rise } else { max_air_rise };
                single_top_rank + 1 + (u - base_u - 1) / 3
            }
        };

        let mut dead_mask = vec![0u8; total];
        for dz in dead_zones {
            let [x0, y0, x1, y1] = dz.bbox;
            let mark = if dz.hard { 2u8 } else { 1u8 };
            for py in y0.clamp(0, rh - 1)..=y1.clamp(0, rh - 1) {
                let off = (py as usize) * rw_u;
                for px in x0.clamp(0, rw - 1)..=x1.clamp(0, rw - 1) {
                    let idx = off + (px as usize);
                    dead_mask[idx] = dead_mask[idx].max(mark);
                }
            }
        }

        let mut queued = vec![(u16::MAX, u8::MAX); total];
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); DIAL_BUCKETS];
        let mut remaining = 0usize;

        for &(sx, sy) in seeds {
            if sx < 0 || sx >= rw || sy < 0 || sy >= rh {
                continue;
            }
            let idx = (sy as usize) * rw_u + (sx as usize);
            if queued[idx].0 != 0 {
                queued[idx] = (0, 0);
                buckets[0].push((idx as u32) << 8);
                remaining += 1;
            }
        }

        let mut cur_d = 0u16;
        let mut bucket_buf = Vec::with_capacity(1024);
        while remaining > 0 && cur_d < u16::MAX - 400 {
            let b = (cur_d as usize) & (DIAL_BUCKETS - 1);
            if buckets[b].is_empty() {
                cur_d += 1;
                continue;
            }
            std::mem::swap(&mut bucket_buf, &mut buckets[b]);
            remaining -= bucket_buf.len();
            let base_d = cur_d + 1;

            for &packed in &bucket_buf {
                let cur_idx = (packed >> 8) as usize;
                let cur_used = (packed & 0xFF) as u8;
                let cur_rank = used_rank(cur_used);
                let prev_u = best_used[cur_idx];
                if prev_u != u8::MAX && cur_rank >= used_rank(prev_u) {
                    continue;
                }
                best_used[cur_idx] = cur_used;
                if cur_d < dist_full[cur_idx] {
                    dist_full[cur_idx] = cur_d;
                }
                if cur_used <= max_air_rise && cur_d < dist_air[cur_idx] {
                    dist_air[cur_idx] = cur_d;
                }
                if cur_used <= max_low_rise && cur_d < dist_low[cur_idx] {
                    dist_low[cur_idx] = cur_d;
                }
                if max_single_rise > 0 && cur_used <= max_single_rise && cur_d < dist_single[cur_idx] {
                    dist_single[cur_idx] = cur_d;
                }
                if cur_used == 0 && cur_d < dist_fall[cur_idx] {
                    dist_fall[cur_idx] = cur_d;
                }

                let mut emit = |mask: u32, row_y: i32, px: i32, raw_used: u8| {
                    if mask == 0 {
                        return;
                    }
                    let wy = if map.wrap_v { row_y.rem_euclid(rh) } else { row_y };
                    let row_off = (wy as usize) * rw_u;
                    let mut m = mask;
                    while m != 0 {
                        let bit = m.trailing_zeros() as i32;
                        m &= m - 1;
                        let nx = px + (bit - mh);
                        let wx = if map.wrap_h { nx.rem_euclid(rw) } else { nx };
                        let nidx = row_off + (wx as usize);
                        let max_a = avail_from_floor[nidx].max(max_air_rise);
                        if raw_used > max_a {
                            continue;
                        }
                        let rkind = reset_mask[nidx];
                        let eff_used = if rkind == RESET_FULL || (rkind == RESET_REF && raw_used <= ref_rise) {
                            0u8
                        } else if rkind == RESET_VINE {
                            raw_used.saturating_sub(vine_only_rise)
                        } else {
                            raw_used
                        };
                        if dead_mask[nidx] == 2 {
                            continue;
                        }
                        let pen = if dead_mask[nidx] == 1 {
                            if dead_mask[cur_idx] == 0 {
                                DEAD_ZONE_STEP_PENALTY
                            } else {
                                4
                            }
                        } else {
                            0
                        };
                        let nd = base_d.saturating_add(pen);
                        if nd >= u16::MAX - 400 {
                            continue;
                        }
                        let n_rank = used_rank(eff_used);
                        let bu = best_used[nidx];
                        if bu != u8::MAX && n_rank >= used_rank(bu) {
                            continue;
                        }
                        let (qd, q_rank) = queued[nidx];
                        if nd >= qd && n_rank >= q_rank {
                            continue;
                        }
                        queued[nidx] = (nd, n_rank);
                        buckets[(nd as usize) & (DIAL_BUCKETS - 1)].push(((nidx as u32) << 8) | u32::from(eff_used));
                        remaining += 1;
                    }
                };
                expand_cell(cur_idx, cur_used, &mut emit);
            }
            bucket_buf.clear();
            cur_d += 1;
        }
        if dead_zones.iter().any(|dz| dz.hard)
            && (start_pos.is_none() || BruteHeuristic::is_start_reachable(&dist_full, map, start_pos))
        {
            fill_hard_dead_zone_interiors(
                map,
                &dead_mask,
                dead_zones,
                &mut dist_full,
                Some(&mut dist_air),
                Some(&mut dist_low),
                if dist_single.is_empty() { None } else { Some(&mut dist_single) },
                Some(&mut dist_fall),
            );
        }
    }

    let top_row_dist = build_top_row_dist(map, &dist_full, max_h);
    BruteHeuristicLayer {
        dist_full,
        dist_air,
        dist_low,
        dist_single,
        dist_fall,
        reset_mask,
        top_row_dist,
        max_air_rise,
        max_low_rise,
        max_single_rise,
        h2_single,
        has_gravity_tiers: true,
    }
}

fn fill_hard_dead_zone_interiors(
    map: &BruteCollisionMap,
    dead_mask: &[u8],
    dead_zones: &[DeadZone],
    dist_full: &mut [u16],
    mut dist_air: Option<&mut [u16]>,
    mut dist_low: Option<&mut [u16]>,
    mut dist_single: Option<&mut [u16]>,
    mut dist_fall: Option<&mut [u16]>,
) {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let mut q = Vec::with_capacity(256);
    const DIRS: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

    for dz in dead_zones {
        if !dz.hard {
            continue;
        }
        let x0 = dz.bbox[0].clamp(0, rw - 1);
        let y0 = dz.bbox[1].clamp(0, rh - 1);
        let x1 = dz.bbox[2].clamp(0, rw - 1);
        let y1 = dz.bbox[3].clamp(0, rh - 1);
        let mut zone_max_adj = 0u16;
        let mut found_adj = false;

        for py in y0..=y1 {
            let row_off = (py as usize) * rw_u;
            for px in x0..=x1 {
                let idx = row_off + (px as usize);
                if dead_mask[idx] != 2 || (map.cells[idx] & (COL_SOLID | COL_KILLER)) != 0 {
                    continue;
                }
                for (dx, dy) in DIRS {
                    let nx = px + dx;
                    let ny = py + dy;
                    let wx = if map.wrap_h { nx.rem_euclid(rw) } else if nx >= 0 && nx < rw { nx } else { continue };
                    let wy = if map.wrap_v { ny.rem_euclid(rh) } else if ny >= 0 && ny < rh { ny } else { continue };
                    let aidx = (wy as usize) * rw_u + (wx as usize);
                    if dead_mask[aidx] != 2 {
                        let d = dist_full[aidx];
                        if d != u16::MAX {
                            found_adj = true;
                            zone_max_adj = zone_max_adj.max(d);
                        }
                    }
                }
            }
        }
        if !found_adj {
            continue;
        }

        let base = zone_max_adj.saturating_add(20).min(u16::MAX - 500);
        q.clear();
        for py in y0..=y1 {
            let row_off = (py as usize) * rw_u;
            for px in x0..=x1 {
                let idx = row_off + (px as usize);
                if dead_mask[idx] != 2 || dist_full[idx] != u16::MAX || (map.cells[idx] & (COL_SOLID | COL_KILLER)) != 0
                {
                    continue;
                }
                let touches_outer = DIRS.iter().any(|&(dx, dy)| {
                    let nx = px + dx;
                    let ny = py + dy;
                    let wx = if map.wrap_h {
                        nx.rem_euclid(rw)
                    } else if nx >= 0 && nx < rw {
                        nx
                    } else {
                        return false;
                    };
                    let wy = if map.wrap_v {
                        ny.rem_euclid(rh)
                    } else if ny >= 0 && ny < rh {
                        ny
                    } else {
                        return false;
                    };
                    let aidx = (wy as usize) * rw_u + (wx as usize);
                    dead_mask[aidx] != 2 && dist_full[aidx] != u16::MAX
                });
                if touches_outer {
                    dist_full[idx] = base;
                    if let Some(da) = dist_air.as_deref_mut() {
                        da[idx] = da[idx].min(base);
                    }
                    if let Some(dl) = dist_low.as_deref_mut() {
                        dl[idx] = dl[idx].min(base);
                    }
                    if let Some(ds) = dist_single.as_deref_mut() {
                        ds[idx] = ds[idx].min(base);
                    }
                    if let Some(df) = dist_fall.as_deref_mut() {
                        df[idx] = df[idx].min(base);
                    }
                    q.push(idx);
                }
            }
        }

        let mut head = 0usize;
        while head < q.len() {
            let cur_idx = q[head];
            head += 1;
            let cx = (cur_idx % rw_u) as i32;
            let cy = (cur_idx / rw_u) as i32;
            let nd = dist_full[cur_idx].saturating_add(1).min(u16::MAX - 500);
            for (dx, dy) in DIRS {
                let nx = cx + dx;
                let ny = cy + dy;
                let wx = if map.wrap_h { nx.rem_euclid(rw) } else if nx >= 0 && nx < rw { nx } else { continue };
                let wy = if map.wrap_v { ny.rem_euclid(rh) } else if ny >= 0 && ny < rh { ny } else { continue };
                let nidx = (wy as usize) * rw_u + (wx as usize);
                if dead_mask[nidx] != 2 || (map.cells[nidx] & (COL_SOLID | COL_KILLER)) != 0 {
                    continue;
                }
                if nd < dist_full[nidx] {
                    dist_full[nidx] = nd;
                    if let Some(da) = dist_air.as_deref_mut() {
                        da[nidx] = da[nidx].min(nd);
                    }
                    if let Some(dl) = dist_low.as_deref_mut() {
                        dl[nidx] = dl[nidx].min(nd);
                    }
                    if let Some(ds) = dist_single.as_deref_mut() {
                        ds[nidx] = ds[nidx].min(nd);
                    }
                    if let Some(df) = dist_fall.as_deref_mut() {
                        df[nidx] = df[nidx].min(nd);
                    }
                    q.push(nidx);
                }
            }
        }
    }
}

fn fill_distance(
    map: &BruteCollisionMap,
    seeds: &[(i32, i32)],
    max_h: i32,
    up_bound: i32,
    down_bound: i32,
) -> Vec<u16> {
    let rw = map.rw;
    let rh = map.rh;
    let rw_u = rw as usize;
    let total = rw_u * (rh as usize);
    let mut cells = vec![u16::MAX; total];
    let mut frontier = Vec::with_capacity(seeds.len().max(256));
    let mut next_frontier = Vec::with_capacity(1024);

    for &(sx, sy) in seeds {
        let idx = (sy as usize) * rw_u + (sx as usize);
        if cells[idx] != 0 {
            cells[idx] = 0;
            frontier.push((sx, sy));
        }
    }

    let mut dist = 1u16;
    while !frontier.is_empty() && dist < u16::MAX {
        next_frontier.clear();
        for &(px, py) in &frontier {
            let min_y = if map.wrap_v { py - up_bound } else { (py - up_bound).max(0) };
            let max_y = if map.wrap_v { py + down_bound } else { (py + down_bound).min(rh - 1) };
            let min_x = if map.wrap_h { px - max_h } else { (px - max_h).max(0) };
            let max_x = if map.wrap_h { px + max_h } else { (px + max_h).min(rw - 1) };

            for y in min_y..=max_y {
                let wy = if map.wrap_v { y.rem_euclid(rh) } else { y };
                let row_off = (wy as usize) * rw_u;
                for x in min_x..=max_x {
                    let wx = if map.wrap_h { x.rem_euclid(rw) } else { x };
                    let idx = row_off + (wx as usize);
                    if cells[idx] != u16::MAX {
                        continue;
                    }
                    if (map.cells[idx] & (COL_SOLID | COL_KILLER)) != 0 {
                        continue;
                    }
                    cells[idx] = dist;
                    next_frontier.push((wx, wy));
                }
            }
        }
        std::mem::swap(&mut frontier, &mut next_frontier);
        dist = dist.saturating_add(1);
    }
    cells
}

// ============================================================================
// Memory-Compact VisitedStateSet (Bitplane + Overflow), PathLinkStore, BucketOpenSet
// ============================================================================

#[derive(Clone, Default)]
pub(super) struct FxBuildHasher;

pub(super) struct FxStateHasher {
    state: u64,
}

impl std::hash::BuildHasher for FxBuildHasher {
    type Hasher = FxStateHasher;
    #[inline(always)]
    fn build_hasher(&self) -> Self::Hasher {
        FxStateHasher { state: 0 }
    }
}

impl std::hash::Hasher for FxStateHasher {
    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        const K: u64 = 0x517cc1b727220a95;
        self.state = (self.state.rotate_left(5) ^ i).wrapping_mul(K);
    }

    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        self.write_u64(u64::from(i));
    }

    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i + 8 <= bytes.len() {
            let w = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
            self.write_u64(w);
            i += 8;
        }
        if i + 4 <= bytes.len() {
            let w = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
            self.write_u32(w);
            i += 4;
        }
        while i < bytes.len() {
            self.write_u64(u64::from(bytes[i]));
            i += 1;
        }
    }

    #[inline(always)]
    fn finish(&self) -> u64 {
        self.state
    }
}

pub(super) struct VisitedStateSet {
    rw: i32,
    q_height: i32,
    min_qv: i32,
    vspeed_count: usize,
    max_jumps_dim: usize,
    words_per_plane: usize,
    eps: i32,
    has_vines: bool,
    allow_cactus: bool,
    can_use_bitmap: bool,
    planes: Vec<Option<Box<[u64]>>>,
    allocated_planes: usize,
    pub(super) bitmap_bytes: usize,
    pub(super) overflow: HashSet<(u64, u64), FxBuildHasher>,
    pub(super) count: usize,
}

impl VisitedStateSet {
    pub(super) fn new(map: &BruteCollisionMap, phys: &BrutePhysicsParams, eps: i32) -> Self {
        let q_height = (map.rh - 1) * eps + 1;
        let min_qv = -((phys.max_vspeed + phys.gravity + 2.0) * f64::from(eps)).ceil() as i32;
        let max_qv = ((phys.max_vspeed + phys.gravity + 2.0) * f64::from(eps)).ceil() as i32;
        let vspeed_count = (max_qv - min_qv + 1).max(1) as usize;
        let bit_count = (map.rw as usize).saturating_mul(q_height.max(1) as usize);
        let words_per_plane = (bit_count + 63) / 64;
        // 4 compact flag bits: CanDJump (1), OnPlatform (2), InvertedGravity (4), ParentInvertedGravity (8)
        // Optional FacingRight (+16 if has_vines) and JumpHeld (also needed for vines with an air jump left)
        let flag_combos = 16usize
            * if map.has_vines { 2 } else { 1 }
            * if !phys.allow_cactus || map.has_vines { 2 } else { 1 };
        let mut max_jumps_dim = if phys.max_jumps < 0 { 1 } else { (phys.air_jumps_after_ground() as usize + 1).min(4) };
        if map.has_triple_add && phys.max_jumps >= 0 {
            max_jumps_dim = max_jumps_dim.max(3);
        }
        let can_use_bitmap = matches!(eps, VINE_ROUTE_EPS | ROOM_ROUTE_EPS | 10)
            && bit_count > 0
            && bit_count <= 12_000_000
            && map.refreshers_origin_bboxes.is_empty();
        let total_slots = if can_use_bitmap { flag_combos * max_jumps_dim * vspeed_count } else { 0 };

        Self {
            rw: map.rw,
            q_height,
            min_qv,
            vspeed_count,
            max_jumps_dim,
            words_per_plane,
            eps,
            has_vines: map.has_vines,
            allow_cactus: phys.allow_cactus,
            can_use_bitmap,
            planes: vec![None; total_slots],
            allocated_planes: 0,
            bitmap_bytes: 0,
            overflow: HashSet::with_hasher(FxBuildHasher),
            count: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        for plane in &mut self.planes {
            if let Some(buf) = plane.as_deref_mut() {
                buf.fill(0);
            }
        }
        self.overflow.clear();
        self.count = 0;
    }

    #[inline]
    pub(super) fn add(&mut self, s: &BruteState, precomputed_key: u64) -> bool {
        if self.can_use_bitmap && s.used_ref == 0 && (s.flags & (FL_JUMP_HELD2 | FL_SKIP_INITIAL_GRAVITY)) == 0 {
            let qy = (s.y * f64::from(self.eps)).round() as i32;
            let qv = (s.vspeed * f64::from(self.eps)).round() as i32;
            let jumps_idx = if (s.jumps_left as usize) < self.max_jumps_dim {
                s.jumps_left as usize
            } else if s.jumps_left == 255 {
                0
            } else {
                usize::MAX
            };
            if s.x >= 0
                && s.x < self.rw
                && qy >= 0
                && qy < self.q_height
                && qv >= self.min_qv
                && qv <= self.min_qv + (self.vspeed_count as i32) - 1
                && jumps_idx != usize::MAX
            {
                let mut f_idx = ((s.flags & FL_CAN_DJUMP) != 0) as usize
                    | ((((s.flags & FL_ON_PLATFORM) != 0) as usize) << 1)
                    | ((((s.flags & FL_INV_GRAV) != 0) as usize) << 2)
                    | ((((s.flags & FL_PARENT_INV_GRAV) != 0) as usize) << 3);
                let mut shift = 4usize;
                if self.has_vines {
                    f_idx |= (((s.flags & FL_FACING_RIGHT) != 0) as usize) << shift;
                    shift += 1;
                }
                if !self.allow_cactus || (self.has_vines && s.jumps_left > 0) {
                    f_idx |= (((s.flags & FL_JUMP_HELD) != 0) as usize) << shift;
                }
                let plane_idx = ((f_idx * self.max_jumps_dim + jumps_idx) * self.vspeed_count)
                    + ((qv - self.min_qv) as usize);
                if plane_idx < self.planes.len() {
                    if self.planes[plane_idx].is_none() {
                        let add_bytes = self.words_per_plane * 8;
                        if self.bitmap_bytes + add_bytes <= MAX_VISITED_BITMAP_BYTES {
                            self.planes[plane_idx] = Some(vec![0u64; self.words_per_plane].into_boxed_slice());
                            self.allocated_planes += 1;
                            self.bitmap_bytes += add_bytes;
                        }
                    }
                    if let Some(plane) = self.planes[plane_idx].as_deref_mut() {
                        let bit_idx = (qy as usize) * (self.rw as usize) + (s.x as usize);
                        let word_idx = bit_idx >> 6;
                        let mask = 1u64 << (bit_idx & 63);
                        if (plane[word_idx] & mask) != 0 {
                            return false;
                        }
                        plane[word_idx] |= mask;
                        self.count += 1;
                        return true;
                    }
                }
            }
        }

        if self.overflow.insert((precomputed_key, s.used_ref)) {
            self.count += 1;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub(super) fn approx_bytes(&self) -> usize {
        self.bitmap_bytes
            + self.planes.capacity() * std::mem::size_of::<Option<Box<[u64]>>>()
            + self.overflow.capacity() * 24
    }
}

const PATH_CHUNK_SHIFT: usize = 18;
const PATH_CHUNK_SIZE: usize = 1 << PATH_CHUNK_SHIFT;
const PATH_CHUNK_MASK: usize = PATH_CHUNK_SIZE - 1;
const PATH_INPUT_SHIFT: usize = 28;
const PATH_PACKED_LIMIT: usize = 1 << PATH_INPUT_SHIFT;
const PATH_PARENT_MASK: u32 = (PATH_PACKED_LIMIT - 1) as u32;

struct WidePathChunk {
    parents: Box<[u32; PATH_CHUNK_SIZE]>,
    inputs: Box<[u8; PATH_CHUNK_SIZE]>,
}

pub(super) struct PathLinkStore {
    packed_limit: usize,
    packed_chunks: Vec<Box<[u32; PATH_CHUNK_SIZE]>>,
    wide_chunks: Vec<WidePathChunk>,
    ref_masks: Vec<u64>,
    track_ref_masks: bool,
    pub(super) seed_count: usize,
    pub(super) count: usize,
}

impl PathLinkStore {
    #[cfg(test)]
    pub(super) fn new(track_ref_masks: bool, init_ref_mask: u64) -> Self {
        Self::with_packed_limit(PATH_PACKED_LIMIT, track_ref_masks, init_ref_mask)
    }

    #[cfg(test)]
    pub(super) fn with_packed_limit(packed_limit: usize, track_ref_masks: bool, init_ref_mask: u64) -> Self {
        let mut store = Self {
            packed_limit: packed_limit.clamp(1, PATH_PACKED_LIMIT),
            packed_chunks: Vec::new(),
            wide_chunks: Vec::new(),
            ref_masks: Vec::new(),
            track_ref_masks,
            seed_count: 1,
            count: 0,
        };
        store.add(0, BIN_NEUTRAL, init_ref_mask);
        store
    }

    pub(super) fn new_multi_seed(track_ref_masks: bool, seed_ref_masks: &[u64]) -> Self {
        let mut store = Self {
            packed_limit: PATH_PACKED_LIMIT,
            packed_chunks: Vec::new(),
            wide_chunks: Vec::new(),
            ref_masks: Vec::new(),
            track_ref_masks,
            seed_count: seed_ref_masks.len().max(1),
            count: 0,
        };
        if seed_ref_masks.is_empty() {
            store.add(0, BIN_NEUTRAL, 0);
        } else {
            for &rm in seed_ref_masks {
                store.add(0, BIN_NEUTRAL, rm);
            }
        }
        store
    }

    pub(super) fn clear_for_seeds(&mut self, seed_ref_masks: &[u64]) {
        self.count = 0;
        self.ref_masks.clear();
        self.seed_count = seed_ref_masks.len().max(1);
        if seed_ref_masks.is_empty() {
            self.add(0, BIN_NEUTRAL, 0);
        } else {
            for &rm in seed_ref_masks {
                self.add(0, BIN_NEUTRAL, rm);
            }
        }
    }

    #[inline]
    pub(super) fn add(&mut self, parent_idx: u32, input: u8, used_ref: u64) -> u32 {
        let node_idx = self.count;
        if node_idx < self.packed_limit {
            let chunk_idx = node_idx >> PATH_CHUNK_SHIFT;
            let offset = node_idx & PATH_CHUNK_MASK;
            if chunk_idx >= self.packed_chunks.len() {
                self.packed_chunks.push(vec![0u32; PATH_CHUNK_SIZE].into_boxed_slice().try_into().unwrap());
            }
            let chunk = &mut self.packed_chunks[chunk_idx];
            chunk[offset] = (u32::from(input & 0x0F) << PATH_INPUT_SHIFT) | (parent_idx & PATH_PARENT_MASK);
        } else {
            let wide_idx = node_idx - self.packed_limit;
            let w_chunk_idx = wide_idx >> PATH_CHUNK_SHIFT;
            let offset = wide_idx & PATH_CHUNK_MASK;
            if w_chunk_idx >= self.wide_chunks.len() {
                self.wide_chunks.push(WidePathChunk {
                    parents: vec![0u32; PATH_CHUNK_SIZE].into_boxed_slice().try_into().unwrap(),
                    inputs: vec![0u8; PATH_CHUNK_SIZE].into_boxed_slice().try_into().unwrap(),
                });
            }
            let wchunk = &mut self.wide_chunks[w_chunk_idx];
            wchunk.parents[offset] = parent_idx;
            wchunk.inputs[offset] = input & 0x0F;
        }
        if self.track_ref_masks {
            self.ref_masks.push(used_ref);
        }
        self.count += 1;
        node_idx as u32
    }

    #[inline(always)]
    pub(super) fn get(&self, node_idx: u32) -> (u32, u8) {
        let idx = node_idx as usize;
        if idx < self.packed_limit {
            let packed = self.packed_chunks[idx >> PATH_CHUNK_SHIFT][idx & PATH_CHUNK_MASK];
            (packed & PATH_PARENT_MASK, (packed >> PATH_INPUT_SHIFT) as u8)
        } else {
            let widx = idx - self.packed_limit;
            let wchunk = &self.wide_chunks[widx >> PATH_CHUNK_SHIFT];
            let off = widx & PATH_CHUNK_MASK;
            (wchunk.parents[off], wchunk.inputs[off])
        }
    }

    #[inline(always)]
    pub(super) fn ref_mask_of(&self, node_idx: u32) -> u64 {
        if self.track_ref_masks {
            self.ref_masks.get(node_idx as usize).copied().unwrap_or(0)
        } else {
            0
        }
    }

    pub(super) fn reconstruct_inputs_with_seed(&self, end_node: u32) -> (usize, Vec<u8>) {
        let mut inputs = Vec::new();
        let mut cur = end_node;
        while (cur as usize) >= self.seed_count {
            let (parent, inp) = self.get(cur);
            inputs.push(inp);
            cur = parent;
        }
        inputs.reverse();
        (cur as usize, inputs)
    }

    #[cfg(test)]
    pub(super) fn reconstruct_inputs(&self, end_node: u32) -> Vec<u8> {
        self.reconstruct_inputs_with_seed(end_node).1
    }

    #[inline(always)]
    pub(super) fn approx_bytes(&self) -> usize {
        self.packed_chunks.len() * PATH_CHUNK_SIZE * 4
            + self.wide_chunks.len() * PATH_CHUNK_SIZE * 5
            + self.ref_masks.capacity() * 8
    }
}

struct BucketOpenSet {
    buckets: Vec<Vec<SearchNode>>,
    min_f: usize,
    len: usize,
}

impl BucketOpenSet {
    fn new() -> Self {
        Self {
            buckets: vec![Vec::new(); 128],
            min_f: usize::MAX,
            len: 0,
        }
    }

    fn clear(&mut self) {
        for b in &mut self.buckets {
            b.clear();
        }
        self.min_f = usize::MAX;
        self.len = 0;
    }

    #[inline]
    fn push(&mut self, f: usize, node: SearchNode) {
        if f >= self.buckets.len() {
            self.buckets.resize_with((f + 1).max(self.buckets.len() * 2), Vec::new);
        }
        self.buckets[f].push(node);
        if f < self.min_f {
            self.min_f = f;
        }
        self.len += 1;
    }

    #[inline]
    fn pop(&mut self) -> Option<(usize, SearchNode)> {
        if self.len == 0 {
            return None;
        }
        while self.min_f < self.buckets.len() && self.buckets[self.min_f].is_empty() {
            if self.buckets[self.min_f].capacity() > 64 {
                self.buckets[self.min_f] = Vec::new();
            }
            self.min_f += 1;
        }
        let f = self.min_f;
        let node = self.buckets.get_mut(f)?.pop()?;
        self.len -= 1;
        Some((f, node))
    }

    #[inline(always)]
    pub(super) fn approx_bytes(&self) -> usize {
        self.len * std::mem::size_of::<SearchNode>() + self.buckets.capacity() * std::mem::size_of::<Vec<SearchNode>>()
    }
}

// ============================================================================
// Input Translation (BruteInput -> GM8 Masks) & Notation Formatting
// ============================================================================

/// Translates stateless Jump/Release Bruteforcer actions into exact GM8 `u16` frame masks.
/// Mirrors the physics model's automatic Shift release without triggering `vjump`,
/// and dual-shift (`RightShift` via `MASK_JUMP_RSHIFT`) when jumping consecutively while rising.
pub(super) fn brute_inputs_to_gm8_masks(
    inputs: &[u8],
    pre_step_states: &[BruteState],
    initial_held: u16,
    phys: &BrutePhysicsParams,
) -> Vec<u16> {
    brute_inputs_to_gm8_masks_with_map(inputs, pre_step_states, initial_held, phys, None)
}

pub(super) fn brute_inputs_to_gm8_masks_with_map(
    inputs: &[u8],
    pre_step_states: &[BruteState],
    initial_held: u16,
    phys: &BrutePhysicsParams,
    map_opt: Option<&BruteCollisionMap>,
) -> Vec<u16> {
    let len = inputs.len();
    let mut out = Vec::with_capacity(len);
    let mut l_held = (initial_held & MASK_JUMP) != 0;
    let mut r_held = (initial_held & MASK_JUMP_RSHIFT) != 0;

    for i in 0..len {
        let inp = inputs[i];
        let dir_mask = if (inp & BIN_LEFT) != 0 {
            MASK_LEFT
        } else if (inp & BIN_RIGHT) != 0 {
            MASK_RIGHT
        } else {
            0
        };
        let want_j = (inp & BIN_JUMP) != 0;
        let want_r = (inp & BIN_RELEASE) != 0;

        let mut launch = false;
        let mut walk_off = false;
        let safe_to_silent_release = pre_step_states.get(i).is_some_and(|st| {
            let inv = (st.flags & FL_INV_GRAV) != 0;
            let Some(map) = map_opt else {
                return (!inv && st.vspeed >= 0.05) || (inv && st.vspeed <= -0.05);
            };
            let upside = st.flags & FL_PARENT_INV_GRAV != 0;
            let bits = map.vine_bits(st.x, st.y, upside);
            let mut attached = false;
            if bits != 0 && map.place_free(st.x, st.y + if inv { -1.0 } else { 1.0 }, upside) {
                let h = i32::from(inp & BIN_RIGHT != 0) - i32::from(inp & BIN_LEFT != 0);
                let (_, left, right) = vine_contact(bits, st.flags & FL_FACING_RIGHT != 0, h);
                attached = left || right;
                let away = (left && h == 1) || (right && h == -1);
                walk_off = away && want_r && !want_j;
                launch = away && !walk_off;
            }
            can_auto_release_shift(st, map, attached)
        });

        let mut j_mask = 0u16;
        if launch && !want_j {
            if l_held || r_held {
                if l_held {
                    j_mask |= MASK_JUMP;
                }
                if r_held {
                    j_mask |= MASK_JUMP_RSHIFT;
                }
            } else {
                l_held = true;
                j_mask = MASK_JUMP;
            }
        } else if want_j && want_r {
            // Instant press + release on same frame
            r_held = false;
            j_mask = MASK_JUMP_TAP;
            l_held = false;
        } else if want_j {
            if !l_held && (!r_held || phys.allow_dual_shift) {
                l_held = true;
                j_mask = MASK_JUMP;
                if r_held {
                    j_mask |= MASK_JUMP_RSHIFT;
                }
            } else if phys.allow_dual_shift && !r_held {
                // Keep LShift held (avoid KeyRelease(LShift)) and press RShift for vk_shift press!
                r_held = true;
                j_mask = MASK_JUMP | MASK_JUMP_RSHIFT;
            } else {
                // Fallback: release & repress LShift in 1 frame
                l_held = true;
                r_held = false;
                j_mask = MASK_JUMP_REPRESS;
            }
        } else if want_r {
            if l_held || r_held {
                // Release held shift(s) normally without emitting neutral cactus
                l_held = false;
                r_held = false;
            } else if phys.allow_cactus && !walk_off {
                // Both neutral -> explicit cactus KeyRelease(LShift) while neutral
                j_mask = MASK_JUMP_CACTUS;
            }
        } else if safe_to_silent_release && (l_held || r_held) {
            // Not rising (with safety margin): playerVJump skips release, so freeing both Shift keys is safe and keeps them ready.
            l_held = false;
            r_held = false;
        } else {
            if l_held {
                j_mask |= MASK_JUMP;
            }
            if r_held {
                j_mask |= MASK_JUMP_RSHIFT;
            }
        }

        out.push(dir_mask | j_mask);
    }
    out
}

pub(super) fn format_vertical_inputs(inputs: &[u8], oneframe_convention: bool) -> String {
    if inputs.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut frame = 0usize;
    let mut released = true;
    for &inp in inputs {
        if (inp & BIN_JUMP) != 0 {
            if frame > 0 {
                if released {
                    out.push_str(&format!(" {}p", frame));
                } else {
                    let f = if oneframe_convention { frame + 1 } else { frame };
                    out.push_str(&format!(" {}f 0p", f));
                }
            }
            released = false;
            frame = 0;
        }
        if (inp & BIN_RELEASE) != 0 {
            if released {
                out.push_str(&format!("+{}", frame));
            } else {
                let f = if oneframe_convention { frame + 1 } else { frame };
                out.push_str(&format!(" {}f", f));
            }
            released = true;
            frame = 0;
        }
        frame += 1;
    }
    if released {
        out.push_str(&format!(" {}p", frame));
    } else {
        let f = if oneframe_convention { frame + 1 } else { frame };
        out.push_str(&format!(" {}f", f));
    }
    out.trim().to_owned()
}

pub(super) fn format_horizontal_inputs(inputs: &[u8]) -> String {
    if inputs.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut frame = 0usize;
    let mut last_dir = inputs[0] & (BIN_LEFT | BIN_RIGHT);
    for &inp in inputs {
        let d = inp & (BIN_LEFT | BIN_RIGHT);
        if d != last_dir {
            let tag = match last_dir {
                BIN_LEFT => "L",
                BIN_RIGHT => "R",
                x if x == (BIN_LEFT | BIN_RIGHT) => "LR",
                _ => "p",
            };
            out.push_str(&format!("{}{} ", frame, tag));
            frame = 0;
            last_dir = d;
        }
        frame += 1;
    }
    let tag = match last_dir {
        BIN_LEFT => "L",
        BIN_RIGHT => "R",
        x if x == (BIN_LEFT | BIN_RIGHT) => "LR",
        _ => "p",
    };
    out.push_str(&format!("{}{}", frame, tag));
    out.trim().to_owned()
}

// ============================================================================
// Heatmap Snapshot & BruteforcerPlanner State Machine
// ============================================================================

#[derive(Clone)]
pub struct BruteHeatmapSnapshot {
    pub room_id: i32,
    pub cols: usize,
    pub rows: usize,
    pub cell_px: usize,
    pub counts: Vec<u16>,
    pub max_count: u16,
    // Explore visits a small part of a large room. Skip untouched row spans.
    explore_spans: Vec<(usize, usize)>,
}

impl BruteHeatmapSnapshot {
    pub(super) fn for_explore(room_id: i32, width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let (w, h) = (width as usize, height as usize);
        let mut cell_px = HEATMAP_CELL;
        loop {
            let (cols, rows) = ((w - 1) / cell_px + 1, (h - 1) / cell_px + 1);
            if cols <= 4_194_304 / rows && rows <= 65_536 {
                return Some(Self { room_id, cols, rows, cell_px, counts: vec![0; cols * rows],
                    max_count: 0, explore_spans: vec![(cols, 0); rows] });
            }
            cell_px *= 2;
        }
    }

    pub(super) fn row_span(&self, row: usize) -> (usize, usize) {
        self.explore_spans.get(row).copied().unwrap_or((0, self.cols))
    }

    pub(super) fn record_visit(&mut self, x: f64, y: f64, width: i32, height: i32) {
        if !(x >= 0.0 && y >= 0.0 && x < f64::from(width) && y < f64::from(height)) {
            return;
        }
        let (col, row) = (x as usize / self.cell_px, y as usize / self.cell_px);
        if col < self.cols && row < self.rows {
            if let Some((start, end)) = self.explore_spans.get_mut(row) {
                *start = (*start).min(col);
                *end = (*end).max(col + 1);
            }
            let count = &mut self.counts[row * self.cols + col];
            *count = count.saturating_add(1);
            self.max_count = self.max_count.max(*count);
        }
    }
}

pub(super) enum BruteforcerTickResult {
    NeedsRealPhysics,
    Recalibrated,
    Continue,
    Solved,
    Exhausted,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct RelayLedgeKey {
    cell_x: i32,
    cell_y: i32,
    inv: bool,
    used_ref: u64,
    is_air: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
struct RelaySeedKey {
    mod_x: u8,
    yb25: i8,
    on_plat: bool,
    facing: bool,
}

#[derive(Clone)]
struct RelaySeed {
    h: u16,
    total_g: usize,
    state: BruteState,
    prefix_inputs: Vec<u8>,
}

struct RelayLedgeEntry {
    best_h: u16,
    attempts: u8,
    tried_w2: bool,
    tried_eps25: bool,
    need_eps25: bool,
    tried_clean_finish: bool,
    tried_subk: HashSet<RelaySeedKey>,
    seeds: HashMap<RelaySeedKey, RelaySeed>,
}

impl RelayLedgeEntry {
    fn new(best_h: u16) -> Self {
        Self {
            best_h,
            attempts: 0,
            tried_w2: false,
            tried_eps25: false,
            need_eps25: false,
            tried_clean_finish: false,
            tried_subk: HashSet::new(),
            seeds: HashMap::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RelayHopMode {
    W1Fresh,
    W2Probe,
    ValignW1,
    Eps25,
    CleanFinish,
}

impl RelayHopMode {
    #[cfg(test)]
    fn label(self) -> &'static str {
        match self {
            Self::W1Fresh => "w1_fresh",
            Self::W2Probe => "w2_probe",
            Self::ValignW1 => "valign_w1",
            Self::Eps25 => "eps25",
            Self::CleanFinish => "clean_fin",
        }
    }
}

struct RelayArchive {
    archive: HashMap<RelayLedgeKey, RelayLedgeEntry>,
    global_best_h: u16,
    frontier_best_h: u16,
    hops_run: usize,
    total_visited: usize,
    started_at: Option<Instant>,
    root_h: u16,
    step_x: i32,
    last_progress_visit: usize,
    last_progress_h: u16,
    stalled_hops_on_global: usize,
    stall_candidates: Vec<(u16, (i32, i32), Option<(i32, i32)>)>,
    dead_zones: Vec<DeadZone>,
    shed_count: u8,
    last_shed_g: usize,
    anchor_pos: Option<(i32, i32)>,
}

impl RelayArchive {
    fn new(root_h: u16, walk_speed: f64) -> Self {
        Self {
            archive: HashMap::new(),
            global_best_h: root_h,
            frontier_best_h: root_h,
            hops_run: 0,
            total_visited: 0,
            started_at: None,
            root_h,
            step_x: (walk_speed.round() as i32).clamp(1, 16),
            last_progress_visit: 0,
            last_progress_h: root_h,
            stalled_hops_on_global: 0,
            stall_candidates: Vec::new(),
            dead_zones: Vec::new(),
            shed_count: 0,
            last_shed_g: 0,
            anchor_pos: None,
        }
    }

    fn from_root(map: &BruteCollisionMap, phys: &BrutePhysicsParams, root_state: BruteState, root_h: u16) -> Self {
        let mut relay = Self::new(root_h, phys.walk_speed);
        if is_relay_anchor_state(&root_state, map, phys) {
            let ry = map.pixel_y(root_state.y);
            let lk = RelayLedgeKey {
                cell_x: root_state.x.div_euclid(48),
                cell_y: ry.div_euclid(16),
                inv: (root_state.flags & FL_INV_GRAV) != 0,
                used_ref: root_state.used_ref,
                is_air: false,
            };
            let yb25 = ((root_state.y - f64::from(ry)) * 25.0).round().clamp(-13.0, 13.0) as i8;
            let sub_k = RelaySeedKey {
                mod_x: root_state.x.rem_euclid(relay.step_x) as u8,
                yb25,
                on_plat: (root_state.flags & FL_ON_PLATFORM) != 0,
                facing: if map.has_vines { (root_state.flags & FL_FACING_RIGHT) != 0 } else { true },
            };
            let mut entry = RelayLedgeEntry::new(root_h);
            entry.seeds.insert(
                sub_k,
                RelaySeed {
                    h: root_h,
                    total_g: 0,
                    state: root_state,
                    prefix_inputs: Vec::new(),
                },
            );
            relay.archive.insert(lk, entry);
        }
        relay
    }

    #[inline]
    fn yband(yb: i8) -> u8 {
        if yb <= -4 {
            0
        } else if yb <= 2 {
            1
        } else if yb <= 6 {
            2
        } else {
            3
        }
    }

    fn approx_bytes(&self) -> usize {
        let mut bytes = self.archive.capacity() * 64;
        for e in self.archive.values() {
            bytes += e.seeds.capacity() * 96 + e.tried_subk.capacity() * 8;
            for s in e.seeds.values() {
                bytes += s.prefix_inputs.capacity();
            }
        }
        bytes
    }
}

#[inline]
fn is_grounded_state(s: &BruteState, map: &BruteCollisionMap, phys: &BrutePhysicsParams) -> bool {
    let inv = (s.flags & FL_INV_GRAV) != 0;
    let kid_upside = (s.flags & FL_PARENT_INV_GRAV) != 0;
    let check_off = if inv { -1.0 } else { 1.0 };
    let on_floor = !map.place_free(s.x, s.y + check_off, kid_upside) || (s.flags & FL_ON_PLATFORM) != 0;
    if !on_floor {
        return false;
    }
    let has_jump_ready = phys.max_jumps < 2 || phys.max_jumps < 0 || (s.flags & FL_CAN_DJUMP) != 0;
    if !has_jump_ready {
        return false;
    }
    let max_settled_v = phys.gravity + 0.05;
    if !inv {
        s.vspeed >= -0.05 && s.vspeed <= max_settled_v
    } else {
        s.vspeed <= 0.05 && s.vspeed >= -max_settled_v
    }
}

#[inline]
fn is_relay_anchor_state(s: &BruteState, map: &BruteCollisionMap, phys: &BrutePhysicsParams) -> bool {
    if is_grounded_state(s, map, phys) {
        return true;
    }
    let inv = (s.flags & FL_INV_GRAV) != 0;
    let kid_upside = (s.flags & FL_PARENT_INV_GRAV) != 0;
    let check_off = if inv { -1.0 } else { 1.0 };
    if map.has_vines && map.place_free(s.x, s.y + check_off, kid_upside) {
        let vbits = map.vine_bits(s.x, s.y, kid_upside);
        let facing_right = (s.flags & FL_FACING_RIGHT) != 0;
        if (BruteCollisionMap::has_vine_l(vbits, facing_right)
            || BruteCollisionMap::has_vine_r(vbits, facing_right))
            && s.vspeed.abs() <= 2.5
        {
            return true;
        }
    }
    if map.has_waters {
        let cols = map.get_cols(s.x, s.y, kid_upside);
        if ((cols & (COL_WATER1 | COL_WATER3 | COL_WATER_RESET)) != 0
            && (s.flags & FL_CAN_DJUMP) != 0
            && s.vspeed.abs() <= 2.45)
            || ((cols & COL_WATER2) != 0 && s.vspeed.abs() <= 2.45)
        {
            return true;
        }
    }
    false
}

type Divergence = Option<(usize, f64, f64, f64, f64)>;

struct ReplayCursor {
    next: usize,
    held: u16,
    snap: FastSearchSnapshot,
    checkpoints: Vec<(usize, u16, FastSearchSnapshot)>,
    divergence: Divergence,
}

struct RepairCursor {
    heap: BinaryHeap<std::cmp::Reverse<(i64, usize)>>,
    nodes: Vec<(Option<FastSearchSnapshot>, usize, u16, u16, usize)>,
    seen: HashSet<(i32, i32, i8, bool)>,
    expansions: usize,
    spent: Duration,
    failed_at: usize,
    divergence: Divergence,
    missed_goal: bool,
}


pub(super) struct AStarPassState {
    observations: Vec<(f64, f64, f64)>,
    route_progress: RouteProgress,
    pass_idx: u8,
    weight_num: usize,
    weight_den: usize,
    eps: i32,
    max_visited: usize,
    seed_states: Vec<BruteState>,
    seed_prefixes: Vec<Vec<u8>>,
    min_seed_g: usize,
    active_relay_lk: Option<RelayLedgeKey>,
    active_relay_mode: Option<RelayHopMode>,
    hop_h0: u16,
    hop_best_new_h: u16,
    use_base_h: bool,
    settle_left: Option<usize>,
    open: BucketOpenSet,
    visited: VisitedStateSet,
    links: PathLinkStore,
    root_visited: bool,
    best_h: u16,
    best_pos: (i32, i32),
    best_node_idx: u32,
    expanded_since_trail: usize,
    pending_goal: Option<(usize, SearchNode)>,
    replay_cursor: Option<ReplayCursor>,
    repair_cursor: Option<RepairCursor>,
    desync_retries: usize,
    first_divergence: Option<usize>,
    air_frontier: HashMap<(i32, i32, bool), (u16, usize, BruteState, u32)>,
}

struct SpikeTrack {
    id: i32,
    mask: i32,
    origin: (i32, i32),
    rows: Vec<(i32, i32)>,
    positions: Vec<(i32, i32)>,
    period: Option<usize>,
}

impl SpikeTrack {
    fn phase(&self, frame: usize) -> usize {
        match self.period {
            Some(p) if frame > 0 => 1 + (frame - 1) % p,
            _ => frame,
        }
    }

    fn hits(&self, frame: usize, x: i32, y: i32, rel: [i32; 4]) -> bool {
        let frame = self.phase(frame);
        let Some(&(dx, dy)) = self.positions.get(frame) else { return true };
        let row = y + rel[1] - dy;
        let end = (y + rel[3] - dy + 1).min(self.rows.len() as i32);
        row < end
            && end > 0
            && self.rows[row.max(0) as usize..end as usize]
                .iter()
                .any(|&(l, r)| x + rel[2] >= l + dx && x + rel[0] <= r + dx)
    }
}

// Sample actual alarm-driven motion. Repeat only a verified cycle and
// require a replay in the real engine before offering a solution.
fn forecast_spikes(
    game: &mut Game,
    classifier: &ObjectClassifier,
    analysis: &RoomAnalysis,
    vks: &ShortcutVks,
    mouse: (i32, i32),
) -> Option<Vec<SpikeTrack>> {
    let mut tracks = Vec::new();
    let w = analysis.room_w as usize;
    let h = analysis.room_h as usize;
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let Some(obj) = game.assets.objects.get_asset(inst.object_index.get()) else { continue };
        if !obj.name.decode(game.encoding).eq_ignore_ascii_case("objMovespike") {
            if classifier.category_of(inst.object_index.get()) == HitboxCategory::Hazard
                && (analysis.baseline_moving_ids.contains(&inst.id.get())
                    || inst.hspeed.get().into_inner().abs() > 1e-4
                    || inst.vspeed.get().into_inner().abs() > 1e-4)
            {
                return None;
            }
            continue;
        }
        let mask = if inst.mask_index.get() >= 0 { inst.mask_index.get() } else { inst.sprite_index.get() };
        let spr = game.assets.sprites.get_asset(mask)?.as_ref();
        let bb = compute_gm8_bbox_i32(inst, Some(spr))?;
        if tracks.len() >= 128 {
            return None;
        }
        let mut pixels = vec![0; w * h];
        rasterize_static_hazard_px(inst, Some(spr), bb, w, h, 1, &mut pixels);
        let mut rows = Vec::new();
        for y in bb[1].max(0)..=bb[3].min(h as i32 - 1) {
            let line = &pixels[y as usize * w..][..w];
            rows.push((
                line.iter().position(|&p| p != 0).unwrap_or(w + 64) as i32,
                line.iter().rposition(|&p| p != 0).map_or(-64, |i| i as i32),
            ));
        }
        let origin = (inst.x.get().round().to_i32(), inst.y.get().round().to_i32());
        tracks.push(SpikeTrack {
            id: inst.id.get(),
            mask,
            origin,
            rows,
            period: None,
            positions: vec![(0, bb[1].max(0))],
        });
    }
    if tracks.len() < analysis.moving_hazard_count || tracks.len() > 128 {
        return None;
    }
    if tracks.is_empty() {
        return Some(tracks);
    }
    let (frame, _) = build_frame_from_mask(0, 0, vks, mouse);
    for f in 1..=512 {
        if !step_sim_frame(game, &frame) || game.room.id != analysis.room_id {
            break;
        }
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(handle) = it.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(handle);
            if let Some(t) = tracks.iter_mut().find(|t| t.id == inst.id.get()) {
                let mask = if inst.mask_index.get() >= 0 { inst.mask_index.get() } else { inst.sprite_index.get() };
                if mask != t.mask {
                    return None;
                }
                t.positions.push((
                    inst.x.get().round().to_i32() - t.origin.0,
                    inst.y.get().round().to_i32() - t.origin.1 + t.positions[0].1,
                ));
            }
        }
        if tracks.iter().any(|t| t.positions.len() != f + 1) {
            return None;
        }
        if f == 180 {
            if let Some(period) =
                (2..=90).find(|&p| tracks.iter().all(|t| t.positions[1..=180 - p] == t.positions[1 + p..]))
            {
                for t in &mut tracks {
                    t.period = Some(period);
                }
                break;
            }
        }
    }
    Some(tracks)
}

#[allow(dead_code)]
pub(super) struct BruteforcerPlanner {
    failed_repairs: HashSet<(u64, usize, bool)>,
    ice: Vec<[i32;4]>,
    spikes: Vec<SpikeTrack>,
    spike_rel: [i32;4],
    calibration_attempts: u8,
    pub(super) root_snap: Rc<FastSearchSnapshot>,
    pub(super) root_state: BruteState,
    pub(super) root_held: u16,
    pub(super) phys: BrutePhysicsParams,
    pub(super) surr_phys: SurrogatePhysics,
    pub(super) map: BruteCollisionMap,
    pub(super) heuristic: BruteHeuristic,
    pub(super) base_heuristic: Option<BruteHeuristic>,
    pub(super) goal_bboxes: Vec<[i32; 4]>,
    pub(super) goal_mode: ShortcutGoalMode,
    pub(super) default_goal_label: String,
    pub(super) pass: Option<AStarPassState>,
    relay: RelayArchive,
    cached_visited_eps10: Option<VisitedStateSet>,
    cached_visited_eps25: Option<VisitedStateSet>,
    cached_links: Option<PathLinkStore>,
    cached_open: Option<BucketOpenSet>,
    total_visited_completed: usize,
    best_global_partial: Option<(u16, Vec<u8>)>,
    phase1_exhausted_no_cap: bool,
    retried_box_heuristic: bool,
    heatmap: Vec<u16>,
    heatmap_max: u16,
    heatmap_cols: usize,
    heatmap_rows: usize,
    pub(super) blocked_override: Vec<(i32, i32)>,
    pub(super) initial_h_frames: f32,
    pub(super) lang: Language,
}

// Fit only failed GM8 replays. A changed parameter must reproduce the entire
// matching prefix and at least three more frames, including vertical speed.
pub(super) fn calibrate_motion(
    map: &BruteCollisionMap,
    phys: BrutePhysicsParams,
    inputs: &[u8],
    before: &[BruteState],
    actual: &[(f64, f64, f64)],
) -> Option<BrutePhysicsParams> {
    let root = *before.first()?;
    let matches = |s: &BruteState, (x, y, v): (f64, f64, f64)| {
        (f64::from(s.x) - x).abs() < 0.05 && (s.y - y).abs() < 0.05 && (s.vspeed - v).abs() < 0.05
    };
    let i = before.iter().skip(1).zip(actual).position(|(s, &obs)| !matches(s, obs))?;
    let end = (i + 12).min(actual.len()).min(inputs.len());
    if end < i + 3 {
        return None;
    }
    let s = before[i];
    let (x, y, v) = actual[i];
    let sign = if s.flags & FL_INV_GRAV == 0 { 1.0 } else { -1.0 };
    let mut candidates = Vec::with_capacity(8);
    let upside = s.flags & FL_PARENT_INV_GRAV != 0;
    let nearby = map.get_cols(s.x, s.y, upside) | map.get_cols(s.x, s.y + sign, upside);
    let special = nearby & (JUMP_WATER_COLS | COL_CATHARSIS_WATER | COL_ELEVATOR_DOWN
        | COL_ELEVATOR_UP | COL_BOOSTER | COL_GRAV_UP | COL_GRAV_DOWN) != 0
        || map.vine_bits(s.x, s.y, upside) != 0;
    let dx = (x - f64::from(s.x)).abs();
    if !special && inputs[i] & (BIN_LEFT | BIN_RIGHT) != 0 && (1.0..=16.0).contains(&dx)
        && (dx - dx.round()).abs() < 1e-6 && (actual[i + 1].0 - x).abs() == dx
    {
        candidates.push(BrutePhysicsParams { walk_speed: dx, ..phys });
    }
    if map.has_waters {
        candidates.push(BrutePhysicsParams { use_water_gravity_offset: !phys.use_water_gravity_offset, ..phys });
    }
    // A collision can set vspeed without moving by that amount. Never infer
    // a jump or gravity from a snapped landing or a ceiling hit.
    if !special && (y - s.y - v).abs() < 0.05 && v.abs() > 0.01 {
        // The runner caps the previous velocity before adding gravity.
        if v * sign > 2.0 && (actual[i + 1].2 - v).abs() < 1e-6
            && (actual[i + 2].2 - v).abs() < 1e-6
        {
            candidates.push(BrutePhysicsParams { max_vspeed: snap_clean_f64(v * sign - phys.gravity), ..phys });
        }
        let g = snap_clean_f64((actual[i + 1].2 - v) * sign);
        if (0.05..=2.0).contains(&g) && ((actual[i + 2].2 - actual[i + 1].2) * sign - g).abs() < 1e-6 {
            candidates.push(BrutePhysicsParams { gravity: g, ..phys });
        }
        let gravity = if s.flags & FL_SKIP_INITIAL_GRAVITY == 0 { phys.gravity } else { 0.0 };
        let impulse = gravity - sign * v;
        if inputs[i] & BIN_JUMP != 0 {
            let scale = if inputs[i] & BIN_RELEASE != 0 { phys.release_mult } else { 1.0 };
            let jump = snap_clean_f64(impulse / scale);
            if (1.0..=24.0).contains(&jump) {
                candidates.push(BrutePhysicsParams { first_jump: jump, ..phys });
                candidates.push(BrutePhysicsParams { second_jump: jump, ..phys });
            }
        }
        if inputs[i] & BIN_RELEASE != 0 && s.vspeed * sign < -0.5 {
            let mult = snap_clean_f64(-impulse / (s.vspeed * sign));
            if (0.05..=1.0).contains(&mult) {
                candidates.push(BrutePhysicsParams { release_mult: mult, ..phys });
            }
        }
    }
    candidates.into_iter().find(|trial| {
        let mut state = root;
        for (&input, &obs) in inputs[..end].iter().zip(actual) {
            let Some(next) = step_brute_player(&state, input, map, trial, None) else { return false };
            if !matches(&next, obs) {
                return false;
            }
            state = next;
        }
        true
    })
}

#[allow(clippy::too_many_arguments)]
fn probe_top_oob_pad(
    game: &mut Game,
    fast_root_snap: &FastSearchSnapshot,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    analysis: &RoomAnalysis,
    goal_bboxes: &[[i32; 4]],
    vks: &ShortcutVks,
    mouse_pos: (i32, i32),
    wrap_v: bool,
) -> i32 {
    if wrap_v {
        return 0;
    }
    let rw = analysis.room_w.max(1);
    let rel = analysis.player_bbox_rel;
    let mut top_obstacles: Vec<[i32; 4]> = Vec::new();
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        let cat = classifier.category_of(oid);
        if cat == HitboxCategory::Player {
            continue;
        }
        if cat != HitboxCategory::Hazard
            && cat != HitboxCategory::Solid
            && cat != HitboxCategory::Trigger
            && !inst.solid.get()
        {
            continue;
        }
        let mask_id = {
            let m = inst.mask_index.get();
            if m >= 0 { m } else { inst.sprite_index.get() }
        };
        let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
        if let Some(bb) = compute_gm8_bbox_i32(inst, spr) {
            if bb[3] >= -128 && bb[1] <= 32 {
                top_obstacles.push(bb);
            }
        }
    }
    for &bb in &analysis.static_solids {
        if bb[3] >= -128 && bb[1] <= 32 {
            top_obstacles.push(bb);
        }
    }
    for &bb in goal_bboxes {
        if bb[3] >= -128 && bb[1] <= 32 {
            top_obstacles.push(bb);
        }
    }

    let x_min = (0 - rel[0]).max(0);
    let x_max = (rw - 1 - rel[2]).max(0);
    let mut open_x = None;
    let mut x = x_min;
    while x <= x_max {
        let pl = x + rel[0];
        let pr = x + rel[2];
        let blocked = top_obstacles
            .iter()
            .any(|&[ol, ot, or, ob]| or >= pl && ol <= pr && ob >= -120 && ot <= 32);
        if !blocked {
            open_x = Some(x);
            break;
        }
        x += 2;
    }
    let Some(open_x) = open_x else {
        #[cfg(test)]
        println!("TOP_OOB PROBE: open_x=None -> pad=0");
        return 0;
    };

    let primary_id = analysis.player_obj_id.or_else(|| classifier.primary_player_id());
    let rel_b = rel[3].max(0);
    let probes: [(f64, i32); 5] = [
        (-64.0, 112),
        (-32.0, 32),
        (-16.0, 16),
        (-f64::from(rel_b), rel_b),
        (-4.0, 4.min(rel_b)),
    ];
    for &(test_y, pad) in &probes {
        if pad <= 0 {
            continue;
        }
        fast_root_snap.restore(game);
        let mut player_h = None;
        let mut pit = game.room.instance_list.iter_by_drawing();
        while let Some(h) = pit.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(h);
            let oid = inst.object_index.get();
            if Some(oid) == primary_id {
                player_h = Some(h);
                break;
            }
            if player_h.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
                player_h = Some(h);
            }
        }
        let Some(ph) = player_h else {
            fast_root_snap.restore(game);
            return 0;
        };
        {
            let inst = game.room.instance_list.get(ph);
            inst.x.set(crate::math::Real::from(open_x));
            inst.y.set(crate::math::Real::from(test_y));
            inst.xprevious.set(crate::math::Real::from(open_x));
            inst.yprevious.set(crate::math::Real::from(test_y));
            inst.set_hspeed(crate::math::Real::from(0.0));
            inst.set_vspeed(crate::math::Real::from(0.0));
            inst.bbox_is_stale.set(true);
        }
        let (fr, _) = build_frame_from_mask(0, 0, vks, mouse_pos);
        let step_ok = step_sim_frame(game, &fr) && step_sim_frame(game, &fr);
        let dead = has_death_obj_only(game, &analysis.death_obj_flags);
        let room_id = game.room.id;
        let si_opt = if step_ok && room_id == analysis.room_id && !dead {
            fast_step_check(game, classifier, record_settings.player_mask_override, analysis)
        } else {
            None
        };
        if let Some(ref si) = si_opt {
            if si.y < 0.0 && si.y > test_y - 16.0 {
                #[cfg(test)]
                println!(
                    "TOP_OOB PROBE: open_x={} test_y={:.1} si_y={:.2} -> pad={}",
                    open_x, test_y, si.y, pad
                );
                fast_root_snap.restore(game);
                return pad;
            }
        }
        #[cfg(test)]
        println!(
            "TOP_OOB PROBE: open_x={} test_y={:.1} FAILED step_ok={} room_id={} dead={} si_y={:?}",
            open_x,
            test_y,
            step_ok,
            room_id,
            dead,
            si_opt.map(|s| s.y)
        );
    }
    #[cfg(test)]
    println!("TOP_OOB PROBE: open_x={} all failed -> pad=0", open_x);
    fast_root_snap.restore(game);
    0
}

#[allow(clippy::too_many_arguments)]
fn probe_water_mechanics(
    game: &mut Game,
    fast_root_snap: &FastSearchSnapshot,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    analysis: &RoomAnalysis,
    phys: &BrutePhysicsParams,
    initial_inverted: bool,
    root_held: u16,
    vks: &ShortcutVks,
    mouse_pos: (i32, i32),
) -> (BTreeMap<i32, WaterKind>, bool) {
    let mut overrides: BTreeMap<i32, WaterKind> = BTreeMap::new();
    let mut probed_grav_offset = false;

    fast_root_snap.restore(game);
    let rw = analysis.room_w.max(1);
    let rh = analysis.room_h.max(1);
    let rel = analysis.player_bbox_rel;
    let primary_id = analysis.player_obj_id.or_else(|| classifier.primary_player_id());
    let sign: i32 = if initial_inverted { -1 } else { 1 };
    let sign_f: f64 = f64::from(sign);

    let mut waters_by_oid: BTreeMap<i32, (String, WaterKind, Vec<[i32; 4]>)> = BTreeMap::new();
    let mut all_waters: Vec<(i32, [i32; 4])> = Vec::new();
    // Spike bounding boxes can cover an entire pool even when the player
    // fits between the actual spike masks. Probe the same pixels as A*.
    let mut hazard_pixels = vec![0u8; rw as usize * rh as usize];
    let mut obstacles: Vec<[i32; 4]> = Vec::new();
    obstacles.extend_from_slice(&analysis.static_solids);
    obstacles.extend_from_slice(&analysis.static_platforms);
    obstacles.extend_from_slice(&analysis.static_refreshers);
    for w in &analysis.warps_and_exits {
        obstacles.push(w.bbox);
    }

    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        let oid = inst.object_index.get();
        let cat = classifier.category_of(oid);
        if cat == HitboxCategory::Player {
            continue;
        }
        let mask_id = {
            let m = inst.mask_index.get();
            if m >= 0 { m } else { inst.sprite_index.get() }
        };
        let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
        let Some(bb) = compute_gm8_bbox_i32(inst, spr) else {
            continue;
        };
        if cat == HitboxCategory::Hazard {
            rasterize_static_hazard_px(inst, spr, bb, rw as usize, rh as usize, 1, &mut hazard_pixels);
            continue;
        }
        if cat == HitboxCategory::Solid || cat == HitboxCategory::Trigger || inst.solid.get() {
            obstacles.push(bb);
            continue;
        }
        let is_moving = analysis.baseline_moving_ids.contains(&inst.id.get())
            || inst.hspeed.get().into_inner().abs() > 1e-4
            || inst.vspeed.get().into_inner().abs() > 1e-4;
        if is_moving {
            continue;
        }
        let obj_name_raw = game
            .assets
            .objects
            .get_asset(oid)
            .map(|o| o.name.decode(game.encoding).into_owned())
            .unwrap_or_default();
        let obj_name = obj_name_raw.to_ascii_lowercase();
        let parent_names: Vec<String> = game
            .assets
            .objects
            .get_asset(oid)
            .map(|o| {
                o.parents
                    .borrow()
                    .iter()
                    .filter_map(|&pid| {
                        game.assets
                            .objects
                            .get_asset(pid)
                            .map(|po| po.name.decode(game.encoding).to_ascii_lowercase())
                    })
                    .collect()
            })
            .unwrap_or_default();

        if is_warp_object_name(&obj_name)
            || is_platform_object_name(&obj_name)
            || parent_names.iter().any(|p| is_platform_object_name(p))
            || classify_vine_object_name_full(&obj_name).is_some()
            || parent_names.iter().any(|p| classify_vine_object_name_full(p).is_some())
            || classify_grav_arrow_object_name(&obj_name).is_some()
            || parent_names.iter().any(|p| classify_grav_arrow_object_name(p).is_some())
            || classify_env_effect_object_name(&obj_name).is_some()
            || parent_names.iter().any(|p| classify_env_effect_object_name(p).is_some())
        {
            obstacles.push(bb);
            continue;
        }

        if let Some(wk) = classify_water_object_name(&obj_name)
            .or_else(|| parent_names.iter().find_map(|p| classify_water_object_name(p)))
        {
            all_waters.push((oid, bb));
            if wk != WaterKind::WaterDisappear {
                let entry = waters_by_oid
                    .entry(oid)
                    .or_insert_with(|| (obj_name_raw, wk, Vec::new()));
                entry.2.push(bb);
            }
        }
    }

    if waters_by_oid.is_empty() {
        fast_root_snap.restore(game);
        return (overrides, false);
    }

    let bbox_overlaps = |a: [i32; 4], b: [i32; 4]| -> bool {
        a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
    };
    let player_bb = |px: i32, py: i32| -> [i32; 4] {
        [px + rel[0], py + rel[1], px + rel[2], py + rel[3]]
    };
    let in_room_px = |px: i32, py: i32| -> bool {
        px + rel[0] >= 0 && px + rel[2] < rw && py + rel[1] >= 0 && py + rel[3] < rh
    };
    let find_player = |game: &Game, classifier: &ObjectClassifier| -> Option<usize> {
        let mut player_h = None;
        let mut pit = game.room.instance_list.iter_by_drawing();
        while let Some(h) = pit.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(h);
            let oid = inst.object_index.get();
            if Some(oid) == primary_id {
                return Some(h);
            }
            if player_h.is_none() && classifier.category_of(oid) == HitboxCategory::Player {
                player_h = Some(h);
            }
        }
        player_h
    };
    let teleport_player = |game: &mut Game, ph: usize, px: i32, py: i32, vspeed: f64| {
        let inst = game.room.instance_list.get(ph);
        inst.x.set(crate::math::Real::from(px));
        inst.y.set(crate::math::Real::from(py));
        inst.xprevious.set(crate::math::Real::from(px));
        inst.yprevious.set(crate::math::Real::from(py));
        inst.set_hspeed(crate::math::Real::from(0.0));
        inst.set_vspeed(crate::math::Real::from(vspeed));
        inst.bbox_is_stale.set(true);
    };
    let step_in_place = |game: &mut Game,
                         classifier: &mut ObjectClassifier,
                         px: i32,
                         py: i32,
                         init_vspeed: f64,
                         prev_held: u16,
                         mask: u16|
     -> Option<FastStepInfo> {
        let ph = find_player(game, classifier)?;
        teleport_player(game, ph, px, py, init_vspeed);
        let (fr, _) = build_frame_from_mask(prev_held, mask, vks, mouse_pos);
        if !step_sim_frame(game, &fr)
            || game.room.id != analysis.room_id
            || has_death_obj_only(game, &analysis.death_obj_flags)
        {
            return None;
        }
        fast_step_check(game, classifier, record_settings.player_mask_override, analysis)
    };
    let step_from_snap = |game: &mut Game,
                          classifier: &mut ObjectClassifier,
                          snap: &FastSearchSnapshot,
                          px: i32,
                          py: i32,
                          init_vspeed: f64,
                          prev_held: u16,
                          mask: u16|
     -> Option<FastStepInfo> {
        snap.restore(game);
        step_in_place(game, classifier, px, py, init_vspeed, prev_held, mask)
    };

    let clear_probe = |sb: [i32; 4]| {
        !obstacles.iter().any(|&ob| bbox_overlaps(sb, ob))
            && (sb[1]..=sb[3]).all(|y| {
                let row = y as usize * rw as usize;
                !hazard_pixels[row + sb[0] as usize..=row + sb[2] as usize].contains(&1)
            })
    };
    let open_air_ok = |px: i32, py: i32| -> bool {
        let ya = py - 12 * sign;
        let yb = py + 8 * sign;
        if !in_room_px(px, ya) || !in_room_px(px, yb) {
            return false;
        }
        let sb = [px + rel[0], ya.min(yb) + rel[1], px + rel[2], ya.max(yb) + rel[3]];
        clear_probe(sb) && !all_waters.iter().any(|&(_, wobb)| bbox_overlaps(sb, wobb))
    };
    let mut open_air: Option<(i32, i32)> = None;
    'find_air: for step in [8i32, 4i32] {
        let mut py = 16;
        while py < rh - 16 {
            let mut px = 16;
            while px < rw - 16 {
                if open_air_ok(px, py) {
                    open_air = Some((px, py));
                    break 'find_air;
                }
                px += step;
            }
            py += step;
        }
    }

    fast_root_snap.restore(game);
    if root_held != 0 {
        if let Some((ax, ay)) = open_air {
            if step_in_place(game, classifier, ax, ay, 0.0, root_held, 0).is_none() {
                fast_root_snap.restore(game);
            }
        }
    }
    let neutral_root_snap = FastSearchSnapshot::capture(game);

    let mut no_djump_snap: Option<FastSearchSnapshot> = None;
    if let Some((ax, ay)) = open_air {
        if phys.max_jumps >= 1 {
            neutral_root_snap.restore(game);
            let max_iters = (phys.max_jumps.clamp(1, 4) as usize) + 1;
            for _ in 0..max_iters {
                let Some(si) = step_in_place(game, classifier, ax, ay, 0.0, 0, MASK_JUMP) else {
                    break;
                };
                let jumped = -(si.vspeed * sign_f - phys.gravity) > 1.5;
                if step_in_place(game, classifier, ax, ay, 0.0, MASK_JUMP, 0).is_none() {
                    break;
                }
                if !jumped {
                    no_djump_snap = Some(FastSearchSnapshot::capture(game));
                    break;
                }
            }
        }
    }

    let classify_jv = |jv: f64| -> (bool, bool) {
        if (phys.first_jump - phys.second_jump).abs() >= 0.2 {
            let d1 = (jv - phys.first_jump).abs();
            let d2 = (jv - phys.second_jump).abs();
            let is_first = d1 < d2 && d1 < 0.8;
            let is_second = !is_first && d2 < 0.8;
            (is_first, is_second)
        } else {
            let close = (jv - phys.second_jump).abs() < 0.8;
            (false, close)
        }
    };

    for (&oid, (name, default_wk, bbs)) in &waters_by_oid {
        let _ = name;
        let default_wk = *default_wk;
        let mut interior_cands: Vec<(i32, i32)> = Vec::new();
        let mut fall_cands: Vec<(i32, i32)> = Vec::new();
        let mut jump_cands: Vec<(i32, i32)> = Vec::new();
        let mut exit_cands: Vec<(i32, i32)> = Vec::new();
        let mut grav_off_cands: Vec<(i32, i32)> = Vec::new();

        for &wbb in bbs {
            let [wl, wt, wr, wb] = wbb;
            let px_min = wl - rel[2];
            let px_max = wr - rel[0];
            if px_min > px_max {
                continue;
            }
            let cx = (wl + wr) / 2;
            let mut xs: Vec<i32> = Vec::new();
            if cx >= px_min && cx <= px_max {
                xs.push(cx);
            }
            let mut x = px_min;
            while x <= px_max {
                if x != cx {
                    xs.push(x);
                }
                x += 2;
            }

            let py_start = if sign == 1 { wt - rel[3] + 2 } else { wb - rel[1] - 2 };
            let py_end = if sign == 1 { wb - rel[1] } else { wt - rel[3] };
            let py_lo = py_start.min(py_end);
            let py_hi = py_start.max(py_end);

            let sweep_clear = |px: i32, py_a: i32, py_b: i32| -> bool {
                let top_p = py_a.min(py_b);
                let bot_p = py_a.max(py_b);
                if !in_room_px(px, top_p) || !in_room_px(px, bot_p) {
                    return false;
                }
                let sb = [px + rel[0], top_p + rel[1], px + rel[2], bot_p + rel[3]];
                clear_probe(sb)
            };
            let other_water = |bb: [i32; 4]| -> bool {
                all_waters.iter().any(|&(woid, wobb)| woid != oid && bbox_overlaps(bb, wobb))
            };
            let any_water = |bb: [i32; 4]| -> bool {
                all_waters.iter().any(|&(_, wobb)| bbox_overlaps(bb, wobb))
            };

            if interior_cands.len() < 8 || fall_cands.len() < 8 || jump_cands.len() < 8 {
                let mut py = py_start;
                while py >= py_lo && py <= py_hi {
                    for &px in &xs {
                        let pbb = player_bb(px, py);
                        if !bbox_overlaps(pbb, wbb) || other_water(pbb) {
                            continue;
                        }
                        let fall_target = py + 6 * sign;
                        let jump_target = py - 10 * sign;
                        let fall_ok = bbox_overlaps(player_bb(px, fall_target), wbb)
                            && !other_water(player_bb(px, fall_target));
                        if interior_cands.len() < 8 && fall_ok && sweep_clear(px, jump_target, fall_target) {
                            interior_cands.push((px, py));
                        }
                        if fall_cands.len() < 8 && fall_ok && sweep_clear(px, py - 2 * sign, fall_target) {
                            fall_cands.push((px, py));
                        }
                        if jump_cands.len() < 8 && sweep_clear(px, jump_target, py + 2 * sign) {
                            jump_cands.push((px, py));
                        }
                        if interior_cands.len() >= 8 && fall_cands.len() >= 8 && jump_cands.len() >= 8 {
                            break;
                        }
                    }
                    if interior_cands.len() >= 8 && fall_cands.len() >= 8 && jump_cands.len() >= 8 {
                        break;
                    }
                    py += 2 * sign;
                }
            }

            if exit_cands.len() < 6 {
                let py_top = if sign == 1 { wt - rel[3] } else { wb - rel[1] };
                for &px in &xs {
                    let pbb = player_bb(px, py_top);
                    if !bbox_overlaps(pbb, wbb) || other_water(pbb) {
                        continue;
                    }
                    if !any_water(player_bb(px, py_top - 6 * sign))
                        && !any_water(player_bb(px, py_top - 8 * sign))
                        && sweep_clear(px, py_top, py_top - 10 * sign)
                    {
                        exit_cands.push((px, py_top));
                        if exit_cands.len() >= 6 {
                            break;
                        }
                    }
                }
            }

            if grav_off_cands.len() < 6 {
                let py_edge = if sign == 1 { wt - rel[3] - 1 } else { wb - rel[1] + 1 };
                for &px in &xs {
                    let pbb = player_bb(px, py_edge);
                    let pbb_in = player_bb(px, py_edge + sign);
                    if !any_water(pbb)
                        && bbox_overlaps(pbb_in, wbb)
                        && !other_water(pbb_in)
                        && sweep_clear(px, py_edge + sign, py_edge - 10 * sign)
                    {
                        grav_off_cands.push((px, py_edge));
                        if grav_off_cands.len() >= 6 {
                            break;
                        }
                    }
                }
            }
        }

        let fall_list = if !interior_cands.is_empty() { &interior_cands } else { &fall_cands };
        let jump_list = if !interior_cands.is_empty() { &interior_cands } else { &jump_cands };

        let mut clamps_fall: Option<bool> = None;
        let mut coll_resets_djump: Option<bool> = None;
        let mut jv0_opt: Option<f64> = None;
        let mut jumped_from_dj0: Option<bool> = None;
        let mut exit_keeps_djump: Option<bool> = None;
        let mut jv_exit_opt: Option<f64> = None;
        let mut this_grav_off = false;
        let ndj_ok = no_djump_snap.is_some();

        let probed_wk = if let (Some(ndj_snap), Some((ax, ay))) = (&no_djump_snap, open_air) {
            // Test 1: Fall clamp + black-box collision reset (open-air follow-up jump)
            for &(px, py) in fall_list {
                if let Some(si_fall) = step_from_snap(game, classifier, ndj_snap, px, py, 5.0 * sign_f, 0, 0) {
                    clamps_fall = Some(si_fall.vspeed * sign_f <= 2.5);
                    if let Some(si_air) = step_in_place(game, classifier, ax, ay, 0.0, 0, MASK_JUMP) {
                        coll_resets_djump = Some(-(si_air.vspeed * sign_f - phys.gravity) > 1.5);
                    }
                    break;
                }
            }

            // Test 2: Jump inside with confirmed djump == 0
            for &(px, py) in jump_list {
                if let Some(si_j0) = step_from_snap(game, classifier, ndj_snap, px, py, 0.0, 0, MASK_JUMP) {
                    let jv0 = -(si_j0.vspeed * sign_f - phys.gravity);
                    jv0_opt = Some(jv0);
                    jumped_from_dj0 = Some(jv0 > 1.5);
                    break;
                }
            }

            // Test 3: Black-box exit-water jump djump retention
            for &(px, py) in &exit_cands {
                ndj_snap.restore(game);
                if jumped_from_dj0 != Some(true)
                    && step_in_place(game, classifier, px, py, 0.0, 0, 0).is_none()
                {
                    continue;
                }
                let Some(si_exit) = step_in_place(game, classifier, px, py, 0.0, 0, MASK_JUMP) else {
                    continue;
                };
                let jv_ex = -(si_exit.vspeed * sign_f - phys.gravity);
                let ex_bb = player_bb(gm8_round(si_exit.x), gm8_round(si_exit.y));
                if jv_ex > 1.5 && !all_waters.iter().any(|&(_, wobb)| bbox_overlaps(ex_bb, wobb)) {
                    jv_exit_opt = Some(jv_ex);
                    if step_in_place(game, classifier, ax, ay, 0.0, MASK_JUMP, 0).is_some() {
                        if let Some(si_air2) = step_in_place(game, classifier, ax, ay, 0.0, 0, MASK_JUMP) {
                            exit_keeps_djump = Some(-(si_air2.vspeed * sign_f - phys.gravity) > 1.5);
                        }
                    }
                    break;
                }
            }

            // Test 4: Gravity-offset (y + sign) with confirmed djump == 0
            if jumped_from_dj0 == Some(true) {
                for &(px, py) in &grav_off_cands {
                    if let Some(si_off) = step_from_snap(game, classifier, ndj_snap, px, py, 0.0, 0, MASK_JUMP) {
                        if -(si_off.vspeed * sign_f - phys.gravity) > 1.5 {
                            this_grav_off = true;
                            probed_grav_offset = true;
                        }
                        break;
                    }
                }
            }

            match jumped_from_dj0 {
                Some(true) => {
                    let jv0 = jv0_opt.unwrap_or(0.0);
                    let (is_first, is_second) = classify_jv(jv0);
                    if is_first {
                        WaterKind::Water1
                    } else if is_second {
                        match coll_resets_djump {
                            Some(false) => WaterKind::Water2,
                            Some(true) => {
                                if exit_keeps_djump == Some(false) {
                                    WaterKind::WaterReset
                                } else {
                                    WaterKind::Water3
                                }
                            },
                            None => {
                                if default_wk == WaterKind::Water1 {
                                    WaterKind::Water3
                                } else {
                                    default_wk
                                }
                            },
                        }
                    } else {
                        default_wk
                    }
                },
                Some(false) => {
                    let exit_is_first = jv_exit_opt.is_some_and(|jv| classify_jv(jv).0);
                    if coll_resets_djump == Some(true) && !exit_is_first {
                        WaterKind::WaterReset
                    } else if coll_resets_djump == Some(false) && clamps_fall == Some(true) {
                        WaterKind::CatharsisWater
                    } else {
                        default_wk
                    }
                },
                None => default_wk,
            }
        } else {
            let prev_held = if open_air.is_some() { 0 } else { root_held };
            for &(px, py) in jump_list {
                if let Some(si_j0) = step_from_snap(game, classifier, &neutral_root_snap, px, py, 0.0, prev_held, MASK_JUMP) {
                    let jv0 = -(si_j0.vspeed * sign_f - phys.gravity);
                    jv0_opt = Some(jv0);
                    break;
                }
            }
            if let Some(jv0) = jv0_opt {
                let (is_first, is_second) = classify_jv(jv0);
                if is_first {
                    WaterKind::Water1
                } else if is_second && default_wk == WaterKind::Water1 {
                    WaterKind::Water3
                } else {
                    default_wk
                }
            } else {
                default_wk
            }
        };
        overrides.insert(oid, probed_wk);

        #[cfg(test)]
        println!(
            "WATER PROBE: oid={} name='{}' ndj={} default={:?} -> probed={:?} clamp={:?} coll_dj={:?} jv0={:?} exit_dj={:?} grav_off={}",
            oid, name, ndj_ok, default_wk, probed_wk, clamps_fall, coll_resets_djump, jv0_opt, exit_keeps_djump, this_grav_off
        );
    }

    fast_root_snap.restore(game);
    (overrides, probed_grav_offset)
}

pub(super) fn brute_room_size_supported(w: i32, h: i32) -> bool {
    w > 0 && h > 0 && w <= 8192 && h <= 4096 && i64::from(w) * i64::from(h) <= 4096 * 4096
}

impl BruteforcerPlanner {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_new(
        game: &mut Game,
        fast_root_snap: &Rc<FastSearchSnapshot>,
        analysis: &RoomAnalysis,
        goal_mode: ShortcutGoalMode,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        vks: &ShortcutVks,
        mouse_pos: (i32, i32),
        config: &ShortcutFinderConfig,
        cache: Option<&CachedSurrogateRoom>,
        lang: Language,
    ) -> Option<Self> {
        let rw = analysis.room_w;
        let rh = analysis.room_h;
        if !brute_room_size_supported(rw, rh) {
            return None;
        }
        if analysis.moving_solid_count > 0 || !analysis.mechanics.is_empty() {
            return None;
        }
        let goal_warp_moving = match goal_mode {
            ShortcutGoalMode::Auto => analysis.has_moving_warps,
            ShortcutGoalMode::SpecificObject(target_oid) | ShortcutGoalMode::SpecificEntry { object_index: target_oid, .. } => {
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
            _ => false,
        };
        if goal_warp_moving {
            return None;
        }

        let (goal_bboxes, default_goal_label) = resolve_goal_bboxes(game, analysis, goal_mode, lang)?;
        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let pw = rw_u + 1;

        let static_geom_hash = compute_static_geom_hash(analysis);
        let cache_hit = cache.filter(|c| {
            c.room_id == analysis.room_id
                && c.room_w == rw
                && c.room_h == rh
                && c.player_obj_override == record_settings.player_object_override
                && c.player_mask_override == record_settings.player_mask_override
                && c.record_settings_rev == record_settings.revision
                && c.static_geom_hash == static_geom_hash
        });

        let surr_phys = {
            // Identical geometry does not imply identical player scripts or
            // power-ups. Prefer fresh measurements at the current TAS frame.
            let rel = analysis.player_bbox_rel;
            let mut solid_px = vec![0u8; rw_u * rh_u];
            for &[l, t, r, b] in &analysis.static_solids {
                for py in t.clamp(0, rh - 1)..=b.clamp(0, rh - 1) {
                    let off = (py as usize) * rw_u;
                    for px in l.clamp(0, rw - 1)..=r.clamp(0, rw - 1) {
                        solid_px[off + (px as usize)] = 1;
                    }
                }
            }
            let solid_pref = build_pref_map(&solid_px, rw_u, rh_u);
            let mut hazard_px = vec![0u8; rw_u * rh_u];
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                if classifier.category_of(inst.object_index.get()) == HitboxCategory::Hazard {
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
            let plat_pref = if analysis.static_platforms.is_empty() {
                Vec::new()
            } else {
                let mut plat_px = vec![0u8; rw_u * rh_u];
                for &[l, t, r, b] in &analysis.static_platforms {
                    for py in t.clamp(0, rh - 1)..=b.clamp(0, rh - 1) {
                        let off = (py as usize) * rw_u;
                        for px in l.clamp(0, rw - 1)..=r.clamp(0, rw - 1) {
                            plat_px[off + (px as usize)] = 1;
                        }
                    }
                }
                build_pref_map(&plat_px, rw_u, rh_u)
            };
            let plat_opt = if plat_pref.is_empty() { None } else { Some(plat_pref.as_slice()) };
            let mut probe_analysis;
            let analysis = if analysis.moving_hazard_count > 0 {
                probe_analysis = analysis.clone();
                probe_analysis.moving_hazard_count = 0;
                &probe_analysis
            } else { analysis };
            let probe = |g: &mut Game, snap: &FastSearchSnapshot, cls: &mut ObjectClassifier| {
                SurrogatePhysics::probe(
                    g, snap, cls, record_settings, analysis, vks, mouse_pos, &solid_pref,
                    &hazard_pref, plat_opt, &analysis.static_platforms, pw, rel, rw, rh,
                )
            };
            let mut measured = probe(game, fast_root_snap, classifier).or_else(|| cache_hit.map(|c| c.phys));
            if measured.is_none() {
                // A low ceiling or a spike can interrupt the four-frame jump
                // sample before its gravity and release speed can be measured.
                // Measure in an isolated snapshot on a clear ledge. Never use
                // the sample as a search root or as part of the solution.
                fast_root_snap.restore(game);
                let (iid, _, x, y, ..) = inspect_player_basic(game, classifier)?;
                let clear = |px, py| {
                    !rect_hit_solid(&solid_pref, pw, rel, rw, rh, px, py)
                        && !rect_hit_hazard(&hazard_pref, pw, rel, rw, rh, px, py)
                };
                let mut spots = Vec::new();
                for ledge in &analysis.standable_ledges {
                    let py = ledge.y - 1 - rel[3];
                    if py + rel[1] < 32 || py >= rh { continue; }
                    for px in (ledge.x0.max(-rel[0])..=ledge.x1.min(rw - 1 - rel[2])).step_by(4) {
                        if !(0..=32).all(|dy| clear(px, py - dy)) { continue; }
                        let space = [-1, 1].iter().any(|dir| (1..=12).all(|dx| {
                            let sx = px + dir * dx;
                            sx >= 0 && sx < rw && clear(sx, py)
                        }));
                        if space {
                            let distance = (x - f64::from(px)).hypot(y - f64::from(py));
                            spots.push((distance as i32, px, py));
                        }
                    }
                }
                spots.sort_unstable();
                let mut tried = Vec::new();
                for (_, px, py) in spots {
                    if tried.iter().any(|&(tx, ty): &(i32, i32)| ty == py && (tx - px).abs() < 24) { continue; }
                    tried.push((px, py));
                    fast_root_snap.restore(game);
                    let mut it = game.room.instance_list.iter_by_drawing();
                    while let Some(h) = it.next(&game.room.instance_list) {
                        let inst = game.room.instance_list.get(h);
                        if inst.id.get() != iid { continue; }
                        inst.x.set(px.into());
                        inst.y.set(py.into());
                        inst.vspeed.set(0.into());
                        inst.hspeed.set(0.into());
                        inst.bbox_is_stale.set(true);
                        let sample = FastSearchSnapshot::capture(game);
                        measured = probe(game, &sample, classifier);
                        break;
                    }
                    if measured.is_some() || tried.len() >= 4 { break; }
                }
                fast_root_snap.restore(game);
                #[cfg(test)]
                println!("LEDGE PROBE: tried={tried:?} result={measured:?}");
            }
            measured?
        };

        let mut phys = BrutePhysicsParams::from_surrogate(&surr_phys, config.allow_cactus, config.allow_dual_shift);
        phys.use_water_gravity_offset = config.use_water_gravity_offset;
        // Probe player extra jump count if >1 (infinite jump or multi-jump) via djump field if needed
        fast_root_snap.restore(game);
        let start_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
        let root_held = read_held_mask_from_game(game, vks);
        if let Some(dj_val) = start_si.djump {
            if dj_val > 1.5 && dj_val < 20.0 {
                phys.max_jumps = (dj_val.round() as i16) + 1;
            }
        }

        let top_pad = probe_top_oob_pad(
            game,
            fast_root_snap,
            classifier,
            record_settings,
            analysis,
            &goal_bboxes,
            vks,
            mouse_pos,
            config.wrap_vertical,
        );

        let (water_overrides, probed_water_grav_offset) = if !analysis.static_waters.is_empty() {
            probe_water_mechanics(
                game,
                fast_root_snap,
                classifier,
                record_settings,
                analysis,
                &phys,
                surr_phys.initial_inverted,
                root_held,
                vks,
                mouse_pos,
            )
        } else {
            (BTreeMap::new(), false)
        };
        phys.use_water_gravity_offset |= probed_water_grav_offset;

        fast_root_snap.restore(game);
        let flags = (game.virtual_fs,game.speculative_sim,game.renderer.set_suppress_draws(true),game.audio.set_suppress_output(true));
        game.virtual_fs = true;
        game.speculative_sim = true;
        let forecast = forecast_spikes(game,classifier,analysis,vks,mouse_pos);
        game.virtual_fs = flags.0;
        game.speculative_sim = flags.1;
        game.renderer.set_suppress_draws(flags.2);
        game.audio.set_suppress_output(flags.3);
        fast_root_snap.restore(game);
        let spikes = forecast?;
        #[cfg(test)]
        println!("SPIKES {} forecast {:?}",spikes.len(), spikes.first().map(|s|s.positions.len()));
        let build_map = |game: &Game, classifier: &ObjectClassifier, skip_ice: &[[i32; 4]]| BruteCollisionMap::build_from_game(
            game,
            classifier,
            record_settings,
            analysis,
            &goal_bboxes,
            goal_mode,
            if config.strict_clearance || config.min_clearance_px > 0.05 { config.min_clearance_px } else { 0.0 },
            config.wrap_horizontal,
            config.wrap_vertical,
            top_pad,
            &[],
            &water_overrides, skip_ice,
        );

        let mut map = build_map(game,classifier,&[]);
        let mut start_flags = if start_si.facing_right { FL_FACING_RIGHT } else { 0 };
        // Some runners initialize gravity after the very first movement.
        // Compare identical grounded jumps now and after one neutral frame.
        if start_si.vspeed.abs() < 1e-6 && root_held == 0 {
            let prev_vfs = game.virtual_fs;
            let prev_spec = game.speculative_sim;
            let prev_draw = game.renderer.set_suppress_draws(true);
            let prev_audio = game.audio.set_suppress_output(true);
            game.virtual_fs = true;
            game.speculative_sim = true;
            let mut sample = |keys: &[u16]| SurrogatePhysics::step_real_seq(
                game, fast_root_snap, vks, mouse_pos, classifier, record_settings, analysis, keys,
            );
            let immediate = sample(&[MASK_JUMP]);
            let delayed = sample(&[0, MASK_JUMP, MASK_JUMP]);
            fast_root_snap.restore(game);
            game.virtual_fs = prev_vfs;
            game.speculative_sim = prev_spec;
            game.renderer.set_suppress_draws(prev_draw);
            game.audio.set_suppress_output(prev_audio);
            if let (Some(now), Some(later)) = (immediate, delayed) {
                let sign = if surr_phys.initial_inverted { -1.0 } else { 1.0 };
                let v = now[0].2 * sign;
                if (later[0].1 - start_si.y).abs() < 1e-6 && v < -1.5
                    && (v + phys.first_jump - phys.gravity).abs() < 1e-6
                    && ((later[1].2 - now[0].2) * sign - phys.gravity).abs() < 1e-6
                    && ((later[2].2 - later[1].2) * sign - phys.gravity).abs() < 1e-6
                {
                    phys.first_jump = snap_clean_f64(-v);
                    start_flags |= FL_SKIP_INITIAL_GRAVITY;
                }
            }
        }
        if start_si.djump.map_or(phys.max_jumps >= 2, |d| d > 0.0) {
            start_flags |= FL_CAN_DJUMP;
        }
        if surr_phys.initial_inverted {
            start_flags |= FL_INV_GRAV | FL_PARENT_INV_GRAV;
        }
        let l_root = (root_held & MASK_JUMP) != 0;
        let r_root = (root_held & MASK_JUMP_RSHIFT) != 0;
        if l_root || r_root {
            start_flags |= FL_JUMP_HELD;
        }
        if l_root && r_root {
            start_flags |= FL_JUMP_HELD2;
        }
        let init_ref_mask = compute_init_used_ref_for_brute(&map, gm8_round(start_si.x), gm8_round(start_si.y));
        let root_state = BruteState {
            x: map.wrap_x(gm8_round(start_si.x)),
            y: map.wrap_y_f64(start_si.y),
            vspeed: start_si.vspeed,
            flags: start_flags,
            jumps_left: if (start_flags & FL_CAN_DJUMP) != 0 { phys.air_jumps_after_ground() } else { 0 },
            used_ref: init_ref_mask,
        };

        let mut heuristic = BruteHeuristic::build(
            &map,
            &phys,
            Some((root_state.x, map.pixel_y(root_state.y))),
            start_si.vspeed,
            surr_phys.initial_inverted,
        );

        let mut root_h = heuristic.at_state(&map, &phys, &root_state);
        if root_h == u16::MAX && heuristic.gravity_restricted {
            heuristic = BruteHeuristic::build_unconstrained_box(
                &map, &phys, start_si.vspeed, surr_phys.initial_inverted,
            );
            root_h = heuristic.at_state(&map, &phys, &root_state);
        }
        let mut ice = Vec::new();
        if config.allow_shoot {
            let mut lethal = Vec::new();
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let Some(obj) = game.assets.objects.get_asset(inst.object_index.get()) else {continue};
                let name = obj.name.decode(game.encoding);
                if name.eq_ignore_ascii_case("objDeathblock") {
                    let mask = if inst.mask_index.get() >= 0 {inst.mask_index.get()} else {inst.sprite_index.get()};
                    if let Some(bb) = compute_gm8_bbox_i32(inst, game.assets.sprites.get_asset(mask).map(|s|s.as_ref())) {
                        lethal.push(bb);
                    }
                }
                if name.eq_ignore_ascii_case("objIceblock") {
                    let mask = if inst.mask_index.get() >= 0 {inst.mask_index.get()} else {inst.sprite_index.get()};
                    if let Some(bb) = compute_gm8_bbox_i32(inst, game.assets.sprites.get_asset(mask).map(|s|s.as_ref())) {
                        ice.push(bb);
                    }
                }
            }
            let top: Vec<_> = lethal.into_iter().filter(|red| ice.iter().any(|base| base[0]==red[0] && (1..=2).contains(&(base[1]-red[3])))).collect();
            if !top.is_empty() {
                ice = if matches!(goal_mode, ShortcutGoalMode::CustomPoint(_, _)) {Vec::new()} else {top};
            } else if root_h != u16::MAX {ice.clear();}
            if !ice.is_empty() {
                map = build_map(game,classifier,&ice);
                heuristic = BruteHeuristic::build_unconstrained_box(&map,&phys,start_si.vspeed,surr_phys.initial_inverted);
                root_h = heuristic.at_state(&map,&phys,&root_state);
            }
        }
        if root_h == u16::MAX {
            return None;
        }

        let relay = RelayArchive::from_root(&map, &phys, root_state, root_h);

        let heatmap_cols = ((map.rw as usize) + HEATMAP_CELL - 1) / HEATMAP_CELL;
        let heatmap_rows = ((map.rh as usize) + HEATMAP_CELL - 1) / HEATMAP_CELL;
        let mut planner = Self {
            failed_repairs: HashSet::new(),
            ice, spikes, spike_rel: analysis.player_bbox_rel,
            calibration_attempts: 0,
            root_snap: Rc::clone(fast_root_snap),
            root_state,
            root_held,
            phys,
            surr_phys,
            map,
            heuristic,
            base_heuristic: None,
            goal_bboxes,
            goal_mode,
            default_goal_label,
            pass: None,
            relay,
            cached_visited_eps10: None,
            cached_visited_eps25: None,
            cached_links: None,
            cached_open: None,
            total_visited_completed: 0,
            best_global_partial: None,
            phase1_exhausted_no_cap: false,
            retried_box_heuristic: false,
            heatmap: Vec::new(),
            heatmap_max: 0,
            heatmap_cols,
            heatmap_rows,
            blocked_override: Vec::new(),
            initial_h_frames: f32::from(root_h.max(1)),
            lang,
        };

        let (eps, budget) = planner.map.initial_search_resolution(root_h);
        let timed = !planner.spikes.is_empty();
        let pass = planner.build_pass(
            1,
            if timed { 2 } else { 1 },
            1,
            if timed { 1 } else { eps },
            budget,
            vec![root_state],
            vec![Vec::new()],
            0,
            None,
            None,
            root_h,
        );
        planner.pass = Some(pass);

        #[cfg(test)]
        println!(
            "BRUTEFORCER INIT: start=({},{:.2},v={:.2},inv={}) phys=({:?}) goals={} top_pad={} root_h={}f tier={}",
            root_state.x,
            root_state.y,
            root_state.vspeed,
            surr_phys.initial_inverted,
            phys,
            planner.map.goal_pixels.len(),
            planner.map.top_pad,
            root_h,
            planner.heuristic.tier_label
        );

        Some(planner)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_pass(
        &mut self,
        pass_idx: u8,
        weight_num: usize,
        weight_den: usize,
        eps: i32,
        max_visited: usize,
        seed_states: Vec<BruteState>,
        seed_prefixes: Vec<Vec<u8>>,
        min_seed_g: usize,
        active_relay_lk: Option<RelayLedgeKey>,
        active_relay_mode: Option<RelayHopMode>,
        hop_h0: u16,
    ) -> AStarPassState {
        let track_refs = !self.map.refreshers_origin_bboxes.is_empty();
        let seed_refs: Vec<u64> = seed_states.iter().map(|s| s.used_ref).collect();
        let links = if let Some(mut cached) = self.cached_links.take() {
            cached.clear_for_seeds(&seed_refs);
            cached
        } else {
            PathLinkStore::new_multi_seed(track_refs, &seed_refs)
        };

        let visited = if eps == 10 {
            if let Some(mut cached) = self.cached_visited_eps10.take() {
                cached.clear();
                cached
            } else {
                VisitedStateSet::new(&self.map, &self.phys, 10)
            }
        } else if eps == 25 {
            if let Some(mut cached) = self.cached_visited_eps25.take() {
                cached.clear();
                cached
            } else {
                VisitedStateSet::new(&self.map, &self.phys, 25)
            }
        } else {
            VisitedStateSet::new(&self.map, &self.phys, eps)
        };

        let mut open = if let Some(mut cached) = self.cached_open.take() {
            cached.clear();
            cached
        } else {
            BucketOpenSet::new()
        };

        let use_base_h = active_relay_mode == Some(RelayHopMode::CleanFinish) && self.base_heuristic.is_some();
        let active_h = if use_base_h {
            self.base_heuristic.as_ref().unwrap_or(&self.heuristic)
        } else {
            &self.heuristic
        };
        let mut best_h = hop_h0;
        let mut best_pos = seed_states
            .first()
            .map_or((0, 0), |s| (s.x, self.map.pixel_y(s.y)));
        for (si, st) in seed_states.iter().enumerate() {
            let sh = active_h.at_state(&self.map, &self.phys, st);
            if sh != u16::MAX {
                if sh < best_h || (si == 0 && sh == best_h) {
                    best_h = sh;
                    best_pos = (st.x, self.map.pixel_y(st.y));
                }
                let sf = (usize::from(sh) * weight_num) / weight_den;
                open.push(sf, SearchNode::from_state(st, si as u32));
            }
        }

        AStarPassState {
            observations: Vec::new(),
            route_progress: RouteProgress::new(hop_h0),
            pass_idx,
            weight_num,
            weight_den,
            eps,
            max_visited,
            seed_states,
            seed_prefixes,
            min_seed_g,
            active_relay_lk,
            active_relay_mode,
            hop_h0,
            hop_best_new_h: if active_relay_lk.is_some_and(|lk| lk.is_air) || use_base_h {
                u16::MAX
            } else {
                hop_h0
            },
            use_base_h,
            settle_left: None,
            open,
            visited,
            links,
            root_visited: false,
            best_h,
            best_pos,
            best_node_idx: 0,
            expanded_since_trail: 0,
            pending_goal: None,
            replay_cursor: None,
            repair_cursor: None,
            desync_retries: 0,
            first_divergence: None,
            air_frontier: HashMap::new(),
        }
    }

    fn restart_with_physics(&mut self, updated: BrutePhysicsParams) -> Option<u16> {
        let root = self.root_state;
        let heuristic = BruteHeuristic::build(
            &self.map, &updated, Some((root.x, self.map.pixel_y(root.y))),
            root.vspeed, root.flags & FL_INV_GRAV != 0,
        );
        let h = heuristic.at_state(&self.map, &updated, &root);
        if h == u16::MAX {
            return None;
        }
        #[cfg(test)]
        println!("BRUTEFORCER RECALIBRATED: {updated:?}");
        self.drop_search_caches();
        self.phys = updated;
        self.heuristic = heuristic;
        self.base_heuristic = None;
        self.initial_h_frames = f32::from(h.max(1));
        self.retried_box_heuristic = false;
        self.phase1_exhausted_no_cap = false;
        self.best_global_partial = None;
        self.relay = RelayArchive::from_root(&self.map, &self.phys, root, h);
        self.heatmap.fill(0);
        self.heatmap_max = 0;
        let (eps, budget) = self.map.initial_search_resolution(h);
        self.pass = Some(self.build_pass(1, 1, 1, eps, budget, vec![root], vec![Vec::new()], 0, None, None, h));
        Some(h)
    }

    fn recycle_pass_buffers(&mut self, mut pass: AStarPassState) {
        self.total_visited_completed += pass.visited.count;
        pass.open.clear();
        self.cached_open = Some(pass.open);
        self.cached_links = Some(pass.links);
        pass.visited.clear();
        if pass.eps == 10 {
            self.cached_visited_eps10 = Some(pass.visited);
        } else if pass.eps == 25 {
            self.cached_visited_eps25 = Some(pass.visited);
        }
    }

    fn drop_search_caches(&mut self) {
        self.cached_visited_eps10 = None;
        self.cached_visited_eps25 = None;
        self.cached_links = None;
        self.cached_open = None;
    }

    #[cfg(test)]
    pub(super) fn force_capped_third_pass(&mut self) {
        let pass = self.pass.as_mut().unwrap();
        pass.pass_idx = 3;
        pass.max_visited = 1;
    }

    pub(super) fn visited_count(&self) -> usize {
        self.total_visited_completed + self.pass.as_ref().map_or(0, |p| p.visited.count)
    }

    pub(super) fn approx_bytes(&self) -> usize {
        let mut bytes = self.relay.approx_bytes();
        if let Some(p) = &self.pass {
            bytes += p.visited.approx_bytes() + p.links.approx_bytes() + p.open.approx_bytes();
        }
        if let Some(v) = &self.cached_visited_eps10 {
            bytes += v.approx_bytes();
        }
        if let Some(v) = &self.cached_visited_eps25 {
            bytes += v.approx_bytes();
        }
        if let Some(l) = &self.cached_links {
            bytes += l.approx_bytes();
        }
        if let Some(o) = &self.cached_open {
            bytes += o.approx_bytes();
        }
        bytes
    }

    pub(super) fn pass_number(&self) -> u8 {
        self.pass.as_ref().map_or(0, |p| p.pass_idx)
    }

    pub(super) fn snapshot_heatmap(&self, room_id: i32) -> Option<BruteHeatmapSnapshot> {
        if self.heatmap.is_empty() || self.heatmap_max == 0 {
            return None;
        }
        Some(BruteHeatmapSnapshot {
            room_id,
            cols: self.heatmap_cols,
            rows: self.heatmap_rows,
            cell_px: HEATMAP_CELL,
            counts: self.heatmap.clone(),
            max_count: self.heatmap_max,
            explore_spans: Vec::new(),
        })
    }

    fn reconstruct_full_inputs(pass: &AStarPassState, end_node: u32) -> Vec<u8> {
        let (seed_idx, seg) = pass.links.reconstruct_inputs_with_seed(end_node);
        let mut full = pass.seed_prefixes.get(seed_idx).cloned().unwrap_or_default();
        full.extend_from_slice(&seg);
        full
    }

    fn simulate_pre_states(&self, brute_inputs: &[u8]) -> Vec<BruteState> {
        let mut pre_states = Vec::with_capacity(brute_inputs.len());
        let mut cur = self.root_state;
        for &inp in brute_inputs {
            pre_states.push(cur);
            match step_brute_player(&cur, inp, &self.map, &self.phys, None) {
                Some(n) => cur = n,
                None => break,
            }
        }
        pre_states
    }

    fn build_trail_from_inputs(
        &self,
        inputs: &[u8],
        anchor_room: i32,
        prefix_traj: &[ShortcutTrajPoint],
    ) -> Vec<ShortcutTrajPoint> {
        let mut out = if !prefix_traj.is_empty() {
            prefix_traj.to_vec()
        } else {
            let root_inv = (self.root_state.flags & FL_INV_GRAV) != 0;
            let disp_y = self
                .map
                .wrap_y_f64(self.root_state.y + if root_inv { f64::from(self.map.inv_y_offset) } else { 0.0 });
            vec![ShortcutTrajPoint {
                room_id: anchor_room,
                x: self.root_state.x as f32,
                y: disp_y as f32,
                is_jump: false,
                is_shoot: false,
                is_mechanic: false,
            }]
        };
        let mut cur = self.root_state;
        for &inp in inputs {
            let Some(next) = step_brute_player(&cur, inp, &self.map, &self.phys, None) else {
                break;
            };
            let inv = (next.flags & FL_INV_GRAV) != 0;
            let disp_y = self.map.wrap_y_f64(next.y + if inv { f64::from(self.map.inv_y_offset) } else { 0.0 });
            out.push(ShortcutTrajPoint {
                room_id: anchor_room,
                x: next.x as f32,
                y: disp_y as f32,
                is_jump: (inp & BIN_JUMP) != 0,
                is_shoot: false,
                is_mechanic: false,
            });
            cur = next;
        }
        out
    }

    fn build_trail_from_node(
        &self,
        pass: &AStarPassState,
        end_node: u32,
        anchor_room: i32,
        prefix_traj: &[ShortcutTrajPoint],
    ) -> Vec<ShortcutTrajPoint> {
        let inputs = Self::reconstruct_full_inputs(pass, end_node);
        self.build_trail_from_inputs(&inputs, anchor_room, prefix_traj)
    }

    fn try_start_next_relay_hop(&mut self) -> Option<AStarPassState> {
        let step_x = self.relay.step_x;
        let mut best_choice: Option<((usize, u8, u16, RelayLedgeKey), RelayHopMode)> = None;
        let has_dead_zones = !self.relay.dead_zones.is_empty();

        for (&lk, e) in &self.relay.archive {
            if e.seeds.is_empty() {
                continue;
            }
            let (mode, pen, ref_h) = if lk.is_air {
                if e.attempts >= 2 {
                    continue;
                } else if e.attempts == 0 {
                    (RelayHopMode::W1Fresh, 56usize, e.best_h)
                } else if !e.tried_w2 {
                    (RelayHopMode::W2Probe, 90usize, e.best_h)
                } else {
                    continue;
                }
            } else {
                let mut clean_fin_h = None;
                if !e.tried_clean_finish
                    && self.relay.shed_count == 0
                    && has_dead_zones
                {
                    if let Some(base_h_ref) = self.base_heuristic.as_ref() {
                        let mut min_bh = u16::MAX;
                        let mut has_deep = false;
                        for seed in e.seeds.values() {
                            if seed.total_g >= 240 {
                                has_deep = true;
                                let bh = base_h_ref.at_state(&self.map, &self.phys, &seed.state);
                                if bh < min_bh {
                                    min_bh = bh;
                                }
                            }
                        }
                        if has_deep && min_bh <= 90 && min_bh.saturating_add(15) <= e.best_h {
                            clean_fin_h = Some(min_bh);
                        }
                    }
                }
                if let Some(min_bh) = clean_fin_h {
                    (RelayHopMode::CleanFinish, 0usize, min_bh)
                } else {
                    if e.attempts >= 6 {
                        continue;
                    }
                    let mut has_new_mod_x = false;
                    let mut has_new_yband = false;
                    'seed_scan: for &k in e.seeds.keys() {
                        if !e.tried_subk.contains(&k) {
                            if !e.tried_subk.iter().any(|tk| tk.mod_x == k.mod_x) {
                                has_new_mod_x = true;
                                break 'seed_scan;
                            }
                            let yb = RelayArchive::yband(k.yb25);
                            if !e.tried_subk.iter().any(|tk| tk.mod_x == k.mod_x && RelayArchive::yband(tk.yb25) == yb)
                            {
                                has_new_yband = true;
                            }
                        }
                    }

                    if e.attempts == 0 || has_new_mod_x {
                        (RelayHopMode::W1Fresh, usize::from(e.attempts) * 30, e.best_h)
                    } else if e.need_eps25 && !e.tried_eps25 {
                        (RelayHopMode::Eps25, 20, e.best_h)
                    } else if !e.tried_w2 {
                        (RelayHopMode::W2Probe, 45, e.best_h)
                    } else if has_new_yband {
                        (RelayHopMode::ValignW1, 75 + usize::from(e.attempts) * 45, e.best_h)
                    } else if !e.tried_eps25 {
                        (RelayHopMode::Eps25, 120 + usize::from(e.attempts) * 45, e.best_h)
                    } else {
                        continue;
                    }
                }
            };

            let score = usize::from(ref_h) + pen;
            let cand_key = (score, u8::from(lk.is_air), ref_h, lk);
            if best_choice.as_ref().map_or(true, |(bk, _)| cand_key < *bk) {
                best_choice = Some((cand_key, mode));
            }
        }

        let ((_, _, h0, best_lk), mode) = best_choice?;
        let e = self.relay.archive.get_mut(&best_lk)?;
        if mode == RelayHopMode::CleanFinish {
            e.tried_clean_finish = true;
        } else {
            e.attempts = e.attempts.saturating_add(1);
        }

        let (wn, wd, eps, cap_vis) = match mode {
            RelayHopMode::CleanFinish => (3usize, 2usize, 10i32, RELAY_W1_MAX_VISITED),
            RelayHopMode::W2Probe => {
                e.tried_w2 = true;
                (
                    2usize,
                    1usize,
                    10i32,
                    if best_lk.is_air { RELAY_AIR_W2_MAX_VISITED } else { RELAY_W2_MAX_VISITED },
                )
            },
            RelayHopMode::Eps25 => {
                e.tried_eps25 = true;
                (1usize, 1usize, 25i32, RELAY_EPS25_MAX_VISITED)
            },
            RelayHopMode::W1Fresh | RelayHopMode::ValignW1 => (
                1usize,
                1usize,
                10i32,
                if best_lk.is_air { RELAY_AIR_W1_MAX_VISITED } else { RELAY_W1_MAX_VISITED },
            ),
        };

        let base_h_ref = self.base_heuristic.as_ref();
        // Pick at most 1 best seed per (x % step_x), ordered deterministically
        let mut by_mod: BTreeMap<u8, ((u8, u8, u16, i32, usize, RelaySeedKey), RelaySeed)> = BTreeMap::new();
        for (&sub_k, val) in &e.seeds {
            let prio = match mode {
                RelayHopMode::CleanFinish => {
                    let bh = base_h_ref.map_or(val.h, |h| h.at_state(&self.map, &self.phys, &val.state));
                    (0u8, 0u8, bh, (i32::from(sub_k.yb25) - 5).abs(), val.total_g, sub_k)
                },
                RelayHopMode::ValignW1 => {
                    let yb = RelayArchive::yband(sub_k.yb25);
                    let band_tried = e.tried_subk.iter().any(|tk| tk.mod_x == sub_k.mod_x && RelayArchive::yband(tk.yb25) == yb);
                    (
                        u8::from(band_tried),
                        u8::from(e.tried_subk.contains(&sub_k)),
                        val.h,
                        0i32,
                        val.total_g,
                        sub_k,
                    )
                },
                RelayHopMode::W1Fresh => {
                    let m3_tried = e.tried_subk.iter().any(|tk| tk.mod_x == sub_k.mod_x);
                    (
                        u8::from(m3_tried),
                        0u8,
                        val.h,
                        (i32::from(sub_k.yb25) - 5).abs(),
                        val.total_g,
                        sub_k,
                    )
                },
                RelayHopMode::W2Probe | RelayHopMode::Eps25 => (
                    0u8,
                    u8::from(e.tried_subk.contains(&sub_k)),
                    val.h,
                    (i32::from(sub_k.yb25) - 3).abs(),
                    val.total_g,
                    sub_k,
                ),
            };
            if by_mod.get(&sub_k.mod_x).map_or(true, |(bp, _)| prio < *bp) {
                by_mod.insert(sub_k.mod_x, (prio, val.clone()));
            }
        }

        let mut seed_states = Vec::with_capacity(step_x as usize);
        let mut seed_prefixes = Vec::with_capacity(step_x as usize);
        let mut min_seed_g = usize::MAX;
        for (_, ((_, _, _, _, _, sub_k), seed)) in by_mod {
            if mode != RelayHopMode::CleanFinish {
                e.tried_subk.insert(sub_k);
            }
            min_seed_g = min_seed_g.min(seed.total_g);
            seed_states.push(seed.state);
            seed_prefixes.push(seed.prefix_inputs);
        }
        if seed_states.is_empty() {
            return None;
        }
        if min_seed_g == usize::MAX {
            min_seed_g = 0;
        }

        // Water and vine contacts create many nearly identical sliding states.
        // Group by pixel and integer velocity for the initial relay sweep only.
        // Keep exact f64 physics and the subpixel retries for tight alignments.
        let (wn, wd, eps) = if self.map.has_waters && self.map.has_vines
            && matches!(mode, RelayHopMode::W1Fresh | RelayHopMode::CleanFinish)
        {
            (3, 1, 1)
        } else {
            (wn, wd, eps)
        };
        Some(self.build_pass(
            2,
            wn,
            wd,
            eps,
            cap_vis,
            seed_states,
            seed_prefixes,
            min_seed_g,
            Some(best_lk),
            Some(mode),
            h0,
        ))
    }

    fn find_gradient_ahead_choke(&self, bx: i32, by: i32, max_steps: usize, max_dist_px: i32) -> (i32, i32) {
        let inv = (self.root_state.flags & FL_INV_GRAV) != 0;
        let rw = self.map.rw;
        let rh = self.map.rh;
        let rw_u = rw as usize;
        let mut cx = bx.clamp(0, rw - 1);
        let mut cy = by.clamp(0, rh - 1);
        let mut cur_h = self.heuristic.at(&self.map, cx, f64::from(cy), inv);
        if cur_h == u16::MAX || cur_h <= 4 {
            return (cx, cy);
        }
        for _ in 0..max_steps {
            let mut best = None;
            let mut best_nh = cur_h;
            for dy in (-10..=10).step_by(2) {
                let ny = cy + dy;
                if !self.map.wrap_v && (ny < 0 || ny >= rh) {
                    continue;
                }
                let wy = if self.map.wrap_v { ny.rem_euclid(rh) } else { ny };
                let row_off = (wy as usize) * rw_u;
                for dx in (-8..=8).step_by(2) {
                    let nx = cx + dx;
                    if !self.map.wrap_h && (nx < 0 || nx >= rw) {
                        continue;
                    }
                    let wx = if self.map.wrap_h { nx.rem_euclid(rw) } else { nx };
                    if (self.map.cells[row_off + (wx as usize)] & (COL_SOLID | COL_KILLER)) != 0 {
                        continue;
                    }
                    let nh = self.heuristic.at(&self.map, wx, f64::from(wy), inv);
                    if nh < best_nh {
                        best_nh = nh;
                        best = Some((wx, wy));
                    }
                }
            }
            let Some((nx, ny)) = best else {
                break;
            };
            if best_nh <= 4 {
                break;
            }
            cx = nx;
            cy = ny;
            cur_h = best_nh;
            if (cx - bx).abs().max((cy - by).abs()) >= max_dist_px {
                break;
            }
        }
        (cx, cy)
    }

    fn apply_dead_zone_escape(&mut self, bx: i32, by: i32, from_pos: Option<(i32, i32)>) -> bool {
        let root_inv = (self.root_state.flags & FL_INV_GRAV) != 0;
        let check_pos = self
            .relay
            .anchor_pos
            .unwrap_or((self.root_state.x, self.map.pixel_y(self.root_state.y)));
        let old_h_stall = self.heuristic.at(&self.map, bx, f64::from(by), root_inv);
        let stall_g: usize = {
            let mut near_best: Option<(u16, usize)> = None;
            let mut any_best: Option<(u16, usize)> = None;
            for (lk, e) in &self.relay.archive {
                if lk.is_air || e.seeds.is_empty() {
                    continue;
                }
                let Some(min_g) = e.seeds.values().map(|s| s.total_g).min() else {
                    continue;
                };
                if any_best.map_or(true, |(bh, _)| e.best_h < bh) {
                    any_best = Some((e.best_h, min_g));
                }
                if let Some((fx, fy)) = from_pos {
                    let near = e.seeds.values().any(|s| {
                        (s.state.x - fx).abs() <= 48 && (self.map.pixel_y(s.state.y) - fy).abs() <= 48
                    });
                    if near && near_best.map_or(true, |(bh, _)| e.best_h < bh) {
                        near_best = Some((e.best_h, min_g));
                    }
                }
            }
            near_best.or(any_best).map_or(0, |(_, g)| g)
        };
        let (tx_near, ty_near) = self.find_gradient_ahead_choke(bx, by, 10, 24);
        let (tx_far, ty_far) = self.find_gradient_ahead_choke(bx, by, 20, 44);
        let make_bbox = |cx: i32, cy: i32, rad: i32| {
            let x0 = (cx - rad).clamp(0, (self.map.rw - 1 - 2 * rad).max(0));
            let y0 = (cy - rad).clamp(0, (self.map.rh - 1 - 2 * rad).max(0));
            let x1 = (x0 + 2 * rad).min(self.map.rw - 1);
            let y1 = (y0 + 2 * rad).min(self.map.rh - 1);
            [x0, y0, x1, y1]
        };
        let contains = |dz: &DeadZone, x: i32, y: i32| {
            x >= dz.bbox[0] && x <= dz.bbox[2] && y >= dz.bbox[1] && y <= dz.bbox[3]
        };
        let was_strict = self.heuristic.gravity_restricted;
        let try_apply_at = |zones: &[DeadZone], start_xy: (i32, i32)| -> Option<(BruteHeuristic, u16, u16)> {
            let new_h = if was_strict {
                BruteHeuristic::try_build_strict_with_dead_zones(
                    &self.map,
                    &self.phys,
                    Some(start_xy),
                    self.root_state.vspeed,
                    root_inv,
                    zones,
                )?
            } else {
                BruteHeuristic::build_with_dead_zones(
                    &self.map,
                    &self.phys,
                    Some(start_xy),
                    self.root_state.vspeed,
                    root_inv,
                    zones,
                )
            };
            let new_anchor_h = new_h.at(&self.map, start_xy.0, f64::from(start_xy.1), root_inv);
            if new_anchor_h == u16::MAX {
                None
            } else {
                let new_h_stall = new_h.at(&self.map, bx, f64::from(by), root_inv);
                Some((new_h, new_anchor_h, new_h_stall))
            }
        };
        let try_apply = |zones: &[DeadZone]| try_apply_at(zones, check_pos);

        let near_contains = |dz: &DeadZone, x: i32, y: i32, pad: i32| {
            x >= dz.bbox[0] - pad
                && x <= dz.bbox[2] + pad
                && y >= dz.bbox[1] - pad
                && y <= dz.bbox[3] + pad
        };
        let existing_idx = self.relay.dead_zones.iter().position(|dz| {
            dz.hard
                && (near_contains(dz, tx_near, ty_near, 8)
                    || near_contains(dz, tx_far, ty_far, 8)
                    || near_contains(dz, bx, by, 8))
        });

        let mut chosen: Option<(Vec<DeadZone>, BruteHeuristic, u16, usize, i32, i32)> = None;
        let mut expanded_existing_bbox: Option<[i32; 4]> = None;
        let mut any_unreachable = false;
        if let Some(idx) = existing_idx {
            let dz = self.relay.dead_zones[idx];
            if dz.hard && ((dz.bbox[2] - dz.bbox[0]) < 96 || (dz.bbox[3] - dz.bbox[1]) < 96) {
                let mut exp_bb = [
                    (dz.bbox[0] - 14).max(0),
                    (dz.bbox[1] - 14).max(0),
                    (dz.bbox[2] + 14).min(self.map.rw - 1),
                    (dz.bbox[3] + 14).min(self.map.rh - 1),
                ];
                if check_pos.0 >= exp_bb[0] - 2
                    && check_pos.0 <= exp_bb[2] + 2
                    && check_pos.1 >= exp_bb[1] - 2
                    && check_pos.1 <= exp_bb[3] + 2
                {
                    if check_pos.0 < dz.bbox[0] {
                        exp_bb[0] = dz.bbox[0];
                    }
                    if check_pos.0 > dz.bbox[2] {
                        exp_bb[2] = dz.bbox[2];
                    }
                    if check_pos.1 < dz.bbox[1] {
                        exp_bb[1] = dz.bbox[1];
                    }
                    if check_pos.1 > dz.bbox[3] {
                        exp_bb[3] = dz.bbox[3];
                    }
                }
                if exp_bb != dz.bbox {
                    expanded_existing_bbox = Some(exp_bb);
                    let mut cand = self.relay.dead_zones.clone();
                    cand[idx].bbox = exp_bb;
                    cand[idx].hard = true;
                    cand[idx].created_at_g = cand[idx].created_at_g.max(stall_g);
                    if let Some((h, rh, h_stall)) = try_apply(&cand) {
                        if h_stall > old_h_stall || rh > self.relay.root_h {
                            chosen = Some((cand, h, rh, idx, tx_far, ty_far));
                        }
                    } else {
                        any_unreachable = true;
                    }
                }
            }
        }
        if chosen.is_none() && self.relay.dead_zones.len() < MAX_DEAD_ZONES {
            let mut best_hard: Option<(u16, u16, Vec<DeadZone>, BruteHeuristic, usize, i32, i32)> = None;
            for (cx, cy, rad) in [
                (tx_near, ty_near, 16),
                (tx_far, ty_far, 18),
                (bx, by, 20),
                (tx_near, ty_near, 24),
            ] {
                let mut cand = self.relay.dead_zones.clone();
                let cidx = cand.len();
                cand.push(DeadZone {
                    bbox: make_bbox(cx, cy, rad),
                    hard: true,
                    created_at_g: stall_g,
                });
                if let Some((h, rh, h_stall)) = try_apply(&cand) {
                    if h_stall >= old_h_stall.saturating_add(2) || rh >= self.relay.root_h.saturating_add(4) {
                        best_hard = Some((h_stall, rh, cand, h, cidx, cx, cy));
                        break;
                    }
                } else {
                    any_unreachable = true;
                }
            }
            if let Some((_, rh, cand, h, cidx, cx, cy)) = best_hard {
                chosen = Some((cand, h, rh, cidx, cx, cy));
            } else {
                if any_unreachable {
                    // Approach-segment blocker for cut-vertex stalls: when blocking (bx, by) or ahead
                    // disconnects the graph, seal the approach segment from a single upstream origin
                    // to (bx, by) so the stall ledge reroutes while keeping shared paths open.
                    let single_origin = from_pos
                        .filter(|&(sx, sy)| (sx - bx).abs().max((sy - by).abs()) >= 36)
                        .or_else(|| {
                            self.relay
                                .archive
                                .iter()
                                .filter(|(k, e)| !k.is_air && !e.seeds.is_empty())
                                .min_by_key(|(_, e)| e.best_h)
                                .and_then(|(_, e)| e.seeds.values().min_by_key(|s| s.h))
                                .map(|s| (s.state.x, self.map.pixel_y(s.state.y)))
                                .filter(|&(sx, sy)| (sx - bx).abs().max((sy - by).abs()) >= 36)
                        });
                    let mut best_approach: Option<(u16, u16, Vec<DeadZone>, BruteHeuristic, usize, i32, i32)> = None;
                    if let Some((sx, sy)) = single_origin {
                        let old_h_from = self.heuristic.at(&self.map, sx, f64::from(sy), root_inv);
                        if old_h_from != u16::MAX {
                            for (num_s, num_b, rad) in [(50, 50, 18), (65, 35, 18)] {
                                let mx = (sx * num_s + bx * num_b) / 100;
                                let my = (sy * num_s + by * num_b) / 100;
                                let bb = make_bbox(mx, my, rad);
                                if (sx >= bb[0] && sx <= bb[2] && sy >= bb[1] && sy <= bb[3])
                                    || (check_pos.0 >= bb[0]
                                        && check_pos.0 <= bb[2]
                                        && check_pos.1 >= bb[1]
                                        && check_pos.1 <= bb[3])
                                {
                                    continue;
                                }
                                let mut cand = self.relay.dead_zones.clone();
                                let cidx = cand.len();
                                cand.push(DeadZone {
                                    bbox: bb,
                                    hard: true,
                                    created_at_g: stall_g,
                                });
                                if let Some((h, rh, _)) = try_apply(&cand) {
                                    let new_h_from = h.at(&self.map, sx, f64::from(sy), root_inv);
                                    if new_h_from != u16::MAX && new_h_from >= old_h_from.saturating_add(8) {
                                        let better = best_approach
                                            .as_ref()
                                            .map_or(true, |(bf, brh, ..)| (new_h_from, rh) > (*bf, *brh));
                                        if better {
                                            best_approach = Some((new_h_from, rh, cand, h, cidx, mx, my));
                                        }
                                        if new_h_from >= old_h_from.saturating_add(30) {
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some((_, rh, cand, h, cidx, cx, cy)) = best_approach {
                        chosen = Some((cand, h, rh, cidx, cx, cy));
                    }
                }
                if chosen.is_none() {
                    let already_soft = self
                        .relay
                        .dead_zones
                        .iter()
                        .any(|dz| !dz.hard && (contains(dz, tx_near, ty_near) || contains(dz, bx, by)));
                    if !already_soft {
                        let mut cand = self.relay.dead_zones.clone();
                        let cidx = cand.len();
                        cand.push(DeadZone {
                            bbox: make_bbox(tx_near, ty_near, 18),
                            hard: false,
                            created_at_g: stall_g,
                        });
                        if let Some((h, rh, h_stall)) = try_apply(&cand) {
                            if h_stall >= old_h_stall.saturating_add(4)
                                && rh < self.relay.root_h.saturating_add(DEAD_ZONE_STEP_PENALTY)
                            {
                                chosen = Some((cand, h, rh, cidx, tx_near, ty_near));
                            }
                        }
                    }
                }
            }
        }

        let mut did_shed_early = false;
        let mut shed_min_g = 0usize;
        let mut shed_max_g = 0usize;
        let mut shed_anchor_pos: Option<(i32, i32)> = None;

        // Deep-frontier regression shedding: if a newly chosen dead zone strands the deep
        // frontier and regresses global_best_h because stale early dead zones sealed the real
        // mid-room corridor, check whether keeping only recent deep-frontier dead zones reopens it.
        if let Some((ref cand_all, ref h_all, _, _, log_cx, log_cy)) = chosen {
            if self.relay.shed_count < 4 && cand_all.len() >= 4 {
                let old_glob_h = self.relay.global_best_h;
                let mut max_deep_g = 0usize;
                let mut new_glob_h_all = u16::MAX;
                for (lk, e) in &self.relay.archive {
                    if lk.is_air || e.seeds.is_empty() {
                        continue;
                    }
                    if let Some(ledge_min_g) = e.seeds.values().map(|s| s.total_g).min() {
                        if ledge_min_g > max_deep_g {
                            max_deep_g = ledge_min_g;
                        }
                    }
                    for s in e.seeds.values() {
                        let sh = h_all.at_state(&self.map, &self.phys, &s.state);
                        if sh < new_glob_h_all {
                            new_glob_h_all = sh;
                        }
                    }
                }
                if max_deep_g >= self.relay.last_shed_g.saturating_add(250)
                    && (new_glob_h_all == u16::MAX || new_glob_h_all >= old_glob_h.saturating_add(30))
                {
                    let min_keep_g = max_deep_g.saturating_sub(180).max(max_deep_g / 2);
                    let mut deep_old_h = u16::MAX;
                    let mut deep_new_h_all = u16::MAX;
                    let mut best_deep_anchor: Option<(u16, BruteState)> = None;
                    for (lk, e) in &self.relay.archive {
                        if lk.is_air || e.seeds.is_empty() {
                            continue;
                        }
                        let ledge_min_g = e.seeds.values().map(|s| s.total_g).min().unwrap_or(0);
                        if ledge_min_g < min_keep_g {
                            continue;
                        }
                        for s in e.seeds.values() {
                            let oh = self.heuristic.at_state(&self.map, &self.phys, &s.state);
                            if oh < deep_old_h {
                                deep_old_h = oh;
                            }
                            if oh != u16::MAX && best_deep_anchor.as_ref().map_or(true, |(b, _)| oh < *b) {
                                best_deep_anchor = Some((oh, s.state));
                            }
                            let nh = h_all.at_state(&self.map, &self.phys, &s.state);
                            if nh < deep_new_h_all {
                                deep_new_h_all = nh;
                            }
                        }
                    }
                    let deep_stranded = deep_old_h != u16::MAX
                        && (deep_new_h_all == u16::MAX || deep_new_h_all >= deep_old_h.saturating_add(60));
                    if deep_stranded {
                        if let Some((_, anchor_st)) = best_deep_anchor {
                            let anchor_xy = (anchor_st.x, self.map.pixel_y(anchor_st.y));
                            let recent_cutoff = stall_g.min(max_deep_g);
                            let cand_recent: Vec<DeadZone> = cand_all
                                .iter()
                                .copied()
                                .filter(|dz| dz.created_at_g.saturating_add(120) >= recent_cutoff)
                                .collect();
                            if !cand_recent.is_empty() && cand_recent.len() < cand_all.len() {
                                if let Some((h_shed, ah, _)) = try_apply_at(&cand_recent, anchor_xy) {
                                    let mut shed_deep_h = u16::MAX;
                                    for (lk, e) in &self.relay.archive {
                                        if lk.is_air || e.seeds.is_empty() {
                                            continue;
                                        }
                                        let ledge_min_g = e.seeds.values().map(|s| s.total_g).min().unwrap_or(0);
                                        if ledge_min_g < min_keep_g {
                                            continue;
                                        }
                                        for s in e.seeds.values() {
                                            let sh = h_shed.at_state(&self.map, &self.phys, &s.state);
                                            if sh < shed_deep_h {
                                                shed_deep_h = sh;
                                            }
                                        }
                                    }
                                    let much_better_than_stranded = shed_deep_h != u16::MAX
                                        && (deep_new_h_all == u16::MAX
                                            || shed_deep_h.saturating_add(40) <= deep_new_h_all)
                                        && (new_glob_h_all == u16::MAX
                                            || shed_deep_h.saturating_add(15) <= new_glob_h_all);
                                    if much_better_than_stranded {
                                        let last_idx = cand_recent.len() - 1;
                                        chosen = Some((cand_recent, h_shed, ah, last_idx, log_cx, log_cy));
                                        did_shed_early = true;
                                        shed_min_g = min_keep_g;
                                        shed_max_g = max_deep_g;
                                        shed_anchor_pos = Some(anchor_xy);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Finish-phase dead-zone shedding: if old start-side dead zones now block the real exit so
        // blocking the current finish-area stall disconnects the graph, shed early dead zones and
        // keep only the deep frontier ledges + the new stall blocker.
        let min_dz_for_shed = if self.relay.shed_count == 0 { 5 } else { 2 };
        if chosen.is_none() && self.relay.shed_count < 4 && self.relay.dead_zones.len() >= min_dz_for_shed {
            let base_h_ref = self.base_heuristic.as_ref().unwrap_or(&self.heuristic);
            let base_h_stall = base_h_ref.at(&self.map, bx, f64::from(by), root_inv);
            if base_h_stall <= 90 {
                let mut max_deep_g = 0usize;
                for (lk, e) in &self.relay.archive {
                    if lk.is_air || e.seeds.is_empty() {
                        continue;
                    }
                    if let Some(mg) = e.seeds.values().map(|s| s.total_g).min() {
                        if mg > max_deep_g {
                            max_deep_g = mg;
                        }
                    }
                }
                if max_deep_g >= self.relay.last_shed_g.saturating_add(320) {
                    let min_keep_g = max_deep_g.saturating_sub(200).max(max_deep_g / 2);
                    let mut best_anchor: Option<(u16, BruteState)> = None;
                    for (lk, e) in &self.relay.archive {
                        if lk.is_air || e.seeds.is_empty() {
                            continue;
                        }
                        let min_g = e.seeds.values().map(|s| s.total_g).min().unwrap_or(0);
                        if min_g < min_keep_g {
                            continue;
                        }
                        for seed in e.seeds.values() {
                            let bh = base_h_ref.at_state(&self.map, &self.phys, &seed.state);
                            if bh != u16::MAX && best_anchor.as_ref().map_or(true, |(b, _)| bh < *b) {
                                best_anchor = Some((bh, seed.state));
                            }
                        }
                    }
                    if let Some((_, anchor_st)) = best_anchor {
                        let anchor_xy = (anchor_st.x, self.map.pixel_y(anchor_st.y));
                        let base_anchor_h = base_h_ref.at_state(&self.map, &self.phys, &anchor_st);
                        let mut fresh_boxes: Vec<([i32; 4], i32, i32)> = Vec::new();
                        if (anchor_xy.0 - bx).abs() >= 40 {
                            let mx = (anchor_xy.0 + bx) / 2;
                            let my_hi = anchor_xy.1.min(by).saturating_sub(24);
                            let my_mid = (anchor_xy.1 + by) / 2;
                            fresh_boxes.push((make_bbox(mx, my_hi, 30), mx, my_hi));
                            fresh_boxes.push((make_bbox(mx, my_mid, 26), mx, my_mid));
                        }
                        if let Some(exp_bb) = expanded_existing_bbox {
                            fresh_boxes.push((exp_bb, bx, by));
                        }
                        fresh_boxes.push((make_bbox(bx, by, 24), bx, by));
                        fresh_boxes.push((make_bbox(tx_near, ty_near, 22), tx_near, ty_near));
                        fresh_boxes.push((make_bbox(tx_far, ty_far, 22), tx_far, ty_far));
                        fresh_boxes.push((make_bbox(bx, by, 28), bx, by));

                        for (bb, cx, cy) in fresh_boxes {
                            if anchor_xy.0 >= bb[0]
                                && anchor_xy.0 <= bb[2]
                                && anchor_xy.1 >= bb[1]
                                && anchor_xy.1 <= bb[3]
                            {
                                continue;
                            }
                            let cand = vec![DeadZone {
                                bbox: bb,
                                hard: true,
                                created_at_g: stall_g,
                            }];
                            if let Some((h, ah, h_stall)) = try_apply_at(&cand, anchor_xy) {
                                if ah >= base_anchor_h.saturating_add(8)
                                    || h_stall >= base_h_stall.saturating_add(4)
                                {
                                    chosen = Some((cand, h, ah, 0, cx, cy));
                                    did_shed_early = true;
                                    shed_min_g = min_keep_g;
                                    shed_max_g = max_deep_g;
                                    shed_anchor_pos = Some(anchor_xy);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        let Some((zones, new_h, new_root_h, changed_idx, log_tx, log_ty)) = chosen else {
            return false;
        };
        #[cfg(not(test))]
        let _ = (changed_idx, log_tx, log_ty);

        self.relay.dead_zones = zones;
        if self.base_heuristic.is_none() {
            self.base_heuristic = Some(std::mem::replace(&mut self.heuristic, new_h));
        } else {
            self.heuristic = new_h;
        }
        self.relay.root_h = new_root_h;
        // Keep the best input prefix. Dead-zone penalties affect expansion
        // order only; progress is always scored on the original map.
        if did_shed_early {
            self.relay.shed_count = self.relay.shed_count.saturating_add(1);
            self.relay.last_shed_g = shed_max_g;
            self.relay.anchor_pos = shed_anchor_pos;
            self.relay.archive.retain(|k, e| {
                !k.is_air
                    && e.seeds
                        .values()
                        .map(|s| s.total_g)
                        .min()
                        .unwrap_or(0)
                        >= shed_min_g
            });
        } else {
            self.relay.archive.retain(|k, _| !k.is_air);
        }

        let mut best_glob = u16::MAX;
        for entry in self.relay.archive.values_mut() {
            let mut e_best = u16::MAX;
            for seed in entry.seeds.values_mut() {
                let sh = self.heuristic.at_state(&self.map, &self.phys, &seed.state);
                seed.h = sh;
                if sh < e_best {
                    e_best = sh;
                }
            }
            entry.best_h = e_best;
            entry.attempts = 0;
            entry.tried_w2 = false;
            entry.tried_eps25 = false;
            entry.need_eps25 = false;
            entry.tried_subk.clear();
            if e_best < best_glob {
                best_glob = e_best;
            }
        }
        self.relay.global_best_h = best_glob.min(new_root_h);
        self.relay.frontier_best_h = self.relay.global_best_h;
        self.relay.stalled_hops_on_global = 0;
        self.relay.stall_candidates.clear();

        #[cfg(test)]
        {
            let shed_tag = if did_shed_early {
                format!(" [SHED_EARLY #{}]", self.relay.shed_count)
            } else {
                String::new()
            };
            println!(
                "BRUTEFORCER DEAD-ZONE #{}{}: target=({},{}) from=({},{}) zone={:?} new_root_h={}f new_glob_h={}f ledges={}",
                self.relay.dead_zones.len(),
                shed_tag,
                log_tx,
                log_ty,
                bx,
                by,
                self.relay.dead_zones.get(changed_idx),
                new_root_h,
                self.relay.global_best_h,
                self.relay.archive.len()
            );
        }
        true
    }

    fn promote_air_frontier(&mut self, pass: &AStarPassState) {
        let mut air_count = self.relay.archive.keys().filter(|k| k.is_air).count();
        if air_count >= MAX_RELAY_AIR_ANCHORS || self.relay.archive.len() >= MAX_RELAY_ARCHIVED_LEDGES {
            return;
        }
        let (seed0_x, seed0_y) = pass
            .seed_states
            .first()
            .map_or((self.root_state.x, self.map.pixel_y(self.root_state.y)), |s| {
                (s.x, self.map.pixel_y(s.y))
            });

        let mut all_cands: Vec<(bool, u16, usize, i32, BruteState, u32)> = Vec::with_capacity(pass.air_frontier.len());
        for (&(_, _, has_air_j), &(vh, vg, st, node_idx)) in &pass.air_frontier {
            let py = self.map.pixel_y(st.y);
            let manhattan = (st.x - seed0_x).abs() + (py - seed0_y).abs();
            all_cands.push((has_air_j, vh, vg, manhattan, st, node_idx));
        }

        let mut chosen_items: Vec<(u16, usize, BruteState, u32, RelayLedgeKey)> = Vec::with_capacity(4);
        let mut used_keys: HashSet<RelayLedgeKey> = HashSet::with_capacity(8);

        let mut try_pick = |items: &[(bool, u16, usize, i32, BruteState, u32)], limit: usize| {
            let mut picked = 0usize;
            for &(_, vh, vg, _, st, node_idx) in items {
                if chosen_items.len() >= 4 || picked >= limit {
                    break;
                }
                let ry = self.map.pixel_y(st.y);
                let lk = RelayLedgeKey {
                    cell_x: st.x.div_euclid(32),
                    cell_y: ry.div_euclid(32),
                    inv: (st.flags & FL_INV_GRAV) != 0,
                    used_ref: st.used_ref,
                    is_air: true,
                };
                if pass.active_relay_lk == Some(lk) || !used_keys.insert(lk) {
                    continue;
                }
                chosen_items.push((vh, vg, st, node_idx, lk));
                picked += 1;
            }
        };

        let mut air_jump_sorted: Vec<_> = all_cands.iter().copied().filter(|c| c.0).collect();
        air_jump_sorted.sort_by_key(|c| (c.1, c.2, c.4.x));
        try_pick(&air_jump_sorted, 2);

        let mut overall_sorted = all_cands.clone();
        overall_sorted.sort_by_key(|c| (c.1, c.2, !c.0, c.4.x));
        try_pick(&overall_sorted, 2);

        all_cands.sort_by_key(|c| (!c.0, std::cmp::Reverse(c.3), c.1, c.2));
        try_pick(&all_cands, 2);

        for (v_h, v_g, st, node_idx, lk) in chosen_items {
            if !self.relay.archive.contains_key(&lk) {
                if air_count >= MAX_RELAY_AIR_ANCHORS || self.relay.archive.len() >= MAX_RELAY_ARCHIVED_LEDGES {
                    continue;
                }
                air_count += 1;
            }
            let ry = self.map.pixel_y(st.y);
            let yb25 = ((st.y - f64::from(ry)) * 25.0).round().clamp(-13.0, 13.0) as i8;
            let sub_k = RelaySeedKey {
                mod_x: st.x.rem_euclid(self.relay.step_x) as u8,
                yb25,
                on_plat: (st.flags & FL_ON_PLATFORM) != 0,
                facing: if self.map.has_vines { (st.flags & FL_FACING_RIGHT) != 0 } else { true },
            };
            let tot_g = pass.min_seed_g + v_g;
            let full_prefix = Self::reconstruct_full_inputs(pass, node_idx);
            let entry = self.relay.archive.entry(lk).or_insert_with(|| RelayLedgeEntry::new(v_h));
            if v_h < entry.best_h {
                entry.best_h = v_h;
            }
            let should_insert = match entry.seeds.get(&sub_k) {
                None => entry.seeds.len() < 48,
                Some(prev) => v_h < prev.h || (v_h == prev.h && tot_g < prev.total_g),
            };
            if should_insert {
                entry.seeds.insert(
                    sub_k,
                    RelaySeed {
                        h: v_h,
                        total_g: tot_g,
                        state: st,
                        prefix_inputs: full_prefix,
                    },
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn tick(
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
        live_trail: &mut Vec<ShortcutTrajPoint>,
        rollouts_run: &mut usize,
        simulated_frames: &mut u64,
        slice_start: Instant,
        budget_us: u64,
        prefix_traj: &[ShortcutTrajPoint],
        partial_out: &mut Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)>,
        heatmap_enabled: bool,
    ) -> BruteforcerTickResult {
        let Some(mut pass) = self.pass.take() else {
            return BruteforcerTickResult::Exhausted;
        };

        let mut candidates = [NeighborCandidate {
            state: self.root_state,
            input: 0,
            key: 0,
        }; 12];
        let diversification = attempt_number > 1 && !avoid_corridor_cells.is_empty();
        let mut hit_cap = false;
        let root_lk = RelayLedgeKey {
            cell_x: self.root_state.x.div_euclid(48),
            cell_y: self.map.pixel_y(self.root_state.y).div_euclid(16),
            inv: (self.root_state.flags & FL_INV_GRAV) != 0,
            used_ref: self.root_state.used_ref,
            is_air: false,
        };

        let deadline = slice_start + Duration::from_micros(budget_us);
        'search_loop: loop {
            for _ in 0..128 {
                if let Some(left) = pass.settle_left.as_mut().filter(|_| pass.pending_goal.is_none()) {
                    if *left == 0 {
                        break 'search_loop;
                    }
                    *left -= 1;
                }
                let Some((v_f, v_node)) = pass.pending_goal.take().or_else(|| pass.open.pop()) else {
                    break 'search_loop;
                };
                let ref_mask = pass.links.ref_mask_of(v_node.node_idx);
                let v_state = v_node.to_state(ref_mask);
                let v_inv = (v_state.flags & FL_INV_GRAV) != 0;
                let v_h = if pass.use_base_h {
                    self.base_heuristic.as_ref().unwrap_or(&self.heuristic)
                } else {
                    &self.heuristic
                }
                .at_state(&self.map, &self.phys, &v_state);
                if v_h == u16::MAX {
                    continue;
                }
                let h_term = (usize::from(v_h) * pass.weight_num) / pass.weight_den;
                let v_g = v_f.saturating_sub(h_term);
                let took_step = v_node.node_idx >= pass.links.seed_count as u32;

                // Goal reached check (require at least 1 simulated frame in this search pass)
                if took_step && self.map.on_warp_grav(v_state.x, v_state.y, (v_state.flags & FL_PARENT_INV_GRAV) != 0) {
                    let brute_inputs = Self::reconstruct_full_inputs(&pass, v_node.node_idx);
                    let pre_states = self.simulate_pre_states(&brute_inputs);
                    let mut gm8_masks = brute_inputs_to_gm8_masks_with_map(
                        &brute_inputs,
                        &pre_states,
                        self.root_held,
                        &self.phys,
                        Some(&self.map),
                    );
                    // Only the engine can confirm a destructible block actually melted.
                    for &[l,t,r,b] in &self.ice {
                        for (i,st) in pre_states.iter().enumerate().take(gm8_masks.len()) {
                            let dx = st.x - st.x.clamp(l,r);
                            if dx.abs() <= 80 && dx != 0 && (t-2..=b+2).contains(&gm8_round(st.y))
                                && ((st.flags & FL_FACING_RIGHT != 0) == (dx < 0)) {
                                #[cfg(test)]
                                println!("DIAG shot {i} {} {}",st.x,st.y);
                                gm8_masks[i] |= MASK_SHOOT_TAP;
                                break;
                            }
                        }
                    }
                    if let Some((verified_masks, goal_label, reach_room)) = self.verify_real_or_repair(
                        game,
                        classifier,
                        record_settings,
                        analysis,
                        vks,
                        initial_mouse_pos,
                        anchor_room,
                        &gm8_masks,
                        &pre_states,
                        &mut pass,
                        deadline,
                    ) {
                        *rollouts_run += 1;
                        let total_f = verified_masks.len();
                        let phash = hash_steps(&verified_masks);
                        *best_candidate = Some(CompleteCandidate {
                            node_idx: 0,
                            extra_frames: verified_masks,
                            total_frames: total_f,
                            min_hazard_px: None,
                            goal_label,
                            reach_room,
                            path_hash: phash,
                            notation_vertical: format_vertical_inputs(&brute_inputs, true),
                            notation_horizontal: format_horizontal_inputs(&brute_inputs),
                        });
                        *best_frontier_heur = 0.0;
                        *live_trail = self.build_trail_from_inputs(&brute_inputs, anchor_room, prefix_traj);
                        #[cfg(test)]
                        println!(
                            "BRUTEFORCER SOLVED pass={} hop={} frames={} visited={} total_visited={} mem={:.1}MB",
                            pass.pass_idx,
                            self.relay.hops_run,
                            brute_inputs.len(),
                            pass.visited.count,
                            self.total_visited_completed + pass.visited.count,
                            (pass.visited.approx_bytes() + pass.links.approx_bytes()) as f64 / (1024.0 * 1024.0)
                        );
                        self.drop_search_caches();
                        return BruteforcerTickResult::Solved;
                    }
                    if pass.replay_cursor.is_some() || pass.repair_cursor.is_some() {
                        pass.pending_goal = Some((v_f, v_node));
                        self.pass = Some(pass);
                        return BruteforcerTickResult::Continue;
                    }
                    if pass.first_divergence.is_some() && self.calibration_attempts < 2 {
                        self.calibration_attempts += 1;
                        if let Some(updated) = calibrate_motion(
                            &self.map, self.phys, &brute_inputs, &pre_states, &pass.observations,
                        ) {
                            if let Some(h) = self.restart_with_physics(updated) {
                                self.total_visited_completed += pass.visited.count;
                                *best_frontier_heur = f32::from(h);
                                *live_trail = prefix_traj.to_vec();
                                return BruteforcerTickResult::Recalibrated;
                            }
                        }
                    }
                    // A late mismatch need not invalidate hundreds of earlier
                    // inputs. Give the suffix one bounded, higher precision pass.
                    if pass.pass_idx == 1 && pass.eps <= ROOM_ROUTE_EPS && pass.min_seed_g == 0
                        && pass.weight_num == 1
                    {
                        if let Some(div) = pass.first_divergence.filter(|&i| i >= 128 && i >= brute_inputs.len() / 2) {
                            let start = div - 64;
                            let seed = pre_states[start];
                            let seed_h = self.heuristic.at_state(&self.map, &self.phys, &seed);
                            if seed_h != u16::MAX {
                                let prefix = brute_inputs[..start].to_vec();
                                self.best_global_partial = Some((seed_h, prefix.clone()));
                                *best_frontier_heur = f32::from(seed_h);
                                *live_trail = self.build_trail_from_inputs(&prefix, anchor_room, prefix_traj);
                                self.recycle_pass_buffers(pass);
                                let mut repair = self.build_pass(
                                    5, 5, 4, 2, PASS1_MAX_VISITED, vec![seed], vec![prefix],
                                    start, None, None, seed_h,
                                );
                                // Skip the inconsistent state only for this attempt.
                                let bad = &pre_states[div];
                                repair.visited.add(bad, bad.state_key(repair.eps, self.map.has_vines, self.phys.allow_cactus));
                                #[cfg(test)]
                                println!("BRUTEFORCER SUFFIX: divergence={div} resume={start}");
                                self.pass = Some(repair);
                                return BruteforcerTickResult::Continue;
                            }
                        }
                    }
                    if pass.desync_retries >= 4 {
                        if pass.first_divergence.is_some() && !analysis.static_refreshers.is_empty() {
                            return BruteforcerTickResult::NeedsRealPhysics;
                        }
                        break 'search_loop;
                    }
                    if Instant::now() >= deadline {
                        self.pass = Some(pass);
                        return BruteforcerTickResult::Continue;
                    }
                    continue;
                }

                if !pass.root_visited {
                    for i in 0..pass.seed_states.len() {
                        let st = pass.seed_states[i];
                        let rkey = st.state_key(pass.eps, self.map.has_vines, self.phys.allow_cactus);
                        pass.visited.add(&st, rkey);
                    }
                    pass.root_visited = true;
                }

                // Passively harvest grounded/vine/water anchor ledges in Phase 1 (Global Optimal) and Phase 2 (Relay)
                if took_step
                    && (pass.pass_idx == 1 || pass.pass_idx == 2)
                    && is_relay_anchor_state(&v_state, &self.map, &self.phys)
                {
                    let archive_h = if pass.use_base_h {
                        self.heuristic.at_state(&self.map, &self.phys, &v_state)
                    } else {
                        v_h
                    };
                    if archive_h != u16::MAX {
                        let ry = self.map.pixel_y(v_state.y);
                        let lk2 = RelayLedgeKey {
                            cell_x: v_state.x.div_euclid(48),
                            cell_y: ry.div_euclid(16),
                            inv: v_inv,
                            used_ref: v_state.used_ref,
                            is_air: false,
                        };
                        let origin_lk = pass.active_relay_lk.unwrap_or(root_lk);
                        let is_same_ledge =
                            !pass.use_base_h && lk2 == origin_lk && archive_h <= pass.hop_h0.saturating_add(6) && v_g <= 35;
                        let is_other_ledge = lk2 != origin_lk
                            && (self.relay.archive.contains_key(&lk2)
                                || self.relay.archive.len() < MAX_RELAY_ARCHIVED_LEDGES);
                        if is_other_ledge || is_same_ledge {
                            let yb25 = ((v_state.y - f64::from(ry)) * 25.0).round().clamp(-13.0, 13.0) as i8;
                            let sub_k = RelaySeedKey {
                                mod_x: v_state.x.rem_euclid(self.relay.step_x) as u8,
                                yb25,
                                on_plat: (v_state.flags & FL_ON_PLATFORM) != 0,
                                facing: if self.map.has_vines { (v_state.flags & FL_FACING_RIGHT) != 0 } else { true },
                            };
                            let tot_g = pass.min_seed_g + v_g;
                            let was_new_ledge = !self.relay.archive.contains_key(&lk2);
                            let e2 = self.relay.archive.entry(lk2).or_insert_with(|| RelayLedgeEntry::new(archive_h));
                            if archive_h < e2.best_h {
                                e2.best_h = archive_h;
                            }
                            let (should_insert, is_brand_new) = match e2.seeds.get(&sub_k) {
                                None => (e2.seeds.len() < 48, true),
                                Some(prev) => (
                                    archive_h < prev.h || (archive_h == prev.h && tot_g < prev.total_g),
                                    false,
                                ),
                            };
                            if should_insert {
                                let full_prefix = Self::reconstruct_full_inputs(&pass, v_node.node_idx);
                                e2.seeds.insert(
                                    sub_k,
                                    RelaySeed {
                                        h: archive_h,
                                        total_g: tot_g,
                                        state: v_state,
                                        prefix_inputs: full_prefix,
                                    },
                                );
                                if is_brand_new && lk2 != origin_lk {
                                    e2.tried_eps25 = false;
                                    if archive_h < pass.hop_best_new_h {
                                        pass.hop_best_new_h = archive_h;
                                    }
                                    if pass.pass_idx == 1 {
                                        if archive_h < self.relay.global_best_h {
                                            self.relay.global_best_h = archive_h;
                                        }
                                    } else if archive_h <= self.relay.global_best_h.saturating_sub(10) {
                                        if pass.settle_left.is_none() {
                                            pass.settle_left = Some(RELAY_SETTLE_STATES);
                                        } else {
                                            let mut mod_mask = 0u32;
                                            for k in e2.seeds.keys() {
                                                if k.mod_x < 32 {
                                                    mod_mask |= 1u32 << k.mod_x;
                                                }
                                            }
                                            if (mod_mask.count_ones() as i32) < self.relay.step_x {
                                                pass.settle_left =
                                                    Some(pass.settle_left.unwrap().max(RELAY_SETTLE_MIN_DIVERSITY));
                                            }
                                        }
                                    } else if !pass.use_base_h
                                        && was_new_ledge
                                        && pass.hop_h0 > self.relay.global_best_h
                                        && archive_h <= pass.hop_h0.saturating_sub(10)
                                    {
                                        pass.settle_left = Some(
                                            pass.settle_left
                                                .map_or(RELAY_DETOUR_SETTLE_STATES, |l| l.min(RELAY_DETOUR_SETTLE_STATES)),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                let improved = v_h < pass.best_h;
                if improved {
                    pass.best_h = v_h;
                    pass.best_pos = (v_state.x, self.map.pixel_y(v_state.y));
                    pass.best_node_idx = v_node.node_idx;
                }
                if took_step && (improved || self.base_heuristic.is_some()) {
                    let score = self.base_heuristic.as_ref()
                        .map_or(v_h, |base| base.at_state(&self.map, &self.phys, &v_state));
                    if score != u16::MAX && self.best_global_partial.as_ref().map_or(true, |(bh, _)| score < *bh) {
                        let full = Self::reconstruct_full_inputs(&pass, v_node.node_idx);
                        self.best_global_partial = Some((score, full));
                        *best_frontier_heur = (*best_frontier_heur).min(f32::from(score));
                    }
                }
                if took_step
                    && !pass.use_base_h
                    && (pass.pass_idx == 1 || pass.pass_idx == 2)
                    && v_h <= pass.hop_h0.saturating_sub(10)
                    && v_h < pass.best_h.saturating_add(24)
                    && (v_h <= pass.best_h || (pass.expanded_since_trail & 15) == 0)
                    && !is_relay_anchor_state(&v_state, &self.map, &self.phys)
                {
                    let ary = self.map.pixel_y(v_state.y);
                    let has_air_j = (v_state.flags & FL_CAN_DJUMP) != 0 || v_state.jumps_left > 0;
                    let akey = (v_state.x.div_euclid(32), ary.div_euclid(32), has_air_j);
                    let update_air = match pass.air_frontier.get(&akey) {
                        Some(&(ph, pg, _, _)) => v_h < ph || (v_h == ph && v_g < pg),
                        None => pass.air_frontier.len() < 96,
                    };
                    if update_air {
                        pass.air_frontier.insert(akey, (v_h, v_g, v_state, v_node.node_idx));
                    }
                }

                let n_cnt = get_neighbor_candidates(&v_state, &self.map, &self.phys, pass.eps, &mut candidates);
                *simulated_frames += n_cnt as u64;
                for ci in 0..n_cnt {
                    let cand = candidates[ci];
                    if !self.spikes.is_empty() {
                        let time = pass.min_seed_g + v_g + 1;
                        let x = cand.state.x;
                        let y = self.map.pixel_y(cand.state.y);
                        if self.spikes.iter().any(|s| s.hits(time,x,y,self.spike_rel)
                            || s.hits(time-1,x,y,self.spike_rel)) { continue; }
                        // Preserve later arrivals, including waiting on the same ledge.
                        let tick = self.spikes[0].phase(time);
                        let phase = if is_grounded_state(&cand.state,&self.map,&self.phys) {
                            tick as u64
                        } else { (tick / if pass.pass_idx == 6 { 16 } else { 6 }) as u64 };
                        if !pass.visited.overflow.insert((cand.key, (phase << 32) ^ cand.state.used_ref)) {continue}
                        pass.visited.count += 1;
                    } else if !pass.visited.add(&cand.state, cand.key) {
                        continue;
                    }
                    let dist = if pass.use_base_h {
                        self.base_heuristic.as_ref().unwrap_or(&self.heuristic)
                    } else {
                        &self.heuristic
                    }
                    .at_state(&self.map, &self.phys, &cand.state);
                    if dist == u16::MAX {
                        continue;
                    }
                    let mut step_cost = 1usize;
                    if diversification && self.spikes.is_empty()
                        && avoid_corridor_cells.contains(&(cand.state.x / GRID_CELL_PX, (cand.state.y as i32) / GRID_CELL_PX))
                    {
                        step_cost += 2;
                    }
                    let new_g = v_g + step_cost;
                    let new_f = new_g + (usize::from(dist) * pass.weight_num) / pass.weight_den;
                    let node_idx = pass.links.add(v_node.node_idx, cand.input, cand.state.used_ref);
                    pass.open.push(new_f, SearchNode::from_state(&cand.state, node_idx));
                    if heatmap_enabled && cand.state.y >= -0.5 {
                        if self.heatmap.is_empty() {
                            self.heatmap = vec![0u16; self.heatmap_cols * self.heatmap_rows];
                        }
                        let hx = (cand.state.x.clamp(0, self.map.rw - 1) as usize)
                            .min(self.heatmap_cols.saturating_sub(1));
                        let hy = (BruteHeuristic::layer_py(
                            &self.map,
                            cand.state.y,
                            (cand.state.flags & FL_PARENT_INV_GRAV) != 0,
                        )
                        .clamp(0, self.map.rh - 1) as usize)
                            .min(self.heatmap_rows.saturating_sub(1));
                        let hidx = hy * self.heatmap_cols + hx;
                        let nv = self.heatmap[hidx].saturating_add(1);
                        self.heatmap[hidx] = nv;
                        if nv > self.heatmap_max {
                            self.heatmap_max = nv;
                        }
                    }
                }
                pass.expanded_since_trail += 1;

                // Probe finer jump alignments early when only the last few frames
                // remain. Keep the full coarse retry for longer detours.
                let stop = if pass.pass_idx == 1 && pass.eps == 1 && !self.spikes.is_empty()
                    && pass.best_h <= 6 && pass.visited.count >= 450_000 {
                    true
                } else if pass.pass_idx == 1 && pass.eps <= ROOM_ROUTE_EPS {
                    pass.route_progress.should_stop(
                        pass.visited.count, pass.best_h, self.relay.archive.len(), pass.max_visited,
                    )
                } else {
                    pass.visited.count >= pass.max_visited
                };
                if stop || pass.visited.approx_bytes() + pass.links.approx_bytes() + pass.open.approx_bytes() >= MAX_TOTAL_BRUTE_BYTES
                {
                    hit_cap = true;
                    break 'search_loop;
                }
            }

            if slice_start.elapsed().as_micros() >= u128::from(budget_us) {
                if pass.expanded_since_trail >= 4096 {
                    pass.expanded_since_trail = 0;
                    if let Some((_, best_full)) = &self.best_global_partial {
                        *live_trail = self.build_trail_from_inputs(best_full, anchor_room, prefix_traj);
                    } else if pass.best_node_idx as usize >= pass.links.seed_count {
                        *live_trail = self.build_trail_from_node(&pass, pass.best_node_idx, anchor_room, prefix_traj);
                    }
                }
                self.pass = Some(pass);
                return BruteforcerTickResult::Continue;
            }
        }

        let finished_pass_idx = pass.pass_idx;
        let finished_eps = pass.eps;
        let finished_wn = pass.weight_num;
        let finished_vis = pass.visited.count;
        let finished_best_h = pass.best_h;
        let finished_best_pos = pass.best_pos;
        let finished_seed_pos = pass.seed_states.first().map(|s| (s.x, self.map.pixel_y(s.y)));
        let finished_hop_h0 = pass.hop_h0;
        let finished_settle_triggered = pass.settle_left.is_some();
        let finished_active_lk = pass.active_relay_lk;
        let finished_hop_best_new = pass.hop_best_new_h;
        let finished_mode = pass.active_relay_mode;
        let finished_use_base_h = pass.use_base_h;

        #[cfg(test)]
        {
            let mem_mb = (pass.visited.approx_bytes() + pass.links.approx_bytes()) as f64 / (1024.0 * 1024.0);
            if finished_pass_idx == 2 {
                let seed_pos = pass.seed_states.first().map(|s| (s.x, self.map.pixel_y(s.y)));
                println!(
                    "BRUTEFORCER RELAY HOP {:2} ({}) FINISHED: pos={:?} h0={} best_h={} best_new_h={} glob_h={} vis={} cap={} mem={:.1}MB",
                    self.relay.hops_run + 1,
                    finished_mode.map_or("-", RelayHopMode::label),
                    seed_pos,
                    pass.hop_h0,
                    finished_best_h,
                    finished_hop_best_new,
                    self.relay.global_best_h.min(finished_hop_best_new),
                    finished_vis,
                    hit_cap,
                    mem_mb
                );
            } else {
                println!(
                    "BRUTEFORCER PASS {} FINISHED: hit_cap={} visited={} best_h={}f mem={:.1}MB ledges={}",
                    finished_pass_idx,
                    hit_cap,
                    finished_vis,
                    finished_best_h,
                    mem_mb,
                    self.relay.archive.len()
                );
            }
        }

        // Save best partial progress before recycling buffers
        if let Some((bh, best_full)) = self.best_global_partial.clone() {
            let trail = self.build_trail_from_inputs(&best_full, anchor_room, prefix_traj);
            *live_trail = trail.clone();
            let b_states = self.simulate_pre_states(&best_full);
            let gm8_masks = brute_inputs_to_gm8_masks_with_map(
                &best_full,
                &b_states,
                self.root_held,
                &self.phys,
                Some(&self.map),
            );
            *partial_out = Some((gm8_masks, trail, f32::from(bh)));
        }

        if hit_cap
            && !finished_use_base_h
            && ((finished_pass_idx == 1 && self.relay.archive.len() <= 2)
                || (finished_pass_idx == 2 && finished_hop_best_new >= self.relay.global_best_h))
            && !pass.air_frontier.is_empty()
        {
            self.promote_air_frontier(&pass);
        }

        self.recycle_pass_buffers(pass);

        let root_state = self.root_state;
        let root_h = self.relay.root_h;
        let next_pass = match finished_pass_idx {
            1 if !self.spikes.is_empty() && finished_eps == 1 && finished_best_h <= 6 => Some(self.build_pass(
                7, 3, 1, 5, 350_000, vec![root_state], vec![Vec::new()], 0, None, None, root_h,
            )),
            7 => Some(self.build_pass(
                8, 2, 1, 1, 3_000_000, vec![root_state], vec![Vec::new()], 0, None, None, root_h,
            )),
            1 | 8 if !self.spikes.is_empty() && finished_eps == 1 => Some(self.build_pass(
                6, 5, 1, 2, 2_500_000, vec![root_state], vec![Vec::new()], 0, None, None, root_h,
            )),
            6 => Some(self.build_pass(
                1, 3, 1, 5, 2_500_000, vec![root_state], vec![Vec::new()], 0, None, None, root_h,
            )),
            // A coarse search can miss a subpixel alignment. Retry from the
            // original state before falling back to local relay hops.
            1 | 5 if matches!(finished_eps, VINE_ROUTE_EPS | ROOM_ROUTE_EPS) => {
                self.relay = RelayArchive::from_root(&self.map, &self.phys, root_state, root_h);
                let (eps, wn, wd, budget) = if finished_pass_idx == 5 {
                    route_retry(self.map.initial_search_resolution(root_h).0, 1, false, root_h, finished_best_h)
                } else {
                    route_retry(finished_eps, finished_wn, hit_cap, root_h, finished_best_h)
                };
                #[cfg(test)]
                println!("BRUTEFORCER RETUNE: eps={eps} weight={wn}/{wd} budget={budget}");
                Some(self.build_pass(
                    1, wn, wd, eps, budget, vec![root_state], vec![Vec::new()],
                    0, None, None, root_h,
                ))
            },
            1 => {
                if !hit_cap {
                    if self.heuristic.gravity_restricted && !self.retried_box_heuristic {
                        let box_h = BruteHeuristic::build_unconstrained_box(
                            &self.map,
                            &self.phys,
                            root_state.vspeed,
                            (root_state.flags & FL_INV_GRAV) != 0,
                        );
                        let new_root_h =
                            box_h.at(&self.map, root_state.x, root_state.y, (root_state.flags & FL_INV_GRAV) != 0);
                        if new_root_h != u16::MAX {
                            self.heuristic = box_h;
                            self.base_heuristic = None;
                            self.retried_box_heuristic = true;
                            self.initial_h_frames = f32::from(new_root_h.max(1));
                            self.relay = RelayArchive::from_root(&self.map, &self.phys, root_state, new_root_h);
                            Some(self.build_pass(
                                1,
                                1,
                                1,
                                10,
                                PASS1_MAX_VISITED,
                                vec![root_state],
                                vec![Vec::new()],
                                0,
                                None,
                                None,
                                new_root_h,
                            ))
                        } else {
                            self.phase1_exhausted_no_cap = true;
                            Some(self.build_pass(
                                4,
                                1,
                                1,
                                25,
                                PASS4_MAX_VISITED,
                                vec![root_state],
                                vec![Vec::new()],
                                0,
                                None,
                                None,
                                root_h,
                            ))
                        }
                    } else {
                        self.phase1_exhausted_no_cap = true;
                        Some(self.build_pass(
                            4,
                            1,
                            1,
                            25,
                            PASS4_MAX_VISITED,
                            vec![root_state],
                            vec![Vec::new()],
                            0,
                            None,
                            None,
                            root_h,
                        ))
                    }
                } else if self.relay.archive.len() > 1
                    || self
                        .relay
                        .archive
                        .values()
                        .any(|e| e.best_h <= root_h.saturating_sub(10))
                {
                    self.relay.started_at = Some(Instant::now());
                    self.try_start_next_relay_hop().or_else(|| {
                        Some(self.build_pass(
                            3,
                            5,
                            4,
                            10,
                            PASS3_MAX_VISITED,
                            vec![root_state],
                            vec![Vec::new()],
                            0,
                            None,
                            None,
                            root_h,
                        ))
                    })
                } else {
                    Some(self.build_pass(
                        3,
                        5,
                        4,
                        10,
                        PASS3_MAX_VISITED,
                        vec![root_state],
                        vec![Vec::new()],
                        0,
                        None,
                        None,
                        root_h,
                    ))
                }
            },
            2 => {
                self.relay.hops_run += 1;
                self.relay.total_visited += finished_vis;
                let finished_is_clean_finish = finished_mode == Some(RelayHopMode::CleanFinish);
                let finished_is_air = finished_active_lk.is_some_and(|lk| lk.is_air);
                if let Some(lk) = finished_active_lk {
                    if lk.is_air && !hit_cap && finished_vis < 500 {
                        if let Some(entry) = self.relay.archive.get_mut(&lk) {
                            entry.attempts = 2;
                            entry.tried_w2 = true;
                        }
                    } else if !hit_cap
                        && !finished_settle_triggered
                        && finished_eps == 10
                        && finished_wn == 1
                        && !finished_is_clean_finish
                    {
                        if let Some(entry) = self.relay.archive.get_mut(&lk) {
                            entry.need_eps25 = true;
                        }
                    }
                }
                let prev_glob = self.relay.global_best_h;
                if finished_hop_best_new < self.relay.global_best_h {
                    self.relay.global_best_h = finished_hop_best_new;
                }
                let advanced = !finished_is_clean_finish && finished_best_h < self.relay.frontier_best_h;
                if advanced {
                    self.relay.frontier_best_h = finished_best_h;
                }
                if advanced || self.relay.global_best_h < prev_glob {
                    self.relay.stalled_hops_on_global = 0;
                    self.relay.stall_candidates.clear();
                } else {
                    if !finished_is_clean_finish && (!finished_is_air || finished_vis >= 500) {
                        self.relay.stalled_hops_on_global += 1;
                    }
                    if !finished_is_clean_finish && finished_best_h < finished_hop_h0 {
                        if let Some(slot) = self.relay.stall_candidates.iter_mut().find(|(_, p, _)| {
                            (p.0 - finished_best_pos.0).abs().max((p.1 - finished_best_pos.1).abs()) < 24
                        }) {
                            if finished_best_h < slot.0 {
                                *slot = (finished_best_h, finished_best_pos, finished_seed_pos);
                            }
                        } else {
                            self.relay.stall_candidates.push((
                                finished_best_h,
                                finished_best_pos,
                                finished_seed_pos,
                            ));
                            self.relay.stall_candidates.sort_by_key(|&(bh, _, _)| bh);
                            if self.relay.stall_candidates.len() > 4 {
                                self.relay.stall_candidates.truncate(4);
                            }
                        }
                    }
                }
                if self.relay.stalled_hops_on_global >= RELAY_STALL_ESCAPE_HOPS {
                    let mut candidates = std::mem::take(&mut self.relay.stall_candidates);
                    candidates.sort_by_key(|&(bh, _, _)| bh);
                    let mut escaped = false;
                    if !candidates.is_empty() {
                        for (_, (bx, by), from_pos) in candidates.into_iter().take(2) {
                            if self.apply_dead_zone_escape(bx, by, from_pos) {
                                escaped = true;
                                break;
                            }
                        }
                    } else if let Some((bx, by)) = self
                        .relay
                        .archive
                        .values()
                        .min_by_key(|e| e.best_h)
                        .and_then(|e| e.seeds.values().min_by_key(|s| s.h))
                        .map(|s| (s.state.x, self.map.pixel_y(s.state.y)))
                    {
                        if self.apply_dead_zone_escape(bx, by, None) {
                            escaped = true;
                        }
                    }
                    if !escaped {
                        self.relay.stalled_hops_on_global = 0;
                        self.relay.stall_candidates.clear();
                    }
                }
                // Only hand over after multiple complete relay attempts, including
                // escape passes. A long route still making progress keeps its budget.
                if self.relay.global_best_h < self.relay.last_progress_h {
                    self.relay.last_progress_h = self.relay.global_best_h;
                    self.relay.last_progress_visit = self.relay.total_visited;
                }
                let stalled = self.relay.hops_run >= 8
                    && self.relay.total_visited.saturating_sub(self.relay.last_progress_visit) >= 4_000_000;
                let under_budget = !stalled && self.relay.hops_run < MAX_RELAY_HOPS
                    && self.relay.total_visited < MAX_RELAY_TOTAL_VISITED
                    && self
                        .relay
                        .started_at
                        .map_or(true, |t| t.elapsed().as_secs() < MAX_RELAY_ELAPSED_SECS);
                if under_budget {
                    self.try_start_next_relay_hop().or_else(|| {
                        Some(self.build_pass(
                            3,
                            5,
                            4,
                            10,
                            PASS3_MAX_VISITED,
                            vec![root_state],
                            vec![Vec::new()],
                            0,
                            None,
                            None,
                            root_h,
                        ))
                    })
                } else {
                    Some(self.build_pass(
                        3,
                        5,
                        4,
                        10,
                        PASS3_MAX_VISITED,
                        vec![root_state],
                        vec![Vec::new()],
                        0,
                        None,
                        None,
                        root_h,
                    ))
                }
            },
            // A cap signals too many states. Use a different quantization
            // from both the coarse route and the 1/10 pass, with no extra
            // goal bias so a drop away from the warp stays competitive.
            // If the queue ran dry, preserve the finer alignment retry.
            3 => Some(self.build_pass(
                4, 1, 1, if hit_cap { 5 } else { 25 }, PASS4_MAX_VISITED,
                vec![root_state], vec![Vec::new()], 0, None, None, root_h,
            )),
            _ => None,
        };

        if let Some(np) = next_pass {
            self.pass = Some(np);
            BruteforcerTickResult::Continue
        } else {
            self.drop_search_caches();
            BruteforcerTickResult::Exhausted
        }
    }

    pub(super) fn extract_best_partial(
        &self,
        anchor_room: i32,
        prefix_traj: &[ShortcutTrajPoint],
    ) -> Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)> {
        if let Some((bh, best_full)) = &self.best_global_partial {
            if !best_full.is_empty() {
                let b_states = self.simulate_pre_states(best_full);
                let gm8_masks = brute_inputs_to_gm8_masks_with_map(
                    best_full,
                    &b_states,
                    self.root_held,
                    &self.phys,
                    Some(&self.map),
                );
                let trail = self.build_trail_from_inputs(best_full, anchor_room, prefix_traj);
                return Some((gm8_masks, trail, f32::from(*bh)));
            }
        }
        let pass = self.pass.as_ref()?;
        if (pass.best_node_idx as usize) < pass.links.seed_count {
            return None;
        }
        let b_inps = Self::reconstruct_full_inputs(pass, pass.best_node_idx);
        if b_inps.is_empty() {
            return None;
        }
        let b_states = self.simulate_pre_states(&b_inps);
        let gm8_masks = brute_inputs_to_gm8_masks_with_map(
            &b_inps,
            &b_states,
            self.root_held,
            &self.phys,
            Some(&self.map),
        );
        let trail = self.build_trail_from_inputs(&b_inps, anchor_room, prefix_traj);
        Some((gm8_masks, trail, f32::from(pass.best_h)))
    }

    #[allow(clippy::too_many_arguments)]
    // The rotating sprite's bounding box can overlap the player before
    // the precise collision event. Keep only a suffix that really exits.
    fn finish_warp_contact(
        &self, game: &mut Game, analysis: &RoomAnalysis, vks: &ShortcutVks,
        mouse: (i32,i32), held: u16, mut steps: Vec<u16>, label: String,
    ) -> Option<(Vec<u16>, String, i32)> {
        let target = analysis.warps_and_exits.iter().find(|w| {
            w.name.eq_ignore_ascii_case("objWarp") && match self.goal_mode {
                ShortcutGoalMode::Auto => analysis.warps_and_exits.len() == 1,
                ShortcutGoalMode::SpecificObject(id) => w.object_index == id,
                _ => false,
            }
        });
        if target.is_none() || self.ice.is_empty() {
            return Some((steps,label,game.room.id));
        }
        let snap = FastSearchSnapshot::capture(game);
        for mask in [held, 0, MASK_LEFT, MASK_RIGHT] {
            let mut prev = held;
            for n in 1..=6 {
                let (frame, next) = build_frame_from_mask(prev,mask,vks,mouse);
                prev = next;
                if !step_sim_frame(game,&frame) || has_death_obj_only(game,&analysis.death_obj_flags) { break; }
                if game.room.id != analysis.room_id {
                    steps.resize(steps.len()+n,mask);
                    let label = format!("{} ({} -> {})",label,analysis.room_id,game.room.id);
                    return Some((steps,label,game.room.id));
                }
            }
            snap.restore(game);
        }
        None
    }

    fn verify_real_or_repair(
        &mut self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        initial_mouse_pos: (i32, i32),
        anchor_room: i32,
        masks: &[u16],
        pre_states: &[BruteState],
        pass: &mut AStarPassState,
        deadline: Instant,
    ) -> Option<(Vec<u16>, String, i32)> {
        if let Some(cursor) = &pass.repair_cursor {
            let (fi, div, missed) = (cursor.failed_at, cursor.divergence, cursor.missed_goal);
            let result = self.try_local_real_repair(game, classifier, record_settings, analysis, vks,
                initial_mouse_pos, anchor_room, masks, fi, pre_states, &[], pass, deadline, div, missed);
            if result.is_none() && pass.repair_cursor.is_none() {
                if missed {
                    pass.desync_retries += 1;
                    pass.first_divergence = div.map(|d| d.0);
                } else {
                    self.record_desync_pixel(fi, masks, pre_states, pass, div);
                }
            }
            return result;
        }
        let (start, mut held, mut safe_snaps, mut first_div) = if let Some(c) = pass.replay_cursor.take() {
            c.snap.restore(game);
            (c.next, c.held, c.checkpoints, c.divergence)
        } else {
            self.root_snap.restore(game);
            pass.first_divergence = None;
            pass.observations.clear();
            (0, read_held_mask_from_game(game, vks), Vec::new(), None)
        };
        for (fi, &m) in masks.iter().enumerate().skip(start) {
            if fi > start && Instant::now() >= deadline {
                pass.replay_cursor = Some(ReplayCursor { next: fi, held, snap: FastSearchSnapshot::capture(game),
                    checkpoints: safe_snaps, divergence: first_div });
                return None;
            }
            if fi % 16 == 0 {
                // Repair rewinds eight frames, so only two checkpoints are needed.
                if safe_snaps.len() == 2 { safe_snaps.remove(0); }
                safe_snaps.push((fi, held, FastSearchSnapshot::capture(game)));
            }
            let (fr, nh) = build_frame_from_mask(held, m, vks, initial_mouse_pos);
            held = nh;
            if !step_sim_frame(game, &fr) {
                self.record_desync_pixel(fi, masks, pre_states, pass, first_div);
                return None;
            }
            if game.room.id != anchor_room {
                if matches!(self.goal_mode, ShortcutGoalMode::CustomPoint(_, _) | ShortcutGoalMode::SpecificEntry { .. })
                    || has_death_obj_only(game, &analysis.death_obj_flags)
                {
                    self.record_desync_pixel(fi, masks, pre_states, pass, first_div);
                    return None;
                }
                let rname = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(game, game.room.id);
                let label = format!("{} {} -> {} ({})", tr(self.lang, "Room", "РљРѕРјРЅР°С‚Р°"), anchor_room, game.room.id, rname);
                return Some((masks[..=fi].to_vec(), label, game.room.id));
            }
            if has_death_obj_only(game, &analysis.death_obj_flags) {
                if let Some(repaired) = self.try_local_real_repair(
                    game,
                    classifier,
                    record_settings,
                    analysis,
                    vks,
                    initial_mouse_pos,
                    anchor_room,
                    masks,
                    fi,
                    pre_states,
                    &safe_snaps, pass, deadline, first_div, false,
                ) {
                    return Some(repaired);
                }
                if pass.repair_cursor.is_some() { return None; }
                self.record_desync_pixel(fi, masks, pre_states, pass, first_div);
                return None;
            }
            let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                if let Some(repaired) = self.try_local_real_repair(
                    game,
                    classifier,
                    record_settings,
                    analysis,
                    vks,
                    initial_mouse_pos,
                    anchor_room,
                    masks,
                    fi,
                    &pre_states,
                    &safe_snaps, pass, deadline, first_div, false,
                ) {
                    return Some(repaired);
                }
                if pass.repair_cursor.is_some() { return None; }
                self.record_desync_pixel(fi, masks, pre_states, pass, first_div);
                return None;
            };
            if self.calibration_attempts < 2 && pass.observations.len() < 4096 {
                pass.observations.push((si.x, si.y, si.vspeed));
            }
            if first_div.is_none() {
                if let Some(ps) = pre_states.get(fi + 1) {
                    if (si.x - f64::from(ps.x)).abs() > 0.7 || (si.y - ps.y).abs() > 0.7
                        || (si.vspeed - ps.vspeed).abs() > 0.25
                    {
                        first_div = Some((fi, si.x, si.y, f64::from(ps.x), ps.y));
                    }
                }
            }
            if let Some(goal_hit) = check_goal_fast(
                game,
                classifier,
                record_settings.player_mask_override,
                analysis,
                self.goal_mode,
                si.bbox,
                self.lang,
            ) {
                if !matches!(self.goal_mode, ShortcutGoalMode::CustomPoint(_, _)) {
                    if let (Some(activation), _) = try_activate_up_entry(game, analysis, vks, initial_mouse_pos, held) {
                        let mut out_masks = masks[..=fi].to_vec();
                        out_masks.extend(activation);
                        let label = format!("{} ({} -> {})", goal_hit, anchor_room, game.room.id);
                        return Some((out_masks, label, game.room.id));
                    }
                }
                if !goal_has_up_activated_entry(analysis, self.goal_mode, si.bbox) {
                    if let Some(done) = self.finish_warp_contact(game, analysis, vks, initial_mouse_pos,
                        held, masks[..=fi].to_vec(), goal_hit) {
                        return Some(done);
                    }
                }
            }
        }

        // Survived full path but stopped ~1-2px shy of goal -> short real-engine GBFS bridge to finish
        if let Some(repaired) = self.try_local_real_repair(
            game,
            classifier,
            record_settings,
            analysis,
            vks,
            initial_mouse_pos,
            anchor_room,
            masks,
            masks.len().saturating_sub(1),
            pre_states,
            &safe_snaps, pass, deadline, first_div, true,
        ) {
            return Some(repaired);
        }
        if pass.repair_cursor.is_some() { return None; }
        #[cfg(test)]
        println!(
            "BRUTEFORCER VERIFY MISS GOAL: len={} first_div={:?}",
            masks.len(),
            first_div
        );
        pass.desync_retries += 1;
        pass.first_divergence = first_div.map(|d| d.0);
        None
    }

    fn record_desync_pixel(
        &mut self,
        fail_fi: usize,
        masks: &[u16],
        pre_states: &[BruteState],
        pass: &mut AStarPassState,
        first_div: Option<(usize, f64, f64, f64, f64)>,
    ) {
        pass.desync_retries += 1;
        let _ = (first_div, masks);
        pass.first_divergence = first_div.map(|d| d.0);
        // After a divergence, the simulated death pixel may be perfectly safe.
        if let Some(st) = pre_states.get(fail_fi).filter(|_| first_div.is_none()) {
            let raw_py = self.map.wrap_y_i32(gm8_round(st.y));
            if st.x >= 0 && st.x < self.map.rw {
                let rw_u = self.map.rw as usize;
                if raw_py >= 0 && raw_py < self.map.rh {
                    self.map.cells[(raw_py as usize) * rw_u + (st.x as usize)] |= COL_KILLER;
                    self.blocked_override.push((st.x, raw_py));
                } else if !self.map.wrap_v
                    && raw_py < 0
                    && raw_py >= -self.map.top_pad
                    && !self.map.top_cells.is_empty()
                {
                    self.map.top_cells[((raw_py + self.map.top_pad) as usize) * rw_u + (st.x as usize)] |= COL_KILLER;
                    self.blocked_override.push((st.x, raw_py));
                }
            }
        }
        #[cfg(test)]
        println!(
            "BRUTEFORCER DESYNC fail_fi={} first_div={:?} div_mask={:#x?} div_pre={:?} retries={}",
            fail_fi,
            first_div,
            first_div.and_then(|(dfi, ..)| masks.get(dfi).copied()),
            first_div.and_then(|(dfi, ..)| pre_states.get(dfi).map(|s| (s.x, s.y, s.vspeed, s.flags, s.jumps_left))),
            pass.desync_retries
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn try_local_real_repair(
        &mut self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        initial_mouse_pos: (i32, i32),
        anchor_room: i32,
        orig_masks: &[u16],
        fail_fi: usize,
        pre_states: &[BruteState],
        safe_snaps: &[(usize, u16, FastSearchSnapshot)],
        pass: &mut AStarPassState,
        deadline: Instant,
        divergence: Divergence,
        missed_goal: bool,
    ) -> Option<(Vec<u16>, String, i32)> {
        let resume_target = fail_fi.saturating_sub(8);
        let repair_inv = pre_states
            .get(resume_target)
            .map_or(self.surr_phys.initial_inverted, |st| (st.flags & FL_INV_GRAV) != 0);
        let t0 = Instant::now();
        // The repair frontier depends only on the replayed prefix, not on
        // which later inputs led to failure. Skip duplicate dead ends.
        let key_prefix = (hash_steps(&orig_masks[..resume_target]), resume_target, repair_inv);
        if pass.repair_cursor.is_none() && self.failed_repairs.contains(&key_prefix) {
            return None;
        }
        let (mut heap, mut nodes, mut seen, mut expansions, spent) = if let Some(c) = pass.repair_cursor.take() {
            (c.heap, c.nodes, c.seen, c.expansions, c.spent)
        } else {
            let &(snap_fi, snap_held, ref base_snap) = safe_snaps
                .iter()
                .rfind(|&&(si, _, _)| si <= resume_target)
                .or_else(|| safe_snaps.first())?;
            base_snap.restore(game);
            let mut cur_held = snap_held;
            for fi in snap_fi..resume_target {
                let (fr, nh) = build_frame_from_mask(cur_held, orig_masks[fi], vks, initial_mouse_pos);
                cur_held = nh;
                if !step_sim_frame(game, &fr) || game.room.id != anchor_room || has_death_obj_only(game, &analysis.death_obj_flags) {
                    return None;
                }
            }

            let start_snap = FastSearchSnapshot::capture(game);
            let mut heap: BinaryHeap<std::cmp::Reverse<(i64, usize)>> = BinaryHeap::new();
            let nodes: Vec<(Option<FastSearchSnapshot>, usize, u16, u16, usize)> = vec![(Some(start_snap), 0, cur_held, 0, 0)];
            let seen: HashSet<(i32, i32, i8, bool)> = HashSet::new();

            heap.push(std::cmp::Reverse((0, 0)));

            (heap, nodes, seen, 0, Duration::ZERO)
        };

        let action_pool: [u16; 11] = [
            0,
            MASK_LEFT,
            MASK_RIGHT,
            MASK_JUMP,
            MASK_JUMP | MASK_RIGHT,
            MASK_JUMP | MASK_LEFT,
            MASK_JUMP_TAP | MASK_RIGHT,
            MASK_JUMP_TAP | MASK_LEFT,
            MASK_JUMP_CACTUS | MASK_RIGHT,
            MASK_JUMP_CACTUS | MASK_LEFT,
            MASK_JUMP_CACTUS,
        ];

        let initial_expansions = expansions;
        while !heap.is_empty() {
            let elapsed = spent + t0.elapsed();
            if expansions >= 2500 || elapsed > Duration::from_millis(900) { break; }
            if Instant::now() >= deadline && (expansions > initial_expansions || spent.is_zero()) {
                pass.repair_cursor = Some(RepairCursor {
                    heap, nodes, seen, expansions, spent: elapsed, failed_at: fail_fi, divergence, missed_goal,
                });
                return None;
            }
            let std::cmp::Reverse((_, nidx)) = heap.pop().unwrap();
            expansions += 1;
            let (snap_opt, _parent, p_held, _m, depth) = (
                nodes[nidx].0.take(),
                nodes[nidx].1,
                nodes[nidx].2,
                nodes[nidx].3,
                nodes[nidx].4,
            );
            if depth >= 28 {
                continue;
            }
            let Some(p_snap) = snap_opt else {
                continue;
            };

            for &m in &action_pool {
                p_snap.restore(game);
                let (fr, nh) = build_frame_from_mask(p_held, m, vks, initial_mouse_pos);
                if !step_sim_frame(game, &fr) {
                    continue;
                }
                if game.room.id != anchor_room {
                    if matches!(self.goal_mode, ShortcutGoalMode::CustomPoint(_, _) | ShortcutGoalMode::SpecificEntry { .. })
                        || has_death_obj_only(game, &analysis.death_obj_flags)
                    {
                        continue;
                    }
                    let mut final_masks = orig_masks[..resume_target].to_vec();
                    let mut suffix = reconstruct_local_repair(&nodes, nidx, m);
                    final_masks.append(&mut suffix);
                    let rname = crate::game::recording::savestate_window::SaveStateMetaStore::resolve_room_name(game, game.room.id);
                    let label = format!("{} {} -> {} ({})", tr(self.lang, "Room", "РљРѕРјРЅР°С‚Р°"), anchor_room, game.room.id, rname);
                    return Some((final_masks, label, game.room.id));
                }
                if has_death_obj_only(game, &analysis.death_obj_flags) {
                    continue;
                }
                let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                    continue;
                };
                if let Some(goal_hit) = check_goal_fast(
                    game,
                    classifier,
                    record_settings.player_mask_override,
                    analysis,
                    self.goal_mode,
                    si.bbox,
                    self.lang,
                ) {
                    let mut final_masks = orig_masks[..resume_target].to_vec();
                    let mut suffix = reconstruct_local_repair(&nodes, nidx, m);
                    final_masks.append(&mut suffix);
                    if !goal_has_up_activated_entry(analysis, self.goal_mode, si.bbox) {
                        if let Some(done) = self.finish_warp_contact(game, analysis, vks, initial_mouse_pos,
                            nh, final_masks, goal_hit) {
                            return Some(done);
                        }
                        continue;
                    }
                    if let (Some(activation), _) = try_activate_up_entry(game, analysis, vks, initial_mouse_pos, nh) {
                        final_masks.extend(activation);
                        let label = format!("{} ({} -> {})", goal_hit, anchor_room, game.room.id);
                        return Some((final_masks, label, game.room.id));
                    }
                }
                let h = self.heuristic.at(&self.map, gm8_round(si.x), si.y, repair_inv);
                if h == u16::MAX {
                    continue;
                }
                let key = (
                    gm8_round(si.x),
                    gm8_round(si.y),
                    (si.vspeed * 2.0).round() as i8,
                    si.djump.unwrap_or(0.0) > 0.0,
                );
                if seen.insert(key) {
                    let c_idx = nodes.len();
                    nodes.push((Some(FastSearchSnapshot::capture(game)), nidx, nh, m, depth + 1));
                    let prio = i64::from(h) * 20 + i64::from(depth as u32);
                    heap.push(std::cmp::Reverse((prio, c_idx)));
                }
            }
        }
        if self.failed_repairs.len() < 1024 {
            self.failed_repairs.insert(key_prefix);
        }
        None
    }

    #[cfg(test)]
    pub(super) fn debug_dump_relay(&self) {
        let mut rows: Vec<(u16, i32, i32, u8, bool, bool, usize)> = self
            .relay
            .archive
            .values()
            .filter_map(|e| {
                let s = e.seeds.values().min_by_key(|s| s.h)?;
                Some((
                    e.best_h,
                    s.state.x,
                    self.map.pixel_y(s.state.y),
                    e.attempts,
                    e.tried_w2,
                    e.tried_eps25,
                    e.seeds.len(),
                ))
            })
            .collect();
        rows.sort_by_key(|r| (r.0, r.1, r.2));
        println!(
            "RELAY DUMP: hops={} total_vis={} glob_h={} root_h={} dead_zones={:?} ledges={}",
            self.relay.hops_run,
            self.relay.total_visited,
            self.relay.global_best_h,
            self.relay.root_h,
            self.relay.dead_zones,
            rows.len(),
        );
        for (bh, x, y, att, w2, e25, nseeds) in rows.iter().take(25) {
            println!(
                "  ledge ({:3},{:3}) best_h={:3} att={} w2={} e25={} seeds={}",
                x, y, bh, att, w2, e25, nseeds
            );
        }
    }
}

#[cfg(test)]
pub(super) fn run_standalone_brute_astar(
    map: &BruteCollisionMap,
    phys: &BrutePhysicsParams,
    root_state: BruteState,
    eps: i32,
    weight_num: usize,
    weight_den: usize,
    max_visited: usize,
) -> Option<(Vec<u8>, BruteState, usize)> {
    let heuristic = BruteHeuristic::build(
        map,
        phys,
        Some((root_state.x, map.pixel_y(root_state.y))),
        root_state.vspeed,
        (root_state.flags & FL_INV_GRAV) != 0,
    );
    let root_h = heuristic.at_state(map, phys, &root_state);
    if root_h == u16::MAX {
        return None;
    }
    let mut visited = VisitedStateSet::new(map, phys, eps);
    let mut links = PathLinkStore::new(!map.refreshers_origin_bboxes.is_empty(), root_state.used_ref);
    let mut open = BucketOpenSet::new();
    let root_f = (usize::from(root_h) * weight_num) / weight_den;
    open.push(root_f, SearchNode::from_state(&root_state, 0));
    let mut root_visited = false;
    let mut candidates = [NeighborCandidate { state: root_state, input: 0, key: 0 }; 12];

    while let Some((v_f, v_node)) = open.pop() {
        let ref_mask = links.ref_mask_of(v_node.node_idx);
        let v_state = v_node.to_state(ref_mask);
        if map.on_warp_grav(v_state.x, v_state.y, (v_state.flags & FL_PARENT_INV_GRAV) != 0) {
            return Some((links.reconstruct_inputs(v_node.node_idx), v_state, visited.count));
        }
        if !root_visited {
            let rk = v_state.state_key(eps, map.has_vines, phys.allow_cactus);
            visited.add(&v_state, rk);
            root_visited = true;
        }
        if visited.count >= max_visited {
            break;
        }
        let v_h = heuristic.at_state(map, phys, &v_state);
        if v_h == u16::MAX {
            continue;
        }
        let v_g = v_f.saturating_sub((usize::from(v_h) * weight_num) / weight_den);
        let n_cnt = get_neighbor_candidates(&v_state, map, phys, eps, &mut candidates);
        for ci in 0..n_cnt {
            let cand = candidates[ci];
            if !visited.add(&cand.state, cand.key) {
                continue;
            }
            let d = heuristic.at_state(map, phys, &cand.state);
            if d == u16::MAX {
                continue;
            }
            let new_f = (v_g + 1) + (usize::from(d) * weight_num) / weight_den;
            let nidx = links.add(v_node.node_idx, cand.input, cand.state.used_ref);
            open.push(new_f, SearchNode::from_state(&cand.state, nidx));
        }
    }
    None
}

fn reconstruct_local_repair(nodes: &[(Option<FastSearchSnapshot>, usize, u16, u16, usize)], mut cur: usize, last_m: u16) -> Vec<u16> {
    let mut seq = vec![last_m];
    while cur != 0 {
        seq.push(nodes[cur].3);
        cur = nodes[cur].1;
    }
    seq.reverse();
    seq
}

fn compute_init_used_ref_for_brute(map: &BruteCollisionMap, ix: i32, iy: i32) -> u64 {
    let mut used = 0u64;
    let wx = map.wrap_x(ix);
    let wy = map.wrap_y_i32(iy);
    for ri in 0..map.refreshers_origin_bboxes.len() {
        if map.pickup_contact(ri, wx, wy) {
            used |= 1u64 << ri;
        }
    }
    used
}

fn resolve_goal_bboxes(
    game: &Game,
    analysis: &RoomAnalysis,
    goal_mode: ShortcutGoalMode,
    lang: Language,
) -> Option<(Vec<[i32; 4]>, String)> {
    let rw = analysis.room_w;
    let rh = analysis.room_h;
    let mut goal_bboxes: Vec<[i32; 4]> = Vec::new();
    let mut default_goal_label = tr(lang, "Goal", "Р¦РµР»СЊ").to_owned();
    match goal_mode {
        ShortcutGoalMode::Auto => {
            for w in &analysis.warps_and_exits {
                goal_bboxes.push(w.bbox);
            }
            if let Some(w) = analysis.warps_and_exits.first() {
                default_goal_label = format!("{}: {}", tr(lang, "Warp", "Р’Р°СЂРї"), w.name);
            } else if let Some(&edge) = analysis.open_edges.first() {
                let bb = match edge {
                    EdgeDir::Right => [rw - 2, 0, rw - 1, rh - 1],
                    EdgeDir::Left => [0, 0, 2, rh - 1],
                    EdgeDir::Top => [0, 0, rw - 1, 2],
                    EdgeDir::Bottom => [0, rh - 2, rw - 1, rh - 1],
                };
                goal_bboxes.push(bb);
                default_goal_label = edge.label(lang).to_owned();
            }
        },
        ShortcutGoalMode::SpecificEntry { room_id, bbox, .. } => {
            if room_id != analysis.room_id || !goal_has_up_activated_entry(analysis, goal_mode, None) {
                return None;
            }
            goal_bboxes.push(bbox);
            default_goal_label = tr(lang, "Entry (Up)", "Р’С…РѕРґ (Р’РІРµСЂС…)").to_owned();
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
                default_goal_label = format!("{}: {}", tr(lang, "Reached", "Р¦РµР»СЊ РґРѕСЃС‚РёРіРЅСѓС‚Р°"), obj.name.decode(game.encoding));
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
        ShortcutGoalMode::CustomPoint(gx, gy) => {
            let cx = gx.clamp(0, rw - 1);
            let cy = gy.clamp(0, rh - 1);
            goal_bboxes.push([
                (cx - 12).max(0),
                (cy - 12).max(0),
                (cx + 12).min(rw - 1),
                (cy + 12).min(rh - 1),
            ]);
            default_goal_label = format!("{} ({}, {})", tr(lang, "Point", "РўРѕС‡РєР°"), cx, cy);
        },
    }
    if goal_bboxes.is_empty() {
        None
    } else {
        Some((goal_bboxes, default_goal_label))
    }
}

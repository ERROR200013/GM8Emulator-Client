use super::*;

#[inline]
pub(super) fn gm8_round(v: f64) -> i32 {
    crate::math::Real::from(v).round().to_i32()
}

pub(super) fn build_pref_map(bits: &[u8], w: usize, h: usize) -> Vec<u32> {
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
pub(super) fn rect_pref_positive(pref: &[u32], pw: usize, x0: usize, y0: usize, x1: usize, y1: usize) -> bool {
    let sum = pref[(y1 + 1) * pw + (x1 + 1)]
        + pref[y0 * pw + x0]
        - pref[y0 * pw + (x1 + 1)]
        - pref[(y1 + 1) * pw + x0];
    sum > 0
}

#[inline]
pub(super) fn rect_hit_solid(pref: &[u32], pw: usize, rel: [i32; 4], rw: i32, rh: i32, ox: i32, oy: i32) -> bool {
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
pub(super) fn rect_hit_hazard(pref: &[u32], pw: usize, rel: [i32; 4], rw: i32, rh: i32, ox: i32, oy: i32) -> bool {
    let lx = ox + rel[0];
    let ty = oy + rel[1];
    let rx = ox + rel[2];
    let by = oy + rel[3];
    if lx < 0 || ty < 0 || rx >= rw || by >= rh {
        return true;
    }
    rect_pref_positive(pref, pw, lx as usize, ty as usize, rx as usize, by as usize)
}

#[inline]
pub(super) fn rect_hit_hazard_clipped(pref: &[u32], pw: usize, rel: [i32; 4], rw: i32, rh: i32, ox: i32, oy: i32) -> bool {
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
pub(super) fn rect_overlaps_any_bbox(rel: [i32; 4], ox: i32, oy: i32, bboxes: &[[i32; 4]]) -> bool {
    let pl = ox + rel[0];
    let pt = oy + rel[1];
    let pr = ox + rel[2];
    let pb = oy + rel[3];
    bboxes
        .iter()
        .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ExactPlat {
    pub(super) y: i32,
    pub(super) sy_i: i32,
    pub(super) safe_x0: i32,
    pub(super) safe_x1: i32,
}

#[derive(Clone, Copy)]
pub(super) struct SurrogateNode {
    pub(super) parent: u32,
    pub(super) mask: u16,
    pub(super) d: u8,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) v: f64,
    pub(super) dj: bool,
    pub(super) jh: bool,
    pub(super) gr: bool,
    pub(super) on_plat: bool,
    pub(super) used_ref: u64,
    pub(super) prev_dir: i8,
    pub(super) smooth_pen: u16,
}

#[inline(always)]
fn mix_u64(mut k: u64) -> usize {
    k ^= k >> 30;
    k = k.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    k ^= k >> 27;
    k as usize
}

/// Open-addressed flat hash table mapping packed kinematic state keys to best known `g` depth (`u8::MAX` = empty).
pub(super) struct FastGTable {
    keys: Vec<u64>,
    best_g: Vec<u8>,
    mask: usize,
    len: usize,
}

impl FastGTable {
    pub(super) fn with_capacity(cap_hint: usize) -> Self {
        let cap = (cap_hint.max(64) * 2).next_power_of_two();
        Self {
            keys: vec![0u64; cap],
            best_g: vec![u8::MAX; cap],
            mask: cap - 1,
            len: 0,
        }
    }

    fn grow(&mut self) {
        let new_cap = (self.keys.len() * 2).max(128);
        let new_mask = new_cap - 1;
        let mut new_keys = vec![0u64; new_cap];
        let mut new_g = vec![u8::MAX; new_cap];
        for i in 0..self.keys.len() {
            let g = self.best_g[i];
            if g != u8::MAX {
                let k = self.keys[i];
                let mut slot = mix_u64(k) & new_mask;
                while new_g[slot] != u8::MAX {
                    slot = (slot + 1) & new_mask;
                }
                new_keys[slot] = k;
                new_g[slot] = g;
            }
        }
        self.keys = new_keys;
        self.best_g = new_g;
        self.mask = new_mask;
    }

    #[inline]
    pub(super) fn insert_if_better(&mut self, key: u64, g: u8) -> bool {
        if g == u8::MAX {
            return false;
        }
        if self.len * 3 >= self.keys.len() * 2 {
            self.grow();
        }
        let mut slot = mix_u64(key) & self.mask;
        loop {
            let cur_g = self.best_g[slot];
            if cur_g == u8::MAX {
                self.keys[slot] = key;
                self.best_g[slot] = g;
                self.len += 1;
                return true;
            }
            if self.keys[slot] == key {
                if g < cur_g {
                    self.best_g[slot] = g;
                    return true;
                }
                return false;
            }
            slot = (slot + 1) & self.mask;
        }
    }

    #[inline]
    pub(super) fn get(&self, key: u64) -> u8 {
        let mut slot = mix_u64(key) & self.mask;
        loop {
            let cur_g = self.best_g[slot];
            if cur_g == u8::MAX {
                return u8::MAX;
            }
            if self.keys[slot] == key {
                return cur_g;
            }
            slot = (slot + 1) & self.mask;
        }
    }
}

#[inline(always)]
fn pack_heap_item(prio_f32: f32, node_idx: usize) -> u64 {
    let clamped = (prio_f32 * 100.0).clamp(-2_000_000_000.0, 2_000_000_000.0) as i32;
    let shifted = (i64::from(clamped) - i64::from(i32::MIN)) as u64;
    (shifted << 32) | ((node_idx as u32) as u64)
}

#[inline(always)]
fn unpack_node_idx(item: u64) -> usize {
    (item & 0xFFFF_FFFF) as usize
}

#[inline]
fn min_frames_to_target(
    phys: &SurrogatePhysics,
    nx: f64,
    ny: f64,
    rel: [i32; 4],
    exact_plats: &[ExactPlat],
    goal_id: usize,
    goal_bboxes: &[[i32; 4]],
    target_pj: usize,
) -> usize {
    let (dx, dy) = if target_pj == goal_id {
        let mut best_dx = f64::INFINITY;
        let mut best_dy = f64::INFINITY;
        let mut best_sum = f64::INFINITY;
        for &[ol, ot, or, ob] in goal_bboxes {
            let ddx = (f64::from(ol - rel[2]) - nx).max(nx - f64::from(or - rel[0])).max(0.0);
            let ddy = (f64::from(ot - rel[3]) - ny).max(ny - f64::from(ob - rel[1])).max(0.0);
            let s = ddx + ddy;
            if s < best_sum {
                best_sum = s;
                best_dx = ddx;
                best_dy = ddy;
            }
        }
        (if best_dx.is_finite() { best_dx } else { 0.0 }, if best_dy.is_finite() { best_dy } else { 0.0 })
    } else {
        let q = &exact_plats[target_pj];
        let ddx = (f64::from(q.safe_x0) - nx).max(nx - f64::from(q.safe_x1)).max(0.0);
        let ddy = (f64::from(q.sy_i) - ny).abs();
        (ddx, ddy)
    };
    let dx = (dx - 1.5).max(0.0);
    let dy = (dy - 1.5).max(0.0);
    let v_h = phys.max_speed.max(0.5);
    let v_v = phys.max_vspeed.max(phys.jump1_v.abs()).max(1.0);
    (dx / v_h).max(dy / v_v).floor() as usize
}

#[inline]
pub(super) fn mask_horiz_dir(m: u16) -> i8 {
    match ((m & MASK_LEFT) != 0, (m & MASK_RIGHT) != 0) {
        (false, true) => 1,
        (true, false) => -1,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SurrogatePhysics {
    pub(super) max_speed: f64,
    pub(super) gravity: f64,
    pub(super) max_vspeed: f64,
    pub(super) jump1_v: f64,
    pub(super) jump2_v: f64,
    pub(super) vjump_mult: f64,
    pub(super) has_djump: bool,
    pub(super) supports_cactus: bool,
    pub(super) supports_rshift: bool,
    pub(super) initial_inverted: bool,
}

impl SurrogatePhysics {
    pub(super) fn step_real_seq(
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
    pub(super) fn sim_with_params(
        &self,
        solid_pref: &[u32],
        hazard_pref: &[u32],
        plat_pref: Option<&[u32]>,
        static_platforms: &[[i32; 4]],
        static_refreshers: &[[i32; 4]],
        goal_bboxes: &[[i32; 4]],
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
        used_ref: u64,
    ) -> Option<(f64, f64, f64, bool, bool, bool, bool, u64)> {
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
            let in_boundary_goal = !goal_bboxes.is_empty()
                && rect_overlaps_any_bbox(rel, ix1, iy1, goal_bboxes)
                && !rect_hit_hazard_clipped(hazard_pref, pw, rel, rw, rh, ix1, iy1);
            if !in_boundary_goal {
                return None;
            }
        }
        if let Some(av) = avoid {
            if av.contains(&(ix1, iy1)) {
                return None;
            }
        }
        let next_on_plat = is_solid(ix1, iy1 + 1)
            || plat_pref.is_some_and(|pp| rect_hit_solid(pp, pw, rel, rw, rh, ix1, iy1 + 1));
        let on_plat_top = static_platforms
            .iter()
            .any(|&[pl, pt, pr, _]| pt - 1 - rel[3] == iy1 && ix1 + rel[2] >= pl && ix1 + rel[0] <= pr);
        let next_gr = vspeed >= -0.05 && vspeed <= self.gravity + 0.05 && (is_solid(ix1, iy1 + 1) || on_plat_top);
        let mut next_used_ref = used_ref;
        if !static_refreshers.is_empty() {
            let pl = ix1 + rel[0];
            let pt = iy1 + rel[1];
            let pr = ix1 + rel[2];
            let pb = iy1 + rel[3];
            for (ri, &[rl, rt, rr, rb]) in static_refreshers.iter().enumerate() {
                let bit = 1u64 << ri;
                if (next_used_ref & bit) == 0 && pl <= rr && pr >= rl && pt <= rb && pb >= rt {
                    next_used_ref |= bit;
                    ndj = true;
                }
            }
        }
        Some((x, y, vspeed, ndj, next_jh, next_gr, next_on_plat, next_used_ref))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn probe(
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
            let initial_inverted = {
                let primary_id = analysis.player_obj_id.or_else(|| classifier.primary_player_id());
                let mut inv = false;
                let mut it_p = game.room.instance_list.iter_by_drawing();
                while let Some(h) = it_p.next(&game.room.instance_list) {
                    let inst = game.room.instance_list.get(h);
                    let oid = inst.object_index.get();
                    if Some(oid) == primary_id || classifier.category_of(oid) == HitboxCategory::Player {
                        let gd = inst.gravity_direction.get().into_inner().rem_euclid(360.0);
                        let g = inst.gravity.get().into_inner();
                        let ys = inst.image_yscale.get().into_inner();
                        let oname = game
                            .assets
                            .objects
                            .get_asset(oid)
                            .map(|o| o.name.decode(game.encoding).to_ascii_lowercase())
                            .unwrap_or_default();
                        if (gd - 90.0).abs() < 15.0
                            || g < -1e-4
                            || ys < 0.0
                            || oname.contains("player2")
                            || oname.contains("flip")
                            || oname.contains("upside")
                        {
                            inv = true;
                        }
                        if Some(oid) == primary_id {
                            break;
                        }
                    }
                }
                inv
            };

            let is_grounded_at = |ix: i32, iy: i32, vspeed: f64| -> bool {
                if vspeed < -0.05 || vspeed > 1.2 {
                    return false;
                }
                let on_plat = static_platforms
                    .iter()
                    .any(|&[pl, pt, pr, _]| iy + rel[3] + 1 == pt && ix + rel[2] >= pl && ix + rel[0] <= pr);
                rect_hit_solid(solid_pref, pw, rel, rw, rh, ix, iy + 1) || on_plat
            };
            let start_grounded = is_grounded_at(gm8_round(start_si.x), gm8_round(start_si.y), start_si.vspeed);
            let has_jump_headroom = |ix: i32, iy: i32| -> bool {
                [0i32, 3, -3].iter().any(|&dx_per_f| {
                    (1..=4i32).all(|step| {
                        let px = ix + dx_per_f * step;
                        let py = iy - 7 * step;
                        !rect_hit_solid(solid_pref, pw, rel, rw, rh, px, py)
                            && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, px, py)
                    })
                })
            };

            let mut landed_snap: Option<FastSearchSnapshot> = None;
            let mut fallback_landed_snap: Option<FastSearchSnapshot> = None;
            if !start_grounded {
                // (delay_idle, up_jump_f, steer_jump_f, post_steer_f, steer_mask)
                const TRIALS: &[(usize, usize, usize, usize, u16)] = &[
                    (0, 0, 0, 0, 0),
                    (0, 0, 0, 12, MASK_LEFT),
                    (0, 0, 0, 12, MASK_RIGHT),
                    (6, 0, 0, 12, MASK_LEFT),
                    (6, 0, 0, 12, MASK_RIGHT),
                    (0, 6, 4, 4, MASK_LEFT),
                    (0, 6, 4, 4, MASK_RIGHT),
                    (1, 6, 4, 4, MASK_LEFT),
                    (1, 6, 4, 4, MASK_RIGHT),
                    (0, 8, 6, 2, MASK_LEFT),
                    (0, 8, 6, 2, MASK_RIGHT),
                    (1, 8, 6, 2, MASK_LEFT),
                    (1, 8, 6, 2, MASK_RIGHT),
                    (0, 0, 10, 4, MASK_LEFT),
                    (0, 0, 10, 4, MASK_RIGHT),
                    (1, 0, 10, 4, MASK_LEFT),
                    (1, 0, 10, 4, MASK_RIGHT),
                ];
                'land_trials: for &(delay, up_jump_f, steer_jump_f, post_steer_f, steer) in TRIALS {
                    fast_root_snap.restore(game);
                    let mut hw = init_held;
                    let mut grounded_streak = 0u8;
                    for f in 0..70usize {
                        let cur_m = if grounded_streak > 0 {
                            0
                        } else if f < delay {
                            0
                        } else if f < delay + up_jump_f {
                            MASK_JUMP
                        } else if f < delay + up_jump_f + steer_jump_f {
                            MASK_JUMP | steer
                        } else if f < delay + up_jump_f + steer_jump_f + post_steer_f {
                            steer
                        } else {
                            0
                        };
                        let (fr, nh) = build_frame_from_mask(hw, cur_m, vks, mouse_pos);
                        hw = nh;
                        if !step_sim_frame(game, &fr)
                            || game.room.id != analysis.room_id
                            || has_death_obj_only(game, &analysis.death_obj_flags)
                        {
                            break;
                        }
                        let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                            break;
                        };
                        let ix = gm8_round(si.x);
                        let iy = gm8_round(si.y);
                        if !rect_hit_solid(solid_pref, pw, rel, rw, rh, ix, iy)
                            && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ix, iy)
                            && is_grounded_at(ix, iy, si.vspeed)
                        {
                            grounded_streak = grounded_streak.saturating_add(1);
                            if grounded_streak >= 2 {
                                if has_jump_headroom(ix, iy) {
                                    landed_snap = Some(FastSearchSnapshot::capture(game));
                                    break 'land_trials;
                                } else if fallback_landed_snap.is_none() {
                                    fallback_landed_snap = Some(FastSearchSnapshot::capture(game));
                                }
                            }
                        } else {
                            grounded_streak = 0;
                        }
                    }
                }

                // Fallback: guided best-first search over 3-frame macros toward nearest standable ledge
                if landed_snap.is_none() {
                    let min_ledge_dist = |ix: i32, iy: i32| -> i32 {
                        analysis
                            .standable_ledges
                            .iter()
                            .map(|l| {
                                let dx = if ix < l.x0 {
                                    l.x0 - ix
                                } else if ix > l.x1 {
                                    ix - l.x1
                                } else {
                                    0
                                };
                                let sy = l.y - 1 - rel[3];
                                dx + (iy - sy).abs()
                            })
                            .min()
                            .unwrap_or(0)
                    };
                    let mut nodes: Vec<(Option<FastSearchSnapshot>, u16, u8)> = vec![(None, init_held, 0)];
                    let mut heap: BinaryHeap<std::cmp::Reverse<(i32, usize)>> = BinaryHeap::new();
                    let mut bfs_seen: HashSet<(i32, i32, i32, bool)> = HashSet::new();
                    let s_ix = gm8_round(start_si.x);
                    let s_iy = gm8_round(start_si.y);
                    let start_dj = start_si.djump.unwrap_or(1.0) > 0.0;
                    bfs_seen.insert((s_ix / 4, s_iy / 4, (start_si.vspeed * 0.5) as i32, start_dj));
                    heap.push(std::cmp::Reverse((min_ledge_dist(s_ix, s_iy), 0)));
                    let mut expansions = 0usize;
                    'bfs_land: while let Some(std::cmp::Reverse((_, nidx))) = heap.pop() {
                        if expansions >= 200 {
                            break;
                        }
                        let depth = nodes[nidx].2;
                        if depth >= 54 {
                            continue;
                        }
                        expansions += 1;
                        let held = nodes[nidx].1;
                        for &macro_m in &[
                            0u16,
                            MASK_LEFT,
                            MASK_RIGHT,
                            MASK_JUMP | MASK_LEFT,
                            MASK_JUMP | MASK_RIGHT,
                            MASK_JUMP,
                        ] {
                            match &nodes[nidx].0 {
                                Some(s) => s.restore(game),
                                None => fast_root_snap.restore(game),
                            }
                            let mut hw = held;
                            let mut alive = true;
                            let mut last_si = None;
                            for step_i in 0..3usize {
                                let m = if depth == 0 && step_i == 0 && (hw & MASK_JUMP) != 0 && (macro_m & MASK_JUMP) != 0 {
                                    (macro_m & !MASK_JUMP) | MASK_JUMP_REPRESS
                                } else {
                                    macro_m
                                };
                                let (fr, nh) = build_frame_from_mask(hw, m, vks, mouse_pos);
                                hw = nh;
                                if !step_sim_frame(game, &fr)
                                    || game.room.id != analysis.room_id
                                    || has_death_obj_only(game, &analysis.death_obj_flags)
                                {
                                    alive = false;
                                    break;
                                }
                                let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                                    alive = false;
                                    break;
                                };
                                let ix = gm8_round(si.x);
                                let iy = gm8_round(si.y);
                                if !rect_hit_solid(solid_pref, pw, rel, rw, rh, ix, iy)
                                    && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ix, iy)
                                    && is_grounded_at(ix, iy, si.vspeed)
                                {
                                    // Step 1 idle settle frame to confirm steady standing
                                    let (sfr, _) = build_frame_from_mask(hw, 0, vks, mouse_pos);
                                    if step_sim_frame(game, &sfr)
                                        && game.room.id == analysis.room_id
                                        && !has_death_obj_only(game, &analysis.death_obj_flags)
                                    {
                                        if let Some(si2) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) {
                                            let ix2 = gm8_round(si2.x);
                                            let iy2 = gm8_round(si2.y);
                                            if !rect_hit_solid(solid_pref, pw, rel, rw, rh, ix2, iy2)
                                                && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ix2, iy2)
                                                && is_grounded_at(ix2, iy2, si2.vspeed)
                                            {
                                                if has_jump_headroom(ix2, iy2) {
                                                    landed_snap = Some(FastSearchSnapshot::capture(game));
                                                    break 'bfs_land;
                                                } else if fallback_landed_snap.is_none() {
                                                    fallback_landed_snap = Some(FastSearchSnapshot::capture(game));
                                                }
                                            }
                                        }
                                    }
                                }
                                last_si = Some(si);
                            }
                            if alive {
                                if let Some(si) = last_si {
                                    let ix = gm8_round(si.x);
                                    let iy = gm8_round(si.y);
                                    let key = (
                                        ix / 4,
                                        iy / 4,
                                        (si.vspeed * 0.5) as i32,
                                        si.djump.unwrap_or(1.0) > 0.0,
                                    );
                                    if bfs_seen.insert(key) {
                                        let next_depth = depth + 3;
                                        let score = min_ledge_dist(ix, iy) + i32::from(next_depth) * 2;
                                        let child_idx = nodes.len();
                                        nodes.push((Some(FastSearchSnapshot::capture(game)), hw, next_depth));
                                        heap.push(std::cmp::Reverse((score, child_idx)));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !start_grounded && landed_snap.is_none() {
                landed_snap = fallback_landed_snap;
            }
            if !start_grounded && landed_snap.is_none() {
                #[cfg(test)]
                eprintln!(
                    "PROBE DIAG: landed_snap=None start_si=({:.2},{:.2},v={:.3},dj={:?})",
                    start_si.x, start_si.y, start_si.vspeed, start_si.djump
                );
                return None;
            }
            let mut probe_snap_owned = landed_snap;
            {
                let cur_snap = probe_snap_owned.as_ref().unwrap_or(fast_root_snap);
                cur_snap.restore(game);
                let cur_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
                let cur_ix = gm8_round(cur_si.x);
                let cur_iy = gm8_round(cur_si.y);
                if !has_jump_headroom(cur_ix, cur_iy) {
                    let cur_init_held = read_held_mask_from_game(game, vks);
                    'headroom_walk: for dir_m in [MASK_RIGHT, MASK_LEFT] {
                        cur_snap.restore(game);
                        let mut hw = cur_init_held;
                        for _ in 0..20usize {
                            let (fr, nh) = build_frame_from_mask(hw, dir_m, vks, mouse_pos);
                            hw = nh;
                            if !step_sim_frame(game, &fr)
                                || game.room.id != analysis.room_id
                                || has_death_obj_only(game, &analysis.death_obj_flags)
                            {
                                break;
                            }
                            let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                                break;
                            };
                            let ix = gm8_round(si.x);
                            let iy = gm8_round(si.y);
                            if rect_hit_solid(solid_pref, pw, rel, rw, rh, ix, iy)
                                || rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ix, iy)
                                || !is_grounded_at(ix, iy, si.vspeed)
                            {
                                break;
                            }
                            if has_jump_headroom(ix, iy) {
                                let (sfr, _) = build_frame_from_mask(hw, 0, vks, mouse_pos);
                                if step_sim_frame(game, &sfr)
                                    && game.room.id == analysis.room_id
                                    && !has_death_obj_only(game, &analysis.death_obj_flags)
                                {
                                    if let Some(si2) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) {
                                        let ix2 = gm8_round(si2.x);
                                        let iy2 = gm8_round(si2.y);
                                        if !rect_hit_solid(solid_pref, pw, rel, rw, rh, ix2, iy2)
                                            && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, ix2, iy2)
                                            && is_grounded_at(ix2, iy2, si2.vspeed)
                                        {
                                            probe_snap_owned = Some(FastSearchSnapshot::capture(game));
                                            break 'headroom_walk;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Ensure probe_snap starts with all keys neutral (released): if a savestate or room transition
            // enters grounded with LShift/RShift already held, probing MASK_JUMP either fails to trigger
            // KeyPress or emits KeyPress(LShift)+KeyRelease(RShift) (measuring half-height jump1_v = 3.825
            // and supports_rshift = false).
            {
                let cur_snap = probe_snap_owned.as_ref().unwrap_or(fast_root_snap);
                cur_snap.restore(game);
                let cur_held = read_held_mask_from_game(game, vks);
                if cur_held != 0 {
                    let (nfr, _) = build_frame_from_mask(cur_held, 0, vks, mouse_pos);
                    if step_sim_frame(game, &nfr)
                        && game.room.id == analysis.room_id
                        && !has_death_obj_only(game, &analysis.death_obj_flags)
                    {
                        if let Some(nsi) =
                            fast_step_check(game, classifier, record_settings.player_mask_override, analysis)
                        {
                            let nix = gm8_round(nsi.x);
                            let niy = gm8_round(nsi.y);
                            if !rect_hit_solid(solid_pref, pw, rel, rw, rh, nix, niy)
                                && !rect_hit_hazard(hazard_pref, pw, rel, rw, rh, nix, niy)
                                && is_grounded_at(nix, niy, nsi.vspeed)
                            {
                                probe_snap_owned = Some(FastSearchSnapshot::capture(game));
                            }
                        }
                    }
                }
            }
            let probe_snap = probe_snap_owned.as_ref().unwrap_or(fast_root_snap);
            probe_snap.restore(game);
            let probe_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
            let probe_init_held = read_held_mask_from_game(game, vks);

            // 1. Walk probe
            let mut max_speed_opt: Option<f64> = None;
            let mut open_dir_mask = 0u16;
            for dir_m in [MASK_RIGHT, MASK_LEFT] {
                if let Some(frames) = Self::step_real_seq(
                    game,
                    probe_snap,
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
            let Some(max_speed) = max_speed_opt else {
                #[cfg(test)]
                eprintln!("PROBE DIAG: max_speed=None at probe_si=({:.2},{:.2},v={:.3})", probe_si.x, probe_si.y, probe_si.vspeed);
                return None;
            };

            // 2. Jump / gravity / vjump / djump / cactus probe
            let mut probed: Option<Self> = None;
            let mut probed_dir_mask = open_dir_mask;
            for dir_m in [0u16, open_dir_mask, MASK_RIGHT, MASK_LEFT] {
                let base_seq = [MASK_JUMP | dir_m, MASK_JUMP | dir_m, dir_m, MASK_JUMP | dir_m];
                let Some(frames) = Self::step_real_seq(
                    game,
                    probe_snap,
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
                let sign = if initial_inverted { -1.0 } else { 1.0 };
                let sv0 = v0 * sign;
                let sv1 = v1 * sign;
                let sv2 = v2 * sign;
                let sv3 = v3 * sign;
                if sv0 >= -1.5 {
                    continue;
                }
                let gravity = sv1 - sv0;
                if gravity <= 0.05 || gravity >= 2.0 {
                    continue;
                }
                let jump1_v = sv0 - gravity;
                let mut vjump_mult = if sv1 < -1.0 {
                    ((sv2 - gravity) / sv1).clamp(0.05, 1.0)
                } else {
                    1.0
                };
                if (vjump_mult - 1.0).abs() < 0.03 {
                    vjump_mult = 1.0;
                }
                let (has_djump, jump2_v) = if sv3 < sv2 - 1.5 {
                    // A pool may write the double-jump velocity again *after*
                    // displacement. In that case the displacement, not the
                    // end-of-frame velocity, already includes gravity.
                    let dy = (frames[3].1 - frames[2].1) * sign;
                    let wet = analysis.static_waters.iter().any(|&(_, [l,t,r,b])| {
                        let (x,y) = (gm8_round(frames[3].0), gm8_round(frames[3].1));
                        x + rel[2] >= l && x + rel[0] <= r && y + rel[3] >= t && y + rel[1] <= b
                    });
                    (true, if wet && (dy - sv3 - gravity).abs() < 1e-5 { dy - gravity } else { sv3 - gravity })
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
                        probe_snap,
                        vks,
                        mouse_pos,
                        classifier,
                        record_settings,
                        analysis,
                        &cactus_seq,
                    ) {
                        let expected_v4 = sv3 * vjump_mult + gravity;
                        supports_cactus = (cf[4].2 * sign - expected_v4).abs() < 0.08;
                    }
                }
                let mut supports_rshift = false;
                if let Some(rf) = Self::step_real_seq(
                    game,
                    probe_snap,
                    vks,
                    mouse_pos,
                    classifier,
                    record_settings,
                    analysis,
                    &[MASK_JUMP_RSHIFT | dir_m],
                ) {
                    supports_rshift = (rf[0].2 * sign - (jump1_v + gravity)).abs() < 0.15;
                }
                let max_vspeed = 9.0f64.max(jump1_v.abs());
                probed_dir_mask = dir_m;
                probed = Some(Self {
                    max_speed,
                    gravity,
                    max_vspeed,
                    jump1_v,
                    jump2_v,
                    vjump_mult,
                    has_djump,
                    supports_cactus,
                    supports_rshift,
                    initial_inverted,
                });
                break;
            }
            let Some(phys) = probed else {
                #[cfg(test)]
                eprintln!(
                    "PROBE DIAG: probed=None (landed={}, probe_si=({:.2},{:.2},v={:.3}))",
                    probe_snap_owned.is_some(),
                    probe_si.x,
                    probe_si.y,
                    probe_si.vspeed
                );
                return None;
            };

            // 3. Self-verify surrogate against real engine across 5 frames
            let mut verified = false;
            for dir_m in [probed_dir_mask, open_dir_mask, 0u16, MASK_RIGHT, MASK_LEFT] {
                let seq_use: [u16; 5] = [
                    MASK_JUMP | dir_m,
                    MASK_JUMP | dir_m,
                    dir_m,
                    if phys.has_djump {
                        MASK_JUMP | dir_m
                    } else {
                        dir_m
                    },
                    dir_m,
                ];
                probe_snap.restore(game);
                let mut h = probe_init_held;
                let mut sx = probe_si.x;
                let mut sy = probe_si.y;
                let mut sv = probe_si.vspeed;
                let mut sdj = probe_si.djump.unwrap_or(1.0) > 0.0;
                let mut sjh = (probe_init_held & MASK_JUMP) != 0;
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
                    let Some((nx, ny, nv, ndj, njh, _, _, _)) = phys.sim_with_params(
                        solid_pref, hazard_pref, plat_pref, static_platforms, &[], &[], pw, rel, rw, rh, sx, sy, sv, sdj, sjh, m, None, 0,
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

            if verified && !start_grounded {
                let mut midair_verified = false;
                for m in [0u16, open_dir_mask, MASK_LEFT, MASK_RIGHT, MASK_JUMP | open_dir_mask] {
                    fast_root_snap.restore(game);
                    let mut h = init_held;
                    let mut sx = start_si.x;
                    let mut sy = start_si.y;
                    let mut sv = start_si.vspeed;
                    let mut sdj = start_si.djump.unwrap_or(1.0) > 0.0;
                    let mut sjh = (init_held & MASK_JUMP) != 0;
                    let mut alive_matched = 0usize;
                    let mut diverged = false;
                    for _ in 0..5 {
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
                        let Some((nx, ny, nv, ndj, njh, _, _, _)) = phys.sim_with_params(
                            solid_pref, hazard_pref, plat_pref, static_platforms, &[], &[], pw, rel, rw, rh, sx, sy, sv, sdj, sjh, m, None, 0,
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
                    if !diverged && alive_matched >= 1 {
                        midair_verified = true;
                        break;
                    }
                }
                if !midair_verified {
                    #[cfg(test)]
                    eprintln!(
                        "PROBE DIAG: midair_verify=false start_si=({:.2},{:.2},v={:.3}) phys={:?}",
                        start_si.x, start_si.y, start_si.vspeed, phys
                    );
                }
                verified = midair_verified;
            } else if !verified {
                #[cfg(test)]
                eprintln!(
                    "PROBE DIAG: verified=false (landed={}, probe_si=({:.2},{:.2},v={:.3})) phys={:?}",
                    probe_snap_owned.is_some(),
                    probe_si.x,
                    probe_si.y,
                    probe_si.vspeed,
                    phys
                );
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
pub(super) struct PlatQueueItem {
    pub(super) neg_f_x10: i32,
    pub(super) pi: usize,
}

impl Ord for PlatQueueItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.neg_f_x10.cmp(&other.neg_f_x10).then_with(|| other.pi.cmp(&self.pi))
    }
}

impl PartialOrd for PlatQueueItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(super) enum SurrogateTickResult {
    Continue,
    Solved,
    Exhausted,
}

pub(super) enum SurrogatePhase {
    BuildGraph {
        pass: u8,
        frontier: BinaryHeap<PlatQueueItem>,
        g_plat: Vec<u32>,
        plat_next_f_x10: Vec<i32>,
        plat_cands: Vec<Option<Vec<(f32, f32, usize)>>>,
        plat_cand_idx: Vec<usize>,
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

pub(super) const MIDAIR_ROOT_NODE: usize = usize::MAX;

pub(super) struct FastSurrogatePlanner {
    pub(super) phys: SurrogatePhysics,
    pub(super) rw: i32,
    pub(super) rh: i32,
    pub(super) pw: usize,
    pub(super) rel: [i32; 4],
    pub(super) solid_pref: Vec<u32>,
    pub(super) hazard_pref: Vec<u32>,
    pub(super) static_platforms: Vec<[i32; 4]>,
    pub(super) plat_pref: Vec<u32>,
    pub(super) static_refreshers: Vec<[i32; 4]>,
    pub(super) refresher_obj_flags: Vec<bool>,
    pub(super) exact_plats: Vec<ExactPlat>,
    pub(super) start_plat: usize,
    pub(super) root_grounded: bool,
    pub(super) midair_root_edges: Vec<(usize, usize)>,
    pub(super) goal_id: usize,
    pub(super) goal_mode: ShortcutGoalMode,
    pub(super) goal_bboxes: Vec<[i32; 4]>,
    pub(super) goal_center: (f64, f64),
    pub(super) default_goal_label: String,
    pub(super) cw: usize,
    pub(super) ch: usize,
    pub(super) open4: Vec<bool>,
    pub(super) opt_fields: Vec<Option<Vec<f32>>>,
    pub(super) opt_field_order: VecDeque<usize>,
    pub(super) dist1_goal: Vec<u16>,
    pub(super) min_dist1_goal: Vec<u16>,
    pub(super) dist1_plat_cache: HashMap<usize, Vec<u16>>,
    pub(super) dist1_plat_order: VecDeque<usize>,
    pub(super) max_dist1_plat_cache: usize,
    pub(super) adj: Vec<Vec<(usize, usize)>>,
    pub(super) banned_edges: HashSet<(usize, usize)>,
    pub(super) best_reached_plat: usize,
    pub(super) pass1_completed: bool,
    pub(super) root_snap: Rc<FastSearchSnapshot>,
    pub(super) root_x: f64,
    pub(super) root_y: f64,
    pub(super) root_v: f64,
    pub(super) root_dj: bool,
    pub(super) root_jh: bool,
    pub(super) root_held: u16,
    pub(super) stand_y_off: f64,
    pub(super) phase: SurrogatePhase,
}

pub(super) struct SurrogateMapRef<'a> {
    pub(super) phys: &'a SurrogatePhysics,
    pub(super) rw: i32,
    pub(super) rh: i32,
    pub(super) pw: usize,
    pub(super) rel: [i32; 4],
    pub(super) solid_pref: &'a [u32],
    pub(super) hazard_pref: &'a [u32],
    pub(super) plat_pref: &'a [u32],
    pub(super) static_platforms: &'a [[i32; 4]],
    pub(super) static_refreshers: &'a [[i32; 4]],
    pub(super) exact_plats: &'a [ExactPlat],
    pub(super) goal_id: usize,
    pub(super) goal_bboxes: &'a [[i32; 4]],
    pub(super) goal_center: (f64, f64),
    pub(super) cw: usize,
    pub(super) ch: usize,
}

impl<'a> SurrogateMapRef<'a> {
    #[inline]
    pub(super) fn is_touching_plat(&self, ix: i32, iy: i32) -> bool {
        rect_hit_solid(self.solid_pref, self.pw, self.rel, self.rw, self.rh, ix, iy + 1)
            || (!self.plat_pref.is_empty()
                && rect_hit_solid(self.plat_pref, self.pw, self.rel, self.rw, self.rh, ix, iy + 1))
    }

    #[inline]
    pub(super) fn is_goal_origin_hit(&self, ix: i32, iy: i32) -> bool {
        let pl = ix + self.rel[0];
        let pt = iy + self.rel[1];
        let pr = ix + self.rel[2];
        let pb = iy + self.rel[3];
        self.goal_bboxes
            .iter()
            .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
    }

    pub(super) fn sample_opt4(&self, field: &[f32], x: f64, y: f64) -> f32 {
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

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sim_step(
        &self,
        x: f64,
        y: f64,
        v: f64,
        dj: bool,
        prev_jh: bool,
        mask: u16,
        avoid: Option<&HashSet<(i32, i32)>>,
        used_ref: u64,
    ) -> Option<(f64, f64, f64, bool, bool, bool, bool, u64)> {
        let plat_opt = if self.plat_pref.is_empty() { None } else { Some(self.plat_pref) };
        self.phys.sim_with_params(
            self.solid_pref,
            self.hazard_pref,
            plat_opt,
            self.static_platforms,
            self.static_refreshers,
            self.goal_bboxes,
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
            used_ref,
        )
    }
}

#[derive(Clone)]
pub(super) struct CachedSurrogateRoom {
    pub(super) room_id: i32,
    pub(super) room_w: i32,
    pub(super) room_h: i32,
    pub(super) player_obj_override: Option<i32>,
    pub(super) player_mask_override: Option<i32>,
    pub(super) record_settings_rev: u64,
    pub(super) static_geom_hash: u64,
    pub(super) goal_mode: ShortcutGoalMode,
    pub(super) phys: SurrogatePhysics,
    pub(super) rel: [i32; 4],
    pub(super) solid_pref: Vec<u32>,
    pub(super) hazard_pref: Vec<u32>,
    pub(super) plat_pref: Vec<u32>,
    pub(super) static_platforms: Vec<[i32; 4]>,
    pub(super) static_refreshers: Vec<[i32; 4]>,
    pub(super) refresher_obj_flags: Vec<bool>,
    pub(super) exact_plats: Vec<ExactPlat>,
    pub(super) open4: Vec<bool>,
    pub(super) cw: usize,
    pub(super) ch: usize,
    pub(super) stand_y_off: f64,
    pub(super) adj: Vec<Vec<(usize, usize)>>,
    pub(super) dist1_goal: Vec<u16>,
    pub(super) min_dist1_goal: Vec<u16>,
    pub(super) goal_bboxes: Vec<[i32; 4]>,
    pub(super) goal_center: (f64, f64),
    pub(super) default_goal_label: String,
}

const fn _assert_surrogate_map_ref_sync()
where
    SurrogateMapRef<'static>: Sync,
{
}

#[inline]
pub(super) fn surrogate_worker_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 8)
}

pub(super) fn compute_static_geom_hash(analysis: &RoomAnalysis) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    analysis.room_id.hash(&mut h);
    analysis.room_w.hash(&mut h);
    analysis.room_h.hash(&mut h);
    analysis.player_bbox_rel.hash(&mut h);
    analysis.static_solids.hash(&mut h);
    analysis.static_platforms.hash(&mut h);
    analysis.static_refreshers.hash(&mut h);
    analysis.static_waters.hash(&mut h);
    analysis.static_vines.hash(&mut h);
    analysis.static_vine_behaviors.hash(&mut h);
    analysis.static_grav_arrows.hash(&mut h);
    analysis.static_env_effects.hash(&mut h);
    analysis.hazard_density.hash(&mut h);
    h.finish()
}

impl FastSurrogatePlanner {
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
        cache: Option<&CachedSurrogateRoom>,
        lang: Language,
    ) -> Option<Self> {
        let rw = analysis.room_w;
        let rh = analysis.room_h;
        if rw <= 0 || rh <= 0 || rw > 2048 || rh > 2048
            || goal_has_up_activated_entry(analysis, goal_mode, None)
        {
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
            ShortcutGoalMode::ShotBarrier{..} | ShortcutGoalMode::SwitchContact { .. } | ShortcutGoalMode::SpecificEntry { .. } | ShortcutGoalMode::WarpDestination { .. } => return None,
            ShortcutGoalMode::RoomEdge(_) | ShortcutGoalMode::CustomPoint(_, _) => false,
        };
        if analysis.moving_hazard_count > 0
            || analysis.moving_solid_count > 0
            || !analysis.mechanics.is_empty()
            || goal_warp_moving
        {
            return None;
        }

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

        let (goal_bboxes, default_goal_label) = if let Some(c) = cache_hit.filter(|c| c.goal_mode == goal_mode) {
            (c.goal_bboxes.clone(), c.default_goal_label.clone())
        } else {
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
                ShortcutGoalMode::ShotBarrier{..} | ShortcutGoalMode::SwitchContact { .. } | ShortcutGoalMode::SpecificEntry { .. } | ShortcutGoalMode::WarpDestination { .. } => return None,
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
                ShortcutGoalMode::CustomPoint(gx, gy) => {
                    let cx = gx.clamp(0, rw - 1);
                    let cy = gy.clamp(0, rh - 1);
                    goal_bboxes.push([
                        (cx - 12).max(0),
                        (cy - 12).max(0),
                        (cx + 12).min(rw - 1),
                        (cy + 12).min(rh - 1),
                    ]);
                    default_goal_label = format!("{} ({}, {})", tr(lang, "Point", "Точка"), cx, cy);
                },
            }
            if goal_bboxes.is_empty() {
                return None;
            }
            (goal_bboxes, default_goal_label)
        };

        let rw_u = rw as usize;
        let rh_u = rh as usize;
        let pw = rw_u + 1;

        let (
            rel,
            solid_pref,
            hazard_pref,
            static_platforms,
            plat_pref,
            phys,
            exact_plats,
            open4,
            cw,
            ch,
            stand_y_off,
            static_refreshers,
            refresher_obj_flags,
        ) = if let Some(c) = cache_hit {
            (
                c.rel,
                c.solid_pref.clone(),
                c.hazard_pref.clone(),
                c.static_platforms.clone(),
                c.plat_pref.clone(),
                c.phys,
                c.exact_plats.clone(),
                c.open4.clone(),
                c.cw,
                c.ch,
                c.stand_y_off,
                c.static_refreshers.clone(),
                c.refresher_obj_flags.clone(),
            )
        } else {
            let rel = analysis.player_bbox_rel;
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
            (
                rel,
                solid_pref,
                hazard_pref,
                static_platforms,
                plat_pref,
                phys,
                exact_plats,
                open4,
                cw,
                ch,
                stand_y_off,
                analysis.static_refreshers.clone(),
                analysis.refresher_obj_flags.clone(),
            )
        };

        fast_root_snap.restore(game);
        let start_si = fast_step_check(game, classifier, record_settings.player_mask_override, analysis)?;
        let root_held = read_held_mask_from_game(game, vks);
        let root_x = start_si.x;
        let root_y = start_si.y;
        let root_v = start_si.vspeed;
        let root_dj = start_si.djump.unwrap_or(1.0) > 0.0;
        let root_jh = (root_held & MASK_JUMP) != 0;

        let start_ix = gm8_round(root_x);
        let start_iy = gm8_round(root_y);
        let grounded_start_plat = exact_plats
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
            });
        let start_plat = grounded_start_plat.unwrap_or(0);
        let root_grounded = grounded_start_plat.is_some();

        let (dist1_goal, min_dist1_goal, goal_center) = if let Some(c) = cache_hit.filter(|c| c.goal_mode == goal_mode) {
            (c.dist1_goal.clone(), c.min_dist1_goal.clone(), c.goal_center)
        } else {
            let mut goal_seeds = Vec::new();
            for &[ol, ot, or, ob] in &goal_bboxes {
                let x0 = if ol >= rw { (rw - 1 - rel[2]).max(0) } else { (ol - rel[2]).clamp(0, rw - 1) };
                let x1 = if or < 0 { (-rel[0]).clamp(0, rw - 1) } else { (or - rel[0]).clamp(0, rw - 1) };
                let y0 = if ot >= rh { (rh - 1 - rel[3]).max(0) } else { (ot - rel[3]).clamp(0, rh - 1) };
                let y1 = if ob < 0 { (-rel[1]).clamp(0, rh - 1) } else { (ob - rel[1]).clamp(0, rh - 1) };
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
            (dist1_goal, min_dist1_goal, goal_center)
        };

        let n_plats = exact_plats.len();
        let adj = if let Some(c) = cache_hit {
            let mut reused = c.adj.clone();
            if c.goal_mode != goal_mode {
                for edges in &mut reused {
                    edges.retain(|&(to, _)| to < n_plats);
                }
            }
            reused
        } else {
            vec![Vec::new(); n_plats]
        };

        if root_grounded {
            #[cfg(test)]
            println!(
                "SURROGATE {}: {:?} plats={} refreshers={} start_plat={} d1_start={}",
                if cache_hit.is_some() { "CACHE_HIT" } else { "PROBED" },
                phys,
                exact_plats.len(),
                static_refreshers.len(),
                start_plat,
                min_dist1_goal[start_plat]
            );
        }

        let dist1_bytes = (rw as usize).saturating_mul(rh as usize).saturating_mul(2).max(1);
        let max_dist1_plat_cache = (MAX_DIST1_PLAT_CACHE_BYTES / dist1_bytes).clamp(4, 24);

        let mut planner = Self {
            phys,
            rw,
            rh,
            pw,
            rel,
            solid_pref,
            hazard_pref,
            static_platforms,
            plat_pref,
            static_refreshers,
            refresher_obj_flags,
            exact_plats,
            start_plat,
            root_grounded,
            midair_root_edges: Vec::new(),
            goal_id: n_plats,
            goal_mode,
            goal_bboxes,
            goal_center,
            default_goal_label,
            cw,
            ch,
            open4,
            opt_fields: vec![None; n_plats],
            opt_field_order: VecDeque::with_capacity(MAX_OPT_FIELDS_CACHED + 1),
            dist1_goal,
            min_dist1_goal,
            dist1_plat_cache: HashMap::new(),
            dist1_plat_order: VecDeque::with_capacity(max_dist1_plat_cache + 1),
            max_dist1_plat_cache,
            adj,
            banned_edges: HashSet::new(),
            best_reached_plat: start_plat,
            pass1_completed: false,
            root_snap: Rc::clone(fast_root_snap),
            root_x,
            root_y,
            root_v,
            root_dj,
            root_jh,
            root_held,
            stand_y_off,
            phase: SurrogatePhase::Exhausted,
        };
        if planner.root_grounded {
            planner.phase = planner.make_build_graph_phase(0);
        }

        if !planner.root_grounded {
            let init = [(root_x, root_y, root_v, root_dj, root_jh, false)];
            let start_d1_idx =
                (start_iy.clamp(0, rh - 1) as usize) * rw_u + (start_ix.clamp(0, rw - 1) as usize);
            if planner.dist1_goal[start_d1_idx] < 1_000 {
                let (win, _) = planner.fast_astar_1px(
                    &init,
                    planner.goal_id,
                    &planner.dist1_goal,
                    1.5,
                    3.0,
                    60_000,
                    180,
                    None,
                    0,
                );
                if let Some((_, seq, _, _)) = win {
                    planner.midair_root_edges.push((planner.goal_id, seq.len()));
                }
            }

            let mut cands: Vec<(i32, u16, usize)> = Vec::new();
            for (pj, q) in planner.exact_plats.iter().enumerate() {
                let dx = if start_ix < q.safe_x0 {
                    q.safe_x0 - start_ix
                } else if start_ix > q.safe_x1 {
                    start_ix - q.safe_x1
                } else {
                    0
                };
                if dx <= 280 && q.sy_i - start_iy >= -180 {
                    cands.push((dx + (q.sy_i - start_iy).abs().min(320), planner.min_dist1_goal[pj], pj));
                }
            }
            cands.sort_unstable();
            cands.truncate(16);

            for &(_, _, pj) in &cands {
                planner.ensure_opt_field(pj);
            }
            let worker_count = surrogate_worker_count();
            let midair_results: Vec<(usize, Option<(usize, Vec<u16>, f64, f64)>)> = {
                let map_ref = planner.map_ref();
                let jobs: Vec<_> = cands
                    .iter()
                    .enumerate()
                    .map(|(idx, &(_, _, pj))| {
                        let q = planner.exact_plats[pj];
                        let max_d = if q.sy_i - start_iy > 160 { 220 } else { 140 };
                        let opt_slice = planner.opt_fields[pj].as_deref();
                        (idx, pj, max_d, opt_slice)
                    })
                    .collect();

                let run_one = |(idx, pj, max_d, opt_slice): &(usize, usize, u8, Option<&[f32]>)| {
                    let (mut win, _) = Self::run_weighted_astar_opt4(
                        &map_ref,
                        &init,
                        *pj,
                        *opt_slice,
                        40_000,
                        *max_d,
                        false,
                        None,
                        0,
                        1.65,
                    );
                    if win.is_none() && *idx < 6 {
                        let (w2, _) = Self::run_weighted_astar_opt4(
                            &map_ref,
                            &init,
                            *pj,
                            None,
                            30_000,
                            *max_d,
                            true,
                            None,
                            0,
                            1.45,
                        );
                        win = w2;
                    }
                    (*pj, win)
                };

                let mut out = Vec::with_capacity(jobs.len());
                for chunk in jobs.chunks(worker_count) {
                    if chunk.len() == 1 {
                        out.push(run_one(&chunk[0]));
                    } else {
                        std::thread::scope(|scope| {
                            let handles: Vec<_> = chunk.iter().map(|job| scope.spawn(move || run_one(job))).collect();
                            for h in handles {
                                out.push(h.join().unwrap());
                            }
                        });
                    }
                }
                out
            };
            for (pj, win) in midair_results {
                if let Some((_, seq, _, _)) = win {
                    planner.midair_root_edges.push((pj, seq.len()));
                }
            }

            if planner.midair_root_edges.is_empty() {
                #[cfg(test)]
                eprintln!(
                    "PROBE DIAG: midair_root_edges empty (start=({:.2},{:.2},v={:.3},dj={}), cands={})",
                    root_x,
                    root_y,
                    root_v,
                    root_dj,
                    cands.len()
                );
                return None;
            }
            planner
                .midair_root_edges
                .sort_by_key(|&(v, cost)| (if v < n_plats { planner.min_dist1_goal[v] } else { 0 }, cost));
            planner.start_plat = planner
                .midair_root_edges
                .iter()
                .find(|&&(v, _)| v < n_plats)
                .map(|&(v, _)| v)
                .unwrap_or(0);
            planner.best_reached_plat = planner.start_plat;

            planner.phase = planner.make_build_graph_phase(0);
            if planner.midair_root_edges.iter().any(|&(v, _)| v == planner.goal_id) {
                planner.phase = planner.make_stitching_phase(0);
            }
            #[cfg(test)]
            println!(
                "SURROGATE {}: {:?} plats={} refreshers={} start_plat={} d1_start={} (midair edges={})",
                if cache_hit.is_some() { "CACHE_HIT" } else { "PROBED" },
                planner.phys,
                planner.exact_plats.len(),
                planner.static_refreshers.len(),
                planner.start_plat,
                planner.min_dist1_goal[planner.start_plat],
                planner.midair_root_edges.len(),
            );
        }

        Some(planner)
    }

    pub(super) fn export_cache(&self, analysis: &RoomAnalysis, record_settings: &RecordSettings) -> CachedSurrogateRoom {
        CachedSurrogateRoom {
            room_id: analysis.room_id,
            room_w: self.rw,
            room_h: self.rh,
            player_obj_override: record_settings.player_object_override,
            player_mask_override: record_settings.player_mask_override,
            record_settings_rev: record_settings.revision,
            static_geom_hash: compute_static_geom_hash(analysis),
            goal_mode: self.goal_mode,
            phys: self.phys,
            rel: self.rel,
            solid_pref: self.solid_pref.clone(),
            hazard_pref: self.hazard_pref.clone(),
            plat_pref: self.plat_pref.clone(),
            static_platforms: self.static_platforms.clone(),
            static_refreshers: self.static_refreshers.clone(),
            refresher_obj_flags: self.refresher_obj_flags.clone(),
            exact_plats: self.exact_plats.clone(),
            open4: self.open4.clone(),
            cw: self.cw,
            ch: self.ch,
            stand_y_off: self.stand_y_off,
            adj: self.adj.clone(),
            dist1_goal: self.dist1_goal.clone(),
            min_dist1_goal: self.min_dist1_goal.clone(),
            goal_bboxes: self.goal_bboxes.clone(),
            goal_center: self.goal_center,
            default_goal_label: self.default_goal_label.clone(),
        }
    }

    pub(super) fn map_ref(&self) -> SurrogateMapRef<'_> {
        SurrogateMapRef {
            phys: &self.phys,
            rw: self.rw,
            rh: self.rh,
            pw: self.pw,
            rel: self.rel,
            solid_pref: &self.solid_pref,
            hazard_pref: &self.hazard_pref,
            plat_pref: &self.plat_pref,
            static_platforms: &self.static_platforms,
            static_refreshers: &self.static_refreshers,
            exact_plats: &self.exact_plats,
            goal_id: self.goal_id,
            goal_bboxes: &self.goal_bboxes,
            goal_center: self.goal_center,
            cw: self.cw,
            ch: self.ch,
        }
    }

    pub(super) fn build_best_platform_trail(&self, target_pi: usize, anchor_room: i32) -> Vec<ShortcutTrajPoint> {
        let mut pts = Vec::new();
        let n_plats = self.exact_plats.len();
        if target_pi >= n_plats || (self.root_grounded && target_pi == self.start_plat) {
            return pts;
        }
        let mut prev: Vec<Option<usize>> = vec![None; n_plats];
        let mut seen = vec![false; n_plats];
        let mut q = VecDeque::new();
        if self.root_grounded {
            seen[self.start_plat] = true;
            q.push_back(self.start_plat);
        } else {
            for &(v, _) in &self.midair_root_edges {
                if v < n_plats && !seen[v] {
                    seen[v] = true;
                    prev[v] = Some(MIDAIR_ROOT_NODE);
                    q.push_back(v);
                }
            }
        }
        while let Some(u) = q.pop_front() {
            if u == target_pi {
                break;
            }
            for &(v, _) in &self.adj[u] {
                if v < n_plats && !seen[v] {
                    seen[v] = true;
                    prev[v] = Some(u);
                    q.push_back(v);
                }
            }
        }
        if !seen[target_pi] {
            return pts;
        }
        let mut chain = Vec::new();
        let mut cur = target_pi;
        while !(self.root_grounded && cur == self.start_plat) {
            chain.push(cur);
            let Some(p) = prev[cur] else {
                return pts;
            };
            if p == MIDAIR_ROOT_NODE {
                break;
            }
            cur = p;
        }
        chain.reverse();
        pts.push(ShortcutTrajPoint {
            room_id: anchor_room,
            x: self.root_x as f32,
            y: self.root_y as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        });
        for pi in chain {
            let p = &self.exact_plats[pi];
            pts.push(ShortcutTrajPoint {
                room_id: anchor_room,
                x: ((p.safe_x0 + p.safe_x1) as f32) * 0.5,
                y: p.sy_i as f32,
                is_jump: false,
                is_shoot: false,
                is_mechanic: false,
            });
        }
        pts
    }

    #[inline]
    pub(super) fn is_solid(&self, ox: i32, oy: i32) -> bool {
        rect_hit_solid(&self.solid_pref, self.pw, self.rel, self.rw, self.rh, ox, oy)
    }

    #[inline]
    #[allow(dead_code)]
    pub(super) fn is_hazard(&self, ox: i32, oy: i32) -> bool {
        rect_hit_hazard(&self.hazard_pref, self.pw, self.rel, self.rw, self.rh, ox, oy)
    }

    #[inline]
    pub(super) fn is_grounded_v(&self, v: f64) -> bool {
        v >= -0.05 && v <= self.phys.gravity + 0.05
    }

    #[inline]
    pub(super) fn is_on_plat_top(&self, ix: i32, iy: i32) -> bool {
        self.static_platforms
            .iter()
            .any(|&[pl, pt, pr, _]| pt - 1 - self.rel[3] == iy && ix + self.rel[2] >= pl && ix + self.rel[0] <= pr)
    }

    #[inline]
    pub(super) fn is_touching_plat(&self, ix: i32, iy: i32) -> bool {
        self.is_solid(ix, iy + 1)
            || (!self.plat_pref.is_empty()
                && rect_hit_solid(&self.plat_pref, self.pw, self.rel, self.rw, self.rh, ix, iy + 1))
    }

    #[inline]
    pub(super) fn is_grounded_at(&self, ix: i32, iy: i32, v: f64) -> bool {
        self.is_grounded_v(v) && (self.is_solid(ix, iy + 1) || self.is_on_plat_top(ix, iy))
    }

    pub(super) fn has_stepping_block_between(&self, p: ExactPlat, q: ExactPlat) -> bool {
        if p.y - q.y <= 48 {
            return false;
        }
        let x0 = p.safe_x0.min(q.safe_x0) - 140;
        let x1 = p.safe_x1.max(q.safe_x1) + 140;
        let y0 = q.y + 16;
        let y1 = p.y - 16;
        self.exact_plats
            .iter()
            .any(|m| m.y >= y0 && m.y <= y1 && m.safe_x1 >= x0 && m.safe_x0 <= x1)
    }

    pub(super) fn has_platform_between(&self, p: ExactPlat, q: ExactPlat) -> bool {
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

    pub(super) fn has_refresher_between(&self, p: ExactPlat, q: ExactPlat) -> bool {
        if self.static_refreshers.is_empty() {
            return false;
        }
        let x0 = p.safe_x0.min(q.safe_x0) - 220;
        let x1 = p.safe_x1.max(q.safe_x1) + 220;
        let y0 = p.sy_i.min(q.sy_i) - 220;
        let y1 = p.sy_i.max(q.sy_i) + 220;
        self.static_refreshers
            .iter()
            .any(|&[rl, rt, rr, rb]| rr >= x0 && rl <= x1 && rb >= y0 && rt <= y1)
    }

    pub(super) fn compute_init_used_ref(&self, game: &Game) -> u64 {
        if self.static_refreshers.is_empty() {
            return 0;
        }
        let mut active_bboxes: Vec<[i32; 4]> = Vec::new();
        let mut it = game.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(h);
            let oid = inst.object_index.get();
            if oid < 0
                || !self.refresher_obj_flags.get(oid as usize).copied().unwrap_or(false)
                || !inst.visible.get()
            {
                continue;
            }
            let mask_id = {
                let m = inst.mask_index.get();
                if m >= 0 { m } else { inst.sprite_index.get() }
            };
            let spr = game.assets.sprites.get_asset(mask_id).map(|s| s.as_ref());
            if let Some(bb) = compute_gm8_bbox_i32(inst, spr) {
                active_bboxes.push(bb);
            }
        }
        let mut mask = 0u64;
        for (ri, &rb) in self.static_refreshers.iter().enumerate() {
            if !active_bboxes.contains(&rb) {
                mask |= 1u64 << ri;
            }
        }
        mask
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sim_step(
        &self,
        x: f64,
        y: f64,
        v: f64,
        dj: bool,
        prev_jh: bool,
        mask: u16,
        avoid: Option<&HashSet<(i32, i32)>>,
        used_ref: u64,
    ) -> Option<(f64, f64, f64, bool, bool, bool, bool, u64)> {
        let plat_opt = if self.plat_pref.is_empty() { None } else { Some(self.plat_pref.as_slice()) };
        self.phys.sim_with_params(
            &self.solid_pref,
            &self.hazard_pref,
            plat_opt,
            &self.static_platforms,
            &self.static_refreshers,
            &self.goal_bboxes,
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
            used_ref,
        )
    }

    pub(super) fn fill_actions(&self, gr: bool, jh: bool, dj: bool, is_rising: bool, on_plat: bool, prev_dir: i8, buf: &mut [u16; 18]) -> usize {
        Self::fill_actions_for_phys(&self.phys, gr, jh, dj, is_rising, on_plat, prev_dir, buf)
    }

    pub(super) fn fill_actions_for_phys(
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
            } else {
                for &dm in &dir_order {
                    buf[n] = MASK_JUMP_REPRESS | dm;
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
    pub(super) fn refresher_approach_bonus(static_refreshers: &[[i32; 4]], used_ref: u64, nx: f64, ny: f64, ndj: bool) -> f32 {
        if ndj || static_refreshers.is_empty() {
            return 0.0;
        }
        let mut best_d = f32::INFINITY;
        for (ri, &[rl, rt, rr, rb]) in static_refreshers.iter().enumerate() {
            if (used_ref & (1u64 << ri)) == 0 {
                let rcx = ((rl + rr) as f32) * 0.5;
                let rcy = ((rt + rb) as f32) * 0.5;
                let rd = (nx as f32 - rcx).abs() + (ny as f32 - rcy).abs();
                if rd < best_d {
                    best_d = rd;
                }
            }
        }
        if best_d < 160.0 { 40.0 - best_d * 0.22 } else { 0.0 }
    }

    #[inline]
    pub(super) fn pack_key(x: f64, y: f64, v: f64, dj: bool, jh: bool, gr: bool, on_plat: bool, used_ref: u64) -> u64 {
        let ix = gm8_round(x).clamp(0, 4095) as u64;
        let iy2 = gm8_round(y * 2.0).clamp(0, 8191) as u64;
        let iv2 = (gm8_round(v * 2.0) + 64).clamp(0, 255) as u64;
        let ref_hash = (used_ref ^ (used_ref >> 27) ^ (used_ref >> 54)) & 0x07FF_FFFF;
        ix | (iy2 << 12)
            | (iv2 << 25)
            | (u64::from(dj) << 33)
            | (u64::from(jh) << 34)
            | (u64::from(gr) << 35)
            | (u64::from(on_plat) << 36)
            | (ref_hash << 37)
    }

    #[inline]
    pub(super) fn is_goal_bbox_hit(&self, bbox: Option<[i32; 4]>) -> bool {
        let Some([pl, pt, pr, pb]) = bbox else {
            return false;
        };
        self.goal_bboxes
            .iter()
            .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
    }

    #[inline]
    pub(super) fn is_goal_origin_hit(&self, ix: i32, iy: i32) -> bool {
        let pl = ix + self.rel[0];
        let pt = iy + self.rel[1];
        let pr = ix + self.rel[2];
        let pb = iy + self.rel[3];
        self.goal_bboxes
            .iter()
            .any(|&[ol, ot, or, ob]| pl <= or && pr >= ol && pt <= ob && pb >= ot)
    }

    pub(super) fn bfs_1px_with(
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

    pub(super) fn ensure_opt_field(&mut self, pj: usize) -> &Vec<f32> {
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

            // Dial's 8-bucket exact octile distance on 4x4 grid (cardinal = 5 -> 4.0px, diag = 7 -> 5.6px).
            let total = self.cw * self.ch;
            let mut dist_u = vec![u32::MAX; total];
            let mut buckets: [Vec<usize>; 8] = Default::default();
            let mut remaining = 0usize;
            for (cx, cy) in seeds {
                if cx < self.cw && cy < self.ch {
                    let idx = cy * self.cw + cx;
                    if self.open4[idx] && dist_u[idx] == u32::MAX {
                        dist_u[idx] = 0;
                        buckets[0].push(idx);
                        remaining += 1;
                    }
                }
            }
            const DIRS: [(i32, i32, u32); 8] = [
                (-1, 0, 5), (1, 0, 5), (0, -1, 5), (0, 1, 5),
                (-1, -1, 7), (1, -1, 7), (-1, 1, 7), (1, 1, 7),
            ];
            let cw_i = self.cw as i32;
            let ch_i = self.ch as i32;
            let mut cur_d = 0u32;
            while remaining > 0 {
                let b = (cur_d as usize) & 7;
                if buckets[b].is_empty() {
                    cur_d += 1;
                    continue;
                }
                while let Some(idx) = buckets[b].pop() {
                    remaining -= 1;
                    if dist_u[idx] != cur_d {
                        continue;
                    }
                    let cx = (idx % self.cw) as i32;
                    let cy = (idx / self.cw) as i32;
                    for &(dx, dy, w) in &DIRS {
                        let nx = cx + dx;
                        let ny = cy + dy;
                        if nx >= 0 && ny >= 0 && nx < cw_i && ny < ch_i {
                            let nidx = (ny as usize) * self.cw + (nx as usize);
                            if !self.open4[nidx] {
                                continue;
                            }
                            if dx != 0 && dy != 0 {
                                let c1 = (cy as usize) * self.cw + (nx as usize);
                                let c2 = (ny as usize) * self.cw + (cx as usize);
                                if !self.open4[c1] && !self.open4[c2] {
                                    continue;
                                }
                            }
                            let nd = cur_d + w;
                            if nd < dist_u[nidx] {
                                dist_u[nidx] = nd;
                                buckets[(nd as usize) & 7].push(nidx);
                                remaining += 1;
                            }
                        }
                    }
                }
                cur_d += 1;
            }
            let dist: Vec<f32> = dist_u
                .into_iter()
                .map(|d| if d == u32::MAX { f32::INFINITY } else { (d as f32) * 0.8 })
                .collect();
            while self.opt_field_order.len() >= MAX_OPT_FIELDS_CACHED {
                if let Some(old_pj) = self.opt_field_order.pop_front() {
                    if old_pj != pj {
                        self.opt_fields[old_pj] = None;
                    }
                }
            }
            self.opt_fields[pj] = Some(dist);
            self.opt_field_order.push_back(pj);
        }
        self.opt_fields[pj].as_ref().unwrap()
    }

    pub(super) fn ensure_dist1_plat(&mut self, pj: usize) -> &Vec<u16> {
        if !self.dist1_plat_cache.contains_key(&pj) {
            let q = self.exact_plats[pj];
            let seeds: Vec<(i32, i32)> = (q.safe_x0..=q.safe_x1).map(|x| (x, q.sy_i)).collect();
            let d = Self::bfs_1px_with(&self.solid_pref, &self.hazard_pref, self.pw, self.rel, self.rw, self.rh, &seeds);
            while self.dist1_plat_cache.len() >= self.max_dist1_plat_cache {
                let Some(old_pj) = self.dist1_plat_order.pop_front() else {
                    break;
                };
                if old_pj != pj {
                    self.dist1_plat_cache.remove(&old_pj);
                }
            }
            self.dist1_plat_order.push_back(pj);
            self.dist1_plat_cache.insert(pj, d);
        }
        self.dist1_plat_cache.get(&pj).unwrap()
    }

    pub(super) fn sample_opt4(&self, field: &[f32], x: f64, y: f64) -> f32 {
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

    pub(super) fn starts_for_ep(&self, pi: usize, max_count: usize) -> Vec<f64> {
        let p = &self.exact_plats[pi];
        let count = (p.safe_x1 - p.safe_x0 + 1) as usize;
        if max_count == 0 || count <= max_count {
            return (p.safe_x0..=p.safe_x1).map(f64::from).collect();
        }
        if max_count == 1 {
            return vec![f64::from((p.safe_x0 + p.safe_x1) / 2)];
        }
        let mut xs = Vec::with_capacity(max_count + 4);
        for e in [p.safe_x0, (p.safe_x0 + 1).min(p.safe_x1), (p.safe_x1 - 1).max(p.safe_x0), p.safe_x1] {
            if !xs.contains(&e) {
                xs.push(e);
            }
        }
        for i in 0..max_count {
            let x = p.safe_x0 + ((i as i32) * (count as i32 - 1)) / (max_count as i32 - 1);
            if !xs.contains(&x) {
                xs.push(x);
            }
        }
        xs.sort_unstable();
        xs.into_iter().map(f64::from).collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_weighted_astar_opt4(
        map: &SurrogateMapRef<'_>,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        opt_field: Option<&[f32]>,
        max_exp: usize,
        max_depth: u8,
        use_direct_xy: bool,
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
        w_astar: f32,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        if init_states.is_empty() {
            return (None, 0);
        }
        let v_h = map.phys.max_speed.max(1.0) as f32;
        let ty = if target_pj == map.goal_id {
            map.goal_center.1
        } else {
            f64::from(map.exact_plats[target_pj].sy_i)
        };
        let score_fn = |nx: f64, ny: f64, ndj: bool, ngr: bool, non_plat: bool, n_used: u64, nd: usize, sm_pen: u16| -> f32 {
            let h_px = if !use_direct_xy {
                if let Some(f) = opt_field {
                    map.sample_opt4(f, nx, ny)
                } else {
                    let (dx, dy) = if target_pj == map.goal_id {
                        let mut bdx = f64::INFINITY;
                        let mut bdy = f64::INFINITY;
                        let mut bs = f64::INFINITY;
                        for &[ol, ot, or, ob] in map.goal_bboxes {
                            let ddx = (f64::from(ol - map.rel[2]) - nx).max(nx - f64::from(or - map.rel[0])).max(0.0);
                            let ddy = (f64::from(ot - map.rel[3]) - ny).max(ny - f64::from(ob - map.rel[1])).max(0.0);
                            if ddx + ddy < bs {
                                bs = ddx + ddy;
                                bdx = ddx;
                                bdy = ddy;
                            }
                        }
                        (if bdx.is_finite() { bdx } else { 0.0 }, if bdy.is_finite() { bdy } else { 0.0 })
                    } else {
                        let q = &map.exact_plats[target_pj];
                        let ddx = (f64::from(q.safe_x0) - nx).max(nx - f64::from(q.safe_x1)).max(0.0);
                        let ddy = (f64::from(q.sy_i) - ny).abs();
                        (ddx, ddy)
                    };
                    (dx.max(dy) + 0.414 * dx.min(dy)) as f32
                }
            } else {
                let (dx, dy) = if target_pj == map.goal_id {
                    let mut bdx = f64::INFINITY;
                    let mut bdy = f64::INFINITY;
                    let mut bs = f64::INFINITY;
                    for &[ol, ot, or, ob] in map.goal_bboxes {
                        let ddx = (f64::from(ol - map.rel[2]) - nx).max(nx - f64::from(or - map.rel[0])).max(0.0);
                        let ddy = (f64::from(ot - map.rel[3]) - ny).max(ny - f64::from(ob - map.rel[1])).max(0.0);
                        if ddx + ddy < bs {
                            bs = ddx + ddy;
                            bdx = ddx;
                            bdy = ddy;
                        }
                    }
                    (if bdx.is_finite() { bdx } else { 0.0 }, if bdy.is_finite() { bdy } else { 0.0 })
                } else {
                    let q = &map.exact_plats[target_pj];
                    let ddx = (f64::from(q.safe_x0) - nx).max(nx - f64::from(q.safe_x1)).max(0.0);
                    let ddy = (f64::from(q.sy_i) - ny).abs();
                    (ddx, ddy)
                };
                (dx.max(dy) + 0.414 * dx.min(dy)) as f32
            };
            let h_frames = h_px / v_h;
            let djump_bonus = if ndj && h_px > 36.0 { 7.5 } else { 0.0 };
            let plat_bonus = if !ngr && non_plat && (!ndj || ny > ty + 24.0) { 4.5 } else { 0.0 };
            let ref_bonus = Self::refresher_approach_bonus(map.static_refreshers, n_used, nx, ny, ndj) * (1.0 / 3.0);
            let smooth_frames = (sm_pen as f32) * 0.25;
            -(nd as f32) - w_astar * h_frames - smooth_frames + djump_bonus + plat_bonus + ref_bonus
        };

        let mut nodes: Vec<SurrogateNode> = Vec::with_capacity(512);
        let mut roots_of: Vec<usize> = Vec::with_capacity(512);
        let mut heap: BinaryHeap<u64> = BinaryHeap::with_capacity(512);
        let mut vis = FastGTable::with_capacity(2048);

        for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
            let son_plat = map.is_touching_plat(gm8_round(sx), gm8_round(sy));
            let k = Self::pack_key(sx, sy, sv, sdj, sjh, sgr, son_plat, init_used_ref);
            if vis.insert_if_better(k, 0) {
                let idx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: u32::MAX,
                    mask: 0,
                    d: 0,
                    x: sx,
                    y: sy,
                    v: sv,
                    dj: sdj,
                    jh: sjh,
                    gr: sgr,
                    on_plat: son_plat,
                    used_ref: init_used_ref,
                    prev_dir: 0,
                    smooth_pen: 0,
                });
                roots_of.push(si_idx);
                let sc = score_fn(sx, sy, sdj, sgr, son_plat, init_used_ref, 0, 0);
                heap.push(pack_heap_item(sc, idx));
            }
        }

        let max_depth_u = max_depth as usize;
        let mut exp = 0usize;
        let mut act_buf = [0u16; 18];
        while let Some(item) = heap.pop() {
            if exp >= max_exp {
                break;
            }
            let ni = unpack_node_idx(item);
            let n = nodes[ni];
            let nk = Self::pack_key(n.x, n.y, n.v, n.dj, n.jh, n.gr, n.on_plat, n.used_ref);
            if n.d > vis.get(nk) {
                continue;
            }
            exp += 1;
            if n.d >= max_depth {
                continue;
            }
            let act_cnt =
                Self::fill_actions_for_phys(map.phys, n.gr, n.jh, n.dj, n.v < -1.0, n.on_plat, n.prev_dir, &mut act_buf);
            for ai in 0..act_cnt {
                let m = act_buf[ai];
                let Some((nx, ny, nv, ndj, njh, ngr, non_plat, n_used)) =
                    map.sim_step(n.x, n.y, n.v, n.dj, n.jh, m, avoid, n.used_ref)
                else {
                    continue;
                };
                let nd = (n.d as usize) + 1;
                let ix = gm8_round(nx);
                let iy = gm8_round(ny);
                let hit = if target_pj == map.goal_id {
                    map.is_goal_origin_hit(ix, iy)
                } else {
                    let q = &map.exact_plats[target_pj];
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
                if nd + min_frames_to_target(map.phys, nx, ny, map.rel, map.exact_plats, map.goal_id, map.goal_bboxes, target_pj) > max_depth_u {
                    continue;
                }
                let k = Self::pack_key(nx, ny, nv, ndj, njh, ngr, non_plat, n_used);
                if !vis.insert_if_better(k, nd.min(250) as u8) {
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
                let sc = score_fn(nx, ny, ndj, ngr, non_plat, n_used, nd, new_sm_pen);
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
                    used_ref: n_used,
                    prev_dir: next_dir,
                    smooth_pen: new_sm_pen,
                });
                roots_of.push(0);
                heap.push(pack_heap_item(sc, cidx));
            }
        }
        (None, exp)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_gbfs_core(
        map: &SurrogateMapRef<'_>,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        opt_field: Option<&[f32]>,
        max_exp: usize,
        max_depth: u8,
        use_direct_xy: bool,
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        Self::run_weighted_astar_opt4(
            map,
            init_states,
            target_pj,
            opt_field,
            max_exp,
            max_depth,
            use_direct_xy,
            avoid,
            init_used_ref,
            1.65,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fast_weighted_astar_opt4(
        &self,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        opt_field: Option<&[f32]>,
        max_exp: usize,
        max_depth: u8,
        use_direct_xy: bool,
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
        w_astar: f32,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        let map = self.map_ref();
        Self::run_weighted_astar_opt4(
            &map,
            init_states,
            target_pj,
            opt_field,
            max_exp,
            max_depth,
            use_direct_xy,
            avoid,
            init_used_ref,
            w_astar,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fast_gbfs_init(
        &self,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        opt_field: Option<&[f32]>,
        max_exp: usize,
        max_depth: u8,
        use_direct_xy: bool,
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
    ) -> (Option<(usize, Vec<u16>, f64, f64)>, usize) {
        let map = self.map_ref();
        Self::run_weighted_astar_opt4(
            &map,
            init_states,
            target_pj,
            opt_field,
            max_exp,
            max_depth,
            use_direct_xy,
            avoid,
            init_used_ref,
            1.65,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn fast_astar_1px(
        &self,
        init_states: &[(f64, f64, f64, bool, bool, bool)],
        target_pj: usize,
        dist1: &[u16],
        w_h: f32,
        w_g: f32,
        max_exp: usize,
        max_depth: u8,
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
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
            &self.static_refreshers,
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
            init_used_ref,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_astar_core(
        phys: &SurrogatePhysics,
        rw: i32,
        rh: i32,
        pw: usize,
        rel: [i32; 4],
        solid_pref: &[u32],
        hazard_pref: &[u32],
        plat_pref: &[u32],
        static_platforms: &[[i32; 4]],
        static_refreshers: &[[i32; 4]],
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
        init_used_ref: u64,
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
        let score_fn = |nx: f64, ny: f64, ndj: bool, ngr: bool, non_plat: bool, n_used: u64, nd: usize, sm_pen: u16| -> f32 {
            let d1 = lookup_d1(nx, ny);
            let d1_f = if d1 == u16::MAX { 9999.0 } else { f32::from(d1) };
            let plat_bonus = if !ngr && non_plat && (!ndj || d1 > 32) { 24.0 } else { 0.0 };
            let ref_bonus = Self::refresher_approach_bonus(static_refreshers, n_used, nx, ny, ndj);
            -d1_f * w_h
                - (nd as f32) * w_g
                + if ndj && d1 > 28 { 35.0 } else { 0.0 }
                + plat_bonus
                + ref_bonus
                - (sm_pen as f32) * 1.2
        };

        let mut nodes: Vec<SurrogateNode> = Vec::with_capacity(1024);
        let mut roots_of: Vec<usize> = Vec::with_capacity(1024);
        let mut heap: BinaryHeap<u64> = BinaryHeap::with_capacity(1024);
        let mut vis = FastGTable::with_capacity(4096);

        for (si_idx, &(sx, sy, sv, sdj, sjh, sgr)) in init_states.iter().enumerate() {
            let son_plat = rect_hit_solid(solid_pref, pw, rel, rw, rh, gm8_round(sx), gm8_round(sy) + 1)
                || plat_opt.is_some_and(|pp| rect_hit_solid(pp, pw, rel, rw, rh, gm8_round(sx), gm8_round(sy) + 1));
            let k = Self::pack_key(sx, sy, sv, sdj, sjh, sgr, son_plat, init_used_ref);
            if vis.insert_if_better(k, 0) {
                let idx = nodes.len();
                nodes.push(SurrogateNode {
                    parent: u32::MAX,
                    mask: 0,
                    d: 0,
                    x: sx,
                    y: sy,
                    v: sv,
                    dj: sdj,
                    jh: sjh,
                    gr: sgr,
                    on_plat: son_plat,
                    used_ref: init_used_ref,
                    prev_dir: 0,
                    smooth_pen: 0,
                });
                roots_of.push(si_idx);
                let sc = score_fn(sx, sy, sdj, sgr, son_plat, init_used_ref, 0, 0);
                heap.push(pack_heap_item(sc, idx));
            }
        }

        let max_depth_u = max_depth as usize;
        let v_h = phys.max_speed.max(0.5);
        let v_v = phys.max_vspeed.max(phys.jump1_v.abs()).max(1.0);
        let v_diag = v_h + v_v;
        let mut exp = 0usize;
        let mut act_buf = [0u16; 18];
        while let Some(item) = heap.pop() {
            if exp >= max_exp {
                break;
            }
            let ni = unpack_node_idx(item);
            let n = nodes[ni];
            let nk = Self::pack_key(n.x, n.y, n.v, n.dj, n.jh, n.gr, n.on_plat, n.used_ref);
            if n.d > vis.get(nk) {
                continue;
            }
            exp += 1;
            if n.d >= max_depth {
                continue;
            }
            let act_cnt = Self::fill_actions_for_phys(phys, n.gr, n.jh, n.dj, n.v < -1.0, n.on_plat, n.prev_dir, &mut act_buf);
            for ai in 0..act_cnt {
                let m = act_buf[ai];
                let Some((nx, ny, nv, ndj, njh, ngr, non_plat, n_used)) = phys.sim_with_params(
                    solid_pref,
                    hazard_pref,
                    plat_opt,
                    static_platforms,
                    static_refreshers,
                    goal_bboxes,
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
                    n.used_ref,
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
                let mut min_rem = min_frames_to_target(phys, nx, ny, rel, exact_plats, goal_id, goal_bboxes, target_pj);
                let d1_c = lookup_d1(nx, ny);
                if d1_c < u16::MAX {
                    let d1_lb = ((f64::from(d1_c) - 1.5).max(0.0) / v_diag).floor() as usize;
                    min_rem = min_rem.max(d1_lb);
                }
                if nd + min_rem > max_depth_u {
                    continue;
                }
                let k = Self::pack_key(nx, ny, nv, ndj, njh, ngr, non_plat, n_used);
                if !vis.insert_if_better(k, nd.min(250) as u8) {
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
                let sc = score_fn(nx, ny, ndj, ngr, non_plat, n_used, nd, new_sm_pen);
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
                    used_ref: n_used,
                    prev_dir: next_dir,
                    smooth_pen: new_sm_pen,
                });
                roots_of.push(0);
                heap.push(pack_heap_item(sc, cidx));
            }
        }
        (None, exp)
    }

    pub(super) fn edge_weight(
        &self,
        v: usize,
        w: usize,
        attempt_number: usize,
        avoid_corridor_cells: &HashSet<(i32, i32)>,
        prng: &mut SplitMix64,
    ) -> u64 {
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
        eff_w.max(1)
    }

    pub(super) fn shortest_chain(
        &self,
        banned_edges: &HashSet<(usize, usize)>,
        attempt_number: usize,
        avoid_corridor_cells: &HashSet<(i32, i32)>,
        prng: &mut SplitMix64,
    ) -> Option<Vec<(usize, usize)>> {
        let n_nodes = self.exact_plats.len() + 1;
        let mut dist = vec![u64::MAX; n_nodes];
        let mut prev: Vec<Option<usize>> = vec![None; n_nodes];
        let v_max = self.phys.max_speed.max(self.phys.max_vspeed).max(self.phys.jump1_v.abs()).max(1.0);
        let h_of = |u: usize| -> u64 {
            if u >= self.exact_plats.len() || self.min_dist1_goal[u] == u16::MAX {
                0
            } else {
                ((f64::from(self.min_dist1_goal[u]) / v_max) * 100.0) as u64
            }
        };
        let mut pq: BinaryHeap<std::cmp::Reverse<(u64, u64, usize)>> = BinaryHeap::new();
        if self.root_grounded {
            dist[self.start_plat] = 0;
            pq.push(std::cmp::Reverse((h_of(self.start_plat), 0, self.start_plat)));
        } else {
            for &(v, w) in &self.midair_root_edges {
                if banned_edges.contains(&(MIDAIR_ROOT_NODE, v)) {
                    continue;
                }
                let eff_w = self.edge_weight(v, w, attempt_number, avoid_corridor_cells, prng);
                if eff_w < dist[v] {
                    dist[v] = eff_w;
                    prev[v] = Some(MIDAIR_ROOT_NODE);
                    pq.push(std::cmp::Reverse((eff_w.saturating_add(h_of(v)), eff_w, v)));
                }
            }
        }

        while let Some(std::cmp::Reverse((_, du, u))) = pq.pop() {
            if du > dist[u] {
                continue;
            }
            if u == self.goal_id {
                break;
            }
            for &(v, w) in &self.adj[u] {
                if banned_edges.contains(&(u, v)) {
                    continue;
                }
                let eff_w = self.edge_weight(v, w, attempt_number, avoid_corridor_cells, prng);
                let nd = du.saturating_add(eff_w);
                if nd < dist[v] {
                    dist[v] = nd;
                    prev[v] = Some(u);
                    pq.push(std::cmp::Reverse((nd.saturating_add(h_of(v)), nd, v)));
                }
            }
        }

        prev[self.goal_id]?;
        let mut chain = Vec::new();
        let mut cur = self.goal_id;
        while let Some(p) = prev[cur] {
            chain.push((p, cur));
            if p == MIDAIR_ROOT_NODE {
                break;
            }
            cur = p;
        }
        chain.reverse();
        Some(chain)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bridge_leg_real_engine(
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
            snap: Option<Rc<FastSearchSnapshot>>,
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
            prio: i64,
            expanded: bool,
        }

        fn reconstruct_bridge_snap(
            nodes: &[RealBridgeNode],
            target_idx: usize,
            game: &mut Game,
            vks: &ShortcutVks,
            mouse_pos: (i32, i32),
            frames_sim: &mut u64,
        ) -> Option<Rc<FastSearchSnapshot>> {
            let mut steps: Vec<(u16, u16)> = Vec::new();
            let mut cur = target_idx;
            loop {
                if let Some(s) = nodes[cur].snap.as_ref() {
                    s.restore(game);
                    break;
                }
                let pi = nodes[cur].parent;
                if pi == u32::MAX {
                    return None;
                }
                steps.push((nodes[pi as usize].held, nodes[cur].mask));
                cur = pi as usize;
            }
            for &(p_held, mask) in steps.iter().rev() {
                let (fr, _) = build_frame_from_mask(p_held, mask, vks, mouse_pos);
                *frames_sim += 1;
                if !step_sim_frame(game, &fr) {
                    return None;
                }
            }
            Some(Rc::new(FastSearchSnapshot::capture(game)))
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

        let max_live_snaps = (MAX_BRIDGE_SNAP_BYTES / cur_snap.approx_bytes().max(1)).clamp(24, 256);
        let mut nodes: Vec<RealBridgeNode> = Vec::with_capacity(1280);
        let mut snap_holders: Vec<usize> = Vec::with_capacity(max_live_snaps);
        let mut heap: BinaryHeap<LocalQueueItem> = BinaryHeap::new();
        let mut vis: HashSet<u64> = HashSet::with_capacity(4096);

        let k0 = Self::pack_key(si0.x, si0.y, si0.vspeed, dj0, jh0, gr0, op0, self.compute_init_used_ref(game));
        vis.insert(k0);
        nodes.push(RealBridgeNode {
            snap: Some(Rc::clone(cur_snap)),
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
            prio: i64::MAX,
            expanded: false,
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
            nodes[ni].expanded = true;
            let cached_snap = if ni == 0 { nodes[0].snap.clone() } else { nodes[ni].snap.take() };
            let snap = match cached_snap {
                Some(s) => s,
                None => match reconstruct_bridge_snap(&nodes, ni, game, vks, mouse_pos, &mut frames_sim) {
                    Some(s) => s,
                    None => continue,
                },
            };
            let (d, held, x, y, v_cur, dj, gr, op, pdir) = {
                let n = &nodes[ni];
                (n.d, n.held, n.x, n.y, n.v, n.dj, n.gr, n.on_plat, n.prev_dir)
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

                let k = Self::pack_key(si.x, si.y, si.vspeed, ndj, njh, ngr, nop, self.compute_init_used_ref(game));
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
                let prio = (sc * 100.0) as i64;
                if snap_holders.len() >= max_live_snaps {
                    snap_holders.retain(|&idx| !nodes[idx].expanded && nodes[idx].snap.is_some());
                    if snap_holders.len() >= max_live_snaps {
                        let keep_target = (max_live_snaps * 3 / 4).max(1);
                        let drop_cnt = snap_holders.len().saturating_sub(keep_target);
                        if drop_cnt > 0 {
                            snap_holders.select_nth_unstable_by_key(drop_cnt, |&idx| nodes[idx].prio);
                            for &d_idx in &snap_holders[..drop_cnt] {
                                nodes[d_idx].snap = None;
                            }
                            snap_holders.drain(..drop_cnt);
                        }
                    }
                }
                let cidx = nodes.len();
                nodes.push(RealBridgeNode {
                    snap: Some(Rc::new(FastSearchSnapshot::capture(game))),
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
                    prio,
                    expanded: false,
                });
                snap_holders.push(cidx);
                heap.push(LocalQueueItem {
                    priority: prio,
                    node_idx: cidx,
                });
            }
        }
        *rollouts_run += 1;
        *simulated_frames += frames_sim;
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_replay_smoothed_leg(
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
    pub(super) fn smooth_leg_real_engine(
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn smooth_leg_surrogate(
        &self,
        cur_x: f64,
        cur_y: f64,
        cur_v: f64,
        cur_dj: bool,
        cur_jh: bool,
        v: usize,
        leg_seq: &[u16],
        avoid: Option<&HashSet<(i32, i32)>>,
        init_used_ref: u64,
    ) -> Vec<u16> {
        if leg_seq.len() < 3 {
            return leg_seq.to_vec();
        }
        let mut sx = cur_x;
        let mut sy = cur_y;
        let mut sv = cur_v;
        let mut sdj = cur_dj;
        let mut sjh = cur_jh;
        let mut sref = init_used_ref;
        let mut landed_orig = false;
        for (fi, &m) in leg_seq.iter().enumerate() {
            let Some((nx, ny, nv, ndj, njh, ngr, _, nref)) = self.sim_step(sx, sy, sv, sdj, sjh, m, avoid, sref) else {
                return leg_seq.to_vec();
            };
            sx = nx;
            sy = ny;
            sv = nv;
            sdj = ndj;
            sjh = njh;
            sref = nref;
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
            let mut uref = init_used_ref;
            for (fi, &m) in cand.iter().enumerate() {
                let (nx, ny, nv, ndj, njh, ngr, _, nref) = self.sim_step(x, y, vel, dj, jh, m, avoid, uref)?;
                x = nx;
                y = ny;
                vel = nv;
                dj = ndj;
                jh = njh;
                uref = nref;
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

    pub(super) fn insert_edge(adj: &mut [Vec<(usize, usize)>], u: usize, v: usize, w: usize) {
        if let Some(pos) = adj[u].iter().position(|&(to, _)| to == v) {
            if w < adj[u][pos].1 {
                adj[u][pos].1 = w;
            }
        } else {
            adj[u].push((v, w));
        }
    }

    pub(super) fn make_stitching_phase(&self, pass: u8) -> SurrogatePhase {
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

    #[inline]
    pub(super) fn macro_h_frames(&self, pi: usize) -> f32 {
        f32::from(self.min_dist1_goal[pi].min(30_000)) / (self.phys.max_speed.max(1.0) as f32)
    }

    pub(super) fn compute_g_plat(&self) -> Vec<u32> {
        let n_plats = self.exact_plats.len();
        let mut g_plat = vec![u32::MAX; n_plats];
        let mut pq: BinaryHeap<std::cmp::Reverse<(u32, usize)>> = BinaryHeap::new();
        if self.root_grounded {
            if self.start_plat < n_plats {
                g_plat[self.start_plat] = 0;
                pq.push(std::cmp::Reverse((0, self.start_plat)));
            }
        } else {
            for &(v, w) in &self.midair_root_edges {
                if v < n_plats && !self.banned_edges.contains(&(MIDAIR_ROOT_NODE, v)) && (w as u32) < g_plat[v] {
                    g_plat[v] = w as u32;
                    pq.push(std::cmp::Reverse((w as u32, v)));
                }
            }
        }
        while let Some(std::cmp::Reverse((du, u))) = pq.pop() {
            if du > g_plat[u] {
                continue;
            }
            for &(v, w) in &self.adj[u] {
                if v < n_plats && !self.banned_edges.contains(&(u, v)) {
                    let nd = du.saturating_add(w as u32);
                    if nd < g_plat[v] {
                        g_plat[v] = nd;
                        pq.push(std::cmp::Reverse((nd, v)));
                    }
                }
            }
        }
        g_plat
    }

    pub(super) fn make_build_graph_phase(&self, pass: u8) -> SurrogatePhase {
        let n_plats = self.exact_plats.len();
        let g_plat = self.compute_g_plat();
        let mut frontier = BinaryHeap::new();
        let mut plat_next_f_x10 = vec![i32::MAX; n_plats];
        for pi in 0..n_plats {
            if g_plat[pi] < u32::MAX {
                let f_x10 = ((g_plat[pi] as f32 + 1.55 * self.macro_h_frames(pi)) * 10.0) as i32;
                plat_next_f_x10[pi] = f_x10;
                frontier.push(PlatQueueItem {
                    neg_f_x10: -f_x10,
                    pi,
                });
            }
        }
        SurrogatePhase::BuildGraph {
            pass,
            frontier,
            g_plat,
            plat_next_f_x10,
            plat_cands: vec![None; n_plats],
            plat_cand_idx: vec![0; n_plats],
            goal_tried_pass: vec![false; n_plats],
            found_any_goal_edge: false,
        }
    }

    pub(super) fn make_pass1_phase(&self) -> SurrogatePhase {
        self.make_build_graph_phase(1)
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
        best_landmark_dots: &mut Vec<(i32, f32, f32)>,
        live_trail: &mut Vec<ShortcutTrajPoint>,
        rollouts_run: &mut usize,
        simulated_frames: &mut u64,
        prng: &mut SplitMix64,
        slice_start: Instant,
        budget_us: u64,
        prefix_traj: &[ShortcutTrajPoint],
        stitched_partial: &mut Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)>,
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
                // Lazy Macro-A*: pop next non-stale (platform, expected_f) from frontier
                let (pass, popped_opt) = match &mut self.phase {
                    SurrogatePhase::BuildGraph { pass, frontier, plat_next_f_x10, .. } => {
                        let mut found = None;
                        while let Some(item) = frontier.pop() {
                            let expected = plat_next_f_x10[item.pi];
                            if expected != i32::MAX && -item.neg_f_x10 == expected {
                                found = Some(item.pi);
                                break;
                            }
                        }
                        (*pass, found)
                    },
                    _ => unreachable!(),
                };

                let Some(pi) = popped_opt else {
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
                    let goal_depth = if !self.static_refreshers.is_empty() {
                        250
                    } else if self.min_dist1_goal[pi] >= 500 {
                        220
                    } else {
                        160
                    };
                    let (mut win, mut exp) = self.fast_astar_1px(
                        &init,
                        self.goal_id,
                        &self.dist1_goal,
                        1.5,
                        3.0,
                        if pass == 0 { 60_000 } else { 350_000 },
                        goal_depth,
                        None,
                        0,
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
                            0,
                        );
                        win = w2;
                        exp += e2;
                    }
                    *rollouts_run += 1;
                    *simulated_frames += exp as u64;
                    if let Some((_, seq, _, _)) = win {
                        Self::insert_edge(&mut self.adj, pi, self.goal_id, seq.len());
                        *best_frontier_heur = 0.0;
                        if let SurrogatePhase::BuildGraph { found_any_goal_edge, plat_next_f_x10, .. } = &mut self.phase {
                            *found_any_goal_edge = true;
                            plat_next_f_x10[pi] = i32::MAX;
                        }
                        if self
                            .shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                            .is_some()
                        {
                            self.phase = self.make_stitching_phase(pass);
                        }
                        continue;
                    }
                }

                // 2. Lazily build A*-sorted outgoing candidate list for `pi` using ONE opt_field(pi) BFS
                let need_cands = match &self.phase {
                    SurrogatePhase::BuildGraph { plat_cands, .. } => plat_cands[pi].is_none(),
                    _ => false,
                };
                let g_pi = match &self.phase {
                    SurrogatePhase::BuildGraph { g_plat, .. } => g_plat[pi],
                    _ => 0,
                };
                if need_cands {
                    let _ = self.ensure_opt_field(pi);
                    let p = self.exact_plats[pi];
                    let n_plats = self.exact_plats.len();
                    let v_h = self.phys.max_speed.max(1.0) as f32;
                    let start_can_reach_goal = self.min_dist1_goal[self.start_plat] < u16::MAX;
                    let mut raw_cands: Vec<(f32, f32, usize)> = Vec::new();
                    for pj in 0..n_plats {
                        if pj == pi
                            || self.banned_edges.contains(&(pi, pj))
                            || self.adj[pi].iter().any(|&(to, _)| to == pj)
                            || (start_can_reach_goal && self.min_dist1_goal[pj] == u16::MAX)
                        {
                            continue;
                        }
                        let q = self.exact_plats[pj];
                        let has_aid = self.has_platform_between(p, q) || self.has_refresher_between(p, q);
                        let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                        let has_climb_skip = !has_aid
                            && p.y - q.y > 130
                            && p.y - q.y <= 340
                            && dx_gap <= 280
                            && self.has_stepping_block_between(p, q);
                        let long_drop = q.y > p.y + 120;
                        let max_dx = if has_aid { 640 } else if has_climb_skip { 300 } else { 260 };
                        let max_up = if has_aid { 480 } else if has_climb_skip { 340 } else { 165 };
                        let max_opt = if has_aid || long_drop {
                            1200.0
                        } else if has_climb_skip {
                            950.0
                        } else {
                            700.0
                        };
                        if dx_gap > max_dx || p.y - q.y > max_up {
                            continue;
                        }
                        let mut min_opt = 9999.0f32;
                        if let Some(field) = self.opt_fields[pi].as_ref() {
                            for x in q.safe_x0..=q.safe_x1 {
                                min_opt = min_opt.min(self.sample_opt4(field, f64::from(x), f64::from(q.sy_i)));
                            }
                        }
                        if min_opt < max_opt {
                            let est_edge_f = min_opt / v_h;
                            let f_edge_est = (g_pi as f32) + est_edge_f + 1.55 * self.macro_h_frames(pj);
                            raw_cands.push((f_edge_est, min_opt, pj));
                        }
                    }
                    raw_cands.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
                    if let SurrogatePhase::BuildGraph { plat_cands, plat_cand_idx, .. } = &mut self.phase {
                        plat_cands[pi] = Some(raw_cands);
                        plat_cand_idx[pi] = 0;
                    }
                }

                // 3. Pop A*-windowed parallel batch from `plat_cands[pi]`
                let worker_count = surrogate_worker_count();
                let v_max_f32 = self.phys.max_speed.max(self.phys.max_vspeed).max(1.0) as f32;
                let batch: Vec<(f32, usize)> = match &mut self.phase {
                    SurrogatePhase::BuildGraph { plat_cands, plat_cand_idx, g_plat, .. } => {
                        let mut picked = Vec::with_capacity(worker_count);
                        if let Some(cands) = plat_cands[pi].as_ref() {
                            let mut idx = plat_cand_idx[pi];
                            let mut first_f: Option<f32> = None;
                            while idx < cands.len() && picked.len() < worker_count {
                                let (f_est, min_opt, pj) = cands[idx];
                                if self.adj[pi].iter().any(|&(to, _)| to == pj) {
                                    idx += 1;
                                    continue;
                                }
                                let min_edge_lb = (min_opt / v_max_f32).floor() as u32;
                                if pass == 0 && g_plat[pj] <= g_pi.saturating_add(min_edge_lb) {
                                    idx += 1;
                                    continue;
                                }
                                if let Some(ff) = first_f {
                                    if f_est > ff + 55.0 {
                                        break;
                                    }
                                } else {
                                    first_f = Some(f_est);
                                }
                                picked.push((min_opt, pj));
                                idx += 1;
                            }
                            plat_cand_idx[pi] = idx;
                        }
                        picked
                    },
                    _ => Vec::new(),
                };

                // Re-enqueue `pi` if it still has remaining candidate edges
                if let SurrogatePhase::BuildGraph { plat_cands, plat_cand_idx, plat_next_f_x10, frontier, .. } = &mut self.phase {
                    let rem_opt = plat_cands[pi]
                        .as_ref()
                        .and_then(|c| c.get(plat_cand_idx[pi]).copied());
                    if let Some((next_f, _, _)) = rem_opt {
                        let next_f_x10 = (next_f * 10.0) as i32;
                        plat_next_f_x10[pi] = next_f_x10;
                        frontier.push(PlatQueueItem {
                            neg_f_x10: -next_f_x10,
                            pi,
                        });
                    } else {
                        plat_next_f_x10[pi] = i32::MAX;
                    }
                }

                if batch.is_empty() {
                    continue;
                }

                for &(_, pj) in &batch {
                    let _ = self.ensure_opt_field(pj);
                }

                let p = self.exact_plats[pi];
                let sy = f64::from(p.y) - self.stand_y_off;
                let starts = self.starts_for_ep(pi, if pass == 0 { 7 } else { 15 });
                let init: Vec<(f64, f64, f64, bool, bool, bool)> =
                    starts.iter().map(|&sx| (sx, sy, 0.0, true, false, true)).collect();
                let w_edge = if pass == 0 { 1.65 } else { 1.30 };
                let batch_results: Vec<(usize, Option<(usize, Vec<u16>, f64, f64)>, usize)> = {
                    let map_ref = self.map_ref();
                    let jobs: Vec<_> = batch
                        .iter()
                        .map(|&(min_opt, pj)| {
                            let q = self.exact_plats[pj];
                            let has_aid = self.has_platform_between(p, q) || self.has_refresher_between(p, q);
                            let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                            let has_climb_skip = !has_aid
                                && p.y - q.y > 130
                                && p.y - q.y <= 340
                                && dx_gap <= 280
                                && self.has_stepping_block_between(p, q);
                            let max_exp = if pass == 0 {
                                if has_aid { 60_000 } else if has_climb_skip { 35_000 } else { 25_000 }
                            } else if has_aid {
                                150_000
                            } else if has_climb_skip {
                                80_000
                            } else {
                                60_000
                            };
                            let max_d = if !self.static_refreshers.is_empty() {
                                250
                            } else if has_aid || q.y > p.y + 160 {
                                200
                            } else if has_climb_skip {
                                180
                            } else {
                                130
                            };
                            let opt_slice = self.opt_fields[pj].as_deref();
                            (min_opt, pj, q, has_aid || has_climb_skip, max_exp, max_d, opt_slice)
                        })
                        .collect();

                    let run_one = |(min_opt, pj, q, has_aid, max_exp, max_d, opt_slice): &(
                        f32,
                        usize,
                        ExactPlat,
                        bool,
                        usize,
                        u8,
                        Option<&[f32]>,
                    )| {
                        let (mut win, mut exp) = Self::run_weighted_astar_opt4(
                            &map_ref,
                            &init,
                            *pj,
                            *opt_slice,
                            *max_exp,
                            *max_d,
                            false,
                            None,
                            0,
                            w_edge,
                        );
                        if win.is_none() && pass >= 1 {
                            let dx_gap = (q.safe_x0 - p.safe_x1).max(p.safe_x0 - q.safe_x1).max(0);
                            let max_dx2 = if *has_aid { 560 } else { 220 };
                            let max_up2 = if *has_aid { 420 } else { 155 };
                            let max_opt2 = if *has_aid || q.y > p.y + 120 { 1100.0 } else { 650.0 };
                            if dx_gap <= max_dx2 && p.y - q.y <= max_up2 && *min_opt < max_opt2 {
                                let (w2, e2) = Self::run_weighted_astar_opt4(
                                    &map_ref,
                                    &init,
                                    *pj,
                                    None,
                                    if *has_aid { 100_000 } else { 40_000 },
                                    *max_d,
                                    true,
                                    None,
                                    0,
                                    1.35,
                                );
                                win = w2;
                                exp += e2;
                            }
                        }
                        (*pj, win, exp)
                    };

                    if jobs.len() == 1 {
                        vec![run_one(&jobs[0])]
                    } else {
                        std::thread::scope(|scope| {
                            let handles: Vec<_> = jobs
                                .iter()
                                .map(|job| scope.spawn(move || run_one(job)))
                                .collect();
                            handles.into_iter().map(|h| h.join().unwrap()).collect()
                        })
                    }
                };

                let mut any_edge_added = false;
                let mut improved_best_plat = false;
                let mut relax_q: VecDeque<usize> = VecDeque::new();
                for (pj, win, exp) in batch_results {
                    *rollouts_run += 1;
                    *simulated_frames += exp as u64;
                    if let Some((_, seq, _, _)) = win {
                        any_edge_added = true;
                        let q = self.exact_plats[pj];
                        let edge_w = seq.len();
                        Self::insert_edge(&mut self.adj, pi, pj, edge_w);
                        let new_g = g_pi.saturating_add(edge_w as u32);
                        if let SurrogatePhase::BuildGraph { g_plat, .. } = &mut self.phase {
                            if new_g < g_plat[pj] {
                                g_plat[pj] = new_g;
                                relax_q.push_back(pj);
                            }
                        }
                        let d1_q = f32::from(self.min_dist1_goal[pj]);
                        if d1_q < *best_frontier_heur {
                            *best_frontier_heur = d1_q;
                            self.best_reached_plat = pj;
                            improved_best_plat = true;
                        } else if self.best_reached_plat == self.start_plat && pj != self.start_plat {
                            self.best_reached_plat = pj;
                            improved_best_plat = true;
                        }
                        let lm = (
                            anchor_room,
                            ((q.safe_x0 + q.safe_x1) as f32) * 0.5,
                            q.sy_i as f32,
                        );
                        if !best_landmark_dots
                            .iter()
                            .any(|&(r, x, y)| r == lm.0 && (x - lm.1).abs() < 4.0 && (y - lm.2).abs() < 4.0)
                        {
                            best_landmark_dots.push(lm);
                        }
                    }
                }
                if !relax_q.is_empty() {
                    let v_h = self.phys.max_speed.max(1.0) as f32;
                    let n_plats = self.exact_plats.len();
                    let h_vals: Vec<f32> = (0..n_plats).map(|i| self.macro_h_frames(i)).collect();
                    if let SurrogatePhase::BuildGraph {
                        g_plat,
                        plat_next_f_x10,
                        plat_cands,
                        plat_cand_idx,
                        frontier,
                        ..
                    } = &mut self.phase
                    {
                        let mut updated = Vec::new();
                        while let Some(u) = relax_q.pop_front() {
                            updated.push(u);
                            let du = g_plat[u];
                            for &(v, w) in &self.adj[u] {
                                if v < n_plats && !self.banned_edges.contains(&(u, v)) {
                                    let nd = du.saturating_add(w as u32);
                                    if nd < g_plat[v] {
                                        g_plat[v] = nd;
                                        relax_q.push_back(v);
                                    }
                                }
                            }
                        }
                        updated.sort_unstable();
                        updated.dedup();
                        for u in updated {
                            let new_gu = g_plat[u];
                            let next_f_opt = if let Some(cands) = plat_cands[u].as_mut() {
                                let cidx = plat_cand_idx[u];
                                if cidx < cands.len() {
                                    for item in &mut cands[cidx..] {
                                        let pj = item.2;
                                        item.0 = (new_gu as f32) + (item.1 / v_h) + 1.55 * h_vals[pj];
                                    }
                                    Some(cands[cidx].0)
                                } else {
                                    None
                                }
                            } else {
                                Some((new_gu as f32) + 1.55 * h_vals[u])
                            };
                            if let Some(nf) = next_f_opt {
                                let nf_x10 = (nf * 10.0) as i32;
                                if nf_x10 != plat_next_f_x10[u] {
                                    plat_next_f_x10[u] = nf_x10;
                                    frontier.push(PlatQueueItem {
                                        neg_f_x10: -nf_x10,
                                        pi: u,
                                    });
                                }
                            }
                        }
                    }
                }
                if improved_best_plat {
                    let mut combined = prefix_traj.to_vec();
                    combined.extend(self.build_best_platform_trail(self.best_reached_plat, anchor_room));
                    if !combined.is_empty() {
                        *live_trail = combined;
                    }
                }
                if any_edge_added
                    && self
                        .shortest_chain(&self.banned_edges, attempt_number, avoid_corridor_cells, prng)
                        .is_some()
                {
                    self.phase = self.make_stitching_phase(pass);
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
                        *live_trail = prefix_traj.to_vec();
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
                    notation_vertical: String::new(),
                    notation_horizontal: String::new(),
                });
                return SurrogateTickResult::Solved;
            }

            // Stitch ONE leg (u -> v) using real-engine walkable initial states + up to 5 avoidance retries
            let is_midair_leg = u == MIDAIR_ROOT_NODE;
            let mut init_states: Vec<(f64, f64, f64, bool, bool, bool)> = Vec::new();
            let mut walk_seqs: Vec<Vec<u16>> = Vec::new();
            init_states.push((cur_x, cur_y, cur_v, cur_dj, cur_jh, !is_midair_leg));
            walk_seqs.push(Vec::new());

            // 1 idle settle + walkable initial states across platform `u` (skipped for virtual mid-air root)
            cur_snap.restore(game);
            let init_used_ref = self.compute_init_used_ref(game);
            if !is_midair_leg {
                let pu = self.exact_plats[u];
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
                // Real-engine walk left / right states across platform `u` (plus wall-bounce reverse walk for tight X-aligns)
                let mut seen_walk_ix: HashSet<i32> = HashSet::new();
                seen_walk_ix.insert(gm8_round(cur_x));
                for dir_m in [MASK_RIGHT, MASK_LEFT] {
                    cur_snap.restore(game);
                    let mut hw = cur_held;
                    let mut wseq = Vec::new();
                    let mut prev_ix = gm8_round(cur_x);
                    let mut hit_wall = false;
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
                        if !self.is_grounded_at(ix, iy, si.vspeed) || iy != pu.sy_i || ix < pu.safe_x0 || ix > pu.safe_x1 {
                            break;
                        }
                        if ix == prev_ix {
                            hit_wall = true;
                            break;
                        }
                        prev_ix = ix;
                        wseq.push(dir_m);
                        if seen_walk_ix.insert(ix) {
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
                    if hit_wall && !wseq.is_empty() {
                        let rev_m = if dir_m == MASK_RIGHT { MASK_LEFT } else { MASK_RIGHT };
                        let mut rev_prev_ix = prev_ix;
                        for _ in 0..24 {
                            let (fr, nh) = build_frame_from_mask(hw, rev_m, vks, initial_mouse_pos);
                            hw = nh;
                            if !step_sim_frame(game, &fr) || game.room.id != anchor_room || has_death_obj_only(game, &analysis.death_obj_flags) {
                                break;
                            }
                            let Some(si) = fast_step_check(game, classifier, record_settings.player_mask_override, analysis) else {
                                break;
                            };
                            let ix = gm8_round(si.x);
                            let iy = gm8_round(si.y);
                            if !self.is_grounded_at(ix, iy, si.vspeed) || iy != pu.sy_i || ix < pu.safe_x0 || ix > pu.safe_x1 || ix == rev_prev_ix {
                                break;
                            }
                            rev_prev_ix = ix;
                            wseq.push(rev_m);
                            if seen_walk_ix.insert(ix) {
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
                    }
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
                let has_aid = v < self.exact_plats.len()
                    && if is_midair_leg {
                        !self.static_platforms.is_empty()
                            || !self.static_refreshers.is_empty()
                            || self.exact_plats[v].y > gm8_round(cur_y) + 160
                    } else {
                        let pu = self.exact_plats[u];
                        self.has_platform_between(pu, self.exact_plats[v])
                            || self.has_refresher_between(pu, self.exact_plats[v])
                            || self.has_stepping_block_between(pu, self.exact_plats[v])
                            || self.exact_plats[v].y > pu.y + 160
                    };
                let (win, exp) = if v == self.goal_id {
                    let goal_d = if !self.static_refreshers.is_empty() { 250 } else { 220 };
                    let (mut w, mut e) =
                        self.fast_astar_1px(&init_states, v, &self.dist1_goal, 1.5, 3.0, 350_000, goal_d, av_opt, init_used_ref);
                    if w.is_none() {
                        let (w2, e2) = self.fast_astar_1px(
                            &init_states,
                            v,
                            &self.dist1_goal,
                            1.0,
                            3.0,
                            500_000,
                            goal_d,
                            av_opt,
                            init_used_ref,
                        );
                        w = w2;
                        e += e2;
                    }
                    (w, e)
                } else if retry == 0 {
                    let _ = self.ensure_opt_field(v);
                    let max_d = if !self.static_refreshers.is_empty() {
                        250
                    } else if has_aid {
                        200
                    } else {
                        140
                    };
                    let (mut w, mut e) = self.fast_weighted_astar_opt4(
                        &init_states,
                        v,
                        self.opt_fields[v].as_deref(),
                        150_000,
                        max_d,
                        false,
                        av_opt,
                        init_used_ref,
                        1.30,
                    );
                    if w.is_none() {
                        let (w2, e2) = self.fast_weighted_astar_opt4(
                            &init_states,
                            v,
                            None,
                            120_000,
                            max_d,
                            true,
                            av_opt,
                            init_used_ref,
                            1.35,
                        );
                        w = w2;
                        e += e2;
                    }
                    (w, e)
                } else {
                    let _ = self.ensure_dist1_plat(v);
                    let dist1_v = self.dist1_plat_cache.get(&v).unwrap();
                    let astar_d = if !self.static_refreshers.is_empty() {
                        250
                    } else if has_aid {
                        200
                    } else {
                        150
                    };
                    let (mut w, mut e) =
                        self.fast_astar_1px(&init_states, v, dist1_v, 1.5, 3.0, 250_000, astar_d, av_opt, init_used_ref);
                    if w.is_none() {
                        let (w2, e2) =
                            self.fast_astar_1px(&init_states, v, dist1_v, 1.0, 3.0, 350_000, astar_d, av_opt, init_used_ref);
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
                leg_seq = self.smooth_leg_surrogate(cur_x, cur_y, cur_v, cur_dj, cur_jh, v, &leg_seq, av_opt, init_used_ref);

                // Compute surrogate trace for fallback pinpoint + diff diagnostics if real engine diverges
                let mut surr_pts = Vec::with_capacity(leg_seq.len());
                let mut surr_fpts = Vec::with_capacity(leg_seq.len());
                {
                    let mut sx = cur_x;
                    let mut sy = cur_y;
                    let mut sv = cur_v;
                    let mut sdj = cur_dj;
                    let mut sjh = cur_jh;
                    let mut sref = init_used_ref;
                    for &m in &leg_seq {
                        if let Some((nx, ny, nv, ndj, njh, _, _, nref)) = self.sim_step(sx, sy, sv, sdj, sjh, m, None, sref) {
                            sx = nx;
                            sy = ny;
                            sv = nv;
                            sdj = ndj;
                            sjh = njh;
                            sref = nref;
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
                        if !is_midair_leg {
                            Self::insert_edge(&mut self.adj, u, v, leg_len);
                        }
                        let d1_v = f32::from(self.min_dist1_goal[v]);
                        if d1_v < *best_frontier_heur {
                            *best_frontier_heur = d1_v;
                        }
                        if stitched_partial.as_ref().map_or(true, |p| d1_v <= p.2) {
                            *stitched_partial = Some((full_seq.clone(), live_trail.clone(), d1_v));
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stitch_best_effort_to_platform(
        &mut self,
        game: &mut Game,
        classifier: &mut ObjectClassifier,
        record_settings: &RecordSettings,
        analysis: &RoomAnalysis,
        vks: &ShortcutVks,
        initial_mouse_pos: (i32, i32),
        anchor_room: i32,
        target_pi: usize,
        max_budget_ms: u128,
    ) -> Option<(Vec<u16>, Vec<ShortcutTrajPoint>, f32)> {
        let n_plats = self.exact_plats.len();
        if target_pi >= n_plats || (self.root_grounded && target_pi == self.start_plat) {
            return None;
        }
        let mut prev: Vec<Option<usize>> = vec![None; n_plats];
        let mut seen = vec![false; n_plats];
        let mut q = VecDeque::new();
        if self.root_grounded {
            seen[self.start_plat] = true;
            q.push_back(self.start_plat);
        } else {
            for &(v, _) in &self.midair_root_edges {
                if v < n_plats && !self.banned_edges.contains(&(MIDAIR_ROOT_NODE, v)) && !seen[v] {
                    seen[v] = true;
                    prev[v] = Some(MIDAIR_ROOT_NODE);
                    q.push_back(v);
                }
            }
        }
        while let Some(u) = q.pop_front() {
            if u == target_pi {
                break;
            }
            for &(v, _) in &self.adj[u] {
                if v < n_plats && !self.banned_edges.contains(&(u, v)) && !seen[v] {
                    seen[v] = true;
                    prev[v] = Some(u);
                    q.push_back(v);
                }
            }
        }
        if !seen[target_pi] {
            return None;
        }
        let mut chain = Vec::new();
        let mut cur = target_pi;
        while !(self.root_grounded && cur == self.start_plat) {
            let p = prev[cur]?;
            chain.push((p, cur));
            if p == MIDAIR_ROOT_NODE {
                break;
            }
            cur = p;
        }
        chain.reverse();

        let t0 = Instant::now();
        let mut cur_snap = Rc::clone(&self.root_snap);
        let mut cur_x = self.root_x;
        let mut cur_y = self.root_y;
        let mut cur_v = self.root_v;
        let mut cur_dj = self.root_dj;
        let mut cur_jh = self.root_jh;
        let mut cur_held = self.root_held;
        let mut out_steps = Vec::new();
        let mut out_trail = vec![ShortcutTrajPoint {
            room_id: anchor_room,
            x: cur_x as f32,
            y: cur_y as f32,
            is_jump: false,
            is_shoot: false,
            is_mechanic: false,
        }];
        let mut last_heur = f32::from(self.min_dist1_goal[self.start_plat]);

        for (u, v) in chain {
            if t0.elapsed().as_millis() >= max_budget_ms {
                break;
            }
            let _ = self.ensure_opt_field(v);
            let q = self.exact_plats[v];
            let init = [(cur_x, cur_y, cur_v, cur_dj, cur_jh, u != MIDAIR_ROOT_NODE)];
            let (win, _) = self.fast_gbfs_init(
                &init,
                v,
                self.opt_fields[v].as_deref(),
                60_000,
                160,
                false,
                None,
                self.compute_init_used_ref_from_snap(&cur_snap, game),
            );
            let verified = win
                .and_then(|(_, seq, _, _)| {
                    self.try_replay_smoothed_leg(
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
                        &seq,
                        f64::from(q.safe_x0 + q.safe_x1) * 0.5,
                    )
                })
                .or_else(|| {
                    let rem = max_budget_ms.saturating_sub(t0.elapsed().as_millis()).min(300);
                    if rem < 20 {
                        return None;
                    }
                    let mut dummy_r = 0usize;
                    let mut dummy_f = 0u64;
                    self.bridge_leg_real_engine(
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
                        rem,
                        &mut dummy_r,
                        &mut dummy_f,
                    )
                });
            let Some((leg_seq, nx, ny, nv, ndj, njh, nh, snap_end, leg_pts)) = verified else {
                break;
            };
            out_steps.extend_from_slice(&leg_seq);
            out_trail.extend(leg_pts);
            cur_snap = Rc::new(snap_end);
            cur_x = nx;
            cur_y = ny;
            cur_v = nv;
            cur_dj = ndj;
            cur_jh = njh;
            cur_held = nh;
            last_heur = f32::from(self.min_dist1_goal[v]);
        }

        if out_steps.is_empty() {
            None
        } else {
            Some((out_steps, out_trail, last_heur))
        }
    }

    pub(super) fn compute_init_used_ref_from_snap(&self, snap: &FastSearchSnapshot, game: &mut Game) -> u64 {
        snap.restore(game);
        self.compute_init_used_ref(game)
    }
}


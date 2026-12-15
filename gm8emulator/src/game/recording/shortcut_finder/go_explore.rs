use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct SplitMix64(u64);

impl SplitMix64 {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    pub(super) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn gen_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }
}

pub(super) struct ArchiveNode {
    pub(super) parent: Option<usize>,
    pub(super) action_frames: Vec<u16>,
    pub(super) end_x: f64,
    pub(super) end_y: f64,
    pub(super) end_room: i32,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct ArchiveCellKey {
    pub(super) cx: i32,
    pub(super) cy: i32,
    pub(super) grounded: u8,
    pub(super) mech_sig: u64,
    pub(super) time_bucket: u8,
}

pub(super) struct CompleteCandidate {
    pub(super) node_idx: usize,
    pub(super) extra_frames: Vec<u16>,
    pub(super) total_frames: usize,
    pub(super) min_hazard_px: Option<f64>,
    pub(super) goal_label: String,
    pub(super) reach_room: i32,
    pub(super) path_hash: u64,
}

pub(super) struct ArchiveCell {
    pub(super) node_idx: usize,
    pub(super) snap: Rc<FastSearchSnapshot>,
    pub(super) g_frames: usize,
    pub(super) heur_px: f32,
    pub(super) grounded: bool,
    pub(super) held_mask: u16,
    pub(super) end_x: f64,
    pub(super) end_y: f64,
    pub(super) end_vspeed: f64,
    pub(super) end_djump: Option<f64>,
    pub(super) mech_sig: u64,
    pub(super) times_selected: u32,
    pub(super) children_discovered: u32,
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
pub(super) enum BeamStrategy {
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

pub(super) struct LocalGbfsNode {
    pub(super) parent: Option<usize>,
    pub(super) mask: u16,
    pub(super) snap: Option<Rc<FastSearchSnapshot>>,
    pub(super) g_frames: usize,
    pub(super) depth: usize,
    pub(super) held_mask: u16,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) vspeed: f64,
    pub(super) bbox: Option<[i32; 4]>,
    pub(super) djump: Option<f64>,
    pub(super) grounded: bool,
    pub(super) mech_sig: u64,
    pub(super) prev_pos: (f64, f64),
    pub(super) best_prio: i64,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct LocalVisitKey {
    pub(super) bx: i32,
    pub(super) by: i32,
    pub(super) v_bucket: i8,
    pub(super) djump_avail: bool,
    pub(super) held_jump: bool,
    pub(super) grounded: bool,
    pub(super) mech_sig: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct LocalQueueItem {
    pub(super) priority: i64,
    pub(super) node_idx: usize,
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

pub(super) struct ActiveLocalGbfsBurst {
    pub(super) source_key: ArchiveCellKey,
    pub(super) cell_node_idx: usize,
    pub(super) cell_mech_sig: u64,
    pub(super) cell_end_x: f64,
    pub(super) cell_end_y: f64,
    pub(super) target_plat_key: Option<(i32, i32)>,
    pub(super) started_grounded: bool,
    pub(super) is_drop_in: bool,
    pub(super) strategy: BeamStrategy,
    pub(super) target_dist: Option<Rc<Vec<f32>>>,
    pub(super) xy_div: i32,
    pub(super) v_scale: f64,
    pub(super) max_expansions: usize,
    pub(super) expansions_done: usize,
    pub(super) max_depth: usize,
    pub(super) local_nodes: Vec<LocalGbfsNode>,
    pub(super) open: BinaryHeap<LocalQueueItem>,
    pub(super) open_fresh: BinaryHeap<LocalQueueItem>,
    pub(super) open_escape: BinaryHeap<LocalQueueItem>,
    pub(super) expanded: Vec<bool>,
    pub(super) snap_holders: Vec<usize>,
    pub(super) max_live_snaps: usize,
    pub(super) visited: HashMap<LocalVisitKey, (usize, i32)>,
    pub(super) target_reached_countdown: Option<usize>,
    pub(super) best_saved_td: f32,
    pub(super) best_saved_dj_td: f32,
    pub(super) best_td_val: f32,
    pub(super) best_td_node_idx: Option<usize>,
    pub(super) best_td_snap: Option<Rc<FastSearchSnapshot>>,
    pub(super) best_dj_td_val: f32,
    pub(super) best_dj_td_node_idx: Option<usize>,
    pub(super) best_dj_td_snap: Option<Rc<FastSearchSnapshot>>,
    #[cfg(test)]
    pub(super) best_target_dist: f32,
    #[cfg(test)]
    pub(super) best_target_pos: (f64, f64),
    #[cfg(test)]
    pub(super) best_target_vspeed: f64,
    #[cfg(test)]
    pub(super) best_target_djump: bool,
}


pub(super) fn archive_key_for(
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

pub(super) fn build_platform_targets(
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

pub(super) fn score_archive_cell(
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

pub(super) fn reconstruct_local_steps(local_nodes: &[LocalGbfsNode], leaf_idx: usize, last_mask: Option<u16>) -> Vec<u16> {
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

pub(super) fn evict_worst_burst_snaps(burst: &mut ActiveLocalGbfsBurst) {
    burst
        .snap_holders
        .retain(|&idx| idx > 0 && !burst.expanded[idx] && burst.local_nodes[idx].snap.is_some());
    if burst.snap_holders.len() < burst.max_live_snaps {
        return;
    }
    let target = (burst.max_live_snaps * 3 / 4).max(1);
    let drop_cnt = burst.snap_holders.len().saturating_sub(target);
    if drop_cnt == 0 {
        return;
    }
    burst
        .snap_holders
        .select_nth_unstable_by_key(drop_cnt, |&idx| burst.local_nodes[idx].best_prio);
    for &idx in &burst.snap_holders[..drop_cnt] {
        burst.local_nodes[idx].snap = None;
    }
    burst.snap_holders.drain(..drop_cnt);
}

pub(super) fn reconstruct_burst_snap(
    nodes: &[LocalGbfsNode],
    target_idx: usize,
    game: &mut Game,
    vks: &ShortcutVks,
    mouse_pos: (i32, i32),
    simulated_frames: &mut u64,
) -> Option<Rc<FastSearchSnapshot>> {
    let mut steps: Vec<(u16, u16)> = Vec::new();
    let mut cur = target_idx;
    loop {
        if let Some(snap) = nodes[cur].snap.as_ref() {
            snap.restore(game);
            break;
        }
        let parent_idx = nodes[cur].parent?;
        steps.push((nodes[parent_idx].held_mask, nodes[cur].mask));
        cur = parent_idx;
    }
    for &(p_held, mask) in steps.iter().rev() {
        let (frame, _) = build_frame_from_mask(p_held, mask, vks, mouse_pos);
        let ok = step_sim_frame(game, &frame);
        *simulated_frames += 1;
        if !ok {
            return None;
        }
    }
    Some(Rc::new(FastSearchSnapshot::capture(game)))
}

/// Smooth, discontinuity-free climb potential remaining (ballistic jump1 + djump reserve)
/// clamped to `y - goal_ceil_y`, preventing premature jump-release and early double-jumps.
#[inline]
pub(super) fn useful_climb_reserve(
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
pub(super) fn score_local_gbfs_node(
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
pub(super) fn insert_archive_discovery(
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

    if search.archive.len() > search.max_archive_cells {
        prune_archive_cells(&mut search.archive, source_key, search.keep_archive_cells);
        if search.archive.capacity() > search.max_archive_cells * 2 {
            search.archive.shrink_to_fit();
        }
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
        let mut combined = search.prefix_traj.clone();
        combined.extend(build_node_trail(&search.nodes, child_idx));
        search.live_trail = combined;
    }
}

pub(super) fn select_next_gbfs_burst(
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

        if search.forward_field_cache.len() > MAX_FORWARD_FIELD_CACHE {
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
            if !search.local_target_cache.contains_key(&(p.x0, p.y))
                && search.local_target_cache.len() >= MAX_LOCAL_TARGET_CACHE
            {
                search.local_target_cache.clear();
            }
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

    let root_snap_bytes = cell_snap.approx_bytes().max(1);
    let max_live_snaps = (MAX_BURST_SNAP_BYTES / root_snap_bytes).clamp(24, 320);

    let root_node = LocalGbfsNode {
        parent: None,
        mask: 0,
        snap: Some(cell_snap),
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
        best_prio: i64::MAX,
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
        snap_holders: Vec::with_capacity(max_live_snaps),
        max_live_snaps,
        visited,
        target_reached_countdown: None,
        best_saved_td: f32::INFINITY,
        best_saved_dj_td: f32::INFINITY,
        best_td_val: f32::INFINITY,
        best_td_node_idx: None,
        best_td_snap: None,
        best_dj_td_val: f32::INFINITY,
        best_dj_td_node_idx: None,
        best_dj_td_snap: None,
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

pub(super) fn record_complete_candidate(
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

pub(super) fn prune_archive_cells(archive: &mut HashMap<ArchiveCellKey, ArchiveCell>, protected: ArchiveCellKey, keep_max: usize) {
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

pub(super) fn reconstruct_steps(nodes: &[ArchiveNode], leaf_idx: usize, extra: &[u16]) -> Vec<u16> {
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

pub(super) fn build_node_trail(nodes: &[ArchiveNode], leaf_idx: usize) -> Vec<ShortcutTrajPoint> {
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

pub(super) fn hash_steps(steps: &[u16]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    steps.hash(&mut h);
    h.finish()
}

pub(super) fn smooth_steps_with_oracle<T>(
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
pub(super) fn smooth_steps_real_engine(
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
                if matches!(goal_mode, ShortcutGoalMode::CustomPoint(_, _)) {
                    return None;
                }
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

pub(super) fn count_tas_transitions(steps: &[u16]) -> usize {
    let mut score = 0usize;
    let mut prev_dir = 0i8;
    let mut prev_jump = false;
    for &m in steps {
        let d = mask_horiz_dir(m);
        if d != prev_dir {
            score += 1;
            prev_dir = d;
        }
        let j = (m & (MASK_JUMP | MASK_JUMP_TAP | MASK_JUMP_REPRESS | MASK_JUMP_CACTUS)) != 0;
        if j && !prev_jump {
            score += 2;
        }
        prev_jump = j;
    }
    score
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_shave_checkpoints(
    game: &mut Game,
    base_snapshot: &SimSnapshot,
    vks: &ShortcutVks,
    initial_mouse_pos: (i32, i32),
    steps: &[u16],
) -> Vec<(usize, u16, FastSearchSnapshot)> {
    let mut ckpts = Vec::new();
    let _ = base_snapshot.restore(game);
    let mut held = read_held_mask_from_game(game, vks);
    ckpts.push((0, held, FastSearchSnapshot::capture(game)));
    if steps.is_empty() {
        return ckpts;
    }
    let stride = (steps.len() / 24).max(16);
    for (fi, &mask) in steps.iter().enumerate() {
        let (frame, next_held) = build_frame_from_mask(held, mask, vks, initial_mouse_pos);
        held = next_held;
        if !step_sim_frame(game, &frame) {
            break;
        }
        let next_idx = fi + 1;
        if next_idx < steps.len() && next_idx % stride == 0 {
            ckpts.push((next_idx, held, FastSearchSnapshot::capture(game)));
        }
    }
    ckpts
}

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_shave_cand(
    game: &mut Game,
    vks: &ShortcutVks,
    initial_mouse_pos: (i32, i32),
    anchor_room: i32,
    goal_mode: ShortcutGoalMode,
    analysis: &RoomAnalysis,
    classifier: &mut ObjectClassifier,
    record_settings: &RecordSettings,
    edit_idx: usize,
    cand: &[u16],
    best_len: usize,
    cur_ckpts: &[(usize, u16, FastSearchSnapshot)],
    lang: Language,
) -> Option<Vec<u16>> {
    if cand.is_empty() || cand.len() > best_len {
        return None;
    }
    let ck_pos = cur_ckpts.iter().rposition(|(ci, _, _)| *ci <= edit_idx).unwrap_or(0);
    let (start_i, mut held, ref snap) = cur_ckpts[ck_pos];
    snap.restore(game);
    for (rel_i, &mask) in cand[start_i..].iter().enumerate() {
        let abs_i = start_i + rel_i;
        if abs_i + 1 > best_len {
            return None;
        }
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
            if matches!(goal_mode, ShortcutGoalMode::CustomPoint(_, _)) {
                return None;
            }
            return Some(cand[..=abs_i].to_vec());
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
            return Some(cand[..=abs_i].to_vec());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(super) fn shave_frames_real_engine(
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
    budget_ms: u128,
    lang: Language,
) -> Vec<u16> {
    if steps.len() < 3 {
        return steps.to_vec();
    }
    const JUMP_ANY: u16 = MASK_JUMP | MASK_JUMP_TAP | MASK_JUMP_REPRESS | MASK_JUMP_CACTUS;
    let t0 = Instant::now();
    let mut best = steps.to_vec();
    let mut best_trans = count_tas_transitions(&best);
    let mut ckpts = build_shave_checkpoints(game, base_snapshot, vks, initial_mouse_pos, &best);

    let accept_cand = |accepted: Vec<u16>,
                       edit_idx: usize,
                       best: &mut Vec<u16>,
                       best_trans: &mut usize,
                       ckpts: &mut Vec<(usize, u16, FastSearchSnapshot)>,
                       game: &mut Game| {
        let trans = count_tas_transitions(&accepted);
        if accepted.len() < best.len() || (accepted.len() == best.len() && trans < *best_trans) {
            let len_changed = accepted.len() != best.len();
            *best = accepted;
            *best_trans = trans;
            if len_changed {
                ckpts.retain(|(ci, _, _)| *ci <= edit_idx);
                if ckpts.last().map_or(true, |(ci, _, _)| *ci + 64 < best.len()) {
                    *ckpts = build_shave_checkpoints(game, base_snapshot, vks, initial_mouse_pos, best);
                }
            } else {
                ckpts.retain(|(ci, _, _)| *ci <= edit_idx);
            }
            true
        } else {
            false
        }
    };

    // Pass A: Block/frame deletion (k = 4, 2, 1), prioritizing idle and repeated masks first
    for &k in &[4usize, 2, 1] {
        loop {
            if t0.elapsed().as_millis() >= budget_ms || best.len() <= k + 1 {
                break;
            }
            let mut improved = false;
            for pass_idle in [true, false] {
                if t0.elapsed().as_millis() >= budget_ms {
                    break;
                }
                let mut i = 0usize;
                while i + k <= best.len() && t0.elapsed().as_millis() < budget_ms {
                    let is_idle_or_rep = best[i..i + k].iter().all(|&m| m == 0)
                        || (k > 1 && best[i..i + k].windows(2).all(|w| w[0] == w[1]))
                        || (i > 0 && best[i] == best[i - 1]);
                    if is_idle_or_rep != pass_idle {
                        i += 1;
                        continue;
                    }
                    let mut cand = Vec::with_capacity(best.len() - k);
                    cand.extend_from_slice(&best[..i]);
                    cand.extend_from_slice(&best[i + k..]);
                    if let Some(acc) = eval_shave_cand(
                        game,
                        vks,
                        initial_mouse_pos,
                        anchor_room,
                        goal_mode,
                        analysis,
                        classifier,
                        record_settings,
                        i,
                        &cand,
                        best.len(),
                        &ckpts,
                        lang,
                    ) {
                        if accept_cand(acc, i, &mut best, &mut best_trans, &mut ckpts, game) {
                            improved = true;
                            continue;
                        }
                    }
                    i += 1;
                }
            }
            if !improved {
                break;
            }
        }
    }

    // Pass B: Shift jump initiation 1 frame earlier where possible
    let mut i = 1usize;
    while i < best.len() && t0.elapsed().as_millis() < budget_ms {
        let cur_has_jump = (best[i] & JUMP_ANY) != 0;
        let prev_has_jump = (best[i - 1] & JUMP_ANY) != 0;
        if cur_has_jump && !prev_has_jump {
            // Option 1: drop frame i-1 cleanly
            let mut cand1 = Vec::with_capacity(best.len() - 1);
            cand1.extend_from_slice(&best[..i - 1]);
            cand1.extend_from_slice(&best[i..]);
            if let Some(acc) = eval_shave_cand(
                game,
                vks,
                initial_mouse_pos,
                anchor_room,
                goal_mode,
                analysis,
                classifier,
                record_settings,
                i - 1,
                &cand1,
                best.len(),
                &ckpts,
                lang,
            ) {
                if accept_cand(acc, i - 1, &mut best, &mut best_trans, &mut ckpts, game) {
                    continue;
                }
            }
            // Option 2: move jump bits from i onto i-1 and drop i
            let mut cand2 = best.clone();
            cand2[i - 1] |= best[i] & JUMP_ANY;
            cand2.remove(i);
            if let Some(acc) = eval_shave_cand(
                game,
                vks,
                initial_mouse_pos,
                anchor_room,
                goal_mode,
                analysis,
                classifier,
                record_settings,
                i - 1,
                &cand2,
                best.len(),
                &ckpts,
                lang,
            ) {
                if accept_cand(acc, i - 1, &mut best, &mut best_trans, &mut ckpts, game) {
                    continue;
                }
            }
        }
        i += 1;
    }

    // Pass C: Trim trailing jump-hold frames
    let mut i = 1usize;
    while i < best.len() && t0.elapsed().as_millis() < budget_ms {
        if (best[i] & MASK_JUMP) != 0
            && (best[i - 1] & MASK_JUMP) != 0
            && (i + 1 >= best.len() || (best[i + 1] & MASK_JUMP) == 0)
        {
            let mut cand = best.clone();
            cand[i] &= !MASK_JUMP;
            if let Some(acc) = eval_shave_cand(
                game,
                vks,
                initial_mouse_pos,
                anchor_room,
                goal_mode,
                analysis,
                classifier,
                record_settings,
                i,
                &cand,
                best.len(),
                &ckpts,
                lang,
            ) {
                let _ = accept_cand(acc, i, &mut best, &mut best_trans, &mut ckpts, game);
            }
        }
        i += 1;
    }

    let _ = base_snapshot.restore(game);
    best
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_and_trace_solution(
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
    saved_frames: usize,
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
        saved_frames,
        room_speed,
        min_hazard_px,
        mechanics_triggered,
        goal_label: goal_label.to_owned(),
        reach_room,
        attempt_number,
        path_hash,
    })
}


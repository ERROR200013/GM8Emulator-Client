use super::*;

// A player-relative orb permanently materializes new blocks and arms spikes.
// Replaying a fixed trajectory of the orb would alter the wrong tiles, so we
// run a native best-first search over real GM8 snapshots guided by a live
// dynamic distance field cached by the materialized-block / armed-spike state.

const CELL: i32 = 8;
const STEP_FRAMES: usize = 8;
const NUDGE_FRAMES: usize = 4;
const WAIT_FRAMES: usize = 32;
const MAX_OPEN: usize = 2048;
const MAX_DIST_CACHE: usize = 2048;
const MAX_ATTEMPTS: usize = 60_000;
const MAX_PATH_LEN: usize = 3600;

#[derive(Clone, Copy)]
enum JumpKind {
    None,
    Hold,
    Repress,
    MidHold,
    ShortTap,
}

#[derive(Clone, Copy)]
enum OrbitAction {
    Move { dir: u16, jump: JumpKind },
    Nudge { dir: u16 },
    WaitLong,
}

#[derive(Clone)]
struct OrbitNode {
    snap: Rc<FastSearchSnapshot>,
    path: Vec<u16>,
    held: u16,
    px: i32,
    py: i32,
    vy: f64,
    grounded: bool,
    djump: bool,
    solid_mask: u128,
    spike_mask: u128,
    base_score: i64,
    priority: i64,
    pushed_visits: u32,
    seq: u64,
}

impl PartialEq for OrbitNode {
    fn eq(&self, other: &Self) -> bool {
        self.priority == other.priority && self.seq == other.seq
    }
}
impl Eq for OrbitNode {}
impl PartialOrd for OrbitNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for OrbitNode {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority.cmp(&other.priority).then_with(|| other.seq.cmp(&self.seq))
    }
}

struct OrbitField {
    ox: i32,
    oy: i32,
    gw: usize,
    gh: usize,
    rel: [i32; 4],
    door: [i32; 4],
    base_blocked: Vec<bool>,
    base_dist: Rc<Vec<u16>>,
    cache: HashMap<(u128, u128), Rc<Vec<u16>>>,
}

impl OrbitField {
    fn new(
        room_w: i32,
        room_h: i32,
        rel: [i32; 4],
        static_solids: &[[i32; 4]],
        static_hazards: &[[i32; 4]],
        door: [i32; 4],
        start: (i32, i32),
        extras: &[[i32; 4]],
    ) -> Option<Self> {
        if room_w < 1 || room_h < 1 {
            return None;
        }
        let mut min_x = start.0.min(door[0]);
        let mut max_x = start.0.max(door[2]);
        let mut min_y = start.1.min(door[1]);
        let mut max_y = start.1.max(door[3]);
        for bb in static_solids.iter().chain(static_hazards.iter()).chain(extras.iter()) {
            min_x = min_x.min(bb[0]);
            max_x = max_x.max(bb[2]);
            min_y = min_y.min(bb[1]);
            max_y = max_y.max(bb[3]);
        }
        let ox = ((min_x - 64).max(0) / CELL) * CELL;
        let oy = ((min_y - 64).max(0) / CELL) * CELL;
        let ex = (max_x + 64).min(room_w);
        let ey = (max_y + 64).min(room_h);
        let gw = ((ex - ox + CELL - 1) / CELL).max(1) as usize;
        let gh = ((ey - oy + CELL - 1) / CELL).max(1) as usize;
        if gw.checked_mul(gh)? > 250_000 {
            return None;
        }
        let mut base_blocked = vec![false; gw * gh];
        for &bb in static_solids {
            Self::mark_bbox(&mut base_blocked, ox, oy, gw, gh, rel, bb, 0);
        }
        for &bb in static_hazards {
            Self::mark_bbox(&mut base_blocked, ox, oy, gw, gh, rel, bb, 2);
        }
        let base_dist = Rc::new(Self::bfs(&base_blocked, ox, oy, gw, gh, rel, door));
        let mut cache = HashMap::new();
        cache.insert((0, 0), Rc::clone(&base_dist));
        Some(Self { ox, oy, gw, gh, rel, door, base_blocked, base_dist, cache })
    }

    fn mark_bbox(
        blocked: &mut [bool],
        ox: i32,
        oy: i32,
        gw: usize,
        gh: usize,
        rel: [i32; 4],
        [l, t, r, b]: [i32; 4],
        shrink: i32,
    ) {
        let el = l + shrink;
        let et = t + shrink;
        let er = r - shrink;
        let eb = b - shrink;
        if el > er || et > eb {
            return;
        }
        let half = CELL / 2;
        let x0 = (el - rel[2] - ox - half + CELL - 1).div_euclid(CELL).max(0) as usize;
        let x1 = (er - rel[0] - ox - half).div_euclid(CELL);
        let y0 = (et - rel[3] - oy - half + CELL - 1).div_euclid(CELL).max(0) as usize;
        let y1 = (eb - rel[1] - oy - half).div_euclid(CELL);
        if x1 < 0 || y1 < 0 {
            return;
        }
        let x1 = (x1 as usize).min(gw.saturating_sub(1));
        let y1 = (y1 as usize).min(gh.saturating_sub(1));
        if x0 > x1 || y0 > y1 {
            return;
        }
        for cy in y0..=y1 {
            let row = cy * gw;
            for cx in x0..=x1 {
                blocked[row + cx] = true;
            }
        }
    }

    fn bfs(
        blocked: &[bool],
        ox: i32,
        oy: i32,
        gw: usize,
        gh: usize,
        rel: [i32; 4],
        door: [i32; 4],
    ) -> Vec<u16> {
        let mut dist = vec![u16::MAX; gw * gh];
        let mut q = VecDeque::new();
        let half = CELL / 2;
        let x0 = (door[0] - rel[2] - ox - half + CELL - 1).div_euclid(CELL).max(0) as usize;
        let x1 = ((door[2] - rel[0] - ox - half).div_euclid(CELL).max(0) as usize).min(gw.saturating_sub(1));
        let y0 = (door[1] - rel[3] - oy - half + CELL - 1).div_euclid(CELL).max(0) as usize;
        let y1 = ((door[3] - rel[1] - oy - half).div_euclid(CELL).max(0) as usize).min(gh.saturating_sub(1));
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let j = cy * gw + cx;
                if !blocked[j] && dist[j] == u16::MAX {
                    dist[j] = 0;
                    q.push_back((cx, cy));
                }
            }
        }
        if q.is_empty() {
            let dcx = (((door[0] + door[2]) / 2) - ox).div_euclid(CELL).clamp(0, gw as i32 - 1) as usize;
            let dcy = (((door[1] + door[3]) / 2) - oy).div_euclid(CELL).clamp(0, gh as i32 - 1) as usize;
            for r in 0..=4isize {
                for dy in -r..=r {
                    for dx in -r..=r {
                        let nx = dcx as isize + dx;
                        let ny = dcy as isize + dy;
                        if nx >= 0 && nx < gw as isize && ny >= 0 && ny < gh as isize {
                            let j = ny as usize * gw + nx as usize;
                            if !blocked[j] && dist[j] == u16::MAX {
                                dist[j] = 0;
                                q.push_back((nx as usize, ny as usize));
                            }
                        }
                    }
                }
                if !q.is_empty() {
                    break;
                }
            }
        }
        while let Some((cx, cy)) = q.pop_front() {
            let next_d = dist[cy * gw + cx].saturating_add(1);
            if next_d == u16::MAX {
                continue;
            }
            if cx > 0 {
                let j = cy * gw + (cx - 1);
                if !blocked[j] && dist[j] == u16::MAX {
                    dist[j] = next_d;
                    q.push_back((cx - 1, cy));
                }
            }
            if cx + 1 < gw {
                let j = cy * gw + (cx + 1);
                if !blocked[j] && dist[j] == u16::MAX {
                    dist[j] = next_d;
                    q.push_back((cx + 1, cy));
                }
            }
            if cy > 0 {
                let j = (cy - 1) * gw + cx;
                if !blocked[j] && dist[j] == u16::MAX {
                    dist[j] = next_d;
                    q.push_back((cx, cy - 1));
                }
            }
            if cy + 1 < gh {
                let j = (cy + 1) * gw + cx;
                if !blocked[j] && dist[j] == u16::MAX {
                    dist[j] = next_d;
                    q.push_back((cx, cy + 1));
                }
            }
        }
        dist
    }

    fn get_dist(
        &mut self,
        solid_mask: u128,
        spike_mask: u128,
        mutable_blocks: &[(i32, [i32; 4])],
        mutable_hazards: &[(i32, [i32; 4])],
    ) -> Rc<Vec<u16>> {
        if let Some(d) = self.cache.get(&(solid_mask, spike_mask)) {
            return Rc::clone(d);
        }
        let mut blocked = self.base_blocked.clone();
        let mut sm = solid_mask;
        while sm != 0 {
            let bit = sm.trailing_zeros() as usize;
            sm &= sm - 1;
            if let Some(&(_, bb)) = mutable_blocks.get(bit) {
                Self::mark_bbox(&mut blocked, self.ox, self.oy, self.gw, self.gh, self.rel, bb, 0);
            }
        }
        let mut hm = spike_mask;
        while hm != 0 {
            let bit = hm.trailing_zeros() as usize;
            hm &= hm - 1;
            if let Some(&(_, bb)) = mutable_hazards.get(bit) {
                Self::mark_bbox(&mut blocked, self.ox, self.oy, self.gw, self.gh, self.rel, bb, 2);
            }
        }
        let dist = Rc::new(Self::bfs(&blocked, self.ox, self.oy, self.gw, self.gh, self.rel, self.door));
        if self.cache.len() >= MAX_DIST_CACHE {
            self.cache.clear();
            self.cache.insert((0, 0), Rc::clone(&self.base_dist));
        }
        self.cache.insert((solid_mask, spike_mask), Rc::clone(&dist));
        dist
    }

    fn query(&self, dist: &[u16], px: i32, py: i32) -> Option<i32> {
        let cx = (px - self.ox).div_euclid(CELL);
        let cy = (py - self.oy).div_euclid(CELL);
        if cx < 0 || cy < 0 || cx >= self.gw as i32 || cy >= self.gh as i32 {
            return None;
        }
        let (cx, cy) = (cx as usize, cy as usize);
        let d0 = dist[cy * self.gw + cx];
        if d0 != u16::MAX {
            return Some(i32::from(d0) * CELL);
        }
        let mut best = u16::MAX;
        for (dx, dy, extra) in [(-1isize, 0, 1u16), (1, 0, 1), (0, -1, 1), (0, 1, 1)] {
            let nx = cx as isize + dx;
            let ny = cy as isize + dy;
            if nx >= 0 && nx < self.gw as isize && ny >= 0 && ny < self.gh as isize {
                let d = dist[ny as usize * self.gw + nx as usize];
                if d != u16::MAX {
                    best = best.min(d.saturating_add(extra));
                }
            }
        }
        if best != u16::MAX {
            return Some(i32::from(best) * CELL);
        }
        for (dx, dy) in [(-1isize, -1), (1, -1), (-1, 1), (1, 1)] {
            let nx = cx as isize + dx;
            let ny = cy as isize + dy;
            if nx >= 0 && nx < self.gw as isize && ny >= 0 && ny < self.gh as isize {
                let d = dist[ny as usize * self.gw + nx as usize];
                if d != u16::MAX {
                    best = best.min(d.saturating_add(2));
                }
            }
        }
        (best != u16::MAX).then(|| i32::from(best) * CELL)
    }
}

fn obj_collides_with(g: &Game, oid: i32, target_oid: i32) -> bool {
    let Some(obj) = g.assets.objects.get_asset(oid) else { return false };
    let key = target_oid as u32;
    if obj.events[4].contains_key(&key) {
        return true;
    }
    obj.parents.borrow().iter().any(|&p| {
        g.assets.objects.get_asset(p).is_some_and(|po| po.events[4].contains_key(&key))
    })
}

fn obj_has_step_event(g: &Game, oid: i32) -> bool {
    let Some(obj) = g.assets.objects.get_asset(oid) else { return false };
    if !obj.events[3].is_empty() {
        return true;
    }
    obj.parents.borrow().iter().any(|&p| {
        g.assets.objects.get_asset(p).is_some_and(|po| !po.events[3].is_empty())
    })
}

fn obj_is_static_killer(g: &Game, oid: i32, player_oid: Option<i32>) -> bool {
    let Some(obj) = g.assets.objects.get_asset(oid) else { return false };
    if let Some(poid) = player_oid {
        if let Some(pobj) = g.assets.objects.get_asset(poid) {
            if pobj.events[4].contains_key(&(oid as u32)) {
                let name = obj.name.decode(g.encoding).to_ascii_lowercase();
                if name.contains("killer") || name.contains("spike") || name.contains("hazard") {
                    return true;
                }
            }
            for &par in obj.parents.borrow().iter() {
                if pobj.events[4].contains_key(&(par as u32)) {
                    if let Some(po) = g.assets.objects.get_asset(par) {
                        let pname = po.name.decode(g.encoding).to_ascii_lowercase();
                        if pname.contains("killer") || pname.contains("spike") || pname.contains("hazard") {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn score_state(
    d: i32,
    best_ahead_bd: i32,
    grounded: bool,
    djump: bool,
    ahead_rows: u32,
    armed_ahead: u32,
    path_len: usize,
) -> i64 {
    let potential = -i64::from(d) - i64::from(best_ahead_bd);
    let grounded_bonus = if grounded { 220 } else if djump { 50 } else { 0 };
    let row_bonus = i64::from(ahead_rows.min(4)) * 22;
    let spike_pen = i64::from(armed_ahead.min(16)) * 14;
    let time_pen = (path_len as i64) / 6;
    potential + grounded_bonus + row_bonus - spike_pen - time_pen
}

const MAX_MASK_BITS: usize = 128;

fn fits_orbit_masks(mutable_blocks: usize, mutable_hazards: usize) -> bool {
    mutable_blocks <= MAX_MASK_BITS && mutable_hazards <= MAX_MASK_BITS
}

fn orbit_visited_key(
    px: i32,
    py: i32,
    v_state: i32,
    phase_key: i32,
    solid_mask: u128,
) -> (i32, i32, i32, i32, u128) {
    (px.div_euclid(16), py.div_euclid(16), v_state, phase_key, solid_mask)
}

fn should_replace_orbit_visited(prev: Option<(i64, u32)>, base_score: i64, armed_ahead: u32) -> bool {
    match prev {
        None => true,
        // Strict lexicographic order: never allows A -> B -> C -> B ping-ponging in `open`.
        Some((prev_score, prev_armed)) => {
            base_score > prev_score || (base_score == prev_score && armed_ahead < prev_armed)
        },
    }
}

pub(in super::super) struct Orbit {
    field: OrbitField,
    dest: i32,
    door: [i32; 4],
    door_iid: i32,
    orb_oid: i32,
    agl_fid: Option<usize>,
    kpf_fid: Option<usize>,
    djump_fid: Option<usize>,
    static_solids: Vec<[i32; 4]>,
    static_platforms: Vec<[i32; 4]>,
    mutable_blocks: Vec<(i32, [i32; 4])>,
    mutable_block_oids: Vec<i32>,
    mutable_block_idx: HashMap<i32, usize>,
    mutable_hazards: Vec<(i32, [i32; 4])>,
    mutable_hazard_oids: Vec<i32>,
    mutable_hazard_idx: HashMap<i32, usize>,
    open: BinaryHeap<OrbitNode>,
    visited: HashMap<(i32, i32, i32, i32, u128), (i64, u32)>,
    tile_visits: HashMap<(i32, i32), u32>,
    current: Option<OrbitNode>,
    actions: Vec<OrbitAction>,
    action_idx: usize,
    seq: u64,
    pops: usize,
    best_dist: i32,
}

impl Orbit {
    pub(super) fn detect(
        g: &Game,
        goal: ShortcutGoalMode,
        snap: Rc<FastSearchSnapshot>,
        held: u16,
        a: &RoomAnalysis,
    ) -> Option<Self> {
        let ShortcutGoalMode::SpecificEntry { room_id, object_index, bbox: door } = goal else { return None };
        if room_id != g.room.id {
            return None;
        }
        let mut orb_oid = None;
        let mut dest = None;
        let mut door_iid = None;
        let mut it = g.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let oid = i.object_index.get();
            if orb_oid.is_none()
                && g.assets
                    .objects
                    .get_asset(oid)
                    .is_some_and(|o| o.name.decode(g.encoding).eq_ignore_ascii_case("turnkillerforseethemoon"))
            {
                orb_oid = Some(oid);
            }
            if oid == object_index {
                let m = if i.mask_index.get() >= 0 { i.mask_index.get() } else { i.sprite_index.get() };
                if compute_gm8_bbox_i32(i, g.assets.sprites.get_asset(m).map(|s| s.as_ref())) == Some(door) {
                    dest = Some(
                        i.fields.borrow().get(&g.compiler.find_field_id(b"roomTo")?)?.get(0)?.as_real()?.to_i32(),
                    );
                    door_iid = Some(i.id.get());
                }
            }
        }
        let orb_oid = orb_oid?;
        let dest = dest?;
        let door_iid = door_iid?;
        if dest == room_id {
            return None;
        }

        let mut static_solids = Vec::new();
        let mut static_platforms = Vec::new();
        let mut static_hazards = Vec::new();
        let mut mutable_blocks = Vec::new();
        let mut mutable_hazards = Vec::new();
        let mut mb_oids = std::collections::BTreeSet::new();
        let mut mh_oids = std::collections::BTreeSet::new();
        let mut it = g.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let oid = i.object_index.get();
            let m = if i.mask_index.get() >= 0 { i.mask_index.get() } else { i.sprite_index.get() };
            let Some(bb) = compute_gm8_bbox_i32(i, g.assets.sprites.get_asset(m).map(|s| s.as_ref())) else {
                continue;
            };
            let is_platform = a.platform_obj_flags.get(oid as usize).copied().unwrap_or(false);
            if is_platform {
                static_platforms.push(bb);
                continue;
            }
            if i.solid.get() {
                static_solids.push(bb);
                continue;
            }
            if oid == orb_oid {
                continue;
            }
            if obj_collides_with(g, oid, orb_oid) {
                if obj_has_step_event(g, oid) {
                    mutable_hazards.push((i.id.get(), bb));
                    mh_oids.insert(oid);
                } else {
                    mutable_blocks.push((i.id.get(), bb));
                    mb_oids.insert(oid);
                }
            } else if obj_is_static_killer(g, oid, a.player_obj_id) {
                static_hazards.push(bb);
            }
        }
        mutable_blocks.sort_unstable_by_key(|&(id, _)| id);
        mutable_hazards.sort_unstable_by_key(|&(id, _)| id);
        if !fits_orbit_masks(mutable_blocks.len(), mutable_hazards.len()) {
            return None;
        }
        let mutable_block_idx: HashMap<i32, usize> =
            mutable_blocks.iter().enumerate().map(|(k, &(id, _))| (id, k)).collect();
        let mutable_hazard_idx: HashMap<i32, usize> =
            mutable_hazards.iter().enumerate().map(|(k, &(id, _))| (id, k)).collect();

        let start = a.player_start.map(|(x, y)| (x.round() as i32, y.round() as i32))?;
        let extras: Vec<[i32; 4]> =
            mutable_blocks.iter().chain(mutable_hazards.iter()).map(|&(_, bb)| bb).collect();
        let field = OrbitField::new(
            a.room_w,
            a.room_h,
            a.player_bbox_rel,
            &static_solids,
            &static_hazards,
            door,
            start,
            &extras,
        )?;
        let start_d = field.query(&field.base_dist, start.0, start.1)?;

        #[cfg(test)]
        println!(
            "ORBIT FIELD solids={} plats={} haz={} mut_blk={} mut_haz={} grid={}x{} start_d={}",
            static_solids.len(),
            static_platforms.len(),
            static_hazards.len(),
            mutable_blocks.len(),
            mutable_hazards.len(),
            field.gw,
            field.gh,
            start_d
        );

        let agl_fid = g.compiler.find_field_id(b"agl");
        let kpf_fid = g.compiler.find_field_id(b"kpf");
        let djump_fid = g.compiler.find_field_id(b"djump");

        let root_score = score_state(start_d, start_d, false, true, 0, 0, 0);
        let root = OrbitNode {
            snap,
            path: Vec::new(),
            held,
            px: start.0,
            py: start.1,
            vy: 0.0,
            grounded: false,
            djump: true,
            solid_mask: 0,
            spike_mask: 0,
            base_score: root_score,
            priority: root_score,
            pushed_visits: 0,
            seq: 0,
        };
        let mut open = BinaryHeap::new();
        open.push(root);
        Some(Self {
            field,
            dest,
            door,
            door_iid,
            orb_oid,
            agl_fid,
            kpf_fid,
            djump_fid,
            static_solids,
            static_platforms,
            mutable_blocks,
            mutable_block_oids: mb_oids.into_iter().collect(),
            mutable_block_idx,
            mutable_hazards,
            mutable_hazard_oids: mh_oids.into_iter().collect(),
            mutable_hazard_idx,
            open,
            visited: HashMap::new(),
            tile_visits: HashMap::new(),
            current: None,
            actions: Vec::new(),
            action_idx: 0,
            seq: 1,
            pops: 0,
            best_dist: start_d,
        })
    }

    fn read_masks(&self, g: &Game) -> (u128, u128) {
        let mut solid_mask = 0u128;
        for &oid in &self.mutable_block_oids {
            let mut it = g.room.instance_list.iter_by_identity(oid);
            while let Some(h) = it.next(&g.room.instance_list) {
                let i = g.room.instance_list.get(h);
                if i.image_index.get().into_inner() >= 0.5 {
                    if let Some(&idx) = self.mutable_block_idx.get(&i.id.get()) {
                        if idx < 128 {
                            solid_mask |= 1u128 << idx;
                        }
                    }
                }
            }
        }
        let mut spike_mask = 0u128;
        for &oid in &self.mutable_hazard_oids {
            let mut it = g.room.instance_list.iter_by_identity(oid);
            while let Some(h) = it.next(&g.room.instance_list) {
                let i = g.room.instance_list.get(h);
                let armed = i.image_index.get().into_inner() >= 0.5
                    || self.kpf_fid.is_some_and(|fid| {
                        i.fields
                            .borrow()
                            .get(&fid)
                            .and_then(|v| v.get(0))
                            .and_then(|v| v.as_real())
                            .is_some_and(|r| r.into_inner() >= 0.5)
                    });
                if armed {
                    if let Some(&idx) = self.mutable_hazard_idx.get(&i.id.get()) {
                        if idx < 128 {
                            spike_mask |= 1u128 << idx;
                        }
                    }
                }
            }
        }
        (solid_mask, spike_mask)
    }

    fn read_orb_phase_12(&self, g: &Game, px: f64, py: f64) -> i32 {
        if let Some(h) = g.room.instance_list.iter_by_identity(self.orb_oid).next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            if let Some(agl) = self.agl_fid.and_then(|fid| {
                i.fields.borrow().get(&fid)?.get(0)?.as_real().map(|r| r.into_inner())
            }) {
                return (agl.rem_euclid(360.0) as i32 / 30).clamp(0, 11);
            }
            let ox = i.x.get().into_inner();
            let oy = i.y.get().into_inner();
            let deg = (oy - py).atan2(ox - px).to_degrees().rem_euclid(360.0);
            return (deg as i32 / 30).clamp(0, 11);
        }
        0
    }

    fn read_djump(&self, g: &Game, c: &ObjectClassifier) -> bool {
        let Some(fid) = self.djump_fid else { return false };
        c.primary_player_id()
            .and_then(|oid| g.room.instance_list.iter_by_identity(oid).next(&g.room.instance_list))
            .and_then(|h| g.room.instance_list.get(h).fields.borrow().get(&fid)?.get(0)?.as_real().map(|r| r.into_inner()))
            .is_some_and(|v| v >= 0.5)
    }

    fn is_grounded(&self, px: i32, py: i32, vy: f64, djump: bool, solid_mask: u128) -> bool {
        if vy.abs() > 0.08 || !djump {
            return false;
        }
        let rel = self.field.rel;
        let pl = px + rel[0];
        let pr = px + rel[2];
        let foot = py + rel[3] + 1;
        let on_top = |bb: [i32; 4]| pr >= bb[0] && pl <= bb[2] && (bb[1] - foot).abs() <= 1;
        if self.static_solids.iter().any(|&bb| on_top(bb)) || self.static_platforms.iter().any(|&bb| on_top(bb)) {
            return true;
        }
        let mut sm = solid_mask;
        while sm != 0 {
            let bit = sm.trailing_zeros() as usize;
            sm &= sm - 1;
            if let Some(&(_, bb)) = self.mutable_blocks.get(bit) {
                if on_top(bb) {
                    return true;
                }
            }
        }
        false
    }

    fn overlaps_door(&self, px: f64, py: f64) -> bool {
        let rel = self.field.rel;
        let x = px.round() as i32;
        let y = py.round() as i32;
        x + rel[2] >= self.door[0]
            && x + rel[0] <= self.door[2]
            && y + rel[3] >= self.door[1]
            && y + rel[1] <= self.door[3]
    }

    fn try_door_activate(
        &self,
        g: &mut Game,
        a: &RoomAnalysis,
        c: &ObjectClassifier,
        v: &ShortcutVks,
        m: (i32, i32),
        mut held: u16,
        base_path: &[u16],
        sim: &mut u64,
    ) -> Option<Vec<u16>> {
        if let Some(h) = g.room.instance_list.get_by_instid(self.door_iid) {
            if g.room.instance_list.get(h).alarms.borrow().get(&0).copied().unwrap_or(-1) > 0 {
                return None;
            }
        }
        let snap = FastSearchSnapshot::capture(g);
        let mut extra = Vec::with_capacity(18);
        let press_plan: &[u16] = if held & MASK_UP == 0 { &[MASK_UP] } else { &[0, MASK_UP] };
        for &mask in press_plan {
            let (f, nh) = build_frame_from_mask(held, mask, v, m);
            held = nh;
            extra.push(mask);
            *sim += 1;
            if !step_sim_frame(g, &f) || has_death_obj_only(g, &a.death_obj_flags) {
                snap.restore(g);
                return None;
            }
            if g.room.id == self.dest && inspect_player_basic(g, c).is_some() {
                let mut full = base_path.to_vec();
                full.extend(extra);
                return Some(full);
            }
            if g.room.id != a.room_id {
                snap.restore(g);
                return None;
            }
        }
        for _ in 0..16 {
            let (f, nh) = build_frame_from_mask(held, 0, v, m);
            held = nh;
            extra.push(0);
            *sim += 1;
            if !step_sim_frame(g, &f) || has_death_obj_only(g, &a.death_obj_flags) {
                snap.restore(g);
                return None;
            }
            if g.room.id == self.dest && inspect_player_basic(g, c).is_some() {
                let mut full = base_path.to_vec();
                full.extend(extra);
                return Some(full);
            }
            if g.room.id != a.room_id {
                snap.restore(g);
                return None;
            }
        }
        snap.restore(g);
        None
    }

    fn build_actions(node: &OrbitNode) -> Vec<OrbitAction> {
        let mut out = Vec::with_capacity(18);
        for dir in [MASK_LEFT, 0, MASK_RIGHT] {
            out.push(OrbitAction::Move { dir, jump: JumpKind::None });
            out.push(OrbitAction::Move { dir, jump: JumpKind::Hold });
            out.push(OrbitAction::Move { dir, jump: JumpKind::MidHold });
            if !node.grounded && node.djump && (node.held & MASK_JUMP) != 0 {
                out.push(OrbitAction::Move { dir, jump: JumpKind::Repress });
            }
            if node.grounded || node.djump {
                out.push(OrbitAction::Move { dir, jump: JumpKind::ShortTap });
            }
        }
        if node.grounded || node.vy.abs() < 4.5 {
            out.push(OrbitAction::Nudge { dir: MASK_LEFT });
            out.push(OrbitAction::Nudge { dir: MASK_RIGHT });
        }
        if node.grounded {
            out.push(OrbitAction::WaitLong);
        }
        out
    }

    fn pop_next(&mut self) -> bool {
        while let Some(mut node) = self.open.pop() {
            let tile = (node.px.div_euclid(32), node.py.div_euclid(32));
            let cur_visits = self.tile_visits.get(&tile).copied().unwrap_or(0);
            if cur_visits > node.pushed_visits.saturating_add(3) {
                let pen = i64::from(cur_visits.min(40)) * 12;
                node.priority = node.base_score - pen;
                node.pushed_visits = cur_visits;
                self.open.push(node);
                continue;
            }
            *self.tile_visits.entry(tile).or_insert(0) += 1;
            self.pops += 1;
            self.actions = Self::build_actions(&node);
            self.action_idx = 0;
            self.current = Some(node);
            return true;
        }
        false
    }

    pub(super) fn step(
        &mut self,
        g: &mut Game,
        a: &RoomAnalysis,
        c: &ObjectClassifier,
        v: &ShortcutVks,
        m: (i32, i32),
        sim: &mut u64,
        att: &mut usize,
    ) -> CombatResult {
        if *att >= MAX_ATTEMPTS {
            return CombatResult::Exhausted;
        }
        if self.current.is_none() || self.action_idx >= self.actions.len() {
            if !self.pop_next() {
                return CombatResult::Exhausted;
            }
        }
        let act = self.actions[self.action_idx];
        self.action_idx += 1;

        let Some(node) = self.current.as_ref() else {
            return CombatResult::Exhausted;
        };
        if node.path.len() >= MAX_PATH_LEN {
            self.current = None;
            return CombatResult::Searching;
        }
        node.snap.restore(g);
        let mut held = node.held;
        let mut path = node.path.clone();
        let start_solid_mask = node.solid_mask;
        let mut live = true;
        *att += 1;

        let frames = match act {
            OrbitAction::WaitLong => WAIT_FRAMES,
            _ => STEP_FRAMES,
        };
        for t in 0..frames {
            let Some((_, _, x, y, _, _)) = inspect_player_basic(g, c) else {
                live = false;
                break;
            };
            if self.overlaps_door(x, y) && !(matches!(act, OrbitAction::WaitLong) && t > 0 && t + 1 < frames && (t % 8 != 0)) {
                if let Some(win_path) = self.try_door_activate(g, a, c, v, m, held, &path, sim) {
                    #[cfg(test)]
                    println!(
                        "ORBIT CLEARED len={} pops={} att={} sim={}",
                        win_path.len(),
                        self.pops,
                        *att,
                        *sim
                    );
                    return CombatResult::Cleared(win_path, self.dest);
                }
            }
            let mask = match act {
                OrbitAction::WaitLong => 0,
                OrbitAction::Nudge { dir } => {
                    if t < NUDGE_FRAMES {
                        dir
                    } else {
                        0
                    }
                },
                OrbitAction::Move { dir, jump } => {
                    let j = match jump {
                        JumpKind::None => 0,
                        JumpKind::Hold => MASK_JUMP,
                        JumpKind::Repress => {
                            if t == 0 {
                                MASK_JUMP_REPRESS
                            } else {
                                MASK_JUMP
                            }
                        },
                        JumpKind::MidHold => {
                            if t < 4 {
                                0
                            } else if t == 4 && (held & MASK_JUMP) != 0 {
                                MASK_JUMP_REPRESS
                            } else {
                                MASK_JUMP
                            }
                        },
                        JumpKind::ShortTap => {
                            if t == 0 {
                                MASK_JUMP_TAP
                            } else {
                                0
                            }
                        },
                    };
                    dir | j
                },
            };
            let (f, nh) = build_frame_from_mask(held, mask, v, m);
            held = nh;
            path.push(mask);
            *sim += 1;
            if !step_sim_frame(g, &f) || has_death_obj_only(g, &a.death_obj_flags) {
                live = false;
                break;
            }
            if g.room.id == self.dest && inspect_player_basic(g, c).is_some() {
                #[cfg(test)]
                println!("ORBIT CLEARED len={} pops={} att={} sim={}", path.len(), self.pops, *att, *sim);
                return CombatResult::Cleared(path, self.dest);
            }
            if g.room.id != a.room_id {
                live = false;
                break;
            }
            if matches!(act, OrbitAction::WaitLong) && t + 1 < frames {
                let (sm, _) = self.read_masks(g);
                if sm != start_solid_mask {
                    break;
                }
            }
        }

        if live {
            if let Some((_, _, x, y, _, vy)) = inspect_player_basic(g, c) {
                if self.overlaps_door(x, y) {
                    if let Some(win_path) = self.try_door_activate(g, a, c, v, m, held, &path, sim) {
                        #[cfg(test)]
                        println!(
                            "ORBIT CLEARED len={} pops={} att={} sim={}",
                            win_path.len(),
                            self.pops,
                            *att,
                            *sim
                        );
                        return CombatResult::Cleared(win_path, self.dest);
                    }
                }
                let px = x.round() as i32;
                let py = y.round() as i32;
                let (solid_mask, spike_mask) = self.read_masks(g);
                let dist = self.field.get_dist(
                    solid_mask,
                    spike_mask,
                    &self.mutable_blocks,
                    &self.mutable_hazards,
                );
                if let Some(d) = self.field.query(&dist, px, py) {
                    let djump = self.read_djump(g, c);
                    let grounded = self.is_grounded(px, py, vy, djump, solid_mask);
                    let phase_12 = self.read_orb_phase_12(g, x, y);

                    // Score materialized stepping stones strictly closer to the goal.
                    let mut best_ahead_bd = d;
                    let mut ahead_rows_mask = 0u64;
                    let mut sm = solid_mask;
                    while sm != 0 {
                        let bit = sm.trailing_zeros() as usize;
                        sm &= sm - 1;
                        if let Some(&(_, bb)) = self.mutable_blocks.get(bit) {
                            let bx = (bb[0] + bb[2]) / 2;
                            let by = bb[1] - self.field.rel[3] - 1;
                            if let Some(bd) = self.field.query(&dist, bx, by) {
                                if bd < d && d - bd <= 380 {
                                    best_ahead_bd = best_ahead_bd.min(bd);
                                    let row = ((by - self.field.oy) / 32).clamp(0, 63) as u32;
                                    ahead_rows_mask |= 1u64 << row;
                                }
                            }
                        }
                    }

                    // Penalize arming conditional spikes ahead along the baseline route.
                    let mut armed_ahead = 0u32;
                    let mut hm = spike_mask;
                    while hm != 0 {
                        let bit = hm.trailing_zeros() as usize;
                        hm &= hm - 1;
                        if let Some(&(_, bb)) = self.mutable_hazards.get(bit) {
                            let sx = (bb[0] + bb[2]) / 2;
                            let sy = (bb[1] + bb[3]) / 2;
                            if let Some(sd) = self.field.query(&self.field.base_dist, sx, sy) {
                                if sd < d && d - sd <= 260 {
                                    armed_ahead += 1;
                                }
                            }
                        }
                    }

                    let base_score = score_state(
                        d,
                        best_ahead_bd,
                        grounded,
                        djump,
                        ahead_rows_mask.count_ones(),
                        armed_ahead,
                        path.len(),
                    );
                    let v_state = if grounded {
                        0
                    } else {
                        1 + (((vy.clamp(-10.0, 10.0) + 10.0) as i32) / 4) * 2 + i32::from(djump)
                    };
                    let phase_key = if grounded { phase_12 } else { phase_12 / 2 };
                    let key = orbit_visited_key(px, py, v_state, phase_key, solid_mask);

                    if should_replace_orbit_visited(self.visited.get(&key).copied(), base_score, armed_ahead) {
                        self.visited.insert(key, (base_score, armed_ahead));
                        let tile = (px.div_euclid(32), py.div_euclid(32));
                        let visits = self.tile_visits.get(&tile).copied().unwrap_or(0);
                        let priority = base_score - i64::from(visits.min(40)) * 12;
                        let seq = self.seq;
                        self.seq += 1;

                        if d + 48 <= self.best_dist {
                            self.best_dist = d;
                            #[cfg(test)]
                            println!(
                                "ORBIT prog pops={} att={} d={} pos=({},{}) g={} ph={} blk={} spk={} len={} sc={}",
                                self.pops,
                                *att,
                                d,
                                px,
                                py,
                                grounded as u8,
                                phase_12,
                                solid_mask.count_ones(),
                                spike_mask.count_ones(),
                                path.len(),
                                base_score
                            );
                        }

                        self.open.push(OrbitNode {
                            snap: Rc::new(FastSearchSnapshot::capture(g)),
                            path,
                            held,
                            px,
                            py,
                            vy,
                            grounded,
                            djump,
                            solid_mask,
                            spike_mask,
                            base_score,
                            priority,
                            pushed_visits: visits,
                            seq,
                        });
                        if self.open.len() > MAX_OPEN {
                            let mut kept: Vec<OrbitNode> = self.open.drain().collect();
                            kept.sort_unstable_by(|a, b| b.priority.cmp(&a.priority));
                            kept.truncate(MAX_OPEN / 2);
                            self.open = kept.into_iter().collect();
                        }
                    }
                }
            }
        }

        #[cfg(test)]
        if self.action_idx == self.actions.len() && self.pops % 500 == 0 {
            if let Some(cur) = self.current.as_ref() {
                println!(
                    "ORBIT stat pops={} att={} open={} best_d={} cur=({},{}) blk={} spk={} len={} pri={}",
                    self.pops,
                    *att,
                    self.open.len(),
                    self.best_dist,
                    cur.px,
                    cur.py,
                    cur.solid_mask.count_ones(),
                    cur.spike_mask.count_ones(),
                    cur.path.len(),
                    cur.priority
                );
            }
        }

        CombatResult::Searching
    }
}

#[test]
fn orbit_route_goes_around_solid_wall() {
    let f = OrbitField::new(
        160,
        128,
        [-5, -12, 5, 8],
        &[[64, 0, 95, 95]],
        &[],
        [120, 16, 151, 63],
        (24, 32),
        &[],
    )
    .unwrap();
    let d_start = f.query(&f.base_dist, 24, 32).unwrap();
    let d_below = f.query(&f.base_dist, 80, 112).unwrap();
    assert!(d_start > d_below);
    assert!(f.query(&f.base_dist, 80, 48).is_none());
}

#[test]
fn orbit_field_prunes_sealed_shaft_and_routes_through_gap() {
    // Vertical shaft x=64..159 walled on left (32..63) and right (160..191),
    // with 3 mutable blocks across y=128..159.
    let solids = [[32, 0, 63, 255], [160, 0, 191, 255]];
    let mut_blocks = [
        (1, [64, 128, 95, 159]),
        (2, [96, 128, 127, 159]),
        (3, [128, 128, 159, 159]),
    ];
    let extras: Vec<[i32; 4]> = mut_blocks.iter().map(|&(_, b)| b).collect();
    let mut f = OrbitField::new(
        256,
        256,
        [-5, -12, 5, 8],
        &solids,
        &[],
        [96, 16, 127, 63],
        (112, 224),
        &extras,
    )
    .unwrap();
    // 2 of 3 blocks materialized: still reachable through the 32px gap.
    let d_open = f.get_dist(0b011, 0, &mut_blocks, &[]);
    assert!(f.query(&d_open, 112, 224).is_some());
    // All 3 blocks materialized: shaft is sealed -> unreachable!
    let d_sealed = f.get_dist(0b111, 0, &mut_blocks, &[]);
    assert!(f.query(&d_sealed, 112, 224).is_none());
}

#[test]
fn orbit_potential_rewards_materializing_and_climbing() {
    let on_floor_empty = score_state(1920, 1920, true, true, 0, 0, 0);
    let on_floor_with_b1 = score_state(1920, 1824, true, true, 1, 0, 120);
    let on_b1 = score_state(1824, 1824, true, true, 0, 0, 150);
    assert!(on_floor_with_b1 > on_floor_empty);
    assert!(on_b1 > on_floor_with_b1);
}

#[test]
fn orbit_mask_limits_and_visited_dominance() {
    assert!(fits_orbit_masks(128, 128));
    assert!(!fits_orbit_masks(129, 0));
    assert!(!fits_orbit_masks(0, 129));
    // Strict lexicographic order avoids ping-pong replacement cycles:
    // higher base_score wins, ties break in favor of fewer armed spikes ahead.
    assert!(should_replace_orbit_visited(None, -100, 3));
    assert!(should_replace_orbit_visited(Some((-100, 3)), -100, 1));
    assert!(!should_replace_orbit_visited(Some((-100, 1)), -100, 2));
    assert!(should_replace_orbit_visited(Some((-100, 1)), -99, 4));
    assert!(!should_replace_orbit_visited(Some((-100, 3)), -120, 1));
    // Negative coordinates around 0 must not fold into the same cell as positive ones.
    assert_ne!(
        orbit_visited_key(-1, 0, 0, 0, 0),
        orbit_visited_key(1, 0, 0, 0, 0),
    );
}

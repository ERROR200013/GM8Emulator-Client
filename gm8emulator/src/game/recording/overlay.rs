use crate::{
    asset::sprite::{Collider, Sprite},
    client_settings::{tr, Language, VisualColors},
    game::{
        recording::replay_settings::{HitboxShapeMode, ObjectOverride, ReplaySettings, TrajectoryMode},
        Game, GetAsset,
    },
    gml,
    instance::Instance,
    math::Real,
};
use imgui::ImColor32;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HitboxCategory {
    Ignore,
    Player,
    Hazard,
    Solid,
    Trigger,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct TrajectoryPoint {
    pub room_id: i32,
    pub x: f32,
    pub y: f32,
    pub is_action_frame: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PredictedBulletStep {
    pub step_offset: usize,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct PredictedBulletTrack {
    #[allow(dead_code)]
    pub inst_id: i32,
    pub room_id: i32,
    pub spawned_in_future: bool,
    pub points: Vec<PredictedBulletStep>,
}

const MAX_EXACT_GRID_DIM: i32 = 192;
const MAX_EXACT_GRID_CACHE: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ExactGridKey {
    sprite_idx: i32,
    coll_idx: usize,
    sprite_revision: u64,
    origin_x: i32,
    origin_y: i32,
    xscale_bits: u64,
    yscale_bits: u64,
    angle_bits: u64,
    dx_min: i32,
    dy_min: i32,
    dx_max: i32,
    dy_max: i32,
}

pub struct ExactGridMesh {
    pub border_rects: Vec<[i32; 4]>,
    pub interior_rects: Vec<[i32; 4]>,
}

struct ColliderMesh {
    fill_rects: Vec<[f32; 4]>,
    outline_segs: Vec<([f32; 2], [f32; 2])>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct TrajectoryCacheKey {
    source_tag: u8,
    room_id: i32,
    traj_version: u64,
    traj_len: usize,
    current_frame: usize,
    mode_tag: u8,
    win_past: usize,
    win_future: usize,
    low_end_mode: bool,
}

#[derive(Clone, Debug)]
struct CachedTrajectoryRun {
    bounds: [f32; 4], // [min_x, min_y, max_x, max_y]
    pts: Vec<[f32; 2]>,
}

#[derive(Default)]
pub struct TrajectoryRenderCache {
    key: Option<TrajectoryCacheKey>,
    past_runs: Vec<CachedTrajectoryRun>,
    future_runs: Vec<CachedTrajectoryRun>,
    action_past: Vec<[f32; 2]>,
    action_future: Vec<[f32; 2]>,
    dots_past: Vec<[f32; 2]>,
    dots_future: Vec<[f32; 2]>,
    current_pt: Option<[f32; 2]>,
}

impl TrajectoryRenderCache {
    fn update_if_needed(
        &mut self,
        source_tag: u8,
        room_id: i32,
        traj_version: u64,
        current_frame: usize,
        trajectory_mode: TrajectoryMode,
        window_past: usize,
        window_future: usize,
        low_end_mode: bool,
        trajectory: &[Option<TrajectoryPoint>],
    ) {
        let total = trajectory.len();
        let mode_tag = match trajectory_mode {
            TrajectoryMode::FullRoom => 0,
            TrajectoryMode::Window => 1,
        };
        let key = TrajectoryCacheKey {
            source_tag,
            room_id,
            traj_version,
            traj_len: total,
            current_frame,
            mode_tag,
            win_past: if mode_tag == 1 { window_past } else { 0 },
            win_future: if mode_tag == 1 { window_future } else { 0 },
            low_end_mode,
        };
        if self.key.as_ref() == Some(&key) {
            return;
        }

        let (win_start, win_end) = match trajectory_mode {
            TrajectoryMode::FullRoom => (0usize, total),
            TrajectoryMode::Window => {
                let s = current_frame.saturating_sub(window_past);
                let e = (current_frame + window_future + 1).min(total);
                (s, e)
            },
        };

        let cur = current_frame.min(total);
        if win_start < cur {
            let (runs, actions, dots) =
                build_trajectory_span_cache(trajectory, room_id, win_start..(cur + 1).min(win_end), low_end_mode);
            self.past_runs = runs;
            self.action_past = actions;
            self.dots_past = dots;
        } else {
            self.past_runs.clear();
            self.action_past.clear();
            self.dots_past.clear();
        }

        if cur < win_end {
            let (runs, actions, dots) = build_trajectory_span_cache(trajectory, room_id, cur..win_end, low_end_mode);
            self.future_runs = runs;
            self.action_future = actions;
            self.dots_future = dots;
        } else {
            self.future_runs.clear();
            self.action_future.clear();
            self.dots_future.clear();
        }

        self.current_pt = trajectory
            .get(cur)
            .and_then(|o| *o)
            .filter(|pt| pt.room_id == room_id)
            .map(|pt| [pt.x, pt.y]);

        self.key = Some(key);
    }
}

pub struct ColliderMeshCache {
    meshes: HashMap<(i32, usize, u64), ColliderMesh>,
    exact_meshes: HashMap<ExactGridKey, ExactGridMesh>,
    pub trajectory_cache: TrajectoryRenderCache,
}

impl ColliderMeshCache {
    pub fn new() -> Self {
        Self {
            meshes: HashMap::new(),
            exact_meshes: HashMap::new(),
            trajectory_cache: TrajectoryRenderCache::default(),
        }
    }

    fn get_or_build(&mut self, sprite_idx: i32, coll_idx: usize, sprite_revision: u64, collider: &Collider) -> &ColliderMesh {
        let key = (sprite_idx, coll_idx, sprite_revision);
        if !self.meshes.contains_key(&key) {
            if self.meshes.len() >= MAX_EXACT_GRID_CACHE {
                self.meshes.clear();
            }
            self.meshes.insert(key, build_collider_mesh(collider));
        }
        &self.meshes[&key]
    }

    fn get_or_build_exact(
        &mut self,
        sprite_idx: i32,
        coll_idx: usize,
        sprite: &Sprite,
        collider: &Collider,
        xscale: Real,
        yscale: Real,
        angle_deg: Real,
        dx_bounds: [i32; 4],
    ) -> &ExactGridMesh {
        let norm_bits = |r: Real| -> u64 {
            let v = r.into_inner();
            if v == 0.0 {
                0.0f64.to_bits()
            } else {
                v.to_bits()
            }
        };
        let key = ExactGridKey {
            sprite_idx,
            coll_idx,
            sprite_revision: sprite.revision,
            origin_x: sprite.origin_x,
            origin_y: sprite.origin_y,
            xscale_bits: norm_bits(xscale),
            yscale_bits: norm_bits(yscale),
            angle_bits: norm_bits(angle_deg),
            dx_min: dx_bounds[0],
            dy_min: dx_bounds[1],
            dx_max: dx_bounds[2],
            dy_max: dx_bounds[3],
        };
        if !self.exact_meshes.contains_key(&key) {
            if self.exact_meshes.len() >= MAX_EXACT_GRID_CACHE {
                self.exact_meshes.clear();
            }
            let mesh = build_exact_gm8_grid_mesh(collider, sprite.origin_x, sprite.origin_y, xscale, yscale, angle_deg, dx_bounds);
            self.exact_meshes.insert(key, mesh);
        }
        &self.exact_meshes[&key]
    }
}

fn merge_bool_grid_rects(grid: &[bool], gw: usize, gh: usize, dx_min: i32, dy_min: i32) -> Vec<[i32; 4]> {
    let mut active_runs: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut rects: Vec<[i32; 4]> = Vec::new();

    for gy in 0..gh {
        let mut row_runs: Vec<(usize, usize)> = Vec::new();
        let mut gx = 0;
        while gx < gw {
            if grid[gy * gw + gx] {
                let start = gx;
                while gx < gw && grid[gy * gw + gx] {
                    gx += 1;
                }
                row_runs.push((start, gx));
            } else {
                gx += 1;
            }
        }

        let mut next_active: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(row_runs.len());
        for (rx0, rx1) in row_runs {
            if let Some(pos) = active_runs.iter().position(|r| r.0 == rx0 && r.1 == rx1) {
                let mut r = active_runs.swap_remove(pos);
                r.3 = gy + 1;
                next_active.push(r);
            } else {
                next_active.push((rx0, rx1, gy, gy + 1));
            }
        }
        for (gx0, gx1, gy0, gy1) in active_runs.drain(..) {
            rects.push([
                dx_min + gx0 as i32,
                dy_min + gy0 as i32,
                dx_min + gx1 as i32,
                dy_min + gy1 as i32,
            ]);
        }
        active_runs = next_active;
    }
    for (gx0, gx1, gy0, gy1) in active_runs {
        rects.push([
            dx_min + gx0 as i32,
            dy_min + gy0 as i32,
            dx_min + gx1 as i32,
            dy_min + gy1 as i32,
        ]);
    }
    rects
}

/// Evaluates GM8's exact `Collider::check_collision_point_precise` across integer room pixel offsets
/// `[dx_min..=dx_max] x [dy_min..=dy_max]` relative to `(inst.x.round(), inst.y.round())` and splits
/// the colliding pixels into disjoint 1-pixel border and interior merged rectangles.
pub fn build_exact_gm8_grid_mesh(
    collider: &Collider,
    origin_x: i32,
    origin_y: i32,
    xscale: Real,
    yscale: Real,
    angle_deg: Real,
    dx_bounds: [i32; 4],
) -> ExactGridMesh {
    let [dx_min, dy_min, dx_max, dy_max] = dx_bounds;
    if dx_min > dx_max || dy_min > dy_max {
        return ExactGridMesh {
            border_rects: Vec::new(),
            interior_rects: Vec::new(),
        };
    }
    let bw = (dx_max - dx_min + 1) as usize;
    let bh = (dy_max - dy_min + 1) as usize;
    let angle = angle_deg.to_radians();
    let sin_a = angle.sin().into_inner();
    let cos_a = angle.cos().into_inner();

    let mut solid = vec![false; bw * bh];
    for cy in 0..bh {
        let dy = dy_min + cy as i32;
        let row = cy * bw;
        for cx in 0..bw {
            let dx = dx_min + cx as i32;
            solid[row + cx] = collider.check_collision_point_precise(
                dx,
                dy,
                0,
                0,
                origin_x,
                origin_y,
                xscale,
                yscale,
                sin_a,
                cos_a,
            );
        }
    }

    let is_solid = |cx: usize, cy: usize| -> bool { solid[cy * bw + cx] };
    let mut border_grid = vec![false; bw * bh];
    let mut interior_grid = vec![false; bw * bh];
    for cy in 0..bh {
        let row = cy * bw;
        for cx in 0..bw {
            if !is_solid(cx, cy) {
                continue;
            }
            let is_edge = cx == 0
                || cy == 0
                || cx + 1 == bw
                || cy + 1 == bh
                || !is_solid(cx - 1, cy)
                || !is_solid(cx + 1, cy)
                || !is_solid(cx, cy - 1)
                || !is_solid(cx, cy + 1);
            if is_edge {
                border_grid[row + cx] = true;
            } else {
                interior_grid[row + cx] = true;
            }
        }
    }

    ExactGridMesh {
        border_rects: merge_bool_grid_rects(&border_grid, bw, bh, dx_min, dy_min),
        interior_rects: merge_bool_grid_rects(&interior_grid, bw, bh, dx_min, dy_min),
    }
}

fn build_collider_mesh(collider: &Collider) -> ColliderMesh {
    let w = collider.width as usize;
    let h = collider.height as usize;
    if w == 0 || h == 0 || collider.data.len() < w * h || collider.bbox_left > collider.bbox_right || collider.bbox_top > collider.bbox_bottom {
        return ColliderMesh { fill_rects: Vec::new(), outline_segs: Vec::new() };
    }

    let min_x = (collider.bbox_left as usize).min(w - 1);
    let max_x = (collider.bbox_right as usize).min(w - 1);
    let min_y = (collider.bbox_top as usize).min(h - 1);
    let max_y = (collider.bbox_bottom as usize).min(h - 1);
    if min_x > max_x || min_y > max_y {
        return ColliderMesh { fill_rects: Vec::new(), outline_segs: Vec::new() };
    }

    let span_w = max_x - min_x + 1;
    let span_h = max_y - min_y + 1;
    let step = (span_w.max(span_h) / 64).max(1);

    let gw = (span_w + step - 1) / step;
    let gh = (span_h + step - 1) / step;
    let mut grid = vec![false; gw * gh];

    for gy in 0..gh {
        let py0 = min_y + gy * step;
        let py1 = (py0 + step).min(max_y + 1);
        for gx in 0..gw {
            let px0 = min_x + gx * step;
            let px1 = (px0 + step).min(max_x + 1);
            let mut hit = false;
            'cell: for py in py0..py1 {
                let row = py * w;
                for px in px0..px1 {
                    if collider.data[row + px] {
                        hit = true;
                        break 'cell;
                    }
                }
            }
            grid[gy * gw + gx] = hit;
        }
    }

    // Build merged fill rectangles via per-row RLE + vertical merging
    let mut active_runs: Vec<(usize, usize, usize, usize)> = Vec::new(); // (gx0, gx1, gy0, gy1)
    let mut fill_rects: Vec<[f32; 4]> = Vec::new();

    for gy in 0..gh {
        let mut row_runs: Vec<(usize, usize)> = Vec::new();
        let mut gx = 0;
        while gx < gw {
            if grid[gy * gw + gx] {
                let start = gx;
                while gx < gw && grid[gy * gw + gx] {
                    gx += 1;
                }
                row_runs.push((start, gx));
            } else {
                gx += 1;
            }
        }

        let mut next_active: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(row_runs.len());
        for (rx0, rx1) in row_runs {
            if let Some(pos) = active_runs.iter().position(|r| r.0 == rx0 && r.1 == rx1) {
                let mut r = active_runs.swap_remove(pos);
                r.3 = gy + 1;
                next_active.push(r);
            } else {
                next_active.push((rx0, rx1, gy, gy + 1));
            }
        }
        for (gx0, gx1, gy0, gy1) in active_runs.drain(..) {
            fill_rects.push([
                (min_x + gx0 * step) as f32,
                (min_y + gy0 * step) as f32,
                ((min_x + gx1 * step).min(max_x + 1)) as f32,
                ((min_y + gy1 * step).min(max_y + 1)) as f32,
            ]);
        }
        active_runs = next_active;
    }
    for (gx0, gx1, gy0, gy1) in active_runs {
        fill_rects.push([
            (min_x + gx0 * step) as f32,
            (min_y + gy0 * step) as f32,
            ((min_x + gx1 * step).min(max_x + 1)) as f32,
            ((min_y + gy1 * step).min(max_y + 1)) as f32,
        ]);
    }

    // Build merged boundary segments
    let is_solid = |gx: isize, gy: isize| -> bool {
        if gx < 0 || gy < 0 || gx >= gw as isize || gy >= gh as isize {
            false
        } else {
            grid[gy as usize * gw + gx as usize]
        }
    };

    let mut outline_segs: Vec<([f32; 2], [f32; 2])> = Vec::new();
    // Horizontal edges (top & bottom of cells)
    for gy in 0..=gh {
        let py = ((min_y + gy * step).min(max_y + 1)) as f32;
        for top_face in [true, false] {
            let mut run_start: Option<usize> = None;
            for gx in 0..=gw {
                let edge_here = if gx < gw {
                    let cur = is_solid(gx as isize, gy as isize);
                    let prev = is_solid(gx as isize, gy as isize - 1);
                    if top_face {
                        cur && !prev
                    } else {
                        !cur && prev
                    }
                } else {
                    false
                };
                if edge_here {
                    if run_start.is_none() {
                        run_start = Some(gx);
                    }
                } else if let Some(sx) = run_start.take() {
                    let x0 = (min_x + sx * step) as f32;
                    let x1 = ((min_x + gx * step).min(max_x + 1)) as f32;
                    outline_segs.push(([x0, py], [x1, py]));
                }
            }
        }
    }
    // Vertical edges (left & right of cells)
    for gx in 0..=gw {
        let px = ((min_x + gx * step).min(max_x + 1)) as f32;
        for left_face in [true, false] {
            let mut run_start: Option<usize> = None;
            for gy in 0..=gh {
                let edge_here = if gy < gh {
                    let cur = is_solid(gx as isize, gy as isize);
                    let prev = is_solid(gx as isize - 1, gy as isize);
                    if left_face {
                        cur && !prev
                    } else {
                        !cur && prev
                    }
                } else {
                    false
                };
                if edge_here {
                    if run_start.is_none() {
                        run_start = Some(gy);
                    }
                } else if let Some(sy) = run_start.take() {
                    let y0 = (min_y + sy * step) as f32;
                    let y1 = ((min_y + gy * step).min(max_y + 1)) as f32;
                    outline_segs.push(([px, y0], [px, y1]));
                }
            }
        }
    }

    ColliderMesh { fill_rects, outline_segs }
}

pub struct ObjectClassifier {
    categories: Vec<HitboxCategory>,
    explicit_ignore: Vec<bool>,
    object_names: Vec<String>,
    primary_player: Option<i32>,
    auto_player_mask_sprite: Option<i32>,
    cached_revision: u64,
    cached_obj_count: usize,
    cached_source_tag: u8,
}

impl ObjectClassifier {
    pub fn new() -> Self {
        Self {
            categories: Vec::new(),
            explicit_ignore: Vec::new(),
            object_names: Vec::new(),
            primary_player: None,
            auto_player_mask_sprite: None,
            cached_revision: 0,
            cached_obj_count: usize::MAX,
            cached_source_tag: 0,
        }
    }

    pub fn ensure_classified(&mut self, game: &Game, settings: &ReplaySettings) {
        self.ensure_classified_with(
            game,
            settings.player_object_override,
            &settings.object_overrides,
            settings.revision,
            1,
        );
    }

    pub fn ensure_classified_with(
        &mut self,
        game: &Game,
        player_object_override: Option<i32>,
        object_overrides: &HashMap<String, ObjectOverride>,
        revision: u64,
        source_tag: u8,
    ) {
        if self.cached_source_tag == source_tag
            && self.cached_revision == revision
            && self.cached_obj_count == game.assets.objects.len()
        {
            return;
        }
        self.reclassify_with(game, player_object_override, object_overrides, revision, source_tag);
    }

    pub fn primary_player_id(&self) -> Option<i32> {
        self.primary_player
    }

    pub fn auto_player_mask_sprite(&self) -> Option<i32> {
        self.auto_player_mask_sprite
    }

    pub fn category_of(&self, object_index: i32) -> HitboxCategory {
        if object_index < 0 {
            return HitboxCategory::Ignore;
        }
        self.categories.get(object_index as usize).copied().unwrap_or(HitboxCategory::Ignore)
    }

    pub fn is_explicitly_ignored(&self, object_index: i32) -> bool {
        if object_index < 0 {
            return false;
        }
        self.explicit_ignore.get(object_index as usize).copied().unwrap_or(false)
    }

    pub fn object_name(&self, object_index: i32) -> Option<&str> {
        if object_index < 0 {
            return None;
        }
        self.object_names.get(object_index as usize).map(String::as_str).filter(|s| !s.is_empty())
    }

    #[allow(dead_code)]
    pub fn reclassify(&mut self, game: &Game, settings: &ReplaySettings) {
        self.reclassify_with(
            game,
            settings.player_object_override,
            &settings.object_overrides,
            settings.revision,
            1,
        );
    }

    pub fn reclassify_with(
        &mut self,
        game: &Game,
        player_object_override: Option<i32>,
        object_overrides: &HashMap<String, ObjectOverride>,
        revision: u64,
        source_tag: u8,
    ) {
        self.cached_revision = revision;
        self.cached_obj_count = game.assets.objects.len();
        self.cached_source_tag = source_tag;

        let obj_count = game.assets.objects.len();
        let names: Vec<String> = game
            .assets
            .objects
            .iter()
            .map(|o| {
                o.as_ref()
                    .map(|obj| obj.name.decode(game.encoding).replace('\0', "").to_ascii_lowercase())
                    .unwrap_or_default()
            })
            .collect();
        let raw_names: Vec<String> = game
            .assets
            .objects
            .iter()
            .map(|o| {
                o.as_ref()
                    .map(|obj| obj.name.decode(game.encoding).replace('\0', ""))
                    .unwrap_or_default()
            })
            .collect();

        // 1. Identify player objects
        let mut is_player = vec![false; obj_count];
        let mut best_player: Option<(i32, i32)> = None;

        if let Some(pid) = player_object_override {
            if let Some(obj) = game.assets.objects.get_asset(pid) {
                best_player = Some((pid, 10_000));
                if let Some(slot) = is_player.get_mut(pid as usize) {
                    *slot = true;
                }
                for &child in obj.children.borrow().iter() {
                    if let Some(slot) = is_player.get_mut(child as usize) {
                        *slot = true;
                    }
                }
            }
        }

        if best_player.is_none() {
            for (idx, obj_opt) in game.assets.objects.iter().enumerate() {
                if obj_opt.is_none() {
                    continue;
                }
                let name = &names[idx];
                if let Some(ObjectOverride::Player) = object_overrides.get(&raw_names[idx]) {
                    is_player[idx] = true;
                    if best_player.is_none() {
                        best_player = Some((idx as i32, 9_000));
                    }
                    continue;
                }
                let score = score_player_name(name);
                if score > 0 {
                    is_player[idx] = true;
                    if best_player.map(|(_, s)| score > s).unwrap_or(true) {
                        best_player = Some((idx as i32, score));
                    }
                }
            }
        }

        // Propagate player to children of identified player base
        if let Some((pid, _)) = best_player {
            if let Some(obj) = game.assets.objects.get_asset(pid) {
                for &child in obj.children.borrow().iter() {
                    if let Some(slot) = is_player.get_mut(child as usize) {
                        if !is_player_disqualified_name(&names[child as usize]) {
                            *slot = true;
                        }
                    }
                }
            }
        }

        // Fallback via view follow_target or keyboard-controlled non-solid sprite object
        if best_player.is_none() {
            for view in &game.room.views {
                if view.visible && view.follow_target >= 0 && view.follow_target < obj_count as i32 {
                    let idx = view.follow_target as usize;
                    if !is_player_disqualified_name(&names[idx]) {
                        is_player[idx] = true;
                        best_player = Some((idx as i32, 100));
                        break;
                    }
                }
            }
        }
        if best_player.is_none() {
            for (idx, obj_opt) in game.assets.objects.iter().enumerate() {
                let Some(obj) = obj_opt else { continue };
                if obj.solid || obj.sprite_index < 0 {
                    continue;
                }
                let has_move_key = [gml::ev::KEYBOARD, gml::ev::KEYPRESS].iter().any(|&ev| {
                    [37u32, 39, 16, 90, 65, 68].iter().any(|k| obj.events[ev].contains_key(k))
                });
                if has_move_key && !is_player_disqualified_name(&names[idx]) {
                    is_player[idx] = true;
                    best_player = Some((idx as i32, 50));
                    break;
                }
            }
        }

        self.primary_player = best_player.map(|(id, _)| id);

        // 2. Gather objects that have a collision event with any player object
        let mut collides_with_player = vec![false; obj_count];
        for (target_key, holder_rc) in game.event_holders[gml::ev::COLLISION].iter() {
            let target_id = *target_key as i32;
            let holders = holder_rc.borrow();
            let target_is_player = usize::try_from(target_id).ok().and_then(|u| is_player.get(u)).copied().unwrap_or(false);
            let any_holder_is_player = holders
                .iter()
                .any(|&h| usize::try_from(h).ok().and_then(|u| is_player.get(u)).copied().unwrap_or(false));

            if target_is_player {
                for &h in holders.iter() {
                    if let Ok(u) = usize::try_from(h) {
                        if u < obj_count {
                            collides_with_player[u] = true;
                        }
                    }
                }
            }
            if any_holder_is_player {
                if let Ok(u) = usize::try_from(target_id) {
                    if u < obj_count {
                        collides_with_player[u] = true;
                    }
                }
            }
        }

        // Cultured 2's bottle collision restores djump. Restrict the exception
        // to this object set so other games can still have dangerous bottles.
        let fire_pickup = ["objfireflower", "objqblock", "objdeathblock", "objiceblock"]
            .iter().all(|wanted| names.iter().any(|name| name == wanted));
        let cultured_bottles = names.iter().any(|n| n == "o_hellblock")
            && names.iter().any(|n| n == "bifftrigger");

        // 3. Classify every object
        self.categories.clear();
        self.explicit_ignore.clear();
        self.categories.reserve(obj_count);
        self.explicit_ignore.reserve(obj_count);
        for (idx, obj_opt) in game.assets.objects.iter().enumerate() {
            let Some(obj) = obj_opt else {
                self.categories.push(HitboxCategory::Ignore);
                self.explicit_ignore.push(true);
                continue;
            };

            if let Some(ovr) = object_overrides.get(&raw_names[idx]) {
                let (cat, exp_ign) = match ovr {
                    ObjectOverride::Player => (HitboxCategory::Player, false),
                    ObjectOverride::Hazard => (HitboxCategory::Hazard, false),
                    ObjectOverride::Solid => (HitboxCategory::Solid, false),
                    ObjectOverride::Trigger => (HitboxCategory::Trigger, false),
                    ObjectOverride::Ignore => (HitboxCategory::Ignore, true),
                };
                self.categories.push(cat);
                self.explicit_ignore.push(exp_ign);
                continue;
            }

            if is_player[idx] {
                self.categories.push(HitboxCategory::Player);
                self.explicit_ignore.push(false);
                continue;
            }

            let name = &names[idx];
            let has_trigger_event = !obj.events[gml::ev::TRIGGER].is_empty();
            let name_is_explicit_trigger = name.contains("trigger") || name.contains("trg");
            if has_trigger_event || (name_is_explicit_trigger && !name.contains("killer")) {
                self.categories.push(HitboxCategory::Trigger);
                self.explicit_ignore.push(false);
                continue;
            }

            if is_ignored_name(name) {
                self.categories.push(HitboxCategory::Ignore);
                self.explicit_ignore.push(false);
                continue;
            }

            let parent_is_hazard = obj.parents.borrow().iter().any(|&p| {
                // OpenGMK's identity set includes the object itself. Checking
                // self here made any projectile named "bullet" its own supposed
                // hazardous parent, even without any player collision events.
                if p==idx as i32{return false;}
                usize::try_from(p)
                    .ok()
                    .and_then(|u| names.get(u))
                    .map(|pn| is_hazard_name(pn))
                    .unwrap_or(false)
            });

            let is_player_proj = is_player_projectile_name(name) && !collides_with_player[idx] && !parent_is_hazard;
            if is_player_proj {
                self.categories.push(HitboxCategory::Other);
                self.explicit_ignore.push(false);
                continue;
            }

            if fire_pickup && name == "objfireflower" && !parent_is_hazard {
                self.categories.push(HitboxCategory::Other);
                self.explicit_ignore.push(false);
                continue;
            }

            if cultured_bottles && name == "o_bottle" && !obj.solid && !parent_is_hazard {
                self.categories.push(HitboxCategory::Trigger);
                self.explicit_ignore.push(false);
                continue;
            }

            if parent_is_hazard
                || is_hazard_name(name)
                || (collides_with_player[idx]
                    && !obj.solid
                    && obj.visible
                    && !is_benign_collider_name(name)
                    && !is_trigger_name(name))
            {
                self.categories.push(HitboxCategory::Hazard);
                self.explicit_ignore.push(false);
                continue;
            }

            if !obj.solid && (is_trigger_name(name) || (collides_with_player[idx] && !obj.visible)) {
                self.categories.push(HitboxCategory::Trigger);
                self.explicit_ignore.push(false);
                continue;
            }

            if obj.solid || is_solid_name(name) {
                self.categories.push(HitboxCategory::Solid);
                self.explicit_ignore.push(false);
                continue;
            }

            if obj.sprite_index >= 0 || obj.mask_index >= 0 {
                self.categories.push(HitboxCategory::Other);
                self.explicit_ignore.push(false);
            } else {
                self.categories.push(HitboxCategory::Ignore);
                self.explicit_ignore.push(true);
            }
        }

        // 4. Identify canonical player collision mask sprite (e.g. maskPlayer)
        let mut best_mask: Option<(i32, i32)> = None;
        if let Some(pid) = self.primary_player {
            if let Some(obj) = game.assets.objects.get_asset(pid) {
                if obj.mask_index >= 0 && game.assets.sprites.get_asset(obj.mask_index).is_some() {
                    best_mask = Some((obj.mask_index, 1200));
                }
            }
        }
        if best_mask.is_none() {
            for (idx, spr_opt) in game.assets.sprites.iter().enumerate() {
                let Some(spr) = spr_opt else { continue };
                if spr.width == 0 || spr.height == 0 {
                    continue;
                }
                let name = spr.name.decode(game.encoding).replace('\0', "");
                let score = score_player_mask_sprite_name(&name);
                if score > 0 && best_mask.map(|(_, s)| score > s).unwrap_or(true) {
                    best_mask = Some((idx as i32, score));
                }
            }
        }
        self.auto_player_mask_sprite = best_mask.map(|(id, _)| id);
        self.object_names = raw_names;
    }
}

pub fn score_player_mask_sprite_name(name: &str) -> i32 {
    let lower = name.to_ascii_lowercase();
    const DISQUALIFY: &[&str] = &[
        "flip", "crouch", "slide", "vine", "bullet", "shot", "killer", "boss", "block", "blood", "gib", "bow",
        "gun", "cape", "idle", "run", "jump", "fall", "dead",
    ];
    if DISQUALIFY.iter().any(|kw| lower.contains(kw)) {
        return 0;
    }
    const EXACT: &[(&str, i32)] = &[
        ("maskplayer", 1000),
        ("splayermask", 1000),
        ("sprplayermask", 1000),
        ("mask_player", 1000),
        ("s_player_mask", 1000),
        ("spr_player_mask", 1000),
        ("playermask", 1000),
        ("mskplayer", 1000),
        ("msk_player", 1000),
        ("maskkid", 950),
        ("skidmask", 950),
        ("sprkidmask", 950),
        ("msk_kid", 950),
    ];
    for &(pat, sc) in EXACT {
        if lower == pat {
            return sc;
        }
    }
    if lower.contains("mask") && (lower.contains("player") || lower.contains("kid")) {
        700
    } else {
        0
    }
}

pub fn resolve_player_mask_sprite(
    game: &Game,
    inst: &Instance,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
) -> i32 {
    if let Some(ovr) = player_mask_override {
        if ovr >= 0 && game.assets.sprites.get_asset(ovr).is_some() {
            return ovr;
        }
        if ovr == -2 {
            let m = inst.mask_index.get();
            return if m >= 0 { m } else { inst.sprite_index.get() };
        }
    }
    let m = inst.mask_index.get();
    if m >= 0 {
        return m;
    }
    let lcm = inst.last_collision_mask.get();
    if lcm >= 0 && game.assets.sprites.get_asset(lcm).is_some() {
        return lcm;
    }
    if let Some(auto_mp) = classifier.auto_player_mask_sprite() {
        return auto_mp;
    }
    inst.sprite_index.get()
}

pub fn preview_player_mask_name(
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: Option<i32>,
) -> Option<(i32, String, u32, u32)> {
    let spr_info = |sid: i32| -> Option<(i32, String, u32, u32)> {
        if sid < 0 {
            return None;
        }
        let spr = game.assets.sprites.get_asset(sid)?;
        let name = spr.name.decode(game.encoding).replace('\0', "");
        Some((sid, name, spr.width, spr.height))
    };
    if let Some(ovr) = player_mask_override {
        if ovr >= 0 {
            return spr_info(ovr);
        }
    }
    let primary_id = classifier.primary_player_id();
    let mut fallback: Option<&Instance> = None;
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let obj_id = inst.object_index.get();
        if Some(obj_id) == primary_id {
            let sid = resolve_player_mask_sprite(game, inst, classifier, player_mask_override);
            return spr_info(sid);
        }
        if fallback.is_none() && classifier.category_of(obj_id) == HitboxCategory::Player {
            fallback = Some(inst);
        }
    }
    if let Some(inst) = fallback {
        let sid = resolve_player_mask_sprite(game, inst, classifier, player_mask_override);
        return spr_info(sid);
    }
    if player_mask_override != Some(-2) {
        if let Some(pid) = primary_id {
            if let Some(obj) = game.assets.objects.get_asset(pid) {
                if let Some(info) = spr_info(obj.mask_index) {
                    return Some(info);
                }
            }
        }
        if let Some(auto_mp) = classifier.auto_player_mask_sprite() {
            return spr_info(auto_mp);
        }
        if let Some(pid) = primary_id {
            if let Some(obj) = game.assets.objects.get_asset(pid) {
                return spr_info(obj.sprite_index);
            }
        }
    }
    None
}

pub fn draw_player_mask_combo(
    frame: &imgui::Ui,
    lang: Language,
    combo_suffix: &str,
    game: &Game,
    classifier: &ObjectClassifier,
    player_mask_override: &mut Option<i32>,
) -> bool {
    let mut changed = false;
    let auto_lbl = tr(lang, "Auto (maskPlayer)", "Авто (maskPlayer)");
    let inst_lbl = tr(lang, "Instance Sprite / Mask", "Спрайт / маска объекта");
    let preview = match *player_mask_override {
        None => match preview_player_mask_name(game, classifier, None) {
            Some((_, name, w, h)) => format!("{} ({} {}x{})", tr(lang, "Auto", "Авто"), name, w, h),
            None => auto_lbl.to_owned(),
        },
        Some(-2) => inst_lbl.to_owned(),
        Some(id) => game
            .assets
            .sprites
            .get_asset(id)
            .map(|s| format!("{} ({}x{}, #{})", s.name.decode(game.encoding).replace('\0', ""), s.width, s.height, id))
            .unwrap_or_else(|| format!("Sprite {}", id)),
    };

    if let Some(_cb) = frame.begin_combo(
        format!("{}##pmask_{}", tr(lang, "Player Mask", "Маска игрока"), combo_suffix),
        &preview,
    ) {
        if frame
            .selectable_config(format!("{}##pmask_auto_{}", auto_lbl, combo_suffix))
            .selected(player_mask_override.is_none())
            .build()
        {
            *player_mask_override = None;
            changed = true;
        }
        if frame
            .selectable_config(format!("{}##pmask_inst_{}", inst_lbl, combo_suffix))
            .selected(*player_mask_override == Some(-2))
            .build()
        {
            *player_mask_override = Some(-2);
            changed = true;
        }

        let mut priority: Vec<(i32, i32, String, u32, u32)> = Vec::new();
        let mut others: Vec<(i32, String, u32, u32)> = Vec::new();
        for (idx, spr_opt) in game.assets.sprites.iter().enumerate() {
            let Some(spr) = spr_opt else { continue };
            if spr.width == 0 || spr.height == 0 {
                continue;
            }
            let sid = idx as i32;
            let name = spr.name.decode(game.encoding).replace('\0', "");
            let lower = name.to_ascii_lowercase();
            let pscore = score_player_mask_sprite_name(&name);
            if pscore > 0 || lower.contains("mask") || lower.contains("player") || lower.contains("kid") {
                priority.push((pscore, sid, name, spr.width, spr.height));
            } else {
                others.push((sid, name, spr.width, spr.height));
            }
        }
        priority.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        if !priority.is_empty() {
            frame.separator();
            for (_, sid, name, w, h) in priority {
                let label = format!("{} ({}x{}, #{})###pmask_{}_{}", name, w, h, sid, combo_suffix, sid);
                if frame
                    .selectable_config(&label)
                    .selected(*player_mask_override == Some(sid))
                    .build()
                {
                    *player_mask_override = Some(sid);
                    changed = true;
                }
            }
        }
        if !others.is_empty() {
            frame.separator();
            for (sid, name, w, h) in others {
                let label = format!("{} ({}x{}, #{})###pmask_{}_{}", name, w, h, sid, combo_suffix, sid);
                if frame
                    .selectable_config(&label)
                    .selected(*player_mask_override == Some(sid))
                    .build()
                {
                    *player_mask_override = Some(sid);
                    changed = true;
                }
            }
        }
    }
    changed
}

pub fn score_player_name(name: &str) -> i32 {
    let lower = name.to_ascii_lowercase();
    if is_player_disqualified_name(&lower) {
        return 0;
    }
    let exact = [
        ("player", 1000),
        ("obj_player", 1000),
        ("objplayer", 1000),
        ("o_player", 1000),
        ("oplayer", 1000),
        ("kid", 900),
        ("obj_kid", 900),
        ("objkid", 900),
        ("thekid", 900),
        ("dotkid", 880),
        ("boshy", 850),
        ("hero", 800),
    ];
    for (pat, sc) in exact {
        if lower == pat {
            return sc;
        }
    }
    if lower.contains("player") {
        500
    } else if lower.contains("kid") && !lower.contains("skid") {
        300
    } else {
        0
    }
}

fn is_player_disqualified_name(name: &str) -> bool {
    const DISQUALIFY: &[&str] = &[
        "killer", "bullet", "shot", "shoot", "blood", "gib", "dead", "death", "gameover", "start", "spawn", "bow",
        "gun", "trail", "shadow", "menu", "select", "hud", "particle", "emitter", "save", "warp", "trigger", "mask",
        "camera", "view", "controller", "control", "manager",
    ];
    let lower = name.to_ascii_lowercase();
    DISQUALIFY.iter().any(|kw| lower.contains(kw))
}

fn is_ignored_name(name: &str) -> bool {
    const IGNORED: &[&str] = &[
        "controller", "control", "world", "manager", "camera", "blood", "gib", "particle", "smoke", "dust", "spark",
        "debris", "text", "hud", "ui_", "bgm", "music", "sound", "audio", "fade", "shadow", "trail",
    ];
    let lower = name.to_ascii_lowercase();
    IGNORED.iter().any(|kw| lower.contains(kw))
}

pub fn is_jump_refresher_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("killer")
        || lower.contains("spike")
        || lower.contains("boss")
        || lower.contains("controller")
        || lower.contains("spawner")
    {
        return false;
    }
    lower.contains("jumpreset")
        || lower.contains("jump_reset")
        || lower.contains("djumpreset")
        || lower.contains("djump_reset")
        || lower.contains("jumprefresh")
        || lower.contains("jump_refresh")
        || lower.contains("djumprefresh")
        || lower.contains("djump_refresh")
        || lower.contains("refreshblock")
        || lower.contains("refresh_block")
        || lower.contains("fruitrefresher")
        || lower.contains("fruit_refresher")
        || lower.contains("djumpitem")
        || lower.contains("djump_item")
        || lower.contains("refresher")
        || lower.contains("jumporb")
        || lower.contains("jump_orb")
        || lower.contains("djumporb")
        || lower.contains("djump_orb")
        || lower.contains("refreshorb")
        || lower.contains("refresh_orb")
        || lower.contains("doublejump")
        || lower.contains("double_jump")
        || (lower.contains("djump")
            && (lower.contains("reset")
                || lower.contains("refresh")
                || lower.contains("orb")
                || lower.contains("add")
                || lower.contains("gain")))
        || (lower.contains("jump") && lower.contains("crystal"))
}

pub fn is_hazard_name(name: &str) -> bool {
    if is_jump_refresher_name(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    // The triggered moving block is a GML solid platform, not a killing
    // "trap". Its collision carries the player; freezing it as a static
    // death region removes all possible landings after its alarm stops.
    // These self-expiring background particles have no player collisions.
    // Keep actual star shots, falling stars and enemy stars classified.
    if matches!(lower.as_str(),"decostarll"|"decostarl"|"decostarm"|"decostars"|"decostarss"){return false;}
    if lower == "movetrapblock" || lower == "bulletguarder" || lower.contains("bulletblock")
        || lower.contains("bullet_block")
        || lower.contains("bulletblocker")
        || lower.contains("shotblock")
        || lower.contains("shot_block")
        || lower.contains("saveblocker")
    {
        return false;
    }
    const HAZARDS: &[&str] = &[
        "killer", "cherry", "boss", "enemy", "hazard", "spike", "needle", "thorn", "saw", "blade", "laser", "beam",
        "proj", "missile", "rocket", "fireball", "flame", "lava", "explosion", "blast", "bomb", "knife", "kunai",
        "shuriken", "danmaku", "barrage", "atk", "attack", "hurt", "damage", "dmg", "danger", "trap", "bone", "blaster",
        "pellet", "fang", "claw", "lightning", "thunder", "shock", "poison", "acid", "bullet", "orb", "star", "shot",
        "skull", "apple", "fruit", "ghost", "bat", "skeleton", "turret", "cannon", "trap",
    ];
    // "warpStart" is an entrance, not a star projectile. Preserve other hazard terms.
    HAZARDS.iter().any(|kw| if *kw == "star" { lower.match_indices("star").any(|(i, _)| !lower[i+4..].starts_with('t')) } else { lower.contains(kw) })
}

fn is_player_projectile_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "bullet"
        || lower == "objbullet"
        || lower == "obj_bullet"
        || lower == "obullet"
        || lower.contains("playerbullet")
        || lower.contains("player_bullet")
        || lower.contains("playershot")
        || lower.contains("player_shot")
}

fn is_benign_collider_name(name: &str) -> bool {
    if is_jump_refresher_name(name) {
        return true;
    }
    const BENIGN: &[&str] = &[
        "save", "warp", "portal", "door", "sign", "npc", "item", "coin", "pickup", "refresher", "water", "gravity",
        "vine", "ladder", "platform", "trigger", "checkpoint", "goal", "clear", "switch", "button", "block", "wall",
        "floor", "ground", "slope", "ice", "conveyor", "walljump", "wall_jump", "booster", "elevator", "spring",
        "bounce", "triple", "dotfield", "nodot", "djump", "grav", "cath",
    ];
    let lower = name.to_ascii_lowercase();
    BENIGN.iter().any(|kw| lower.contains(kw))
}

pub fn is_trigger_name(name: &str) -> bool {
    if is_jump_refresher_name(name) {
        return true;
    }
    const TRIGGERS: &[&str] = &[
        "trigger",
        "trg",
        "trig",
        "checkpoint",
        "warp",
        "portal",
        "save",
        "switch",
        "refresher",
        "gravity",
    ];
    let lower = name.to_ascii_lowercase();
    TRIGGERS.iter().any(|kw| lower.contains(kw))
}

fn is_solid_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "bulletguarder" || lower.contains("bulletblock")
        || lower.contains("bullet_block")
        || lower.contains("bulletblocker")
        || lower.contains("shotblock")
        || lower.contains("shot_block")
        || lower.contains("saveblocker")
        || lower.contains("background")
        || lower.contains("foreground")
        || lower.contains("walljump")
        || lower.contains("wall_jump")
        || lower.contains("vine")
        || lower.contains("water")
        || lower.contains("gravity")
        || lower.contains("gravarrow")
        || lower.contains("grav_arrow")
        || lower.contains("gravblock")
        || lower.contains("grav_block")
        || lower.contains("booster")
        || lower.contains("elevator")
        || lower.contains("refresher")
        || lower.contains("refreshblock")
        || lower.contains("refresh_block")
        || lower.contains("triple")
        || lower.contains("dotfield")
        || lower.contains("nodot")
    {
        return false;
    }
    const SOLIDS: &[&str] = &["block", "wall", "floor", "ground", "solid", "platform", "tile", "brick", "slope"];
    SOLIDS.iter().any(|kw| lower.contains(kw))
}

pub fn find_primary_player_position(game: &Game, classifier: &mut ObjectClassifier, settings: &ReplaySettings) -> Option<(i32, f32, f32)> {
    find_primary_player_position_cfg(
        game,
        classifier,
        settings.player_object_override,
        &settings.object_overrides,
        settings.revision,
        1,
    )
}

pub fn find_primary_player_position_cfg(
    game: &Game,
    classifier: &mut ObjectClassifier,
    player_object_override: Option<i32>,
    object_overrides: &HashMap<String, ObjectOverride>,
    revision: u64,
    source_tag: u8,
) -> Option<(i32, f32, f32)> {
    classifier.ensure_classified_with(game, player_object_override, object_overrides, revision, source_tag);
    let primary_id = classifier.primary_player_id();
    if let Some(pid) = primary_id {
        let mut iter_id = game.room.instance_list.iter_by_identity(pid);
        if let Some(handle) = iter_id.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(handle);
            return Some((game.room.id, inst.x.get().into_inner() as f32, inst.y.get().into_inner() as f32));
        }
    }
    let mut fallback: Option<(i32, f32, f32)> = None;
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let obj_id = inst.object_index.get();
        if Some(obj_id) == primary_id {
            return Some((game.room.id, inst.x.get().into_inner() as f32, inst.y.get().into_inner() as f32));
        }
        if fallback.is_none() && classifier.category_of(obj_id) == HitboxCategory::Player {
            fallback = Some((game.room.id, inst.x.get().into_inner() as f32, inst.y.get().into_inner() as f32));
        }
    }
    fallback
}

#[derive(Clone, Copy, Debug)]
pub struct RoomViewport {
    pub src_x: f64,
    pub src_y: f64,
    pub src_w: f64,
    pub src_h: f64,
    pub angle_deg: f64,
    pub port_x: f64,
    pub port_y: f64,
    pub port_w: f64,
    pub port_h: f64,
}

impl RoomViewport {
    pub fn room_to_screen(
        &self,
        rx: f64,
        ry: f64,
        game_origin: [f32; 2],
        scale_x: f32,
        scale_y: f32,
    ) -> [f32; 2] {
        let cx = self.src_x + self.src_w * 0.5;
        let cy = self.src_y + self.src_h * 0.5;
        let (ux, uy) = if self.angle_deg == 0.0 {
            (rx, ry)
        } else {
            let rad = self.angle_deg.to_radians();
            let s = rad.sin();
            let c = rad.cos();
            let dx = rx - cx;
            let dy = ry - cy;
            (cx + dx * c + dy * s, cy - dx * s + dy * c)
        };
        let norm_x = (ux - self.src_x) / self.src_w.max(1.0);
        let norm_y = (uy - self.src_y) / self.src_h.max(1.0);
        let fb_x = (self.port_x + norm_x * self.port_w) as f32;
        let fb_y = (self.port_y + norm_y * self.port_h) as f32;
        [game_origin[0] + fb_x * scale_x, game_origin[1] + fb_y * scale_y]
    }

    pub fn screen_to_room(
        &self,
        sx: f32,
        sy: f32,
        game_origin: [f32; 2],
        scale_x: f32,
        scale_y: f32,
    ) -> Option<(f64, f64)> {
        let (min, max) = self.clip_rect(game_origin, scale_x, scale_y);
        if sx < min[0] || sx > max[0] || sy < min[1] || sy > max[1] {
            return None;
        }
        let fb_x = f64::from(sx - game_origin[0]) / f64::from(scale_x).max(1e-6);
        let fb_y = f64::from(sy - game_origin[1]) / f64::from(scale_y).max(1e-6);
        let norm_x = (fb_x - self.port_x) / self.port_w.max(1.0);
        let norm_y = (fb_y - self.port_y) / self.port_h.max(1.0);
        let ux = self.src_x + norm_x * self.src_w.max(1.0);
        let uy = self.src_y + norm_y * self.src_h.max(1.0);
        if self.angle_deg == 0.0 {
            Some((ux, uy))
        } else {
            let cx = self.src_x + self.src_w * 0.5;
            let cy = self.src_y + self.src_h * 0.5;
            let rad = self.angle_deg.to_radians();
            let s = rad.sin();
            let c = rad.cos();
            let dux = ux - cx;
            let duy = uy - cy;
            Some((cx + dux * c - duy * s, cy + dux * s + duy * c))
        }
    }

    pub fn clip_rect(&self, game_origin: [f32; 2], scale_x: f32, scale_y: f32) -> ([f32; 2], [f32; 2]) {
        let min = [
            game_origin[0] + self.port_x as f32 * scale_x,
            game_origin[1] + self.port_y as f32 * scale_y,
        ];
        let max = [
            game_origin[0] + (self.port_x + self.port_w) as f32 * scale_x,
            game_origin[1] + (self.port_y + self.port_h) as f32 * scale_y,
        ];
        (min, max)
    }

    pub fn visible_room_bounds(&self, pad: f64) -> [f64; 4] {
        if self.angle_deg == 0.0 {
            [
                self.src_x - pad,
                self.src_y - pad,
                self.src_x + self.src_w + pad,
                self.src_y + self.src_h + pad,
            ]
        } else {
            let cx = self.src_x + self.src_w * 0.5;
            let cy = self.src_y + self.src_h * 0.5;
            let r = 0.5 * self.src_w.hypot(self.src_h) + pad;
            [cx - r, cy - r, cx + r, cy + r]
        }
    }
}

pub fn collect_viewports(game: &Game) -> Vec<RoomViewport> {
    if game.room.views_enabled {
        let views: Vec<RoomViewport> = game
            .room
            .views
            .iter()
            .filter(|v| v.visible && v.source_w > 0 && v.source_h > 0 && v.port_w > 0 && v.port_h > 0)
            .map(|v| RoomViewport {
                src_x: f64::from(v.source_x),
                src_y: f64::from(v.source_y),
                src_w: f64::from(v.source_w),
                src_h: f64::from(v.source_h),
                angle_deg: v.angle.into_inner(),
                port_x: f64::from(v.port_x),
                port_y: f64::from(v.port_y),
                port_w: f64::from(v.port_w),
                port_h: f64::from(v.port_h),
            })
            .collect();
        if !views.is_empty() {
            return views;
        }
    }
    vec![RoomViewport {
        src_x: 0.0,
        src_y: 0.0,
        src_w: f64::from(game.room.width.max(1)),
        src_h: f64::from(game.room.height.max(1)),
        angle_deg: 0.0,
        port_x: 0.0,
        port_y: 0.0,
        port_w: f64::from(game.room.width.max(1)),
        port_h: f64::from(game.room.height.max(1)),
    }]
}

pub struct OverlayHudInfo<'a> {
    pub current_frame: usize,
    pub total_frames: usize,
    pub measured_fps: f32,
    pub target_fps: f32,
    pub playback_speed: f32,
    pub trajectory: &'a [Option<TrajectoryPoint>],
    pub trajectory_version: u64,
}

pub struct RecordOverlayParams<'a> {
    pub current_frame: usize,
    pub total_frames: usize,
    pub is_read_only: bool,
    pub measured_fps: f32,
    pub show_frames: bool,
    pub show_fps_in_frames: bool,
    pub show_trajectory: bool,
    pub show_hitboxes: bool,
    pub show_player_hitbox: bool,
    pub show_hazard_hitbox: bool,
    pub show_solid_hitbox: bool,
    pub show_trigger_hitbox: bool,
    pub show_other_hitbox: bool,
    pub enable_visual_triggers: bool,
    pub show_trigger_labels: bool,
    pub show_invisible_colliders: bool,
    pub visual_colors: &'a VisualColors,
    pub hitbox_shape: HitboxShapeMode,
    pub hitbox_fill_alpha: f32,
    pub low_end_mode: bool,
    pub player_object_override: Option<i32>,
    pub player_mask_override: Option<i32>,
    pub object_overrides: &'a HashMap<String, ObjectOverride>,
    pub settings_revision: u64,
    pub trajectory: &'a [Option<TrajectoryPoint>],
    pub trajectory_version: u64,
}

pub fn draw_overlays(
    frame: &imgui::Ui,
    game: &Game,
    game_origin: [f32; 2],
    display_size: [f32; 2],
    settings: &ReplaySettings,
    classifier: &mut ObjectClassifier,
    mesh_cache: &mut ColliderMeshCache,
    hud: &OverlayHudInfo<'_>,
    colors: &VisualColors,
    low_end_mode: bool,
) {
    classifier.ensure_classified(game, settings);
    let fb_w = game.unscaled_width.max(1) as f32;
    let fb_h = game.unscaled_height.max(1) as f32;
    let scale_x = display_size[0] / fb_w;
    let scale_y = display_size[1] / fb_h;
    let draw_list = frame.get_window_draw_list();
    let game_max = [game_origin[0] + display_size[0], game_origin[1] + display_size[1]];

    let viewports = collect_viewports(game);
    let mut bullet_player_pos: Option<(f64, f64)> = None;
    let bullet_tracks = if settings.show_bullet_prediction {
        let primary_id = classifier.primary_player_id();
        let mut fallback: Option<(f64, f64)> = None;
        let mut p_iter = game.room.instance_list.iter_by_drawing();
        while let Some(handle) = p_iter.next(&game.room.instance_list) {
            let inst = game.room.instance_list.get(handle);
            let obj_id = inst.object_index.get();
            if Some(obj_id) == primary_id {
                let px = inst.x.get().into_inner();
                let py = inst.y.get().into_inner();
                if px.is_finite() && py.is_finite() {
                    bullet_player_pos = Some((px, py));
                }
                break;
            }
            if fallback.is_none() && classifier.category_of(obj_id) == HitboxCategory::Player {
                let px = inst.x.get().into_inner();
                let py = inst.y.get().into_inner();
                if px.is_finite() && py.is_finite() {
                    fallback = Some((px, py));
                }
            }
        }
        if bullet_player_pos.is_none() {
            bullet_player_pos = fallback;
        }
        let max_tracks = if low_end_mode { 64 } else { 160 };
        predict_bullet_tracks_kinematic(
            game,
            classifier,
            settings.bullet_prediction_frames.clamp(5, 60),
            settings.bullet_prediction_all_moving,
            max_tracks,
            bullet_player_pos,
        )
    } else {
        Vec::new()
    };
    let bullet_player_now = bullet_player_pos.map(|(x, y)| (x as f32, y as f32));

    for vp in &viewports {
        let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
        let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
        let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
        if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
            continue;
        }

        draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
            if settings.show_trajectory && !hud.trajectory.is_empty() {
                draw_trajectory(
                    &draw_list,
                    vp,
                    game.room.id,
                    game_origin,
                    scale_x,
                    scale_y,
                    settings.trajectory_mode,
                    settings.trajectory_window_past,
                    settings.trajectory_window_future,
                    settings.trajectory_show_path,
                    settings.trajectory_show_dots,
                    settings.trajectory_thickness,
                    settings.trajectory_alpha,
                    hud.current_frame,
                    hud.trajectory,
                    hud.trajectory_version,
                    1,
                    colors,
                    low_end_mode,
                    &mut mesh_cache.trajectory_cache,
                );
            }
            if settings.show_trajectory && settings.trajectory_show_gm_paths {
                let alpha_byte = (settings.trajectory_alpha.clamp(0.1, 1.0) * 255.0).round() as u8;
                draw_gm_paths(&draw_list, vp, game, game_origin, scale_x, scale_y, alpha_byte, colors);
            }
            if settings.show_bullet_prediction && !bullet_tracks.is_empty() {
                draw_bullet_trajectories(
                    &draw_list,
                    vp,
                    game.room.id,
                    game_origin,
                    scale_x,
                    scale_y,
                    &bullet_tracks,
                    bullet_player_now,
                    &[],
                    colors,
                    settings.bullet_prediction_dots,
                    true,
                    low_end_mode,
                );
            }
            if settings.show_hitboxes {
                draw_hitboxes_opts(
                    &draw_list,
                    vp,
                    game,
                    game_origin,
                    scale_x,
                    scale_y,
                    settings.show_player_hitbox,
                    settings.show_hazard_hitbox,
                    settings.show_solid_hitbox,
                    settings.show_trigger_hitbox,
                    settings.show_other_hitbox,
                    settings.hitbox_shape,
                    settings.hitbox_fill_alpha,
                    false,
                    settings.player_mask_override,
                    colors,
                    classifier,
                    mesh_cache,
                );
            }
        });
    }

    if settings.show_fps_overlay {
        draw_fps_hud(&draw_list, game_origin, game_max, settings, hud);
    }
}

pub fn draw_record_overlays(
    frame: &imgui::Ui,
    game: &Game,
    camera: Option<RoomViewport>,
    game_origin: [f32; 2],
    display_size: [f32; 2],
    classifier: &mut ObjectClassifier,
    mesh_cache: &mut ColliderMeshCache,
    params: &RecordOverlayParams<'_>,
) {
    classifier.ensure_classified_with(
        game,
        params.player_object_override,
        params.object_overrides,
        params.settings_revision,
        2,
    );
    let fb_w = game.unscaled_width.max(1) as f32;
    let fb_h = game.unscaled_height.max(1) as f32;
    let scale_x = display_size[0] / fb_w;
    let scale_y = display_size[1] / fb_h;
    let draw_list = frame.get_window_draw_list();
    let game_max = [game_origin[0] + display_size[0], game_origin[1] + display_size[1]];

    if params.show_trajectory || params.show_hitboxes || params.enable_visual_triggers {
        let viewports = camera.map_or_else(|| collect_viewports(game), |v| vec![v]);
        for vp in &viewports {
            let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
            let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
            let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
            if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
                continue;
            }

            draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
                if params.show_trajectory && !params.trajectory.is_empty() {
                    let (traj_mode, traj_past, traj_future) = if params.low_end_mode {
                        (TrajectoryMode::Window, 400, 200)
                    } else {
                        (TrajectoryMode::FullRoom, 150, 150)
                    };
                    draw_trajectory(
                        &draw_list,
                        vp,
                        game.room.id,
                        game_origin,
                        scale_x,
                        scale_y,
                        traj_mode,
                        traj_past,
                        traj_future,
                        true,
                        true,
                        2.0,
                        0.85,
                        params.current_frame,
                        params.trajectory,
                        params.trajectory_version,
                        2,
                        params.visual_colors,
                        params.low_end_mode,
                        &mut mesh_cache.trajectory_cache,
                    );
                }
                if params.show_hitboxes {
                    draw_hitboxes_opts(
                        &draw_list,
                        vp,
                        game,
                        game_origin,
                        scale_x,
                        scale_y,
                        params.show_player_hitbox,
                        params.show_hazard_hitbox,
                        params.show_solid_hitbox,
                        params.show_trigger_hitbox,
                        params.show_other_hitbox,
                        params.hitbox_shape,
                        params.hitbox_fill_alpha,
                        true,
                        params.player_mask_override,
                        params.visual_colors,
                        classifier,
                        mesh_cache,
                    );
                }
                if params.enable_visual_triggers {
                    draw_visual_triggers(
                        &draw_list,
                        vp,
                        game,
                        game_origin,
                        scale_x,
                        scale_y,
                        params.hitbox_fill_alpha,
                        params.show_trigger_labels,
                        params.show_invisible_colliders,
                        params.visual_colors,
                        classifier,
                    );
                }
            });
        }
    }

    if params.show_frames {
        draw_record_frames_hud(&draw_list, game_origin, game_max, params);
    }
}

fn simplify_trajectory_run(pts: &[([f32; 2], bool)]) -> CachedTrajectoryRun {
    if pts.is_empty() {
        return CachedTrajectoryRun {
            bounds: [0.0; 4],
            pts: Vec::new(),
        };
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(p, _) in pts {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
    }

    if pts.len() <= 2 {
        return CachedTrajectoryRun {
            bounds: [min_x, min_y, max_x, max_y],
            pts: pts.iter().map(|p| p.0).collect(),
        };
    }

    const PERP_EPS_SQ: f32 = 0.15 * 0.15;
    const DUP_EPS_SQ: f32 = 0.25;
    let mut out: Vec<([f32; 2], bool)> = Vec::with_capacity(pts.len().min(64));
    out.push(pts[0]);

    for &cur in &pts[1..pts.len() - 1] {
        let last = out.last().unwrap().0;
        let dx_last = cur.0[0] - last[0];
        let dy_last = cur.0[1] - last[1];
        if !cur.1 && (dx_last * dx_last + dy_last * dy_last) < DUP_EPS_SQ {
            continue;
        }

        while out.len() >= 2 && !out.last().unwrap().1 {
            let a = out[out.len() - 2].0;
            let b = out[out.len() - 1].0;
            let c = cur.0;
            let acx = c[0] - a[0];
            let acy = c[1] - a[1];
            let len_sq = acx * acx + acy * acy;
            let abx = b[0] - a[0];
            let aby = b[1] - a[1];
            let collapse = if len_sq <= 1e-6 {
                (abx * abx + aby * aby) < DUP_EPS_SQ
            } else {
                let t = (abx * acx + aby * acy) / len_sq;
                if (0.0..=1.0).contains(&t) {
                    let cross = abx * acy - aby * acx;
                    (cross * cross) / len_sq < PERP_EPS_SQ
                } else {
                    false
                }
            };
            if collapse {
                out.pop();
            } else {
                break;
            }
        }
        out.push(cur);
    }

    let end_pt = pts[pts.len() - 1];
    while out.len() >= 2 && !out.last().unwrap().1 {
        let a = out[out.len() - 2].0;
        let b = out[out.len() - 1].0;
        let c = end_pt.0;
        let acx = c[0] - a[0];
        let acy = c[1] - a[1];
        let len_sq = acx * acx + acy * acy;
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let collapse = if len_sq <= 1e-6 {
            (abx * abx + aby * aby) < DUP_EPS_SQ
        } else {
            let t = (abx * acx + aby * acy) / len_sq;
            if (0.0..=1.0).contains(&t) {
                let cross = abx * acy - aby * acx;
                (cross * cross) / len_sq < PERP_EPS_SQ
            } else {
                false
            }
        };
        if collapse {
            out.pop();
        } else {
            break;
        }
    }
    if out.last().map(|p| p.0 != end_pt.0 || end_pt.1).unwrap_or(true) || out.len() < 2 {
        out.push(end_pt);
    }

    CachedTrajectoryRun {
        bounds: [min_x, min_y, max_x, max_y],
        pts: out.into_iter().map(|p| p.0).collect(),
    }
}

fn build_trajectory_span_cache(
    trajectory: &[Option<TrajectoryPoint>],
    room_id: i32,
    range: std::ops::Range<usize>,
    low_end_mode: bool,
) -> (Vec<CachedTrajectoryRun>, Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let range_len = range.len();
    let dense_low_end = low_end_mode && range_len > 250;
    let mut runs = Vec::new();
    let mut current_run: Vec<([f32; 2], bool)> = Vec::new();
    let mut action_pts = Vec::new();
    let mut raw_dots = Vec::new();
    let mut prev_pos: Option<[f32; 2]> = None;

    for f in range {
        let Some(pt) = trajectory.get(f).and_then(|o| *o) else {
            if !current_run.is_empty() {
                runs.push(simplify_trajectory_run(&current_run));
                current_run.clear();
            }
            prev_pos = None;
            continue;
        };
        if pt.room_id != room_id || !pt.x.is_finite() || !pt.y.is_finite() {
            if !current_run.is_empty() {
                runs.push(simplify_trajectory_run(&current_run));
                current_run.clear();
            }
            prev_pos = None;
            continue;
        }

        let pos = [pt.x, pt.y];
        if let Some(prev) = prev_pos {
            let dx = pos[0] - prev[0];
            let dy = pos[1] - prev[1];
            let dist_sq = dx * dx + dy * dy;
            if dist_sq > 96.0 * 96.0 {
                if !current_run.is_empty() {
                    runs.push(simplify_trajectory_run(&current_run));
                    current_run.clear();
                }
            } else if !pt.is_action_frame && dist_sq < 0.0025 {
                // Stationary non-action frame: keep previous vertex, skip redundant dot/vertex
                continue;
            }
        }

        current_run.push((pos, pt.is_action_frame));
        if pt.is_action_frame {
            action_pts.push(pos);
        } else if !dense_low_end {
            raw_dots.push(pos);
        }
        prev_pos = Some(pos);
    }

    if !current_run.is_empty() {
        runs.push(simplify_trajectory_run(&current_run));
    }

    const MAX_SPAN_DOTS: usize = 240;
    let dots = if raw_dots.len() > MAX_SPAN_DOTS {
        let stride = (raw_dots.len() + MAX_SPAN_DOTS - 1) / MAX_SPAN_DOTS;
        raw_dots.into_iter().step_by(stride).collect()
    } else {
        raw_dots
    };

    (runs, action_pts, dots)
}

#[allow(clippy::too_many_arguments)]
fn draw_trajectory(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    room_id: i32,
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    trajectory_mode: TrajectoryMode,
    window_past: usize,
    window_future: usize,
    show_path: bool,
    show_dots: bool,
    thickness: f32,
    alpha: f32,
    current_frame: usize,
    trajectory: &[Option<TrajectoryPoint>],
    traj_version: u64,
    source_tag: u8,
    colors: &VisualColors,
    low_end_mode: bool,
    cache: &mut TrajectoryRenderCache,
) {
    if trajectory.is_empty() {
        return;
    }

    cache.update_if_needed(
        source_tag,
        room_id,
        traj_version,
        current_frame,
        trajectory_mode,
        window_past,
        window_future,
        low_end_mode,
        trajectory,
    );

    let alpha_byte = (alpha.clamp(0.1, 1.0) * 255.0).round() as u8;
    let past_rgb = VisualColors::rgb_u8(colors.traj_past);
    let fut_rgb = VisualColors::rgb_u8(colors.traj_future);
    let act_rgb = VisualColors::rgb_u8(colors.traj_action);
    let past_col = ImColor32::from_rgba(past_rgb[0], past_rgb[1], past_rgb[2], alpha_byte);
    let future_col = ImColor32::from_rgba(fut_rgb[0], fut_rgb[1], fut_rgb[2], alpha_byte);
    let dot_past_col = ImColor32::from_rgba(
        past_rgb[0].saturating_add(45),
        past_rgb[1].saturating_add(45),
        past_rgb[2].saturating_add(45),
        alpha_byte,
    );
    let dot_future_col = ImColor32::from_rgba(
        fut_rgb[0].saturating_add(45),
        fut_rgb[1].saturating_add(45),
        fut_rgb[2].saturating_add(45),
        alpha_byte,
    );
    let action_col = ImColor32::from_rgba(act_rgb[0], act_rgb[1], act_rgb[2], alpha_byte);
    let bounds = vp.visible_room_bounds(96.0);

    let in_bounds = |pt: [f32; 2]| -> bool {
        f64::from(pt[0]) >= bounds[0]
            && f64::from(pt[0]) <= bounds[2]
            && f64::from(pt[1]) >= bounds[1]
            && f64::from(pt[1]) <= bounds[3]
    };

    let draw_runs = |runs: &[CachedTrajectoryRun], line_col: ImColor32| {
        if !show_path {
            return;
        }
        for run in runs {
            if run.pts.len() < 2 {
                continue;
            }
            if f64::from(run.bounds[2]) < bounds[0]
                || f64::from(run.bounds[0]) > bounds[2]
                || f64::from(run.bounds[3]) < bounds[1]
                || f64::from(run.bounds[1]) > bounds[3]
            {
                continue;
            }
            let screen_pts: Vec<[f32; 2]> = run
                .pts
                .iter()
                .map(|&p| vp.room_to_screen(f64::from(p[0]), f64::from(p[1]), game_origin, scale_x, scale_y))
                .collect();
            draw_list.add_polyline(screen_pts, line_col).thickness(thickness).build();
        }
    };

    let draw_dots_and_actions = |dots: &[[f32; 2]], actions: &[[f32; 2]], dot_col: ImColor32| {
        if !show_dots {
            return;
        }
        for &p in dots {
            if !in_bounds(p) {
                continue;
            }
            let screen = vp.room_to_screen(f64::from(p[0]), f64::from(p[1]), game_origin, scale_x, scale_y);
            draw_list
                .add_rect([screen[0] - 1.5, screen[1] - 1.5], [screen[0] + 1.5, screen[1] + 1.5], dot_col)
                .filled(true)
                .build();
        }
        let act_radius = (thickness * 1.4).max(2.5);
        for &p in actions {
            if !in_bounds(p) {
                continue;
            }
            let screen = vp.room_to_screen(f64::from(p[0]), f64::from(p[1]), game_origin, scale_x, scale_y);
            draw_list
                .add_circle(screen, act_radius, action_col)
                .num_segments(8)
                .filled(true)
                .build();
        }
    };

    draw_runs(&cache.past_runs, past_col);
    draw_runs(&cache.future_runs, future_col);
    draw_dots_and_actions(&cache.dots_past, &cache.action_past, dot_past_col);
    draw_dots_and_actions(&cache.dots_future, &cache.action_future, dot_future_col);

    // Highlight current frame player marker
    if let Some(cur_pt) = cache.current_pt {
        if in_bounds(cur_pt) {
            let s = vp.room_to_screen(f64::from(cur_pt[0]), f64::from(cur_pt[1]), game_origin, scale_x, scale_y);
            draw_list
                .add_circle(s, 4.5, ImColor32::from_rgba(255, 255, 255, 235))
                .thickness(1.5)
                .build();
        }
    }
}

fn draw_gm_paths(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    game: &Game,
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    alpha_byte: u8,
    colors: &VisualColors,
) {
    let gm_rgb = VisualColors::rgb_u8(colors.traj_gm_path);
    let line_col = ImColor32::from_rgba(gm_rgb[0], gm_rgb[1], gm_rgb[2], alpha_byte);
    let node_col = ImColor32::from_rgba(
        gm_rgb[0].saturating_add(60),
        gm_rgb[1].saturating_sub(35),
        gm_rgb[2].saturating_add(25),
        alpha_byte,
    );
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let path_id = inst.path_index.get();
        if path_id < 0 {
            continue;
        }
        let Some(path) = game.assets.paths.get_asset(path_id) else {
            continue;
        };
        let nodes = &path.control_nodes;
        if nodes.is_empty() {
            continue;
        }

        let angle = inst.path_orientation.get().to_radians();
        let sin_a = angle.sin().into_inner();
        let cos_a = angle.cos().into_inner();
        let scale = inst.path_scale.get().into_inner();
        let sx = path.start.x.into_inner();
        let sy = path.start.y.into_inner();
        let px0 = inst.path_xstart.get().into_inner();
        let py0 = inst.path_ystart.get().into_inner();

        let stride = (nodes.len() / 256).max(1);
        let mut prev_screen: Option<[f32; 2]> = None;
        for (i, node) in nodes.iter().enumerate() {
            if i % stride != 0 && i + 1 != nodes.len() {
                continue;
            }
            let mut dx = (node.point.x.into_inner() - sx) * scale;
            let mut dy = (node.point.y.into_inner() - sy) * scale;
            crate::util::rotate_around_center(&mut dx, &mut dy, sin_a, cos_a);
            let s = vp.room_to_screen(px0 + dx, py0 + dy, game_origin, scale_x, scale_y);
            if let Some(ps) = prev_screen {
                draw_list.add_line(ps, s, line_col).thickness(1.6).build();
            }
            prev_screen = Some(s);
        }

        let cur = vp.room_to_screen(
            inst.x.get().into_inner(),
            inst.y.get().into_inner(),
            game_origin,
            scale_x,
            scale_y,
        );
        draw_list.add_circle(cur, 3.5, node_col).filled(true).build();
    }
}

pub fn extrapolate_kinematic_steps(
    x0: f64,
    y0: f64,
    hspeed0: f64,
    vspeed0: f64,
    speed0: f64,
    friction: f64,
    gravity: f64,
    gravity_dir_deg: f64,
    horizon: usize,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
) -> Vec<PredictedBulletStep> {
    let mut points = Vec::with_capacity(horizon + 1);
    if !x0.is_finite() || !y0.is_finite() {
        return points;
    }
    points.push(PredictedBulletStep {
        step_offset: 0,
        x: x0 as f32,
        y: y0 as f32,
    });

    let mut x = x0;
    let mut y = y0;
    let mut hspeed = if hspeed0.is_finite() { hspeed0 } else { 0.0 };
    let mut vspeed = if vspeed0.is_finite() { vspeed0 } else { 0.0 };
    let mut speed = if speed0.is_finite() { speed0 } else { hspeed.hypot(vspeed) };
    let fric = if friction.is_finite() { friction } else { 0.0 };
    let grav = if gravity.is_finite() { gravity } else { 0.0 };
    let grav_rad = if gravity_dir_deg.is_finite() {
        gravity_dir_deg.to_radians()
    } else {
        270.0f64.to_radians()
    };
    let gx = grav_rad.cos() * grav;
    let gy = grav_rad.sin() * grav;

    for step in 1..=horizon {
        if fric != 0.0 && speed != 0.0 {
            if speed >= 0.0 {
                if fric > speed {
                    speed = 0.0;
                    hspeed = 0.0;
                    vspeed = 0.0;
                } else {
                    let new_speed = speed - fric;
                    let ratio = if speed.abs() > 1e-12 { new_speed / speed } else { 0.0 };
                    speed = new_speed;
                    hspeed *= ratio;
                    vspeed *= ratio;
                }
            } else if fric > -speed {
                speed = 0.0;
                hspeed = 0.0;
                vspeed = 0.0;
            } else {
                let new_speed = speed + fric;
                let ratio = if speed.abs() > 1e-12 { new_speed / speed } else { 0.0 };
                speed = new_speed;
                hspeed *= ratio;
                vspeed *= ratio;
            }
        }
        if grav != 0.0 {
            hspeed += gx;
            vspeed -= gy;
            speed = hspeed.hypot(vspeed);
        }
        x += hspeed;
        y += vspeed;
        if !x.is_finite() || !y.is_finite() || x < min_x || x > max_x || y < min_y || y > max_y {
            break;
        }
        points.push(PredictedBulletStep {
            step_offset: step,
            x: x as f32,
            y: y as f32,
        });
    }
    points
}

pub fn predict_bullet_tracks_kinematic(
    game: &Game,
    classifier: &ObjectClassifier,
    horizon: usize,
    include_other: bool,
    max_tracks: usize,
    focus_point: Option<(f64, f64)>,
) -> Vec<PredictedBulletTrack> {
    if horizon == 0 || max_tracks == 0 {
        return Vec::new();
    }

    let focus = focus_point.unwrap_or((f64::from(game.room.width) * 0.5, f64::from(game.room.height) * 0.5));
    let min_x = -240.0;
    let min_y = -240.0;
    let max_x = f64::from(game.room.width.max(1)) + 240.0;
    let max_y = f64::from(game.room.height.max(1)) + 240.0;

    let mut candidates: Vec<(f64, usize)> = Vec::new();
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let obj_id = inst.object_index.get();
        let cat = classifier.category_of(obj_id);
        if cat != HitboxCategory::Hazard && !(include_other && cat == HitboxCategory::Other) {
            continue;
        }
        let ix = inst.x.get().into_inner();
        let iy = inst.y.get().into_inner();
        if !ix.is_finite() || !iy.is_finite() {
            continue;
        }
        let has_vel = inst.hspeed.get().into_inner().abs() > 1e-4
            || inst.vspeed.get().into_inner().abs() > 1e-4
            || inst.gravity.get().into_inner().abs() > 1e-5;
        let path_id = inst.path_index.get();
        let has_path = path_id >= 0
            && inst.path_speed.get().into_inner().abs() > 1e-6
            && game
                .assets
                .paths
                .get_asset(path_id)
                .map(|p| p.length != Real::from(0.0) && !p.control_nodes.is_empty())
                .unwrap_or(false);
        if !has_vel && !has_path {
            continue;
        }
        let dist_sq = (ix - focus.0).powi(2) + (iy - focus.1).powi(2);
        candidates.push((dist_sq, handle));
    }

    if candidates.len() > max_tracks {
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        candidates.truncate(max_tracks);
    }

    let mut tracks = Vec::with_capacity(candidates.len());
    for (_, handle) in candidates {
        let inst = game.room.instance_list.get(handle);
        let x0 = inst.x.get().into_inner();
        let y0 = inst.y.get().into_inner();
        let path_id = inst.path_index.get();
        let active_path = if path_id >= 0 && inst.path_speed.get().into_inner().abs() > 1e-6 {
            game.assets
                .paths
                .get_asset(path_id)
                .filter(|p| p.length != Real::from(0.0) && !p.control_nodes.is_empty())
        } else {
            None
        };

        let points = if let Some(path) = active_path {
            let mut pts = Vec::with_capacity(horizon + 1);
            pts.push(PredictedBulletStep {
                step_offset: 0,
                x: x0 as f32,
                y: y0 as f32,
            });
            let mut p_pos = inst.path_position.get();
            let mut p_spd = inst.path_speed.get();
            let p_scale = inst.path_scale.get();
            let p_orient_rad = inst.path_orientation.get().to_radians();
            let sin_a = p_orient_rad.sin().into_inner();
            let cos_a = p_orient_rad.cos().into_inner();
            let p_endaction = inst.path_endaction.get();
            let mut p_xstart = inst.path_xstart.get();
            let mut p_ystart = inst.path_ystart.get();
            let mut active = true;

            for step in 1..=horizon {
                if !active || p_scale == Real::from(0.0) {
                    break;
                }
                let point_speed = path.get_point(p_pos).speed;
                let offset = p_spd * (point_speed / Real::from(100.0)) / (path.length * p_scale);
                let new_pos = p_pos + offset;
                if new_pos <= Real::from(0.0) || new_pos >= Real::from(1.0) {
                    let reversed = new_pos < Real::from(0.0);
                    let opposite = if reversed { new_pos + Real::from(1.0) } else { new_pos - Real::from(1.0) };
                    match p_endaction {
                        1 => {
                            p_pos = opposite;
                        },
                        2 => {
                            let start_p = if reversed { Real::from(1.0) } else { Real::from(0.0) };
                            let end_p = if reversed { Real::from(0.0) } else { Real::from(1.0) };
                            p_pos = opposite;
                            let sp = path.get_point(start_p);
                            let ep = path.get_point(end_p);
                            let mut size_h = (ep.x - sp.x).into_inner();
                            let mut size_v = (ep.y - sp.y).into_inner();
                            crate::util::rotate_around_center(&mut size_h, &mut size_v, sin_a, cos_a);
                            p_xstart += Real::from(size_h) * p_scale;
                            p_ystart += Real::from(size_v) * p_scale;
                        },
                        3 => {
                            p_pos = Real::from(1.0) - opposite;
                            p_spd = if reversed { p_spd.abs() } else { -p_spd.abs() };
                        },
                        _ => {
                            p_pos = Real::from(1.0);
                            active = false;
                        },
                    }
                } else {
                    p_pos = new_pos;
                }

                let mut pt = path.get_point(p_pos);
                pt.x -= path.start.x;
                pt.y -= path.start.y;
                pt.x *= p_scale;
                pt.y *= p_scale;
                let mut rx = pt.x.into_inner();
                let mut ry = pt.y.into_inner();
                crate::util::rotate_around_center(&mut rx, &mut ry, sin_a, cos_a);
                let nx = rx + p_xstart.into_inner();
                let ny = ry + p_ystart.into_inner();
                if !nx.is_finite() || !ny.is_finite() || nx < min_x || nx > max_x || ny < min_y || ny > max_y {
                    break;
                }
                pts.push(PredictedBulletStep {
                    step_offset: step,
                    x: nx as f32,
                    y: ny as f32,
                });
            }
            pts
        } else {
            extrapolate_kinematic_steps(
                x0,
                y0,
                inst.hspeed.get().into_inner(),
                inst.vspeed.get().into_inner(),
                inst.speed.get().into_inner(),
                inst.friction.get().into_inner(),
                inst.gravity.get().into_inner(),
                inst.gravity_direction.get().into_inner(),
                horizon,
                min_x,
                min_y,
                max_x,
                max_y,
            )
        };

        if points.len() >= 2 {
            let p0 = points[0];
            let max_disp = points
                .iter()
                .map(|p| (p.x - p0.x).hypot(p.y - p0.y))
                .fold(0.0f32, f32::max);
            if max_disp >= 0.25 {
                tracks.push(PredictedBulletTrack {
                    inst_id: inst.id.get(),
                    room_id: game.room.id,
                    spawned_in_future: false,
                    points,
                });
            }
        }
    }
    tracks
}

pub fn draw_bullet_trajectories(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    room_id: i32,
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    tracks: &[PredictedBulletTrack],
    player_now: Option<(f32, f32)>,
    player_future: &[(usize, f32, f32)],
    colors: &VisualColors,
    show_dots: bool,
    show_danger: bool,
    low_end_mode: bool,
) {
    if tracks.is_empty() {
        return;
    }

    let rgb = VisualColors::rgb_u8(colors.traj_bullet);
    let bounds = vp.visible_room_bounds(96.0);
    let in_bounds = |x: f32, y: f32| -> bool {
        f64::from(x) >= bounds[0]
            && f64::from(x) <= bounds[2]
            && f64::from(y) >= bounds[1]
            && f64::from(y) <= bounds[3]
    };

    for track in tracks {
        if track.room_id != room_id || track.points.len() < 2 {
            continue;
        }
        if !track.points.iter().any(|p| in_bounds(p.x, p.y)) {
            continue;
        }

        let total_pts = track.points.len();
        let mut prev: Option<(f32, f32, [f32; 2])> = None;
        let mut last_seg: Option<([f32; 2], [f32; 2])> = None;
        let mut closest_risk: Option<(f32, [f32; 2])> = None;

        for (idx, pt) in track.points.iter().enumerate() {
            let s = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
            let t = if total_pts > 1 {
                idx as f32 / (total_pts - 1) as f32
            } else {
                0.0
            };
            let alpha = (215.0 - 140.0 * t).round().clamp(70.0, 225.0) as u8;
            let seg_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], alpha);

            if let Some((px, py, ps)) = prev {
                let dist = (pt.x - px).hypot(pt.y - py);
                if dist <= 128.0 {
                    draw_list.add_line(ps, s, seg_col).thickness(1.5).build();
                    if dist >= 0.2 {
                        last_seg = Some((ps, s));
                    }
                }
            }

            if idx == 0 && track.spawned_in_future {
                draw_list
                    .add_circle(s, 3.5, ImColor32::from_rgba(255, 210, 75, 235))
                    .thickness(1.4)
                    .build();
            }

            if show_dots && !low_end_mode && pt.step_offset > 0 && pt.step_offset % 5 == 0 {
                draw_list
                    .add_circle(s, 2.0, ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], alpha.saturating_add(20)))
                    .filled(true)
                    .build();
            }

            if show_danger && pt.step_offset > 0 {
                let p_ref = player_future
                    .iter()
                    .find(|(step, _, _)| *step == pt.step_offset)
                    .map(|&(_, x, y)| (x, y))
                    .or(player_now);
                if let Some((px, py)) = p_ref {
                    let d = (pt.x - px).hypot(pt.y - py);
                    if d <= 14.0 && closest_risk.map(|(cur, _)| d < cur).unwrap_or(true) {
                        closest_risk = Some((d, s));
                    }
                }
            }

            prev = Some((pt.x, pt.y, s));
        }

        if let Some((a, b)) = last_seg {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy);
            if len >= 3.0 {
                let ux = dx / len;
                let uy = dy / len;
                let head_len = 5.0f32;
                let cos_a = 0.8829f32; // cos(28 deg)
                let sin_a = 0.4695f32; // sin(28 deg)
                let w1 = [
                    b[0] - head_len * (ux * cos_a - uy * sin_a),
                    b[1] - head_len * (ux * sin_a + uy * cos_a),
                ];
                let w2 = [
                    b[0] - head_len * (ux * cos_a + uy * sin_a),
                    b[1] - head_len * (-ux * sin_a + uy * cos_a),
                ];
                let arrow_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 195);
                draw_list.add_line(b, w1, arrow_col).thickness(1.3).build();
                draw_list.add_line(b, w2, arrow_col).thickness(1.3).build();
            }
        }

        if let Some((_, risk_screen)) = closest_risk {
            draw_list
                .add_circle(risk_screen, 5.5, ImColor32::from_rgba(255, 45, 45, 240))
                .thickness(1.8)
                .build();
        }
    }
}

pub fn compute_gm8_bbox_i32(inst: &Instance, sprite: Option<&Sprite>) -> Option<[i32; 4]> {
    let sprite = sprite?;
    if sprite.width == 0
        || sprite.height == 0
        || sprite.bbox_left > sprite.bbox_right
        || sprite.bbox_top > sprite.bbox_bottom
    {
        return None;
    }
    let x = inst.x.get();
    let y = inst.y.get();
    let xscale = inst.image_xscale.get();
    let yscale = inst.image_yscale.get();
    let angle_deg = inst.image_angle.get();
    if !x.into_inner().is_finite()
        || !y.into_inner().is_finite()
        || !xscale.into_inner().is_finite()
        || !yscale.into_inner().is_finite()
        || !angle_deg.into_inner().is_finite()
    {
        return None;
    }

    let mut top_left_x = (x - (Real::from(sprite.origin_x) * xscale)) + (Real::from(sprite.bbox_left) * xscale);
    let mut top_left_y = (y - (Real::from(sprite.origin_y) * yscale)) + (Real::from(sprite.bbox_top) * yscale);
    let mut bottom_right_x =
        top_left_x + (Real::from(sprite.bbox_right - sprite.bbox_left + 1) * xscale) - Real::from(1.0);
    let mut bottom_right_y =
        top_left_y + (Real::from(sprite.bbox_bottom - sprite.bbox_top + 1) * yscale) - Real::from(1.0);

    if xscale <= Real::from(0.0) {
        std::mem::swap(&mut top_left_x, &mut bottom_right_x);
    }
    if yscale <= Real::from(0.0) {
        std::mem::swap(&mut top_left_y, &mut bottom_right_y);
    }

    let mut top_right_x = bottom_right_x;
    let mut top_right_y = top_left_y;
    let mut bottom_left_x = top_left_x;
    let mut bottom_left_y = bottom_right_y;

    let angle = -angle_deg.to_radians();
    let sin = angle.sin().into_inner();
    let cos = angle.cos().into_inner();
    crate::util::rotate_around(top_left_x.as_mut_ref(), top_left_y.as_mut_ref(), x.into(), y.into(), sin, cos);
    crate::util::rotate_around(top_right_x.as_mut_ref(), top_right_y.as_mut_ref(), x.into(), y.into(), sin, cos);
    crate::util::rotate_around(bottom_left_x.as_mut_ref(), bottom_left_y.as_mut_ref(), x.into(), y.into(), sin, cos);
    crate::util::rotate_around(bottom_right_x.as_mut_ref(), bottom_right_y.as_mut_ref(), x.into(), y.into(), sin, cos);

    let min_xr = top_left_x.min(top_right_x.min(bottom_left_x.min(bottom_right_x))).round();
    let max_xr = top_left_x.max(top_right_x.max(bottom_left_x.max(bottom_right_x))).round();
    let min_yr = top_left_y.min(top_right_y.min(bottom_left_y.min(bottom_right_y))).round();
    let max_yr = top_left_y.max(top_right_y.max(bottom_left_y.max(bottom_right_y))).round();
    if !min_xr.into_inner().is_finite()
        || !max_xr.into_inner().is_finite()
        || !min_yr.into_inner().is_finite()
        || !max_yr.into_inner().is_finite()
        || min_xr.into_inner().abs() > 1.0e8
        || max_xr.into_inner().abs() > 1.0e8
        || min_yr.into_inner().abs() > 1.0e8
        || max_yr.into_inner().abs() > 1.0e8
    {
        return None;
    }
    let min_x = min_xr.to_i32();
    let max_x = max_xr.to_i32();
    let min_y = min_yr.to_i32();
    let max_y = max_yr.to_i32();
    if min_x > max_x || min_y > max_y {
        return None;
    }
    Some([min_x, min_y, max_x, max_y])
}

pub fn compute_instance_bbox(inst: &Instance, sprite: Option<&Sprite>) -> Option<[f64; 4]> {
    compute_gm8_bbox_i32(inst, sprite).map(|[l, t, r, b]| [f64::from(l), f64::from(t), f64::from(r), f64::from(b)])
}

fn draw_crisp_room_bbox(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    bounds: [i32; 4],
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    fill_col: Option<ImColor32>,
    outline_col: ImColor32,
) {
    let [bl, bt, br, bb] = bounds;
    let bw = br - bl + 1;
    let bh = bb - bt + 1;
    if bw <= 0 || bh <= 0 {
        return;
    }
    let rx0 = f64::from(bl);
    let ry0 = f64::from(bt);
    let rx1 = f64::from(br + 1);
    let ry1 = f64::from(bb + 1);

    if vp.angle_deg == 0.0 {
        if bw <= 2 || bh <= 2 {
            let p0 = vp.room_to_screen(rx0, ry0, game_origin, scale_x, scale_y);
            let p1 = vp.room_to_screen(rx1, ry1, game_origin, scale_x, scale_y);
            draw_list.add_rect(p0, p1, outline_col).filled(true).build();
            return;
        }
        if let Some(fc) = fill_col {
            let i0 = vp.room_to_screen(f64::from(bl + 1), f64::from(bt + 1), game_origin, scale_x, scale_y);
            let i1 = vp.room_to_screen(f64::from(br), f64::from(bb), game_origin, scale_x, scale_y);
            draw_list.add_rect(i0, i1, fc).filled(true).build();
        }
        let t0 = vp.room_to_screen(rx0, ry0, game_origin, scale_x, scale_y);
        let t1 = vp.room_to_screen(rx1, f64::from(bt + 1), game_origin, scale_x, scale_y);
        draw_list.add_rect(t0, t1, outline_col).filled(true).build();

        let b0 = vp.room_to_screen(rx0, f64::from(bb), game_origin, scale_x, scale_y);
        let b1 = vp.room_to_screen(rx1, ry1, game_origin, scale_x, scale_y);
        draw_list.add_rect(b0, b1, outline_col).filled(true).build();

        let l0 = vp.room_to_screen(rx0, f64::from(bt + 1), game_origin, scale_x, scale_y);
        let l1 = vp.room_to_screen(f64::from(bl + 1), f64::from(bb), game_origin, scale_x, scale_y);
        draw_list.add_rect(l0, l1, outline_col).filled(true).build();

        let r0 = vp.room_to_screen(f64::from(br), f64::from(bt + 1), game_origin, scale_x, scale_y);
        let r1 = vp.room_to_screen(rx1, f64::from(bb), game_origin, scale_x, scale_y);
        draw_list.add_rect(r0, r1, outline_col).filled(true).build();
    } else {
        let p0 = vp.room_to_screen(rx0, ry0, game_origin, scale_x, scale_y);
        let p1 = vp.room_to_screen(rx1, ry0, game_origin, scale_x, scale_y);
        let p2 = vp.room_to_screen(rx1, ry1, game_origin, scale_x, scale_y);
        let p3 = vp.room_to_screen(rx0, ry1, game_origin, scale_x, scale_y);
        if let Some(fc) = fill_col {
            draw_list.add_triangle(p0, p1, p2, fc).filled(true).build();
            draw_list.add_triangle(p0, p2, p3, fc).filled(true).build();
        }
        let s0 = [p0[0] - 0.5, p0[1] - 0.5];
        let s1 = [p1[0] - 0.5, p1[1] - 0.5];
        let s2 = [p2[0] - 0.5, p2[1] - 0.5];
        let s3 = [p3[0] - 0.5, p3[1] - 0.5];
        draw_list.add_line(s0, s1, outline_col).thickness(1.0).build();
        draw_list.add_line(s1, s2, outline_col).thickness(1.0).build();
        draw_list.add_line(s2, s3, outline_col).thickness(1.0).build();
        draw_list.add_line(s3, s0, outline_col).thickness(1.0).build();
    }
}

fn draw_hitboxes_opts(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    game: &Game,
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    show_player_hitbox: bool,
    show_hazard_hitbox: bool,
    show_solid_hitbox: bool,
    show_trigger_hitbox: bool,
    show_other_hitbox: bool,
    hitbox_shape: HitboxShapeMode,
    hitbox_fill_alpha: f32,
    include_ignored_with_sprites: bool,
    player_mask_override: Option<i32>,
    colors: &VisualColors,
    classifier: &ObjectClassifier,
    mesh_cache: &mut ColliderMeshCache,
) {
    let fill_alpha = (hitbox_fill_alpha.clamp(0.0, 0.9) * 255.0).round() as u8;
    let view_bounds = vp.visible_room_bounds(16.0);
    let player_rgb = VisualColors::rgb_u8(colors.hitbox_player);
    let hazard_rgb = VisualColors::rgb_u8(colors.hitbox_hazard);
    let solid_rgb = VisualColors::rgb_u8(colors.hitbox_solid);
    let trigger_rgb = VisualColors::rgb_u8(colors.hitbox_trigger);
    let other_rgb = VisualColors::rgb_u8(colors.hitbox_other);
    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let ix = inst.x.get().into_inner();
        let iy = inst.y.get().into_inner();
        if !ix.is_finite() || !iy.is_finite() {
            continue;
        }
        let obj_id = inst.object_index.get();
        let cat = classifier.category_of(obj_id);
        let mask_idx = if cat == HitboxCategory::Player {
            resolve_player_mask_sprite(game, inst, classifier, player_mask_override)
        } else {
            let m = inst.mask_index.get();
            if m >= 0 { m } else { inst.sprite_index.get() }
        };
        let (enabled, rgb) = match cat {
            HitboxCategory::Player => (show_player_hitbox, player_rgb),
            HitboxCategory::Hazard => (show_hazard_hitbox, hazard_rgb),
            HitboxCategory::Solid => (show_solid_hitbox, solid_rgb),
            HitboxCategory::Trigger => (show_trigger_hitbox, trigger_rgb),
            HitboxCategory::Other => (show_other_hitbox, other_rgb),
            HitboxCategory::Ignore => {
                if include_ignored_with_sprites
                    && show_other_hitbox
                    && mask_idx >= 0
                    && !classifier.is_explicitly_ignored(obj_id)
                {
                    (true, other_rgb)
                } else {
                    (false, [0, 0, 0])
                }
            },
        };
        if !enabled {
            continue;
        }

        let mask_sprite = game.assets.sprites.get_asset(mask_idx).map(|s| s.as_ref());
        let bbox_opt = compute_gm8_bbox_i32(inst, mask_sprite);
        if let Some([left, top, right, bottom]) = bbox_opt {
            if f64::from(right) + 1.0 < view_bounds[0]
                || f64::from(left) > view_bounds[2]
                || f64::from(bottom) + 1.0 < view_bounds[1]
                || f64::from(top) > view_bounds[3]
            {
                continue;
            }
        } else if cat != HitboxCategory::Player
            || ix < view_bounds[0]
            || ix > view_bounds[2]
            || iy < view_bounds[1]
            || iy > view_bounds[3]
        {
            continue;
        }

        let outline_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 235);
        let fill_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], fill_alpha);

        let draw_bbox = matches!(hitbox_shape, HitboxShapeMode::BoundingBox | HitboxShapeMode::Both);
        let draw_precise = matches!(hitbox_shape, HitboxShapeMode::Precise | HitboxShapeMode::Both);

        let inst_x = inst.x.get().round().to_i32();
        let inst_y = inst.y.get().round().to_i32();
        let mut drew_precise = false;
        if draw_precise {
            if let Some(sprite) = mask_sprite {
                if !sprite.colliders.is_empty() {
                    let xs_r = inst.image_xscale.get();
                    let ys_r = inst.image_yscale.get();
                    let angle_r = inst.image_angle.get();
                    let xs = xs_r.into_inner();
                    let ys = ys_r.into_inner();
                    let angle_deg = angle_r.into_inner();
                    if xs.is_finite() && ys.is_finite() && angle_deg.is_finite() {
                        let raw_img = inst.image_index.get().into_inner();
                        let coll_idx = if sprite.per_frame_colliders && raw_img.is_finite() {
                            (raw_img.floor() as i64).rem_euclid(sprite.colliders.len() as i64) as usize
                        } else {
                            0
                        };
                        if let Some(collider) = sprite.colliders.get(coll_idx) {
                            let use_exact_grid = bbox_opt.and_then(|[bl, bt, br, bb]| {
                                let bw = br - bl + 1;
                                let bh = bb - bt + 1;
                                if bw > 0
                                    && bh > 0
                                    && bw <= MAX_EXACT_GRID_DIM
                                    && bh <= MAX_EXACT_GRID_DIM
                                    && xs.abs() > 1e-9
                                    && ys.abs() > 1e-9
                                {
                                    Some([bl - inst_x, bt - inst_y, br - inst_x, bb - inst_y])
                                } else {
                                    None
                                }
                            });

                            if let Some(dx_bounds) = use_exact_grid {
                                let exact = mesh_cache.get_or_build_exact(
                                    mask_idx,
                                    coll_idx,
                                    sprite,
                                    collider,
                                    xs_r,
                                    ys_r,
                                    angle_r,
                                    dx_bounds,
                                );
                                let draw_grid_rect = |r: [i32; 4], col: ImColor32| {
                                    let rx0 = f64::from(inst_x + r[0]);
                                    let ry0 = f64::from(inst_y + r[1]);
                                    let rx1 = f64::from(inst_x + r[2]);
                                    let ry1 = f64::from(inst_y + r[3]);
                                    if vp.angle_deg == 0.0 {
                                        let p_min = vp.room_to_screen(rx0, ry0, game_origin, scale_x, scale_y);
                                        let p_max = vp.room_to_screen(rx1, ry1, game_origin, scale_x, scale_y);
                                        draw_list.add_rect(p_min, p_max, col).filled(true).build();
                                    } else {
                                        let p0 = vp.room_to_screen(rx0, ry0, game_origin, scale_x, scale_y);
                                        let p1 = vp.room_to_screen(rx1, ry0, game_origin, scale_x, scale_y);
                                        let p2 = vp.room_to_screen(rx1, ry1, game_origin, scale_x, scale_y);
                                        let p3 = vp.room_to_screen(rx0, ry1, game_origin, scale_x, scale_y);
                                        draw_list.add_triangle(p0, p1, p2, col).filled(true).build();
                                        draw_list.add_triangle(p0, p2, p3, col).filled(true).build();
                                    }
                                };
                                if fill_alpha > 0 {
                                    for &r in &exact.interior_rects {
                                        draw_grid_rect(r, fill_col);
                                    }
                                }
                                for &r in &exact.border_rects {
                                    draw_grid_rect(r, outline_col);
                                }
                                drew_precise = !exact.border_rects.is_empty() || !exact.interior_rects.is_empty();
                            } else {
                                let mesh = mesh_cache.get_or_build(mask_idx, coll_idx, sprite.revision, collider);
                                let angle = -angle_deg.to_radians();
                                let sin_a = angle.sin();
                                let cos_a = angle.cos();
                                let ox = f64::from(sprite.origin_x);
                                let oy = f64::from(sprite.origin_y);
                                let rx_base = f64::from(inst_x);
                                let ry_base = f64::from(inst_y);

                                let xform = |mx: f32, my: f32| -> [f32; 2] {
                                    let lx = (f64::from(mx) - ox) * xs;
                                    let ly = (f64::from(my) - oy) * ys;
                                    let rx = rx_base + lx * cos_a - ly * sin_a;
                                    let ry = ry_base + lx * sin_a + ly * cos_a;
                                    vp.room_to_screen(rx, ry, game_origin, scale_x, scale_y)
                                };

                                if fill_alpha > 0 {
                                    let axis_aligned = angle_deg == 0.0 && vp.angle_deg == 0.0;
                                    for r in &mesh.fill_rects {
                                        let p0 = xform(r[0], r[1]);
                                        let p2 = xform(r[2], r[3]);
                                        if axis_aligned {
                                            let rmin = [p0[0].min(p2[0]), p0[1].min(p2[1])];
                                            let rmax = [p0[0].max(p2[0]), p0[1].max(p2[1])];
                                            draw_list.add_rect(rmin, rmax, fill_col).filled(true).build();
                                        } else {
                                            let p1 = xform(r[2], r[1]);
                                            let p3 = xform(r[0], r[3]);
                                            draw_list.add_triangle(p0, p1, p2, fill_col).filled(true).build();
                                            draw_list.add_triangle(p0, p2, p3, fill_col).filled(true).build();
                                        }
                                    }
                                }
                                for (a, b) in &mesh.outline_segs {
                                    let sa = xform(a[0], a[1]);
                                    let sb = xform(b[0], b[1]);
                                    draw_list
                                        .add_line([sa[0] - 0.5, sa[1] - 0.5], [sb[0] - 0.5, sb[1] - 0.5], outline_col)
                                        .thickness(1.0)
                                        .build();
                                }
                                drew_precise = true;
                            }
                        }
                    }
                }
            }
        }

        if let Some(bounds) = bbox_opt {
            if draw_bbox || (draw_precise && !drew_precise) {
                let bbox_outline = if draw_precise && drew_precise {
                    ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 145)
                } else {
                    outline_col
                };
                let fc = (!drew_precise && fill_alpha > 0).then_some(fill_col);
                draw_crisp_room_bbox(draw_list, vp, bounds, game_origin, scale_x, scale_y, fc, bbox_outline);
            }
        }

        if cat == HitboxCategory::Player {
            let cross = ImColor32::from_rgba(255, 255, 255, 220);
            if vp.angle_deg == 0.0 {
                let h0 = vp.room_to_screen(f64::from(inst_x - 2), f64::from(inst_y), game_origin, scale_x, scale_y);
                let h1 = vp.room_to_screen(f64::from(inst_x + 3), f64::from(inst_y + 1), game_origin, scale_x, scale_y);
                draw_list.add_rect(h0, h1, cross).filled(true).build();

                let v0 = vp.room_to_screen(f64::from(inst_x), f64::from(inst_y - 2), game_origin, scale_x, scale_y);
                let v1 = vp.room_to_screen(f64::from(inst_x + 1), f64::from(inst_y), game_origin, scale_x, scale_y);
                draw_list.add_rect(v0, v1, cross).filled(true).build();

                let v2 = vp.room_to_screen(f64::from(inst_x), f64::from(inst_y + 1), game_origin, scale_x, scale_y);
                let v3 = vp.room_to_screen(f64::from(inst_x + 1), f64::from(inst_y + 3), game_origin, scale_x, scale_y);
                draw_list.add_rect(v2, v3, cross).filled(true).build();
            } else {
                let center = vp.room_to_screen(f64::from(inst_x) + 0.5, f64::from(inst_y) + 0.5, game_origin, scale_x, scale_y);
                draw_list
                    .add_line([center[0] - 3.0, center[1] - 0.5], [center[0] + 2.0, center[1] - 0.5], cross)
                    .thickness(1.0)
                    .build();
                draw_list
                    .add_line([center[0] - 0.5, center[1] - 3.0], [center[0] - 0.5, center[1] + 2.0], cross)
                    .thickness(1.0)
                    .build();
            }
        }
    }
}

fn draw_visual_triggers(
    draw_list: &imgui::DrawListMut<'_>,
    vp: &RoomViewport,
    game: &Game,
    game_origin: [f32; 2],
    scale_x: f32,
    scale_y: f32,
    fill_alpha_f: f32,
    show_labels: bool,
    show_invisible_colliders: bool,
    colors: &VisualColors,
    classifier: &ObjectClassifier,
) {
    let rgb = VisualColors::rgb_u8(colors.hitbox_trigger);
    let fill_alpha = (fill_alpha_f.clamp(0.18, 0.45) * 255.0).round() as u8;
    let fill_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], fill_alpha);
    let outline_col = ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 245);
    let view_bounds = vp.visible_room_bounds(16.0);
    let mut drawn_labels = 0usize;

    let mut iter = game.room.instance_list.iter_by_drawing();
    while let Some(handle) = iter.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(handle);
        let ix = inst.x.get().into_inner();
        let iy = inst.y.get().into_inner();
        if !ix.is_finite() || !iy.is_finite() {
            continue;
        }
        let obj_id = inst.object_index.get();
        let cat = classifier.category_of(obj_id);
        if classifier.is_explicitly_ignored(obj_id) || cat == HitboxCategory::Player {
            continue;
        }
        let mask_idx = {
            let m = inst.mask_index.get();
            if m >= 0 { m } else { inst.sprite_index.get() }
        };
        let is_trig = cat == HitboxCategory::Trigger;
        let is_invis =
            show_invisible_colliders && mask_idx >= 0 && (!inst.visible.get() || inst.image_alpha.get().into_inner() <= 0.05);
        if !is_trig && !is_invis {
            continue;
        }

        let mask_sprite = game.assets.sprites.get_asset(mask_idx).map(|s| s.as_ref());
        let bbox_opt = compute_gm8_bbox_i32(inst, mask_sprite);
        let label_pos = if let Some([left, top, right, bottom]) = bbox_opt {
            if f64::from(right) + 1.0 < view_bounds[0]
                || f64::from(left) > view_bounds[2]
                || f64::from(bottom) + 1.0 < view_bounds[1]
                || f64::from(top) > view_bounds[3]
            {
                continue;
            }
            draw_crisp_room_bbox(
                draw_list,
                vp,
                [left, top, right, bottom],
                game_origin,
                scale_x,
                scale_y,
                Some(fill_col),
                outline_col,
            );
            let p0 = vp.room_to_screen(f64::from(left), f64::from(top), game_origin, scale_x, scale_y);
            let p1 = vp.room_to_screen(f64::from(right + 1), f64::from(top), game_origin, scale_x, scale_y);
            let p2 = vp.room_to_screen(f64::from(right + 1), f64::from(bottom + 1), game_origin, scale_x, scale_y);
            let p3 = vp.room_to_screen(f64::from(left), f64::from(bottom + 1), game_origin, scale_x, scale_y);
            draw_list
                .add_line([p0[0] - 0.5, p0[1] - 0.5], [p2[0] - 0.5, p2[1] - 0.5], ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 120))
                .thickness(1.0)
                .build();
            draw_list
                .add_line([p1[0] - 0.5, p1[1] - 0.5], [p3[0] - 0.5, p3[1] - 0.5], ImColor32::from_rgba(rgb[0], rgb[1], rgb[2], 120))
                .thickness(1.0)
                .build();
            [p0[0], (p0[1] - 14.0).max(game_origin[1] + 2.0)]
        } else if is_trig {
            if ix < view_bounds[0] || ix > view_bounds[2] || iy < view_bounds[1] || iy > view_bounds[3] {
                continue;
            }
            let c = vp.room_to_screen(ix, iy, game_origin, scale_x, scale_y);
            let r = 8.0f32;
            let q0 = [c[0], c[1] - r];
            let q1 = [c[0] + r, c[1]];
            let q2 = [c[0], c[1] + r];
            let q3 = [c[0] - r, c[1]];
            draw_list.add_triangle(q0, q1, q2, fill_col).filled(true).build();
            draw_list.add_triangle(q0, q2, q3, fill_col).filled(true).build();
            draw_list.add_line(q0, q1, outline_col).thickness(1.5).build();
            draw_list.add_line(q1, q2, outline_col).thickness(1.5).build();
            draw_list.add_line(q2, q3, outline_col).thickness(1.5).build();
            draw_list.add_line(q3, q0, outline_col).thickness(1.5).build();
            [c[0] + 10.0, (c[1] - 7.0).max(game_origin[1] + 2.0)]
        } else {
            continue;
        };

        if show_labels && drawn_labels < 48 {
            drawn_labels += 1;
            let name: std::borrow::Cow<'_, str> = classifier
                .object_name(obj_id)
                .map(std::borrow::Cow::Borrowed)
                .unwrap_or_else(|| std::borrow::Cow::Owned(format!("obj_{}", obj_id)));
            let pill_max = [label_pos[0] + name.len() as f32 * 6.8 + 6.0, label_pos[1] + 14.0];
            draw_list
                .add_rect([label_pos[0] - 2.0, label_pos[1] - 1.0], pill_max, ImColor32::from_rgba(10, 12, 18, 200))
                .rounding(3.0)
                .filled(true)
                .build();
            draw_list.add_text([label_pos[0] + 1.0, label_pos[1]], outline_col, name.as_ref());
        }
    }
}

fn draw_fps_hud(
    draw_list: &imgui::DrawListMut<'_>,
    game_origin: [f32; 2],
    game_max: [f32; 2],
    settings: &ReplaySettings,
    hud: &OverlayHudInfo<'_>,
) {
    let text = match (settings.unlimited_fps, hud.total_frames > 0) {
        (true, true) => {
            format!("FPS: {:.1} (Unlimited) | Frame: {}/{}", hud.measured_fps, hud.current_frame, hud.total_frames)
        },
        (true, false) => format!("FPS: {:.1} (Unlimited) | Frame: {}", hud.measured_fps, hud.current_frame),
        (false, true) => format!(
            "FPS: {:.1} (Target: {:.0}, {:.2}x) | Frame: {}/{}",
            hud.measured_fps, hud.target_fps, settings.playback_speed, hud.current_frame, hud.total_frames
        ),
        (false, false) => format!(
            "FPS: {:.1} (Target: {:.0}, {:.2}x) | Frame: {}",
            hud.measured_fps, hud.target_fps, settings.playback_speed, hud.current_frame
        ),
    };
    let pos = [game_origin[0] + 8.0, game_origin[1] + 8.0];
    let bg_max = [
        (pos[0] + text.len() as f32 * 7.2 + 12.0).min(game_max[0] - 6.0),
        (pos[1] + 21.0).min(game_max[1] - 6.0),
    ];
    draw_list
        .with_clip_rect_intersect(game_origin, game_max, || {
            draw_list
                .add_rect([pos[0] - 4.0, pos[1] - 3.0], bg_max, ImColor32::from_rgba(12, 16, 22, 195))
                .rounding(4.0)
                .filled(true)
                .build();
            draw_list.add_text(pos, ImColor32::from_rgba(235, 245, 255, 245), &text);
        });
}

fn draw_record_frames_hud(
    draw_list: &imgui::DrawListMut<'_>,
    game_origin: [f32; 2],
    game_max: [f32; 2],
    params: &RecordOverlayParams<'_>,
) {
    let base = if params.current_frame < params.total_frames {
        let mode = if params.is_read_only { "RO" } else { "STEP" };
        format!("Frame: {}/{} [{}]", params.current_frame, params.total_frames, mode)
    } else if params.is_read_only {
        format!("Frame: {}/{} [RO]", params.current_frame, params.total_frames)
    } else {
        format!("Frame: {} [REC]", params.current_frame)
    };
    let text = if params.show_fps_in_frames {
        format!("{} | FPS: {:.0}", base, params.measured_fps.round())
    } else {
        base
    };
    let pos = [game_origin[0] + 8.0, game_origin[1] + 8.0];
    let bg_max = [
        (pos[0] + text.len() as f32 * 7.4 + 12.0).min(game_max[0] - 6.0),
        (pos[1] + 21.0).min(game_max[1] - 6.0),
    ];
    let text_col = if params.current_frame < params.total_frames && !params.is_read_only {
        ImColor32::from_rgba(255, 220, 120, 250)
    } else {
        ImColor32::from_rgba(210, 255, 225, 245)
    };
    draw_list.with_clip_rect_intersect(game_origin, game_max, || {
        draw_list
            .add_rect([pos[0] - 4.0, pos[1] - 3.0], bg_max, ImColor32::from_rgba(12, 18, 16, 195))
            .rounding(4.0)
            .filled(true)
            .build();
        draw_list.add_text(pos, text_col, &text);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::View;
    use crate::math::Real;

    #[test]
    fn start_markers_are_not_star_hazards() {
        for name in ["warpStart", "playerStart", "oRestartMarker", "bulletguarder"] {
            assert!(!is_hazard_name(name));
        }
        for name in ["DecoStarLL","DecoStarL","DecoStarM","DecoStarS","DecoStarSS"] {assert!(!is_hazard_name(name));}
        for name in ["star", "oFallingStar", "StarProjectile", "spikeStart"] {
            assert!(is_hazard_name(name));
        }
    }

    #[test]
    fn collider_mesh_extracts_merged_rects_and_edges() {
        let mut data = vec![false; 16];
        // 2x2 solid block at (1,1)..(3,3) inside 4x4 collider
        data[1 * 4 + 1] = true;
        data[1 * 4 + 2] = true;
        data[2 * 4 + 1] = true;
        data[2 * 4 + 2] = true;
        let coll = Collider {
            width: 4,
            height: 4,
            bbox_left: 1,
            bbox_right: 2,
            bbox_top: 1,
            bbox_bottom: 2,
            data: data.into_boxed_slice(),
        };
        let mesh = build_collider_mesh(&coll);
        assert_eq!(mesh.fill_rects.len(), 1);
        assert_eq!(mesh.fill_rects[0], [1.0, 1.0, 3.0, 3.0]);
        assert_eq!(mesh.outline_segs.len(), 4);
    }

    #[test]
    fn room_to_screen_inverts_rotated_view_transform() {
        let view = View {
            visible: true,
            source_x: 100,
            source_y: 50,
            source_w: 400,
            source_h: 300,
            port_x: 20,
            port_y: 10,
            port_w: 800,
            port_h: 600,
            angle: Real::from(25.0),
            follow_target: -1,
            follow_hborder: 0,
            follow_vborder: 0,
            follow_hspeed: 0,
            follow_vspeed: 0,
        };
        let vp = RoomViewport {
            src_x: f64::from(view.source_x),
            src_y: f64::from(view.source_y),
            src_w: f64::from(view.source_w),
            src_h: f64::from(view.source_h),
            angle_deg: view.angle.into_inner(),
            port_x: f64::from(view.port_x),
            port_y: f64::from(view.port_y),
            port_w: f64::from(view.port_w),
            port_h: f64::from(view.port_h),
        };
        let (rx, ry) = view.transform_point(420, 310);
        let screen = vp.room_to_screen(f64::from(rx), f64::from(ry), [0.0, 0.0], 1.0, 1.0);
        assert!((screen[0] - 420.0).abs() <= 1.5, "got {}", screen[0]);
        assert!((screen[1] - 310.0).abs() <= 1.5, "got {}", screen[1]);
    }

    #[test]
    fn room_viewport_screen_to_room_roundtrips_with_rotation() {
        for angle in [0.0, 30.0] {
            let vp = RoomViewport {
                src_x: 100.0,
                src_y: 50.0,
                src_w: 400.0,
                src_h: 300.0,
                angle_deg: angle,
                port_x: 20.0,
                port_y: 10.0,
                port_w: 800.0,
                port_h: 600.0,
            };
            let origin = [40.0, 25.0];
            let (sx_scale, sy_scale) = (1.25, 1.5);
            let orig_r = (265.5, 192.25);
            let scr = vp.room_to_screen(orig_r.0, orig_r.1, origin, sx_scale, sy_scale);
            let back = vp.screen_to_room(scr[0], scr[1], origin, sx_scale, sy_scale).unwrap();
            assert!((back.0 - orig_r.0).abs() < 1e-3, "angle={} x={}", angle, back.0);
            assert!((back.1 - orig_r.1).abs() < 1e-3, "angle={} y={}", angle, back.1);
            assert!(vp.screen_to_room(origin[0] - 5.0, scr[1], origin, sx_scale, sy_scale).is_none());
        }
    }

    #[test]
    fn object_name_classification_heuristics() {
        assert!(score_player_name("objPlayer") > 0);
        assert!(score_player_name("player") > 0);
        assert_eq!(score_player_name("playerKiller"), 0);
        assert!(is_hazard_name("playerKiller"));
        assert!(is_hazard_name("cherry"));
        assert!(is_hazard_name("bossBullet"));
        assert!(!is_hazard_name("Movetrapblock"));
        assert!(is_solid_name("Movetrapblock"));
        assert!(is_hazard_name("TrapSpikeUp"));
        assert!(is_player_projectile_name("playerBullet"));
    }

    #[test]
    fn trigger_classification_detects_trigger_names_and_overrides() {
        assert!(is_trigger_name("objTrigger1"));
        assert!(is_trigger_name("freeTrigger"));
        assert!(is_trigger_name("trgDoor"));
        assert!(is_trigger_name("objWarp"));
        assert!(!is_trigger_name("objPlayer"));
        assert!(!is_trigger_name("objCherry"));
        assert_eq!(ObjectOverride::from_str("trigger"), Some(ObjectOverride::Trigger));
        assert_eq!(ObjectOverride::Trigger.as_str(), "trigger");
    }

    #[test]
    fn compute_instance_bbox_rejects_empty_transparent_and_nan_without_mutating() {
        let transparent_spr = Sprite {
            name: gml::String::from("spr_empty".to_owned()),
            frames: Vec::new(),
            colliders: Vec::new(),
            width: 32,
            height: 32,
            origin_x: 0,
            origin_y: 0,
            per_frame_colliders: false,
            // Completely transparent sprites yield bbox_left > bbox_right in make_bbox
            bbox_left: 31,
            bbox_right: 0,
            bbox_top: 31,
            bbox_bottom: 0,
            revision: 0,
        };
        let inst = Instance::new_dummy(None);
        inst.bbox_is_stale.set(true);
        assert_eq!(compute_instance_bbox(&inst, Some(&transparent_spr)), None);
        assert!(inst.bbox_is_stale.get());

        let valid_spr = Sprite {
            name: gml::String::from("spr_box".to_owned()),
            frames: Vec::new(),
            colliders: Vec::new(),
            width: 16,
            height: 16,
            origin_x: 0,
            origin_y: 0,
            per_frame_colliders: false,
            bbox_left: 0,
            bbox_right: 15,
            bbox_top: 0,
            bbox_bottom: 15,
            revision: 0,
        };
        inst.x.set(Real::from(10.0));
        inst.y.set(Real::from(20.0));
        assert_eq!(compute_instance_bbox(&inst, Some(&valid_spr)), Some([10.0, 20.0, 25.0, 35.0]));
        assert!(inst.bbox_is_stale.get());

        inst.x.set(Real::from(f64::NAN));
        assert_eq!(compute_instance_bbox(&inst, Some(&valid_spr)), None);
        assert!(inst.bbox_is_stale.get());
    }

    fn make_solid_rect_sprite(
        width: u32,
        height: u32,
        origin_x: i32,
        origin_y: i32,
        left: u32,
        top: u32,
        right: u32,
        bottom: u32,
    ) -> (Sprite, Collider) {
        let mut data = vec![false; (width * height) as usize];
        for y in top..=bottom {
            for x in left..=right {
                data[(y * width + x) as usize] = true;
            }
        }
        let coll = Collider {
            width,
            height,
            bbox_left: left,
            bbox_right: right,
            bbox_top: top,
            bbox_bottom: bottom,
            data: data.into_boxed_slice(),
        };
        let spr = Sprite {
            name: gml::String::from("maskPlayer".to_owned()),
            frames: Vec::new(),
            colliders: vec![coll.clone()],
            width,
            height,
            origin_x,
            origin_y,
            per_frame_colliders: false,
            bbox_left: left,
            bbox_right: right,
            bbox_top: top,
            bbox_bottom: bottom,
            revision: 0,
        };
        (spr, coll)
    }

    fn count_covered_pixels(mesh: &ExactGridMesh, inst_x: i32, inst_y: i32) -> (std::collections::HashSet<(i32, i32)>, std::collections::HashSet<(i32, i32)>) {
        let mut borders = std::collections::HashSet::new();
        for &[dx0, dy0, dx1, dy1] in &mesh.border_rects {
            for dy in dy0..dy1 {
                for dx in dx0..dx1 {
                    assert!(borders.insert((inst_x + dx, inst_y + dy)), "duplicate border pixel ({}, {})", dx, dy);
                }
            }
        }
        let mut interiors = std::collections::HashSet::new();
        for &[dx0, dy0, dx1, dy1] in &mesh.interior_rects {
            for dy in dy0..dy1 {
                for dx in dx0..dx1 {
                    let pt = (inst_x + dx, inst_y + dy);
                    assert!(interiors.insert(pt), "duplicate interior pixel ({}, {})", dx, dy);
                    assert!(!borders.contains(&pt), "pixel ({}, {}) in both border and interior", dx, dy);
                }
            }
        }
        (borders, interiors)
    }

    #[test]
    fn player_mask_standing_on_floor_matches_gm8_and_never_overlaps_floor() {
        // 32x32 maskPlayer: 11x21 solid mask [12..=22, 11..=31], origin=(17, 23)
        let (spr, coll) = make_solid_rect_sprite(32, 32, 17, 23, 12, 11, 22, 31);
        let inst = Instance::new_dummy(None);
        inst.x.set(Real::from(19.4));
        inst.y.set(Real::from(18.0));

        let bbox = compute_gm8_bbox_i32(&inst, Some(&spr)).expect("valid bbox");
        assert_eq!(bbox, [14, 6, 24, 26]);

        let inst_x = inst.x.get().round().to_i32();
        let inst_y = inst.y.get().round().to_i32();
        assert_eq!((inst_x, inst_y), (19, 18));

        let dx_bounds = [bbox[0] - inst_x, bbox[1] - inst_y, bbox[2] - inst_x, bbox[3] - inst_y];
        let mesh = build_exact_gm8_grid_mesh(
            &coll,
            spr.origin_x,
            spr.origin_y,
            inst.image_xscale.get(),
            inst.image_yscale.get(),
            inst.image_angle.get(),
            dx_bounds,
        );
        assert_eq!(mesh.interior_rects, vec![[-4, -11, 5, 8]]);

        let (borders, interiors) = count_covered_pixels(&mesh, inst_x, inst_y);
        assert_eq!(borders.len() + interiors.len(), 11 * 21);

        // Floor starts at y = 27: hitbox must never paint on y >= 27 or x >= 25
        for &(px, py) in borders.iter().chain(interiors.iter()) {
            assert!((14..=24).contains(&px), "unexpected x={}", px);
            assert!((6..=26).contains(&py), "unexpected y={} overlaps floor!", py);
        }
    }

    #[test]
    fn player_mask_negative_xscale_and_subpixels_match_gm8_check_collision_bijection() {
        let (spr, coll) = make_solid_rect_sprite(32, 32, 17, 23, 12, 11, 21, 31);
        let inst = Instance::new_dummy(None);
        for &(x, y, xs) in &[(13.4, 20.4, -1.0), (13.5, 20.5, -1.0), (14.5, 21.5, -1.0), (19.6, 17.5, 1.0)] {
            inst.x.set(Real::from(x));
            inst.y.set(Real::from(y));
            inst.image_xscale.set(Real::from(xs));
            inst.bbox_is_stale.set(true);
            inst.update_bbox(Some(&spr));

            let gm_bbox = [
                inst.bbox_left.get(),
                inst.bbox_top.get(),
                inst.bbox_right.get(),
                inst.bbox_bottom.get(),
            ];
            assert_eq!(compute_gm8_bbox_i32(&inst, Some(&spr)), Some(gm_bbox));

            let inst_x = inst.x.get().round().to_i32();
            let inst_y = inst.y.get().round().to_i32();
            let dx_bounds = [
                gm_bbox[0] - inst_x,
                gm_bbox[1] - inst_y,
                gm_bbox[2] - inst_x,
                gm_bbox[3] - inst_y,
            ];
            let mesh = build_exact_gm8_grid_mesh(
                &coll,
                spr.origin_x,
                spr.origin_y,
                inst.image_xscale.get(),
                inst.image_yscale.get(),
                inst.image_angle.get(),
                dx_bounds,
            );
            let (borders, interiors) = count_covered_pixels(&mesh, inst_x, inst_y);
            let angle = inst.image_angle.get().to_radians();
            let sin_a = angle.sin().into_inner();
            let cos_a = angle.cos().into_inner();

            for py in -20..=60 {
                for px in -20..=60 {
                    let in_gm8 = px >= gm_bbox[0]
                        && px <= gm_bbox[2]
                        && py >= gm_bbox[1]
                        && py <= gm_bbox[3]
                        && coll.check_collision_point_precise(
                            px,
                            py,
                            inst_x,
                            inst_y,
                            spr.origin_x,
                            spr.origin_y,
                            inst.image_xscale.get(),
                            inst.image_yscale.get(),
                            sin_a,
                            cos_a,
                        );
                    let in_mesh = borders.contains(&(px, py)) || interiors.contains(&(px, py));
                    assert_eq!(in_mesh, in_gm8, "mismatch at ({}, {}) for ({}, {}, xs={})", px, py, x, y, xs);
                }
            }
        }
    }

    #[test]
    fn triangular_spike_and_rotated_collider_match_gm8_pixel_for_pixel() {
        let mut data = vec![false; 32 * 32];
        for y in 0..32i32 {
            let half = y / 2;
            for x in 0..32i32 {
                if (x - 15).abs() <= half {
                    data[(y as usize) * 32 + (x as usize)] = true;
                }
            }
        }
        let coll = Collider {
            width: 32,
            height: 32,
            bbox_left: 0,
            bbox_right: 30,
            bbox_top: 0,
            bbox_bottom: 31,
            data: data.into_boxed_slice(),
        };
        let spr = Sprite {
            name: gml::String::from("sprSpike".to_owned()),
            frames: Vec::new(),
            colliders: vec![coll.clone()],
            width: 32,
            height: 32,
            origin_x: 16,
            origin_y: 16,
            per_frame_colliders: false,
            bbox_left: 0,
            bbox_right: 30,
            bbox_top: 0,
            bbox_bottom: 31,
            revision: 0,
        };
        let inst = Instance::new_dummy(None);
        inst.x.set(Real::from(24.0));
        inst.y.set(Real::from(24.0));

        for &(xs, angle_deg) in &[(1.0, 0.0), (-1.0, 0.0), (1.0, 90.0), (1.0, 45.0)] {
            inst.image_xscale.set(Real::from(xs));
            inst.image_angle.set(Real::from(angle_deg));
            inst.bbox_is_stale.set(true);
            inst.update_bbox(Some(&spr));
            let gm_bbox = [
                inst.bbox_left.get(),
                inst.bbox_top.get(),
                inst.bbox_right.get(),
                inst.bbox_bottom.get(),
            ];
            assert_eq!(compute_gm8_bbox_i32(&inst, Some(&spr)), Some(gm_bbox));

            let inst_x = inst.x.get().round().to_i32();
            let inst_y = inst.y.get().round().to_i32();
            let dx_bounds = [
                gm_bbox[0] - inst_x,
                gm_bbox[1] - inst_y,
                gm_bbox[2] - inst_x,
                gm_bbox[3] - inst_y,
            ];
            let mesh = build_exact_gm8_grid_mesh(
                &coll,
                spr.origin_x,
                spr.origin_y,
                inst.image_xscale.get(),
                inst.image_yscale.get(),
                inst.image_angle.get(),
                dx_bounds,
            );
            let (borders, interiors) = count_covered_pixels(&mesh, inst_x, inst_y);
            let angle = inst.image_angle.get().to_radians();
            let sin_a = angle.sin().into_inner();
            let cos_a = angle.cos().into_inner();

            for py in -20..=80 {
                for px in -20..=80 {
                    let in_gm8 = px >= gm_bbox[0]
                        && px <= gm_bbox[2]
                        && py >= gm_bbox[1]
                        && py <= gm_bbox[3]
                        && coll.check_collision_point_precise(
                            px,
                            py,
                            inst_x,
                            inst_y,
                            spr.origin_x,
                            spr.origin_y,
                            inst.image_xscale.get(),
                            inst.image_yscale.get(),
                            sin_a,
                            cos_a,
                        );
                    let in_mesh = borders.contains(&(px, py)) || interiors.contains(&(px, py));
                    assert_eq!(in_mesh, in_gm8, "spike mismatch at ({}, {}) xs={} angle={}", px, py, xs, angle_deg);
                }
            }
        }
    }

    #[test]
    fn player_mask_auto_detection_picks_mask_player() {
        assert!(score_player_mask_sprite_name("maskPlayer") >= 1000);
        assert!(score_player_mask_sprite_name("sPlayerMask") >= 1000);
        assert!(score_player_mask_sprite_name("maskKid") >= 900);
        assert_eq!(score_player_mask_sprite_name("maskPlayerFlip"), 0);
        assert_eq!(score_player_mask_sprite_name("sPlayerIdle"), 0);
        assert_eq!(score_player_mask_sprite_name("sPlayerFall"), 0);
        assert_eq!(score_player_mask_sprite_name("sprKillerMask"), 0);
        assert!(score_player_mask_sprite_name("sprCustomPlayerMask") > 0);

        let inst = Instance::new_dummy(None);
        assert_eq!(inst.last_collision_mask.get(), -1);
    }

    #[test]
    fn kinematic_bullet_extrapolation_handles_gravity_and_friction() {
        let straight = extrapolate_kinematic_steps(10.0, 20.0, 3.0, -4.0, 5.0, 0.0, 0.0, 270.0, 4, -100.0, -100.0, 500.0, 500.0);
        assert_eq!(straight.len(), 5);
        assert_eq!(straight[0].step_offset, 0);
        assert!((straight[0].x - 10.0).abs() < 1e-5);
        assert!((straight[4].x - 22.0).abs() < 1e-5);
        assert!((straight[4].y - 4.0).abs() < 1e-5);

        // Downward gravity (270 deg => sin = -1 => vspeed increases by +0.5/frame)
        let arc = extrapolate_kinematic_steps(0.0, 0.0, 2.0, -1.0, 2.236, 0.0, 0.5, 270.0, 3, -100.0, -100.0, 500.0, 500.0);
        assert_eq!(arc.len(), 4);
        assert!((arc[1].y - (-0.5)).abs() < 1e-4);
        assert!((arc[2].y - (-0.5)).abs() < 1e-4);
        assert!((arc[3].y - 0.0).abs() < 1e-4);

        // Friction = 1.5 on speed 3.0 => stops after 2 frames
        let fric = extrapolate_kinematic_steps(0.0, 0.0, 3.0, 0.0, 3.0, 1.5, 0.0, 270.0, 4, -100.0, -100.0, 500.0, 500.0);
        assert_eq!(fric.len(), 5);
        assert!((fric[1].x - 1.5).abs() < 1e-4);
        assert!((fric[2].x - 1.5).abs() < 1e-4);
        assert!((fric[4].x - 1.5).abs() < 1e-4);
    }

    #[test]
    fn trajectory_cache_simplifies_collinear_splits_teleports_and_caps_dots() {
        let mut traj: Vec<Option<TrajectoryPoint>> = Vec::new();
        // Straight run of 50 frames along X (collinear) with one action frame at i=25
        for i in 0..50 {
            traj.push(Some(TrajectoryPoint {
                room_id: 1,
                x: 100.0 + i as f32 * 3.0,
                y: 200.0,
                is_action_frame: i == 25,
            }));
        }
        // Teleport jump (>96 px) at i=50..55 in same room
        for i in 0..5 {
            traj.push(Some(TrajectoryPoint {
                room_id: 1,
                x: 500.0 + i as f32 * 2.0,
                y: 400.0,
                is_action_frame: false,
            }));
        }

        let (runs, actions, dots) = build_trajectory_span_cache(&traj, 1, 0..traj.len(), false);
        assert_eq!(runs.len(), 2, "teleport should split into 2 polyline runs");
        assert!(runs[0].pts.len() <= 3, "collinear run should collapse intermediate non-action vertices (got {})", runs[0].pts.len());
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0], [100.0 + 25.0 * 3.0, 200.0]);
        assert!(!dots.is_empty());

        // Long trajectory of 1000 moving points -> dots should be capped to <= 240
        let long_traj: Vec<Option<TrajectoryPoint>> = (0..1000)
            .map(|i| {
                Some(TrajectoryPoint {
                    room_id: 2,
                    x: i as f32 * 1.5,
                    y: (i as f32 * 0.1).sin() * 20.0,
                    is_action_frame: false,
                })
            })
            .collect();
        let (_lruns, _lacts, ldots) = build_trajectory_span_cache(&long_traj, 2, 0..1000, false);
        assert!(ldots.len() <= 240, "expected capped dots <= 240, got {}", ldots.len());
    }

    #[test]
    fn collider_mesh_cache_invalidates_on_origin_and_revision_change() {
        let (mut spr, coll) = make_solid_rect_sprite(32, 32, 0, 0, 0, 0, 15, 15);
        spr.revision = 1;
        let mut cache = ColliderMeshCache::new();
        let xscale = Real::from(1.0);
        let yscale = Real::from(1.0);
        let angle = Real::from(0.0);

        let inst = Instance::new_dummy(None);
        let b1 = compute_gm8_bbox_i32(&inst, Some(&spr)).expect("bbox 1");
        let mesh1 = cache
            .get_or_build_exact(5, 0, &spr, &coll, xscale, yscale, angle, b1)
            .interior_rects
            .clone();
        assert!(!mesh1.is_empty());

        // Simulate sprite_set_offset(5, 8, 8)
        spr.origin_x = 8;
        spr.origin_y = 8;
        spr.revision = 2;
        let b2 = compute_gm8_bbox_i32(&inst, Some(&spr)).expect("bbox 2");
        assert_eq!(b2, [-8, -8, 7, 7]);
        let mesh2 = cache
            .get_or_build_exact(5, 0, &spr, &coll, xscale, yscale, angle, b2)
            .interior_rects
            .clone();
        assert_ne!(mesh1, mesh2, "cache must reflect shifted origin immediately");
        assert_eq!(mesh2, vec![[-7, -7, 7, 7]]);
    }
}

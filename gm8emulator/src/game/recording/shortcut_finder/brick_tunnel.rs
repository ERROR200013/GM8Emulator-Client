use super::*;

// A horizontal projectile can open the NEXT row only by hitting a brick
// spanning both rows. Find those firing lanes, then search real game inputs.
fn lanes(tiles: &[[i32; 4]], start: (i32, i32), goal: (i32, i32)) -> Option<Vec<(i32, i32)>> {
    let size = tiles.iter().map(|b| b[3] - b[1] + 1).min()?;
    if size < 16 || tiles.len() < 64 || start.1 - goal.1 < 3 * size {
        return None;
    }
    let mut ceiling =
        tiles.iter().filter(|b| b[0] <= start.0 && b[2] >= start.0 && b[3] < start.1).map(|b| b[3] + 1).max()?;
    let mut x = start.0;
    let mut path = vec![];
    while ceiling > goal.1 {
        let y = ceiling + size / 2;
        let b = tiles
            .iter()
            .filter(|b| b[1] < ceiling && b[3] >= y)
            .min_by_key(|b| (b[1], (x - (b[0] + b[2]) / 2).abs()))?;
        x = (b[0] + b[2]) / 2;
        path.push((x, y));
        ceiling = b[1];
    }
    path.push((goal.0, goal.1.max(ceiling + size / 2)));
    (path.len() >= 4).then_some(path)
}

#[derive(Clone)]
struct Branch {
    snap: Rc<FastSearchSnapshot>,
    path: Vec<u16>,
    held: u16,
    lane: usize,
    score: i32,
    key: (i32, i32, i32),
}

fn bullet_moving_toward(hspeed: f64, dir: i32) -> bool {
    hspeed.abs() > 1e-4 && (if hspeed > 0.0 { 1 } else { -1 }) == dir
}

fn brick_in_shot_span(l: i32, r: i32, x: i32, tx: i32, dir: i32) -> bool {
    if dir > 0 {
        r > x && l <= tx + 1
    } else if dir < 0 {
        l < x && r >= tx - 1
    } else {
        false
    }
}

fn brick_bbox_i32(g: &Game, inst: &crate::instance::Instance) -> Option<[i32; 4]> {
    let mask = if inst.mask_index.get() >= 0 { inst.mask_index.get() } else { inst.sprite_index.get() };
    compute_gm8_bbox_i32(inst, g.assets.sprites.get_asset(mask).map(|s| s.as_ref()))
}

pub(in super::super) struct Tunnel {
    brick: i32,
    bullet: i32,
    djump_fid: Option<usize>,
    start: i32,
    door: [i32; 4],
    dest: i32,
    lanes: Vec<(i32, i32)>,
    front: Vec<Branch>,
    next: Vec<Branch>,
    action: usize,
    best: i32,
    improved: usize,
}

impl Tunnel {
    pub(super) fn detect(
        g: &Game,
        goal: ShortcutGoalMode,
        snap: Rc<FastSearchSnapshot>,
        held: u16,
        start: (f64, f64),
    ) -> Option<Self> {
        let ShortcutGoalMode::SpecificEntry { room_id, object_index, bbox: door } = goal else { return None };
        if room_id != g.room.id {
            return None;
        }
        let view = g.room.views.iter().find(|v| v.visible && v.source_w > 0 && v.source_h > 0)?;
        let sector = |x: i32, y: i32| (x.div_euclid(view.source_w), y.div_euclid(view.source_h));
        let p = (start.0.round() as i32, start.1.round() as i32);
        let target = ((door[0] + door[2]) / 2, door[3] - 15);
        if sector(p.0, p.1) != sector(target.0, target.1) {
            return None;
        }
        let brick =
            g.assets.objects.iter().position(|o| {
                o.as_ref().is_some_and(|o| o.name.decode(g.encoding).eq_ignore_ascii_case("BreakBlock"))
            })? as i32;
        let mut tiles = vec![];
        let mut dest = None;
        let mut it = g.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let oid = i.object_index.get();
            if oid != brick && oid != object_index {
                continue;
            }
            let m = if i.mask_index.get() >= 0 { i.mask_index.get() } else { i.sprite_index.get() };
            let Some(b) = compute_gm8_bbox_i32(i, g.assets.sprites.get_asset(m).map(|s| s.as_ref())) else {
                continue;
            };
            if oid == object_index && b == door {
                dest = Some(i.fields.borrow().get(&g.compiler.find_field_id(b"roomTo")?)?.get(0)?.as_real()?.to_i32());
            } else if oid == brick && i.solid.get() && sector(b[0], b[1]) == sector(p.0, p.1) {
                tiles.push(b);
            }
        }
        let lanes = lanes(&tiles, p, target)?;
        #[cfg(test)]
        println!("BRUTE TUNNEL {lanes:?}");
        let root = Branch { snap, path: vec![], held, lane: 0, score: 0, key: (0, 0, 0) };
        let bullet = g.assets.objects.iter().position(|o| {
            o.as_ref().is_some_and(|o| o.name.decode(g.encoding).eq_ignore_ascii_case("bullet"))
        })? as i32;
        let djump_fid = g.compiler.find_field_id(b"djump");
        Some(Self {
            brick,
            bullet,
            djump_fid,
            start: p.0,
            door,
            dest: dest?,
            lanes,
            front: vec![root],
            next: vec![],
            action: 0,
            best: i32::MIN,
            improved: 0,
        })
    }

    #[cfg(test)]
    pub(in super::super) fn partial(&self) -> &[u16] {
        self.front.first().map_or(&[], |b| b.path.as_slice())
    }

    // Extra bullets past the opening destroy the floor of a continuing
    // climb. Subtract shots still in flight before firing another.
    fn need_shot(&self, g: &Game, lane: usize, x: i32) -> bool {
        let (tx, ty) = self.lanes[lane];
        let Some(&(nx, _)) = self.lanes.get(lane + 1) else { return true };
        let dir = (tx - x).signum();
        if (nx - tx).signum() != dir {
            return true;
        }
        let mut count = 0;
        let mut it = g.room.instance_list.iter_by_identity(self.brick);
        while let Some(h) = it.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let Some([l, t, r, b]) = brick_bbox_i32(g, i) else { continue };
            if ty >= t && ty <= b && brick_in_shot_span(l, r, x, tx, dir) {
                count += 1;
            }
        }
        let mut it = g.room.instance_list.iter_by_identity(self.bullet);
        while let Some(h) = it.next(&g.room.instance_list) {
            let i = g.room.instance_list.get(h);
            let hspd = i.hspeed.get().into_inner();
            if bullet_moving_toward(hspd, dir)
                && (i.y.get().to_i32() - ty).abs() < 13
                && (i.x.get().to_i32() - tx) * dir <= 0
            {
                count -= 1;
            }
        }
        count > 0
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
        const N: usize = 13;
        if self.front.is_empty() {
            return CombatResult::Exhausted;
        }
        let node = &self.front[self.action / N];
        let k = self.action % N;
        node.snap.restore(g);
        *att += 1;
        let mut held = node.held;
        let mut lane = node.lane;
        let mut path = node.path.clone();
        let mut alive = true;
        for t in 0..8 {
            let Some((_, _, xx, yy, _, vy)) = inspect_player_basic(g, c) else {
                alive = false;
                break;
            };
            let (x, y) = (xx.round() as i32, yy.round() as i32);
            let (tx, ty) = self.lanes[lane];
            let dx = tx - x;
            let mut mask = if (10..12).contains(&k) {
                if dx > 0 { MASK_LEFT } else { MASK_RIGHT }
            } else if dx.abs() <= 2 || ((6..=9).contains(&k) && t < 6) {
                0
            } else if dx > 0 {
                MASK_RIGHT
            } else {
                MASK_LEFT
            };
            if (ty - y).abs() <= 11 && !(10..12).contains(&k) && self.need_shot(g,lane,x) {
                mask |= MASK_SHOOT_TAP;
            }
            if x >= self.door[0] && x <= self.door[2] && y >= self.door[1] && y <= self.door[3] && path.len() % 14 == 0 {
                mask |= MASK_UP;
            }
            mask |= match k {
                // Release once near the apex; a re-press too early wastes
                // the second jump before we can clear the lip.
                12 if yy > f64::from(ty+8) && (held&MASK_JUMP==0 || vy < -1.) => MASK_JUMP,
                1 | 6 | 10 if t == 0 => MASK_JUMP_TAP,
                2 | 8 if t < 4 => MASK_JUMP,
                3 | 7 | 11 if t == 0 => MASK_JUMP_REPRESS,
                3 | 7 | 11 => MASK_JUMP,
                4 if t == 4 => MASK_JUMP_TAP,
                5 if t >= 4 => MASK_JUMP,
                _ => 0,
            };
            let (frame, nh) = build_frame_from_mask(held, mask, v, m);
            held = nh;
            path.push(mask);
            *sim += 1;
            if !step_sim_frame(g, &frame) {
                alive = false;
                break;
            }
            if g.room.id == self.dest && g.room.id != a.room_id {
                return CombatResult::Cleared(path, self.dest);
            }
            if g.room.id != a.room_id || has_death_obj_only(g, &a.death_obj_flags) {
                alive = false;
                break;
            }
            if let Some((_, _, nx_f, ny_f, _, _)) = inspect_player_basic(g, c) {
                let (nx_i, ny_i) = (nx_f.round() as i32, ny_f.round() as i32);
                if (tx - nx_i).abs() <= 16 && (ty - ny_i).abs() <= 15 && lane + 1 < self.lanes.len() {
                    lane += 1;
                }
            }
        }
        if alive {
            if let Some((_, _, x, y, _, vy)) = inspect_player_basic(g, c) {
                let (x, y) = (x.round() as i32, y.round() as i32);
                let (tx, ty) = self.lanes[lane];
                let dy=((y - ty).abs() - 9).max(0);
                // Cutting a firing lane is progress even while stationary.
                // Running below its intact ceiling can strand the player.
                let origin=if lane==0{self.start}else{self.lanes[lane-1].0};
                let mut left=0;
                let mut blocked=false;
                let mut under=0;
                let mut floor=None;
                let mut it=g.room.instance_list.iter_by_identity(self.brick);
                while let Some(h) = it.next(&g.room.instance_list) {
                    let i = g.room.instance_list.get(h);
                    let Some([l, t, r, b]) = brick_bbox_i32(g, i) else { continue };
                    let cx = (l + r) / 2;
                    if t > ty && t <= ty + 48 && b < y && x >= l - 5 && x <= r + 4 {
                        under += 1;
                    }
                    if t > ty && t <= ty + 24 && x >= l - 5 && x <= r + 5 {
                        floor = Some(t);
                    }
                    if ty < t || ty > b {
                        continue;
                    }
                    if (origin.min(tx) - 1..=origin.max(tx) + 1).contains(&cx) {
                        left += 1;
                    }
                    if x >= l && x <= r {
                        blocked = true;
                    }
                }
                let ready = self
                    .djump_fid
                    .and_then(|fid| {
                        let oid = c.primary_player_id()?;
                        let h = g.room.instance_list.iter_by_identity(oid).next(&g.room.instance_list)?;
                        g.room.instance_list.get(h).fields.borrow().get(&fid)?.get(0)?.as_real().map(|n| n.to_i32())
                    })
                    .unwrap_or(0)
                    > 0;
                let reserve=if ready && dy>12 && vy < -0.5 {260}else{0};
                let score = reserve + lane as i32 * 100000 - (x - tx).abs() * 3 - dy * 6 - left*140 - if blocked{1200}else{0}
                    - under.min(1)*2200 + if floor.is_some() && dy<=7 {120}else{0};
                let key = (x / 9, y / 6, vy.round() as i32 / 3 + if ready{16}else{0});
                if self.next.iter().all(|n| n.key != key || n.score < score) {
                    self.next.retain(|n| n.key != key);
                    self.next.push(Branch {
                        snap: Rc::new(FastSearchSnapshot::capture(g)),
                        path,
                        held,
                        lane,
                        score,
                        key,
                    });
                }
            }
        }
        self.action += 1;
        if self.action == N * self.front.len() {
            self.next.sort_unstable_by_key(|n| -n.score);
            self.next.truncate(5);
            let Some(best) = self.next.first() else { return CombatResult::Exhausted };
            let len = best.path.len();
            if best.score > self.best {
                self.best = best.score;
                self.improved = len;
            }
            #[cfg(test)]
            if len % 64 == 0 || best.lane != self.front[0].lane {
                println!("TUNNEL {len} lane={} key={:?} score={}", best.lane, best.key, best.score);
            }
            if len - self.improved > 216 {
                return CombatResult::Exhausted;
            }
            self.front = std::mem::take(&mut self.next);
            self.action = 0;
        }
        CombatResult::Searching
    }
}

#[test]
fn tunnel_requires_stacked_bricks_at_every_level() {
    let mut tiles = vec![[0, 0, 31, 31]; 64];
    tiles.extend([[96, 64, 127, 95], [32, 64, 95, 127], [96, 32, 159, 95], [0, 0, 63, 63]]);
    assert_eq!(lanes(&tiles, (111, 152), (8, 15)), Some(vec![(63, 112), (127, 80), (31, 48), (8, 16)]));
}

#[test]
fn tunnel_bullet_direction_handles_subpixel_velocity() {
    assert!(bullet_moving_toward(0.5, 1));
    assert!(!bullet_moving_toward(0.5, -1));
    assert!(bullet_moving_toward(-0.25, -1));
    assert!(!bullet_moving_toward(0.0, 1));
    assert!(!bullet_moving_toward(0.0, 0));
    // Wide bricks spanning across the shot line must still count by [l, r] overlap.
    assert!(brick_in_shot_span(40, 120, 50, 100, 1));
    assert!(!brick_in_shot_span(0, 40, 50, 100, 1));
    assert!(brick_in_shot_span(20, 90, 80, 40, -1));
    assert!(!brick_in_shot_span(80, 120, 80, 40, -1));
    assert!(!brick_in_shot_span(20, 90, 50, 50, 0));
}

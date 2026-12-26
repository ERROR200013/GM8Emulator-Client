use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum WaterKind {
    Water1,
    Water2,
    Water3,
    WaterReset,
    CatharsisWater,
    WaterDisappear,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum VineSide {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum VineBehavior {
    Normal,
    Ice,
    Rise,
    Stick,
    Flip,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum EnvEffectKind {
    Booster,
    ElevatorUp,
    ElevatorDown,
    TripleAdd,
    TripleRemove,
}

#[derive(Clone, Debug)]
pub(super) struct GuidanceField {
    pub(super) cols: usize,
    pub(super) rows: usize,
    pub(super) cell_cost: Vec<f32>,
    pub(super) cspace_edges: Vec<u8>,
    pub(super) can_ascend: Vec<bool>,
    pub(super) goal_dist: Vec<f32>,
    pub(super) mech_dist: Vec<f32>,
}

impl GuidanceField {
    pub(super) fn cell_coords(&self, x: f64, y: f64) -> (usize, usize) {
        let cx = ((x as i32) / GRID_CELL_PX).clamp(0, self.cols.saturating_sub(1) as i32) as usize;
        let cy = ((y as i32) / GRID_CELL_PX).clamp(0, self.rows.saturating_sub(1) as i32) as usize;
        (cx, cy)
    }

    pub(super) fn compute_local_target_field(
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

    pub(super) fn compute_local_forward_field(&self, start_x: f64, start_y: f64, max_radius_px: f32) -> Vec<f32> {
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

    pub(super) fn query_min_field_dist(&self, field: &[f32], x0: i32, x1: i32, stand_y: f32) -> f32 {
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

    pub(super) fn sample_field_smooth(&self, field: &[f32], x: f64, y: f64) -> Option<f32> {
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

    pub(super) fn heuristic_px(&self, x: f64, y: f64, fallback_targets: &[(f32, f32)], bias_mech: bool) -> f32 {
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


impl RoomAnalysis {
    // The full-room controller forces the dot mask until the player touches the switch.
    pub(super) fn neon_dot_controls(&self) -> Option<(i32, &DetectedObjectTarget)> {
        if self.player_bbox_rel != [0, 0, 1, 1] || self.mechanics.len() != 2 {
            return None;
        }
        let controller = self.mechanics.iter().find(|m| {
            m.name.eq_ignore_ascii_case("o_change") && m.bbox[0] <= 0 && m.bbox[1] <= 0
                && m.bbox[2] >= self.room_w - 1 && m.bbox[3] >= self.room_h - 1
        })?;
        let switch = self.mechanics.iter().find(|m| m.name.eq_ignore_ascii_case("o_neonSwitcher"))?;
        Some((controller.object_index, switch))
    }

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
        let mut static_refreshers = Vec::new();
        let mut static_waters = Vec::new();
        let mut static_vines = Vec::new();
        let mut static_vine_behaviors = Vec::new();
        let mut static_grav_arrows = Vec::new();
        let mut static_env_effects = Vec::new();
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
            // A programmed one-way platform may spend its first 30+ ticks
            // at rest. Do not rasterize that first position as permanent.
            if lname=="movingcourseplatform" || lname=="turningplatform" {
                baseline_moving_ids.insert(iid);
            }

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

            let known_platform = is_platform_object_or_child(game, oid);
            if cat == HitboxCategory::Hazard && !known_platform {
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

            let is_warp = is_warp_object_name(&lname) || is_up_activated_entry_name(&lname);
            let mut recognized_static_env = false;
            let parent_names: Vec<String> = if !is_moving && !inst.solid.get() && !is_warp && cat != HitboxCategory::Player {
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

            let in_room_env = bbox_opt.is_some_and(|b| b[2] >= 0 && b[0] < room_w && b[3] >= 0 && b[1] < room_h);
            let matches_refresher = !inst.solid.get()
                && !is_warp
                && ((lname == "o_bottle" && cat == HitboxCategory::Trigger && room_name.starts_with("rHell"))
                    || crate::game::recording::overlay::is_jump_refresher_name(&lname)
                    || parent_names
                        .iter()
                        .any(|p| crate::game::recording::overlay::is_jump_refresher_name(p)));
            let matches_platform = !inst.solid.get()
                && !is_warp
                && known_platform;

            if matches_refresher {
                if let Some(b) = bbox_opt {
                    if b[2] >= 0 && b[0] < room_w && b[3] >= 0 && b[1] < room_h && static_refreshers.len() < 64 {
                        static_refreshers.push(b);
                    }
                }
                recognized_static_env = true;
            } else if matches_platform {
                if is_moving {
                    moving_solid_count += 1;
                } else if let Some(b) = bbox_opt {
                    static_platforms.push(b);
                    recognized_static_env = true;
                }
            } else if !is_moving && !inst.solid.get() && !is_warp && cat != HitboxCategory::Solid && in_room_env {
                if let Some(b) = bbox_opt {
                    let matches_water = water_kind(&lname, &parent_names);
                    let matches_vine = classify_vine_object_name_full(&lname)
                        .or_else(|| parent_names.iter().find_map(|p| classify_vine_object_name_full(p)));
                    let matches_grav = classify_grav_arrow_object_name(&lname)
                        .or_else(|| parent_names.iter().find_map(|p| classify_grav_arrow_object_name(p)));
                    let matches_env = classify_env_effect_object_name(&lname)
                        .or_else(|| parent_names.iter().find_map(|p| classify_env_effect_object_name(p)));
                    if let Some(wk) = matches_water {
                        static_waters.push((wk, b));
                        recognized_static_env = true;
                    } else if let Some((vs, vb)) = matches_vine {
                        static_vines.push((vs, b));
                        static_vine_behaviors.push(vb);
                        recognized_static_env = true;
                    } else if let Some(up) = matches_grav {
                        static_grav_arrows.push((up, b));
                        recognized_static_env = true;
                    } else if let Some(ek) = matches_env {
                        static_env_effects.push((ek, b));
                        recognized_static_env = true;
                    }
                }
            }

            if !recognized_static_env && (cat == HitboxCategory::Solid || inst.solid.get()) {
                // Sliding shutters on the outer walls can be modelled conservatively
                // at their current position. Real replay verification still applies.
                let boundary_shutter = lname == "ohubwoodendoor"
                    && bbox_opt.is_some_and(|b| b[2] < 32 || b[0] >= room_w - 32);
                if is_moving && !boundary_shutter {
                    moving_solid_count += 1;
                } else if let Some(b) = bbox_opt {
                    static_solids.push(b);
                }
            }

            if cat != HitboxCategory::Player {
                seen_non_hazard.entry(oid).or_insert_with(|| obj_name.clone());
            }

            let is_mech = !recognized_static_env
                && !is_warp
                && !is_hub_non_transition_name(&lname)
                && !is_non_mechanic_object_name(&lname)
                && (cat == HitboxCategory::Trigger || is_mechanic_object_name(&lname));
            if let Some(b) = bbox_opt {
                let in_room = b[2] >= 0 && b[0] < room_w && b[3] >= 0 && b[1] < room_h;
                let near_room = b[2] >= -16 && b[0] <= room_w + 16 && b[3] >= -16 && b[1] <= room_h + 16;
                let fullscreen_overlay = (b[2] - b[0]) >= (room_w * 3) / 4 && (b[3] - b[1]) >= (room_h * 3) / 4;
                if in_room || (is_warp && near_room) {
                    // The neon warp destroys the player before room_goto. Its roomTo
                    // is authoritative only outside the game's randomizer mode.
                    let fixed_neon = lname == "o_neonwarp" && game.compiler.find_field_id(b"NARNG_mode")
                        .and_then(|id| game.globals.fields.get(&id)?.get(0))
                        .is_some_and(|mode| !mode.is_truthy());
                    let destination_room = if is_warp && (matches!(lname.as_str(), "warpinvisible" | "owarp") || fixed_neon) {
                        game.compiler.find_field_id(b"roomTo").and_then(|id| {
                            let fields = inst.fields.borrow();
                            let room = fields.get(&id)?.get(0)?.as_real()?.to_i32();
                            (room != game.room.id && game.assets.rooms.get_asset(room).is_some()).then_some(room)
                        })
                    } else { None };
                    let target = DetectedObjectTarget {
                        destination_room,
                        object_index: oid,
                        name: obj_name,
                        bbox: b,
                        center: ((b[0] + b[2]) as f32 * 0.5, (b[1] + b[3]) as f32 * 0.5),
                    };
                    if is_warp && !fullscreen_overlay {
                        warps_and_exits.push(target);
                    } else if in_room && is_mech {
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
            .enumerate()
            .map(|(id, slot)| slot.is_some() && is_platform_object_or_child(game, id as i32))
            .collect();
        let refresher_obj_flags: Vec<bool> = game
            .assets
            .objects
            .iter()
            .map(|slot| {
                slot.as_ref().is_some_and(|obj| {
                    let name = obj.name.decode(game.encoding).to_ascii_lowercase();
                    (name == "o_bottle" && room_name.starts_with("rHell"))
                        || crate::game::recording::overlay::is_jump_refresher_name(&name)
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
            static_refreshers,
            static_waters,
            static_vines,
            static_vine_behaviors,
            static_grav_arrows,
            static_env_effects,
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
            refresher_obj_flags,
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
pub(super) fn rasterize_static_hazard(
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

pub(super) fn rasterize_static_hazard_px(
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
pub(super) fn keep_largest_cc_8x8(mut m: u64) -> u64 {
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

pub(super) fn compute_cspace_grid(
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

pub(super) fn is_djump_field_name(fname: &str) -> bool {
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

pub(super) struct FastStepInfo {
    pub(super) hspeed: f64,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) vspeed: f64,
    pub(super) facing_right: bool,
    pub(super) bbox: Option<[i32; 4]>,
    pub(super) djump: Option<f64>,
}

pub(super) fn has_death_obj_only(game: &Game, death_flags: &[bool]) -> bool {
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let oid = game.room.instance_list.get(h).object_index.get();
        if oid >= 0 && death_flags.get(oid as usize).copied().unwrap_or(false) {
            return true;
        }
    }
    false
}

pub(super) fn fast_step_check(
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
        hspeed: p_inst.hspeed.get().into_inner(),
        x: p_inst.x.get().into_inner(),
        y: p_inst.y.get().into_inner(),
        vspeed: p_inst.vspeed.get().into_inner(),
        facing_right: p_inst.image_xscale.get().into_inner() >= 0.0,
        bbox,
        djump,
    })
}

pub(super) fn is_touching_platform_real(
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

pub(super) fn check_grounded_fast(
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

pub(super) fn check_goal_fast(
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
        ShortcutGoalMode::ShotBarrier{room_id,oid,iid,..} => (room_id==game.room.id && !combat_brute::barrier_present(game,oid,iid)).then(||"Barrier cleared".into()),
        ShortcutGoalMode::SwitchContact{room_id,channel,..} => (room_id==game.room.id && native_switch_on(game,channel)==Some(true)).then(||format!("Switch {channel}")),
        ShortcutGoalMode::WarpDestination { .. } => None, // only the native room change counts
        ShortcutGoalMode::SpecificEntry { .. } => specific_entry_contact(game, analysis, goal_mode, [pl, pt, pr, pb], lang),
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
        ShortcutGoalMode::CustomPoint(gx, gy) => {
            let cx = gx.clamp(0, analysis.room_w - 1);
            let cy = gy.clamp(0, analysis.room_h - 1);
            let ol = (cx - 12).max(0);
            let ot = (cy - 12).max(0);
            let or = (cx + 12).min(analysis.room_w - 1);
            let ob = (cy + 12).min(analysis.room_h - 1);
            if pl <= or && pr >= ol && pt <= ob && pb >= ot {
                Some(format!("{} ({}, {})", tr(lang, "Point", "Точка"), cx, cy))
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

// These props have no entry action in Cultured 2's hub. Names like
// "stage" and "door" also occur on decorations and do not prove a warp.
fn is_hub_non_transition_name(lname: &str) -> bool {
    matches!(lname, "ohubpainting" | "o_stagenumber" | "ohubpressup" | "ohubwoodendoor")
}

pub(super) fn is_up_activated_entry_name(lname: &str) -> bool {
    lname.eq_ignore_ascii_case("ohubteleporter") || lname.eq_ignore_ascii_case("ohublockdoor")
        || lname.eq_ignore_ascii_case("warpdoor")
}

impl DetectedObjectTarget {
    pub(super) fn bind_passive_goal(&self, room_id: i32, requested: ShortcutGoalMode) -> ShortcutGoalMode {
        if self.name.eq_ignore_ascii_case("oWarp") && self.destination_room.is_some()
            && (requested == ShortcutGoalMode::Auto || requested == ShortcutGoalMode::SpecificObject(self.object_index))
        {
            self.goal_mode(room_id)
        } else {
            requested
        }
    }

    pub(super) fn goal_mode(&self, room_id: i32) -> ShortcutGoalMode {
        if let Some(to) = self.destination_room {
            ShortcutGoalMode::WarpDestination { from: room_id, to, object_index: self.object_index }
        } else if is_up_activated_entry_name(&self.name) {
            ShortcutGoalMode::SpecificEntry { room_id, object_index: self.object_index, bbox: self.bbox }
        } else {
            ShortcutGoalMode::SpecificObject(self.object_index)
        }
    }
}

fn bbox_overlaps(a: [i32; 4], b: [i32; 4]) -> bool {
    a[0] <= b[2] && a[2] >= b[0] && a[1] <= b[3] && a[3] >= b[1]
}

/// A delayed trap can be stationary today and start moving on its next native
/// alarm. Only treat a triggered, finite instance timer as a settleable cascade.
pub(super) fn pending_native_traps(game:&Game, selected:Option<i32>)->bool{
    let Some(key)=game.compiler.find_field_id(b"trg")else{return false;};
    let mut it=game.room.instance_list.iter_by_drawing();
    while let Some(h)=it.next(&game.room.instance_list){
        let i=game.room.instance_list.get(h);
        let alarm=i.alarms.borrow().iter().any(|(k,n)|(*k==0 || *k==1) && (1..=160).contains(n));
        let fields=i.fields.borrow();
        let Some(c)=fields.get(&key).and_then(|f|f.get(0)).and_then(|v|v.as_real()).map(|r|r.to_i32())else{continue;};
        if selected.is_some_and(|s|s!=c) || native_switch_on(game,c)!=Some(true){continue;}
        let Some(o)=game.assets.objects.get_asset(i.object_index.get())else{continue;};
        let name=o.name.decode(game.encoding).to_ascii_lowercase();
        // StretchSpike changes its mask and velocity in Step, without an
        // alarm. The native phase advances after both axes have settled.
        if name.starts_with("stretchspike") && (i.hspeed.get().into_inner().abs()>1e-4 ||
            i.vspeed.get().into_inner().abs()>1e-4 ||
            game.compiler.find_field_id(b"a").and_then(|id|fields.get(&id)?.get(0)?.as_real().map(|n|n.to_i32())).unwrap_or(0)==0) {
            return true;
        }
        if alarm && (name.starts_with("trapspike") || name=="colgimmick"){return true;}
    }
    false
}

pub(super) fn native_switch_on(game:&Game, channel:i32) -> Option<bool> {
    let fid=game.compiler.find_field_id(b"trigger")?;
    Some(game.globals.fields.get(&fid)?.get(u32::try_from(channel).ok()?)?.as_real()?.to_i32()!=0)
}
pub(super) fn native_switch_stages(game:&Game) -> Vec<ShortcutGoalMode> {
    let Some(trg)=game.compiler.find_field_id(b"trg") else {return Vec::new()};
    if game.compiler.find_field_id(b"trigger").is_none(){return Vec::new();}
    let mut switches=Vec::new();
    let mut traps=std::collections::BTreeSet::new();
    let mut it=game.room.instance_list.iter_by_drawing();
    while let Some(h)=it.next(&game.room.instance_list) {
        let i=game.room.instance_list.get(h);
        let Some(o)=game.assets.objects.get_asset(i.object_index.get()) else {continue};
        let name=o.name.decode(game.encoding).to_ascii_lowercase();
        let button=matches!(name.as_str(),"switch"|"triggercollision"|"triggercollisionneedkey");
        // Triggered solid platforms can have multiple legs, each controlled by
        // a different native channel; registering just "trg" forgets leg 2+.
        if name=="colgimmick" {
            let fields=i.fields.borrow();
            for key in [b"trg".as_slice(),b"trg2"]{
                if let Some(id)=game.compiler.find_field_id(key).and_then(|id|fields.get(&id)?.get(0)?.as_real().map(|n|n.to_i32())){
                    traps.insert(id);
                }
            }
            continue;
        }
        if name=="movetrapblock" {
            let f=i.fields.borrow();
            for k in 1..=9 {
                let key=if k==1 {Some(trg)} else {game.compiler.find_field_id(format!("trg{k}").as_bytes())};
                if let Some(c)=key.and_then(|id|f.get(&id)).and_then(|v|v.get(0)).and_then(|v|v.as_real().map(|n|n.to_i32())) {
                    if c>0 {traps.insert(c);}
                }
            }
            continue;
        }
        if !button && !name.starts_with("trapspike") && !name.starts_with("trapicespike")
            && !name.starts_with("stretchspike") && !name.starts_with("spikemove"){continue;}
        let Some(channel)=i.fields.borrow().get(&trg).and_then(|f| f.get(0)).and_then(|v|v.as_real().map(|n|n.to_i32())) else {continue;};
        if !button {traps.insert(channel); continue;}
        if native_switch_on(game,channel)!=Some(false){continue;}
        let mask=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
        if let Some(bb)=compute_gm8_bbox_i32(i,game.assets.sprites.get_asset(mask).map(|s|s.as_ref())) {
            switches.push((channel,bb));
        }
    }
    switches.sort_unstable(); switches.dedup_by_key(|s|s.0);
    switches.into_iter().filter(|(c,_)|traps.contains(c)).map(|(channel,bbox)|
        ShortcutGoalMode::SwitchContact{room_id:game.room.id,channel,bbox}).collect()
}

fn specific_entry_contact(game: &Game, analysis: &RoomAnalysis, mode: ShortcutGoalMode, player: [i32; 4], lang: Language) -> Option<String> {
    let ShortcutGoalMode::SpecificEntry { room_id, object_index, bbox } = mode else { return None };
    if game.room.id != room_id || !bbox_overlaps(player, bbox) {
        return None;
    }
    let entry = analysis.warps_and_exits.iter().find(|w| {
        w.object_index == object_index && w.bbox == bbox && is_up_activated_entry_name(&w.name)
    })?;
    Some(format!("{}: {}", tr(lang, "Entry", "Вход"), entry.name))
}

pub(super) fn goal_has_up_activated_entry(analysis: &RoomAnalysis, mode: ShortcutGoalMode, bbox: Option<[i32; 4]>) -> bool {
    analysis.warps_and_exits.iter().any(|w| {
        is_up_activated_entry_name(&w.name)
            && (match mode {
                ShortcutGoalMode::Auto => true,
                ShortcutGoalMode::SpecificObject(oid) => oid == w.object_index,
                ShortcutGoalMode::SpecificEntry { room_id, object_index, bbox } => {
                    room_id == analysis.room_id && object_index == w.object_index && bbox == w.bbox
                },
                _ => false,
            })
            && bbox.map_or(true, |[l, t, r, b]| l <= w.bbox[2] && r >= w.bbox[0] && t <= w.bbox[3] && b >= w.bbox[1])
    })
}

pub(super) fn is_warp_object_name(lname: &str) -> bool {
    if lname == "warping" { return false; }
    if is_hub_non_transition_name(lname)
        || lname.contains("spike")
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
    const KEYS: [&str; 16] = [
        "warp",
        "portal",
        "teleport",
        "exit",
        "goal",
        "nextroom",
        "next_room",
        "roomchange",
        "room_change",
        "roomswitch",
        "room_switch",
        "switchroom",
        "switch_room",
        "clear",
        "finish",
        "flag",
    ];
    KEYS.iter().any(|k| lname.contains(k))
}

pub(super) fn contains_lock_not_block(lname: &str) -> bool {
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

// A themed water sprite can inherit a more specific jump rule from its parent.
pub(super) fn water_kind(name: &str, parents: &[String]) -> Option<WaterKind> {
    let own = classify_water_object_name(name);
    if own == Some(WaterKind::Water1) && parents.iter().any(|p| p == "objwater2") {
        return Some(WaterKind::Water2);
    }
    own.or_else(|| parents.iter().find_map(|p| classify_water_object_name(p)))
}

pub(super) fn classify_water_object_name(lname: &str) -> Option<WaterKind> {
    if lname.contains("controller")
        || lname.contains("spawner")
        || lname.contains("killer")
        || lname.contains("spike")
        || lname.contains("save")
        || lname.contains("bullet")
        || lname.contains("particle")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("deco")
    {
        return None;
    }
    if !lname.contains("water") {
        return None;
    }
    if lname.contains("disappear") || lname.contains("wateronce") || lname.contains("oneuse") {
        Some(WaterKind::WaterDisappear)
    } else if lname.contains("catharsis")
        || lname.contains("cathwater")
        || lname.contains("cath_water")
        || lname.contains("watercath")
        || lname.contains("water_cath")
    {
        Some(WaterKind::CatharsisWater)
    } else if lname.contains("water3")
        || lname.contains("water_3")
        || lname.contains("waterinf")
        || lname.contains("water_inf")
    {
        Some(WaterKind::Water3)
    } else if lname.contains("water2")
        || lname.contains("water_2")
        || lname.contains("norefresh")
        || lname.contains("no_refresh")
    {
        Some(WaterKind::Water2)
    } else {
        Some(WaterKind::Water1)
    }
}

pub(super) fn classify_vine_object_name_full(lname: &str) -> Option<(VineSide, VineBehavior)> {
    if lname.contains("controller")
        || lname.contains("spawner")
        || lname.contains("killer")
        || lname.contains("spike")
        || lname.contains("save")
        || lname.contains("bullet")
        || lname.contains("particle")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("deco")
    {
        return None;
    }
    let after = if let Some(pos) = lname.find("walljump") {
        &lname[pos + "walljump".len()..]
    } else if let Some(pos) = lname.find("wall_jump") {
        &lname[pos + "wall_jump".len()..]
    } else if let Some(pos) = lname.find("vine") {
        &lname[pos + "vine".len()..]
    } else {
        return None;
    };

    let behavior = if lname.contains("rise") || lname.contains("upvine") || lname.contains("vineup") {
        VineBehavior::Rise
    } else if lname.contains("stick") || lname.contains("stop") || lname.contains("glue") {
        VineBehavior::Stick
    } else if lname.contains("ice") || lname.contains("slip") {
        VineBehavior::Ice
    } else if lname.contains("flip") || lname.contains("grav") {
        VineBehavior::Flip
    } else {
        VineBehavior::Normal
    };

    let side = if lname.contains("left") && !lname.contains("right") {
        Some(VineSide::Left)
    } else if lname.contains("right") && !lname.contains("left") {
        Some(VineSide::Right)
    } else {
        let mut cleaned = after.to_owned();
        for pat in [
            "rise", "stick", "stop", "glue", "slip", "flip", "grav", "ice", "mini", "block", "wall", "jump",
        ] {
            cleaned = cleaned.replace(pat, "_");
        }
        let mut token_left = false;
        let mut token_right = false;
        for tok in cleaned.split(|c: char| !c.is_ascii_alphanumeric()) {
            let t = tok.trim_end_matches(|c: char| c.is_ascii_digit());
            if t == "l" || t == "left" {
                token_left = true;
            } else if t == "r" || t == "right" {
                token_right = true;
            }
        }
        if token_left && !token_right {
            Some(VineSide::Left)
        } else if token_right && !token_left {
            Some(VineSide::Right)
        } else {
            let trimmed = cleaned.trim_matches(|c: char| c == '_' || c == '-' || c.is_ascii_digit());
            if trimmed.ends_with('l') && !trimmed.ends_with('r') {
                Some(VineSide::Left)
            } else if trimmed.ends_with('r') && !trimmed.ends_with('l') {
                Some(VineSide::Right)
            } else {
                None
            }
        }
    }?;

    Some((side, behavior))
}

#[allow(dead_code)]
pub(super) fn classify_vine_object_name(lname: &str) -> Option<VineSide> {
    classify_vine_object_name_full(lname).map(|(side, _)| side)
}

pub(super) fn classify_grav_arrow_object_name(lname: &str) -> Option<bool> {
    if lname.contains("controller")
        || lname.contains("spawner")
        || lname.contains("killer")
        || lname.contains("spike")
        || lname.contains("save")
        || lname.contains("bullet")
        || lname.contains("particle")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("deco")
        || lname.contains("vine")
        || lname.contains("water")
    {
        return None;
    }
    let is_grav = lname.contains("gravity")
        || lname.contains("gravarrow")
        || lname.contains("grav_arrow")
        || lname.contains("gravblock")
        || lname.contains("grav_block")
        || lname.contains("gravup")
        || lname.contains("gravdown")
        || lname.contains("grav_up")
        || lname.contains("grav_down")
        || lname.contains("gravflip")
        || lname.contains("grav_flip")
        || lname.contains("flipup")
        || lname.contains("flipdown")
        || lname.contains("flip_up")
        || lname.contains("flip_down");
    if !is_grav {
        return None;
    }
    if (lname.contains("up") || lname.contains("inv") || lname.contains("ceil")) && !lname.contains("down") {
        Some(true)
    } else if lname.contains("down") || lname.contains("normal") || lname.contains("dn") || lname.contains("floor") {
        Some(false)
    } else {
        None
    }
}

pub(super) fn classify_env_effect_object_name(lname: &str) -> Option<EnvEffectKind> {
    if lname.contains("controller")
        || lname.contains("spawner")
        || lname.contains("killer")
        || lname.contains("spike")
        || lname.contains("save")
        || lname.contains("bullet")
        || lname.contains("particle")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("deco")
        || lname.contains("vine")
        || lname.contains("water")
    {
        return None;
    }
    if lname.contains("booster")
        || lname.contains("jumppad")
        || lname.contains("jump_pad")
        || lname.contains("bouncepad")
        || lname.contains("bounce_pad")
        || lname.contains("spring")
    {
        Some(EnvEffectKind::Booster)
    } else if (lname.contains("elevator") || lname.contains("elev_") || lname.contains("updraft"))
        && (lname.contains("up") || lname.contains("rise"))
    {
        Some(EnvEffectKind::ElevatorUp)
    } else if (lname.contains("elevator") || lname.contains("elev_"))
        && (lname.contains("down") || lname.contains("dn"))
    {
        Some(EnvEffectKind::ElevatorDown)
    } else if (lname.contains("triple") && (lname.contains("rem") || lname.contains("del") || lname.contains("no")))
        || lname.contains("removejump")
        || lname.contains("remove_jump")
        || lname.contains("nodjump")
        || lname.contains("no_djump")
    {
        Some(EnvEffectKind::TripleRemove)
    } else if (lname.contains("triple") && (lname.contains("add") || lname.contains("jump") || !lname.contains("rem")))
        || lname.contains("addjump")
        || lname.contains("add_jump")
    {
        Some(EnvEffectKind::TripleAdd)
    } else {
        None
    }
}

pub(super) fn is_platform_object_or_child(game: &Game, oid: i32) -> bool {
    let Some(obj) = game.assets.objects.get_asset(oid) else { return false };
    let name = obj.name.decode(game.encoding).to_ascii_lowercase();
    if is_platform_object_name(&name) || obj.parents.borrow().iter().any(|&parent| {
        parent != oid && game.assets.objects.get_asset(parent).is_some_and(|o|
            is_platform_object_name(&o.name.decode(game.encoding).to_ascii_lowercase()))
    }) {
        return true;
    }
    // Aisaka's object727 is a native one-way platform. Its generated object name
    // and parent are not consistently identified by name in all room baselines.
    oid == 727 && name == "object727" && obj.parent_index == 10 && obj.sprite_index == 468
        && game.game_exe_path.file_stem().and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("I wanna be the Aisaka"))
}

pub(super) fn is_platform_object_name(lname: &str) -> bool {
    !lname.contains("spawner")
        && !lname.contains("controller")
        && !lname.contains("killer")
        && !lname.contains("spike")
        && !lname.contains("save")
        && (lname.contains("platform")
            || lname.contains("plat_")
            || lname.ends_with("plat")
            || lname.contains("o_plat")
            || lname.contains("plat1")
            || lname.contains("plat2")
            || lname.contains("oneway")
            || lname.contains("one_way")
            || lname.contains("jumpthrough")
            || lname.contains("jump_through")
            || lname.contains("semisolid")
            || lname.contains("semi_solid"))
}

pub(super) fn is_non_mechanic_object_name(lname: &str) -> bool {
    if lname == "switcheffect" {return true;}
    lname.contains("save")
        || lname.contains("player")
        || lname.contains("spike")
        || lname.contains("killer")
        || lname.contains("deco")
        || lname.contains("fade")
        || lname.contains("loading")
        || lname.contains("transition")
        || lname.contains("camera")
        || lname.contains("messagetrigger")
        || lname.contains("message_trigger")
        || lname.contains("music")
        || lname.contains("bgm")
        || lname.contains("sound")
        || lname.contains("audio")
        || lname.contains("hud")
        || lname.contains("menu")
        || lname.contains("controller")
        || lname.contains("warp")
        || is_platform_object_name(lname)
        || crate::game::recording::overlay::is_jump_refresher_name(lname)
}

pub(super) fn is_mechanic_object_name(lname: &str) -> bool {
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

pub(super) fn snapshot_instance_positions(game: &Game) -> HashMap<i32, (f64, f64)> {
    let mut map = HashMap::new();
    let mut it = game.room.instance_list.iter_by_drawing();
    while let Some(h) = it.next(&game.room.instance_list) {
        let inst = game.room.instance_list.get(h);
        map.insert(inst.id.get(), (inst.x.get().into_inner(), inst.y.get().into_inner()));
    }
    map
}

pub(super) fn detect_open_edges(room_w: i32, room_h: i32, static_solids: &[[i32; 4]]) -> Vec<EdgeDir> {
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

pub(super) fn build_guidance_field(analysis: &RoomAnalysis, goal_mode: ShortcutGoalMode) -> (GuidanceField, Vec<(f32, f32)>) {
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
        ShortcutGoalMode::CustomPoint(gx, gy) => {
            let cx = gx.clamp(0, analysis.room_w - 1);
            let cy = gy.clamp(0, analysis.room_h - 1);
            let bb = [
                (cx - 12).max(0),
                (cy - 12).max(0),
                (cx + 12).min(analysis.room_w - 1),
                (cy + 12).min(analysis.room_h - 1),
            ];
            push_bbox_seeds(bb, &mut goal_seeds, &mut cell_cost);
            fallback_targets.push((cx as f32, cy as f32));
        },
        ShortcutGoalMode::WarpDestination { from, to, object_index } => {
            if from == analysis.room_id {
                for w in &analysis.warps_and_exits {
                    if w.object_index == object_index && w.destination_room == Some(to) {
                        push_bbox_seeds(w.bbox, &mut goal_seeds, &mut cell_cost);
                        fallback_targets.push(w.center);
                    }
                }
            }
        },
        ShortcutGoalMode::ShotBarrier { room_id, bbox, .. } | ShortcutGoalMode::SwitchContact { room_id, bbox, .. } | ShortcutGoalMode::SpecificEntry { room_id, bbox, .. } => {
            if room_id == analysis.room_id {
                push_bbox_seeds(bbox, &mut goal_seeds, &mut cell_cost);
                fallback_targets.push(((bbox[0] + bbox[2]) as f32 * 0.5, (bbox[1] + bbox[3]) as f32 * 0.5));
            }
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
pub(super) fn compute_climb_envelope(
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

    // A pickup grants one airborne jump, not the full ground + air pair.
    // Seed only navigable player origins that can actually touch the pickup.
    // Timers and reuse are still resolved by the real simulation.
    let [pl, pt, pr, pb] = analysis.player_bbox_rel;
    for &[l, t, r, b] in &analysis.static_refreshers {
        let x0 = l.saturating_sub(pr).div_euclid(GRID_CELL_PX).max(0);
        let x1 = r.saturating_sub(pl).div_euclid(GRID_CELL_PX).min(cols as i32 - 1);
        let y0 = t.saturating_sub(pb).div_euclid(GRID_CELL_PX).max(0);
        let y1 = b.saturating_sub(pt).div_euclid(GRID_CELL_PX).min(rows as i32 - 1);
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let idx = cy as usize * cols + cx as usize;
                if cell_cost[idx] > 0.0 && (use_cspace || (!is_solid[idx] && cell_cost[idx] < 400.0))
                    && best_budget[idx] < climb_budget / 2
                {
                    best_budget[idx] = climb_budget / 2;
                    queue.push_back(idx);
                }
            }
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
pub(super) fn run_gravity_aware_dijkstra_impl(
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

/// Check the outgoing room while the real collision masks still exist.
/// After load_room only the destination id is available.
pub(super) fn step_goal_frame(
    game: &mut Game,
    frame: &Frame,
    classifier: &ObjectClassifier,
    settings: &RecordSettings,
    analysis: &RoomAnalysis,
    goal: ShortcutGoalMode,
    lang: Language,
) -> bool {
    step_with_transition(game, frame, |g, to| {
        if matches!(goal, ShortcutGoalMode::SpecificObject(_) | ShortcutGoalMode::RoomEdge(_)) {
            g.room.id != to && check_goal_in_same_room(g, classifier, settings.player_mask_override, analysis, goal, lang).is_some()
        } else {
            goal.accepts_transition(g.room.id, to)
        }
    })
}

pub(super) fn step_sim_frame(game: &mut Game, frame: &Frame) -> bool {
    step_with_transition(game, frame, |_, _| true)
}

fn step_with_transition(game: &mut Game, frame: &Frame, accept: impl FnOnce(&Game, i32) -> bool) -> bool {
    game.input.mouse_step();
    game.set_input_from_frame(frame);
    game.replay_consume_events = false;

    let mut fatal_restart = false;
    let res = match game.frame() {
        Ok(()) => match game.scene_change {
            Some(SceneChange::Room(id)) if !accept(game, id) => {
                game.scene_change = None;
                fatal_restart = true;
                Ok(())
            },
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

pub(super) fn compute_mechanic_sig(game: &Game, classifier: &ObjectClassifier, analysis: &RoomAnalysis) -> u64 {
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

pub(super) fn check_goal_in_same_room(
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
        ShortcutGoalMode::ShotBarrier{room_id,oid,iid,..} => return (room_id==game.room.id && !combat_brute::barrier_present(game,oid,iid)).then(||"Barrier cleared".into()),
        ShortcutGoalMode::SwitchContact{room_id,channel,..} => return (room_id==game.room.id && native_switch_on(game,channel)==Some(true)).then(||format!("Switch {channel}")),
        ShortcutGoalMode::WarpDestination { .. } => return None,
        ShortcutGoalMode::SpecificEntry { .. } => {
            return specific_entry_contact(game, analysis, goal_mode, [pl, pt, pr, pb], lang);
        },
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
        ShortcutGoalMode::CustomPoint(gx, gy) => {
            let cx = gx.clamp(0, analysis.room_w - 1);
            let cy = gy.clamp(0, analysis.room_h - 1);
            let ol = (cx - 12).max(0);
            let ot = (cy - 12).max(0);
            let or = (cx + 12).min(analysis.room_w - 1);
            let ob = (cy + 12).min(analysis.room_h - 1);
            if pl <= or && pr >= ol && pt <= ob && pb >= ot {
                return Some(format!("{} ({}, {})", tr(lang, "Point", "Точка"), cx, cy));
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


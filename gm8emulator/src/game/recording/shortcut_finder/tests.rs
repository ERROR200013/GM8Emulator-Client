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
        let (_nx, _ny, nv, ndj, _njh, ngr, nop, _) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                None,
                &[],
                &[],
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
                0,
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
        let (_nx, _ny, nv, _ndj, _njh, ngr, _nop, _) = phys
            .sim_with_params(&solid_pref, &hazard_pref, None, &[], &[], &[], pw, rel, rw, rh, 32.0, 39.0, 0.0, true, false, 0, None, 0)
            .expect("standing idle on solid stays alive");
        assert!((nv - 0.4).abs() < 1e-6, "expected gravity-oscillating vspeed 0.4, got {}", nv);
        assert!(ngr, "gravity-oscillating standing state must stay grounded");

        let (_fx, _fy, fv, _fdj, _fjh, fgr, _fop, _) = phys
            .sim_with_params(&solid_pref, &hazard_pref, None, &[], &[], &[], pw, rel, rw, rh, 32.0, 10.0, 12.0, true, false, 0, None, 0)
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
            static_refreshers: Vec::new(),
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
            refresher_obj_flags: Vec::new(),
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
            static_refreshers: Vec::new(),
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
            refresher_obj_flags: Vec::new(),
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
        let (_rx, ry, rv, _rdj, _rjh, rgr, _rop, _) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                Some(&plat_pref),
                &plats,
                &[],
                &[],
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
                0,
            )
            .expect("rising sideways/upwards near platform must not be blocked");
        assert!(ry < 76.0 && rv < 0.0 && !rgr);

        // (b) Falling onto an un-spiked platform from above lands on top (`stand_y = 64 - 1 - 8 = 55`)
        let empty_haz = vec![0u32; pw * (rh as usize + 1)];
        let (_lx, ly, lv, ldj, _ljh, lgr, _lop, _) = phys
            .sim_with_params(
                &solid_pref,
                &empty_haz,
                Some(&plat_pref),
                &plats,
                &[],
                &[],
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
                0,
            )
            .expect("falling onto platform top from above must land safely");
        assert!((ly - 55.0).abs() < 1e-6 && lv.abs() < 1e-6 && lgr && ldj);

        // (c) Side-brushing platform at x=43, y=85 (bbox [38, 73, 48, 93], overlapping platform [48..79, 64..79]
        // while staying safely below spikes [48..79, 48..63]) with djump ALREADY spent (`dj = false`):
        // pressing jump executes full jump1 (-8.5 + 0.4 = -8.1) and restores djump!
        let (sx, _sy, sv, sdj, sjh, sgr, _sop, _) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                Some(&plat_pref),
                &plats,
                &[],
                &[],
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
                0,
            )
            .expect("side-brushing spiked-top platform mid-air must survive and refresh djump");
        assert!(sx > 43.0);
        assert!((sv - (-8.1)).abs() < 1e-6, "expected full jump1_v + gravity = -8.1, got {}", sv);
        assert!(sdj, "platform jump must restore double jump");
        assert!(sjh && !sgr);
    }

    #[test]
    fn surrogate_block_corner_jump_climbs_vertical_blocks_without_landing() {
        // Vertical 3-block tower (112px step, total 224px climb — impossible in a single double-jump):
        // middle block has a hazard block sitting slightly left of its right edge so landing on its top
        // fails, forcing a 1-pixel corner-bounce off its top-right corner (`x = 57`) while mid-air.
        let (rw, rh) = (96, 320);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let mut solid_px = vec![0u8; (rw * rh) as usize];
        let mut hazard_px = vec![0u8; (rw * rh) as usize];
        let fill_rect = |grid: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32| {
            for py in y0..=y1 {
                for px in x0..=x1 {
                    grid[(py * rw + px) as usize] = 1;
                }
            }
        };
        // Bottom start block: y=288..319, middle block: [16..51, 176..207], top goal block: [16..47, 64..95]
        fill_rect(&mut solid_px, 0, 288, rw - 1, rh - 1);
        fill_rect(&mut solid_px, 16, 176, 51, 207);
        fill_rect(&mut solid_px, 16, 64, 47, 95);
        // Hazard covering the middle block top surface except the 1px right corner (x=51)
        // Player rel[0] = -5 -> at player x=57, pl = 52 > 50, pb + 1 = 176 -> 1px top-right corner touch!
        fill_rect(&mut hazard_px, 16, 144, 50, 175);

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

        // 1. Direct corner touch check at player (57.0, 167.0) with djump ALREADY spent (`dj = false`)
        //    bbox bottom = 167 + 8 = 175 -> (y+1) touches solid top 176 at pl=52? Wait: x=57 -> [52..62] misses [16..51],
        //    so x=56 -> pl=51 touches x=51 of solid block while clearing hazard [16..50]!
        let (cx, _cy, cv, cdj, cjh, cgr, cop, _) = phys
            .sim_with_params(
                &solid_pref,
                &hazard_pref,
                None,
                &[],
                &[],
                &[],
                pw,
                rel,
                rw,
                rh,
                56.0,
                167.0,
                -1.0,
                false,
                false,
                MASK_RIGHT | MASK_JUMP,
                None,
                0,
            )
            .expect("1px solid block corner bounce mid-air must survive");
        assert!(cx > 56.0);
        assert!((cv - (-8.1)).abs() < 1e-6, "corner bounce must fire full jump1_v (-8.1), got {}", cv);
        assert!(cdj && cjh && !cgr);
        let _ = cop;

        // 2. Verify FastSurrogatePlanner climbs from bottom floor (sy=279) straight onto top block (sy=55)
        let exact_plats = vec![
            ExactPlat { y: 64, sy_i: 55, safe_x0: 21, safe_x1: 47 },
            ExactPlat { y: 288, sy_i: 279, safe_x0: 20, safe_x1: 75 },
        ];
        let mut dist1 = vec![u16::MAX; (rw * rh) as usize];
        for py in 0..rh {
            for px in 0..rw {
                let d = ((px - 34).abs() + (py - 55).abs()) as u16;
                dist1[(py * rw + px) as usize] = d;
            }
        }
        let goal_bboxes = vec![[20, 44, 44, 60]];
        let map_ref = SurrogateMapRef {
            phys: &phys,
            rw,
            rh,
            pw,
            rel,
            solid_pref: &solid_pref,
            hazard_pref: &hazard_pref,
            plat_pref: &[],
            static_platforms: &[],
            static_refreshers: &[],
            exact_plats: &exact_plats,
            goal_id: 2,
            goal_bboxes: &goal_bboxes,
            goal_center: (32.0, 52.0),
            cw: (rw as usize) / 4,
            ch: (rh as usize) / 4,
        };
        let init = vec![(56.0, 279.0, 0.0, true, false, true)];
        let (win, _exp) = FastSurrogatePlanner::run_gbfs_core(&map_ref, &init, 0, None, 120_000, 140, true, None, 0);
        assert!(
            win.is_some(),
            "surrogate must climb 224px via 1px solid block corner bounce without landing on middle block"
        );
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
            0,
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
    fn surrogate_jump_refresher_restores_djump_once_per_orb_and_chains_across_chasm() {
        assert!(crate::game::recording::overlay::is_jump_refresher_name("o_cathdjumpreset"));
        assert!(crate::game::recording::overlay::is_jump_refresher_name("objJumpRefresher"));
        assert!(crate::game::recording::overlay::is_jump_refresher_name("oDjumpOrb"));
        assert!(!crate::game::recording::overlay::is_hazard_name("o_cathdjumpreset"));
        assert!(crate::game::recording::overlay::is_trigger_name("o_cathdjumpreset"));
        assert!(is_warp_object_name("oroomswitch"));

        let (rw, rh) = (320, 160);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let mut solid_px = vec![0u8; (rw * rh) as usize];
        for py in 128..rh {
            for px in 0..48 {
                solid_px[(py * rw + px) as usize] = 1;
            }
            for px in 272..rw {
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
        let refreshers = vec![[112, 88, 128, 104], [196, 88, 212, 104]];

        let (_, _, _, ndj1, _, _, _, used1) = phys
            .sim_with_params(
                &solid_pref, &hazard_pref, None, &[], &refreshers, &[], pw, rel, rw, rh, 120.0, 96.0, 0.0, false, false, MASK_RIGHT, None, 0,
            )
            .expect("touching unused orb survives");
        assert!(ndj1, "touching unused orb must restore double jump");
        assert_eq!(used1, 1, "orb bit 0 must be marked used");

        let (_, _, _, ndj2, _, _, _, used2) = phys
            .sim_with_params(
                &solid_pref, &hazard_pref, None, &[], &refreshers, &[], pw, rel, rw, rh, 120.0, 96.0, 0.0, false, false, MASK_RIGHT, None, 1,
            )
            .expect("passing through spent orb survives");
        assert!(!ndj2, "spent orb must not restore double jump again");
        assert_eq!(used2, 1);

        let boundary_goal = [[rw, 80, rw + 31, 130]];
        assert!(
            phys.sim_with_params(
                &solid_pref, &hazard_pref, None, &[], &[], &[], pw, rel, rw, rh, f64::from(rw - 8), 100.0, 0.0, false, false, MASK_RIGHT, None, 0,
            )
            .is_none(),
            "non-goal step crossing right room border must be treated as OOB hazard"
        );
        assert!(
            phys.sim_with_params(
                &solid_pref, &hazard_pref, None, &[], &[], &boundary_goal, pw, rel, rw, rh, f64::from(rw - 8), 100.0, 0.0, false, false, MASK_RIGHT, None, 0,
            )
            .is_some(),
            "step overlapping flush boundary goal must survive OOB check"
        );

        let goal_bboxes = vec![[288, 104, 312, 127]];
        let dist1 = FastSurrogatePlanner::bfs_1px_with(&solid_pref, &hazard_pref, pw, rel, rw, rh, &[(294, 119)]);

        // Without refreshers, the 224px chasm + 120-step cap cannot be crossed directly,
        // whereas with both refreshers chained, A* must cross cleanly and reach the goal!
        let (no_orb_res, _) = FastSurrogatePlanner::run_astar_core(
            &phys, rw, rh, pw, rel, &solid_pref, &hazard_pref, &[], &[], &[], &[], 1, &goal_bboxes,
            &[(36.0, 119.0, 0.0, true, false, true)], 1, &dist1, 1.5, 1.0, 20_000, 120, None, 0,
        );
        assert!(no_orb_res.is_none(), "224px chasm must be unreachable without refreshers");

        let (orb_res, _) = FastSurrogatePlanner::run_astar_core(
            &phys, rw, rh, pw, rel, &solid_pref, &hazard_pref, &[], &[], &refreshers, &[], 1, &goal_bboxes,
            &[(36.0, 119.0, 0.0, true, false, true)], 1, &dist1, 1.5, 1.0, 40_000, 120, None, 0,
        );
        let (_ridx, seq, ex, _ey) = orb_res.expect("chaining two jump refreshers must cross the chasm to the goal");
        assert!(ex >= 283.0 && seq.len() <= 120);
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
    fn shave_frames_shortens_redundant_idle_frames_and_custom_point_guidance() {
        // 1. Verify TAS transition counter & oracle smoothing cancel zigzags and idle sequences cleanly
        let raw = vec![
            0u16,
            MASK_RIGHT,
            MASK_LEFT,
            MASK_RIGHT | MASK_JUMP,
            MASK_RIGHT | MASK_JUMP,
            0u16,
            MASK_RIGHT,
        ];
        assert!(count_tas_transitions(&raw) > count_tas_transitions(&[MASK_RIGHT | MASK_JUMP, MASK_RIGHT]));
        let (smoothed, _) = smooth_steps_with_oracle(&raw, (), 20, |cand| {
            let net_right = cand.iter().filter(|&&m| mask_horiz_dir(m) == 1).count() as i32
                - cand.iter().filter(|&&m| mask_horiz_dir(m) == -1).count() as i32;
            let jump_cnt = cand.iter().filter(|&&m| (m & MASK_JUMP) != 0).count();
            if net_right >= 2 && jump_cnt >= 2 {
                Some((cand.to_vec(), ()))
            } else {
                None
            }
        });
        assert!(
            smoothed.iter().all(|&m| mask_horiz_dir(m) >= 0),
            "zigzag should be cancelled cleanly: {:?}",
            smoothed
        );

        // 2. Verify CustomPoint guidance field & static geometry hash stability
        let an = RoomAnalysis {
            room_id: 1,
            room_name: "rTest".to_owned(),
            room_w: 320,
            room_h: 240,
            player_start: Some((40.0, 200.0)),
            warps_and_exits: Vec::new(),
            mechanics: Vec::new(),
            all_non_hazard_objects: Vec::new(),
            static_solids: vec![[0, 224, 319, 239]],
            static_platforms: Vec::new(),
            static_refreshers: Vec::new(),
            platform_obj_flags: Vec::new(),
            refresher_obj_flags: Vec::new(),
            standable_ledges: vec![StandableLedge { x0: 0, x1: 319, y: 224 }],
            grid_cols: 40,
            grid_rows: 30,
            hazard_density: vec![0u8; 40 * 30],
            moving_hazard_count: 0,
            moving_solid_count: 0,
            baseline_moving_ids: HashSet::new(),
            open_edges: Vec::new(),
            death_obj_flags: Vec::new(),
            djump_field_ids: Vec::new(),
            player_obj_id: None,
            has_moving_warps: false,
            player_bbox_rel: [-5, -12, 5, 8],
            cspace_safe_count: vec![64u8; 40 * 30],
            cspace_edges: vec![0xFFu8; 40 * 30],
        };
        let (field, fb) = build_guidance_field(&an, ShortcutGoalMode::CustomPoint(260, 200));
        assert!(!fb.is_empty());
        let d_start = field.heuristic_px(40.0, 200.0, &fb, false);
        let d_near = field.heuristic_px(240.0, 200.0, &fb, false);
        assert!(d_near < d_start && d_near < 32.0, "d_start={} d_near={}", d_start, d_near);
        assert_eq!(compute_static_geom_hash(&an), compute_static_geom_hash(&an));
    }

    #[test]
    #[ignore]
    fn custom_point_goal_and_waypoints_solve_surrogate_and_cache_reuses_graph() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I Wanna Aleph Needle\I Wanna Aleph Needle.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\shortcut finder test\save1.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("SKIP custom_point_goal_and_waypoints_solve_surrogate_and_cache_reuses_graph: files missing");
            return;
        }
        let temp_dir = std::env::temp_dir().join("opengmk_e2e_wp_cache");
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
        sf.refresh_analysis(&mut game, &game_renderer_state, &ui_renderer_state, &mut classifier, &record_settings);
        let (sx, sy) = sf.last_analysis.as_ref().unwrap().player_start.unwrap();

        // Pick a reachable waypoint and a further CustomPoint goal on a safe standable ledge near the start
        if sx < 600.0 {
            sf.waypoints = vec![((sx + 56.0) as i32, sy as i32)];
            sf.config.goal_mode = ShortcutGoalMode::CustomPoint((sx + 112.0) as i32, sy as i32);
        } else {
            let (wp_pt, goal_pt) = sf
                .last_analysis
                .as_ref()
                .unwrap()
                .standable_ledges
                .iter()
                .filter(|l| l.x1 - l.x0 >= 16 && f64::from(l.y) >= sy - 120.0)
                .min_by_key(|l| {
                    let mid_x = (l.x0 + l.x1) / 2;
                    (mid_x - (sx as i32)).abs() + ((l.y - 9) - (sy as i32)).abs()
                })
                .map(|l| {
                    let (lx0, lx1, ly) = (l.x0 + 4, l.x1 - 4, l.y - 9);
                    let (wx, gx) = if ((sx as i32) - lx1).abs() <= ((sx as i32) - lx0).abs() {
                        (lx1, lx0)
                    } else {
                        (lx0, lx1)
                    };
                    ((wx, ly), (gx, ly))
                })
                .unwrap_or_else(|| {
                    let cx = sx.clamp(32.0, 768.0) as i32;
                    let cy = (sy + 80.0).min(560.0) as i32;
                    ((cx, cy), (cx, cy))
                });
            sf.waypoints = vec![wp_pt];
            sf.config.goal_mode = ShortcutGoalMode::CustomPoint(goal_pt.0, goal_pt.1);
        }

        let t1 = Instant::now();
        sf.start_scan(&mut game, &game_renderer_state, &ui_renderer_state, &proj_cfg, &mut classifier, &record_settings, false, Language::English);
        while sf.is_scanning() && t1.elapsed().as_secs_f32() < 30.0 {
            sf.tick_search(&mut game, &game_renderer_state, &ui_renderer_state, &mut classifier, &record_settings, 35_000, Language::English);
        }
        let sol1 = sf.current_solution().cloned().expect("waypoint+custom_point must solve cleanly");
        assert!(sf.cached_surrogate.is_some(), "surrogate cache must be populated");

        // Second scan reuses cached_surrogate and solves faster / deterministically
        let t2 = Instant::now();
        sf.start_scan(&mut game, &game_renderer_state, &ui_renderer_state, &proj_cfg, &mut classifier, &record_settings, false, Language::English);
        while sf.is_scanning() && t2.elapsed().as_secs_f32() < 30.0 {
            sf.tick_search(&mut game, &game_renderer_state, &ui_renderer_state, &mut classifier, &record_settings, 35_000, Language::English);
        }
        let sol2 = sf.current_solution().cloned().expect("cached second scan must solve cleanly");
        println!(
            "WP+CACHE E2E: run1={:.2}s ({}f, saved={}), run2={:.2}s ({}f)",
            t1.elapsed().as_secs_f32(),
            sol1.total_frames,
            sol1.saved_frames,
            t2.elapsed().as_secs_f32(),
            sol2.total_frames
        );

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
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
                    "SURROGATE SOME: exact_plats={} start_plat={} d1_start={} refreshers={}",
                    sp.exact_plats.len(),
                    sp.start_plat,
                    sp.min_dist1_goal[sp.start_plat],
                    sp.static_refreshers.len(),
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


    #[test]
    #[ignore]
    fn diag_cultured2_rcatharsis2() {
        use std::path::PathBuf;
        let exe_path = PathBuf::from(r"D:\Fangames\I wanna get Cultured 2\I Wanna Get Cultured 2 v1.5.exe");
        let save_path = PathBuf::from(r"C:\TAS Emulator\projects\I wanna get cultured 2\save12.bin");
        if !exe_path.exists() || !save_path.exists() {
            println!("MISSING FILES: exe={} save={}", exe_path.exists(), save_path.exists());
            return;
        }
        let orig_cwd = std::env::current_dir().ok();
        let temp_dir = std::env::temp_dir().join("opengmk_diag_rcatharsis2");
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
        .expect("load save12.bin");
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

        {
            #[allow(clippy::type_complexity)]
            let mut by_oid: std::collections::BTreeMap<
                i32,
                (String, HitboxCategory, bool, bool, bool, usize, Vec<[i32; 4]>, Vec<String>),
            > = std::collections::BTreeMap::new();
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let inst = game.room.instance_list.get(h);
                let oid = inst.object_index.get();
                let obj_opt = game.assets.objects.get_asset(oid);
                let name = obj_opt
                    .map(|o| o.name.decode(game.encoding).into_owned())
                    .unwrap_or_else(|| format!("obj_{}", oid));
                let lname = name.to_ascii_lowercase();
                let is_ref_kw = lname.contains("reset")
                    || lname.contains("refresh")
                    || lname.contains("djump")
                    || lname.contains("orb");
                let parents: Vec<String> = obj_opt
                    .map(|o| {
                        o.parents
                            .borrow()
                            .iter()
                            .filter_map(|&pid| {
                                game.assets
                                    .objects
                                    .get_asset(pid)
                                    .map(|po| po.name.decode(game.encoding).into_owned())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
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
                    .or_insert_with(|| (name, cat, solid, vis, pers, 0, Vec::new(), parents));
                entry.5 += 1;
                if let Some(b) = bb {
                    if is_ref_kw || entry.6.len() < 5 {
                        entry.6.push(b);
                    }
                }
            }
            println!("UNIQUE OBJECTS IN ROOM ({}):", by_oid.len());
            for (oid, (name, cat, solid, vis, pers, cnt, bbs, parents)) in &by_oid {
                println!(
                    "  oid={:4} cnt={:3} cat={:<7?} solid={:<5} vis={:<5} pers={:<5} name='{}' parents={:?} sample_bb={:?}",
                    oid, cnt, cat, solid, vis, pers, name, parents, bbs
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
                    "SURROGATE SOME: exact_plats={} start_plat={} d1_start={} refreshers={}",
                    sp.exact_plats.len(),
                    sp.start_plat,
                    sp.min_dist1_goal[sp.start_plat],
                    sp.static_refreshers.len(),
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

        assert!(
            sf.active_search.as_ref().is_some_and(|s| s.surrogate_planner.is_some()),
            "rCatharsis2 must initialize FastSurrogatePlanner"
        );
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
                println!(
                    "FOUND SOLUTION for rCatharsis2 in {:.2}s! frames={} ({:.2}s) goal='{}' min_haz={:?} traj_len={} mech={}",
                    t0.elapsed().as_secs_f32(),
                    sol.total_frames,
                    sol.total_frames as f64 / f64::from(sol.room_speed.max(1)),
                    sol.goal_label,
                    sol.min_hazard_px,
                    sol.trajectory.len(),
                    sol.mechanics_triggered,
                );
            },
            ShortcutStatus::NotFound { reason, explored_nodes, .. } => {
                panic!("DIAG STATUS rCatharsis2: NotFound ({}): {}", explored_nodes, reason);
            },
            ShortcutStatus::Scanning { .. } => {
                panic!("DIAG STATUS rCatharsis2: Still scanning at 30s.");
            },
            other => {
                panic!("DIAG STATUS rCatharsis2: {:?}", std::mem::discriminant(other));
            },
        }

        drop(game);
        let _ = std::fs::remove_dir_all(&temp_dir);
        if let Some(cwd) = orig_cwd {
            let _ = std::env::set_current_dir(cwd);
        }
    }

    #[test]
    fn surrogate_parallel_batch_discovers_same_edges_deterministically() {
        let (rw, rh) = (192, 192);
        let pw = (rw + 1) as usize;
        let rel = [-5, -12, 5, 8];
        let mut solid_px = vec![0u8; (rw * rh) as usize];
        let hazard_px = vec![0u8; (rw * rh) as usize];
        let fill_rect = |grid: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32| {
            for py in y0..=y1 {
                for px in x0..=x1 {
                    grid[(py * rw + px) as usize] = 1;
                }
            }
        };
        fill_rect(&mut solid_px, 0, 160, rw - 1, rh - 1);
        fill_rect(&mut solid_px, 16, 112, 47, 127);
        fill_rect(&mut solid_px, 80, 96, 111, 111);
        fill_rect(&mut solid_px, 144, 112, 175, 127);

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
        let exact_plats = vec![
            ExactPlat { y: 160, sy_i: 151, safe_x0: 10, safe_x1: 180 },
            ExactPlat { y: 112, sy_i: 103, safe_x0: 21, safe_x1: 42 },
            ExactPlat { y: 96, sy_i: 87, safe_x0: 85, safe_x1: 106 },
            ExactPlat { y: 112, sy_i: 103, safe_x0: 149, safe_x1: 170 },
        ];
        let goal_bboxes = vec![[152, 80, 168, 111]];
        let map_ref = SurrogateMapRef {
            phys: &phys,
            rw,
            rh,
            pw,
            rel,
            solid_pref: &solid_pref,
            hazard_pref: &hazard_pref,
            plat_pref: &[],
            static_platforms: &[],
            static_refreshers: &[],
            exact_plats: &exact_plats,
            goal_id: 4,
            goal_bboxes: &goal_bboxes,
            goal_center: (160.0, 96.0),
            cw: (rw as usize) / 4,
            ch: (rh as usize) / 4,
        };
        let init = vec![(96.0, 151.0, 0.0, true, false, true)];
        let targets = [1usize, 2, 3];

        let seq_res: Vec<_> = targets
            .iter()
            .map(|&pj| FastSurrogatePlanner::run_gbfs_core(&map_ref, &init, pj, None, 40_000, 130, false, None, 0))
            .collect();
        let par_res: Vec<_> = std::thread::scope(|scope| {
            let mref = &map_ref;
            let init_ref = &init;
            let handles: Vec<_> = targets
                .iter()
                .map(|&pj| scope.spawn(move || FastSurrogatePlanner::run_gbfs_core(mref, init_ref, pj, None, 40_000, 130, false, None, 0)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert!(surrogate_worker_count() >= 2);
        assert_eq!(seq_res, par_res);
        assert!(seq_res.iter().all(|(w, _)| w.is_some()));
    }

    #[test]
    fn segment_opt_splice_and_preserves_surrounding_frames() {
        let mut r = crate::game::replay::Replay::new(12345, 99);
        for i in 0..10 {
            let fr = r.new_frame();
            fr.mouse_x = i;
            if i == 1 || i == 8 {
                fr.inputs.push(crate::game::replay::Input::KeyPress(37));
            }
        }
        let replacement = r.get_slice(2, 4).unwrap().to_vec();
        segment_opt::apply_segment_replacement(&mut r, 2, 7, &replacement);
        assert_eq!(r.frame_count(), 7);
        assert_eq!(r.get_frame(1).unwrap().mouse_x, 1);
        assert_eq!(r.get_frame(2).unwrap().mouse_x, 2);
        assert_eq!(r.get_frame(3).unwrap().mouse_x, 3);
        assert_eq!(r.get_frame(4).unwrap().mouse_x, 7);
        assert_eq!(r.get_frame(5).unwrap().mouse_x, 8);
        assert!(r.get_frame(5).unwrap().inputs.contains(&crate::game::replay::Input::KeyPress(37)));
    }


use super::*;
// Local end-to-end fixture. Give it a private, clean copy of the user's game, not a savestate.
#[test]
#[ignore = "requires locally supplied Hundred Trials game"]
fn hundred_trials_native_run() {
    use crate::game::replay::Replay;
    let exe = std::path::PathBuf::from(std::env::var("HT_EXE").expect("HT_EXE"));
    let out = std::path::PathBuf::from(std::env::var("HT_OUT").expect("HT_OUT"));
    let temp = std::env::temp_dir().join(format!("opengmk-hundred-trials-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let mut b = std::fs::read(&exe).unwrap();
    let assets = gm8exe::reader::from_exe(&mut b, None::<fn(&str)>, false, true).unwrap();
    let mut game = Game::launch(
        assets,
        exe,
        vec![],
        Some(temp.clone()),
        encoding_rs::SHIFT_JIS,
        false,
        0,
        None,
        crate::game::PlayType::Record,
    )
    .unwrap();
    game.virtual_fs = true;
    game.clock = GameClock::SpoofedNanos(10_000_000_000);
    game.rand.set_seed(424242);
    let mut rep = Replay::new(10_000_000_000, 424242);
    if let Ok(path) = std::env::var("HT_FROM") {
        rep = Replay::from_file(&path.into()).unwrap();
        if let Ok(value) = std::env::var("HT_TRIM_FRAMES") {
            let frames = value.parse::<usize>().expect("HT_TRIM_FRAMES must be a nonnegative frame count");
            assert!(frames <= rep.frame_count(), "cannot extend a replay by trimming");
            rep.truncate_frames(frames);
        }
        game.clock = GameClock::SpoofedNanos(rep.start_time);
        game.rand.set_seed(rep.start_seed);
        game.stored_events.extend(rep.startup_events.iter().cloned());
        game.replay_consume_events = true;
    }
    game.init().unwrap();
    if let Some(SceneChange::Room(id)) = game.scene_change {
        game.load_room(id).unwrap()
    }
    if !game.replay_consume_events {
        rep.startup_events = game.stored_events.iter().cloned().collect()
    }
    game.stored_events.clear();
    game.replay_consume_events = false;
    game.speculative_sim = true;
    let mut classifier = ObjectClassifier::new();
    let pos = |g: &Game| {
        let mut it = g.room.instance_list.iter_by_drawing();
        while let Some(h) = it.next(&g.room.instance_list) {
            let p = g.room.instance_list.get(h);
            if p.object_index.get() == 0 {
                return Some((p.x.get().into_inner(), p.y.get().into_inner()));
            }
        }
        None
    };
    // Independent audit only: these labels are never read by the solver.
    let audit=std::env::var_os("HT_VERIFY").is_some();
    let mut labels=std::collections::BTreeSet::<i32>::new();
    let mark_ids:Vec<_>=if audit{game.assets.objects.iter().enumerate().filter_map(|(id,o)| {
        o.as_ref().and_then(|o|o.name.decode(game.encoding).to_ascii_lowercase().starts_with("drawstageno").then_some(id as i32))
    }).collect()}else{vec![]};
    let label_fid=game.compiler.find_field_id(b"stno");
    let mut last_cell=None;
    for i in 0..rep.frame_count() {
        let before = game.room.id;
        let err = crate::game::recording::replay_player::step_replay_frame_in_batch(
            &mut game,
            rep.get_frame(i).unwrap(),
            true,
        );
        assert!(err.is_none(), "replay error {i} {err:?}");
        if audit && !mark_ids.is_empty() {
            if let (Some((px,py)),Some(v),Some(fid))=(pos(&game),game.room.views.iter().find(|v|v.visible && v.source_w>0 && v.source_h>0),label_fid) {
                let key=(game.room.id,(px as i32).div_euclid(v.source_w),(py as i32).div_euclid(v.source_h),v.source_x.div_euclid(v.source_w),v.source_y.div_euclid(v.source_h));
                if last_cell!=Some(key) {
                    let mut visible=false;
                    for &id in &mark_ids {
                        let mut it=game.room.instance_list.iter_by_identity(id);
                        while let Some(h)=it.next(&game.room.instance_list) {
                            let s=game.room.instance_list.get(h);let (x,y)=(s.x.get().to_i32(),s.y.get().to_i32());
                            if (x.div_euclid(v.source_w),y.div_euclid(v.source_h))!=(key.1,key.2)
                                || x<v.source_x||x>=v.source_x+v.source_w||y<v.source_y||y>=v.source_y+v.source_h{continue;}
                            if let Some(n)=s.fields.borrow().get(&fid).and_then(|f| f.get(0)).and_then(|v|v.as_real().map(|n|n.to_i32())){
                                if (1..=100).contains(&n){visible=true;if labels.insert(n){println!("NATIVE LABEL {n} room={} frame={}",game.room.id,i+1);}}
                            }
                        }
                    }
                    // If the camera is still catching up, try the next frame.
                    last_cell=visible.then_some(key);
                }
            }
        }
        if before != game.room.id {
            println!("REPLAY {} {before}->{} {:?}", i + 1, game.room.id, pos(&game));
        }
    }
    if let Ok(path) = std::env::var("HT_CAPTURE") {
        // Capture the game viewport and HUD, not the editor static-room preview.
        let w = game.unscaled_width.max(1);
        let h = game.unscaled_height.max(1);
        game.renderer.set_suppress_draws(false);
        game.speculative_sim = false;
        game.renderer.resize_framebuffer(w, h, false);
        game.draw().unwrap();
        game.renderer.flush_queue();
        let pixels = game.renderer.get_pixels(0, 0, w as i32, h as i32);
        image::save_buffer(path, &pixels, w, h, image::ColorType::Rgba8).unwrap();
    }
    if let Ok(s) = std::env::var("HT_VERIFY") {
        assert_eq!(game.room.id, s.parse::<i32>().unwrap());
        assert!(pos(&game).is_some(), "must finish alive");
        println!("NATIVE LABELS {} {:?}",labels.len(),labels);
        if let Ok(ids)=std::env::var("HT_VERIFY_OBJECTS"){
            let filter:std::collections::BTreeSet<i32>=ids.split(',').filter_map(|s|s.trim().parse().ok()).collect();
            let mut objects=Vec::new();
            let mut it=game.room.instance_list.iter_by_drawing();
            while let Some(h)=it.next(&game.room.instance_list){
                let i=game.room.instance_list.get(h);let oid=i.object_index.get();
                if filter.contains(&oid){objects.push((oid,i.x.get().round().to_i32(),i.y.get().round().to_i32()));}
            }
            objects.sort_unstable();
            println!("NATIVE OBJECTS {} {:?}",objects.len(),objects);
        }
        if std::env::var_os("HT_REQUIRE_ALL_STAGES").is_some(){
            assert_eq!(game.room.id,272);assert_eq!(labels,(1..=100).collect(),"not all named stages observed");
        }
        if let Some(h)=game.room.instance_list.iter_by_identity(0).next(&game.room.instance_list){
            let i=game.room.instance_list.get(h);let f=i.fields.borrow();
            let field=|k:&[u8]|game.compiler.find_field_id(k).and_then(|key|f.get(&key)).and_then(|v|v.get(0)).and_then(|v|v.as_real()).map(|r|r.into_inner());
            println!("NATIVE PLAYER frame={} hspeed={} vspeed={} djump={:?} image_xscale={}",rep.frame_count(),i.hspeed.get().into_inner(),i.vspeed.get().into_inner(),field(b"djump"),i.image_xscale.get().into_inner());
        }
        println!("VERIFIED {} {} {:?}", rep.frame_count(), game.room.id, pos(&game));
        return;
    }
    let vks = ShortcutVks::resolve();
    let mut held = read_held_mask_from_game(&game, &vks);
    let play = |g: &mut Game, r: &mut Replay, held: &mut u16, m: u16| {
        let (f, n) = build_frame_from_mask(*held, m, &vks, (0, 0));
        *held = n;
        assert!(step_sim_frame(g, &f));
        *r.new_frame() = f;
    };
    // Optional real-game performance regression: count all native frames from
    // this exact input checkpoint, including door activation and alarms.
    let input_frame = rep.frame_count();
    if rep.frame_count() == 0 {
        for _ in 0..600 {
            if game.room.id == 109 {
                break;
            }
            let m = if [197, 110, 111].contains(&game.room.id) && held == 0 { MASK_JUMP } else { 0 };
            play(&mut game, &mut rep, &mut held, m);
        }
        assert_eq!(game.room.id, 109, "title/menu");
        rep.to_file(&out.with_extension("menu.gmtas")).unwrap();
    }
    let settings = RecordSettings::load_or_default(&temp);
    let mut cfg = ProjectConfig::from_file_or_default(&temp.join("project.cfg"));
    let mut via = std::env::var("HT_VIA")
        .unwrap_or_default()
        .split(';')
        .filter(|v| !v.is_empty())
        .map(|v| {
            let xyz: Vec<i32> = v.split(',').map(|s| s.parse().unwrap()).collect();
            (xyz[0], xyz[1], xyz[2])
        })
        .collect::<std::collections::VecDeque<_>>();
    // Optional diagnostic target only; the full run never supplies it.
    // Coordinates identify an original live block, not a desired world edit.
    let mut shot_probe=std::env::var("HT_TEST_BARRIER").ok().map(|value|{
        let p:Vec<i32>=value.split(',').map(|s|s.trim().parse().unwrap()).collect();
        assert_eq!(p.len(),2,"HT_TEST_BARRIER expects original block centre X,Y");(p[0],p[1])
    });
    for _ in 0..450 {
        let room = game.room.id;
        println!("STAGE {room} frame={} pos={:?}", rep.frame_count(), pos(&game));
        if room == 272 {
            println!("NATIVE CLEARED");
            return;
        }
        if let Ok(stop) = std::env::var("HT_STOP") {
            if room == stop.parse::<i32>().unwrap() {
                if let Ok(value) = std::env::var("HT_MAX_ADDED_FRAMES") {
                    let cap: usize = value.parse().expect("HT_MAX_ADDED_FRAMES must be a nonnegative integer");
                    let elapsed = rep.frame_count() - input_frame;
                    assert!(pos(&game).is_some() && elapsed <= cap, "native route: {elapsed} frames, limit {cap}");
                }
                return;
            }
        }
        let goal=if let Some((x,y))=shot_probe.take(){
            let (px,py)=pos(&game).expect("live player");let mut found=None;
            let mut it=game.room.instance_list.iter_by_drawing();
            while let Some(h)=it.next(&game.room.instance_list){
                let i=game.room.instance_list.get(h);let oid=i.object_index.get();
                if (i.x.get().round().to_i32(),i.y.get().round().to_i32())!=(x,y) ||
                    !game.assets.objects.get_asset(oid).is_some_and(|o|o.name.decode(game.encoding).eq_ignore_ascii_case("BreakBlock")){continue;}
                let mask=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
                let bb=compute_gm8_bbox_i32(i,game.assets.sprites.get_asset(mask).map(|s|s.as_ref())).unwrap();
                found=Some(ShortcutGoalMode::ShotBarrier{room_id:room,oid,iid:i.id.get(),bbox:bb,station:[px.round()as i32,py.round()as i32]});
            }
            println!("DIAGNOSTIC native shootable goal; not an autonomous route");
            found.expect("no live original breakable at the requested position")
        }else if let Some(&(_, x, y)) = via.front().filter(|v| v.0 == room) {
            via.pop_front();
            ShortcutGoalMode::CustomPoint(x, y)
        } else if room == 109 {
            // Select the real portal by its in-game menu label, not a manually
            // supplied map coordinate (and never pick the adjacent Load Game).
            let label=game.compiler.find_field_id(b"difName").expect("difficulty label");
            let mut it=game.room.instance_list.iter_by_drawing();
            let mut medium=None;
            while let Some(h)=it.next(&game.room.instance_list){
                let i=game.room.instance_list.get(h);
                if !i.fields.borrow().get(&label).and_then(|f|f.get(0)).is_some_and(|v|
                    String::from_utf8_lossy(&v.as_bytes()).to_ascii_lowercase().contains("medium")){continue;}
                let mask=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
                let bb=compute_gm8_bbox_i32(i,game.assets.sprites.get_asset(mask).map(|s|s.as_ref())).expect("difficulty portal bounds");
                let cx=(bb[0]+bb[2])/2;let cy=(bb[1]+bb[3])/2;
                let near=pos(&game).is_some_and(|(x,y)|(x-f64::from(cx)).abs()<64. && (y-f64::from(cy)).abs()<48.);
                // SpecificEntry is an Up-operated door, not a passive portal.
                // Approach the selected live bounds before asking for contact;
                // any candidate is verified by an actual transition on Medium.
                medium=Some(if near{ShortcutGoalMode::SpecificObject(i.object_index.get())}
                    else{ShortcutGoalMode::CustomPoint(cx+(bb[2]-bb[0]+1)/3,cy)});break;
            }
            medium.expect("Medium portal")
        } else {
            let mut next_rooms = game.room_order.iter().skip_while(|r| **r != room).skip(1);
            let dest = *next_rooms.next().expect("next room");
            let fid = game.compiler.find_field_id(b"roomTo");
            let mut targets = Vec::new();
            let mut local_doors=Vec::new();
            let mut row_doors=Vec::new();
            let mut door_count=0usize;
            let (vw,vh)=game.room.views.iter().find(|v|v.visible && v.source_w>0&&v.source_h>0)
                .map(|v|(v.source_w,v.source_h)).unwrap_or((800,608));
            let (px,py)=pos(&game).expect("live player");
            let mut other = std::collections::BTreeSet::new();
            let mut it = game.room.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&game.room.instance_list) {
                let i = game.room.instance_list.get(h);
                let id = i.object_index.get();
                if ![765, 347, 249, 472].contains(&id) {
                    continue;
                }
                if id==765 {
                    door_count+=1;
                    if (i.y.get().to_i32()-1).div_euclid(vh)==(py as i32).div_euclid(vh) {
                        let m=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
                        if let Some(bb)=compute_gm8_bbox_i32(i,game.assets.sprites.get_asset(m).map(|s|s.as_ref())) {
                            row_doors.push((id,bb));
                            if i.x.get().to_i32().div_euclid(vw)==(px as i32).div_euclid(vw){local_doors.push((id,bb));}
                        }
                    }
                }
                if !fid
                    .and_then(|k| i.fields.borrow().get(&k).and_then(|v| v.get(0)))
                    .is_some_and(|v| v.as_real().is_some_and(|r| r.to_i32() == dest))
                {
                    other.insert(id);
                    continue;
                }
                let mask = if i.mask_index.get() >= 0 { i.mask_index.get() } else { i.sprite_index.get() };
                if let Some(bb) = compute_gm8_bbox_i32(i, game.assets.sprites.get_asset(mask).map(|s| s.as_ref())) {
                    targets.push((id, bb));
                }
            }
            // Several trials can occupy separate camera cells in one GM room.
            // In that case the forward door in this cell is authoritative;
            // it may revisit an earlier room or reload its own room.
            let (id,bb)=if local_doors.len()==1 && (door_count>1 || targets.is_empty()) {
                local_doors[0]
            } else if local_doors.is_empty() && row_doors.len()==1 && door_count>1 {
                row_doors[0]
            } else {targets.first().copied().unwrap_or((765,[0,0,0,0]))};
            if id == 765 && bb != [0, 0, 0, 0] {
                ShortcutGoalMode::SpecificEntry { room_id: room, object_index: id, bbox: bb }
            } else if id == 347 && !targets.is_empty() {
                ShortcutGoalMode::WarpDestination { from: room, to: dest, object_index: id }
            } else {
                ShortcutGoalMode::SpecificObject(id)
            }
        };
        let mut sf = ShortcutFinderState::new();
        sf.config.goal_mode = goal;
        cfg.current_frame = rep.frame_count();
        let renderer = game.renderer.state();
        let root_snapshot = FastSearchSnapshot::capture(&game);
        let anchor_state = |g: &Game| (g.room.id, pos(g), g.rand.seed(), g.clock.as_nanos());
        let anchor = anchor_state(&game);
        sf.start_scan(&mut game, &renderer, &renderer, &cfg, &mut classifier, &settings, false, Language::English);
        assert_eq!(anchor_state(&game), anchor, "start_scan changed the TAS anchor");
        if let Some(an) = &sf.last_analysis {
            println!(
                "SCAN {:?} p={:?} doors={:?} platform={} solid={} moving_haz={}",
                goal,
                an.player_start,
                an.warps_and_exits.iter().map(|w| (w.object_index, w.bbox)).collect::<Vec<_>>(),
                an.static_platforms.len(),
                an.moving_solid_count,
                an.moving_hazard_count
            );
        }
        let t = Instant::now();
        let limit = std::env::var("HT_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
        let mut tunnel_best:Option<Vec<u16>>=None;
        while sf.is_scanning() && t.elapsed().as_secs() < limit {
            if let Some(combat_brute::NativeBrute::Tunnel(t))=sf.active_search.as_ref().and_then(|s|s.combat_brute.as_ref()){
                if tunnel_best.as_ref().map_or(true,|x|x.len()<t.partial().len()){
                    tunnel_best=Some(t.partial().to_vec());
                }
            }
            assert!(sf.active_search.as_ref().is_some_and(|s| s.bruteforcer.is_some() || s.combat_brute.is_some()), "Bruteforcer not selected");
            sf.tick_search(&mut game, &renderer, &renderer, &mut classifier, &settings, 15000, Language::English);
            assert_eq!(anchor_state(&game), anchor, "search slice changed the TAS anchor");
        }
        if std::env::var_os("HT_TEST_MODEL_CACHE").is_some() {
            let expected_spikes = sf
                .active_search
                .as_ref()
                .and_then(|s| s.bruteforcer.as_ref())
                .map(|b| b.spike_cache_summary());
            let cached_room_has_spikes = sf.brute_room_cache.values().any(|c| c.spikes.is_some());
            assert!(sf.brute_room_cache_hits == 0);
            let hits = sf.brute_room_cache_hits;
            root_snapshot.restore(&mut game);
            sf.start_scan(&mut game, &renderer, &renderer, &cfg, &mut classifier, &settings, true, Language::English);
            assert!(sf.brute_room_cache_hits > hits, "identical room retry did not reuse its physics forecast");
            assert_eq!(anchor_state(&game), anchor);
            if cached_room_has_spikes {
                let (cached_stage, cached_summary) = {
                    let s = sf.active_search.as_ref().expect("active search on cache hit");
                    let b = s.bruteforcer.as_ref().expect("bruteforcer active on cache hit");
                    assert!(!b.forecast_pending(), "cache hit must not re-run SpikeForecast");
                    let summary = b.spike_cache_summary();
                    if let Some(expected) = &expected_spikes {
                        assert_eq!(&summary, expected, "cached spikes must match first run");
                    }
                    (s.stage_idx, summary)
                };
                for _ in 0..8 {
                    if !sf.is_scanning() {
                        break;
                    }
                    sf.tick_search(&mut game, &renderer, &renderer, &mut classifier, &settings, 15000, Language::English);
                    assert_eq!(anchor_state(&game), anchor, "cached search slice changed the TAS anchor");
                    if let Some(s) = sf.active_search.as_ref() {
                        if let Some(b) = s.bruteforcer.as_ref() {
                            assert!(!b.forecast_pending(), "forecast reactivated after cache hit");
                            if s.stage_idx == cached_stage {
                                assert_eq!(b.spike_cache_summary(), cached_summary, "cached spikes corrupted across ticks");
                            }
                        }
                    }
                }
            }
            sf.cancel_scan();
            root_snapshot.restore(&mut game);
            println!("BRUTE ROOM MODEL CACHE REUSED (spikes_checked={cached_room_has_spikes})");
            return;
        }
        let frames = match &sf.status {
            ShortcutStatus::Found(s) => s.input_steps.clone(),
            other => {
                if let ShortcutStatus::NotFound { reason, explored_nodes, .. } = other {
                    println!("STOP {reason} visited={explored_nodes}");
                }
                if let Some(t)=tunnel_best.as_ref(){
                    for &step in t{
                        play(&mut game,&mut rep,&mut held,step);
                        assert!(pos(&game).is_some());
                    }
                    rep.to_file(&out.with_extension("partial.gmtas")).unwrap();
                }
                if let Some(p) = sf.last_partial {
                    let proposed=p.steps.len();
                    let from=rep.frame_count();let mut alive=pos(&game);
                    for m in p.steps {
                        play(&mut game, &mut rep, &mut held, m);
                        if pos(&game).is_none() {
                            rep.truncate_frames(rep.frame_count() - 1);
                            break;
                        }
                        alive=pos(&game);
                    }
                    println!("NATIVE PARTIAL {} {:?}, frame={} (proposed={})",rep.frame_count()-from,alive,rep.frame_count(),proposed);
                    rep.to_file(&out.with_extension("partial.gmtas")).unwrap();
                }
                panic!("cannot verify goal {goal:?} in room {room}");
            },
        };
        println!("FOUND {} {:?}", frames.len(), t.elapsed());
        // A boss can create a door only at the end of the sequence; the game's
        // room list includes bonus/unused entries and is not a transition graph.
        let mut expected = match goal { ShortcutGoalMode::WarpDestination{to,..}=>Some(to), _=>None };
        let room_to=game.compiler.find_field_id(b"roomTo");
        let mut expected_landing=None;
        let pos_before=pos(&game);

        for m in frames {
            if expected.is_none() {
                let (oid,bb)=match goal {
                    ShortcutGoalMode::SpecificObject(o)=>(Some(o),None),
                    ShortcutGoalMode::SpecificEntry{object_index,bbox,..}=>(Some(object_index),Some(bbox)),
                    _=>(None,None),
                };
                if let (Some(oid), Some(fid))=(oid,room_to) {
                    let mut iter=game.room.instance_list.iter_by_identity(oid);
                    let mut dests=std::collections::BTreeSet::new();
                    while let Some(h)=iter.next(&game.room.instance_list) {
                        let i=game.room.instance_list.get(h);
                        let mask=if i.mask_index.get()>=0{i.mask_index.get()}else{i.sprite_index.get()};
                        if bb.is_some() && compute_gm8_bbox_i32(i,game.assets.sprites.get_asset(mask).map(|s|s.as_ref()))!=bb {continue;}
                        if bb.is_some() {
                            let fields=i.fields.borrow();
                            let local=|k:&[u8]| fields.get(&game.compiler.find_field_id(k)?)?.get(0)?.as_real().map(|n|n.into_inner());
                            expected_landing=local(b"warpx").zip(local(b"warpy"));
                        }
                        if let Some(to)=i.fields.borrow().get(&fid).and_then(|f| f.get(0)).and_then(|v|v.as_real().map(|n|n.to_i32())){
                            // A specifically selected door may lead to another stage in this room.
                            if (to!=room || bb.is_some()) && game.assets.rooms.get_asset(to).is_some(){dests.insert(to);}
                        }
                    }
                    if dests.len()==1 {expected=dests.iter().next().copied();}
                }
            }
            play(&mut game, &mut rep, &mut held, m);
            if game.room.id != room {
                break;
            };
            assert!(pos(&game).is_some(), "lost player");
        }
        if game.room.id == room && matches!(goal, ShortcutGoalMode::SpecificObject(_)) {
            for i in 0..20 {
                play(&mut game, &mut rep, &mut held, if i == 1 { MASK_UP } else { 0 });
                if game.room.id != room {
                    break;
                }
            }
        }
        if room==109 && game.room.id!=room{
            let key=game.compiler.find_field_id(b"difficulty").expect("difficulty field");
            let difficulty=game.globals.fields.get(&key).and_then(|f|f.get(0)).and_then(|v|v.as_real()).map(|r|r.to_i32());
            // The on-screen Medium! portal in this game's original menu declares dif=1.
            assert_eq!(difficulty,Some(1),"wrong difficulty menu portal");
        }
        if game.room.id != room && room != 109 {
            let next = expected.or_else(||game.room_order.iter().skip_while(|r| **r != room).nth(1).copied());
            assert_eq!(Some(game.room.id), next, "Wrong-way warp must never count as a clear");
        }
        println!("END {} -> {} at {} {:?}", room, game.room.id, rep.frame_count(), pos(&game));
        rep.to_file(&out).unwrap();
        rep.to_file(&out.with_extension(format!("{}.gmtas", rep.frame_count()))).unwrap();
        if let ShortcutGoalMode::ShotBarrier{oid,iid,..}=goal{
            assert_eq!(game.room.id,room);assert!(!combat_brute::barrier_present(&game,oid,iid),"target still exists");
            println!("VERIFIED NATIVE PROJECTILE REMOVAL {iid}");return;
        }
        assert!(
            game.room.id != room || matches!(goal, ShortcutGoalMode::CustomPoint(..)) ||
                (expected==Some(room) && expected_landing.zip(pos(&game)).zip(pos_before).is_some_and(|(((tx,ty),(x,y)),(px,py))|
                    (x-tx).abs()<=4. && (y-ty).abs()<=4. && (x-px).hypot(y-py)>32.)),
            "No real transition at {goal:?}"
        );
    }
    panic!("limit reached");
}

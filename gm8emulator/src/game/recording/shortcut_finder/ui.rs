use super::*;

fn endpoint_gap(x: f32, y: f32, rel: [i32; 4], goals: &[[i32; 4]]) -> Option<f32> {
    let [l, t, r, b] = rel.map(|n| n as f32);
    goals.iter().map(|&[x1, y1, x2, y2]| {
        let dx = (x1 as f32 - (x + r)).max(x + l - x2 as f32).max(0.0);
        let dy = (y1 as f32 - (y + b)).max(y + t - y2 as f32).max(0.0);
        dx.hypot(dy)
    }).reduce(f32::min)
}

#[test]
fn overlay_reports_gap_to_nearest_goal_hitbox() {
    let goals = [[0, 0, 5, 5], [322, 418, 347, 444]];
    let rel = [-5, -12, 5, 8];
    assert!(endpoint_gap(748.0, 243.0, rel, &goals).unwrap() > 400.0);
    assert_eq!(endpoint_gap(352.0, 430.0, rel, &goals), Some(0.0));
    assert_eq!(endpoint_gap(355.0, 406.0, rel, &goals), Some(5.0));
    assert_eq!(endpoint_gap(355.0, 406.0, rel, &[]), None);
}

impl ShortcutFinderState {
    #[allow(clippy::too_many_arguments)]
    pub fn draw_window(
        &mut self,
        frame: &imgui::Ui,
        game: &mut Game,
        game_running: bool,
        err_string: Option<&String>,
        config: &ProjectConfig,
        game_renderer_state: &RendererState,
        ui_renderer_state: &RendererState,
        classifier: &mut ObjectClassifier,
        record_settings: &mut RecordSettings,
        client_settings: &ClientSettings,
        shortcut_playback_progress: Option<(usize, usize)>,
        replay_edit_rev: u64,
    ) -> ShortcutUiAction {
        self.discard_stale_scan(replay_edit_rev);
        if !record_settings.shortcut_finder_open {
            return ShortcutUiAction::None;
        }
        let lang = client_settings.language;
        let mut is_open = record_settings.shortcut_finder_open;
        let mut action = ShortcutUiAction::None;
        let title = format!("{}###FindShortcutWindow", tr(lang, "Find Shortcut", "Поиск шортката"));

        frame
            .window(title)
            .opened(&mut is_open)
            .position([320.0, 120.0], imgui::Condition::FirstUseEver)
            .size([430.0, 470.0], imgui::Condition::FirstUseEver)
            .build(|| {
                if !game_running || err_string.is_some() {
                    frame.text_colored(
                        [1.0, 0.45, 0.45, 1.0],
                        tr(lang, "Game is not running or has crashed.", "Игра не запущена или упала с ошибкой."),
                    );
                    return;
                }

                if self.last_analysis.as_ref().map_or(true, |a| a.room_id != game.room.id)
                    && !self.is_scanning()
                {
                    self.refresh_analysis(game, game_renderer_state, ui_renderer_state, classifier, record_settings);
                }

                // Active Auto-Clear Playback banner
                if let Some((cur, total)) = shortcut_playback_progress {
                    frame.text_colored(
                        [0.35, 1.0, 0.65, 1.0],
                        tr(
                            lang,
                            "Executing shortcut automatically (Press Escape to stop)...",
                            "Авто-прохождение комнаты по шорткату (Esc для остановки)...",
                        ),
                    );
                    let frac = (cur as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                    ProgressBar::new(frac)
                        .size([-1.0, 18.0])
                        .overlay_text(format!("{}/{} {}", cur, total, tr(lang, "frames", "кадров")))
                        .build(frame);
                    frame.separator();
                }

                // 1. Room analysis summary
                if let Some(an) = &self.last_analysis {
                    frame.text_colored(
                        [0.65, 0.88, 1.0, 1.0],
                        &format!("{}: #{} ({})", tr(lang, "Room", "Комната"), an.room_id, an.room_name),
                    );
                    if frame.small_button(format!("{}##sf_reanalyze", tr(lang, "Analyze Room", "Обновить анализ")))
                        && !self.is_scanning()
                    {
                        self.refresh_analysis(game, game_renderer_state, ui_renderer_state, classifier, record_settings);
                    }
                }
                if let Some(an) = &self.last_analysis {
                    let entries = an.warps_and_exits.iter().filter(|w| is_up_activated_entry_name(&w.name)).count();
                    frame.text(&format!(
                        "  {} {} | {} {} | {} {} | {} {}",
                        tr(lang, "Exits:", "Выходы:"),
                        an.warps_and_exits.len() - entries,
                        tr(lang, "Up:", "Вверх:"),
                        entries,
                        tr(lang, "Mechanics:", "Механики:"),
                        an.mechanics.len(),
                        tr(lang, "Moving:", "Движущ.:"),
                        an.moving_hazard_count + an.moving_solid_count,
                    ));
                    if !an.open_edges.is_empty() {
                        let edges_str: Vec<&str> = an
                            .open_edges
                            .iter()
                            .map(|e| match e {
                                EdgeDir::Right => "R",
                                EdgeDir::Left => "L",
                                EdgeDir::Top => "T",
                                EdgeDir::Bottom => "B",
                            })
                            .collect();
                        frame.same_line();
                        frame.text_disabled(&format!("[{}: {}]", tr(lang, "Edges", "Края"), edges_str.join(",")));
                    }
                    let env_total = an.static_vines.len()
                        + an.static_waters.len()
                        + an.static_grav_arrows.len()
                        + an.static_platforms.len()
                        + an.static_refreshers.len()
                        + an.static_env_effects.len();
                    if env_total > 0 {
                        let mut parts = Vec::new();
                        if !an.static_vines.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Vines", "Лианы"), an.static_vines.len()));
                        }
                        if !an.static_waters.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Water", "Вода"), an.static_waters.len()));
                        }
                        if !an.static_grav_arrows.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Grav", "Грав."), an.static_grav_arrows.len()));
                        }
                        if !an.static_platforms.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Plat", "Платф."), an.static_platforms.len()));
                        }
                        if !an.static_refreshers.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Ref", "Сброс"), an.static_refreshers.len()));
                        }
                        if !an.static_env_effects.is_empty() {
                            parts.push(format!("{}({})", tr(lang, "Extra", "Доп."), an.static_env_effects.len()));
                        }
                        frame.text_disabled(&format!("  {}: {}", tr(lang, "Env", "Среда"), parts.join(" ")));
                    }
                }
                frame.text_disabled(tr(
                    lang,
                    "Frame limit: Unlimited (scans until goal touch; Esc/Stop to abort)",
                    "Лимит кадров: Без ограничений (ищет до касания цели; Esc/Стоп)",
                ));

                frame.separator();

                // 2. Goal, Click-Pick & Waypoints
                let current_goal_label = match self.config.goal_mode {
                    ShortcutGoalMode::Auto => tr(
                        lang,
                        "Auto (Next Room / Warp / Portal / Exit)",
                        "Авто (След. комната / Варп / Портал / Выход)",
                    )
                    .to_owned(),
                    ShortcutGoalMode::RoomEdge(e) => e.label(lang).to_owned(),
                    ShortcutGoalMode::CustomPoint(gx, gy) => {
                        format!("{} ({}, {})", tr(lang, "Point", "Точка"), gx, gy)
                    },
            ShortcutGoalMode::ShotBarrier { .. } => "Destructible barrier".into(),
                    ShortcutGoalMode::SwitchContact { channel, .. } => format!("Switch {channel}"),
                    ShortcutGoalMode::WarpDestination { from, to, .. } => format!("{} -> {}", from, to),
                    ShortcutGoalMode::SpecificEntry { bbox, .. } => {
                        format!("{} ({}, {})", tr(lang, "Entry: Up", "Вход: Вверх"), (bbox[0] + bbox[2]) / 2, (bbox[1] + bbox[3]) / 2)
                    },
                    ShortcutGoalMode::SpecificObject(oid) => {
                        let name = self
                            .last_analysis
                            .as_ref()
                            .and_then(|a| a.all_non_hazard_objects.iter().find(|x| x.0 == oid))
                            .map(|x| x.1.as_str())
                            .unwrap_or("Object");
                        format!("{} ({} #{})", tr(lang, "Target", "Цель"), name, oid)
                    },
                };
                let pick_btn_w = 104.0;
                let combo_w = (frame.content_region_avail()[0] - pick_btn_w - 52.0).max(140.0);
                frame.set_next_item_width(combo_w);
                if let Some(_cb) = frame.begin_combo(
                    format!("{}##sf_goal", tr(lang, "Goal", "Цель")),
                    &current_goal_label,
                ) {
                    if frame
                        .selectable_config(tr(
                            lang,
                            "Auto (Next Room / Warp / Portal / Exit)",
                            "Авто (След. комната / Варп / Портал / Выход)",
                        ))
                        .selected(self.config.goal_mode == ShortcutGoalMode::Auto)
                        .build()
                    {
                        self.config.goal_mode = ShortcutGoalMode::Auto;
                    }
                    for edge in EdgeDir::ALL {
                        if frame
                            .selectable_config(edge.label(lang))
                            .selected(self.config.goal_mode == ShortcutGoalMode::RoomEdge(edge))
                            .build()
                        {
                            self.config.goal_mode = ShortcutGoalMode::RoomEdge(edge);
                        }
                    }
                    if let Some(an) = &self.last_analysis {
                        if !an.warps_and_exits.is_empty() {
                            frame.separator();
                            for w in &an.warps_and_exits {
                                let label = if is_up_activated_entry_name(&w.name) {
                                    tr(lang, "Entry: Up", "Вход: Вверх")
                                } else {
                                    tr(lang, "Warp", "Варп")
                                };
                                let lbl = format!("[{}] {} (#{}, {:.0}, {:.0})", label, w.name, w.object_index, w.center.0, w.center.1);
                                let lbl = if let Some(to) = w.destination_room { format!("{} -> {}", lbl, to) } else { lbl };
                                let mode = w.goal_mode(an.room_id);
                                if frame.selectable_config(&lbl).selected(self.config.goal_mode == mode).build() {
                                    self.config.goal_mode = mode;
                                }
                            }
                        }
                        if !an.all_non_hazard_objects.is_empty() {
                            frame.separator();
                            for (oid, name) in &an.all_non_hazard_objects {
                                let lbl = format!("{} (#{})", name, oid);
                                if frame
                                    .selectable_config(&lbl)
                                    .selected(self.config.goal_mode == ShortcutGoalMode::SpecificObject(*oid))
                                    .build()
                                {
                                    self.config.goal_mode = ShortcutGoalMode::SpecificObject(*oid);
                                }
                            }
                        }
                    }
                }
                frame.same_line();
                {
                    let picking_goal = self.pick_mode == ShortcutPickMode::PickGoal;
                    let tok = if picking_goal {
                        Some(frame.push_style_color(StyleColor::Button, [0.20, 0.62, 0.42, 1.0]))
                    } else {
                        None
                    };
                    let lbl = if picking_goal {
                        tr(lang, "Picking...", "Кликни...")
                    } else {
                        tr(lang, "Pick Goal", "Цель кликом")
                    };
                    if frame.button_with_size(format!("{}##sf_pick_goal", lbl), [pick_btn_w, 0.0]) && !self.is_scanning() {
                        self.pick_mode = if picking_goal {
                            ShortcutPickMode::None
                        } else {
                            ShortcutPickMode::PickGoal
                        };
                    }
                    if let Some(t) = tok {
                        t.end();
                    }
                }
                if frame.is_item_hovered() {
                    frame.tooltip_text(tr(
                        lang,
                        "Left-click anywhere in the Game window to set the target point (or snap to a warp/object). Right-click/Esc cancels.",
                        "ЛКМ в окне игры задаёт точку цели (или прилипает к варпу/объекту). ПКМ/Esc — отмена.",
                    ));
                }

                // Keep intentionally chosen points. A point above a spike and a room
                // exit are distinct goals even if the room contains only one warp.
                if !self.is_scanning() && matches!(self.config.goal_mode, ShortcutGoalMode::CustomPoint(..)) {
                    if let Some(an) = &self.last_analysis {
                        if an.room_id == game.room.id {
                            if let [warp] = an.warps_and_exits.as_slice() {
                                frame.text(tr(lang, "Target: point, not the warp.", "Цель: точка, не варп."));
                                frame.same_line();
                                if frame.small_button(format!("{}##sf_target_warp", tr(lang, "Target warp", "Выбрать варп"))) {
                                    self.config.goal_mode = warp.goal_mode(an.room_id);
                                }
                            }
                        }
                    }
                }

                // Waypoints bar
                {
                    let picking_wp = self.pick_mode == ShortcutPickMode::PickWaypoint;
                    let tok = if picking_wp {
                        Some(frame.push_style_color(StyleColor::Button, [0.72, 0.52, 0.16, 1.0]))
                    } else {
                        None
                    };
                    let wp_btn = if picking_wp {
                        tr(lang, "Picking WP...", "Кликни WP...")
                    } else {
                        tr(lang, "+ Waypoint", "+ Точка пути")
                    };
                    if frame.small_button(format!("{}##sf_add_wp", wp_btn))
                        && !self.is_scanning()
                        && self.waypoints.len() < 4
                    {
                        self.pick_mode = if picking_wp {
                            ShortcutPickMode::None
                        } else {
                            ShortcutPickMode::PickWaypoint
                        };
                    }
                    if let Some(t) = tok {
                        t.end();
                    }
                    if !self.waypoints.is_empty() && !self.is_scanning() {
                        frame.same_line();
                        if frame.small_button(format!("{}##sf_clr_wp", tr(lang, "Clear WPs", "Сброс WP"))) {
                            self.waypoints.clear();
                        }
                    }
                    let mut remove_wp: Option<usize> = None;
                    for (wi, &(wx, wy)) in self.waypoints.iter().enumerate() {
                        frame.same_line();
                        if frame.small_button(&format!("WP{}:({},{}) x##sf_wp_{}", wi + 1, wx, wy, wi))
                            && !self.is_scanning()
                        {
                            remove_wp = Some(wi);
                        }
                    }
                    if let Some(idx) = remove_wp {
                        self.waypoints.remove(idx);
                    }
                }

                if !self.is_scanning() {
                    frame.text(tr(lang, "Method", "Метод"));
                    frame.same_line();
                    if frame.radio_button_bool("Bruteforcer##sf_primary", !self.force_explore) {
                        self.force_explore = false;
                    }
                    frame.same_line();
                    if frame.radio_button_bool("A* + Explore##sf_backup", self.force_explore) {
                        self.force_explore = true;
                    }
                }

                if CollapsingHeader::new(format!("{}###sf_opts_hdr", tr(lang, "Search Options", "Параметры поиска")))
                    .default_open(false)
                    .build(frame)
                {
                    let mut speed = self.config.playback_speed as i32;
                    if frame
                        .slider_config(
                            format!("{}##sf_spd", tr(lang, "Playback Speed", "Скорость авто-прохода")),
                            1,
                            8,
                        )
                        .display_format("%d f/tick")
                        .build(&mut speed)
                    {
                        self.config.playback_speed = speed as usize;
                    }
                    let mut clr = self.config.min_clearance_px as f32;
                    if frame
                        .slider_config(
                            format!("{}##sf_clr", tr(lang, "Extra Safety Margin", "Доп. запас от шипов")),
                            0.0,
                            8.0,
                        )
                        .display_format("%.1f px")
                        .build(&mut clr)
                    {
                        self.config.min_clearance_px = f64::from(clr);
                    }
                    frame.checkbox(
                        format!(
                            "{}##sf_shoot",
                            tr(lang, "Allow Shoot (Z) for triggers, buttons and ice", "Стрельба (Z) по кнопкам/триггерам")
                        ),
                        &mut self.config.allow_shoot,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_wait",
                            tr(lang, "Allow Wait timing for moving spikes", "Ожидание для движущихся шипов")
                        ),
                        &mut self.config.allow_wait,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_strict",
                            tr(lang, "Reject tight AABB squeezes below margin", "Строгий отсев по запасу AABB")
                        ),
                        &mut self.config.strict_clearance,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_polish",
                            tr(lang, "TAS Frame-Shaving Polish", "TAS-оптимизация (сжатие кадров)")
                        ),
                        &mut self.config.enable_tas_polish,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_cactus",
                            tr(lang, "Allow Cactus / Multi-Release", "Разрешить кактус / мульти-отпускание")
                        ),
                        &mut self.config.allow_cactus,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_rshift",
                            tr(lang, "Allow Dual-Shift (LShift + RShift)", "Разрешить Dual-Shift (LShift + RShift)")
                        ),
                        &mut self.config.allow_dual_shift,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_water_off",
                            tr(lang, "Water 1px Gravity Offset (Yuuutu)", "Вода со смещением +1px (Yuuutu)")
                        ),
                        &mut self.config.use_water_gravity_offset,
                    );
                    if frame.is_item_hovered() {
                        frame.tooltip_text(tr(
                            lang,
                            "Enable for older Yuuutu-style engines that check water 1px ahead along gravity instead of current position.",
                            "Включите для старых движков (Yuuutu), где вода проверяется со смещением 1px по гравитации.",
                        ));
                    }
                    frame.checkbox(
                        format!(
                            "{}##sf_wraph",
                            tr(lang, "Wrap Horizontal (Torus)", "Зацикливание по горизонтали")
                        ),
                        &mut self.config.wrap_horizontal,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_wrapv",
                            tr(lang, "Wrap Vertical (Torus)", "Зацикливание по вертикали")
                        ),
                        &mut self.config.wrap_vertical,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_heatmap",
                            tr(lang, "Show exploration heatmap", "Показывать тепловую карту поиска")
                        ),
                        &mut self.config.show_heatmap,
                    );
                    if frame.is_item_hovered() {
                        frame.tooltip_text(tr(
                            lang,
                            "Shows search activity for Bruteforcer and A* + Explore. Warmer cells had more visits.",
                            "Работает для Bruteforcer и A* + Explore. Чем теплее цвет, тем больше посещений.",
                        ));
                    }
                    frame.checkbox(
                        format!("{}##sf_draw", tr(lang, "Draw Trajectory Preview", "Рисовать траекторию")),
                        &mut self.config.show_trajectory,
                    );
                    frame.checkbox(
                        format!(
                            "{}##sf_hints",
                            tr(lang, "Highlight Detected Goals & Mechanics", "Подсветить цели и механики")
                        ),
                        &mut self.config.show_analysis_hints,
                    );
                }

                frame.separator();

                // 3. Action Area depending on state
                if self.active_search.is_some() {
                    let mut trigger_cancel = false;
                    let mut trigger_partial_apply = false;
                    let has_ready_partial = self.last_partial.as_ref().is_some_and(|p| {
                        p.anchor_frame == config.current_frame
                            && p.anchor_room == game.room.id
                            && !p.steps.is_empty()
                    });
                    let partial_len = self.last_partial.as_ref().map(|p| p.steps.len()).unwrap_or(0);
                    let can_stitch_graph_partial = self.active_search.as_ref().is_some_and(|s| {
                        s.anchor_frame == config.current_frame
                            && s.anchor_room == game.room.id
                            && (s.bruteforcer.is_some()
                                || s.surrogate_planner
                                    .as_ref()
                                    .is_some_and(|p| !p.root_grounded || p.best_reached_plat != p.start_plat))
                    });

                    if let Some(search) = &self.active_search {
                        let frac = (1.0 - (search.best_frontier_heur / search.initial_heur_px)).clamp(0.02, 0.99);
                        let elapsed_s = search.started_at.elapsed().as_secs_f32().max(0.05);
                        let rollouts_per_s = (search.rollouts_run as f32 / elapsed_s).round() as usize;
                        let sim_per_s = (search.simulated_frames as f32 / elapsed_s).round() as usize;
                        let plat_cnt = search.archive.values().filter(|c| c.grounded).count();
                        let stage_tag = if search.stage_goals.len() > 1 {
                            format!(
                                " · {} {}/{}",
                                tr(lang, "Stage", "Этап"),
                                search.stage_idx + 1,
                                search.stage_goals.len()
                            )
                        } else {
                            String::new()
                        };
                        if let Some(brute) = &search.bruteforcer {
                            let visited = brute.visited_count();
                            let states_per_s = (visited as f32 / elapsed_s).round() as usize;
                            let ram_mb = brute.approx_bytes() as f32 / (1024.0 * 1024.0);
                            frame.text_colored(
                                [1.0, 0.85, 0.30, 1.0],
                                &format!(
                                    "{} (#{} · {:.1}s · Jump-Bruteforcer A* P{}{})",
                                    tr(lang, "Scanning", "Сканирование"),
                                    search.attempt_number,
                                    elapsed_s,
                                    brute.pass_number(),
                                    stage_tag,
                                ),
                            );
                            ProgressBar::new(frac)
                                .size([-1.0, 20.0])
                                .overlay_text(format!(
                                    "{} st | {} st/s | {:.1} MB | ~{:.0}f",
                                    visited,
                                    states_per_s,
                                    ram_mb,
                                    search.best_frontier_heur
                                ))
                                .build(frame);
                        } else {
                            frame.text_colored(
                                [1.0, 0.85, 0.30, 1.0],
                                &format!(
                                    "{} (#{} · {:.1}s · {}{})",
                                    tr(lang, "Scanning", "Сканирование"),
                                    search.attempt_number,
                                    elapsed_s,
                                    if search.surrogate_planner.is_some() { "Surrogate A*" } else { "A* + Explore" },
                                    stage_tag,
                                ),
                            );
                            ProgressBar::new(frac)
                                .size([-1.0, 20.0])
                                .overlay_text(format!(
                                    "{} {} ({}p) | {} b/s | {} f/s | ~{:.0}px",
                                    search.archive.len(),
                                    tr(lang, "cells", "яч."),
                                    plat_cnt,
                                    rollouts_per_s,
                                    sim_per_s,
                                    search.best_frontier_heur
                                ))
                                .build(frame);
                        }
                        if let Some(best) = &search.best_candidate {
                            frame.text_colored(
                                [0.45, 1.0, 0.65, 1.0],
                                &format!(
                                    "{}: {}f ({})",
                                    tr(lang, "Goal reached! Polishing", "Цель достигнута! Доработка"),
                                    best.total_frames,
                                    best.goal_label
                                ),
                            );
                        }
                        if (has_ready_partial || can_stitch_graph_partial) && shortcut_playback_progress.is_none() {
                            let part_col = frame.push_style_color(StyleColor::Button, [0.20, 0.50, 0.42, 1.0]);
                            let lbl = if has_ready_partial {
                                format!(
                                    "{} ({}f)##sf_use_part",
                                    tr(lang, "Stop & Use Best Progress", "Стоп и применить лучший участок"),
                                    partial_len
                                )
                            } else {
                                format!(
                                    "{}##sf_use_part",
                                    tr(lang, "Stop & Use Best Progress", "Стоп и применить лучший участок")
                                )
                            };
                            if frame.button_with_size(lbl, [-1.0, 24.0]) {
                                trigger_partial_apply = true;
                            }
                            part_col.end();
                        }
                        let stop_col = frame.push_style_color(StyleColor::Button, [0.65, 0.22, 0.22, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_stop", tr(lang, "Stop Scan (Esc)", "Остановить (Esc)")),
                            [-1.0, 26.0],
                        ) {
                            trigger_cancel = true;
                        }
                        stop_col.end();
                    }

                    if trigger_partial_apply {
                        if let Some(act) = self.apply_best_partial(
                            game,
                            ui_renderer_state,
                            config,
                            classifier,
                            record_settings,
                            lang,
                        ) {
                            action = act;
                        }
                    } else if trigger_cancel {
                        self.cancel_scan();
                    }

                    return;
                }

                let mut trigger_scan: Option<bool> = None;
                let mut trigger_apply_saved_partial = false;
                let mut clear_status = false;
                let matching_partial_info = self
                    .last_partial
                    .as_ref()
                    .filter(|p| {
                        p.anchor_frame == config.current_frame
                            && p.anchor_room == game.room.id
                            && !p.steps.is_empty()
                    })
                    .map(|p| (p.steps.len(), p.label.clone()));

                match &self.status {
                    ShortcutStatus::Idle | ShortcutStatus::Cancelled => {
                        if matches!(self.status, ShortcutStatus::Cancelled) {
                            frame.text_disabled(tr(lang, "Scan cancelled.", "Поиск отменён."));
                        }
                        let btn_col = frame.push_style_color(StyleColor::Button, [0.18, 0.52, 0.36, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_start", tr(lang, "Find Shortcut", "Найти шорткат")),
                            [-1.0, 32.0],
                        ) {
                            trigger_scan = Some(false);
                        }
                        btn_col.end();
                        if let Some((plen, plbl)) = &matching_partial_info {
                            if shortcut_playback_progress.is_none() {
                                let pcol = frame.push_style_color(StyleColor::Button, [0.20, 0.50, 0.42, 1.0]);
                                if frame.button_with_size(
                                    format!(
                                        "{} ({}f · {})##sf_use_saved_part",
                                        tr(lang, "Use Best Progress", "Применить лучший участок"),
                                        plen,
                                        plbl
                                    ),
                                    [-1.0, 26.0],
                                ) {
                                    trigger_apply_saved_partial = true;
                                }
                                pcol.end();
                            }
                        }
                    },
                    ShortcutStatus::Scanning => {},
                    ShortcutStatus::Found(sol) => {
                        frame.text_colored(
                            [0.35, 1.0, 0.62, 1.0],
                            &format!(
                                "{} (#{})",
                                tr(lang, "Shortcut Found — Choose Action", "Путь найден — выберите действие"),
                                sol.attempt_number
                            ),
                        );
                        frame.text(&format!("{}: {}", tr(lang, "Target", "Цель"), sol.goal_label));
                        let secs = sol.total_frames as f64 / f64::from(sol.room_speed.max(1));
                        let saved_tag = if sol.saved_frames > 0 {
                            format!(" [-{}f TAS]", sol.saved_frames)
                        } else {
                            String::new()
                        };
                        frame.text(&format!(
                            "{}: {} f ({:.2}s){}",
                            tr(lang, "Length", "Длина"),
                            sol.total_frames,
                            secs,
                            saved_tag
                        ));
                        let haz_col = match sol.min_hazard_px {
                            Some(px) if px >= 3.0 => [0.40, 1.0, 0.55, 1.0],
                            Some(px) if px > 0.0 => [1.0, 0.82, 0.30, 1.0],
                            Some(_) => [0.80, 0.90, 0.45, 1.0],
                            None => [0.75, 0.85, 0.95, 1.0],
                        };
                        let haz_txt = sol
                            .min_hazard_px
                            .map(|d| format!("{:.1} px", d))
                            .unwrap_or_else(|| tr(lang, "no hazards nearby", "шипов рядом нет").to_owned());
                        frame.text_colored(
                            haz_col,
                            &format!("{}: {}", tr(lang, "Min AABB Clearance", "Мин. дистанция AABB"), haz_txt),
                        );
                        if sol.mechanics_triggered > 0 {
                            frame.text_colored(
                                [0.85, 0.65, 1.0, 1.0],
                                &format!(
                                    "{}: {}",
                                    tr(lang, "Mechanics / triggers activated", "Активировано механик/триггеров"),
                                    sol.mechanics_triggered
                                ),
                            );
                        }

                        let state_matches =
                            self.scan_revision == Some(replay_edit_rev)
                            && config.current_frame == sol.anchor_frame && game.room.id == sol.anchor_room;
                        if !state_matches {
                            frame.text_colored(
                                [1.0, 0.45, 0.35, 1.0],
                                tr(
                                    lang,
                                    "Current frame/room changed since scan! Re-scan before using path.",
                                    "Кадр или комната изменились после сканирования! Нажмите Пересканировать.",
                                ),
                            );
                        }

                        if !sol.notation_vertical.is_empty()
                            && CollapsingHeader::new(format!(
                                "{}###sf_jb_inputs",
                                tr(lang, "Jump-Bruteforcer Inputs", "Инпуты Jump-Bruteforcer")
                            ))
                            .default_open(false)
                            .build(frame)
                        {
                            frame.text_disabled("Vertical:");
                            frame.text_wrapped(&sol.notation_vertical);
                            if !sol.notation_horizontal.is_empty() {
                                frame.text_disabled("Horizontal:");
                                frame.text_wrapped(&sol.notation_horizontal);
                            }
                            if frame.small_button(format!("{}##sf_copy_jb", tr(lang, "Copy Notation", "Копировать"))) {
                                frame.set_clipboard_text(format!(
                                    "Vertical:\n{}\n\nHorizontal:\n{}",
                                    sol.notation_vertical, sol.notation_horizontal
                                ));
                            }
                        }

                        frame.spacing();

                        // Choice 1: Use Path (Auto-Clear)
                        let use_col = frame.push_style_color(
                            StyleColor::Button,
                            if state_matches {
                                [0.16, 0.58, 0.32, 1.0]
                            } else {
                                [0.30, 0.30, 0.30, 1.0]
                            },
                        );
                        if frame.button_with_size(
                            format!(
                                "{}##sf_use",
                                tr(lang, "Use Path (Auto-Clear Room)", "Использовать путь (Пройти руму)")
                            ),
                            [-1.0, 30.0],
                        ) && state_matches
                            && shortcut_playback_progress.is_none()
                        {
                            action = ShortcutUiAction::UsePath {
                                steps: sol.input_steps.clone(),
                                start_room: sol.anchor_room,
                                scan_revision: replay_edit_rev,
                            };
                        }
                        use_col.end();

                        // Choice 2: Re-scan (diversified scan for another variation)
                        let rescan_col = frame.push_style_color(StyleColor::Button, [0.22, 0.44, 0.72, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_rescan", tr(lang, "Re-scan (Find Another)", "Пересканировать путь")),
                            [-1.0, 26.0],
                        ) {
                            trigger_scan = Some(true);
                        }
                        rescan_col.end();

                        // Choice 3: Cancel / Dismiss
                        let cancel_col = frame.push_style_color(StyleColor::Button, [0.55, 0.22, 0.22, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_cancel_found", tr(lang, "Cancel", "Отмена")),
                            [-1.0, 24.0],
                        ) {
                            clear_status = true;
                        }
                        cancel_col.end();
                    },
                    ShortcutStatus::NotFound {
                        reason,
                        explored_nodes,
                        attempt_number,
                        ..
                    } => {
                        frame.text_colored(
                            [1.0, 0.55, 0.35, 1.0],
                            &format!(
                                "{} (#{}, {} {})",
                                tr(lang, "No Shortcut Found", "Шорткат не найден"),
                                attempt_number,
                                explored_nodes,
                                tr(lang, "nodes", "узлов")
                            ),
                        );
                        frame.text_wrapped(reason);
                        frame.spacing();
                        if let Some((plen, plbl)) = &matching_partial_info {
                            if shortcut_playback_progress.is_none() {
                                let pcol = frame.push_style_color(StyleColor::Button, [0.20, 0.50, 0.42, 1.0]);
                                if frame.button_with_size(
                                    format!(
                                        "{} ({}f · {})##sf_use_nf_part",
                                        tr(lang, "Use Best Progress", "Применить лучший участок"),
                                        plen,
                                        plbl
                                    ),
                                    [-1.0, 26.0],
                                ) {
                                    trigger_apply_saved_partial = true;
                                }
                                pcol.end();
                            }
                        }
                        let rescan_col = frame.push_style_color(StyleColor::Button, [0.22, 0.44, 0.72, 1.0]);
                        if frame.button_with_size(
                            format!("{}##sf_retry", tr(lang, "Re-scan", "Пересканировать")),
                            [-1.0, 28.0],
                        ) {
                            trigger_scan = Some(true);
                        }
                        rescan_col.end();
                        if frame.button_with_size(
                            format!("{}##sf_clear_nf", tr(lang, "Cancel", "Отмена")),
                            [-1.0, 24.0],
                        ) {
                            clear_status = true;
                        }
                    },
                }

                if trigger_apply_saved_partial {
                    if let Some(act) = self.apply_best_partial(
                        game,
                        ui_renderer_state,
                        config,
                        classifier,
                        record_settings,
                        lang,
                    ) {
                        action = act;
                    }
                } else if let Some(rescan) = trigger_scan {
                    self.scan_revision = Some(replay_edit_rev);
                    self.start_scan(
                        game,
                        game_renderer_state,
                        ui_renderer_state,
                        config,
                        classifier,
                        record_settings,
                        rescan,
                        lang,
                    );
                } else if clear_status {
                    self.clear_all();
                }
            });

        if record_settings.shortcut_finder_open != is_open {
            record_settings.shortcut_finder_open = is_open;
            record_settings.save();
        }
        action
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_shortcut_overlay(
    frame: &imgui::Ui,
    game: &Game,
    camera: Option<crate::game::recording::overlay::RoomViewport>,
    game_origin: [f32; 2],
    display_size: [f32; 2],
    record_settings: &RecordSettings,
    state: &mut ShortcutFinderState,
    playback_progress: Option<(usize, usize)>,
    lang: Language,
) {
    let cur_room = game.room.id;
    let picking = state.pick_mode;
    if picking != ShortcutPickMode::None && (frame.is_key_pressed(imgui::Key::Escape) || frame.is_mouse_clicked(imgui::MouseButton::Right)) {
        state.pick_mode = ShortcutPickMode::None;
    }

    let custom_goal = match state.config.goal_mode {
        ShortcutGoalMode::CustomPoint(gx, gy) => Some((gx, gy)),
        _ => None,
    };
    let has_waypoints = !state.waypoints.is_empty();
    let show_hints = record_settings.shortcut_finder_open && state.config.show_analysis_hints;
    let show_traj = state.config.show_trajectory;
    let show_heatmap = state.config.show_heatmap && state.last_heatmap.as_ref().is_some_and(|h| h.room_id == cur_room && h.max_count > 0);

    if !show_hints
        && !show_heatmap
        && picking == ShortcutPickMode::None
        && custom_goal.is_none()
        && !has_waypoints
        && (!show_traj
            || (state.current_solution().is_none()
                && state.live_trail().is_empty()
                && state.landmark_dots().is_empty()))
    {
        return;
    }

    let fb_w = game.unscaled_width.max(1) as f32;
    let fb_h = game.unscaled_height.max(1) as f32;
    let scale_x = display_size[0] / fb_w;
    let scale_y = display_size[1] / fb_h;
    let game_max = [game_origin[0] + display_size[0], game_origin[1] + display_size[1]];
    let viewports = camera.map_or_else(|| collect_viewports(game), |v| vec![v]);
    let draw_list = frame.get_window_draw_list();
    let hovered_win = frame.is_window_hovered();
    let mouse_scr = frame.io().mouse_pos;
    let mut picked_room_pt: Option<(i32, i32)> = None;

    for vp in &viewports {
        let (vp_min, vp_max) = vp.clip_rect(game_origin, scale_x, scale_y);
        let clip_min = [vp_min[0].max(game_origin[0]), vp_min[1].max(game_origin[1])];
        let clip_max = [vp_max[0].min(game_max[0]), vp_max[1].min(game_max[1])];
        if clip_max[0] <= clip_min[0] || clip_max[1] <= clip_min[1] {
            continue;
        }

        draw_list.with_clip_rect_intersect(clip_min, clip_max, || {
            if show_heatmap {
                if let Some(hm) = &state.last_heatmap {
                    if hm.room_id == cur_room && hm.max_count > 0 {
                        let log_max = (f32::from(hm.max_count) + 1.0).ln().max(1.0);
                        let csz = hm.cell_px as f64;
                        let mut palette = [ImColor32::from_rgba(0, 0, 0, 0); 16];
                        for (i, slot) in palette.iter_mut().enumerate() {
                            let t = (i as f32) / 15.0;
                            let (cr, cg, cb) = if t < 0.5 {
                                let u = t * 2.0;
                                (35.0 + u * 165.0, 145.0 - u * 65.0, 255.0 - u * 25.0)
                            } else {
                                let u = (t - 0.5) * 2.0;
                                (200.0 + u * 55.0, 80.0 + u * 155.0, 230.0 - u * 190.0)
                            };
                            let alpha = (75.0 + t * 120.0) as u8;
                            *slot = ImColor32::from_rgba(cr as u8, cg as u8, cb as u8, alpha);
                        }
                        for r in 0..hm.rows {
                            let y0 = (r as f64) * csz;
                            let y1 = y0 + csz;
                            let row_off = r * hm.cols;
                            let (mut c, end) = hm.row_span(r);
                            while c < end {
                                let cnt = hm.counts[row_off + c];
                                if cnt == 0 {
                                    c += 1;
                                    continue;
                                }
                                let bucket = (((f32::from(cnt) + 1.0).ln() / log_max) * 15.0)
                                    .round()
                                    .clamp(0.0, 15.0) as usize;
                                let c0 = c;
                                c += 1;
                                while c < end {
                                    let nc = hm.counts[row_off + c];
                                    if nc == 0 {
                                        break;
                                    }
                                    let nb = (((f32::from(nc) + 1.0).ln() / log_max) * 15.0)
                                        .round()
                                        .clamp(0.0, 15.0) as usize;
                                    if nb != bucket {
                                        break;
                                    }
                                    c += 1;
                                }
                                let p0 = vp.room_to_screen((c0 as f64) * csz, y0, game_origin, scale_x, scale_y);
                                let p1 = vp.room_to_screen((c as f64) * csz, y1, game_origin, scale_x, scale_y);
                                draw_list.add_rect(p0, p1, palette[bucket]).filled(true).build();
                            }
                        }
                    }
                }
            }

            if show_hints {
                if let Some(an) = &state.last_analysis {
                    if an.room_id == cur_room {
                        for w in &an.warps_and_exits {
                            let [l, t, r, b] = w.bbox;
                            let p0 = vp.room_to_screen(f64::from(l), f64::from(t), game_origin, scale_x, scale_y);
                            let p1 = vp.room_to_screen(f64::from(r + 1), f64::from(b + 1), game_origin, scale_x, scale_y);
                            draw_list
                                .add_rect(p0, p1, if is_up_activated_entry_name(&w.name) {
                                    ImColor32::from_rgba(70, 200, 255, 220)
                                } else {
                                    ImColor32::from_rgba(80, 255, 130, 210)
                                })
                                .thickness(1.6)
                                .build();
                        }
                        for m in &an.mechanics {
                            let [l, t, r, b] = m.bbox;
                            let p0 = vp.room_to_screen(f64::from(l), f64::from(t), game_origin, scale_x, scale_y);
                            let p1 = vp.room_to_screen(f64::from(r + 1), f64::from(b + 1), game_origin, scale_x, scale_y);
                            draw_list
                                .add_rect(p0, p1, ImColor32::from_rgba(205, 115, 255, 190))
                                .thickness(1.3)
                                .build();
                        }
                    }
                }
            }

            // Custom point goal & ordered waypoints guide
            let wp_col = ImColor32::from_rgba(255, 190, 65, 235);
            let mut guide_pts: Vec<[f32; 2]> = Vec::new();
            for (wi, &(wx, wy)) in state.waypoints.iter().enumerate() {
                let s = vp.room_to_screen(f64::from(wx), f64::from(wy), game_origin, scale_x, scale_y);
                guide_pts.push(s);
                draw_list.add_circle(s, 6.0, wp_col).thickness(2.0).build();
                draw_list.add_text([s[0] + 8.0, s[1] - 7.0], wp_col, &format!("WP{}", wi + 1));
            }
            if let Some((gx, gy)) = custom_goal {
                let s = vp.room_to_screen(f64::from(gx), f64::from(gy), game_origin, scale_x, scale_y);
                guide_pts.push(s);
                let gcol = ImColor32::from_rgba(90, 255, 145, 240);
                draw_list.add_circle(s, 7.5, gcol).thickness(2.0).build();
                draw_list.add_circle(s, 2.5, gcol).filled(true).build();
                draw_list.add_text([s[0] + 9.0, s[1] - 7.0], gcol, tr(lang, "GOAL", "ЦЕЛЬ"));
            }
            for pair in guide_pts.windows(2) {
                draw_list
                    .add_line(pair[0], pair[1], ImColor32::from_rgba(255, 190, 65, 115))
                    .thickness(1.2)
                    .build();
            }

            // Interactive mouse picker crosshair
            if state.pick_mode != ShortcutPickMode::None && hovered_win {
                if let Some((rx, ry)) = vp.screen_to_room(mouse_scr[0], mouse_scr[1], game_origin, scale_x, scale_y) {
                    let ix = gm8_round(rx);
                    let iy = gm8_round(ry);
                    let col = if state.pick_mode == ShortcutPickMode::PickGoal {
                        ImColor32::from_rgba(95, 255, 150, 240)
                    } else {
                        wp_col
                    };
                    draw_list
                        .add_line([mouse_scr[0] - 12.0, mouse_scr[1]], [mouse_scr[0] + 12.0, mouse_scr[1]], col)
                        .thickness(1.5)
                        .build();
                    draw_list
                        .add_line([mouse_scr[0], mouse_scr[1] - 12.0], [mouse_scr[0], mouse_scr[1] + 12.0], col)
                        .thickness(1.5)
                        .build();
                    let tag = if state.pick_mode == ShortcutPickMode::PickGoal {
                        format!("{} ({}, {})", tr(lang, "Goal", "Цель"), ix, iy)
                    } else {
                        format!("WP{} ({}, {})", state.waypoints.len() + 1, ix, iy)
                    };
                    draw_list.add_text([mouse_scr[0] + 10.0, mouse_scr[1] - 16.0], col, &tag);
                    if frame.is_mouse_clicked(imgui::MouseButton::Left) {
                        picked_room_pt = Some((ix, iy));
                    }
                }
            }

            if show_traj && state.current_solution().is_none() {
                for &(r, lx, ly) in state.landmark_dots() {
                    if r == cur_room {
                        let s = vp.room_to_screen(f64::from(lx), f64::from(ly), game_origin, scale_x, scale_y);
                        draw_list
                            .add_circle(s, 2.2, ImColor32::from_rgba(90, 220, 255, 155))
                            .filled(true)
                            .build();
                    }
                }

                let live_trail = state.live_trail();
                if !live_trail.is_empty() {
                    let pts: Vec<[f32; 2]> = live_trail
                        .iter()
                        .filter(|pt| pt.room_id == cur_room)
                        .map(|pt| vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y))
                        .collect();
                    if let Some(&end_pt) = pts.last() {
                        if pts.len() >= 2 {
                            draw_list
                                .add_polyline(pts, ImColor32::from_rgba(255, 210, 70, 200))
                                .thickness(2.0)
                                .build();
                        }
                        let end_col = ImColor32::from_rgba(255, 225, 85, 240);
                        draw_list.add_circle(end_pt, 4.5, end_col).filled(true).build();
                        if let Some(search) = state.active_search.as_ref() {
                            // The A* estimate is in frames and can refer to a different
                            // branch. Label the visible endpoint with its actual gap.
                            let gap = if let Some(brute) = &search.bruteforcer {
                                live_trail.iter().rev().find(|pt| pt.room_id == cur_room)
                                    .and_then(|pt| endpoint_gap(pt.x, pt.y, brute.map.rel, &brute.goal_bboxes))
                            } else {
                                Some(search.best_frontier_heur)
                            };
                            if let Some(hpx) = gap {
                                draw_list.add_text(
                                    [end_pt[0] + 7.0, end_pt[1] - 7.0],
                                    end_col,
                                    &format!("~{:.0}px", hpx),
                                );
                            }
                        }
                    }
                }
            }

            if show_traj {
                if let Some(sol) = state.current_solution() {
                    let played_idx = playback_progress.map(|(idx, _)| idx).unwrap_or(0);
                    let mut past_pts: Vec<[f32; 2]> = Vec::new();
                    let mut rem_pts: Vec<[f32; 2]> = Vec::new();
                    let mut last_room_pt: Option<([f32; 2], &ShortcutTrajPoint)> = None;

                    for (i, pt) in sol.trajectory.iter().enumerate() {
                        if pt.room_id != cur_room {
                            continue;
                        }
                        let scr = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
                        last_room_pt = Some((scr, pt));
                        if i <= played_idx && played_idx > 0 {
                            past_pts.push(scr);
                        } else {
                            if rem_pts.is_empty() && !past_pts.is_empty() {
                                rem_pts.push(*past_pts.last().unwrap());
                            }
                            rem_pts.push(scr);
                        }
                    }

                    if past_pts.len() >= 2 {
                        draw_list
                            .add_polyline(past_pts, ImColor32::from_rgba(110, 180, 140, 120))
                            .thickness(1.6)
                            .build();
                    }
                    if rem_pts.len() >= 2 {
                        draw_list
                            .add_polyline(rem_pts, ImColor32::from_rgba(55, 255, 145, 240))
                            .thickness(2.6)
                            .build();
                    }

                    for (i, pt) in sol.trajectory.iter().enumerate() {
                        if pt.room_id != cur_room || (played_idx > 0 && i < played_idx) {
                            continue;
                        }
                        let s = vp.room_to_screen(f64::from(pt.x), f64::from(pt.y), game_origin, scale_x, scale_y);
                        if pt.is_mechanic {
                            draw_list
                                .add_circle(s, 5.5, ImColor32::from_rgba(220, 110, 255, 245))
                                .thickness(1.8)
                                .build();
                        } else if pt.is_shoot {
                            draw_list
                                .add_rect([s[0] - 3.0, s[1] - 3.0], [s[0] + 3.0, s[1] + 3.0], ImColor32::from_rgba(255, 165, 50, 240))
                                .filled(true)
                                .build();
                        } else if pt.is_jump {
                            draw_list
                                .add_circle(s, 3.0, ImColor32::from_rgba(85, 235, 255, 240))
                                .filled(true)
                                .build();
                        }
                    }

                    if let Some((end_scr, _)) = last_room_pt {
                        let col = ImColor32::from_rgba(70, 255, 155, 250);
                        draw_list.add_circle(end_scr, 7.0, col).thickness(2.0).build();
                        draw_list
                            .add_line([end_scr[0] - 9.0, end_scr[1]], [end_scr[0] + 9.0, end_scr[1]], col)
                            .thickness(1.5)
                            .build();
                        draw_list
                            .add_line([end_scr[0], end_scr[1] - 9.0], [end_scr[0], end_scr[1] + 9.0], col)
                            .thickness(1.5)
                            .build();
                        let badge = format!(
                            "{} · {}f",
                            tr(lang, "EXIT", "ВЫХОД"),
                            sol.total_frames
                        );
                        let lx = (end_scr[0] + 10.0).min(clip_max[0] - 90.0);
                        let ly = (end_scr[1] - 18.0).max(clip_min[1] + 2.0);
                        draw_list
                            .add_rect(
                                [lx - 3.0, ly - 2.0],
                                [lx + badge.len() as f32 * 6.8 + 4.0, ly + 15.0],
                                ImColor32::from_rgba(12, 24, 18, 220),
                            )
                            .filled(true)
                            .build();
                        draw_list.add_text([lx, ly], col, &badge);
                    }
                }
            }
        });
    }

    if let Some((rx, ry)) = picked_room_pt {
        match state.pick_mode {
            ShortcutPickMode::PickGoal => {
                let snapped_obj = state.last_analysis.as_ref().filter(|an| an.room_id == cur_room).and_then(|an| {
                    an.warps_and_exits
                        .iter()
                        .chain(an.mechanics.iter())
                        .find(|obj| {
                            let [l, t, r, b] = obj.bbox;
                            rx >= l && rx <= r && ry >= t && ry <= b
                        })
                        .map(|obj| obj.goal_mode(an.room_id))
                });
                if let Some(mode) = snapped_obj {
                    state.config.goal_mode = mode;
                } else {
                    state.config.goal_mode = ShortcutGoalMode::CustomPoint(rx, ry);
                }
                state.pick_mode = ShortcutPickMode::None;
            },
            ShortcutPickMode::PickWaypoint => {
                if state.waypoints_room_id != Some(cur_room) {
                    state.waypoints.clear();
                    state.waypoints_room_id = Some(cur_room);
                }
                if state.waypoints.len() < 4 {
                    state.waypoints.push((rx, ry));
                }
                if !frame.io().key_shift {
                    state.pick_mode = ShortcutPickMode::None;
                }
            },
            ShortcutPickMode::None => {},
        }
    }
}

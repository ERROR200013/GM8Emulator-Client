use crate::{
    client_settings::{tr, ClientSettings},
    game::{
        recording::{
            overlay::{HitboxCategory, ObjectClassifier},
            window::{EmulatorContext, Openable, Window},
        },
        Game, GetAsset,
    },
};
use imgui::{CollapsingHeader, StyleColor};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrajectoryMode {
    FullRoom,
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HitboxShapeMode {
    Precise,
    BoundingBox,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObjectOverride {
    Player,
    Hazard,
    Solid,
    Trigger,
    Ignore,
}

impl ObjectOverride {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Hazard => "hazard",
            Self::Solid => "solid",
            Self::Trigger => "trigger",
            Self::Ignore => "ignore",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "player" => Some(Self::Player),
            "hazard" => Some(Self::Hazard),
            "solid" => Some(Self::Solid),
            "trigger" => Some(Self::Trigger),
            "ignore" => Some(Self::Ignore),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct ReplaySettings {
    pub settings_path: PathBuf,
    pub revision: u64,

    // Visual trajectories
    pub show_trajectory: bool,
    pub trajectory_show_path: bool,
    pub trajectory_show_gm_paths: bool,
    pub trajectory_mode: TrajectoryMode,
    pub trajectory_window_past: usize,
    pub trajectory_window_future: usize,
    pub trajectory_show_dots: bool,
    pub trajectory_thickness: f32,
    pub trajectory_alpha: f32,

    // Boss / Avoidance Bullet Trajectory Prediction
    pub show_bullet_prediction: bool,
    pub bullet_prediction_frames: usize,
    pub bullet_prediction_all_moving: bool,
    pub bullet_prediction_dots: bool,

    // FPS & Playback speed
    pub show_fps_overlay: bool,
    pub unlimited_fps: bool,
    pub use_custom_fps: bool,
    pub custom_fps: f32,
    pub playback_speed: f32,

    // Hitboxes
    pub show_hitboxes: bool,
    pub show_player_hitbox: bool,
    pub show_hazard_hitbox: bool,
    pub show_solid_hitbox: bool,
    pub show_trigger_hitbox: bool,
    pub show_other_hitbox: bool,
    pub hitbox_shape: HitboxShapeMode,
    pub hitbox_fill_alpha: f32,
    pub player_object_override: Option<i32>,
    pub player_mask_override: Option<i32>,
    pub object_overrides: HashMap<String, ObjectOverride>,
}

impl ReplaySettings {
    pub fn default_with_path(settings_path: PathBuf) -> Self {
        Self {
            settings_path,
            revision: 1,
            show_trajectory: true,
            trajectory_show_path: true,
            trajectory_show_gm_paths: false,
            trajectory_mode: TrajectoryMode::FullRoom,
            trajectory_window_past: 150,
            trajectory_window_future: 150,
            trajectory_show_dots: true,
            trajectory_thickness: 2.0,
            trajectory_alpha: 0.85,
            show_bullet_prediction: false,
            bullet_prediction_frames: 25,
            bullet_prediction_all_moving: false,
            bullet_prediction_dots: true,
            show_fps_overlay: true,
            unlimited_fps: false,
            use_custom_fps: false,
            custom_fps: 50.0,
            playback_speed: 1.0,
            show_hitboxes: true,
            show_player_hitbox: true,
            show_hazard_hitbox: true,
            show_solid_hitbox: false,
            show_trigger_hitbox: false,
            show_other_hitbox: false,
            hitbox_shape: HitboxShapeMode::Precise,
            hitbox_fill_alpha: 0.28,
            player_object_override: None,
            player_mask_override: None,
            object_overrides: HashMap::new(),
        }
    }

    pub fn load_or_default(exe_dir: &Path) -> Self {
        let path = exe_dir.join("replay_settings.ini");
        let mut settings = Self::default_with_path(path.clone());

        if let Ok(ini) = ini::Ini::load_from_file(&path) {
            let parse_bool = |v: &str| v == "1" || v.eq_ignore_ascii_case("true");
            if let Some(sec) = ini.section(Some("trajectories")) {
                if let Some(v) = sec.get("show_trajectory") {
                    settings.show_trajectory = parse_bool(v);
                }
                if let Some(v) = sec.get("show_path") {
                    settings.trajectory_show_path = parse_bool(v);
                }
                if let Some(v) = sec.get("show_gm_paths") {
                    settings.trajectory_show_gm_paths = parse_bool(v);
                }
                if let Some(v) = sec.get("mode") {
                    settings.trajectory_mode = if v == "window" {
                        TrajectoryMode::Window
                    } else {
                        TrajectoryMode::FullRoom
                    };
                }
                if let Some(v) = sec.get("window_past").and_then(|s| s.parse::<usize>().ok()) {
                    settings.trajectory_window_past = v.clamp(10, 5000);
                }
                if let Some(v) = sec.get("window_future").and_then(|s| s.parse::<usize>().ok()) {
                    settings.trajectory_window_future = v.clamp(10, 5000);
                }
                if let Some(v) = sec.get("show_dots") {
                    settings.trajectory_show_dots = parse_bool(v);
                }
                if let Some(v) = sec.get("thickness").and_then(|s| s.parse::<f32>().ok()) {
                    settings.trajectory_thickness = v.clamp(1.0, 6.0);
                }
                if let Some(v) = sec.get("alpha").and_then(|s| s.parse::<f32>().ok()) {
                    settings.trajectory_alpha = v.clamp(0.1, 1.0);
                }
            }
            if let Some(sec) = ini.section(Some("bullet_prediction")) {
                if let Some(v) = sec.get("enabled") {
                    settings.show_bullet_prediction = parse_bool(v);
                }
                if let Some(v) = sec.get("frames").and_then(|s| s.trim().parse::<usize>().ok()) {
                    settings.bullet_prediction_frames = v.clamp(5, 60);
                }
                if let Some(v) = sec.get("all_moving") {
                    settings.bullet_prediction_all_moving = parse_bool(v);
                }
                if let Some(v) = sec.get("show_dots") {
                    settings.bullet_prediction_dots = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("fps")) {
                if let Some(v) = sec.get("show_fps_overlay") {
                    settings.show_fps_overlay = parse_bool(v);
                }
                if let Some(v) = sec.get("unlimited_fps") {
                    settings.unlimited_fps = parse_bool(v);
                }
                if let Some(v) = sec.get("use_custom_fps") {
                    settings.use_custom_fps = parse_bool(v);
                }
                if let Some(v) = sec.get("custom_fps").and_then(|s| s.parse::<f32>().ok()) {
                    settings.custom_fps = v.clamp(1.0, 240.0);
                }
                if let Some(v) = sec.get("playback_speed").and_then(|s| s.parse::<f32>().ok()) {
                    settings.playback_speed = v.clamp(0.05, 8.0);
                }
            }
            if let Some(sec) = ini.section(Some("hitbox")) {
                if let Some(v) = sec.get("show_hitboxes") {
                    settings.show_hitboxes = parse_bool(v);
                }
                if let Some(v) = sec.get("show_player") {
                    settings.show_player_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_hazard") {
                    settings.show_hazard_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_solid") {
                    settings.show_solid_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_trigger") {
                    settings.show_trigger_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_other") {
                    settings.show_other_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("shape") {
                    settings.hitbox_shape = match v {
                        "bbox" => HitboxShapeMode::BoundingBox,
                        "both" => HitboxShapeMode::Both,
                        _ => HitboxShapeMode::Precise,
                    };
                }
                if let Some(v) = sec.get("fill_alpha").and_then(|s| s.parse::<f32>().ok()) {
                    settings.hitbox_fill_alpha = v.clamp(0.0, 0.9);
                }
                if let Some(v) = sec.get("player_object_override") {
                    settings.player_object_override = v.trim().parse::<i32>().ok().filter(|&id| id >= 0);
                }
                if let Some(v) = sec.get("player_mask_override") {
                    settings.player_mask_override = match v.trim().to_ascii_lowercase().as_str() {
                        "" | "auto" => None,
                        "instance" => Some(-2),
                        other => other.parse::<i32>().ok().filter(|&id| id >= 0),
                    };
                }
            }
            if let Some(sec) = ini.section(Some("object_overrides")) {
                for (k, v) in sec.iter() {
                    if let Some(ovr) = ObjectOverride::from_str(v) {
                        settings.object_overrides.insert(k.to_owned(), ovr);
                    }
                }
            }
        }

        settings
    }

    pub fn save(&self) {
        let mut ini = ini::Ini::new();
        let b = |v: bool| if v { "1" } else { "0" };
        ini.with_section(Some("trajectories"))
            .set("show_trajectory", b(self.show_trajectory))
            .set("show_path", b(self.trajectory_show_path))
            .set("show_gm_paths", b(self.trajectory_show_gm_paths))
            .set(
                "mode",
                match self.trajectory_mode {
                    TrajectoryMode::FullRoom => "full",
                    TrajectoryMode::Window => "window",
                },
            )
            .set("window_past", self.trajectory_window_past.to_string())
            .set("window_future", self.trajectory_window_future.to_string())
            .set("show_dots", b(self.trajectory_show_dots))
            .set("thickness", format!("{:.2}", self.trajectory_thickness))
            .set("alpha", format!("{:.2}", self.trajectory_alpha));

        ini.with_section(Some("bullet_prediction"))
            .set("enabled", b(self.show_bullet_prediction))
            .set("frames", self.bullet_prediction_frames.clamp(5, 60).to_string())
            .set("all_moving", b(self.bullet_prediction_all_moving))
            .set("show_dots", b(self.bullet_prediction_dots));

        ini.with_section(Some("fps"))
            .set("show_fps_overlay", b(self.show_fps_overlay))
            .set("unlimited_fps", b(self.unlimited_fps))
            .set("use_custom_fps", b(self.use_custom_fps))
            .set("custom_fps", format!("{:.1}", self.custom_fps))
            .set("playback_speed", format!("{:.2}", self.playback_speed));

        {
            let mut sec = ini.with_section(Some("hitbox"));
            sec.set("show_hitboxes", b(self.show_hitboxes))
                .set("show_player", b(self.show_player_hitbox))
                .set("show_hazard", b(self.show_hazard_hitbox))
                .set("show_solid", b(self.show_solid_hitbox))
                .set("show_trigger", b(self.show_trigger_hitbox))
                .set("show_other", b(self.show_other_hitbox))
                .set(
                    "shape",
                    match self.hitbox_shape {
                        HitboxShapeMode::Precise => "precise",
                        HitboxShapeMode::BoundingBox => "bbox",
                        HitboxShapeMode::Both => "both",
                    },
                )
                .set("fill_alpha", format!("{:.2}", self.hitbox_fill_alpha));
            if let Some(pid) = self.player_object_override {
                sec.set("player_object_override", pid.to_string());
            }
            match self.player_mask_override {
                None => {
                    sec.set("player_mask_override", "auto");
                },
                Some(-2) => {
                    sec.set("player_mask_override", "instance");
                },
                Some(mid) => {
                    sec.set("player_mask_override", mid.to_string());
                },
            }
        }

        if !self.object_overrides.is_empty() {
            let mut sec = ini.with_section(Some("object_overrides"));
            for (name, ovr) in &self.object_overrides {
                sec.set(name, ovr.as_str());
            }
        }

        let _ = ini.write_to_file(&self.settings_path);
    }

    pub fn mark_dirty(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn target_fps(&self, room_speed: u32) -> f32 {
        if self.use_custom_fps {
            self.custom_fps.clamp(1.0, 240.0)
        } else {
            room_speed.max(1) as f32
        }
    }

    pub fn effective_playback_fps(&self, room_speed: u32) -> f32 {
        (self.target_fps(room_speed) * self.playback_speed.clamp(0.05, 8.0)).clamp(0.5, 480.0)
    }
}

pub struct ReplaySettingsWindow {
    pub is_open: bool,
}

impl ReplaySettingsWindow {
    pub fn new() -> Self {
        Self { is_open: true }
    }

    pub fn draw(
        &mut self,
        frame: &imgui::Ui,
        game: &Game,
        settings: &mut ReplaySettings,
        classifier: &mut ObjectClassifier,
        client_settings: &mut ClientSettings,
    ) {
        if !self.is_open {
            return;
        }
        classifier.ensure_classified(game, settings);
        let lang = client_settings.language;

        let mut is_open = self.is_open;
        let mut changed = false;
        let mut colors_changed = false;
        let mut classification_changed = false;

        let win_title = format!("{}###Replay Settings", tr(lang, "Replay Settings", "Настройки Replay"));
        frame
            .window(win_title)
            .opened(&mut is_open)
            .position([8.0, 220.0], imgui::Condition::FirstUseEver)
            .size([350.0, 500.0], imgui::Condition::FirstUseEver)
            .build(|| {
                // 1. Visual trajectories
                if CollapsingHeader::new(format!(
                    "{}###hdr_vis_traj",
                    tr(lang, "Visual trajectories", "Визуальные траектории")
                ))
                .default_open(true)
                .build(frame)
                {
                    changed |= frame.checkbox(
                        format!("{}##chk_vis_traj", tr(lang, "Enable Visual Trajectories", "Включить траектории")),
                        &mut settings.show_trajectory,
                    );

                    if settings.show_trajectory {
                        changed |= frame.checkbox(
                            format!("{}##chk_traj_path", tr(lang, "Show Trajectory Path", "Показывать линию пути")),
                            &mut settings.trajectory_show_path,
                        );
                        changed |= frame.checkbox(
                            format!(
                                "{}##chk_traj_dots",
                                tr(lang, "Show frame dots & jump markers", "Показывать точки кадров и прыжки")
                            ),
                            &mut settings.trajectory_show_dots,
                        );
                        changed |= frame.checkbox(
                            format!(
                                "{}##chk_gm_paths",
                                tr(lang, "Show In-Game Object Paths (GM Path)", "Пути объектов игры (GM Path)")
                            ),
                            &mut settings.trajectory_show_gm_paths,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_tgmp", &mut client_settings.visual_colors.traj_gm_path)
                            .inputs(false)
                            .build();

                        let mut mode_full = settings.trajectory_mode == TrajectoryMode::FullRoom;
                        if frame.radio_button_bool(
                            format!("{}##rb_full_path", tr(lang, "Full Room Path", "Вся комната")),
                            mode_full,
                        ) {
                            settings.trajectory_mode = TrajectoryMode::FullRoom;
                            changed = true;
                        }
                        frame.same_line();
                        if frame.radio_button_bool(
                            format!("{}##rb_win_path", tr(lang, "Frame Window", "Окно кадров")),
                            !mode_full,
                        ) {
                            settings.trajectory_mode = TrajectoryMode::Window;
                            changed = true;
                            mode_full = false;
                        }
                        if !mode_full {
                            let mut past = settings.trajectory_window_past as i32;
                            let mut future = settings.trajectory_window_future as i32;
                            if frame.slider(
                                format!("{}##sl_past", tr(lang, "Past Frames", "Прошлых кадров")),
                                10,
                                1000,
                                &mut past,
                            ) {
                                settings.trajectory_window_past = past.max(1) as usize;
                                changed = true;
                            }
                            if frame.slider(
                                format!("{}##sl_fut", tr(lang, "Future Frames", "Будущих кадров")),
                                10,
                                1000,
                                &mut future,
                            ) {
                                settings.trajectory_window_future = future.max(1) as usize;
                                changed = true;
                            }
                        }

                        changed |= frame
                            .slider_config(
                                format!("{}##sl_thick", tr(lang, "Line Thickness", "Толщина линии")),
                                1.0f32,
                                5.0f32,
                            )
                            .display_format("%.1f px")
                            .build(&mut settings.trajectory_thickness);
                        changed |= frame
                            .slider_config(
                                format!("{}##sl_alpha", tr(lang, "Trajectory Opacity", "Прозрачность пути")),
                                0.1f32,
                                1.0f32,
                            )
                            .display_format("%.2f")
                            .build(&mut settings.trajectory_alpha);

                        colors_changed |= frame
                            .color_edit3_config("##rep_col_tpast", &mut client_settings.visual_colors.traj_past)
                            .inputs(false)
                            .build();
                        frame.same_line();
                        let past_c = client_settings.visual_colors.traj_past;
                        frame.text_colored(
                            [past_c[0], past_c[1], past_c[2], 1.0],
                            tr(lang, "Past", "Прошлый"),
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_tfut", &mut client_settings.visual_colors.traj_future)
                            .inputs(false)
                            .build();
                        frame.same_line();
                        let fut_c = client_settings.visual_colors.traj_future;
                        frame.text_colored(
                            [fut_c[0], fut_c[1], fut_c[2], 1.0],
                            tr(lang, "Future", "Будущий"),
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_tact", &mut client_settings.visual_colors.traj_action)
                            .inputs(false)
                            .build();
                        frame.same_line();
                        let act_c = client_settings.visual_colors.traj_action;
                        frame.text_colored(
                            [act_c[0], act_c[1], act_c[2], 1.0],
                            tr(lang, "Action", "Действ."),
                        );
                    }

                    frame.separator();
                    changed |= frame.checkbox(
                        format!(
                            "{}##rep_bp_enable",
                            tr(
                                lang,
                                "Predict Boss & Bullet Trajectories",
                                "Предсказание пуль (Боссы / Avoidance)"
                            )
                        ),
                        &mut settings.show_bullet_prediction,
                    );
                    frame.same_line();
                    colors_changed |= frame
                        .color_edit3_config("##rep_col_tbul", &mut client_settings.visual_colors.traj_bullet)
                        .inputs(false)
                        .build();
                    if settings.show_bullet_prediction {
                        let mut bp_hor = settings.bullet_prediction_frames as i32;
                        if frame
                            .slider_config(
                                format!("{}##rep_bp_hor", tr(lang, "Bullet Lookahead", "Горизонт пуль")),
                                5,
                                60,
                            )
                            .display_format("%d f")
                            .build(&mut bp_hor)
                        {
                            settings.bullet_prediction_frames = bp_hor.clamp(5, 60) as usize;
                            changed = true;
                        }
                        changed |= frame.checkbox(
                            format!(
                                "{}##rep_bp_all",
                                tr(
                                    lang,
                                    "Include All Moving Non-Player Objects",
                                    "Все движущиеся объекты"
                                )
                            ),
                            &mut settings.bullet_prediction_all_moving,
                        );
                        changed |= frame.checkbox(
                            format!(
                                "{}##rep_bp_dots",
                                tr(lang, "Timing Dots (every 5f)", "Точки времени (каждые 5к)")
                            ),
                            &mut settings.bullet_prediction_dots,
                        );
                    }
                    frame.spacing();
                }

                // 2. FPS & Playback speed
                if CollapsingHeader::new(format!(
                    "{}###hdr_fps",
                    tr(lang, "FPS & Speed (fps)", "FPS и скорость воспроизведения")
                ))
                .default_open(true)
                .build(frame)
                {
                    changed |= frame.checkbox(
                        format!(
                            "{}##chk_fps_ovl",
                            tr(lang, "Show FPS & Frame Overlay", "Показывать FPS и кадр на экране")
                        ),
                        &mut settings.show_fps_overlay,
                    );
                    changed |= frame.checkbox(
                        format!(
                            "{}##chk_rep_unlim_fps",
                            tr(lang, "Unlimited FPS (Uncapped)", "Unlimited FPS (Без лимита)")
                        ),
                        &mut settings.unlimited_fps,
                    );
                    if frame.is_item_hovered() {
                        frame.tooltip_text(tr(
                            lang,
                            "Removes all FPS limits for Replay playback & video recording and bypasses VSync completely (swap interval 0, no frame sleep).",
                            "Полностью снимает ограничения FPS для воспроизведения и записи видео реплея и не привязан к VSync (отключает swap interval и задержку кадра).",
                        ));
                    }

                    {
                        let _disabled = frame.begin_disabled(settings.unlimited_fps);
                        changed |= frame.checkbox(
                            format!(
                                "{}##chk_cust_fps",
                                tr(lang, "Custom FPS (override room speed)", "Свой FPS (переопределить комнату)")
                            ),
                            &mut settings.use_custom_fps,
                        );
                        if settings.use_custom_fps {
                            changed |= frame
                                .slider_config(format!("{}##sl_fps", tr(lang, "FPS", "FPS")), 1.0f32, 240.0f32)
                                .display_format("%.0f fps")
                                .build(&mut settings.custom_fps);
                            for (idx, preset) in [30.0f32, 50.0, 60.0, 100.0, 120.0].iter().enumerate() {
                                if idx > 0 {
                                    frame.same_line();
                                }
                                if frame.small_button(&format!("{}##fps_pre", *preset as i32)) {
                                    settings.custom_fps = *preset;
                                    changed = true;
                                }
                            }
                        } else {
                            frame.text_disabled(&format!(
                                "{}: {} fps",
                                tr(lang, "Room Speed", "Скорость комнаты"),
                                game.room.speed
                            ));
                        }

                        changed |= frame
                            .slider_config(
                                format!("{}##sl_spd", tr(lang, "Playback Speed", "Скорость воспроизведения")),
                                0.05f32,
                                4.0f32,
                            )
                            .display_format("%.2fx")
                            .build(&mut settings.playback_speed);

                        for (idx, speed) in [0.1f32, 0.25, 0.5, 1.0, 1.5, 2.0, 4.0].iter().enumerate() {
                            if idx > 0 {
                                frame.same_line();
                            }
                            let active = (settings.playback_speed - *speed).abs() < 0.01;
                            let tok = if active {
                                Some(frame.push_style_color(StyleColor::Button, [0.22, 0.52, 0.78, 1.0]))
                            } else {
                                None
                            };
                            if frame.small_button(&format!("{}x##spd", speed)) {
                                settings.playback_speed = *speed;
                                changed = true;
                            }
                            if let Some(t) = tok {
                                t.end();
                            }
                        }
                    }

                    if settings.unlimited_fps {
                        frame.text(tr(
                            lang,
                            "Effective playback: Unlimited (Uncapped)",
                            "Итоговый FPS: Без лимита (Unlimited)",
                        ));
                    } else {
                        let eff = settings.effective_playback_fps(game.room.speed);
                        frame.text(&format!(
                            "{}: {:.1} fps",
                            tr(lang, "Effective playback", "Итоговый FPS"),
                            eff
                        ));
                    }
                    frame.spacing();
                }

                // 3. Hitbox
                if CollapsingHeader::new(format!("{}###hdr_hitbox", tr(lang, "Hitbox", "Хитбоксы")))
                    .default_open(true)
                    .build(frame)
                {
                    changed |= frame.checkbox(
                        format!("{}##chk_show_hb", tr(lang, "Enable Hitboxes", "Включить хитбоксы")),
                        &mut settings.show_hitboxes,
                    );

                    if settings.show_hitboxes {
                        changed |= frame.checkbox(
                            format!("{}##rep_hb_p", tr(lang, "Player Hitbox", "Хитбокс игрока")),
                            &mut settings.show_player_hitbox,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_hbp", &mut client_settings.visual_colors.hitbox_player)
                            .inputs(false)
                            .build();

                        changed |= frame.checkbox(
                            format!("{}##rep_hb_h", tr(lang, "Boss & Bullets Hitboxes", "Босс и пули / опасности")),
                            &mut settings.show_hazard_hitbox,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_hbh", &mut client_settings.visual_colors.hitbox_hazard)
                            .inputs(false)
                            .build();

                        changed |= frame.checkbox(
                            format!("{}##rep_hb_s", tr(lang, "Solids / Blocks", "Блоки / стены")),
                            &mut settings.show_solid_hitbox,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_hbs", &mut client_settings.visual_colors.hitbox_solid)
                            .inputs(false)
                            .build();

                        changed |= frame.checkbox(
                            format!("{}##rep_hb_t", tr(lang, "Trigger Hitboxes", "Хитбоксы триггеров")),
                            &mut settings.show_trigger_hitbox,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_hbt", &mut client_settings.visual_colors.hitbox_trigger)
                            .inputs(false)
                            .build();

                        changed |= frame.checkbox(
                            format!("{}##rep_hb_o", tr(lang, "Other Colliders", "Прочие коллайдеры")),
                            &mut settings.show_other_hitbox,
                        );
                        frame.same_line();
                        colors_changed |= frame
                            .color_edit3_config("##rep_col_hbo", &mut client_settings.visual_colors.hitbox_other)
                            .inputs(false)
                            .build();

                        frame.text(tr(lang, "Shape Mode:", "Режим формы:"));
                        if frame.radio_button_bool(
                            format!("{}##rep_sm_p", tr(lang, "Precise Mask", "Точная маска")),
                            settings.hitbox_shape == HitboxShapeMode::Precise,
                        ) {
                            settings.hitbox_shape = HitboxShapeMode::Precise;
                            changed = true;
                        }
                        frame.same_line();
                        if frame.radio_button_bool(
                            format!("{}##rep_sm_b", tr(lang, "Bounding Box", "BBox рамка")),
                            settings.hitbox_shape == HitboxShapeMode::BoundingBox,
                        ) {
                            settings.hitbox_shape = HitboxShapeMode::BoundingBox;
                            changed = true;
                        }
                        frame.same_line();
                        if frame.radio_button_bool(
                            format!("{}##rep_sm_both", tr(lang, "Both", "Оба")),
                            settings.hitbox_shape == HitboxShapeMode::Both,
                        ) {
                            settings.hitbox_shape = HitboxShapeMode::Both;
                            changed = true;
                        }

                        changed |= frame
                            .slider_config(
                                format!("{}##rep_hb_alpha", tr(lang, "Fill Opacity", "Прозрачность заливки")),
                                0.0f32,
                                0.8f32,
                            )
                            .display_format("%.2f")
                            .build(&mut settings.hitbox_fill_alpha);

                        // Player Object selector
                        let preview = match settings.player_object_override {
                            None => match classifier.primary_player_id() {
                                Some(id) => {
                                    let name = game
                                        .assets
                                        .objects
                                        .get_asset(id)
                                        .map(|o| o.name.decode(game.encoding).replace('\0', ""))
                                        .unwrap_or_else(|| id.to_string());
                                    format!("{} ({})", tr(lang, "Auto", "Авто"), name)
                                },
                                None => tr(lang, "Auto (none detected)", "Авто (не найден)").to_owned(),
                            },
                            Some(id) => game
                                .assets
                                .objects
                                .get_asset(id)
                                .map(|o| format!("{} ({})", o.name.decode(game.encoding).replace('\0', ""), id))
                                .unwrap_or_else(|| format!("Object {}", id)),
                        };

                        if let Some(_cb) = frame.begin_combo(
                            format!("{}##rep_pobj", tr(lang, "Player Object", "Объект игрока")),
                            &preview,
                        ) {
                            if frame
                                .selectable_config(format!("{}##rep_pobj_auto", tr(lang, "Auto", "Авто")))
                                .selected(settings.player_object_override.is_none())
                                .build()
                            {
                                settings.player_object_override = None;
                                changed = true;
                                classification_changed = true;
                            }
                            for (idx, obj_opt) in game.assets.objects.iter().enumerate() {
                                if let Some(obj) = obj_opt {
                                    let obj_id = idx as i32;
                                    let name = obj.name.decode(game.encoding).replace('\0', "");
                                    let label = format!("{} ({})###pobj_{}", name, obj_id, obj_id);
                                    if frame
                                        .selectable_config(&label)
                                        .selected(settings.player_object_override == Some(obj_id))
                                        .build()
                                    {
                                        settings.player_object_override = Some(obj_id);
                                        changed = true;
                                        classification_changed = true;
                                    }
                                }
                            }
                        }

                        if crate::game::recording::overlay::draw_player_mask_combo(
                            frame,
                            lang,
                            "rep",
                            game,
                            classifier,
                            &mut settings.player_mask_override,
                        ) {
                            changed = true;
                        }

                        // Per-room active object classification table
                        if let Some(node) = frame.tree_node(format!(
                            "{}###rep_rof",
                            tr(
                                lang,
                                "Room Object Filter (click to override)",
                                "Фильтр объектов комнаты (клик = сменить)"
                            )
                        )) {
                            let mut room_objs: BTreeMap<i32, usize> = BTreeMap::new();
                            let mut iter = game.room.instance_list.iter_by_drawing();
                            while let Some(handle) = iter.next(&game.room.instance_list) {
                                let obj_id = game.room.instance_list.get(handle).object_index.get();
                                *room_objs.entry(obj_id).or_insert(0) += 1;
                            }

                            if room_objs.is_empty() {
                                frame.text_disabled(tr(
                                    lang,
                                    "No active instances in current room.",
                                    "В текущей комнате нет объектов.",
                                ));
                            } else {
                                if !settings.object_overrides.is_empty()
                                    && frame.small_button(format!(
                                        "{}##rep_reset_ovr",
                                        tr(lang, "Reset All Overrides", "Сбросить фильтры")
                                    ))
                                {
                                    settings.object_overrides.clear();
                                    changed = true;
                                    classification_changed = true;
                                }
                                for (obj_id, count) in room_objs {
                                    let obj_name = game
                                        .assets
                                        .objects
                                        .get_asset(obj_id)
                                        .map(|o| o.name.decode(game.encoding).replace('\0', ""))
                                        .unwrap_or_else(|| format!("obj_{}", obj_id));
                                    let cat = classifier.category_of(obj_id);
                                    let has_ovr = settings.object_overrides.contains_key(&obj_name);
                                    let tag = match cat {
                                        HitboxCategory::Player => tr(lang, "Player", "Игрок"),
                                        HitboxCategory::Hazard => tr(lang, "Boss/Bullet", "Босс/Пуля"),
                                        HitboxCategory::Solid => tr(lang, "Solid", "Блок"),
                                        HitboxCategory::Trigger => tr(lang, "Trigger", "Триггер"),
                                        HitboxCategory::Other => tr(lang, "Other", "Другое"),
                                        HitboxCategory::Ignore => tr(lang, "Ignored", "Игнор"),
                                    };
                                    let btn_label = if has_ovr {
                                        format!("{}*##ovr_{}", tag, obj_id)
                                    } else {
                                        format!("{}##ovr_{}", tag, obj_id)
                                    };
                                    if frame.small_button(&btn_label) {
                                        let next = match settings.object_overrides.get(&obj_name).copied() {
                                            None => Some(ObjectOverride::Hazard),
                                            Some(ObjectOverride::Hazard) => Some(ObjectOverride::Player),
                                            Some(ObjectOverride::Player) => Some(ObjectOverride::Solid),
                                            Some(ObjectOverride::Solid) => Some(ObjectOverride::Trigger),
                                            Some(ObjectOverride::Trigger) => Some(ObjectOverride::Ignore),
                                            Some(ObjectOverride::Ignore) => None,
                                        };
                                        match next {
                                            Some(ovr) => {
                                                settings.object_overrides.insert(obj_name.clone(), ovr);
                                            },
                                            None => {
                                                settings.object_overrides.remove(&obj_name);
                                            },
                                        }
                                        changed = true;
                                        classification_changed = true;
                                    }
                                    frame.same_line();
                                    frame.text(&format!("{} (x{})", obj_name, count));
                                }
                            }
                            node.end();
                        }
                    }
                }
            });

        self.is_open = is_open;
        if classification_changed {
            settings.mark_dirty();
        }
        if changed {
            settings.save();
        }
        if colors_changed {
            client_settings.save();
        }
    }
}

impl Window for ReplaySettingsWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        None
    }

    fn name(&self) -> String {
        Self::window_name().to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        self.draw(info.frame, info.game, info.replay_settings, info.object_classifier, info.client_settings);
    }

    fn is_open(&self) -> bool {
        self.is_open
    }
}

#[cfg(test)]
mod tests {
    use super::ReplaySettings;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn replay_settings_ini_roundtrip_preserves_trajectories_and_paths() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_repset_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut cfg = ReplaySettings::default_with_path(dir.join("replay_settings.ini"));
        assert!(!cfg.unlimited_fps);
        cfg.show_trajectory = false;
        cfg.trajectory_show_path = false;
        cfg.trajectory_show_gm_paths = true;
        cfg.show_bullet_prediction = true;
        cfg.bullet_prediction_frames = 35;
        cfg.bullet_prediction_all_moving = true;
        cfg.bullet_prediction_dots = false;
        cfg.unlimited_fps = true;
        cfg.player_object_override = Some(3);
        cfg.player_mask_override = Some(42);
        cfg.save();

        let loaded = ReplaySettings::load_or_default(&dir);
        assert!(!loaded.show_trajectory);
        assert!(!loaded.trajectory_show_path);
        assert!(loaded.trajectory_show_gm_paths);
        assert!(loaded.show_bullet_prediction);
        assert_eq!(loaded.bullet_prediction_frames, 35);
        assert!(loaded.bullet_prediction_all_moving);
        assert!(!loaded.bullet_prediction_dots);
        assert!(loaded.unlimited_fps);
        assert_eq!(loaded.player_object_override, Some(3));
        assert_eq!(loaded.player_mask_override, Some(42));

        let mut cfg_off = loaded;
        cfg_off.unlimited_fps = false;
        cfg_off.save();
        let reloaded = ReplaySettings::load_or_default(&dir);
        assert!(!reloaded.unlimited_fps);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

impl Openable<Self> for ReplaySettingsWindow {
    fn window_name() -> &'static str {
        "Replay Settings"
    }

    fn open(_id: usize) -> Self {
        Self::new()
    }
}

use crate::{
    client_settings::{tr, ClientSettings, Language},
    game::{
        recording::{
            keybinds::{KeybindEditorState, Keybindings},
            overlay::{HitboxCategory, ObjectClassifier},
            replay_settings::{HitboxShapeMode, ObjectOverride},
        },
        replay::Replay,
        savestate::{CompressedSaveState, CompressedSimSnapshot, SaveState, SimSnapshot},
        Game, GetAsset, ScreenVisualFilter,
    },
    imgui_utils::TableColumnSetupCustomFunction,
    input,
};
use imgui::{CollapsingHeader, TabBar, TabItem, TableColumnFlags, TableColumnSetup, TableFlags};
use ramen::input::Key as RamenKey;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GameKeySlot {
    Left = 0,
    Right = 1,
    Up = 2,
    Down = 3,
    Jump = 4,
    Shoot = 5,
    Restart = 6,
    F2 = 7,
}

impl GameKeySlot {
    pub const ALL: [GameKeySlot; 8] = [
        Self::Left,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::Jump,
        Self::Shoot,
        Self::Restart,
        Self::F2,
    ];

    pub fn label_localized(self, lang: Language) -> &'static str {
        match self {
            Self::Left => tr(lang, "Move Left (<)", "Влево (<)"),
            Self::Right => tr(lang, "Move Right (>)", "Вправо (>)"),
            Self::Up => tr(lang, "Move Up (^)", "Вверх (^)"),
            Self::Down => tr(lang, "Move Down (v)", "Вниз (v)"),
            Self::Jump => tr(lang, "Jump (Shift)", "Прыжок (Shift)"),
            Self::Shoot => tr(lang, "Shoot (Z)", "Выстрел (Z)"),
            Self::Restart => tr(lang, "Restart (R)", "Рестарт (R)"),
            Self::F2 => tr(lang, "Quick Restart (F2)", "Быстрый рестарт (F2)"),
        }
    }

    pub fn ini_key(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
            Self::Jump => "jump",
            Self::Shoot => "shoot",
            Self::Restart => "restart",
            Self::F2 => "f2",
        }
    }

    pub fn target_ramen_key(self) -> RamenKey {
        match self {
            Self::Left => RamenKey::LeftArrow,
            Self::Right => RamenKey::RightArrow,
            Self::Up => RamenKey::UpArrow,
            Self::Down => RamenKey::DownArrow,
            Self::Jump => RamenKey::LeftShift,
            Self::Shoot => RamenKey::Z,
            Self::Restart => RamenKey::R,
            Self::F2 => RamenKey::F2,
        }
    }

    pub fn default_imgui_key(self) -> imgui::Key {
        match self {
            Self::Left => imgui::Key::LeftArrow,
            Self::Right => imgui::Key::RightArrow,
            Self::Up => imgui::Key::UpArrow,
            Self::Down => imgui::Key::DownArrow,
            Self::Jump => imgui::Key::LeftShift,
            Self::Shoot => imgui::Key::Z,
            Self::Restart => imgui::Key::R,
            Self::F2 => imgui::Key::F2,
        }
    }
}

fn default_game_key_map() -> [imgui::Key; 8] {
    [
        GameKeySlot::Left.default_imgui_key(),
        GameKeySlot::Right.default_imgui_key(),
        GameKeySlot::Up.default_imgui_key(),
        GameKeySlot::Down.default_imgui_key(),
        GameKeySlot::Jump.default_imgui_key(),
        GameKeySlot::Shoot.default_imgui_key(),
        GameKeySlot::Restart.default_imgui_key(),
        GameKeySlot::F2.default_imgui_key(),
    ]
}

fn imgui_key_to_name(key: imgui::Key) -> String {
    format!("{:?}", key)
}

fn imgui_key_from_name(name: &str) -> Option<imgui::Key> {
    let trimmed = name.trim();
    imgui::Key::VARIANTS
        .iter()
        .copied()
        .find(|k| format!("{:?}", k).eq_ignore_ascii_case(trimmed))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BulletPredictionMode {
    ExactSim,
    Kinematic,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BulletPredictionFilter {
    HazardsOnly,
    AllMoving,
}

#[derive(Clone)]
pub struct RecordSettings {
    pub settings_path: PathBuf,
    pub revision: u64,
    pub window_open: bool,

    // Visuals -> Hitboxes (taken directly from in-game sprites & collision masks)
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

    // Visuals -> Visual Triggers
    pub enable_visual_triggers: bool,
    pub show_trigger_labels: bool,
    pub show_invisible_colliders: bool,

    // Visuals -> Screen Visuals
    pub enable_screen_visuals: bool,
    pub show_backgrounds: bool,
    pub show_foregrounds: bool,
    pub show_effects_particles: bool,
    pub show_transitions_fades: bool,
    pub show_tiles: bool,

    // Visuals -> Frames & Trajectory
    pub show_frames: bool,
    pub show_fps_in_frames: bool,
    pub show_trajectory_in_record: bool,

    // TAS Assist & Pixel-Perfect Tools
    pub tas_assist_open: bool,
    pub shortcut_finder_open: bool,
    pub window_trick_open: bool,
    pub show_future_preview: bool,
    pub future_preview_frames: usize,
    pub auto_stop_before_death: bool,
    pub show_physics_hud: bool,
    pub magnifier_enabled: bool,
    pub magnifier_zoom: u8,
    pub magnifier_follow_mouse: bool,
    pub ruler_enabled: bool,

    // Boss / Avoidance Bullet Trajectory Prediction
    pub show_bullet_prediction: bool,
    pub bullet_prediction_frames: usize,
    pub bullet_prediction_mode: BulletPredictionMode,
    pub bullet_prediction_filter: BulletPredictionFilter,
    pub bullet_prediction_dots: bool,
    pub bullet_prediction_danger_markers: bool,

    // Movement & Game input remapping
    pub game_key_map: [imgui::Key; 8],

    // Greenzone (LZ4 compressed frame history)
    pub greenzone_max_mb: u32,
    pub greenzone_interval: u32,
}

impl RecordSettings {
    pub fn default_with_path(settings_path: PathBuf) -> Self {
        Self {
            settings_path,
            revision: 1,
            window_open: true,
            show_hitboxes: false,
            show_player_hitbox: true,
            show_hazard_hitbox: true,
            show_solid_hitbox: true,
            show_trigger_hitbox: true,
            show_other_hitbox: true,
            hitbox_shape: HitboxShapeMode::Precise,
            hitbox_fill_alpha: 0.28,
            player_object_override: None,
            player_mask_override: None,
            object_overrides: HashMap::new(),
            enable_visual_triggers: false,
            show_trigger_labels: true,
            show_invisible_colliders: true,
            enable_screen_visuals: true,
            show_backgrounds: true,
            show_foregrounds: true,
            show_effects_particles: true,
            show_transitions_fades: true,
            show_tiles: true,
            show_frames: true,
            show_fps_in_frames: false,
            show_trajectory_in_record: true,
            tas_assist_open: true,
            shortcut_finder_open: false,
            window_trick_open: false,
            show_future_preview: true,
            future_preview_frames: 25,
            auto_stop_before_death: true,
            show_physics_hud: true,
            magnifier_enabled: false,
            magnifier_zoom: 4,
            magnifier_follow_mouse: false,
            ruler_enabled: false,
            show_bullet_prediction: false,
            bullet_prediction_frames: 25,
            bullet_prediction_mode: BulletPredictionMode::ExactSim,
            bullet_prediction_filter: BulletPredictionFilter::HazardsOnly,
            bullet_prediction_dots: true,
            bullet_prediction_danger_markers: true,
            game_key_map: default_game_key_map(),
            greenzone_max_mb: 256,
            greenzone_interval: 60,
        }
    }

    pub fn load_or_default(exe_dir: &Path) -> Self {
        let path = exe_dir.join("record_settings.ini");
        let mut s = Self::default_with_path(path.clone());

        if let Ok(ini) = ini::Ini::load_from_file(&path) {
            let parse_bool = |v: &str| v == "1" || v.eq_ignore_ascii_case("true");
            if let Some(sec) = ini.section(Some("window")) {
                if let Some(v) = sec.get("open") {
                    s.window_open = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("hitbox")) {
                if let Some(v) = sec.get("show_hitboxes") {
                    s.show_hitboxes = parse_bool(v);
                }
                if let Some(v) = sec.get("show_player") {
                    s.show_player_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_hazard") {
                    s.show_hazard_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_solid") {
                    s.show_solid_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_trigger") {
                    s.show_trigger_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("show_other") {
                    s.show_other_hitbox = parse_bool(v);
                }
                if let Some(v) = sec.get("shape") {
                    s.hitbox_shape = match v {
                        "bbox" => HitboxShapeMode::BoundingBox,
                        "both" => HitboxShapeMode::Both,
                        _ => HitboxShapeMode::Precise,
                    };
                }
                if let Some(v) = sec.get("fill_alpha").and_then(|x| x.parse::<f32>().ok()) {
                    s.hitbox_fill_alpha = v.clamp(0.0, 0.9);
                }
                if let Some(v) = sec.get("player_object_override") {
                    s.player_object_override = v.trim().parse::<i32>().ok().filter(|&id| id >= 0);
                }
                if let Some(v) = sec.get("player_mask_override") {
                    s.player_mask_override = match v.trim().to_ascii_lowercase().as_str() {
                        "" | "auto" => None,
                        "instance" => Some(-2),
                        other => other.parse::<i32>().ok().filter(|&id| id >= 0),
                    };
                }
            }
            if let Some(sec) = ini.section(Some("triggers")) {
                if let Some(v) = sec.get("enable_visual_triggers") {
                    s.enable_visual_triggers = parse_bool(v);
                }
                if let Some(v) = sec.get("show_trigger_labels") {
                    s.show_trigger_labels = parse_bool(v);
                }
                if let Some(v) = sec.get("show_invisible_colliders") {
                    s.show_invisible_colliders = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("screen_visuals")) {
                if let Some(v) = sec.get("enabled") {
                    s.enable_screen_visuals = parse_bool(v);
                }
                if let Some(v) = sec.get("backgrounds") {
                    s.show_backgrounds = parse_bool(v);
                }
                if let Some(v) = sec.get("foregrounds") {
                    s.show_foregrounds = parse_bool(v);
                }
                if let Some(v) = sec.get("effects_particles") {
                    s.show_effects_particles = parse_bool(v);
                }
                if let Some(v) = sec.get("transitions_fades") {
                    s.show_transitions_fades = parse_bool(v);
                }
                if let Some(v) = sec.get("tiles") {
                    s.show_tiles = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("frames")) {
                if let Some(v) = sec.get("show_frames") {
                    s.show_frames = parse_bool(v);
                }
                if let Some(v) = sec.get("show_fps") {
                    s.show_fps_in_frames = parse_bool(v);
                }
                if let Some(v) = sec.get("show_trajectory") {
                    s.show_trajectory_in_record = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("tas_assist")) {
                if let Some(v) = sec.get("open") {
                    s.tas_assist_open = parse_bool(v);
                }
                if let Some(v) = sec.get("shortcut_finder_open") {
                    s.shortcut_finder_open = parse_bool(v);
                }
                if let Some(v) = sec.get("show_future_preview") {
                    s.show_future_preview = parse_bool(v);
                }
                if let Some(v) = sec.get("future_preview_frames").and_then(|x| x.trim().parse::<usize>().ok()) {
                    s.future_preview_frames = v.clamp(5, 60);
                }
                if let Some(v) = sec.get("auto_stop_before_death") {
                    s.auto_stop_before_death = parse_bool(v);
                }
                if let Some(v) = sec.get("show_physics_hud") {
                    s.show_physics_hud = parse_bool(v);
                }
                if let Some(v) = sec.get("magnifier_enabled") {
                    s.magnifier_enabled = parse_bool(v);
                }
                if let Some(v) = sec.get("magnifier_zoom").and_then(|x| x.trim().parse::<u8>().ok()) {
                    s.magnifier_zoom = match v {
                        0..=2 => 2,
                        3..=5 => 4,
                        _ => 8,
                    };
                }
                if let Some(v) = sec.get("magnifier_follow_mouse") {
                    s.magnifier_follow_mouse = parse_bool(v);
                }
                if let Some(v) = sec.get("ruler_enabled") {
                    s.ruler_enabled = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("window_trick")) {
                if let Some(v) = sec.get("open") {
                    s.window_trick_open = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("bullet_prediction")) {
                if let Some(v) = sec.get("enabled") {
                    s.show_bullet_prediction = parse_bool(v);
                }
                if let Some(v) = sec.get("frames").and_then(|x| x.trim().parse::<usize>().ok()) {
                    s.bullet_prediction_frames = v.clamp(5, 60);
                }
                if let Some(v) = sec.get("mode") {
                    s.bullet_prediction_mode = if v.trim().eq_ignore_ascii_case("kinematic") {
                        BulletPredictionMode::Kinematic
                    } else {
                        BulletPredictionMode::ExactSim
                    };
                }
                if let Some(v) = sec.get("filter") {
                    s.bullet_prediction_filter = if v.trim().eq_ignore_ascii_case("all_moving") {
                        BulletPredictionFilter::AllMoving
                    } else {
                        BulletPredictionFilter::HazardsOnly
                    };
                }
                if let Some(v) = sec.get("show_dots") {
                    s.bullet_prediction_dots = parse_bool(v);
                }
                if let Some(v) = sec.get("danger_markers") {
                    s.bullet_prediction_danger_markers = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("game_keys")) {
                for slot in GameKeySlot::ALL {
                    if let Some(val) = sec.get(slot.ini_key()) {
                        if let Some(parsed) = imgui_key_from_name(val) {
                            s.game_key_map[slot as usize] = parsed;
                        }
                    }
                }
            }
            if let Some(sec) = ini.section(Some("object_overrides")) {
                for (k, v) in sec.iter() {
                    if let Some(ovr) = ObjectOverride::from_str(v) {
                        s.object_overrides.insert(k.to_owned(), ovr);
                    }
                }
            }
            if let Some(sec) = ini.section(Some("greenzone")) {
                if let Some(v) = sec.get("max_mb").and_then(|x| x.parse::<u32>().ok()) {
                    s.greenzone_max_mb = v.clamp(16, 4096);
                }
                if let Some(v) = sec.get("interval").and_then(|x| x.parse::<u32>().ok()) {
                    s.greenzone_interval = v.clamp(10, 600);
                }
            }
        }

        s
    }

    pub fn save(&self) {
        if let Some(parent) = self.settings_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut ini = ini::Ini::new();
        let b = |v: bool| if v { "1" } else { "0" };

        ini.with_section(Some("window")).set("open", b(self.window_open));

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

        ini.with_section(Some("triggers"))
            .set("enable_visual_triggers", b(self.enable_visual_triggers))
            .set("show_trigger_labels", b(self.show_trigger_labels))
            .set("show_invisible_colliders", b(self.show_invisible_colliders));

        ini.with_section(Some("screen_visuals"))
            .set("enabled", b(self.enable_screen_visuals))
            .set("backgrounds", b(self.show_backgrounds))
            .set("foregrounds", b(self.show_foregrounds))
            .set("effects_particles", b(self.show_effects_particles))
            .set("transitions_fades", b(self.show_transitions_fades))
            .set("tiles", b(self.show_tiles));

        ini.with_section(Some("frames"))
            .set("show_frames", b(self.show_frames))
            .set("show_fps", b(self.show_fps_in_frames))
            .set("show_trajectory", b(self.show_trajectory_in_record));

        ini.with_section(Some("tas_assist"))
            .set("open", b(self.tas_assist_open))
            .set("shortcut_finder_open", b(self.shortcut_finder_open))
            .set("show_future_preview", b(self.show_future_preview))
            .set("future_preview_frames", self.future_preview_frames.clamp(5, 60).to_string())
            .set("auto_stop_before_death", b(self.auto_stop_before_death))
            .set("show_physics_hud", b(self.show_physics_hud))
            .set("magnifier_enabled", b(self.magnifier_enabled))
            .set("magnifier_zoom", self.magnifier_zoom.to_string())
            .set("magnifier_follow_mouse", b(self.magnifier_follow_mouse))
            .set("ruler_enabled", b(self.ruler_enabled));

        ini.with_section(Some("window_trick"))
            .set("open", b(self.window_trick_open));

        ini.with_section(Some("bullet_prediction"))
            .set("enabled", b(self.show_bullet_prediction))
            .set("frames", self.bullet_prediction_frames.clamp(5, 60).to_string())
            .set(
                "mode",
                match self.bullet_prediction_mode {
                    BulletPredictionMode::ExactSim => "exact_sim",
                    BulletPredictionMode::Kinematic => "kinematic",
                },
            )
            .set(
                "filter",
                match self.bullet_prediction_filter {
                    BulletPredictionFilter::HazardsOnly => "hazards_only",
                    BulletPredictionFilter::AllMoving => "all_moving",
                },
            )
            .set("show_dots", b(self.bullet_prediction_dots))
            .set("danger_markers", b(self.bullet_prediction_danger_markers));

        {
            let mut sec = ini.with_section(Some("game_keys"));
            for slot in GameKeySlot::ALL {
                sec.set(slot.ini_key(), imgui_key_to_name(self.game_key_map[slot as usize]));
            }
        }

        if !self.object_overrides.is_empty() {
            let mut sec = ini.with_section(Some("object_overrides"));
            for (name, ovr) in &self.object_overrides {
                sec.set(name, ovr.as_str());
            }
        }

        ini.with_section(Some("greenzone"))
            .set("max_mb", self.greenzone_max_mb.clamp(16, 4096).to_string())
            .set("interval", self.greenzone_interval.clamp(10, 600).to_string());

        let _ = ini.write_to_file(&self.settings_path);
    }

    pub fn mark_dirty(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn to_visual_filter(&self) -> ScreenVisualFilter {
        if !self.enable_screen_visuals {
            ScreenVisualFilter {
                show_backgrounds: false,
                show_foregrounds: false,
                show_effects_particles: false,
                show_transitions_fades: false,
                show_tiles: self.show_tiles,
            }
        } else {
            ScreenVisualFilter {
                show_backgrounds: self.show_backgrounds,
                show_foregrounds: self.show_foregrounds,
                show_effects_particles: self.show_effects_particles,
                show_transitions_fades: self.show_transitions_fades,
                show_tiles: self.show_tiles,
            }
        }
    }

    pub fn physical_key_for(&self, code: RamenKey) -> imgui::Key {
        for slot in GameKeySlot::ALL {
            if slot.target_ramen_key() == code {
                return self.game_key_map[slot as usize];
            }
        }
        input::ramen2imgui(code).unwrap_or(imgui::Key::Space)
    }

    pub fn is_physical_hijacked_by_other_slot(&self, code: RamenKey, phys_key: imgui::Key) -> bool {
        GameKeySlot::ALL.iter().any(|&slot| {
            let mapped = self.game_key_map[slot as usize];
            mapped == phys_key
                && mapped != slot.default_imgui_key()
                && slot.target_ramen_key() != code
        })
    }

    pub fn mapped_slot_vk_pairs(&self) -> [(u8, imgui::Key); 8] {
        [
            (input::ramen2vk(GameKeySlot::Left.target_ramen_key()), self.game_key_map[GameKeySlot::Left as usize]),
            (input::ramen2vk(GameKeySlot::Right.target_ramen_key()), self.game_key_map[GameKeySlot::Right as usize]),
            (input::ramen2vk(GameKeySlot::Up.target_ramen_key()), self.game_key_map[GameKeySlot::Up as usize]),
            (input::ramen2vk(GameKeySlot::Down.target_ramen_key()), self.game_key_map[GameKeySlot::Down as usize]),
            (input::ramen2vk(GameKeySlot::Jump.target_ramen_key()), self.game_key_map[GameKeySlot::Jump as usize]),
            (input::ramen2vk(GameKeySlot::Shoot.target_ramen_key()), self.game_key_map[GameKeySlot::Shoot as usize]),
            (input::ramen2vk(GameKeySlot::Restart.target_ramen_key()), self.game_key_map[GameKeySlot::Restart as usize]),
            (input::ramen2vk(GameKeySlot::F2.target_ramen_key()), self.game_key_map[GameKeySlot::F2 as usize]),
        ]
    }
}

pub struct RecordSettingsWindow {
    capturing_game_slot: Option<GameKeySlot>,
    keybind_editor: KeybindEditorState,
}

impl RecordSettingsWindow {
    pub fn new() -> Self {
        Self {
            capturing_game_slot: None,
            keybind_editor: KeybindEditorState::new(),
        }
    }

    pub fn is_capturing(&self) -> bool {
        self.capturing_game_slot.is_some() || self.keybind_editor.is_capturing()
    }

    pub fn cancel_capture(&mut self) {
        self.capturing_game_slot = None;
        self.keybind_editor.cancel_capture();
    }

    /// Renders the Record Settings window. Returns `true` when screen visual filters changed.
    pub fn draw(
        &mut self,
        frame: &imgui::Ui,
        game: &Game,
        settings: &mut RecordSettings,
        keybindings: &mut Keybindings,
        keybind_path: &Path,
        classifier: &mut ObjectClassifier,
        client_settings: &mut ClientSettings,
    ) -> bool {
        if !settings.window_open {
            self.cancel_capture();
            return false;
        }

        classifier.ensure_classified_with(
            game,
            settings.player_object_override,
            &settings.object_overrides,
            settings.revision,
            2,
        );
        let lang = client_settings.language;

        let mut is_open = settings.window_open;
        let mut drew_game_capture_ui = false;
        let mut drew_ebinds_ui = false;
        let mut changed = false;
        let mut colors_changed = false;
        let mut classification_changed = false;
        let mut visual_filter_changed = false;

        let win_title = format!("{}###Record Settings", tr(lang, "Record Settings", "Настройки Record"));
        frame
            .window(win_title)
            .opened(&mut is_open)
            .position([540.0, 28.0], imgui::Condition::FirstUseEver)
            .size([400.0, 560.0], imgui::Condition::FirstUseEver)
            .build(|| {
                TabBar::new("##rec_settings_tabs").build(frame, || {
                    TabItem::new(format!("{}###rec_tab_vis", tr(lang, "Visuals", "Визуал"))).build(frame, || {
                        frame.spacing();
                        // 1. Frames
                        if CollapsingHeader::new(format!("{}###rec_hdr_frames", tr(lang, "Frames", "Кадры")))
                            .default_open(true)
                            .build(frame)
                        {
                            changed |= frame.checkbox(
                                format!("{}##rec_frames", tr(lang, "Show Frames Overlay", "Счётчик кадров на экране")),
                                &mut settings.show_frames,
                            );
                            changed |= frame.checkbox(
                                format!("{}##rec_frames_fps", tr(lang, "Include FPS in Frames HUD", "Показывать FPS в HUD")),
                                &mut settings.show_fps_in_frames,
                            );
                            changed |= frame.checkbox(
                                format!("{}##rec_traj", tr(lang, "Show Player Trajectory", "Траектория игрока")),
                                &mut settings.show_trajectory_in_record,
                            );
                            frame.same_line();
                            colors_changed |= frame
                                .color_edit3_config("##rec_col_tpast", &mut client_settings.visual_colors.traj_past)
                                .inputs(false)
                                .build();
                            frame.same_line();
                            colors_changed |= frame
                                .color_edit3_config("##rec_col_tact", &mut client_settings.visual_colors.traj_action)
                                .inputs(false)
                                .build();
                            frame.spacing();
                        }

                        // 1b. TAS Assist & Pixel-Perfect Tools
                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_assist",
                            tr(lang, "TAS Assist & Pixel-Perfect", "Помощник трюков (TAS Assist)")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_open",
                                    tr(lang, "Show TAS Assist Window (Ctrl+T)", "Показывать окно TAS Assist (Ctrl+T)")
                                ),
                                &mut settings.tas_assist_open,
                            );
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_wt_open",
                                    tr(lang, "Show Window Trick Window", "Показывать окно Window Trick")
                                ),
                                &mut settings.window_trick_open,
                            );
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_fut",
                                    tr(lang, "Future Jump/Arc Preview (Ctrl+P)", "Предсказание траектории (Ctrl+P)")
                                ),
                                &mut settings.show_future_preview,
                            );
                            if settings.show_future_preview {
                                let mut horizon_i32 = settings.future_preview_frames as i32;
                                if frame
                                    .slider_config(
                                        format!(
                                            "{}##rec_assist_hor",
                                            tr(lang, "Lookahead Frames", "Горизонт (кадров)")
                                        ),
                                        5,
                                        60,
                                    )
                                    .display_format("%d f")
                                    .build(&mut horizon_i32)
                                {
                                    settings.future_preview_frames = horizon_i32.clamp(5, 60) as usize;
                                    changed = true;
                                }
                            }
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_death",
                                    tr(lang, "Auto-Stop 1 Frame Before Death", "Авто-стоп за 1 кадр до смерти")
                                ),
                                &mut settings.auto_stop_before_death,
                            );
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_hud",
                                    tr(lang, "Compact Physics & Subpixel HUD", "HUD физики, субпикселей и дистанций")
                                ),
                                &mut settings.show_physics_hud,
                            );
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_mag",
                                    tr(lang, "Pixel Magnifier PiP (Ctrl+G)", "Экранная лупа x2/x4/x8 (Ctrl+G)")
                                ),
                                &mut settings.magnifier_enabled,
                            );
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_assist_ruler",
                                    tr(lang, "Pixel Ruler (Alt+Hover / Toggle)", "Пиксельная линейка")
                                ),
                                &mut settings.ruler_enabled,
                            );
                            frame.spacing();
                        }

                        // 1c. Boss / Avoidance Bullet Trajectory Prediction
                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_bpred",
                            tr(
                                lang,
                                "Boss / Avoidance Bullet Prediction",
                                "Предсказание пуль (Боссы / Avoidance)"
                            )
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_bp_enable",
                                    tr(
                                        lang,
                                        "Predict Boss & Bullet Trajectories (Ctrl+B)",
                                        "Предсказание траектории пуль (Ctrl+B)"
                                    )
                                ),
                                &mut settings.show_bullet_prediction,
                            );
                            frame.same_line();
                            colors_changed |= frame
                                .color_edit3_config("##rec_col_tbul", &mut client_settings.visual_colors.traj_bullet)
                                .inputs(false)
                                .build();

                            if settings.show_bullet_prediction {
                                frame.text(tr(lang, "Prediction Mode:", "Режим расчёта:"));
                                if frame.radio_button_bool(
                                    format!("{}##rec_bp_exact", tr(lang, "Exact (Game Sim)", "Точное (симуляция)")),
                                    settings.bullet_prediction_mode == BulletPredictionMode::ExactSim,
                                ) {
                                    settings.bullet_prediction_mode = BulletPredictionMode::ExactSim;
                                    changed = true;
                                }
                                frame.same_line();
                                if frame.radio_button_bool(
                                    format!("{}##rec_bp_kin", tr(lang, "Fast (Physics)", "Быстрое (физика)")),
                                    settings.bullet_prediction_mode == BulletPredictionMode::Kinematic,
                                ) {
                                    settings.bullet_prediction_mode = BulletPredictionMode::Kinematic;
                                    changed = true;
                                }

                                frame.text(tr(lang, "Target Objects:", "Объекты:"));
                                if frame.radio_button_bool(
                                    format!("{}##rec_bp_haz", tr(lang, "Boss & Bullets", "Боссы и пули")),
                                    settings.bullet_prediction_filter == BulletPredictionFilter::HazardsOnly,
                                ) {
                                    settings.bullet_prediction_filter = BulletPredictionFilter::HazardsOnly;
                                    changed = true;
                                }
                                frame.same_line();
                                if frame.radio_button_bool(
                                    format!("{}##rec_bp_all", tr(lang, "All Moving", "Все движущиеся")),
                                    settings.bullet_prediction_filter == BulletPredictionFilter::AllMoving,
                                ) {
                                    settings.bullet_prediction_filter = BulletPredictionFilter::AllMoving;
                                    changed = true;
                                }

                                let mut bp_hor = settings.bullet_prediction_frames as i32;
                                if frame
                                    .slider_config(
                                        format!(
                                            "{}##rec_bp_hor",
                                            tr(lang, "Bullet Lookahead", "Горизонт пуль")
                                        ),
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
                                        "{}##rec_bp_dots",
                                        tr(lang, "Timing Dots (every 5f)", "Точки времени (каждые 5к)")
                                    ),
                                    &mut settings.bullet_prediction_dots,
                                );
                                changed |= frame.checkbox(
                                    format!(
                                        "{}##rec_bp_danger",
                                        tr(lang, "Highlight Impact Risk", "Подсветка опасных сближений")
                                    ),
                                    &mut settings.bullet_prediction_danger_markers,
                                );
                            }
                            frame.spacing();
                        }

                        // 2. Visual Triggers
                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_trig",
                            tr(lang, "Visual Triggers", "Визуализация триггеров")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_vis_trig",
                                    tr(lang, "Enable Visual Triggers", "Включить визуальные триггеры")
                                ),
                                &mut settings.enable_visual_triggers,
                            );
                            frame.same_line();
                            colors_changed |= frame
                                .color_edit3_config("##rec_col_trig_vis", &mut client_settings.visual_colors.hitbox_trigger)
                                .inputs(false)
                                .build();
                            if settings.enable_visual_triggers {
                                changed |= frame.checkbox(
                                    format!(
                                        "{}##rec_trig_lbl",
                                        tr(lang, "Show Trigger Object Labels", "Подписи объектов триггеров")
                                    ),
                                    &mut settings.show_trigger_labels,
                                );
                                changed |= frame.checkbox(
                                    format!(
                                        "{}##rec_trig_invis",
                                        tr(lang, "Highlight Invisible Colliders as Triggers", "Подсвечивать невидимые коллайдеры")
                                    ),
                                    &mut settings.show_invisible_colliders,
                                );
                                frame.text_disabled(tr(
                                    lang,
                                    "Highlights GM Trigger events, trigger objects & invisible collision zones.",
                                    "Показывает GM-события Trigger, объекты-триггеры и невидимые зоны столкновений.",
                                ));
                            }
                            frame.spacing();
                        }

                        // 3. Hitboxes (In-Game)
                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_hb",
                            tr(lang, "Hitboxes (In-Game)", "Хитбоксы (из игры)")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            changed |= frame.checkbox(
                                format!(
                                    "{}##rec_hb_master",
                                    tr(lang, "Show Hitboxes (In-Game Masks)", "Показывать хитбоксы (маски игры)")
                                ),
                                &mut settings.show_hitboxes,
                            );
                            if settings.show_hitboxes {
                                changed |= frame.checkbox(
                                    format!("{}##rec_hb_p", tr(lang, "Player Hitbox", "Хитбокс игрока")),
                                    &mut settings.show_player_hitbox,
                                );
                                frame.same_line();
                                colors_changed |= frame
                                    .color_edit3_config("##rec_col_hbp", &mut client_settings.visual_colors.hitbox_player)
                                    .inputs(false)
                                    .build();

                                changed |= frame.checkbox(
                                    format!("{}##rec_hb_h", tr(lang, "Boss & Bullets / Hazards", "Босс, пули и шипы")),
                                    &mut settings.show_hazard_hitbox,
                                );
                                frame.same_line();
                                colors_changed |= frame
                                    .color_edit3_config("##rec_col_hbh", &mut client_settings.visual_colors.hitbox_hazard)
                                    .inputs(false)
                                    .build();

                                changed |= frame.checkbox(
                                    format!("{}##rec_hb_s", tr(lang, "Solids / Blocks", "Блоки / стены")),
                                    &mut settings.show_solid_hitbox,
                                );
                                frame.same_line();
                                colors_changed |= frame
                                    .color_edit3_config("##rec_col_hbs", &mut client_settings.visual_colors.hitbox_solid)
                                    .inputs(false)
                                    .build();

                                changed |= frame.checkbox(
                                    format!("{}##rec_hb_t", tr(lang, "Trigger Hitboxes", "Хитбоксы триггеров")),
                                    &mut settings.show_trigger_hitbox,
                                );
                                frame.same_line();
                                colors_changed |= frame
                                    .color_edit3_config("##rec_col_hbt", &mut client_settings.visual_colors.hitbox_trigger)
                                    .inputs(false)
                                    .build();

                                changed |= frame.checkbox(
                                    format!("{}##rec_hb_o", tr(lang, "Other In-Game Colliders", "Прочие коллайдеры")),
                                    &mut settings.show_other_hitbox,
                                );
                                frame.same_line();
                                colors_changed |= frame
                                    .color_edit3_config("##rec_col_hbo", &mut client_settings.visual_colors.hitbox_other)
                                    .inputs(false)
                                    .build();

                                frame.text(tr(lang, "Shape Mode:", "Режим формы:"));
                                if frame.radio_button_bool(
                                    format!("{}##rec_sm_p", tr(lang, "Precise Mask", "Точная маска")),
                                    settings.hitbox_shape == HitboxShapeMode::Precise,
                                ) {
                                    settings.hitbox_shape = HitboxShapeMode::Precise;
                                    changed = true;
                                }
                                frame.same_line();
                                if frame.radio_button_bool(
                                    format!("{}##rec_sm_b", tr(lang, "Bounding Box", "BBox рамка")),
                                    settings.hitbox_shape == HitboxShapeMode::BoundingBox,
                                ) {
                                    settings.hitbox_shape = HitboxShapeMode::BoundingBox;
                                    changed = true;
                                }
                                frame.same_line();
                                if frame.radio_button_bool(
                                    format!("{}##rec_sm_both", tr(lang, "Both", "Оба")),
                                    settings.hitbox_shape == HitboxShapeMode::Both,
                                ) {
                                    settings.hitbox_shape = HitboxShapeMode::Both;
                                    changed = true;
                                }

                                changed |= frame
                                    .slider_config(
                                        format!("{}##rec_hb_alpha", tr(lang, "Fill Opacity", "Прозрачность заливки")),
                                        0.0f32,
                                        0.8f32,
                                    )
                                    .display_format("%.2f")
                                    .build(&mut settings.hitbox_fill_alpha);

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
                                    format!("{}##rec_pobj", tr(lang, "Player Object", "Объект игрока")),
                                    &preview,
                                ) {
                                    if frame
                                        .selectable_config(format!("{}##rec_pobj_auto", tr(lang, "Auto", "Авто")))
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
                                            let label = format!("{} ({})###rec_pobj_{}", name, obj_id, obj_id);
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
                                    "rec",
                                    game,
                                    classifier,
                                    &mut settings.player_mask_override,
                                ) {
                                    changed = true;
                                }

                                if let Some(node) = frame.tree_node(format!(
                                    "{}###rec_rof",
                                    tr(lang, "Room Object Filter (click to override)", "Фильтр объектов комнаты (клик = сменить)")
                                )) {
                                    let mut room_objs: BTreeMap<i32, usize> = BTreeMap::new();
                                    let mut iter = game.room.instance_list.iter_by_drawing();
                                    while let Some(handle) = iter.next(&game.room.instance_list) {
                                        let obj_id = game.room.instance_list.get(handle).object_index.get();
                                        *room_objs.entry(obj_id).or_insert(0) += 1;
                                    }
                                    if room_objs.is_empty() {
                                        frame.text_disabled(tr(lang, "No active instances in current room.", "В текущей комнате нет объектов."));
                                    } else {
                                        if !settings.object_overrides.is_empty()
                                            && frame.small_button(format!(
                                                "{}##rec_reset_ovr",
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
                                                format!("{}*##rec_ovr_{}", tag, obj_id)
                                            } else {
                                                format!("{}##rec_ovr_{}", tag, obj_id)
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
                            frame.spacing();
                        }

                        // 4. Screen Visuals (In-Game)
                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_scr",
                            tr(lang, "Screen Visuals (In-Game)", "Графика экрана (из игры)")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            if frame.checkbox(
                                format!("{}##rec_scr_master", tr(lang, "Enable Screen Visuals", "Включить визуальные эффекты")),
                                &mut settings.enable_screen_visuals,
                            ) {
                                changed = true;
                                visual_filter_changed = true;
                            }
                            if settings.enable_screen_visuals {
                                if frame.checkbox(
                                    format!("{}##rec_bg", tr(lang, "Backgrounds", "Фоны (Backgrounds)")),
                                    &mut settings.show_backgrounds,
                                ) {
                                    changed = true;
                                    visual_filter_changed = true;
                                }
                                if frame.checkbox(
                                    format!("{}##rec_fg", tr(lang, "Foregrounds", "Передний план (Foregrounds)")),
                                    &mut settings.show_foregrounds,
                                ) {
                                    changed = true;
                                    visual_filter_changed = true;
                                }
                                if frame.checkbox(
                                    format!("{}##rec_fx", tr(lang, "Effects & Particles", "Эффекты и частицы")),
                                    &mut settings.show_effects_particles,
                                ) {
                                    changed = true;
                                    visual_filter_changed = true;
                                }
                                if frame.checkbox(
                                    format!(
                                        "{}##rec_fades",
                                        tr(lang, "Transitions, Fades & Darkening", "Переходы и затемнения")
                                    ),
                                    &mut settings.show_transitions_fades,
                                ) {
                                    changed = true;
                                    visual_filter_changed = true;
                                }
                            } else {
                                frame.text_disabled(tr(
                                    lang,
                                    "Backgrounds, Foregrounds, Effects & Fades muted.",
                                    "Фоны, эффекты и затемнения отключены.",
                                ));
                            }
                            if frame.checkbox(
                                format!("{}##rec_tiles", tr(lang, "Room Tiles", "Тайлы комнаты")),
                                &mut settings.show_tiles,
                            ) {
                                changed = true;
                                visual_filter_changed = true;
                            }

                            if frame.small_button(format!("{}###btn_all_vis_on", tr(lang, "All Visuals On", "Включить всё"))) {
                                settings.enable_screen_visuals = true;
                                settings.show_backgrounds = true;
                                settings.show_foregrounds = true;
                                settings.show_effects_particles = true;
                                settings.show_transitions_fades = true;
                                settings.show_tiles = true;
                                changed = true;
                                visual_filter_changed = true;
                            }
                            frame.same_line();
                            if frame.small_button(format!(
                                "{}###btn_min_vis",
                                tr(lang, "Minimal (Sprites Only)", "Минимум (только спрайты)")
                            )) {
                                settings.enable_screen_visuals = false;
                                settings.show_tiles = false;
                                changed = true;
                                visual_filter_changed = true;
                            }
                        }
                    });

                    TabItem::new(format!("{}###rec_tab_kb", tr(lang, "Keybinds", "Управление"))).build(frame, || {
                        frame.spacing();
                        frame.text_wrapped(tr(
                            lang,
                            "Input Fn Binds: in Direct mode hold/press a movement/game key + Input Fn (1/2/3/4); in Mouse mode hover a button and press 1/2/3/4, V (Toggle), or the key itself.",
                            "Функции ввода: в Direct зажмите клавишу + бинд (1/2/3/4); в Mouse наведите курсор на кнопку и нажмите 1/2/3/4, V (перекл.) или саму клавишу.",
                        ));
                        frame.text_wrapped(tr(
                            lang,
                            "Frame Stepper: step -1 / +1 frame without breaking the TAS replay.",
                            "Покадровый шаг (Frame Stepper): -1 / +1 кадр без поломки реплея.",
                        ));
                        frame.separator();

                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_gkeys",
                            tr(lang, "Movement & Game Input Keys", "Клавиши движения и игры")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            drew_game_capture_ui = true;
                            if frame.small_button(format!(
                                "{}###btn_reset_gkeys",
                                tr(lang, "Reset Game Keys to Defaults", "Сбросить игровые клавиши")
                            )) {
                                settings.game_key_map = default_game_key_map();
                                self.capturing_game_slot = None;
                                changed = true;
                            }

                            if let Some(tbl) = frame.begin_table_header_with_flags(
                                "GameInputKeys##tbl",
                                [
                                    TableColumnSetup::new(tr(lang, "Game Input", "Действие")),
                                    TableColumnSetup::new(tr(lang, "Trigger Key", "Клавиша")),
                                    TableColumnSetup::with_flags_and_init_width_or_weight(
                                        tr(lang, "Set", "Назн."),
                                        TableColumnFlags::WIDTH_FIXED,
                                        54.0,
                                    ),
                                    TableColumnSetup::with_flags_and_init_width_or_weight(
                                        tr(lang, "Default", "Сброс"),
                                        TableColumnFlags::WIDTH_FIXED,
                                        54.0,
                                    ),
                                ],
                                TableFlags::ROW_BG | TableFlags::BORDERS,
                            ) {
                                for slot in GameKeySlot::ALL {
                                    frame.table_next_column();
                                    frame.text(slot.label_localized(lang));

                                    frame.table_next_column();
                                    let capturing = self.capturing_game_slot == Some(slot);
                                    if capturing {
                                        frame.text_colored(
                                            [1.0, 0.85, 0.35, 1.0],
                                            tr(lang, "Press any key...", "Нажмите клавишу..."),
                                        );
                                    } else {
                                        frame.text(imgui_key_to_name(settings.game_key_map[slot as usize]));
                                    }

                                    frame.table_next_column();
                                    let btn_lbl = if capturing {
                                        format!("{}###gset_{}", tr(lang, "Cancel", "Отмена"), slot.ini_key())
                                    } else {
                                        format!("{}###gset_{}", tr(lang, "Set", "Назн."), slot.ini_key())
                                    };
                                    if frame.button_with_size(&btn_lbl, [54.0, 20.0]) {
                                        if capturing {
                                            self.capturing_game_slot = None;
                                        } else {
                                            self.capturing_game_slot = Some(slot);
                                        }
                                    }

                                    frame.table_next_column();
                                    if frame.button_with_size(
                                        format!("{}###gdef_{}", tr(lang, "Default", "Сброс"), slot.ini_key()),
                                        [54.0, 20.0],
                                    ) {
                                        settings.game_key_map[slot as usize] = slot.default_imgui_key();
                                        if capturing {
                                            self.capturing_game_slot = None;
                                        }
                                        changed = true;
                                    }
                                }
                                tbl.end();
                            }

                            if let Some(slot) = self.capturing_game_slot {
                                keybindings.disable_bindings();
                                if frame.is_key_pressed(imgui::Key::Escape) {
                                    self.capturing_game_slot = None;
                                } else {
                                    for &k in imgui::Key::VARIANTS.iter() {
                                        if matches!(
                                            k,
                                            imgui::Key::MouseLeft
                                                | imgui::Key::MouseRight
                                                | imgui::Key::MouseMiddle
                                                | imgui::Key::MouseWheelX
                                                | imgui::Key::MouseWheelY
                                                | imgui::Key::MouseX1
                                                | imgui::Key::MouseX2
                                                | imgui::Key::ModCtrl
                                                | imgui::Key::ModShift
                                                | imgui::Key::ModAlt
                                                | imgui::Key::ModSuper
                                        ) {
                                            continue;
                                        }
                                        if frame.is_key_index_pressed(k as _) {
                                            settings.game_key_map[slot as usize] = k;
                                            self.capturing_game_slot = None;
                                            changed = true;
                                            break;
                                        }
                                    }
                                }
                            }
                            frame.spacing();
                        }

                        if CollapsingHeader::new(format!(
                            "{}###rec_hdr_ebinds",
                            tr(lang, "TAS, Stepper & Input Function Binds", "Бинды TAS, Stepper и функций ввода")
                        ))
                        .default_open(true)
                        .build(frame)
                        {
                            drew_ebinds_ui = true;
                            self.keybind_editor.draw_table(
                                frame,
                                keybindings,
                                keybind_path,
                                lang,
                                "RecordKeybinds##tbl",
                            );
                        }
                    });
                });
            });

        if !is_open || !drew_game_capture_ui {
            self.capturing_game_slot = None;
        }
        if !is_open || !drew_ebinds_ui {
            self.keybind_editor.cancel_capture();
        }
        settings.window_open = is_open;
        if classification_changed {
            settings.mark_dirty();
        }
        if changed || visual_filter_changed {
            settings.save();
        }
        if colors_changed {
            client_settings.save();
        }
        visual_filter_changed
    }
}

fn push_sparse_capped<T>(sparse: &mut Vec<(usize, u64, T)>, frame: usize, hash: u64, state: T, max_sparse: usize) {
    sparse.retain(|(f, _, _)| *f != frame);
    if sparse.len() >= max_sparse {
        // Keep frame 0 and the newer half; thin odd slots in the older half first
        let keep_from = sparse.len() / 2;
        let mut idx = 0usize;
        sparse.retain(|_| {
            let keep = idx == 0 || idx >= keep_from || idx % 2 == 0;
            idx += 1;
            keep
        });
        while sparse.len() >= max_sparse && sparse.len() > 1 {
            sparse.remove(1);
        }
    }
    sparse.push((frame, hash, state));
    sparse.sort_by_key(|(f, _, _)| *f);
}

#[derive(Clone)]
struct GreenzoneSlot {
    frame: usize,
    prefix_hash: u64,
    snap: Rc<CompressedSimSnapshot>,
    bytes: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GreenzoneStats {
    pub dense_count: usize,
    pub greenzone_count: usize,
    pub full_count: usize,
    pub compressed_bytes: usize,
    pub raw_bytes: usize,
    pub max_bytes: usize,
    pub interval: usize,
}

pub struct RecordFrameHistory {
    dense: VecDeque<(usize, u64, Rc<SimSnapshot>)>,
    greenzone: Vec<GreenzoneSlot>,
    full_fallback: Vec<(usize, u64, CompressedSaveState, usize)>,
    total_greenzone_bytes: usize,
    total_greenzone_raw_bytes: usize,
    max_greenzone_bytes: usize,
    greenzone_interval: usize,
}

impl RecordFrameHistory {
    const DENSE_INTERVAL: usize = 2;
    const FULL_INTERVAL: usize = 120;
    const MAX_DENSE: usize = 24;
    const MAX_FULL: usize = 8;
    const DEFAULT_GREENZONE_MB: u32 = 256;
    const DEFAULT_GREENZONE_INTERVAL: u32 = 60;

    pub fn new() -> Self {
        Self {
            dense: VecDeque::new(),
            greenzone: Vec::new(),
            full_fallback: Vec::new(),
            total_greenzone_bytes: 0,
            total_greenzone_raw_bytes: 0,
            max_greenzone_bytes: (Self::DEFAULT_GREENZONE_MB as usize) * 1024 * 1024,
            greenzone_interval: Self::DEFAULT_GREENZONE_INTERVAL as usize,
        }
    }

    pub fn apply_settings(&mut self, max_mb: u32, interval: u32) {
        self.max_greenzone_bytes = (max_mb.clamp(16, 4096) as usize) * 1024 * 1024;
        self.greenzone_interval = interval.clamp(10, 600) as usize;
        self.enforce_greenzone_budget();
    }

    pub fn greenzone_interval(&self) -> usize {
        self.greenzone_interval
    }

    pub fn clear(&mut self) {
        self.dense.clear();
        self.greenzone.clear();
        self.full_fallback.clear();
        self.total_greenzone_bytes = 0;
        self.total_greenzone_raw_bytes = 0;
    }

    pub fn stats(&self) -> GreenzoneStats {
        let full_bytes: usize = self.full_fallback.iter().map(|(_, _, _, b)| *b).sum();
        GreenzoneStats {
            dense_count: self.dense.len(),
            greenzone_count: self.greenzone.len(),
            full_count: self.full_fallback.len(),
            compressed_bytes: self.total_greenzone_bytes + full_bytes,
            raw_bytes: self.total_greenzone_raw_bytes,
            max_bytes: self.max_greenzone_bytes,
            interval: self.greenzone_interval,
        }
    }

    pub fn max_verified_frame(&self, active_replay: &Replay) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (f, h, _) in &self.dense {
            if active_replay.prefix_hash(*f) == *h {
                best = Some(best.map_or(*f, |b| b.max(*f)));
            }
        }
        for slot in &self.greenzone {
            if active_replay.prefix_hash(slot.frame) == slot.prefix_hash {
                best = Some(best.map_or(slot.frame, |b| b.max(slot.frame)));
            }
        }
        for (f, h, _, _) in &self.full_fallback {
            if active_replay.prefix_hash(*f) == *h {
                best = Some(best.map_or(*f, |b| b.max(*f)));
            }
        }
        best
    }

    pub fn has_checkpoint_at(&self, frame: usize) -> bool {
        self.dense.iter().any(|(f, _, _)| *f == frame)
            || self.greenzone.binary_search_by_key(&frame, |s| s.frame).is_ok()
    }

    pub fn will_record_sim_checkpoint(&self, frame: usize) -> bool {
        frame == 0
            || frame % Self::DENSE_INTERVAL == 0
            || (frame % self.greenzone_interval == 0
                && self.greenzone.binary_search_by_key(&frame, |s| s.frame).is_err())
    }

    pub fn seed_full(&mut self, frame: usize, prefix_hash: u64, full_state: SaveState, sim_snap: Rc<SimSnapshot>) {
        let cstate = CompressedSaveState::compress(&full_state);
        let cbytes = cstate.compressed_bytes();
        push_sparse_capped_full(&mut self.full_fallback, frame, prefix_hash, (cstate, cbytes), Self::MAX_FULL);
        self.push_sim_snapshot(frame, prefix_hash, sim_snap);
    }

    pub fn push_sim_snapshot(&mut self, frame: usize, prefix_hash: u64, snap: Rc<SimSnapshot>) {
        if frame % Self::DENSE_INTERVAL == 0 {
            self.dense.retain(|(f, _, _)| *f != frame);
            while self.dense.len() >= Self::MAX_DENSE {
                self.dense.pop_front();
            }
            self.dense.push_back((frame, prefix_hash, Rc::clone(&snap)));
        }
        if frame == 0 || frame % self.greenzone_interval == 0 {
            if let Ok(idx) = self.greenzone.binary_search_by_key(&frame, |s| s.frame) {
                if self.greenzone[idx].prefix_hash == prefix_hash {
                    return;
                }
                let removed = self.greenzone.remove(idx);
                self.total_greenzone_bytes = self.total_greenzone_bytes.saturating_sub(removed.bytes);
                self.total_greenzone_raw_bytes =
                    self.total_greenzone_raw_bytes.saturating_sub(removed.snap.raw_bytes());
            }
            let compressed = Rc::new(snap.compress());
            let bytes = compressed.compressed_bytes();
            let raw_bytes = compressed.raw_bytes();
            let pos = self.greenzone.partition_point(|s| s.frame < frame);
            self.greenzone.insert(
                pos,
                GreenzoneSlot { frame, prefix_hash, snap: compressed, bytes },
            );
            self.total_greenzone_bytes += bytes;
            self.total_greenzone_raw_bytes += raw_bytes;
            self.enforce_greenzone_budget();
        }
    }

    fn enforce_greenzone_budget(&mut self) {
        while self.total_greenzone_bytes > self.max_greenzone_bytes && self.greenzone.len() > 2 {
            let mut best_idx = 1usize;
            let mut best_gap = usize::MAX;
            for i in 1..(self.greenzone.len() - 1) {
                let gap = self.greenzone[i + 1].frame.saturating_sub(self.greenzone[i - 1].frame);
                if gap < best_gap {
                    best_gap = gap;
                    best_idx = i;
                }
            }
            let removed = self.greenzone.remove(best_idx);
            self.total_greenzone_bytes = self.total_greenzone_bytes.saturating_sub(removed.bytes);
            self.total_greenzone_raw_bytes = self.total_greenzone_raw_bytes.saturating_sub(removed.snap.raw_bytes());
        }
    }

    pub fn record_sim_checkpoint<F>(&mut self, frame: usize, prefix_hash: u64, build_snap: F)
    where
        F: FnOnce() -> SimSnapshot,
    {
        if !self.will_record_sim_checkpoint(frame) {
            return;
        }
        let snap = Rc::new(build_snap());
        self.push_sim_snapshot(frame, prefix_hash, snap);
    }

    pub fn record_full_checkpoint<F>(&mut self, frame: usize, prefix_hash: u64, build_state: F)
    where
        F: FnOnce() -> SaveState,
    {
        if frame == 0
            || (frame % Self::FULL_INTERVAL == 0 && !self.full_fallback.iter().any(|(f, _, _, _)| *f == frame))
        {
            let cstate = CompressedSaveState::compress(&build_state());
            let cbytes = cstate.compressed_bytes();
            push_sparse_capped_full(&mut self.full_fallback, frame, prefix_hash, (cstate, cbytes), Self::MAX_FULL);
        }
    }

    pub fn truncate_after(&mut self, frame: usize) {
        self.dense.retain(|(f, _, _)| *f <= frame);
        self.greenzone.retain(|s| s.frame <= frame);
        self.total_greenzone_bytes = self.greenzone.iter().map(|s| s.bytes).sum();
        self.total_greenzone_raw_bytes = self.greenzone.iter().map(|s| s.snap.raw_bytes()).sum();
        self.full_fallback.retain(|(f, _, _, _)| *f <= frame);
    }

    pub fn best_sim_checkpoint_before(&self, target: usize, active_replay: &Replay) -> Option<(usize, Rc<SimSnapshot>)> {
        let mut dense_cands: Vec<(usize, u64, &Rc<SimSnapshot>)> = self
            .dense
            .iter()
            .filter(|(f, _, _)| *f <= target)
            .map(|(f, h, st)| (*f, *h, st))
            .collect();
        dense_cands.sort_by(|a, b| b.0.cmp(&a.0));
        let best_dense = dense_cands
            .into_iter()
            .find(|(f, h, _)| active_replay.prefix_hash(*f) == *h);

        let best_gz = self
            .greenzone
            .iter()
            .rev()
            .find(|slot| slot.frame <= target && active_replay.prefix_hash(slot.frame) == slot.prefix_hash);

        match (best_dense, best_gz) {
            (Some((df, _, ds)), Some(gz)) if df >= gz.frame => Some((df, Rc::clone(ds))),
            (Some((df, _, ds)), None) => Some((df, Rc::clone(ds))),
            (_, Some(gz)) => Some((gz.frame, Rc::new(gz.snap.decompress()))),
            (None, None) => None,
        }
    }

    pub fn best_full_checkpoint_before(&self, target: usize, active_replay: &Replay) -> Option<(usize, Rc<SaveState>)> {
        let mut candidates: Vec<(usize, u64, &CompressedSaveState)> = self
            .full_fallback
            .iter()
            .filter(|(f, _, _, _)| *f <= target)
            .map(|(f, h, st, _)| (*f, *h, st))
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        for (f, h, st) in candidates {
            if active_replay.prefix_hash(f) == h {
                return Some((f, Rc::new(st.decompress())));
            }
        }
        None
    }
}

fn push_sparse_capped_full(
    sparse: &mut Vec<(usize, u64, CompressedSaveState, usize)>,
    frame: usize,
    hash: u64,
    state: (CompressedSaveState, usize),
    max_sparse: usize,
) {
    sparse.retain(|(f, _, _, _)| *f != frame);
    if sparse.len() >= max_sparse {
        let keep_from = sparse.len() / 2;
        let mut idx = 0usize;
        sparse.retain(|_| {
            let keep = idx == 0 || idx >= keep_from || idx % 2 == 0;
            idx += 1;
            keep
        });
        while sparse.len() >= max_sparse && sparse.len() > 1 {
            sparse.remove(1);
        }
    }
    sparse.push((frame, hash, state.0, state.1));
    sparse.sort_by_key(|(f, _, _, _)| *f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn record_settings_ini_roundtrip_and_visual_filter() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_recset_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut cfg = RecordSettings::default_with_path(dir.join("record_settings.ini"));
        cfg.show_hitboxes = true;
        cfg.show_trigger_hitbox = false;
        cfg.enable_visual_triggers = true;
        cfg.show_trigger_labels = false;
        cfg.show_invisible_colliders = false;
        cfg.enable_screen_visuals = false;
        cfg.show_tiles = false;
        cfg.show_frames = false;
        cfg.show_fps_in_frames = true;
        cfg.tas_assist_open = false;
        cfg.window_trick_open = true;
        cfg.show_future_preview = false;
        cfg.future_preview_frames = 42;
        cfg.auto_stop_before_death = false;
        cfg.show_physics_hud = false;
        cfg.magnifier_enabled = true;
        cfg.magnifier_zoom = 8;
        cfg.magnifier_follow_mouse = true;
        cfg.ruler_enabled = true;
        cfg.show_bullet_prediction = true;
        cfg.bullet_prediction_frames = 40;
        cfg.bullet_prediction_mode = BulletPredictionMode::Kinematic;
        cfg.bullet_prediction_filter = BulletPredictionFilter::AllMoving;
        cfg.bullet_prediction_dots = false;
        cfg.bullet_prediction_danger_markers = false;
        cfg.player_object_override = Some(5);
        cfg.player_mask_override = Some(-2);
        cfg.game_key_map[GameKeySlot::Left as usize] = imgui::Key::A;
        cfg.game_key_map[GameKeySlot::Jump as usize] = imgui::Key::K;
        cfg.greenzone_max_mb = 512;
        cfg.greenzone_interval = 45;
        cfg.save();

        let loaded = RecordSettings::load_or_default(&dir);
        assert!(loaded.show_hitboxes);
        assert!(!loaded.show_trigger_hitbox);
        assert!(loaded.enable_visual_triggers);
        assert!(!loaded.show_trigger_labels);
        assert!(!loaded.show_invisible_colliders);
        assert!(!loaded.enable_screen_visuals);
        assert!(!loaded.show_tiles);
        assert!(!loaded.show_frames);
        assert!(loaded.show_fps_in_frames);
        assert!(!loaded.tas_assist_open);
        assert!(loaded.window_trick_open);
        assert!(!loaded.show_future_preview);
        assert_eq!(loaded.future_preview_frames, 42);
        assert!(!loaded.auto_stop_before_death);
        assert!(!loaded.show_physics_hud);
        assert!(loaded.magnifier_enabled);
        assert_eq!(loaded.magnifier_zoom, 8);
        assert!(loaded.magnifier_follow_mouse);
        assert!(loaded.ruler_enabled);
        assert!(loaded.show_bullet_prediction);
        assert_eq!(loaded.bullet_prediction_frames, 40);
        assert_eq!(loaded.bullet_prediction_mode, BulletPredictionMode::Kinematic);
        assert_eq!(loaded.bullet_prediction_filter, BulletPredictionFilter::AllMoving);
        assert!(!loaded.bullet_prediction_dots);
        assert!(!loaded.bullet_prediction_danger_markers);
        assert_eq!(loaded.player_object_override, Some(5));
        assert_eq!(loaded.player_mask_override, Some(-2));
        assert_eq!(loaded.game_key_map[GameKeySlot::Left as usize], imgui::Key::A);
        assert_eq!(loaded.game_key_map[GameKeySlot::Jump as usize], imgui::Key::K);
        assert_eq!(loaded.greenzone_max_mb, 512);
        assert_eq!(loaded.greenzone_interval, 45);

        let vf = loaded.to_visual_filter();
        assert_eq!(
            vf,
            ScreenVisualFilter {
                show_backgrounds: false,
                show_foregrounds: false,
                show_effects_particles: false,
                show_transitions_fades: false,
                show_tiles: false,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_frame_history_caps_sparse_and_recent_memory() {
        let mut sparse = Vec::new();
        for i in 0..80 {
            push_sparse_capped(&mut sparse, i * 120, i as u64, i, 48);
            assert!(sparse.len() <= 48);
        }
        assert_eq!(sparse[0].0, 0);
        assert!(sparse.iter().any(|(f, _, _)| *f == 79 * 120));
    }

    #[test]
    fn record_frame_history_interval_and_truncation_invariants() {
        let history = RecordFrameHistory::new();
        assert!(history.will_record_sim_checkpoint(0));
        assert!(history.will_record_sim_checkpoint(2));
        assert!(!history.will_record_sim_checkpoint(1));
        assert!(history.will_record_sim_checkpoint(60));
        assert!(history.will_record_sim_checkpoint(120));

        let mut sparse = Vec::new();
        for i in 0..5 {
            push_sparse_capped(&mut sparse, i * 16, (i * 10) as u64, i, 8);
        }
        sparse.retain(|(f, _, _)| *f <= 32);
        assert_eq!(sparse.iter().map(|(f, _, _)| *f).collect::<Vec<_>>(), vec![0, 16, 32]);
    }

    #[test]
    fn greenzone_budget_thinning_and_truncation() {
        let mut cfg = RecordSettings::default_with_path(std::env::temp_dir().join("gz_test.ini"));
        cfg.greenzone_max_mb = 64;
        cfg.greenzone_interval = 75;
        let mut h = RecordFrameHistory::new();
        h.apply_settings(cfg.greenzone_max_mb, cfg.greenzone_interval);
        let st = h.stats();
        assert_eq!(st.max_bytes, 64 * 1024 * 1024);
        assert_eq!(st.interval, 75);
        assert!(!h.will_record_sim_checkpoint(51));
        assert!(h.will_record_sim_checkpoint(75));
        h.truncate_after(20);
        assert_eq!(h.stats().greenzone_count, 0);
    }
}

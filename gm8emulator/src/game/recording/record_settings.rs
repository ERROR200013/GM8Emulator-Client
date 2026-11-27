use crate::{
    client_settings::{tr, ClientSettings, Language},
    game::{
        recording::{
            keybinds::{KeybindEditorState, Keybindings},
            overlay::{HitboxCategory, ObjectClassifier},
            replay_settings::{HitboxShapeMode, ObjectOverride},
        },
        replay::Replay,
        savestate::SaveState,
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

    // Movement & Game input remapping
    pub game_key_map: [imgui::Key; 8],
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
            show_trajectory_in_record: false,
            game_key_map: default_game_key_map(),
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

pub struct RecordFrameHistory {
    sparse: Vec<(usize, SaveState)>,
    recent: VecDeque<(usize, SaveState)>,
}

impl RecordFrameHistory {
    const SPARSE_INTERVAL: usize = 60;
    const RECENT_INTERVAL: usize = 2;
    const MAX_RECENT: usize = 24;

    pub fn new() -> Self {
        Self {
            sparse: Vec::new(),
            recent: VecDeque::new(),
        }
    }

    pub fn clear(&mut self) {
        self.sparse.clear();
        self.recent.clear();
    }

    pub fn seed(&mut self, frame: usize, state: SaveState) {
        self.sparse.retain(|(f, _)| *f != frame);
        self.sparse.push((frame, state.clone()));
        self.sparse.sort_by_key(|(f, _)| *f);
        self.recent.retain(|(f, _)| *f != frame);
        if self.recent.len() >= Self::MAX_RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((frame, state));
    }

    pub fn record_checkpoint<F>(&mut self, frame: usize, build_state: F)
    where
        F: FnOnce() -> SaveState,
    {
        let need_sparse = frame == 0 || (frame % Self::SPARSE_INTERVAL == 0 && !self.sparse.iter().any(|(f, _)| *f == frame));
        let need_recent = frame % Self::RECENT_INTERVAL == 0 && self.recent.back().map(|(f, _)| *f != frame).unwrap_or(true);
        if !need_sparse && !need_recent {
            return;
        }
        let state = build_state();
        if need_sparse {
            self.sparse.retain(|(f, _)| *f != frame);
            self.sparse.push((frame, state.clone()));
            self.sparse.sort_by_key(|(f, _)| *f);
        }
        if need_recent {
            if self.recent.len() >= Self::MAX_RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back((frame, state));
        }
    }

    pub fn truncate_after(&mut self, frame: usize) {
        self.sparse.retain(|(f, _)| *f <= frame);
        self.recent.retain(|(f, _)| *f <= frame);
    }

    pub fn best_checkpoint_before(&self, target: usize, active_replay: &Replay) -> Option<(usize, SaveState)> {
        let mut best_frame: usize = 0;
        let mut best: Option<SaveState> = None;

        for (f, st) in self.sparse.iter().chain(self.recent.iter()) {
            if *f <= target && *f >= best_frame && active_replay.contains_part(st.replay()) {
                best_frame = *f;
                best = Some(st.clone());
            }
        }

        best.map(|st| (best_frame, st))
    }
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
        cfg.player_object_override = Some(5);
        cfg.player_mask_override = Some(-2);
        cfg.game_key_map[GameKeySlot::Left as usize] = imgui::Key::A;
        cfg.game_key_map[GameKeySlot::Jump as usize] = imgui::Key::K;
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
        assert_eq!(loaded.player_object_override, Some(5));
        assert_eq!(loaded.player_mask_override, Some(-2));
        assert_eq!(loaded.game_key_map[GameKeySlot::Left as usize], imgui::Key::A);
        assert_eq!(loaded.game_key_map[GameKeySlot::Jump as usize], imgui::Key::K);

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
}

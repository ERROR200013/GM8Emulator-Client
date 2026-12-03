use crate::{
    client_settings::{tr, Language},
    game::recording::{
        keybinds::Binding,
        window::{EmulatorContext, Openable, Window},
        KeyState,
    },
    input::Button,
};
use imgui::{CollapsingHeader, Condition, TabBar, TabItem};
use std::path::{Path, PathBuf};

const MAX_EXPANDED_CHARS: usize = 32_768;
const MAX_MACRO_FRAMES: usize = 10_000;
const MAX_GROUP_DEPTH: usize = 8;

#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) enum StateChange {
    Click(usize),
    ChangeTo(usize, KeyState),
    ReleaseAll,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PresetCategory {
    Jumps,
    Shooting,
    Movement,
    Utility,
}

impl PresetCategory {
    pub const ALL: [Self; 4] = [Self::Jumps, Self::Shooting, Self::Movement, Self::Utility];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::Jumps => tr(lang, "Jumps", "Прыжки"),
            Self::Shooting => tr(lang, "Shooting & Bosses", "Стрельба и боссы"),
            Self::Movement => tr(lang, "Movement & Align", "Движение и точность"),
            Self::Utility => tr(lang, "Utilities", "Утилиты"),
        }
    }
}

pub struct MacroPreset {
    pub id: &'static str,
    pub category: PresetCategory,
    pub name_en: &'static str,
    pub name_ru: &'static str,
    pub desc_en: &'static str,
    pub desc_ru: &'static str,
    pub code: &'static str,
    pub repeat: bool,
}

pub const BUILTIN_PRESETS: &[MacroPreset] = &[
    // Jumps
    MacroPreset {
        id: "j_micro",
        category: PresetCategory::Jumps,
        name_en: "1-Frame Micro Jump",
        name_ru: "Микропрыжок (1 кадр)",
        desc_en: "Lowest possible jump: press and release Shift on the same frame.",
        desc_ru: "Минимальный по высоте прыжок: нажатие и отпускание Shift в 1 кадр.",
        code: "LeftShift(PR)>LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_cactus",
        category: PresetCategory::Jumps,
        name_en: "Cactus-Release Jump",
        name_ru: "Прыжок Cactus-Release",
        desc_en: "Releases without a fresh full hold for precision ceiling clips.",
        desc_ru: "Режим Cactus-Release для точного прохождения под шипами.",
        code: "LeftShift(R)>LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_short3",
        category: PresetCategory::Jumps,
        name_en: "Short Hop (3f)",
        name_ru: "Короткий прыжок (3 кадра)",
        desc_en: "Holds Jump for 3 frames then releases cleanly.",
        desc_ru: "Удержание прыжка ровно 3 кадра с последующим отпусканием.",
        code: "LeftShift(P)>3 LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_med8",
        category: PresetCategory::Jumps,
        name_en: "Medium Jump (8f)",
        name_ru: "Средний прыжок (8 кадров)",
        desc_en: "Holds Jump for 8 frames then releases.",
        desc_ru: "Удержание прыжка 8 кадров с отпусканием.",
        code: "LeftShift(P)>8 LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_full18",
        category: PresetCategory::Jumps,
        name_en: "Full Jump (18f)",
        name_ru: "Полный прыжок (18 кадров)",
        desc_en: "Full-height single jump in standard 50 FPS IWBTG physics.",
        desc_ru: "Полный прыжок максимальной высоты для стандартной физики 50 FPS.",
        code: "LeftShift(P)>18 LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_inst_dbl",
        category: PresetCategory::Jumps,
        name_en: "Instant Double Jump (1f + 1f)",
        name_ru: "Мгновенный двойной прыжок (1+1)",
        desc_en: "Micro first jump followed immediately by a micro second jump.",
        desc_ru: "Микропрыжок на первом кадре и двойной прыжок на втором.",
        code: "LeftShift(PR)>LeftShift(PR)>LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_max_dbl",
        category: PresetCategory::Jumps,
        name_en: "Max-Height Double Jump (16f + 16f)",
        name_ru: "Макс. двойной прыжок (16+16)",
        desc_en: "Full single jump followed by a full second jump at apex.",
        desc_ru: "Полный первый прыжок и полный второй прыжок в верхней точке.",
        code: "LeftShift(P)>16 LeftShift(PR)>16 LeftShift(N)",
        repeat: false,
    },
    MacroPreset {
        id: "j_bhop",
        category: PresetCategory::Jumps,
        name_en: "Bunny Hop / Auto-Jump (Loop)",
        name_ru: "Авто-прыжок каждый кадр (цикл)",
        desc_en: "Taps Jump on every frame while stepping so landing triggers an instant frame-1 jump.",
        desc_ru: "Прокликивает Jump каждый кадр для мгновенного прыжка при касании земли.",
        code: "LeftShift(PR)",
        repeat: true,
    },
    // Shooting & Bosses
    MacroPreset {
        id: "s_rapid1",
        category: PresetCategory::Shooting,
        name_en: "Max Rapid Fire (1f Mash Z)",
        name_ru: "Макс. скорострельность (Z каждый кадр)",
        desc_en: "Presses and releases Z every single frame (looping).",
        desc_ru: "Нажимает и отпускает выстрел (Z) на каждом кадре (циклично).",
        code: "Z(PR)",
        repeat: true,
    },
    MacroPreset {
        id: "s_rapid2",
        category: PresetCategory::Shooting,
        name_en: "Alternating Fire (2f Mash Z)",
        name_ru: "Стрельба через кадр (2f Z)",
        desc_en: "Fires on even frames and rests on odd frames for games with 2-frame cooldowns.",
        desc_ru: "Стреляет через 1 кадр — удобно для фаз боссов и лимита пуль.",
        code: "Z(P)>Z(N)",
        repeat: true,
    },
    MacroPreset {
        id: "s_rapid_right",
        category: PresetCategory::Shooting,
        name_en: "Rapid Fire + Hold Right",
        name_ru: "Скорострельность + Бег вправо",
        desc_en: "Holds Right while mashing Z every frame.",
        desc_ru: "Зажимает Вправо и одновременно кликает Z на каждом кадре.",
        code: "Z(PR),Right(H)",
        repeat: true,
    },
    MacroPreset {
        id: "s_rapid_left",
        category: PresetCategory::Shooting,
        name_en: "Rapid Fire + Hold Left",
        name_ru: "Скорострельность + Бег влево",
        desc_en: "Holds Left while mashing Z every frame.",
        desc_ru: "Зажимает Влево и одновременно кликает Z на каждом кадре.",
        code: "Z(PR),Left(H)",
        repeat: true,
    },
    MacroPreset {
        id: "s_burst5",
        category: PresetCategory::Shooting,
        name_en: "5-Shot Burst (Z)",
        name_ru: "Серия из 5 выстрелов (Z)",
        desc_en: "Fires 5 shots in 5 consecutive frames and releases Z cleanly.",
        desc_ru: "Делает 5 выстрелов за 5 кадров и отпускает клавишу Z.",
        code: "[Z(PR)>]*5 Z(N)",
        repeat: false,
    },
    MacroPreset {
        id: "s_menu_skip",
        category: PresetCategory::Shooting,
        name_en: "Dialogue / Cutscene Skip Mash",
        name_ru: "Быстрый пропуск диалогов / меню",
        desc_en: "Mashes Z, Enter, and Shift every frame to skip text boxes cleanly.",
        desc_ru: "Циклично кликает Z, Enter и Shift для моментального пропуска диалогов.",
        code: "Z(PR),Return(PR),LeftShift(PR)",
        repeat: true,
    },
    // Movement & Align
    MacroPreset {
        id: "m_nudge_r",
        category: PresetCategory::Movement,
        name_en: "1-Frame Nudge Right",
        name_ru: "Микросдвиг вправо (1 кадр)",
        desc_en: "Holds Right for exactly 1 frame (approx 3 px step in IWBTG) and stops.",
        desc_ru: "Сдвигает персонажа вправо ровно на 1 кадр (~3 px) и останавливается.",
        code: "Right(P)>Right(N)",
        repeat: false,
    },
    MacroPreset {
        id: "m_nudge_l",
        category: PresetCategory::Movement,
        name_en: "1-Frame Nudge Left",
        name_ru: "Микросдвиг влево (1 кадр)",
        desc_en: "Holds Left for exactly 1 frame (approx 3 px step in IWBTG) and stops.",
        desc_ru: "Сдвигает персонажа влево ровно на 1 кадр (~3 px) и останавливается.",
        code: "Left(P)>Left(N)",
        repeat: false,
    },
    MacroPreset {
        id: "m_turn_r",
        category: PresetCategory::Movement,
        name_en: "Turnaround In-Place Right",
        name_ru: "Разворот на месте вправо",
        desc_en: "1-frame PR tap Right to face right for shooting without over-moving.",
        desc_ru: "Кратчайший PR-тап Вправо для разворота на месте.",
        code: "Right(PR)>Right(N)",
        repeat: false,
    },
    MacroPreset {
        id: "m_turn_l",
        category: PresetCategory::Movement,
        name_en: "Turnaround In-Place Left",
        name_ru: "Разворот на месте влево",
        desc_en: "1-frame PR tap Left to face left for shooting without over-moving.",
        desc_ru: "Кратчайший PR-тап Влево для разворота на месте.",
        code: "Left(PR)>Left(N)",
        repeat: false,
    },
    MacroPreset {
        id: "m_wiggle4",
        category: PresetCategory::Movement,
        name_en: "Strafe / Wiggle (4f Left / 4f Right)",
        name_ru: "Зигзаг уклонения (4f влево / 4f вправо)",
        desc_en: "Alternates Left and Right every 4 frames cleanly (looping).",
        desc_ru: "Циклично смещается на 4 кадра влево и 4 кадра вправо.",
        code: "Left(P)>4 Left(N),Right(P)>4 Right(N)",
        repeat: true,
    },
    MacroPreset {
        id: "m_wall_r",
        category: PresetCategory::Movement,
        name_en: "Vine / Wall Climb Right",
        name_ru: "Подъём по стене / лозе справа",
        desc_en: "Holds Right against a vine while tapping Jump every 2 frames.",
        desc_ru: "Удерживает Вправо и прыгает каждые 2 кадра для подъёма по лозе.",
        code: "LeftShift(PR),Right(H)>2",
        repeat: true,
    },
    MacroPreset {
        id: "m_wall_l",
        category: PresetCategory::Movement,
        name_en: "Vine / Wall Climb Left",
        name_ru: "Подъём по стене / лозе слева",
        desc_en: "Holds Left against a vine while tapping Jump every 2 frames.",
        desc_ru: "Удерживает Влево и прыгает каждые 2 кадра для подъёма по лозе.",
        code: "LeftShift(PR),Left(H)>2",
        repeat: true,
    },
    // Utilities
    MacroPreset {
        id: "u_release_all",
        category: PresetCategory::Utility,
        name_en: "Release All Keys (Clean Neutral)",
        name_ru: "Отпустить все клавиши",
        desc_en: "Forces all keyboard buttons back to Neutral state cleanly.",
        desc_ru: "Сбрасывает все нажатые и зажатые клавиши в нейтральное состояние.",
        code: "AllKeys(N)",
        repeat: false,
    },
    MacroPreset {
        id: "u_wait10",
        category: PresetCategory::Utility,
        name_en: "Wait 10 Frames (Idle)",
        name_ru: "Пропустить 10 кадров (пауза)",
        desc_en: "Advances 10 frames without changing any current inputs.",
        desc_ru: "Пропускает 10 кадров без изменения текущих нажатий.",
        code: ">10",
        repeat: false,
    },
    MacroPreset {
        id: "u_restart5",
        category: PresetCategory::Utility,
        name_en: "Quick Restart + Wait 5f",
        name_ru: "Рестарт (R) + пауза 5 кадров",
        desc_en: "Taps R to restart room and steps through the initial fade/spawn frames.",
        desc_ru: "Нажимает R и проматывает первые 5 кадров после рестарта.",
        code: "R(PR)>5 R(N)",
        repeat: false,
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedCustomMacro {
    pub name: String,
    pub code: String,
    pub repeat: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuilderDirection {
    KeepCurrent,
    Neutral,
    HoldLeft,
    HoldRight,
}

impl BuilderDirection {
    pub const ALL: [Self; 4] = [Self::KeepCurrent, Self::Neutral, Self::HoldLeft, Self::HoldRight];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::KeepCurrent => tr(lang, "Keep Current", "Как сейчас"),
            Self::Neutral => tr(lang, "Neutral (No L/R)", "Нейтрально (без L/R)"),
            Self::HoldLeft => tr(lang, "Hold Left", "Держать Влево"),
            Self::HoldRight => tr(lang, "Hold Right", "Держать Вправо"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActionBuilderKind {
    MoveRight,
    MoveLeft,
    WaitFrames,
    BurstFire,
    Wiggle,
}

impl ActionBuilderKind {
    pub const ALL: [Self; 5] = [
        Self::MoveRight,
        Self::MoveLeft,
        Self::WaitFrames,
        Self::BurstFire,
        Self::Wiggle,
    ];

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::MoveRight => tr(lang, "Move Right (N frames)", "Бежать вправо (N кадров)"),
            Self::MoveLeft => tr(lang, "Move Left (N frames)", "Бежать влево (N кадров)"),
            Self::WaitFrames => tr(lang, "Wait / Idle (N frames)", "Ждать / Пропуск (N кадров)"),
            Self::BurstFire => tr(lang, "Burst Fire Z (N shots)", "Серия выстрелов Z (N раз)"),
            Self::Wiggle => tr(lang, "Wiggle Left/Right (N frames each)", "Зигзаг L/R (по N кадров)"),
        }
    }
}

pub fn build_jump_macro(
    jump1_hold: u32,
    use_double_jump: bool,
    delay_between: u32,
    jump2_hold: u32,
    dir: BuilderDirection,
    rapid_fire: bool,
) -> String {
    let mut prefix = Vec::new();
    match dir {
        BuilderDirection::KeepCurrent => {},
        BuilderDirection::Neutral => {
            prefix.push("Left(N)");
            prefix.push("Right(N)");
        },
        BuilderDirection::HoldLeft => {
            prefix.push("Right(N)");
            prefix.push("Left(H)");
        },
        BuilderDirection::HoldRight => {
            prefix.push("Left(N)");
            prefix.push("Right(H)");
        },
    }
    if rapid_fire {
        prefix.push("Z(T)");
    }

    let mut out = String::new();
    if !prefix.is_empty() {
        out.push_str(&prefix.join(","));
        out.push(',');
    }

    if jump1_hold == 0 {
        out.push_str("LeftShift(PR)>");
    } else {
        out.push_str(&format!("LeftShift(P)>{} ", jump1_hold));
    }

    if use_double_jump {
        let gap = delay_between.max(1);
        if jump1_hold > 0 {
            out.push_str("LeftShift(N)");
            if gap > 1 {
                out.push_str(&format!(">{} ", gap));
            } else {
                out.push('>');
            }
        } else if gap > 1 {
            out.push_str(&format!(">{} ", gap - 1));
        }

        if jump2_hold == 0 {
            out.push_str("LeftShift(PR)>LeftShift(N)");
        } else {
            out.push_str(&format!("LeftShift(P)>{} LeftShift(N)", jump2_hold));
        }
    } else {
        out.push_str("LeftShift(N)");
    }

    if matches!(dir, BuilderDirection::HoldLeft) {
        out.push_str(",Left(N)");
    } else if matches!(dir, BuilderDirection::HoldRight) {
        out.push_str(",Right(N)");
    }
    if rapid_fire {
        out.push_str(",Z(N)");
    }

    out
}

pub fn build_action_macro(kind: ActionBuilderKind, count: u32, interval: u32) -> (String, bool) {
    let n = count.max(1);
    let k = interval.max(1);
    match kind {
        ActionBuilderKind::MoveRight => (format!("Left(N),Right(P)>{} Right(N)", n), false),
        ActionBuilderKind::MoveLeft => (format!("Right(N),Left(P)>{} Left(N)", n), false),
        ActionBuilderKind::WaitFrames => (format!(">{}", n), false),
        ActionBuilderKind::BurstFire => {
            if k <= 1 {
                (format!("[Z(PR)>]*{} Z(N)", n), false)
            } else {
                (format!("[Z(PR)>{} ]*{} Z(N)", k, n), false)
            }
        },
        ActionBuilderKind::Wiggle => (format!("Left(P)>{} Left(N),Right(P)>{} Right(N)", n, n), true),
    }
}

pub struct MacroWindow {
    macro_string: String,
    start_frame: usize,
    last_frame: Option<usize>,
    info_text: String,
    info_is_error: bool,
    is_open: bool,
    input_frames: Vec<Vec<StateChange>>,

    repeat_macro: bool,
    run_macro: bool,
    auto_stepping: bool,

    id: usize,

    // Builder & custom library state
    selected_category: PresetCategory,
    builder_j1_hold: u32,
    builder_dbl: bool,
    builder_delay: u32,
    builder_j2_hold: u32,
    builder_dir: BuilderDirection,
    builder_fire: bool,
    builder_action: ActionBuilderKind,
    builder_action_count: u32,
    builder_action_interval: u32,

    custom_name_buf: String,
    custom_macros: Vec<SavedCustomMacro>,
    custom_loaded: bool,
    macros_ini_path: Option<PathBuf>,
}

// Macro window
impl Window for MacroWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        Some(super::WindowKind::Macro(self.id))
    }

    fn window_id(&self) -> usize {
        self.id
    }

    fn name(&self) -> String {
        format!("Macro {}", self.id + 1)
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        self.show_macro_windows(info);
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn is_actively_animating(&self) -> bool {
        self.run_macro && !self.repeat_macro && self.auto_stepping
    }
}

impl Openable<Self> for MacroWindow {
    fn window_name() -> &'static str {
        "Macro Window"
    }

    fn open(id: usize) -> Self {
        let mut window = Self::new();
        window.id = id;
        window
    }
}

impl MacroWindow {
    pub fn new() -> Self {
        MacroWindow {
            macro_string: String::with_capacity(256),
            start_frame: 0,
            last_frame: None,
            info_text: String::from("Not running"),
            info_is_error: false,
            input_frames: Vec::new(),
            is_open: true,
            run_macro: false,
            repeat_macro: false,
            auto_stepping: false,
            id: 0,
            selected_category: PresetCategory::Jumps,
            builder_j1_hold: 8,
            builder_dbl: false,
            builder_delay: 16,
            builder_j2_hold: 8,
            builder_dir: BuilderDirection::KeepCurrent,
            builder_fire: false,
            builder_action: ActionBuilderKind::MoveRight,
            builder_action_count: 10,
            builder_action_interval: 1,
            custom_name_buf: String::from("My Macro"),
            custom_macros: Vec::new(),
            custom_loaded: false,
            macros_ini_path: None,
        }
    }

    fn ensure_custom_loaded(&mut self, info: &EmulatorContext) {
        if self.custom_loaded {
            return;
        }
        self.custom_loaded = true;
        if let Some(dir) = info.client_settings.settings_path.parent() {
            let path = dir.join("tas_macros.ini");
            self.custom_macros = load_custom_macros_from_file(&path);
            self.macros_ini_path = Some(path);
        }
    }

    fn save_custom_macros(&self) {
        if let Some(ref path) = self.macros_ini_path {
            save_custom_macros_to_file(path, &self.custom_macros);
        }
    }

    fn start_macro(&mut self, info: &mut EmulatorContext, auto_step: bool) {
        let lang = info.client_settings.language;
        match parse_macro_frames(&self.macro_string) {
            Ok(frames) => {
                self.input_frames = frames;
                self.start_frame = info.config.current_frame;
                self.last_frame = None;
                self.run_macro = true;
                self.info_is_error = false;
                if auto_step {
                    self.repeat_macro = false;
                    self.auto_stepping = true;
                    *info.run_until_frame = Some(info.config.current_frame + self.input_frames.len());
                } else {
                    self.auto_stepping = false;
                }
            },
            Err(err) => {
                self.input_frames.clear();
                self.run_macro = false;
                self.auto_stepping = false;
                self.info_is_error = true;
                self.info_text = format!("{}: {}", tr(lang, "Syntax error", "Ошибка синтаксиса"), err);
            },
        }
    }

    fn stop_macro(&mut self, info: &mut EmulatorContext, lang: Language) {
        self.run_macro = false;
        self.auto_stepping = false;
        self.last_frame = None;
        *info.run_until_frame = None;
        self.info_is_error = false;
        self.info_text = tr(lang, "Not running", "Не запущен").to_owned();
    }

    fn show_macro_windows(&mut self, info: &mut EmulatorContext) {
        self.ensure_custom_loaded(info);
        let keybind_pressed = info.keybind_pressed(Binding::ToggleMacros);
        let lang = info.client_settings.language;
        let current_frame_num = info.config.current_frame;

        let mut is_open = self.is_open;
        let title = format!("{}###macro_win_{}", self.name(), self.id);
        info.frame
            .window(&title)
            .opened(&mut is_open)
            .position([60.0 + (self.id as f32) * 28.0, 260.0], Condition::FirstUseEver)
            .size([470.0, 450.0], Condition::FirstUseEver)
            .build(|| {
                let ui = info.frame;
                let window_size = ui.window_size();
                let content_position = ui.window_content_region_min();
                let full_w = (window_size[0] - content_position[0] * 2.0).max(160.0);

                ui.set_next_item_width(full_w);
                ui.input_text("##macroinput", &mut self.macro_string).read_only(self.run_macro).build();
                if ui.is_item_focused() || ui.is_item_active() {
                    info.keybindings.disable_bindings();
                }

                let mut toggle_run = ui.checkbox(
                    format!("{}##mac_run", tr(lang, "Run Macro", "Запустить макрос")),
                    &mut self.run_macro,
                );
                if keybind_pressed {
                    self.run_macro = !self.run_macro;
                    toggle_run = true;
                }
                ui.same_line();
                if ui.checkbox(
                    format!("{}##mac_rep", tr(lang, "Repeat", "Повтор")),
                    &mut self.repeat_macro,
                ) && self.repeat_macro
                {
                    self.auto_stepping = false;
                }
                ui.same_line();
                if ui.small_button(format!("{}##mac_play", tr(lang, "Play (Auto-Step)", "Выполнить (авто-шаг)"))) {
                    self.start_macro(info, true);
                    toggle_run = false;
                }
                if ui.is_item_hovered() {
                    ui.tooltip_text(tr(
                        lang,
                        "Runs this macro and automatically steps through every frame in one click.",
                        "Применяет макрос и автоматически проматывает все его кадры за один клик.",
                    ));
                }
                ui.same_line();
                if ui.small_button(format!("{}##mac_stop", tr(lang, "Stop", "Стоп"))) {
                    self.stop_macro(info, lang);
                    toggle_run = false;
                }

                if toggle_run {
                    if self.run_macro {
                        self.start_macro(info, false);
                    } else {
                        self.stop_macro(info, lang);
                    }
                }

                // Live status line
                if self.info_is_error {
                    ui.text_colored([0.95, 0.35, 0.35, 1.0], &self.info_text);
                } else if self.run_macro {
                    ui.text_colored([0.38, 0.90, 0.48, 1.0], &self.info_text);
                } else {
                    ui.text_disabled(&self.info_text);
                }

                // Apply macro inputs if armed and frame changed (or freshly started)
                if self.run_macro && self.last_frame != Some(current_frame_num) {
                    if self.input_frames.is_empty() {
                        self.run_macro = false;
                        self.auto_stepping = false;
                        self.info_text = tr(lang, "Macro is empty", "Макрос пуст").to_owned();
                    } else {
                        self.last_frame = Some(current_frame_num);
                        if current_frame_num >= self.start_frame {
                            let rel = current_frame_num - self.start_frame;
                            if self.repeat_macro || rel < self.input_frames.len() {
                                let index = rel % self.input_frames.len();
                                let last_idx = self.input_frames.len().saturating_sub(1);
                                self.info_text = format!(
                                    "{} {}/{}",
                                    tr(lang, "Macro Frame", "Кадр макроса"),
                                    index,
                                    last_idx
                                );
                                for entry in &self.input_frames[index] {
                                    match *entry {
                                        StateChange::Click(idx) => {
                                            if let Some(k) = info.keyboard_state.get_mut(idx) {
                                                k.click();
                                            }
                                        },
                                        StateChange::ChangeTo(idx, state) => {
                                            if let Some(k) = info.keyboard_state.get_mut(idx) {
                                                k.reset_to_state(state);
                                            }
                                        },
                                        StateChange::ReleaseAll => {
                                            for k in info.keyboard_state.iter_mut() {
                                                k.reset_to_state(KeyState::Neutral);
                                            }
                                        },
                                    }
                                }
                            } else {
                                self.run_macro = false;
                                self.auto_stepping = false;
                                self.last_frame = None;
                                self.info_text = format!(
                                    "{} ({}f)",
                                    tr(lang, "Finished", "Готово"),
                                    self.input_frames.len()
                                );
                            }
                        } else {
                            let last_idx = self.input_frames.len().saturating_sub(1);
                            self.info_text = format!(
                                "{} -{}/{}",
                                tr(lang, "Macro Frame", "Кадр макроса"),
                                self.start_frame - current_frame_num,
                                last_idx
                            );
                        }
                    }
                }

                ui.separator();

                let mut apply_preset: Option<(String, bool, bool, bool)> = None; // (code, repeat, start_run, auto_step)

                TabBar::new(format!("##mac_tabs_{}", self.id)).build(ui, || {
                    TabItem::new(format!("{}###mac_tab_presets", tr(lang, "TAS Presets", "Готовые макросы"))).build(
                        ui,
                        || {
                            for &cat in &PresetCategory::ALL {
                                let selected = self.selected_category == cat;
                                if selected {
                                    ui.text_colored([0.45, 0.85, 1.0, 1.0], cat.label(lang));
                                } else if ui.small_button(format!("{}##mcat_{:?}", cat.label(lang), cat)) {
                                    self.selected_category = cat;
                                }
                                if cat != PresetCategory::Utility {
                                    ui.same_line();
                                }
                            }
                            ui.separator();

                            ui.child_window(format!("##mac_pre_list_{}", self.id))
                                .size([0.0, -34.0])
                                .border(false)
                                .build(|| {
                                    for p in BUILTIN_PRESETS.iter().filter(|p| p.category == self.selected_category) {
                                        let pname = if lang == Language::Russian { p.name_ru } else { p.name_en };
                                        let pdesc = if lang == Language::Russian { p.desc_ru } else { p.desc_en };
                                        if ui.small_button(format!("{}##mload_{}", tr(lang, "Load", "Вст."), p.id)) {
                                            apply_preset = Some((p.code.to_owned(), p.repeat, false, false));
                                        }
                                        ui.same_line();
                                        if ui.small_button(format!("{}##mrun_{}", tr(lang, "Run", "Старт"), p.id)) {
                                            apply_preset = Some((p.code.to_owned(), p.repeat, true, false));
                                        }
                                        if !p.repeat {
                                            ui.same_line();
                                            if ui.small_button(format!("{}##mply_{}", tr(lang, "Play", "Шаг"), p.id)) {
                                                apply_preset = Some((p.code.to_owned(), false, true, true));
                                            }
                                        }
                                        ui.same_line();
                                        ui.text(pname);
                                        if ui.is_item_hovered() {
                                            ui.tooltip_text(format!("{}\n\n{}: {}", pdesc, tr(lang, "Code", "Код"), p.code));
                                        }
                                    }
                                });
                        },
                    );

                    TabItem::new(format!("{}###mac_tab_builder", tr(lang, "Builder", "Конструктор"))).build(ui, || {
                        ui.child_window(format!("##mac_bld_scroll_{}", self.id))
                            .size([0.0, -34.0])
                            .border(false)
                            .build(|| {
                                ui.text_colored([0.45, 0.85, 1.0, 1.0], tr(lang, "Jump Builder", "Конструктор прыжка"));
                                ui.set_next_item_width(140.0);
                                let mut j1 = self.builder_j1_hold.min(60);
                                if ui
                                    .slider_config(
                                        format!("{}##mb_j1", tr(lang, "Jump 1 Hold (0 = 1f micro)", "Прыжок 1 (0 = 1f микро)")),
                                        0u32,
                                        60u32,
                                    )
                                    .display_format("%d f")
                                    .build(&mut j1)
                                {
                                    self.builder_j1_hold = j1;
                                }

                                ui.checkbox(
                                    format!("{}##mb_dbl", tr(lang, "Include Double Jump", "Добавить двойной прыжок")),
                                    &mut self.builder_dbl,
                                );
                                if self.builder_dbl {
                                    ui.set_next_item_width(140.0);
                                    let mut d = self.builder_delay.clamp(1, 60);
                                    if ui
                                        .slider_config(
                                            format!("{}##mb_del", tr(lang, "Delay before 2nd Jump", "Пауза до 2-го прыжка")),
                                            1u32,
                                            60u32,
                                        )
                                        .display_format("%d f")
                                        .build(&mut d)
                                    {
                                        self.builder_delay = d;
                                    }
                                    ui.set_next_item_width(140.0);
                                    let mut j2 = self.builder_j2_hold.min(60);
                                    if ui
                                        .slider_config(
                                            format!("{}##mb_j2", tr(lang, "Jump 2 Hold (0 = 1f micro)", "Прыжок 2 (0 = 1f микро)")),
                                            0u32,
                                            60u32,
                                        )
                                        .display_format("%d f")
                                        .build(&mut j2)
                                    {
                                        self.builder_j2_hold = j2;
                                    }
                                }

                                ui.set_next_item_width(170.0);
                                if let Some(_cb) = ui.begin_combo(
                                    format!("{}##mb_dir", tr(lang, "Direction", "Направление")),
                                    self.builder_dir.label(lang),
                                ) {
                                    for d in BuilderDirection::ALL {
                                        if ui
                                            .selectable_config(format!("{}##mb_d_{:?}", d.label(lang), d as u8))
                                            .selected(self.builder_dir == d)
                                            .build()
                                        {
                                            self.builder_dir = d;
                                        }
                                    }
                                }
                                ui.same_line();
                                ui.checkbox(
                                    format!("{}##mb_fire", tr(lang, "+ Rapid Fire (Z)", "+ Выстрел (Z)")),
                                    &mut self.builder_fire,
                                );

                                let j_preview = build_jump_macro(
                                    self.builder_j1_hold,
                                    self.builder_dbl,
                                    self.builder_delay,
                                    self.builder_j2_hold,
                                    self.builder_dir,
                                    self.builder_fire,
                                );
                                if ui.small_button(format!("{}##mb_j_to_ed", tr(lang, "To Editor", "В редактор"))) {
                                    self.macro_string = j_preview.clone();
                                    self.run_macro = false;
                                    self.repeat_macro = false;
                                }
                                ui.same_line();
                                if ui.small_button(format!("{}##mb_j_run", tr(lang, "Play Jump (Auto-Step)", "Выполнить прыжок"))) {
                                    self.macro_string = j_preview;
                                    self.repeat_macro = false;
                                    self.start_macro(info, true);
                                }

                                ui.spacing();
                                ui.separator();
                                ui.text_colored(
                                    [0.45, 0.85, 1.0, 1.0],
                                    tr(lang, "Movement / Burst / Wait Builder", "Конструктор движения / серий / пауз"),
                                );
                                ui.set_next_item_width(220.0);
                                if let Some(_cb) = ui.begin_combo(
                                    format!("{}##mb_act", tr(lang, "Action", "Действие")),
                                    self.builder_action.label(lang),
                                ) {
                                    for a in ActionBuilderKind::ALL {
                                        if ui
                                            .selectable_config(format!("{}##mb_a_{}", a.label(lang), a as u8))
                                            .selected(self.builder_action == a)
                                            .build()
                                        {
                                            self.builder_action = a;
                                        }
                                    }
                                }
                                ui.set_next_item_width(140.0);
                                let mut cnt = self.builder_action_count.clamp(1, 300);
                                if ui
                                    .slider_config(
                                        format!("{}##mb_cnt", tr(lang, "Frames / Shots (N)", "Кадры / Выстрелы (N)")),
                                        1u32,
                                        300u32,
                                    )
                                    .build(&mut cnt)
                                {
                                    self.builder_action_count = cnt;
                                }
                                if self.builder_action == ActionBuilderKind::BurstFire {
                                    ui.set_next_item_width(140.0);
                                    let mut iv = self.builder_action_interval.clamp(1, 30);
                                    if ui
                                        .slider_config(
                                            format!("{}##mb_iv", tr(lang, "Shot Interval (frames)", "Интервал выстрелов")),
                                            1u32,
                                            30u32,
                                        )
                                        .build(&mut iv)
                                    {
                                        self.builder_action_interval = iv;
                                    }
                                }

                                let (a_preview, a_repeat) = build_action_macro(
                                    self.builder_action,
                                    self.builder_action_count,
                                    self.builder_action_interval,
                                );
                                if ui.small_button(format!("{}##mb_a_to_ed", tr(lang, "To Editor", "В редактор"))) {
                                    self.macro_string = a_preview.clone();
                                    self.repeat_macro = a_repeat;
                                    self.run_macro = false;
                                }
                                ui.same_line();
                                if ui.small_button(format!("{}##mb_a_run", tr(lang, "Run / Play", "Запуск / Шаг"))) {
                                    self.macro_string = a_preview;
                                    self.repeat_macro = a_repeat;
                                    self.start_macro(info, !a_repeat);
                                }
                            });
                    });

                    TabItem::new(format!("{}###mac_tab_custom", tr(lang, "My Macros", "Мои макросы"))).build(ui, || {
                        ui.set_next_item_width(210.0);
                        ui.input_text("##mac_custom_name", &mut self.custom_name_buf).build();
                        if ui.is_item_focused() || ui.is_item_active() {
                            info.keybindings.disable_bindings();
                        }
                        ui.same_line();
                        if ui.small_button(format!("{}##mac_save_cur", tr(lang, "Save Current", "Сохранить текущий"))) {
                            let name = sanitize_macro_line(&self.custom_name_buf);
                            let code = sanitize_macro_line(&self.macro_string);
                            if !name.is_empty() && !code.is_empty() {
                                if let Some(existing) = self.custom_macros.iter_mut().find(|m| m.name == name) {
                                    existing.code = code;
                                    existing.repeat = self.repeat_macro;
                                } else {
                                    self.custom_macros.push(SavedCustomMacro {
                                        name,
                                        code,
                                        repeat: self.repeat_macro,
                                    });
                                }
                                self.save_custom_macros();
                            }
                        }
                        ui.separator();

                        ui.child_window(format!("##mac_custom_list_{}", self.id))
                            .size([0.0, -34.0])
                            .border(false)
                            .build(|| {
                                if self.custom_macros.is_empty() {
                                    ui.text_disabled(tr(
                                        lang,
                                        "No saved macros yet. Enter a name above and click Save Current.",
                                        "Пока нет сохранённых макросов. Введите имя выше и нажмите «Сохранить текущий».",
                                    ));
                                } else {
                                    let mut del_idx: Option<usize> = None;
                                    for (idx, m) in self.custom_macros.iter().enumerate() {
                                        if ui.small_button(format!("{}##cl_{}", tr(lang, "Load", "Вст."), idx)) {
                                            apply_preset = Some((m.code.clone(), m.repeat, false, false));
                                        }
                                        ui.same_line();
                                        if ui.small_button(format!("{}##cr_{}", tr(lang, "Run", "Старт"), idx)) {
                                            apply_preset = Some((m.code.clone(), m.repeat, true, false));
                                        }
                                        if !m.repeat {
                                            ui.same_line();
                                            if ui.small_button(format!("{}##cp_{}", tr(lang, "Play", "Шаг"), idx)) {
                                                apply_preset = Some((m.code.clone(), false, true, true));
                                            }
                                        }
                                        ui.same_line();
                                        if ui.small_button(format!("X##cd_{}", idx)) {
                                            del_idx = Some(idx);
                                        }
                                        ui.same_line();
                                        ui.text(&m.name);
                                        if ui.is_item_hovered() {
                                            ui.tooltip_text(&m.code);
                                        }
                                    }
                                    if let Some(idx) = del_idx {
                                        self.custom_macros.remove(idx);
                                        self.save_custom_macros();
                                    }
                                }
                            });
                    });
                });

                if let Some((code, rep, start_now, auto_step)) = apply_preset {
                    self.macro_string = code;
                    self.repeat_macro = rep;
                    if start_now {
                        self.start_macro(info, auto_step);
                    } else {
                        self.run_macro = false;
                        self.auto_stepping = false;
                    }
                }

                if CollapsingHeader::new(format!("{}###mac_help", tr(lang, "Syntax Help", "Справка по синтаксису")))
                    .build(ui)
                {
                    ui.text_wrapped(tr(
                        lang,
                        "Keys: LeftShift/Jump, Z/Shoot, R/Restart, Left, Right, Up, Down, Enter, AllKeys(N).\n\
                         States: (P) press, (H) hold, (N) release/neutral, (PR) 1f tap, (R) cactus, (RP) release+press, (T) tap every frame.\n\
                         Flow: ',' multiple keys per frame, '>' next frame, '>N' wait N frames, '[...]*N' repeat block.",
                        "Клавиши: LeftShift/Jump, Z/Shoot, R/Restart, Left, Right, Up, Down, Enter, AllKeys(N).\n\
                         Состояния: (P) нажать, (H) держать, (N) отпустить, (PR) микротап 1f, (R) cactus, (RP) отпустить+нажать, (T) тап каждый кадр.\n\
                         Поток: ',' несколько клавиш в кадре, '>' след. кадр, '>N' ждать N кадров, '[...]*N' повтор блока.",
                    ));
                }
            });
        self.is_open = is_open;
    }
}

fn sanitize_macro_line(s: &str) -> String {
    s.replace(['\0', '\r', '\n'], " ").trim().to_owned()
}

pub fn load_custom_macros_from_file(path: &Path) -> Vec<SavedCustomMacro> {
    let mut out = Vec::new();
    let Ok(ini) = ini::Ini::load_from_file(path) else {
        return out;
    };
    for (sec_name, sec) in ini.iter() {
        let Some(name_key) = sec_name else {
            continue;
        };
        if !name_key.starts_with("macro_") {
            continue;
        }
        let name = sec.get("name").map(sanitize_macro_line).unwrap_or_default();
        let code = sec.get("code").map(sanitize_macro_line).unwrap_or_default();
        let repeat = sec
            .get("repeat")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if !name.is_empty() && !code.is_empty() {
            out.push(SavedCustomMacro { name, code, repeat });
        }
    }
    out
}

pub fn save_custom_macros_to_file(path: &Path, macros: &[SavedCustomMacro]) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut ini = ini::Ini::new();
    for (idx, m) in macros.iter().enumerate() {
        let sec_name = format!("macro_{}", idx);
        ini.with_section(Some(sec_name))
            .set("name", sanitize_macro_line(&m.name))
            .set("code", sanitize_macro_line(&m.code))
            .set("repeat", if m.repeat { "1" } else { "0" });
    }
    let _ = ini.write_to_file(path);
}

fn expand_repeat_groups(input: &str, depth: usize) -> Result<String, String> {
    if depth > MAX_GROUP_DEPTH {
        return Err("Nested repeat groups exceed max depth".to_owned());
    }
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        match chars[i] {
            '[' => {
                let start = i + 1;
                let mut lvl = 1usize;
                let mut j = start;
                while j < chars.len() && lvl > 0 {
                    if chars[j] == '[' {
                        lvl += 1;
                    } else if chars[j] == ']' {
                        lvl -= 1;
                    }
                    j += 1;
                }
                if lvl != 0 {
                    return Err("Unclosed '[' group".to_owned());
                }
                let inner: String = chars[start..(j - 1)].iter().collect();
                let expanded_inner = expand_repeat_groups(&inner, depth + 1)?;

                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j >= chars.len() || chars[j] != '*' {
                    return Err("Expected '*N' after ']'".to_owned());
                }
                j += 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                let num_start = j;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if num_start == j {
                    return Err("Expected repeat count after '*'".to_owned());
                }
                let count_str: String = chars[num_start..j].iter().collect();
                let count = count_str
                    .parse::<usize>()
                    .map_err(|_| format!("Invalid repeat count '{}'", count_str))?;
                if out.len().saturating_add(expanded_inner.len().saturating_mul(count)) > MAX_EXPANDED_CHARS {
                    return Err("Expanded macro exceeds maximum size".to_owned());
                }
                for _ in 0..count {
                    out.push_str(&expanded_inner);
                    if !expanded_inner.ends_with(char::is_whitespace) {
                        out.push(' ');
                    }
                }
                i = j;
            },
            ']' => return Err("Unmatched ']'".to_owned()),
            ch => {
                out.push(ch);
                i += 1;
            },
        }
    }
    Ok(out)
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum TargetKind {
    Key(usize),
    AllKeys,
}

#[derive(Eq, PartialEq)]
enum Token {
    Key(String),
    PreviousKey,
    Modifier(String),
    KeySeparator,
    NextFrame(usize),
}

fn tokenize_macro(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        match ch {
            '.' => {
                chars.next();
                tokens.push(Token::PreviousKey);
            },
            ',' => {
                chars.next();
                tokens.push(Token::KeySeparator);
            },
            '>' => {
                chars.next();
                let mut num = String::new();
                while let Some(&d) = chars.peek() {
                    if d.is_ascii_digit() {
                        num.push(d);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let count = if num.is_empty() {
                    1
                } else {
                    num.parse::<usize>()
                        .map_err(|_| format!("Invalid frame count '>{}'", num))?
                };
                if count > MAX_MACRO_FRAMES {
                    return Err(format!("Frame jump >{} is too large", count));
                }
                tokens.push(Token::NextFrame(count));
            },
            '(' => {
                chars.next();
                let mut m = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == ')' {
                        closed = true;
                        break;
                    }
                    if !c.is_whitespace() {
                        m.push(c.to_ascii_uppercase());
                    }
                }
                if !closed || m.is_empty() {
                    return Err("Unclosed or empty '()' modifier".to_owned());
                }
                tokens.push(Token::Modifier(m));
            },
            c if c.is_alphanumeric() || c == '_' => {
                let mut ident = String::new();
                while let Some(&nc) = chars.peek() {
                    if nc.is_alphanumeric() || nc == '_' {
                        ident.push(nc);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Key(ident));
            },
            other => return Err(format!("Unexpected character '{}'", other)),
        }
    }

    Ok(tokens)
}

pub(crate) fn parse_macro_frames(raw_input: &str) -> Result<Vec<Vec<StateChange>>, String> {
    let expanded = expand_repeat_groups(raw_input, 0)?;
    let tokens = tokenize_macro(&expanded)?;
    let mut input_frames: Vec<Vec<StateChange>> = Vec::new();
    let mut last_target: Option<TargetKind> = None;
    let mut changes: Vec<StateChange> = Vec::new();
    let mut current_change: Option<StateChange> = None;

    for tok in tokens {
        match tok {
            Token::Key(name) => {
                if current_change.is_some() {
                    return Err(format!("Unexpected key '{}' (expected ',' or '>')", name));
                }
                if name.eq_ignore_ascii_case("AllKeys") || name.eq_ignore_ascii_case("All") {
                    last_target = Some(TargetKind::AllKeys);
                    current_change = Some(StateChange::ReleaseAll);
                } else if let Some(btn) = Button::try_from_str(&name) {
                    let code = btn as usize;
                    last_target = Some(TargetKind::Key(code));
                    current_change = Some(StateChange::Click(code));
                } else {
                    return Err(format!("Unknown button '{}'", name));
                }
            },
            Token::PreviousKey => {
                if current_change.is_some() {
                    return Err("Unexpected '.'".to_owned());
                }
                match last_target {
                    Some(TargetKind::Key(code)) => current_change = Some(StateChange::Click(code)),
                    Some(TargetKind::AllKeys) => current_change = Some(StateChange::ReleaseAll),
                    None => return Err("Cannot use '.' before defining a button".to_owned()),
                }
            },
            Token::Modifier(mod_str) => {
                let target = match (current_change, last_target) {
                    (Some(StateChange::Click(_)), Some(TargetKind::Key(code))) => TargetKind::Key(code),
                    (Some(StateChange::ReleaseAll), Some(TargetKind::AllKeys)) => TargetKind::AllKeys,
                    _ => return Err(format!("Unexpected modifier '({})'", mod_str)),
                };
                match target {
                    TargetKind::AllKeys => {
                        if mod_str == "N" {
                            current_change = Some(StateChange::ReleaseAll);
                        } else {
                            return Err(format!("AllKeys only supports (N), got '({})'", mod_str));
                        }
                    },
                    TargetKind::Key(code) => {
                        let ks = match mod_str.as_str() {
                            "N" => KeyState::Neutral,
                            "R" => KeyState::NeutralWillCactus,
                            "RP" => KeyState::HeldWillDouble,
                            "RPR" => KeyState::HeldWillTriple,
                            "H" => KeyState::Held,
                            "P" => KeyState::NeutralWillPress,
                            "PR" => KeyState::NeutralWillDouble,
                            "PRP" => KeyState::NeutralWillTriple,
                            "T" | "TAP" => KeyState::NeutralDoubleEveryFrame,
                            _ => return Err(format!("Unknown modifier '({})'", mod_str)),
                        };
                        current_change = Some(StateChange::ChangeTo(code, ks));
                    },
                }
            },
            Token::KeySeparator => {
                let Some(ch) = current_change.take() else {
                    return Err("Unexpected ','".to_owned());
                };
                changes.push(ch);
            },
            Token::NextFrame(count) => {
                if let Some(ch) = current_change.take() {
                    changes.push(ch);
                }
                if count == 0 {
                    continue;
                }
                if input_frames.len().saturating_add(count) > MAX_MACRO_FRAMES {
                    return Err("Macro exceeds maximum frame limit".to_owned());
                }
                input_frames.push(std::mem::take(&mut changes));
                for _ in 1..count {
                    input_frames.push(Vec::new());
                }
            },
        }
    }

    if let Some(ch) = current_change.take() {
        changes.push(ch);
    }
    if !changes.is_empty() || input_frames.is_empty() {
        if input_frames.len().saturating_add(1) > MAX_MACRO_FRAMES {
            return Err("Macro exceeds maximum frame limit".to_owned());
        }
        input_frames.push(changes);
    }

    Ok(input_frames)
}

impl Button {
    pub fn try_from_str(value: &str) -> Option<Button> {
        let exact = match value {
            "MouseLeft" => Some(Self::MouseLeft),
            "MouseRight" => Some(Self::MouseRight),
            "MouseMiddle" => Some(Self::MouseMiddle),
            "MouseX1" => Some(Self::MouseX1),
            "MouseX2" => Some(Self::MouseX2),
            "Backspace" => Some(Self::Backspace),
            "Tab" => Some(Self::Tab),
            "Clear" => Some(Self::Clear),
            "Return" => Some(Self::Return),
            "Shift" => Some(Self::Shift),
            "Control" => Some(Self::Control),
            "Alt" => Some(Self::Alt),
            "Pause" => Some(Self::Pause),
            "CapsLock" => Some(Self::CapsLock),
            "ImeKanaOrHangul" => Some(Self::ImeKanaOrHangul),
            "ImeOn" => Some(Self::ImeOn),
            "ImeJunja" => Some(Self::ImeJunja),
            "ImeFinal" => Some(Self::ImeFinal),
            "ImeHanjaOrKanji" => Some(Self::ImeHanjaOrKanji),
            "ImeOff" => Some(Self::ImeOff),
            "Escape" => Some(Self::Escape),
            "ImeConvert" => Some(Self::ImeConvert),
            "ImeNonConvert" => Some(Self::ImeNonConvert),
            "ImeAccept" => Some(Self::ImeAccept),
            "ImeModeChangeRequest" => Some(Self::ImeModeChangeRequest),
            "Space" => Some(Self::Space),
            "PageUp" => Some(Self::PageUp),
            "PageDown" => Some(Self::PageDown),
            "End" => Some(Self::End),
            "Home" => Some(Self::Home),
            "LeftArrow" => Some(Self::LeftArrow),
            "UpArrow" => Some(Self::UpArrow),
            "RightArrow" => Some(Self::RightArrow),
            "DownArrow" => Some(Self::DownArrow),
            "Select" => Some(Self::Select),
            "Print" => Some(Self::Print),
            "Execute" => Some(Self::Execute),
            "PrintScreen" => Some(Self::PrintScreen),
            "Insert" => Some(Self::Insert),
            "Delete" => Some(Self::Delete),
            "Help" => Some(Self::Help),
            "Alpha0" => Some(Self::Alpha0),
            "Alpha1" => Some(Self::Alpha1),
            "Alpha2" => Some(Self::Alpha2),
            "Alpha3" => Some(Self::Alpha3),
            "Alpha4" => Some(Self::Alpha4),
            "Alpha5" => Some(Self::Alpha5),
            "Alpha6" => Some(Self::Alpha6),
            "Alpha7" => Some(Self::Alpha7),
            "Alpha8" => Some(Self::Alpha8),
            "Alpha9" => Some(Self::Alpha9),
            "A" => Some(Self::A),
            "B" => Some(Self::B),
            "C" => Some(Self::C),
            "D" => Some(Self::D),
            "E" => Some(Self::E),
            "F" => Some(Self::F),
            "G" => Some(Self::G),
            "H" => Some(Self::H),
            "I" => Some(Self::I),
            "J" => Some(Self::J),
            "K" => Some(Self::K),
            "L" => Some(Self::L),
            "M" => Some(Self::M),
            "N" => Some(Self::N),
            "O" => Some(Self::O),
            "P" => Some(Self::P),
            "Q" => Some(Self::Q),
            "R" => Some(Self::R),
            "S" => Some(Self::S),
            "T" => Some(Self::T),
            "U" => Some(Self::U),
            "V" => Some(Self::V),
            "W" => Some(Self::W),
            "X" => Some(Self::X),
            "Y" => Some(Self::Y),
            "Z" => Some(Self::Z),
            "LeftWindows" => Some(Self::LeftWindows),
            "RightWindows" => Some(Self::RightWindows),
            "Applications" => Some(Self::Applications),
            "Sleep" => Some(Self::Sleep),
            "Keypad0" => Some(Self::Keypad0),
            "Keypad1" => Some(Self::Keypad1),
            "Keypad2" => Some(Self::Keypad2),
            "Keypad3" => Some(Self::Keypad3),
            "Keypad4" => Some(Self::Keypad4),
            "Keypad5" => Some(Self::Keypad5),
            "Keypad6" => Some(Self::Keypad6),
            "Keypad7" => Some(Self::Keypad7),
            "Keypad8" => Some(Self::Keypad8),
            "Keypad9" => Some(Self::Keypad9),
            "KeypadMultiply" => Some(Self::KeypadMultiply),
            "KeypadAdd" => Some(Self::KeypadAdd),
            "KeypadSeparator" => Some(Self::KeypadSeparator),
            "KeypadSubtract" => Some(Self::KeypadSubtract),
            "KeypadDecimal" => Some(Self::KeypadDecimal),
            "KeypadDivide" => Some(Self::KeypadDivide),
            "F1" => Some(Self::F1),
            "F2" => Some(Self::F2),
            "F3" => Some(Self::F3),
            "F4" => Some(Self::F4),
            "F5" => Some(Self::F5),
            "F6" => Some(Self::F6),
            "F7" => Some(Self::F7),
            "F8" => Some(Self::F8),
            "F9" => Some(Self::F9),
            "F10" => Some(Self::F10),
            "F11" => Some(Self::F11),
            "F12" => Some(Self::F12),
            "F13" => Some(Self::F13),
            "F14" => Some(Self::F14),
            "F15" => Some(Self::F15),
            "F16" => Some(Self::F16),
            "F17" => Some(Self::F17),
            "F18" => Some(Self::F18),
            "F19" => Some(Self::F19),
            "F20" => Some(Self::F20),
            "F21" => Some(Self::F21),
            "F22" => Some(Self::F22),
            "F23" => Some(Self::F23),
            "F24" => Some(Self::F24),
            "NumLock" => Some(Self::NumLock),
            "ScrollLock" => Some(Self::ScrollLock),
            "LeftShift" => Some(Self::LeftShift),
            "RightShift" => Some(Self::RightShift),
            "LeftControl" => Some(Self::LeftControl),
            "RightControl" => Some(Self::RightControl),
            "LeftAlt" => Some(Self::LeftAlt),
            "RightAlt" => Some(Self::RightAlt),
            "BrowserBack" => Some(Self::BrowserBack),
            "BrowserForward" => Some(Self::BrowserForward),
            "BrowserRefresh" => Some(Self::BrowserRefresh),
            "BrowserStop" => Some(Self::BrowserStop),
            "BrowserSearch" => Some(Self::BrowserSearch),
            "BrowserFavourites" => Some(Self::BrowserFavourites),
            "BrowserHome" => Some(Self::BrowserHome),
            "MediaVolumeDown" => Some(Self::MediaVolumeDown),
            "MediaVolumeMute" => Some(Self::MediaVolumeMute),
            "MediaVolumeUp" => Some(Self::MediaVolumeUp),
            "MediaNextTrack" => Some(Self::MediaNextTrack),
            "MediaPreviousTrack" => Some(Self::MediaPreviousTrack),
            "MediaStop" => Some(Self::MediaStop),
            "MediaPlayPause" => Some(Self::MediaPlayPause),
            "LaunchMail" => Some(Self::LaunchMail),
            "LaunchMedia" => Some(Self::LaunchMedia),
            "LaunchApp1" => Some(Self::LaunchApp1),
            "LaunchApp2" => Some(Self::LaunchApp2),
            "Oem1" => Some(Self::Oem1),
            "OemPlus" => Some(Self::OemPlus),
            "OemComma" => Some(Self::OemComma),
            "OemMinus" => Some(Self::OemMinus),
            "OemPeriod" => Some(Self::OemPeriod),
            "Oem2" => Some(Self::Oem2),
            "Oem3" => Some(Self::Oem3),
            "GamepadA" => Some(Self::GamepadA),
            "GamepadB" => Some(Self::GamepadB),
            "GamepadX" => Some(Self::GamepadX),
            "GamepadY" => Some(Self::GamepadY),
            "GamepadR1" => Some(Self::GamepadR1),
            "GamepadL1" => Some(Self::GamepadL1),
            "GamepadL2" => Some(Self::GamepadL2),
            "GamepadR2" => Some(Self::GamepadR2),
            "GamepadDpadUp" => Some(Self::GamepadDpadUp),
            "GamepadDpadDown" => Some(Self::GamepadDpadDown),
            "GamepadDpadLeft" => Some(Self::GamepadDpadLeft),
            "GamepadDpadRight" => Some(Self::GamepadDpadRight),
            "GamepadMenu" => Some(Self::GamepadMenu),
            "GamepadView" => Some(Self::GamepadView),
            "GamepadL3" => Some(Self::GamepadL3),
            "GamepadR3" => Some(Self::GamepadR3),
            "GamepadLUp" => Some(Self::GamepadLUp),
            "GamepadLDown" => Some(Self::GamepadLDown),
            "GamepadLRight" => Some(Self::GamepadLRight),
            "GamepadLLeft" => Some(Self::GamepadLLeft),
            "GamepadRUp" => Some(Self::GamepadRUp),
            "GamepadRDown" => Some(Self::GamepadRDown),
            "GamepadRRight" => Some(Self::GamepadRRight),
            "GamepadRLeft" => Some(Self::GamepadRLeft),
            "Oem4" => Some(Self::Oem4),
            "Oem5" => Some(Self::Oem5),
            "Oem6" => Some(Self::Oem6),
            "Oem7" => Some(Self::Oem7),
            "Oem8" => Some(Self::Oem8),
            "OemAx" => Some(Self::OemAx),
            "Oem102" => Some(Self::Oem102),
            "IcoHelp" => Some(Self::IcoHelp),
            "Ico00" => Some(Self::Ico00),
            "ImeProcess" => Some(Self::ImeProcess),
            "IcoClear" => Some(Self::IcoClear),
            "OemReset" => Some(Self::OemReset),
            "OemJump" => Some(Self::OemJump),
            "OemPa1" => Some(Self::OemPa1),
            "OemPa2" => Some(Self::OemPa2),
            "OemPa3" => Some(Self::OemPa3),
            "OemWsCtrl" => Some(Self::OemWsCtrl),
            "OemCuSel" => Some(Self::OemCuSel),
            "OemAttn" => Some(Self::OemAttn),
            "OemFinish" => Some(Self::OemFinish),
            "OemCopy" => Some(Self::OemCopy),
            "OemAuto" => Some(Self::OemAuto),
            "OemEnlw" => Some(Self::OemEnlw),
            "OemBackTab" => Some(Self::OemBackTab),
            "Attn" => Some(Self::Attn),
            "CrSel" => Some(Self::CrSel),
            "ExSel" => Some(Self::ExSel),
            "EraseEof" => Some(Self::EraseEof),
            "MediaPlay" => Some(Self::MediaPlay),
            "Zoom" => Some(Self::Zoom),
            "Pa1" => Some(Self::Pa1),
            "OemClear" => Some(Self::OemClear),
            _ => None,
        };
        if exact.is_some() {
            return exact;
        }

        match value.to_ascii_lowercase().as_str() {
            "left" | "leftarrow" => Some(Self::LeftArrow),
            "right" | "rightarrow" => Some(Self::RightArrow),
            "up" | "uparrow" => Some(Self::UpArrow),
            "down" | "downarrow" => Some(Self::DownArrow),
            "lshift" | "leftshift" | "jump" => Some(Self::LeftShift),
            "rshift" | "rightshift" => Some(Self::RightShift),
            "shift" => Some(Self::Shift),
            "lctrl" | "ctrl" | "leftcontrol" | "control" => Some(Self::LeftControl),
            "rctrl" | "rightcontrol" => Some(Self::RightControl),
            "lalt" | "leftalt" | "alt" => Some(Self::LeftAlt),
            "ralt" | "rightalt" => Some(Self::RightAlt),
            "enter" | "return" => Some(Self::Return),
            "esc" | "escape" => Some(Self::Escape),
            "del" | "delete" => Some(Self::Delete),
            "bksp" | "backspace" => Some(Self::Backspace),
            "space" => Some(Self::Space),
            "tab" => Some(Self::Tab),
            "shoot" | "z" => Some(Self::Z),
            "restart" | "r" => Some(Self::R),
            "a" => Some(Self::A),
            "b" => Some(Self::B),
            "c" => Some(Self::C),
            "d" => Some(Self::D),
            "e" => Some(Self::E),
            "f" => Some(Self::F),
            "g" => Some(Self::G),
            "h" => Some(Self::H),
            "i" => Some(Self::I),
            "j" => Some(Self::J),
            "k" => Some(Self::K),
            "l" => Some(Self::L),
            "m" => Some(Self::M),
            "n" => Some(Self::N),
            "o" => Some(Self::O),
            "p" => Some(Self::P),
            "q" => Some(Self::Q),
            "s" => Some(Self::S),
            "t" => Some(Self::T),
            "u" => Some(Self::U),
            "v" => Some(Self::V),
            "w" => Some(Self::W),
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "0" => Some(Self::Alpha0),
            "1" => Some(Self::Alpha1),
            "2" => Some(Self::Alpha2),
            "3" => Some(Self::Alpha3),
            "4" => Some(Self::Alpha4),
            "5" => Some(Self::Alpha5),
            "6" => Some(Self::Alpha6),
            "7" => Some(Self::Alpha7),
            "8" => Some(Self::Alpha8),
            "9" => Some(Self::Alpha9),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn all_builtin_presets_parse_cleanly() {
        assert!(BUILTIN_PRESETS.len() >= 20);
        for preset in BUILTIN_PRESETS {
            let frames = parse_macro_frames(preset.code)
                .unwrap_or_else(|e| panic!("Preset '{}' ('{}') failed to parse: {}", preset.id, preset.code, e));
            assert!(!frames.is_empty(), "Preset '{}' produced 0 frames", preset.id);
        }
    }

    #[test]
    fn parser_supports_whitespace_modifiers_wait_shorthand_groups_aliases_and_allkeys() {
        // Legacy syntax compatibility
        let legacy = parse_macro_frames("LeftArrow(P),Z(PR)>RightArrow(H)>.").unwrap();
        assert_eq!(legacy.len(), 3);
        assert_eq!(legacy[0].len(), 2);

        // (N) and (H) previously rejected by tokenizer now work properly
        let nh = parse_macro_frames("LeftShift(P) >5 LeftShift(N), Right(H)").unwrap();
        assert_eq!(nh.len(), 6);
        assert_eq!(nh[0], vec![StateChange::ChangeTo(Button::LeftShift as usize, KeyState::NeutralWillPress)]);
        assert!(nh[1].is_empty() && nh[4].is_empty());
        assert_eq!(
            nh[5],
            vec![
                StateChange::ChangeTo(Button::LeftShift as usize, KeyState::Neutral),
                StateChange::ChangeTo(Button::RightArrow as usize, KeyState::Held),
            ]
        );

        // (T) / (TAP), AllKeys(N), aliases, and group repeat
        let grp = parse_macro_frames("[Z(PR)>]*4 Jump(T)>AllKeys(N)").unwrap();
        assert_eq!(grp.len(), 6);
        assert_eq!(grp[4], vec![StateChange::ChangeTo(Button::LeftShift as usize, KeyState::NeutralDoubleEveryFrame)]);
        assert_eq!(grp[5], vec![StateChange::ReleaseAll]);

        // Error safety on malformed brackets
        assert!(parse_macro_frames("[Z(PR)").is_err());
        assert!(parse_macro_frames("[Z(PR)]*999999").is_err());
        assert!(parse_macro_frames("AllKeys(H)").is_err());
    }

    #[test]
    fn parametric_builders_generate_valid_macros() {
        let single_micro = build_jump_macro(0, false, 10, 0, BuilderDirection::KeepCurrent, false);
        assert_eq!(parse_macro_frames(&single_micro).unwrap().len(), 2);

        let dbl = build_jump_macro(12, true, 5, 8, BuilderDirection::HoldRight, true);
        let dbl_frames = parse_macro_frames(&dbl).unwrap();
        assert_eq!(dbl_frames.len(), 26);

        for kind in ActionBuilderKind::ALL {
            let (code, _rep) = build_action_macro(kind, 5, 2);
            let parsed = parse_macro_frames(&code).unwrap();
            assert!(!parsed.is_empty(), "Builder action {:?} failed", kind);
        }
    }

    #[test]
    fn custom_macro_store_ini_roundtrip() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_mac_{}", nanos));
        let path = dir.join("tas_macros.ini");

        let items = vec![
            SavedCustomMacro {
                name: "Boss Phase 1".to_owned(),
                code: "Right(H),Z(T)>12 AllKeys(N)".to_owned(),
                repeat: false,
            },
            SavedCustomMacro {
                name: "Auto Mash".to_owned(),
                code: "Z(PR)".to_owned(),
                repeat: true,
            },
        ];
        save_custom_macros_to_file(&path, &items);
        let loaded = load_custom_macros_from_file(&path);
        assert_eq!(loaded, items);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

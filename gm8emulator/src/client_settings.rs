use crate::{
    client_settings::theme_helpers::*,
    discord_rpc::{sanitize_setting_text, DiscordRpcSettings, RpcStatus},
    types::Colour,
};
use imgui::{CollapsingHeader, StyleColor};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Language {
    #[default]
    English,
    Russian,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::Russian];

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Russian => "ru",
        }
    }

    pub fn from_code(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "ru" | "rus" | "russian" => Self::Russian,
            _ => Self::English,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Russian => "Русский",
        }
    }
}

#[inline]
pub fn tr<'a>(lang: Language, en: &'a str, ru: &'a str) -> &'a str {
    match lang {
        Language::English => en,
        Language::Russian => ru,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ThemePreset {
    #[default]
    DarkDefault,
    MidnightNeon,
    ClassicGray,
    LightClean,
    HighContrast,
    Custom,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 6] = [
        ThemePreset::DarkDefault,
        ThemePreset::MidnightNeon,
        ThemePreset::ClassicGray,
        ThemePreset::LightClean,
        ThemePreset::HighContrast,
        ThemePreset::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::DarkDefault => "dark_default",
            Self::MidnightNeon => "midnight_neon",
            Self::ClassicGray => "classic_gray",
            Self::LightClean => "light_clean",
            Self::HighContrast => "high_contrast",
            Self::Custom => "custom",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "midnight_neon" => Self::MidnightNeon,
            "classic_gray" => Self::ClassicGray,
            "light_clean" => Self::LightClean,
            "high_contrast" => Self::HighContrast,
            "custom" => Self::Custom,
            _ => Self::DarkDefault,
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        match self {
            Self::DarkDefault => tr(lang, "Dark Slate (Default)", "Тёмный грифель (по умолч.)"),
            Self::MidnightNeon => tr(lang, "Midnight Neon", "Полуночный неон"),
            Self::ClassicGray => tr(lang, "Classic Studio Gray", "Классический серый"),
            Self::LightClean => tr(lang, "Light Clean", "Светлая тема"),
            Self::HighContrast => tr(lang, "High Contrast", "Высокий контраст"),
            Self::Custom => tr(lang, "Custom Theme", "Своя тема"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ThemePalette {
    pub window_bg: [f32; 4],
    pub child_bg: [f32; 4],
    pub popup_bg: [f32; 4],
    pub border: [f32; 4],
    pub frame_bg: [f32; 4],
    pub frame_bg_hovered: [f32; 4],
    pub frame_bg_active: [f32; 4],
    pub title_bg: [f32; 4],
    pub title_bg_active: [f32; 4],
    pub button: [f32; 4],
    pub button_hovered: [f32; 4],
    pub button_active: [f32; 4],
    pub header: [f32; 4],
    pub tab: [f32; 4],
    pub tab_active: [f32; 4],
    pub accent: [f32; 4],
    pub text: [f32; 4],
    pub text_disabled: [f32; 4],
    pub grid_good: [f32; 3],
    pub clear_good: [f32; 3],
    pub grid_bad: [f32; 3],
    pub clear_bad: [f32; 3],
    pub rounding: f32,
}

impl Default for ThemePalette {
    fn default() -> Self {
        Self::for_preset(ThemePreset::DarkDefault)
    }
}

impl ThemePalette {
    pub fn for_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::DarkDefault | ThemePreset::Custom => Self {
                window_bg: [0.09, 0.10, 0.13, 0.96],
                child_bg: [0.12, 0.13, 0.17, 1.0],
                popup_bg: [0.10, 0.11, 0.15, 0.98],
                border: [0.25, 0.28, 0.36, 0.65],
                frame_bg: [0.16, 0.18, 0.23, 1.0],
                frame_bg_hovered: [0.22, 0.25, 0.32, 1.0],
                frame_bg_active: [0.26, 0.30, 0.39, 1.0],
                title_bg: [0.07, 0.08, 0.11, 1.0],
                title_bg_active: [0.13, 0.22, 0.33, 1.0],
                button: [0.20, 0.38, 0.56, 1.0],
                button_hovered: [0.26, 0.48, 0.70, 1.0],
                button_active: [0.16, 0.32, 0.48, 1.0],
                header: [0.20, 0.38, 0.56, 0.75],
                tab: [0.15, 0.18, 0.24, 1.0],
                tab_active: [0.20, 0.38, 0.58, 1.0],
                accent: [0.32, 0.64, 0.92, 1.0],
                text: [0.95, 0.96, 0.98, 1.0],
                text_disabled: [0.55, 0.58, 0.65, 1.0],
                grid_good: [0.25, 0.625, 0.3867],
                clear_good: [0.0196, 0.1059, 0.06275],
                grid_bad: [0.75, 0.3594, 0.0],
                clear_bad: [0.0781, 0.0469, 0.0352],
                rounding: 4.0,
            },
            ThemePreset::MidnightNeon => Self {
                window_bg: [0.05, 0.06, 0.10, 0.97],
                child_bg: [0.08, 0.09, 0.15, 1.0],
                popup_bg: [0.07, 0.08, 0.13, 0.98],
                border: [0.28, 0.36, 0.78, 0.55],
                frame_bg: [0.12, 0.13, 0.22, 1.0],
                frame_bg_hovered: [0.18, 0.20, 0.34, 1.0],
                frame_bg_active: [0.24, 0.26, 0.44, 1.0],
                title_bg: [0.05, 0.05, 0.09, 1.0],
                title_bg_active: [0.18, 0.14, 0.40, 1.0],
                button: [0.34, 0.22, 0.62, 0.92],
                button_hovered: [0.16, 0.66, 0.76, 0.95],
                button_active: [0.46, 0.28, 0.78, 1.0],
                header: [0.28, 0.20, 0.54, 0.78],
                tab: [0.12, 0.13, 0.23, 1.0],
                tab_active: [0.28, 0.22, 0.56, 1.0],
                accent: [0.18, 0.88, 0.92, 1.0],
                text: [0.92, 0.97, 1.0, 1.0],
                text_disabled: [0.48, 0.54, 0.68, 1.0],
                grid_good: [0.16, 0.72, 0.82],
                clear_good: [0.03, 0.04, 0.10],
                grid_bad: [0.88, 0.28, 0.54],
                clear_bad: [0.11, 0.03, 0.07],
                rounding: 5.0,
            },
            ThemePreset::ClassicGray => Self {
                window_bg: [0.14, 0.14, 0.15, 0.96],
                child_bg: [0.17, 0.17, 0.18, 1.0],
                popup_bg: [0.15, 0.15, 0.16, 0.98],
                border: [0.38, 0.38, 0.40, 0.60],
                frame_bg: [0.23, 0.23, 0.24, 1.0],
                frame_bg_hovered: [0.30, 0.30, 0.32, 1.0],
                frame_bg_active: [0.36, 0.36, 0.38, 1.0],
                title_bg: [0.11, 0.11, 0.12, 1.0],
                title_bg_active: [0.22, 0.22, 0.24, 1.0],
                button: [0.28, 0.29, 0.31, 1.0],
                button_hovered: [0.36, 0.38, 0.41, 1.0],
                button_active: [0.22, 0.23, 0.25, 1.0],
                header: [0.30, 0.31, 0.33, 0.80],
                tab: [0.21, 0.21, 0.23, 1.0],
                tab_active: [0.32, 0.33, 0.36, 1.0],
                accent: [0.76, 0.76, 0.78, 1.0],
                text: [0.94, 0.94, 0.94, 1.0],
                text_disabled: [0.56, 0.56, 0.58, 1.0],
                grid_good: [0.36, 0.58, 0.44],
                clear_good: [0.06, 0.07, 0.08],
                grid_bad: [0.72, 0.38, 0.16],
                clear_bad: [0.10, 0.06, 0.05],
                rounding: 2.0,
            },
            ThemePreset::LightClean => Self {
                window_bg: [0.93, 0.94, 0.96, 0.98],
                child_bg: [0.89, 0.91, 0.94, 1.0],
                popup_bg: [0.96, 0.97, 0.98, 0.99],
                border: [0.64, 0.68, 0.74, 0.80],
                frame_bg: [0.83, 0.86, 0.90, 1.0],
                frame_bg_hovered: [0.76, 0.81, 0.88, 1.0],
                frame_bg_active: [0.68, 0.76, 0.86, 1.0],
                title_bg: [0.82, 0.85, 0.89, 1.0],
                title_bg_active: [0.66, 0.77, 0.90, 1.0],
                button: [0.72, 0.81, 0.92, 1.0],
                button_hovered: [0.56, 0.72, 0.90, 1.0],
                button_active: [0.44, 0.62, 0.84, 1.0],
                header: [0.68, 0.79, 0.92, 0.85],
                tab: [0.81, 0.85, 0.90, 1.0],
                tab_active: [0.60, 0.75, 0.92, 1.0],
                accent: [0.14, 0.45, 0.82, 1.0],
                text: [0.10, 0.12, 0.16, 1.0],
                text_disabled: [0.46, 0.50, 0.56, 1.0],
                grid_good: [0.22, 0.48, 0.68],
                clear_good: [0.14, 0.18, 0.24],
                grid_bad: [0.78, 0.34, 0.18],
                clear_bad: [0.22, 0.12, 0.10],
                rounding: 4.0,
            },
            ThemePreset::HighContrast => Self {
                window_bg: [0.02, 0.02, 0.02, 0.99],
                child_bg: [0.05, 0.05, 0.05, 1.0],
                popup_bg: [0.03, 0.03, 0.03, 0.99],
                border: [0.95, 0.95, 0.95, 0.95],
                frame_bg: [0.10, 0.10, 0.10, 1.0],
                frame_bg_hovered: [0.18, 0.18, 0.06, 1.0],
                frame_bg_active: [0.26, 0.24, 0.05, 1.0],
                title_bg: [0.04, 0.04, 0.04, 1.0],
                title_bg_active: [0.06, 0.24, 0.48, 1.0],
                button: [0.08, 0.22, 0.42, 1.0],
                button_hovered: [0.14, 0.44, 0.72, 1.0],
                button_active: [0.95, 0.78, 0.08, 1.0],
                header: [0.12, 0.32, 0.56, 0.90],
                tab: [0.08, 0.10, 0.14, 1.0],
                tab_active: [0.14, 0.38, 0.68, 1.0],
                accent: [1.0, 0.85, 0.12, 1.0],
                text: [1.0, 1.0, 1.0, 1.0],
                text_disabled: [0.68, 0.68, 0.68, 1.0],
                grid_good: [0.15, 0.88, 0.45],
                clear_good: [0.0, 0.0, 0.0],
                grid_bad: [1.0, 0.25, 0.25],
                clear_bad: [0.10, 0.0, 0.0],
                rounding: 0.0,
            },
        }
    }

    pub fn apply_to_imgui(&self, style: &mut imgui::Style) {
        let r = self.rounding.clamp(0.0, 12.0);
        style.window_rounding = r;
        style.child_rounding = r;
        style.popup_rounding = r;
        style.frame_rounding = r;
        style.tab_rounding = r;
        style.grab_rounding = (r - 1.0).max(0.0);

        style[StyleColor::Text] = self.text;
        style[StyleColor::TextDisabled] = self.text_disabled;
        style[StyleColor::WindowBg] = self.window_bg;
        style[StyleColor::ChildBg] = self.child_bg;
        style[StyleColor::PopupBg] = self.popup_bg;
        style[StyleColor::Border] = self.border;
        style[StyleColor::FrameBg] = self.frame_bg;
        style[StyleColor::FrameBgHovered] = self.frame_bg_hovered;
        style[StyleColor::FrameBgActive] = self.frame_bg_active;
        style[StyleColor::TitleBg] = self.title_bg;
        style[StyleColor::TitleBgActive] = self.title_bg_active;
        style[StyleColor::TitleBgCollapsed] = self.title_bg;
        style[StyleColor::MenuBarBg] = self.title_bg;
        style[StyleColor::ScrollbarBg] = self.child_bg;
        style[StyleColor::ScrollbarGrab] = self.button;
        style[StyleColor::ScrollbarGrabHovered] = self.button_hovered;
        style[StyleColor::ScrollbarGrabActive] = self.button_active;
        style[StyleColor::CheckMark] = self.accent;
        style[StyleColor::SliderGrab] = self.accent;
        style[StyleColor::SliderGrabActive] = self.button_hovered;
        style[StyleColor::Button] = self.button;
        style[StyleColor::ButtonHovered] = self.button_hovered;
        style[StyleColor::ButtonActive] = self.button_active;
        style[StyleColor::Header] = self.header;
        style[StyleColor::HeaderHovered] = [self.accent[0], self.accent[1], self.accent[2], 0.72];
        style[StyleColor::HeaderActive] = self.button_active;
        style[StyleColor::Separator] = self.border;
        style[StyleColor::SeparatorHovered] = self.accent;
        style[StyleColor::SeparatorActive] = self.accent;
        style[StyleColor::ResizeGrip] = [self.accent[0], self.accent[1], self.accent[2], 0.35];
        style[StyleColor::ResizeGripHovered] = [self.accent[0], self.accent[1], self.accent[2], 0.75];
        style[StyleColor::ResizeGripActive] = self.accent;
        style[StyleColor::Tab] = self.tab;
        style[StyleColor::TabHovered] = [self.accent[0], self.accent[1], self.accent[2], 0.78];
        style[StyleColor::TabActive] = self.tab_active;
        style[StyleColor::TabUnfocused] = self.tab;
        style[StyleColor::TabUnfocusedActive] = self.header;
        style[StyleColor::TableHeaderBg] = self.title_bg_active;
        style[StyleColor::TableBorderStrong] = self.border;
        style[StyleColor::TableBorderLight] = [self.border[0], self.border[1], self.border[2], self.border[3] * 0.55];
        style[StyleColor::TextSelectedBg] = [self.accent[0], self.accent[1], self.accent[2], 0.38];
        style[StyleColor::NavHighlight] = self.accent;
    }

    pub fn studio_grid_colours(&self) -> (Colour, Colour, Colour, Colour) {
        (
            Colour::new(self.grid_good[0].into(), self.grid_good[1].into(), self.grid_good[2].into()),
            Colour::new(self.clear_good[0].into(), self.clear_good[1].into(), self.clear_good[2].into()),
            Colour::new(self.grid_bad[0].into(), self.grid_bad[1].into(), self.grid_bad[2].into()),
            Colour::new(self.clear_bad[0].into(), self.clear_bad[1].into(), self.clear_bad[2].into()),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VisualColors {
    pub hitbox_player: [f32; 3],
    pub hitbox_hazard: [f32; 3],
    pub hitbox_solid: [f32; 3],
    pub hitbox_trigger: [f32; 3],
    pub hitbox_other: [f32; 3],
    pub traj_past: [f32; 3],
    pub traj_future: [f32; 3],
    pub traj_action: [f32; 3],
    pub traj_gm_path: [f32; 3],
    pub traj_bullet: [f32; 3],
    pub btn_neutral: [f32; 3],
    pub btn_held: [f32; 3],
    pub btn_cactus: [f32; 3],
}

impl Default for VisualColors {
    fn default() -> Self {
        Self {
            hitbox_player: [0.176, 1.0, 0.451],
            hitbox_hazard: [1.0, 0.255, 0.255],
            hitbox_solid: [0.314, 0.686, 1.0],
            hitbox_trigger: [0.824, 0.38, 1.0],
            hitbox_other: [1.0, 0.863, 0.255],
            traj_past: [0.196, 0.949, 0.647],
            traj_future: [1.0, 0.776, 0.22],
            traj_action: [1.0, 0.353, 0.863],
            traj_gm_path: [0.431, 0.784, 1.0],
            traj_bullet: [1.0, 0.38, 0.16],
            btn_neutral: [0.15, 0.15, 0.21],
            btn_held: [0.486, 1.0, 0.506],
            btn_cactus: [1.0, 0.788, 0.055],
        }
    }
}

impl VisualColors {
    #[inline]
    pub fn rgb_u8(c: [f32; 3]) -> [u8; 3] {
        [
            (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        ]
    }

    #[inline]
    pub fn to_colour(c: [f32; 3]) -> Colour {
        Colour::new(c[0].clamp(0.0, 1.0).into(), c[1].clamp(0.0, 1.0).into(), c[2].clamp(0.0, 1.0).into())
    }

    #[inline]
    pub fn im_col32(c: [f32; 3], alpha: u8) -> imgui::ImColor32 {
        let [r, g, b] = Self::rgb_u8(c);
        imgui::ImColor32::from_rgba(r, g, b, alpha)
    }

    /// Returns `(ndouble, ntriple, hdouble, htriple)` shades derived from `btn_neutral` & `btn_held`.
    pub fn derived_button_shades(&self) -> (Colour, Colour, Colour, Colour) {
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| -> Colour {
            Colour::new(
                f64::from((a[0] + (b[0] - a[0]) * t).clamp(0.0, 1.0)),
                f64::from((a[1] + (b[1] - a[1]) * t).clamp(0.0, 1.0)),
                f64::from((a[2] + (b[2] - a[2]) * t).clamp(0.0, 1.0)),
            )
        };
        (
            mix(self.btn_neutral, self.btn_held, 0.14),
            mix(self.btn_neutral, self.btn_held, 0.24),
            mix(self.btn_held, self.btn_neutral, 0.14),
            mix(self.btn_held, self.btn_neutral, 0.30),
        )
    }
}

#[derive(Clone)]
pub struct ClientSettings {
    pub settings_path: PathBuf,
    pub language: Language,
    pub theme_preset: ThemePreset,
    pub custom_theme: ThemePalette,
    pub saved_themes: BTreeMap<String, ThemePalette>,
    pub visual_colors: VisualColors,
    pub window_open: bool,
    pub vsync: bool,
    pub unlimited_fps: bool,
    pub ui_fps_limit: u32,
    pub power_saving_idle: bool,
    pub low_end_mode: bool,
    pub discord_rpc: DiscordRpcSettings,
}

impl ClientSettings {
    pub fn default_with_path(settings_path: PathBuf) -> Self {
        Self {
            settings_path,
            language: Language::English,
            theme_preset: ThemePreset::DarkDefault,
            custom_theme: ThemePalette::for_preset(ThemePreset::DarkDefault),
            saved_themes: BTreeMap::new(),
            visual_colors: VisualColors::default(),
            window_open: false,
            vsync: true,
            unlimited_fps: false,
            ui_fps_limit: 60,
            power_saving_idle: true,
            low_end_mode: false,
            discord_rpc: DiscordRpcSettings::default(),
        }
    }

    pub fn load_or_default(exe_dir: &Path) -> Self {
        let path = exe_dir.join("client_settings.ini");
        let mut s = Self::default_with_path(path.clone());

        if let Ok(ini) = ini::Ini::load_from_file(&path) {
            let parse_bool = |v: &str| v == "1" || v.eq_ignore_ascii_case("true");
            if let Some(sec) = ini.section(Some("general")) {
                if let Some(v) = sec.get("language") {
                    s.language = Language::from_code(v);
                }
                if let Some(v) = sec.get("theme") {
                    s.theme_preset = ThemePreset::from_str(v);
                }
                if let Some(v) = sec.get("window_open") {
                    s.window_open = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("custom_theme")) {
                s.custom_theme = ThemePalette::read_from_section(ThemePalette::for_preset(ThemePreset::DarkDefault), sec);
            }
            for (sec_name, props) in ini.iter() {
                if let Some(name) = sec_name.and_then(|n| n.strip_prefix("saved_theme:")) {
                    let clean = name.trim();
                    if !clean.is_empty() {
                        let pal = ThemePalette::read_from_section(ThemePalette::default(), props);
                        s.saved_themes.insert(clean.to_owned(), pal);
                    }
                }
            }
            if let Some(sec) = ini.section(Some("visual_colors")) {
                let mut vc = VisualColors::default();
                read_rgb(sec, "hitbox_player", &mut vc.hitbox_player);
                read_rgb(sec, "hitbox_hazard", &mut vc.hitbox_hazard);
                read_rgb(sec, "hitbox_solid", &mut vc.hitbox_solid);
                read_rgb(sec, "hitbox_trigger", &mut vc.hitbox_trigger);
                read_rgb(sec, "hitbox_other", &mut vc.hitbox_other);
                read_rgb(sec, "traj_past", &mut vc.traj_past);
                read_rgb(sec, "traj_future", &mut vc.traj_future);
                read_rgb(sec, "traj_action", &mut vc.traj_action);
                read_rgb(sec, "traj_gm_path", &mut vc.traj_gm_path);
                read_rgb(sec, "traj_bullet", &mut vc.traj_bullet);
                read_rgb(sec, "btn_neutral", &mut vc.btn_neutral);
                read_rgb(sec, "btn_held", &mut vc.btn_held);
                read_rgb(sec, "btn_cactus", &mut vc.btn_cactus);
                s.visual_colors = vc;
            }
            if let Some(sec) = ini.section(Some("performance")) {
                if let Some(v) = sec.get("vsync") {
                    s.vsync = parse_bool(v);
                }
                if let Some(v) = sec.get("unlimited_fps") {
                    s.unlimited_fps = parse_bool(v);
                }
                if let Some(v) = sec.get("ui_fps_limit").and_then(|x| x.trim().parse::<u32>().ok()) {
                    s.ui_fps_limit = match v {
                        0 | 30 | 60 | 120 | 144 | 240 | 360 => v,
                        1..=44 => 30,
                        45..=89 => 60,
                        90..=131 => 120,
                        132..=191 => 144,
                        192..=299 => 240,
                        _ => 360,
                    };
                }
                if !s.vsync && !s.unlimited_fps && s.ui_fps_limit == 0 {
                    s.ui_fps_limit = 60;
                }
                if let Some(v) = sec.get("power_saving_idle") {
                    s.power_saving_idle = parse_bool(v);
                }
                if let Some(v) = sec.get("low_end_mode") {
                    s.low_end_mode = parse_bool(v);
                }
            }
            if let Some(sec) = ini.section(Some("discord_rpc")) {
                let d = &mut s.discord_rpc;
                if let Some(v) = sec.get("enabled") {
                    d.enabled = parse_bool(v);
                }
                if let Some(v) = sec.get("client_id") {
                    d.client_id = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("icon_url_or_key") {
                    d.icon_url_or_key = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("icon_tooltip") {
                    d.icon_tooltip = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("update_interval_secs").and_then(|x| x.trim().parse::<u32>().ok()) {
                    d.update_interval_secs = v.clamp(1, 15);
                }
                if let Some(v) = sec.get("show_elapsed_timer") {
                    d.show_elapsed_timer = parse_bool(v);
                }
                if let Some(v) = sec.get("show_in_launcher") {
                    d.show_in_launcher = parse_bool(v);
                }
                if let Some(v) = sec.get("show_project_title") {
                    d.show_project_title = parse_bool(v);
                }
                if let Some(v) = sec.get("show_time") {
                    d.show_time = parse_bool(v);
                }
                if let Some(v) = sec.get("show_save") {
                    d.show_save = parse_bool(v);
                }
                if let Some(v) = sec.get("show_frames") {
                    d.show_frames = parse_bool(v);
                }
                if let Some(v) = sec.get("tas_editor_details") {
                    d.tas_editor_details = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("tas_editor_state") {
                    d.tas_editor_state = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("watching_replay_details") {
                    d.watching_replay_details = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("watching_replay_state") {
                    d.watching_replay_state = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("recording_replay_details") {
                    d.recording_replay_details = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("recording_replay_state") {
                    d.recording_replay_state = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("launcher_details") {
                    d.launcher_details = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("launcher_state") {
                    d.launcher_state = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("playing_game_details") {
                    d.playing_game_details = sanitize_setting_text(v);
                }
                if let Some(v) = sec.get("playing_game_state") {
                    d.playing_game_state = sanitize_setting_text(v);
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

        ini.with_section(Some("general"))
            .set("language", self.language.code())
            .set("theme", self.theme_preset.as_str())
            .set("window_open", b(self.window_open));

        {
            let mut sec = ini.with_section(Some("custom_theme"));
            self.custom_theme.write_to_section(&mut sec);
        }

        for (name, pal) in &self.saved_themes {
            let clean = name.trim().replace('\0', "");
            if !clean.is_empty() {
                let sec_name = format!("saved_theme:{}", clean);
                let mut sec = ini.with_section(Some(&sec_name));
                pal.write_to_section(&mut sec);
            }
        }

        ini.with_section(Some("visual_colors"))
            .set("hitbox_player", fmt_rgb(self.visual_colors.hitbox_player))
            .set("hitbox_hazard", fmt_rgb(self.visual_colors.hitbox_hazard))
            .set("hitbox_solid", fmt_rgb(self.visual_colors.hitbox_solid))
            .set("hitbox_trigger", fmt_rgb(self.visual_colors.hitbox_trigger))
            .set("hitbox_other", fmt_rgb(self.visual_colors.hitbox_other))
            .set("traj_past", fmt_rgb(self.visual_colors.traj_past))
            .set("traj_future", fmt_rgb(self.visual_colors.traj_future))
            .set("traj_action", fmt_rgb(self.visual_colors.traj_action))
            .set("traj_gm_path", fmt_rgb(self.visual_colors.traj_gm_path))
            .set("traj_bullet", fmt_rgb(self.visual_colors.traj_bullet))
            .set("btn_neutral", fmt_rgb(self.visual_colors.btn_neutral))
            .set("btn_held", fmt_rgb(self.visual_colors.btn_held))
            .set("btn_cactus", fmt_rgb(self.visual_colors.btn_cactus));

        ini.with_section(Some("performance"))
            .set("vsync", b(self.vsync))
            .set("unlimited_fps", b(self.unlimited_fps))
            .set("ui_fps_limit", self.ui_fps_limit.to_string())
            .set("power_saving_idle", b(self.power_saving_idle))
            .set("low_end_mode", b(self.low_end_mode));

        {
            let d = &self.discord_rpc;
            ini.with_section(Some("discord_rpc"))
                .set("enabled", b(d.enabled))
                .set("client_id", sanitize_setting_text(&d.client_id))
                .set("icon_url_or_key", sanitize_setting_text(&d.icon_url_or_key))
                .set("icon_tooltip", sanitize_setting_text(&d.icon_tooltip))
                .set("update_interval_secs", d.update_interval_secs.clamp(1, 15).to_string())
                .set("show_elapsed_timer", b(d.show_elapsed_timer))
                .set("show_in_launcher", b(d.show_in_launcher))
                .set("show_project_title", b(d.show_project_title))
                .set("show_time", b(d.show_time))
                .set("show_save", b(d.show_save))
                .set("show_frames", b(d.show_frames))
                .set("tas_editor_details", sanitize_setting_text(&d.tas_editor_details))
                .set("tas_editor_state", sanitize_setting_text(&d.tas_editor_state))
                .set("watching_replay_details", sanitize_setting_text(&d.watching_replay_details))
                .set("watching_replay_state", sanitize_setting_text(&d.watching_replay_state))
                .set("recording_replay_details", sanitize_setting_text(&d.recording_replay_details))
                .set("recording_replay_state", sanitize_setting_text(&d.recording_replay_state))
                .set("launcher_details", sanitize_setting_text(&d.launcher_details))
                .set("launcher_state", sanitize_setting_text(&d.launcher_state))
                .set("playing_game_details", sanitize_setting_text(&d.playing_game_details))
                .set("playing_game_state", sanitize_setting_text(&d.playing_game_state));
        }

        let _ = ini.write_to_file(&self.settings_path);
    }

    pub fn active_palette(&self) -> ThemePalette {
        match self.theme_preset {
            ThemePreset::Custom => self.custom_theme,
            preset => ThemePalette::for_preset(preset),
        }
    }

    pub fn apply_to_imgui(&self, style: &mut imgui::Style) {
        self.active_palette().apply_to_imgui(style);
        style.anti_aliased_lines = !self.low_end_mode;
        style.anti_aliased_lines_use_tex = !self.low_end_mode;
        style.anti_aliased_fill = !self.low_end_mode;
    }

    #[inline]
    pub fn effective_vsync(&self) -> bool {
        !self.unlimited_fps && self.vsync
    }

    /// Computes `(pause_render, target_frame_duration)` for UI loops.
    /// Active windows (`window_focused && !window_minimized`) never enter power-saving mode.
    /// Power saving engages only when minimized or unfocused (unless `busy` or disabled).
    pub fn ui_frame_pacing(
        &self,
        window_focused: bool,
        window_minimized: bool,
        busy: bool,
        unfocused_ms: u64,
    ) -> (bool, std::time::Duration) {
        let user_limit = if self.unlimited_fps {
            std::time::Duration::ZERO
        } else if self.ui_fps_limit == 0 {
            if self.vsync {
                std::time::Duration::ZERO
            } else {
                std::time::Duration::from_nanos(1_000_000_000 / 60)
            }
        } else {
            std::time::Duration::from_nanos(1_000_000_000 / u64::from(self.ui_fps_limit))
        };
        if !busy && self.power_saving_idle {
            if window_minimized {
                return (true, std::time::Duration::from_millis(50).max(user_limit));
            }
            if !window_focused {
                return (false, std::time::Duration::from_millis(unfocused_ms).max(user_limit));
            }
        }
        (false, user_limit)
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ClientSettingsUiEvents {
    pub theme_changed: bool,
    pub discord_changed: bool,
    pub fps_changed: bool,
}

pub struct ClientSettingsUiState {
    pub theme_name_buf: String,
}

impl ClientSettingsUiState {
    pub fn new() -> Self {
        Self { theme_name_buf: "My Custom Theme".to_owned() }
    }

    /// Renders client settings contents and returns UI change events.
    pub fn draw_contents(
        &mut self,
        ui: &imgui::Ui,
        settings: &mut ClientSettings,
        discord_status: Option<RpcStatus>,
    ) -> ClientSettingsUiEvents {
        let lang = settings.language;
        let mut settings_changed = false;
        let mut theme_changed = false;
        let mut discord_changed = false;
        let mut fps_changed = false;

        // 1. Language
        if CollapsingHeader::new(format!("{}###cs_hdr_lang", tr(lang, "Language", "Язык")))
            .default_open(true)
            .build(ui)
        {
            let mut is_en = settings.language == Language::English;
            if ui.radio_button_bool("English (Default)##cs_lang_en", is_en) {
                if settings.language != Language::English {
                    settings.language = Language::English;
                    settings_changed = true;
                }
                is_en = true;
            }
            ui.same_line();
            if ui.radio_button_bool("Русский##cs_lang_ru", !is_en) {
                if settings.language != Language::Russian {
                    settings.language = Language::Russian;
                    settings_changed = true;
                }
            }
            ui.spacing();
        }

        // 1b. Performance / Low-End PC
        if CollapsingHeader::new(format!(
            "{}###cs_hdr_perf",
            tr(lang, "Performance / Low-End PC", "Производительность / Слабые ПК")
        ))
        .default_open(true)
        .build(ui)
        {
            if ui.checkbox(
                format!(
                    "{}##cs_low_end",
                    tr(
                        lang,
                        "Low-End PC Mode (less CPU/GPU load)",
                        "Режим для слабых ПК (меньше нагрузка на CPU/GPU)"
                    )
                ),
                &mut settings.low_end_mode,
            ) {
                settings_changed = true;
                theme_changed = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text(tr(
                    lang,
                    "Disables ImGui anti-aliasing, studio background grid, and trims dense overlay dots.",
                    "Отключает сглаживание ImGui, фоновую сетку студии и снижает плотность точек траектории.",
                ));
            }

            if ui.checkbox(
                format!(
                    "{}##cs_power_idle",
                    tr(
                        lang,
                        "Background Power Saving (Unfocused / Minimized)",
                        "Энергосбережение в фоне (не в фокусе / свёрнуто)"
                    )
                ),
                &mut settings.power_saving_idle,
            ) {
                settings_changed = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text(tr(
                    lang,
                    "Active window never enters power saving. Lowers refresh rate when unfocused and pauses rendering when minimized.",
                    "Активное окно никогда не переходит в режим экономии. Снижает частоту вне фокуса и ставит рендер на паузу в свёрнутом виде.",
                ));
            }

            ui.text_disabled(format!(
                "{}: {:.0}",
                tr(lang, "Current UI FPS", "Текущий FPS интерфейса"),
                ui.io().framerate
            ));

            if ui.checkbox(
                format!(
                    "{}##cs_vsync",
                    tr(lang, "VSync (Vertical Sync)", "VSync (Вертикальная синхронизация)")
                ),
                &mut settings.vsync,
            ) {
                if !settings.vsync && !settings.unlimited_fps && settings.ui_fps_limit == 0 {
                    settings.ui_fps_limit = 60;
                }
                settings_changed = true;
                fps_changed = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text(tr(
                    lang,
                    "Synchronizes UI frame presentation with your monitor refresh rate. Bypassed when Unlimited FPS is enabled.",
                    "Синхронизирует кадры интерфейса с частотой обновления монитора. Отключается при включённом Unlimited FPS.",
                ));
            }

            if ui.checkbox(
                format!(
                    "{}##cs_unlimited_fps",
                    tr(lang, "Unlimited FPS (Uncapped)", "Unlimited FPS (Без лимита)")
                ),
                &mut settings.unlimited_fps,
            ) {
                settings_changed = true;
                fps_changed = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text(tr(
                    lang,
                    "Removes all UI frame rate limits and bypasses VSync completely (swap interval 0, no frame sleep).",
                    "Полностью снимает ограничения FPS и не привязан к VSync (отключает swap interval и задержку кадра).",
                ));
            }
            if settings.unlimited_fps && settings.vsync {
                ui.same_line();
                ui.text_disabled(tr(
                    lang,
                    "(Unlimited bypasses VSync)",
                    "(Unlimited отключает ограничение VSync)",
                ));
            }

            let fps_label = if settings.unlimited_fps {
                tr(lang, "Unlimited", "Без лимита").to_owned()
            } else {
                match settings.ui_fps_limit {
                    0 if settings.vsync => tr(lang, "Auto (Monitor VSync)", "Авто (по VSync монитора)").to_owned(),
                    0 | 60 => tr(lang, "60 FPS (Default)", "60 FPS (По умолч.)").to_owned(),
                    30 => tr(lang, "30 FPS (Eco)", "30 FPS (Эконом)").to_owned(),
                    v => format!("{} FPS", v),
                }
            };
            {
                let _disabled = ui.begin_disabled(settings.unlimited_fps);
                ui.set_next_item_width(210.0);
                if let Some(_cb) = ui.begin_combo(
                    format!("{}##cs_ui_fps", tr(lang, "FPS Limit", "Лимит FPS")),
                    &fps_label,
                ) {
                    if settings.vsync {
                        let auto_lbl = tr(lang, "Auto (Monitor VSync)", "Авто (по VSync монитора)");
                        if ui
                            .selectable_config(format!("{}###cs_fps_0", auto_lbl))
                            .selected(settings.ui_fps_limit == 0)
                            .build()
                        {
                            settings.ui_fps_limit = 0;
                            settings_changed = true;
                            fps_changed = true;
                        }
                    }
                    let presets: [(u32, &str); 6] = [
                        (30, tr(lang, "30 FPS (Eco)", "30 FPS (Эконом)")),
                        (60, tr(lang, "60 FPS (Default)", "60 FPS (По умолч.)")),
                        (120, "120 FPS"),
                        (144, "144 FPS"),
                        (240, "240 FPS"),
                        (360, "360 FPS"),
                    ];
                    for (val, label) in presets {
                        if ui
                            .selectable_config(format!("{}###cs_fps_{}", label, val))
                            .selected(settings.ui_fps_limit == val)
                            .build()
                        {
                            settings.ui_fps_limit = val;
                            settings_changed = true;
                            fps_changed = true;
                        }
                    }
                }
            }
            ui.spacing();
        }

        // 2. Themes / Custom Themes
        if CollapsingHeader::new(format!("{}###cs_hdr_themes", tr(lang, "Themes / Custom Themes", "Темы оформления")))
            .default_open(true)
            .build(ui)
        {
            ui.set_next_item_width(230.0);
            if let Some(_cb) = ui.begin_combo(
                format!("{}##cs_theme_combo", tr(lang, "Active Theme", "Текущая тема")),
                settings.theme_preset.label(lang),
            ) {
                for preset in ThemePreset::ALL {
                    let selected = settings.theme_preset == preset;
                    if ui
                        .selectable_config(format!("{}###cs_pre_{}", preset.label(lang), preset.as_str()))
                        .selected(selected)
                        .build()
                    {
                        settings.theme_preset = preset;
                        settings_changed = true;
                        theme_changed = true;
                    }
                }
            }

            if settings.theme_preset != ThemePreset::Custom {
                ui.same_line();
                if ui.small_button(format!(
                    "{}##cs_clone_custom",
                    tr(lang, "Customize Current", "Настроить на основе")
                )) {
                    settings.custom_theme = settings.active_palette();
                    settings.theme_preset = ThemePreset::Custom;
                    settings_changed = true;
                    theme_changed = true;
                }
            }

            if settings.theme_preset == ThemePreset::Custom
                || CollapsingHeader::new(format!(
                    "{}###cs_hdr_custom_edit",
                    tr(lang, "Custom Theme Editor", "Редактор своей темы")
                ))
                .build(ui)
            {
                let mut edited_pal = false;
                let pal = &mut settings.custom_theme;

                if ui
                    .slider_config(
                        format!("{}##cs_th_round", tr(lang, "Corner Rounding", "Скругление углов")),
                        0.0f32,
                        10.0f32,
                    )
                    .display_format("%.1f px")
                    .build(&mut pal.rounding)
                {
                    edited_pal = true;
                }

                let rgba_labels: [(&str, &str, &str); 10] = [
                    ("cs_c_winbg", "Window Background", "Фон окон"),
                    ("cs_c_childbg", "Panel / Child Background", "Фон панелей"),
                    ("cs_c_framebg", "Input / Frame Background", "Фон полей"),
                    ("cs_c_title", "Active Title Bar", "Активный заголовок"),
                    ("cs_c_btn", "Buttons", "Кнопки"),
                    ("cs_c_btnh", "Button Hover", "Наведение на кнопку"),
                    ("cs_c_hdr", "Headers & Active Tabs", "Заголовки и вкладки"),
                    ("cs_c_accent", "Accent (Sliders / Checkmarks)", "Акцент (слайдеры / галочки)"),
                    ("cs_c_text", "Primary Text", "Основной текст"),
                    ("cs_c_border", "Borders", "Рамки"),
                ];

                let mut fields: [&mut [f32; 4]; 10] = [
                    &mut pal.window_bg,
                    &mut pal.child_bg,
                    &mut pal.frame_bg,
                    &mut pal.title_bg_active,
                    &mut pal.button,
                    &mut pal.button_hovered,
                    &mut pal.tab_active,
                    &mut pal.accent,
                    &mut pal.text,
                    &mut pal.border,
                ];
                for ((id, en, ru), col) in rgba_labels.into_iter().zip(fields.iter_mut()) {
                    if ui.color_edit4(format!("{}##{}", tr(lang, en, ru), id), *col) {
                        edited_pal = true;
                    }
                }

                // Derived supporting colors when editing core palette
                if edited_pal {
                    pal.popup_bg = pal.window_bg;
                    pal.frame_bg_hovered = lighten(pal.frame_bg, 0.06);
                    pal.frame_bg_active = lighten(pal.frame_bg, 0.12);
                    pal.title_bg = darken(pal.window_bg, 0.03);
                    pal.button_active = darken(pal.button, 0.06);
                    pal.header = pal.tab_active;
                    pal.tab = darken(pal.tab_active, 0.12);
                    settings.theme_preset = ThemePreset::Custom;
                    settings_changed = true;
                    theme_changed = true;
                }

                if ui.color_edit3(
                    format!("{}##cs_c_ggood", tr(lang, "Studio Background (Clean)", "Фон студии (чистый)")),
                    &mut pal.clear_good,
                ) {
                    settings.theme_preset = ThemePreset::Custom;
                    settings_changed = true;
                    theme_changed = true;
                }
                if ui.color_edit3(
                    format!("{}##cs_c_gridg", tr(lang, "Studio Grid (Clean)", "Сетка студии (чистая)")),
                    &mut pal.grid_good,
                ) {
                    settings.theme_preset = ThemePreset::Custom;
                    settings_changed = true;
                    theme_changed = true;
                }

                ui.separator();
                ui.set_next_item_width(180.0);
                ui.input_text("##cs_save_theme_name", &mut self.theme_name_buf).build();
                ui.same_line();
                if ui.small_button(format!("{}##cs_save_theme_btn", tr(lang, "Save Theme", "Сохранить тему"))) {
                    let clean = self.theme_name_buf.trim().replace('\0', "");
                    if !clean.is_empty() {
                        let to_save = settings.active_palette();
                        settings.custom_theme = to_save;
                        settings.theme_preset = ThemePreset::Custom;
                        settings.saved_themes.insert(clean, to_save);
                        settings_changed = true;
                        theme_changed = true;
                    }
                }

                if !settings.saved_themes.is_empty() {
                    ui.text_disabled(tr(lang, "Saved Custom Themes:", "Сохранённые темы:"));
                    let mut load_name: Option<String> = None;
                    let mut del_name: Option<String> = None;
                    for (idx, name) in settings.saved_themes.keys().enumerate() {
                        if ui.small_button(format!("{}##cs_apply_saved_{}", name, idx)) {
                            load_name = Some(name.clone());
                        }
                        ui.same_line();
                        if ui.small_button(format!("X##cs_del_saved_{}", idx)) {
                            del_name = Some(name.clone());
                        }
                    }
                    if let Some(n) = load_name {
                        if let Some(&pal) = settings.saved_themes.get(&n) {
                            settings.custom_theme = pal;
                            settings.theme_preset = ThemePreset::Custom;
                            self.theme_name_buf = n;
                            settings_changed = true;
                            theme_changed = true;
                        }
                    }
                    if let Some(n) = del_name {
                        settings.saved_themes.remove(&n);
                        settings_changed = true;
                    }
                }
            }
            ui.spacing();
        }

        // 3. Visual Overlay & Input Colors
        if CollapsingHeader::new(format!("{}###cs_hdr_vcols", tr(lang, "Visual Colors", "Цвета визуалов")))
            .default_open(true)
            .build(ui)
        {
            if ui.small_button(format!("{}##cs_reset_vc", tr(lang, "Reset Visual Colors", "Сбросить цвета визуалов"))) {
                settings.visual_colors = VisualColors::default();
                settings_changed = true;
            }
            let vc = &mut settings.visual_colors;
            let entries: [(&str, &str, &str); 13] = [
                ("vc_hp", "Hitbox: Player", "Хитбокс: Игрок"),
                ("vc_hh", "Hitbox: Boss / Hazards", "Хитбокс: Босс и пули"),
                ("vc_hs", "Hitbox: Solids / Blocks", "Хитбокс: Блоки"),
                ("vc_ht", "Hitbox: Triggers", "Хитбокс: Триггеры"),
                ("vc_ho", "Hitbox: Other", "Хитбокс: Прочие"),
                ("vc_tp", "Trajectory: Past Path", "Траектория: Пройденный путь"),
                ("vc_tf", "Trajectory: Future Path", "Траектория: Будущий путь"),
                ("vc_ta", "Trajectory: Action / Jump Dots", "Траектория: Точки нажатий"),
                ("vc_tg", "Trajectory: GM Object Paths", "Траектория: Пути GM Path"),
                ("vc_tb", "Trajectory: Boss / Bullet Prediction", "Траектория: Пули боссов / Avoidance"),
                ("vc_bn", "Input Button: Neutral", "Кнопка ввода: Обычная"),
                ("vc_bh", "Input Button: Held / Press", "Кнопка ввода: Зажата / Нажата"),
                ("vc_bc", "Input Button: Cactus-Release", "Кнопка ввода: Cactus-Release"),
            ];
            let mut ptrs: [&mut [f32; 3]; 13] = [
                &mut vc.hitbox_player,
                &mut vc.hitbox_hazard,
                &mut vc.hitbox_solid,
                &mut vc.hitbox_trigger,
                &mut vc.hitbox_other,
                &mut vc.traj_past,
                &mut vc.traj_future,
                &mut vc.traj_action,
                &mut vc.traj_gm_path,
                &mut vc.traj_bullet,
                &mut vc.btn_neutral,
                &mut vc.btn_held,
                &mut vc.btn_cactus,
            ];
            for ((id, en, ru), col) in entries.into_iter().zip(ptrs.iter_mut()) {
                settings_changed |= ui.color_edit3(format!("{}##{}", tr(lang, en, ru), id), *col);
            }
            ui.spacing();
        }

        // 4. Discord Rich Presence
        if CollapsingHeader::new(format!(
            "{}###cs_hdr_discord",
            tr(lang, "Discord Rich Presence", "Активность Discord (Rich Presence)")
        ))
        .default_open(true)
        .build(ui)
        {
            let drpc = &mut settings.discord_rpc;
            if ui.checkbox(
                format!(
                    "{}##cs_drpc_enable",
                    tr(lang, "Enable Discord Activity", "Показывать активность в Discord")
                ),
                &mut drpc.enabled,
            ) {
                settings_changed = true;
                discord_changed = true;
            }

            if let Some(status) = discord_status {
                ui.same_line();
                let (st_col, st_txt) = match status {
                    RpcStatus::Connected => ([0.35, 0.90, 0.45, 1.0], tr(lang, "[Connected]", "[Подключено]")),
                    RpcStatus::Disconnected => (
                        [0.95, 0.72, 0.28, 1.0],
                        tr(lang, "[Discord not running]", "[Discord не запущен]"),
                    ),
                    RpcStatus::MissingClientId => (
                        [0.95, 0.35, 0.35, 1.0],
                        tr(lang, "[Missing Client ID]", "[Нет Client ID]"),
                    ),
                    RpcStatus::Disabled => ([0.62, 0.64, 0.70, 1.0], tr(lang, "[Disabled]", "[Отключено]")),
                };
                ui.text_colored(st_col, st_txt);
            }

            let mut interval = drpc.update_interval_secs.clamp(1, 15);
            ui.set_next_item_width(180.0);
            if ui
                .slider_config(
                    format!("{}##cs_drpc_interval", tr(lang, "Sync Interval", "Интервал обновления")),
                    1u32,
                    15u32,
                )
                .display_format("%d s")
                .build(&mut interval)
            {
                drpc.update_interval_secs = interval.clamp(1, 15);
                settings_changed = true;
                discord_changed = true;
            }
            if ui.is_item_hovered() {
                ui.tooltip_text(tr(
                    lang,
                    "Default is 3 seconds. Mode changes sync immediately.",
                    "По умолчанию 3 секунды. Смена режима синхронизируется сразу.",
                ));
            }

            if ui.checkbox(
                format!(
                    "{}##cs_drpc_proj",
                    tr(lang, "Show Project / Title", "Показывать проект / название")
                ),
                &mut drpc.show_project_title,
            ) {
                settings_changed = true;
                discord_changed = true;
            }
            ui.same_line();
            if ui.checkbox(
                format!("{}##cs_drpc_time", tr(lang, "Show Time", "Показывать время")),
                &mut drpc.show_time,
            ) {
                settings_changed = true;
                discord_changed = true;
            }

            if ui.checkbox(
                format!("{}##cs_drpc_save", tr(lang, "Show Save Slot", "Показывать сейв")),
                &mut drpc.show_save,
            ) {
                settings_changed = true;
                discord_changed = true;
            }
            ui.same_line();
            if ui.checkbox(
                format!("{}##cs_drpc_frames", tr(lang, "Show Frames", "Показывать кадры")),
                &mut drpc.show_frames,
            ) {
                settings_changed = true;
                discord_changed = true;
            }

            if ui.checkbox(
                format!(
                    "{}##cs_drpc_elapsed",
                    tr(lang, "Show Live Elapsed Timer", "Таймер сессии Discord")
                ),
                &mut drpc.show_elapsed_timer,
            ) {
                settings_changed = true;
                discord_changed = true;
            }
            ui.same_line();
            if ui.checkbox(
                format!(
                    "{}##cs_drpc_launcher",
                    tr(lang, "Show in Launcher", "Показывать в лаунчере")
                ),
                &mut drpc.show_in_launcher,
            ) {
                settings_changed = true;
                discord_changed = true;
            }

            ui.separator();
            ui.text_disabled(tr(
                lang,
                "Custom Activity Templates ({project}, {title}, {time}, {save}, {save_title}, {frames}, {frame}, {total_frames}, {room}, {percent}):",
                "Кастомные шаблоны ({project}, {title}, {time}, {save}, {save_title}, {frames}, {frame}, {total_frames}, {room}, {percent}):",
            ));

            let input_w = 240.0;
            let mut text_input = |label_en: &str, label_ru: &str, id: &str, buf: &mut String| {
                ui.set_next_item_width(input_w);
                ui.input_text(format!("{}##{}", tr(lang, label_en, label_ru), id), buf).build();
                if ui.is_item_deactivated_after_edit() {
                    *buf = sanitize_setting_text(buf);
                    settings_changed = true;
                    discord_changed = true;
                }
            };

            text_input("TAS Editor (Line 1)", "Редактор TAS (строка 1)", "drpc_tas_d", &mut drpc.tas_editor_details);
            text_input("TAS Editor (Line 2)", "Редактор TAS (строка 2)", "drpc_tas_s", &mut drpc.tas_editor_state);
            text_input("Watching Replay (Line 1)", "Просмотр реплея (строка 1)", "drpc_watch_d", &mut drpc.watching_replay_details);
            text_input("Watching Replay (Line 2)", "Просмотр реплея (строка 2)", "drpc_watch_s", &mut drpc.watching_replay_state);
            text_input("Recording Replay (Line 1)", "Запись реплея (строка 1)", "drpc_rec_d", &mut drpc.recording_replay_details);
            text_input("Recording Replay (Line 2)", "Запись реплея (строка 2)", "drpc_rec_s", &mut drpc.recording_replay_state);

            if let Some(_node) = ui.tree_node(format!(
                "{}###cs_drpc_adv",
                tr(lang, "More Modes & Icon / Client ID", "Доп. режимы и иконка / Client ID")
            )) {
                text_input("Launcher (Line 1)", "Лаунчер (строка 1)", "drpc_lnch_d", &mut drpc.launcher_details);
                text_input("Launcher (Line 2)", "Лаунчер (строка 2)", "drpc_lnch_s", &mut drpc.launcher_state);
                text_input("Playing Game (Line 1)", "Игра (строка 1)", "drpc_play_d", &mut drpc.playing_game_details);
                text_input("Playing Game (Line 2)", "Игра (строка 2)", "drpc_play_s", &mut drpc.playing_game_state);
                text_input("Application Client ID", "ID приложения Discord", "drpc_cid", &mut drpc.client_id);
                text_input("Icon URL / Asset Key", "URL иконки / ключ ресурса", "drpc_img", &mut drpc.icon_url_or_key);
                text_input("Icon Tooltip", "Подпись к иконке", "drpc_txt", &mut drpc.icon_tooltip);
            }

            if ui.small_button(format!("{}##cs_drpc_apply", tr(lang, "Apply Now", "Применить сейчас"))) {
                settings_changed = true;
                discord_changed = true;
            }
            ui.same_line();
            if ui.small_button(format!(
                "{}##cs_drpc_reset",
                tr(lang, "Reset Discord Defaults", "Сбросить настройки Discord")
            )) {
                settings.discord_rpc = DiscordRpcSettings::default();
                settings_changed = true;
                discord_changed = true;
            }
        }

        if settings_changed {
            settings.save();
        }
        ClientSettingsUiEvents {
            theme_changed,
            discord_changed,
            fps_changed,
        }
    }

    pub fn draw_studio_window(
        &mut self,
        ui: &imgui::Ui,
        settings: &mut ClientSettings,
        discord_status: Option<RpcStatus>,
    ) -> ClientSettingsUiEvents {
        if !settings.window_open {
            return ClientSettingsUiEvents::default();
        }
        let mut open = settings.window_open;
        let mut events = ClientSettingsUiEvents::default();
        let title = format!("{}###client_settings_win", tr(settings.language, "Client Settings", "Настройки клиента"));
        ui.window(title)
            .opened(&mut open)
            .position([430.0, 48.0], imgui::Condition::FirstUseEver)
            .size([420.0, 620.0], imgui::Condition::FirstUseEver)
            .build(|| {
                events = self.draw_contents(ui, settings, discord_status);
            });
        if open != settings.window_open {
            settings.window_open = open;
            settings.save();
        }
        events
    }
}

mod theme_helpers {
    use super::ThemePalette;

    pub fn fmt_rgb(c: [f32; 3]) -> String {
        let r = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", r, g, b)
    }

    pub fn parse_rgb(s: &str) -> Option<[f32; 3]> {
        let hex = s.trim().strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0])
    }

    pub fn fmt_rgba(c: [f32; 4]) -> String {
        let r = (c[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (c[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (c[2].clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = (c[3].clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}{:02X}", r, g, b, a)
    }

    pub fn parse_rgba(s: &str) -> Option<[f32; 4]> {
        let hex = s.trim().strip_prefix('#')?;
        if hex.len() == 6 {
            let [r, g, b] = parse_rgb(s)?;
            return Some([r, g, b, 1.0]);
        }
        if hex.len() != 8 {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
        Some([f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, f32::from(a) / 255.0])
    }

    pub fn read_rgb(sec: &ini::Properties, key: &str, out: &mut [f32; 3]) {
        if let Some(parsed) = sec.get(key).and_then(parse_rgb) {
            *out = parsed;
        }
    }

    pub fn read_rgba(sec: &ini::Properties, key: &str, out: &mut [f32; 4]) {
        if let Some(parsed) = sec.get(key).and_then(parse_rgba) {
            *out = parsed;
        }
    }

    pub fn lighten(c: [f32; 4], amt: f32) -> [f32; 4] {
        [(c[0] + amt).min(1.0), (c[1] + amt).min(1.0), (c[2] + amt).min(1.0), c[3]]
    }

    pub fn darken(c: [f32; 4], amt: f32) -> [f32; 4] {
        [(c[0] - amt).max(0.0), (c[1] - amt).max(0.0), (c[2] - amt).max(0.0), c[3]]
    }

    impl ThemePalette {
        pub fn write_to_section(&self, sec: &mut ini::SectionSetter<'_>) {
            sec.set("window_bg", fmt_rgba(self.window_bg))
                .set("child_bg", fmt_rgba(self.child_bg))
                .set("popup_bg", fmt_rgba(self.popup_bg))
                .set("border", fmt_rgba(self.border))
                .set("frame_bg", fmt_rgba(self.frame_bg))
                .set("frame_bg_hovered", fmt_rgba(self.frame_bg_hovered))
                .set("frame_bg_active", fmt_rgba(self.frame_bg_active))
                .set("title_bg", fmt_rgba(self.title_bg))
                .set("title_bg_active", fmt_rgba(self.title_bg_active))
                .set("button", fmt_rgba(self.button))
                .set("button_hovered", fmt_rgba(self.button_hovered))
                .set("button_active", fmt_rgba(self.button_active))
                .set("header", fmt_rgba(self.header))
                .set("tab", fmt_rgba(self.tab))
                .set("tab_active", fmt_rgba(self.tab_active))
                .set("accent", fmt_rgba(self.accent))
                .set("text", fmt_rgba(self.text))
                .set("text_disabled", fmt_rgba(self.text_disabled))
                .set("grid_good", fmt_rgb(self.grid_good))
                .set("clear_good", fmt_rgb(self.clear_good))
                .set("grid_bad", fmt_rgb(self.grid_bad))
                .set("clear_bad", fmt_rgb(self.clear_bad))
                .set("rounding", format!("{:.1}", self.rounding));
        }

        pub fn read_from_section(mut base: Self, sec: &ini::Properties) -> Self {
            read_rgba(sec, "window_bg", &mut base.window_bg);
            read_rgba(sec, "child_bg", &mut base.child_bg);
            read_rgba(sec, "popup_bg", &mut base.popup_bg);
            read_rgba(sec, "border", &mut base.border);
            read_rgba(sec, "frame_bg", &mut base.frame_bg);
            read_rgba(sec, "frame_bg_hovered", &mut base.frame_bg_hovered);
            read_rgba(sec, "frame_bg_active", &mut base.frame_bg_active);
            read_rgba(sec, "title_bg", &mut base.title_bg);
            read_rgba(sec, "title_bg_active", &mut base.title_bg_active);
            read_rgba(sec, "button", &mut base.button);
            read_rgba(sec, "button_hovered", &mut base.button_hovered);
            read_rgba(sec, "button_active", &mut base.button_active);
            read_rgba(sec, "header", &mut base.header);
            read_rgba(sec, "tab", &mut base.tab);
            read_rgba(sec, "tab_active", &mut base.tab_active);
            read_rgba(sec, "accent", &mut base.accent);
            read_rgba(sec, "text", &mut base.text);
            read_rgba(sec, "text_disabled", &mut base.text_disabled);
            read_rgb(sec, "grid_good", &mut base.grid_good);
            read_rgb(sec, "clear_good", &mut base.clear_good);
            read_rgb(sec, "grid_bad", &mut base.grid_bad);
            read_rgb(sec, "clear_bad", &mut base.clear_bad);
            if let Some(r) = sec.get("rounding").and_then(|v| v.parse::<f32>().ok()) {
                base.rounding = r.clamp(0.0, 12.0);
            }
            base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn client_settings_ini_roundtrip_preserves_lang_theme_saved_themes_and_colors() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_clientset_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut cfg = ClientSettings::default_with_path(dir.join("client_settings.ini"));
        assert_eq!(cfg.language, Language::English);
        cfg.language = Language::Russian;
        cfg.theme_preset = ThemePreset::Custom;
        cfg.custom_theme.rounding = 7.0;
        cfg.custom_theme.accent = [0.2, 0.8, 0.4, 1.0];
        cfg.saved_themes.insert("Green Neon".to_owned(), cfg.custom_theme);
        cfg.visual_colors.hitbox_trigger = [0.1, 0.9, 0.7];
        cfg.visual_colors.traj_past = [0.4, 0.5, 0.6];
        cfg.visual_colors.traj_bullet = [0.9, 0.3, 0.2];
        cfg.vsync = false;
        cfg.unlimited_fps = true;
        cfg.ui_fps_limit = 144;
        cfg.power_saving_idle = false;
        cfg.low_end_mode = true;
        cfg.discord_rpc.enabled = true;
        cfg.discord_rpc.client_id = "1577843861617774594".to_owned();
        cfg.discord_rpc.update_interval_secs = 4;
        cfg.discord_rpc.show_save = false;
        cfg.discord_rpc.tas_editor_details = "Работаю над {project}".to_owned();
        cfg.discord_rpc.watching_replay_details = "Просмотр {title}".to_owned();
        cfg.discord_rpc.recording_replay_details = "Рендер {title}".to_owned();
        cfg.save();

        let loaded = ClientSettings::load_or_default(&dir);
        assert_eq!(loaded.language, Language::Russian);
        assert_eq!(loaded.theme_preset, ThemePreset::Custom);
        assert!((loaded.custom_theme.rounding - 7.0).abs() < 0.2);
        assert!(loaded.saved_themes.contains_key("Green Neon"));
        assert!((loaded.visual_colors.hitbox_trigger[1] - 0.9).abs() < 0.02);
        assert!((loaded.visual_colors.traj_past[2] - 0.6).abs() < 0.02);
        assert!((loaded.visual_colors.traj_bullet[0] - 0.9).abs() < 0.02);
        assert!(!loaded.vsync);
        assert!(loaded.unlimited_fps);
        assert_eq!(loaded.ui_fps_limit, 144);
        assert!(!loaded.power_saving_idle);
        assert!(loaded.low_end_mode);
        assert!(loaded.discord_rpc.enabled);
        assert_eq!(loaded.discord_rpc.client_id, "1577843861617774594");
        assert_eq!(loaded.discord_rpc.update_interval_secs, 4);
        assert!(!loaded.discord_rpc.show_save);
        assert_eq!(loaded.discord_rpc.tas_editor_details, "Работаю над {project}");
        assert_eq!(loaded.discord_rpc.watching_replay_details, "Просмотр {title}");
        assert_eq!(loaded.discord_rpc.recording_replay_details, "Рендер {title}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fps_vsync_and_unlimited_are_independent_and_unlimited_bypasses_vsync() {
        let mut cfg = ClientSettings::default_with_path(PathBuf::from("client_settings.ini"));
        assert!(cfg.vsync);
        assert!(!cfg.unlimited_fps);
        assert_eq!(cfg.ui_fps_limit, 60);
        assert!(cfg.effective_vsync());

        // 1. VSync ON + Auto (0) => swap_interval active, zero software sleep
        cfg.ui_fps_limit = 0;
        assert!(cfg.effective_vsync());
        assert_eq!(cfg.ui_frame_pacing(true, false, false, 66), (false, std::time::Duration::ZERO));

        // 2. VSync ON + 144 FPS => both VSync and 144 Hz cap
        cfg.ui_fps_limit = 144;
        assert!(cfg.effective_vsync());
        assert_eq!(
            cfg.ui_frame_pacing(true, false, false, 66),
            (false, std::time::Duration::from_nanos(1_000_000_000 / 144))
        );

        // 3. VSync OFF + 120 FPS => VSync disabled, 120 Hz cap active
        cfg.vsync = false;
        cfg.ui_fps_limit = 120;
        assert!(!cfg.effective_vsync());
        assert_eq!(
            cfg.ui_frame_pacing(true, false, false, 66),
            (false, std::time::Duration::from_nanos(1_000_000_000 / 120))
        );

        // 4. Unlimited ON with VSync ON and ui_fps_limit=30 => Unlimited removes all caps and bypasses VSync!
        cfg.vsync = true;
        cfg.unlimited_fps = true;
        cfg.ui_fps_limit = 30;
        assert!(!cfg.effective_vsync());
        assert_eq!(cfg.ui_frame_pacing(true, false, false, 66), (false, std::time::Duration::ZERO));

        // 5. Unlimited ON with VSync OFF => VSync still off, zero sleep
        cfg.vsync = false;
        cfg.unlimited_fps = true;
        cfg.ui_fps_limit = 60;
        assert!(!cfg.effective_vsync());
        assert_eq!(cfg.ui_frame_pacing(true, false, false, 66), (false, std::time::Duration::ZERO));

        // 6. Legacy client_settings.ini without vsync/unlimited_fps loads cleanly with defaults
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_legacy_fps_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("client_settings.ini"), "[performance]\nui_fps_limit=0\n").unwrap();
        let legacy = ClientSettings::load_or_default(&dir);
        assert!(legacy.vsync);
        assert!(!legacy.unlimited_fps);
        assert_eq!(legacy.ui_fps_limit, 0);
        assert!(legacy.effective_vsync());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn power_saving_never_throttles_active_window_and_activates_only_when_unfocused_or_minimized() {
        let cfg = ClientSettings::default_with_path(PathBuf::from("client_settings.ini"));
        let normal_60fps = std::time::Duration::from_nanos(1_000_000_000 / 60);

        assert_eq!(cfg.ui_frame_pacing(true, false, false, 66), (false, normal_60fps));
        assert_eq!(cfg.ui_frame_pacing(false, false, false, 66), (false, std::time::Duration::from_millis(66)));
        assert_eq!(cfg.ui_frame_pacing(false, true, false, 66), (true, std::time::Duration::from_millis(50)));
        assert_eq!(cfg.ui_frame_pacing(true, true, false, 66), (true, std::time::Duration::from_millis(50)));
        assert_eq!(cfg.ui_frame_pacing(false, true, true, 66), (false, normal_60fps));

        let mut disabled = cfg;
        disabled.power_saving_idle = false;
        assert_eq!(disabled.ui_frame_pacing(false, true, false, 66), (false, normal_60fps));
    }
}

use crate::{client_settings::theme_helpers::*, types::Colour};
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
                read_rgb(sec, "btn_neutral", &mut vc.btn_neutral);
                read_rgb(sec, "btn_held", &mut vc.btn_held);
                read_rgb(sec, "btn_cactus", &mut vc.btn_cactus);
                s.visual_colors = vc;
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
            .set("btn_neutral", fmt_rgb(self.visual_colors.btn_neutral))
            .set("btn_held", fmt_rgb(self.visual_colors.btn_held))
            .set("btn_cactus", fmt_rgb(self.visual_colors.btn_cactus));

        let _ = ini.write_to_file(&self.settings_path);
    }

    pub fn active_palette(&self) -> ThemePalette {
        match self.theme_preset {
            ThemePreset::Custom => self.custom_theme,
            preset => ThemePalette::for_preset(preset),
        }
    }
}

pub struct ClientSettingsUiState {
    pub theme_name_buf: String,
}

impl ClientSettingsUiState {
    pub fn new() -> Self {
        Self { theme_name_buf: "My Custom Theme".to_owned() }
    }

    /// Renders client settings contents. Returns `true` when the ImGui theme changed.
    pub fn draw_contents(&mut self, ui: &imgui::Ui, settings: &mut ClientSettings) -> bool {
        let lang = settings.language;
        let mut settings_changed = false;
        let mut theme_changed = false;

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
            let entries: [(&str, &str, &str); 12] = [
                ("vc_hp", "Hitbox: Player", "Хитбокс: Игрок"),
                ("vc_hh", "Hitbox: Boss / Hazards", "Хитбокс: Босс и пули"),
                ("vc_hs", "Hitbox: Solids / Blocks", "Хитбокс: Блоки"),
                ("vc_ht", "Hitbox: Triggers", "Хитбокс: Триггеры"),
                ("vc_ho", "Hitbox: Other", "Хитбокс: Прочие"),
                ("vc_tp", "Trajectory: Past Path", "Траектория: Пройденный путь"),
                ("vc_tf", "Trajectory: Future Path", "Траектория: Будущий путь"),
                ("vc_ta", "Trajectory: Action / Jump Dots", "Траектория: Точки нажатий"),
                ("vc_tg", "Trajectory: GM Object Paths", "Траектория: Пути GM Path"),
                ("vc_bn", "Input Button: Neutral", "Кнопка ввода: Обычная"),
                ("vc_bh", "Input Button: Held / Press", "Кнопка ввода: Зажата / Нажата"),
                ("vc_bc", "Input Button: Cactus-Release", "Кнопка ввода: Cactus-Release"),
            ];
            let mut ptrs: [&mut [f32; 3]; 12] = [
                &mut vc.hitbox_player,
                &mut vc.hitbox_hazard,
                &mut vc.hitbox_solid,
                &mut vc.hitbox_trigger,
                &mut vc.hitbox_other,
                &mut vc.traj_past,
                &mut vc.traj_future,
                &mut vc.traj_action,
                &mut vc.traj_gm_path,
                &mut vc.btn_neutral,
                &mut vc.btn_held,
                &mut vc.btn_cactus,
            ];
            for ((id, en, ru), col) in entries.into_iter().zip(ptrs.iter_mut()) {
                settings_changed |= ui.color_edit3(format!("{}##{}", tr(lang, en, ru), id), *col);
            }
        }

        if settings_changed {
            settings.save();
        }
        theme_changed
    }

    pub fn draw_studio_window(&mut self, ui: &imgui::Ui, settings: &mut ClientSettings) -> bool {
        if !settings.window_open {
            return false;
        }
        let mut open = settings.window_open;
        let mut theme_changed = false;
        let title = format!("{}###client_settings_win", tr(settings.language, "Client Settings", "Настройки клиента"));
        ui.window(title)
            .opened(&mut open)
            .position([430.0, 48.0], imgui::Condition::FirstUseEver)
            .size([390.0, 560.0], imgui::Condition::FirstUseEver)
            .build(|| {
                theme_changed = self.draw_contents(ui, settings);
            });
        if open != settings.window_open {
            settings.window_open = open;
            settings.save();
        }
        theme_changed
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
        cfg.save();

        let loaded = ClientSettings::load_or_default(&dir);
        assert_eq!(loaded.language, Language::Russian);
        assert_eq!(loaded.theme_preset, ThemePreset::Custom);
        assert!((loaded.custom_theme.rounding - 7.0).abs() < 0.2);
        assert!(loaded.saved_themes.contains_key("Green Neon"));
        assert!((loaded.visual_colors.hitbox_trigger[1] - 0.9).abs() < 0.02);
        assert!((loaded.visual_colors.traj_past[2] - 0.6).abs() < 0.02);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

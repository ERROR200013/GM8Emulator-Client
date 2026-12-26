use crate::{
    client_settings::{tr, Language},
    game::recording::window::{EmulatorContext, Openable, Window},
    imgui_key_utils::{ImGuiKeyDef, ImguiKeyCustomFunctions},
    imgui_utils::{TableColumnSetupCustomFunction, UiCustomFunction},
};
use imgui::{StyleVar, TableColumnFlags, TableColumnSetup, TableFlags};
use serde::{Deserialize, Serialize};
use serde_with::serde_as;
use std::{
    collections::BTreeMap,
    convert::From,
    default::Default,
    fmt::{Display, Error, Formatter},
    fs::File,
    path::Path,
};

#[derive(Ord, PartialOrd, Eq, PartialEq, Hash, Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Binding {
    Advance,
    Quicksave,
    Quickload,
    SelectNext,
    SelectPrevious,
    ToggleReadOnly,
    ToggleDirect,
    ToggleKeyboard,
    NextRand,
    ExportGmtas,
    ToggleMacros,
    SetMouse,
    StepBackward,
    StepForward,
    FuncPressRelease,
    FuncPressReleasePress,
    FuncTapEveryFrame,
    FuncCactusRelease,
    ToggleHoveredInput,
    ToggleTasAssist,
    ToggleFuturePreview,
    ToggleMagnifier,
    ToggleBulletPrediction,
    ToggleWindowTrick,
    WindowTrickArm,
    WindowTrickApplyAdvance,
    WindowTrickHold,
    WindowTrickReleaseAll,
    WindowTrickCancel,
    CameraLeft,
    CameraRight,
    CameraUp,
    CameraDown,
    CameraZoomIn,
    CameraZoomOut,
    CameraFit,
    CameraReset,
}

pub const WINDOW_TRICK_BINDINGS: &[Binding] = &[
    Binding::ToggleWindowTrick,
    Binding::WindowTrickArm,
    Binding::WindowTrickApplyAdvance,
    Binding::WindowTrickHold,
    Binding::WindowTrickReleaseAll,
    Binding::WindowTrickCancel,
];

impl Display for Binding {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        f.write_str(self.localized_label(Language::English))
    }
}

impl Binding {
    pub fn localized_label(&self, lang: Language) -> &'static str {
        match self {
            Self::Advance => tr(lang, "Advance Frame", "Следующий кадр"),
            Self::Quicksave => tr(lang, "Save Quicksave", "Быстрое сохранение"),
            Self::Quickload => tr(lang, "Load Quicksave", "Быстрая загрузка"),
            Self::SelectNext => tr(lang, "Select next savestate", "Следующий слот сохранения"),
            Self::SelectPrevious => tr(lang, "Select previous savestate", "Предыдущий слот сохранения"),
            Self::ToggleReadOnly => tr(lang, "Toggle Read-Only", "Переключить Read-Only"),
            Self::ToggleDirect => tr(lang, "Toggle direct/mouse input", "Переключить Direct / Mouse ввод"),
            Self::ToggleKeyboard => tr(lang, "Toggle full keyboard", "Полная / компактная клавиатура"),
            Self::NextRand => tr(lang, "Cycle RNG", "Прокрутить RNG"),
            Self::ExportGmtas => tr(lang, "Export .gmtas", "Экспорт .gmtas"),
            Self::ToggleMacros => tr(lang, "Toggle \"Run Macro\"", "Окно макросов"),
            Self::SetMouse => tr(lang, "Set Mouse", "Задать позицию мыши"),
            Self::StepBackward => tr(lang, "Frame Step Backward (-1)", "Степпер: -1 кадр назад"),
            Self::StepForward => tr(lang, "Frame Step Forward (+1)", "Степпер: +1 кадр вперёд"),
            Self::FuncPressRelease => tr(lang, "Input Fn: Press, Release", "Функция ввода: Press, Release"),
            Self::FuncPressReleasePress => tr(lang, "Input Fn: Press, Release, Press", "Функция ввода: Press, Release, Press"),
            Self::FuncTapEveryFrame => tr(lang, "Input Fn: Tap Every Frame", "Функция ввода: Tap Every Frame"),
            Self::FuncCactusRelease => tr(lang, "Input Fn: Cactus-Release", "Функция ввода: Cactus-Release"),
            Self::ToggleHoveredInput => tr(lang, "Mouse Hover: Toggle Input", "Режим мыши (наведение): Вкл/Выкл ввод"),
            Self::ToggleTasAssist => tr(lang, "Toggle TAS Assist / Solver", "Окно TAS Assist / Брутфорсер"),
            Self::ToggleFuturePreview => tr(lang, "Toggle Future Trajectory Preview", "Предсказание траектории (вкл/выкл)"),
            Self::ToggleMagnifier => tr(lang, "Toggle Pixel Magnifier", "Экранная лупа (вкл/выкл)"),
            Self::ToggleBulletPrediction => tr(lang, "Toggle Bullet Trajectory Prediction", "Предсказание траектории пуль (вкл/выкл)"),
            Self::ToggleWindowTrick => tr(lang, "Window Trick: Toggle Window", "Window Trick: Открыть/закрыть окно"),
            Self::WindowTrickArm => tr(lang, "Window Trick: Arm Next Frame", "Window Trick: Подготовить на кадр"),
            Self::WindowTrickApplyAdvance => tr(lang, "Window Trick: Apply & Advance +1", "Window Trick: Применить +1 кадр"),
            Self::WindowTrickHold => tr(lang, "Window Trick: Hold (Window Drag)", "Window Trick: Зажать (удержание окна)"),
            Self::WindowTrickReleaseAll => tr(lang, "Window Trick: Release All Keys", "Window Trick: Отпустить все клавиши"),
            Self::WindowTrickCancel => tr(lang, "Window Trick: Cancel Armed Jump", "Window Trick: Отменить скачок"),
            Self::CameraLeft => tr(lang, "Camera · Pan left", "Камера · Сдвиг влево"),
            Self::CameraRight => tr(lang, "Camera · Pan right", "Камера · Сдвиг вправо"),
            Self::CameraUp => tr(lang, "Camera · Pan up", "Камера · Сдвиг вверх"),
            Self::CameraDown => tr(lang, "Camera · Pan down", "Камера · Сдвиг вниз"),
            Self::CameraZoomIn => tr(lang, "Camera · Zoom in", "Камера · Приблизить"),
            Self::CameraZoomOut => tr(lang, "Camera · Zoom out", "Камера · Отдалить"),
            Self::CameraFit => tr(lang, "Camera · Fit room", "Камера · Показать комнату целиком"),
            Self::CameraReset => tr(lang, "Camera · Follow game", "Камера · Вернуться к игре"),
        }
    }

    pub fn default_binding(&self) -> Option<KeyCombination> {
        match self {
            Self::Advance => Some(KeyCombination::from(&vec![imgui::Key::Space])),
            Self::Quickload => Some(KeyCombination::from(&vec![imgui::Key::W])),
            Self::Quicksave => Some(KeyCombination::from(&vec![imgui::Key::Q])),
            Self::SelectNext => Some(KeyCombination::from(&vec![imgui::Key::ModShift, imgui::Key::Apostrophe])),
            Self::SelectPrevious => Some(KeyCombination::from(&vec![imgui::Key::ModShift, imgui::Key::Minus])),
            Self::ToggleReadOnly => Some(KeyCombination::from(&vec![imgui::Key::ModShift, imgui::Key::Alpha8])),
            Self::ToggleDirect => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::D])),
            Self::ToggleKeyboard => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::K])),
            Self::NextRand => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::R])),
            Self::ExportGmtas => {
                Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::ModShift, imgui::Key::E]))
            },
            Self::ToggleMacros => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::Alpha1])),
            Self::SetMouse => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::M])),
            Self::StepBackward => Some(KeyCombination::from(&vec![imgui::Key::X])),
            Self::StepForward => Some(KeyCombination::from(&vec![imgui::Key::C])),
            Self::FuncPressRelease => Some(KeyCombination::from(&vec![imgui::Key::Alpha1])),
            Self::FuncPressReleasePress => Some(KeyCombination::from(&vec![imgui::Key::Alpha2])),
            Self::FuncTapEveryFrame => Some(KeyCombination::from(&vec![imgui::Key::Alpha3])),
            Self::FuncCactusRelease => Some(KeyCombination::from(&vec![imgui::Key::Alpha4])),
            Self::ToggleHoveredInput => Some(KeyCombination::from(&vec![imgui::Key::V])),
            Self::ToggleTasAssist => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::T])),
            Self::ToggleFuturePreview => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::P])),
            Self::ToggleMagnifier => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::G])),
            Self::ToggleBulletPrediction => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::B])),
            Self::ToggleWindowTrick => Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::W])),
            Self::WindowTrickArm => Some(KeyCombination::from(&vec![imgui::Key::ModAlt, imgui::Key::W])),
            Self::WindowTrickApplyAdvance => {
                Some(KeyCombination::from(&vec![imgui::Key::ModCtrl, imgui::Key::ModAlt, imgui::Key::W]))
            },
            Self::WindowTrickHold => Some(KeyCombination::from(&vec![imgui::Key::F6])),
            Self::WindowTrickReleaseAll => Some(KeyCombination::from(&vec![imgui::Key::ModAlt, imgui::Key::R])),
            Self::WindowTrickCancel => Some(KeyCombination::from(&vec![imgui::Key::ModAlt, imgui::Key::Backspace])),
            Self::CameraLeft => Some(KeyCombination::from(&vec![imgui::Key::Keypad4])),
            Self::CameraRight => Some(KeyCombination::from(&vec![imgui::Key::Keypad6])),
            Self::CameraUp => Some(KeyCombination::from(&vec![imgui::Key::Keypad8])),
            Self::CameraDown => Some(KeyCombination::from(&vec![imgui::Key::Keypad2])),
            Self::CameraZoomIn => Some(KeyCombination::from(&vec![imgui::Key::PageUp])),
            Self::CameraZoomOut => Some(KeyCombination::from(&vec![imgui::Key::PageDown])),
            Self::CameraFit => Some(KeyCombination::from(&vec![imgui::Key::Home])),
            Self::CameraReset => Some(KeyCombination::from(&vec![imgui::Key::End])),
        }
    }
}

#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyCombination {
    ctrl: bool,
    alt: bool,
    shift: bool,
    #[serde_as(as = "Vec<ImGuiKeyDef>")]
    keycodes: Vec<imgui::Key>,
}

impl Display for KeyCombination {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result<(), Error> {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }

        for (index, key) in self.keycodes.iter().enumerate() {
            key.fmt(f)?;
            if index != self.keycodes.len() - 1 {
                f.write_str("+")?;
            }
        }

        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub struct Keybindings {
    #[serde(skip)]
    disable_bindings: bool,
    #[serde(skip)]
    bindings_disabled: bool,

    bindings: BTreeMap<Binding, Option<KeyCombination>>,
}

impl Keybindings {
    fn set_default_bindings(bindings: &mut BTreeMap<Binding, Option<KeyCombination>>) {
        // todo: find a way to iterate enums and automate this.
        macro_rules! insert {
            ($binding:expr) => {
                if !bindings.contains_key(&$binding) {
                    bindings.insert($binding, $binding.default_binding());
                }
            };
        }

        insert!(Binding::Advance);
        insert!(Binding::Quickload);
        insert!(Binding::Quicksave);
        insert!(Binding::SelectNext);
        insert!(Binding::SelectPrevious);
        insert!(Binding::ToggleReadOnly);
        insert!(Binding::ToggleDirect);
        insert!(Binding::ToggleKeyboard);
        insert!(Binding::NextRand);
        insert!(Binding::ExportGmtas);
        insert!(Binding::ToggleMacros);
        insert!(Binding::SetMouse);
        insert!(Binding::StepBackward);
        insert!(Binding::StepForward);
        insert!(Binding::FuncPressRelease);
        insert!(Binding::FuncPressReleasePress);
        insert!(Binding::FuncTapEveryFrame);
        insert!(Binding::FuncCactusRelease);
        insert!(Binding::ToggleHoveredInput);
        insert!(Binding::ToggleTasAssist);
        insert!(Binding::ToggleFuturePreview);
        insert!(Binding::ToggleMagnifier);
        insert!(Binding::ToggleBulletPrediction);
        insert!(Binding::ToggleWindowTrick);
        insert!(Binding::WindowTrickArm);
        insert!(Binding::WindowTrickApplyAdvance);
        insert!(Binding::WindowTrickHold);
        insert!(Binding::WindowTrickReleaseAll);
        insert!(Binding::WindowTrickCancel);
        insert!(Binding::CameraLeft);
        insert!(Binding::CameraRight);
        insert!(Binding::CameraUp);
        insert!(Binding::CameraDown);
        insert!(Binding::CameraZoomIn);
        insert!(Binding::CameraZoomOut);
        insert!(Binding::CameraFit);
        insert!(Binding::CameraReset);
    }

    pub fn keybind_pressed(&self, bind: Binding, frame: &imgui::Ui) -> bool {
        if self.bindings_disabled {
            false
        } else {
            match self.bindings.get(&bind) {
                Some(Some(keys)) => keys.pressed(frame),
                _ => false,
            }
        }
    }

    pub fn keybind_down(&self, bind: Binding, frame: &imgui::Ui) -> bool {
        if self.bindings_disabled {
            false
        } else {
            match self.bindings.get(&bind) {
                Some(Some(keys)) => keys.down(frame),
                _ => false,
            }
        }
    }

    pub fn keybind_contains_key(&self, bind: Binding, key: imgui::Key) -> bool {
        matches!(self.bindings.get(&bind), Some(Some(kc)) if kc.keycodes.contains(&key))
    }

    pub fn binding_display(&self, bind: Binding) -> String {
        match self.bindings.get(&bind) {
            Some(Some(kc)) => kc.to_string(),
            _ => "Not set".to_owned(),
        }
    }

    pub fn is_reserved_hotkey(&self, key: imgui::Key, frame: &imgui::Ui) -> bool {
        if self.bindings_disabled {
            return false;
        }
        const RESERVED: &[Binding] = &[
            Binding::Advance,
            Binding::Quicksave,
            Binding::Quickload,
            Binding::StepBackward,
            Binding::StepForward,
            Binding::FuncPressRelease,
            Binding::FuncPressReleasePress,
            Binding::FuncTapEveryFrame,
            Binding::FuncCactusRelease,
            Binding::ToggleWindowTrick,
            Binding::WindowTrickArm,
            Binding::WindowTrickApplyAdvance,
            Binding::WindowTrickHold,
            Binding::WindowTrickReleaseAll,
            Binding::WindowTrickCancel,
            Binding::CameraLeft,
            Binding::CameraRight,
            Binding::CameraUp,
            Binding::CameraDown,
            Binding::CameraZoomIn,
            Binding::CameraZoomOut,
            Binding::CameraFit,
            Binding::CameraReset,
        ];
        RESERVED.iter().any(|bind| {
            if let Some(Some(kc)) = self.bindings.get(bind) {
                kc.modifiers_match(frame)
                    && kc.keycodes.contains(&key)
                    && kc.keycodes.iter().all(|k| *k == key || frame.is_key_index_down(*k as _))
            } else {
                false
            }
        })
    }

    pub fn update_binding(&mut self, bind: Binding, keys: Option<KeyCombination>) {
        self.bindings.insert(bind, keys);
    }

    /// Update the bindings disabled state to ensure that bindings will be disabled until the next io update.
    pub fn update_disable_bindings(&mut self) {
        if !self.disable_bindings {
            self.bindings_disabled = false;
        }

        self.disable_bindings = false;
    }

    pub fn disable_bindings(&mut self) {
        self.bindings_disabled = true;
        self.disable_bindings = true;
    }

    pub fn reset_all_defaults(&mut self) {
        for (binding, slot) in &mut self.bindings {
            *slot = binding.default_binding();
        }
        Self::set_default_bindings(&mut self.bindings);
    }

    pub fn reset_subset_defaults(&mut self, subset: &[Binding]) {
        for bind in subset {
            self.bindings.insert(*bind, bind.default_binding());
        }
    }

    pub fn save_to_file(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = super::project_config_store::replace_with(path, |f| {
            use std::io::Write;
            let mut out = std::io::BufWriter::new(f);
            bincode::serialize_into(&mut out, self).map_err(std::io::Error::other)?;
            out.flush()
        }) {
            eprintln!("Warning: keybindings file was not saved to disk because of an error: {}", e);
        }
    }

    pub fn from_file_or_default(path: &Path) -> Self {
        let default_keybindings = Self::default();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let mut keybindings = if path.exists() {
            match File::open(path).ok().and_then(|f| bincode::deserialize_from(f).ok()) {
                Some(keybindings) => keybindings,
                None => {
                    println!("Warning: Couldn't parse key bindings. Using default bindings.");
                    default_keybindings
                },
            }
        } else {
            default_keybindings.save_to_file(path);
            default_keybindings
        };

        Self::set_default_bindings(&mut keybindings.bindings);
        keybindings
    }
}

impl Default for Keybindings {
    fn default() -> Self {
        let mut bindings = BTreeMap::new();
        Self::set_default_bindings(&mut bindings);
        Self {
            disable_bindings: false,
            bindings_disabled: false,
            bindings,
        }
    }
}

impl Openable<Self> for KeybindWindow {
    fn window_name() -> &'static str {
        "Keybindings"
    }

    fn open(_id: usize) -> Self {
        Self::new()
    }
}

impl Window for KeybindWindow {
    fn stored_kind(&self) -> Option<super::WindowKind> {
        Some(super::WindowKind::Keybindings)
    }

    fn name(&self) -> String {
        "Keybindings".to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let window_padding_style = info.frame.push_style_var(StyleVar::WindowPadding([4.0, 4.0]));
        let mut is_open = self.is_open;
        let mut drawn = false;
        let title = format!("{}###Keybindings", tr(lang, "Keybindings", "Горячие клавиши"));
        info.frame.window(&title).opened(&mut is_open).build(|| {
            drawn = true;
            let save_path = info.keybind_path.as_path();
            self.editor.draw_table(info.frame, info.keybindings, save_path, lang, "Keybindings##win_tbl");
        });
        self.is_open = is_open;
        if !is_open || !drawn {
            self.editor.cancel_capture();
        }
        window_padding_style.end();
    }

    fn is_open(&self) -> bool {
        self.is_open
    }

    fn on_focus_lost(&mut self) {
        self.editor.cancel_capture();
    }
}

pub struct KeybindEditorState {
    current_binding: Option<Binding>,
    current_keys: KeyCombination,
    last_keycodes: Vec<imgui::Key>,
}

impl KeybindEditorState {
    const CANCEL_COLOR: [f32; 4] = [0.5, 0.6, 0.7, 1.0];
    const CONTROL_BUTTON_WIDTH: f32 = 54.0;
    const CONTROL_BUTTON_HEIGHT: f32 = 20.0;

    pub fn new() -> Self {
        Self {
            last_keycodes: Vec::new(),
            current_binding: None,
            current_keys: KeyCombination {
                ctrl: false,
                alt: false,
                shift: false,
                keycodes: Vec::new(),
            },
        }
    }

    pub fn is_capturing(&self) -> bool {
        self.current_binding.is_some()
    }

    pub fn cancel_capture(&mut self) {
        self.current_binding = None;
        self.last_keycodes.clear();
        self.current_keys.keycodes.clear();
    }

    pub fn draw_table(
        &mut self,
        frame: &imgui::Ui,
        keybindings: &mut Keybindings,
        save_path: &Path,
        lang: Language,
        table_id: &str,
    ) -> bool {
        self.draw_table_internal(frame, keybindings, save_path, lang, table_id, None)
    }

    pub fn draw_filtered_table(
        &mut self,
        frame: &imgui::Ui,
        keybindings: &mut Keybindings,
        save_path: &Path,
        lang: Language,
        table_id: &str,
        filter: &[Binding],
    ) -> bool {
        self.draw_table_internal(frame, keybindings, save_path, lang, table_id, Some(filter))
    }

    fn draw_table_internal(
        &mut self,
        frame: &imgui::Ui,
        keybindings: &mut Keybindings,
        save_path: &Path,
        lang: Language,
        table_id: &str,
        filter: Option<&[Binding]>,
    ) -> bool {
        let mut modified = false;

        let reset_lbl = if filter.is_some() {
            format!(
                "{}###btn_reset_kb_{}",
                tr(lang, "Reset Section Hotkeys", "Сбросить бинды раздела"),
                table_id
            )
        } else {
            format!(
                "{}###btn_reset_kb",
                tr(lang, "Reset All Keybinds to Defaults", "Сбросить все бинды")
            )
        };
        if frame.small_button(&reset_lbl) {
            if let Some(subset) = filter {
                keybindings.reset_subset_defaults(subset);
            } else {
                keybindings.reset_all_defaults();
            }
            self.current_binding = None;
            modified = true;
        }
        frame.same_line();
        frame.text_disabled(tr(lang, "(Esc while setting = clear)", "(Esc при назначении = очистить)"));

        if let Some(table) = frame.begin_table_header_with_flags(
            table_id,
            [
                TableColumnSetup::new(tr(lang, "Action", "Действие")),
                TableColumnSetup::new(tr(lang, "Keybind", "Клавиша")),
                TableColumnSetup::with_flags_and_init_width_or_weight(
                    tr(lang, "Set", "Назн."),
                    TableColumnFlags::WIDTH_FIXED,
                    Self::CONTROL_BUTTON_WIDTH,
                ),
                TableColumnSetup::with_flags_and_init_width_or_weight(
                    tr(lang, "Clear", "Очист."),
                    TableColumnFlags::WIDTH_FIXED,
                    Self::CONTROL_BUTTON_WIDTH,
                ),
                TableColumnSetup::with_flags_and_init_width_or_weight(
                    tr(lang, "Default", "Сброс"),
                    TableColumnFlags::WIDTH_FIXED,
                    Self::CONTROL_BUTTON_WIDTH,
                ),
            ],
            TableFlags::ROW_BG | TableFlags::BORDERS,
        ) {
            for (binding, keys) in &mut keybindings.bindings {
                if let Some(subset) = filter {
                    if !subset.contains(binding) {
                        continue;
                    }
                }
                modified |= self.binding_entry(binding, keys, frame, lang);
            }
            table.end();
        }

        // Disable all bindings while recording a new one.
        if self.current_binding.is_some() {
            keybindings.disable_bindings();
            modified |= self.update_current_keys(frame, keybindings);
        }

        if modified {
            keybindings.save_to_file(save_path);
        }
        modified
    }

    fn binding_entry(
        &mut self,
        binding: &Binding,
        keys: &mut Option<KeyCombination>,
        frame: &imgui::Ui,
        lang: Language,
    ) -> bool {
        let mut modified = false;
        frame.table_next_column();
        frame.text(binding.localized_label(lang));

        frame.table_next_column();
        let is_setting_binding = self.current_binding == Some(*binding);
        let text = if is_setting_binding {
            if self.current_keys.is_valid() {
                frame.text_colored(Self::CANCEL_COLOR, self.current_keys.to_string());
            } else {
                frame.text_colored([1.0, 0.85, 0.35, 1.0], tr(lang, "Press key(s)...", "Нажмите клавишу..."));
            }
            tr(lang, "Cancel", "Отмена")
        } else {
            let name = keys
                .as_ref()
                .map(|kc| kc.to_string())
                .unwrap_or_else(|| tr(lang, "Not set", "Не задано").to_owned());
            frame.text(name);
            tr(lang, "Set", "Назн.")
        };

        frame.table_next_column();
        if frame.button_with_size(
            format!("{}###{}", text, binding),
            [Self::CONTROL_BUTTON_WIDTH, Self::CONTROL_BUTTON_HEIGHT],
        ) {
            if !is_setting_binding {
                self.current_binding = Some(*binding);
                self.last_keycodes.clear();
                self.current_keys = KeyCombination::from(&self.last_keycodes);
            } else {
                self.current_binding = None;
            }
        }

        frame.table_next_column();
        if frame.button_with_size(
            format!("{}###clr_{}", tr(lang, "Clear", "Очист."), binding),
            [Self::CONTROL_BUTTON_WIDTH, Self::CONTROL_BUTTON_HEIGHT],
        ) {
            *keys = None;
            if self.current_binding == Some(*binding) {
                self.current_binding = None;
            }
            modified = true;
        }

        frame.table_next_column();
        if frame.button_with_size(
            format!("{}###default{}", tr(lang, "Default", "Сброс"), binding),
            [Self::CONTROL_BUTTON_WIDTH, Self::CONTROL_BUTTON_HEIGHT],
        ) {
            *keys = binding.default_binding();
            if self.current_binding == Some(*binding) {
                self.current_binding = None;
            }
            modified = true;
        }
        modified
    }

    fn update_current_keys(&mut self, frame: &imgui::Ui, bindings: &mut Keybindings) -> bool {
        let Some(bind) = self.current_binding else {
            return false;
        };
        if frame.is_key_pressed(imgui::Key::Escape) {
            bindings.update_binding(bind, None);
            self.current_binding = None;
            return true;
        }
        let keys = frame.get_held_keys(false, true);
        if keys.is_empty() {
            if !self.last_keycodes.is_empty() && self.current_keys.is_valid() {
                bindings.update_binding(bind, Some(self.current_keys.clone()));
                self.current_binding = None;
                return true;
            }
        } else {
            let new_keys: Vec<imgui::Key> = keys
                .iter()
                .filter_map(|key| if !self.last_keycodes.contains(key) { Some(*key) } else { None })
                .collect();
            if !new_keys.is_empty() {
                self.last_keycodes = self
                    .last_keycodes
                    .iter()
                    .chain(new_keys.iter())
                    .filter_map(|key| if keys.contains(key) { Some(*key) } else { None })
                    .collect();
                self.current_keys = KeyCombination::from(&self.last_keycodes);
            }
        }
        false
    }
}

pub struct KeybindWindow {
    editor: KeybindEditorState,
    is_open: bool,
}

impl KeybindWindow {
    pub fn new() -> Self {
        Self {
            editor: KeybindEditorState::new(),
            is_open: true,
        }
    }
}

impl KeyCombination {
    fn modifiers_match(&self, frame: &imgui::Ui) -> bool {
        if (self.ctrl && !frame.io().key_ctrl)
            || (self.alt && !frame.io().key_alt)
            || (self.shift && !frame.io().key_shift)
        {
            return false;
        }
        if self.keycodes.len() == 1 && ((!self.ctrl && frame.io().key_ctrl) || (!self.alt && frame.io().key_alt)) {
            return false;
        }
        true
    }

    pub fn pressed(&self, frame: &imgui::Ui) -> bool {
        if !self.modifiers_match(frame) {
            return false;
        }
        let mut pressed = false;
        if self.keycodes.len() == 1 {
            pressed = frame.is_key_index_pressed(self.keycodes[0] as _);
        } else {
            for (i, key) in self.keycodes.iter().enumerate() {
                if i == self.keycodes.len() - 1 {
                    pressed = frame.is_key_index_pressed_no_repeat(*key as _);
                } else if !frame.is_key_index_down(*key as _) {
                    break;
                }
            }
        }
        pressed
    }

    pub fn down(&self, frame: &imgui::Ui) -> bool {
        if self.keycodes.is_empty() || !self.modifiers_match(frame) {
            return false;
        }
        self.keycodes.iter().all(|key| frame.is_key_index_down(*key as _))
    }

    pub fn is_valid(&self) -> bool {
        !self.keycodes.is_empty()
    }
}

impl From<&Vec<imgui::Key>> for KeyCombination {
    fn from(keys: &Vec<imgui::Key>) -> Self {
        let ctrl = keys.iter().any(|b| match b {
            imgui::Key::LeftCtrl | imgui::Key::RightCtrl | imgui::Key::ModCtrl | imgui::Key::ReservedForModCtrl => true,
            _ => false,
        });
        let shift = keys.iter().any(|b| match b {
            imgui::Key::LeftShift | imgui::Key::RightShift | imgui::Key::ModShift | imgui::Key::ReservedForModShift => {
                true
            },
            _ => false,
        });
        let alt = keys.iter().any(|b| match b {
            imgui::Key::LeftAlt | imgui::Key::RightAlt | imgui::Key::ModAlt | imgui::Key::ReservedForModAlt => true,
            _ => false,
        });

        Self {
            ctrl,
            shift,
            alt,
            keycodes: keys
                .iter()
                .filter_map(|button| match button {
                    imgui::Key::LeftCtrl
                    | imgui::Key::RightCtrl
                    | imgui::Key::ModCtrl
                    | imgui::Key::ReservedForModCtrl
                    | imgui::Key::LeftShift
                    | imgui::Key::RightShift
                    | imgui::Key::ModShift
                    | imgui::Key::ReservedForModShift
                    | imgui::Key::LeftAlt
                    | imgui::Key::RightAlt
                    | imgui::Key::ModAlt
                    | imgui::Key::ReservedForModAlt => None,
                    b => Some(*b),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn new_bindings_preserve_legacy_bincode_and_populate_defaults() {
        let mut legacy = BTreeMap::new();
        legacy.insert(Binding::Advance, Binding::Advance.default_binding());
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("opengmk_kb_test_{}.cfg", nanos));
        let kb = Keybindings {
            disable_bindings: false,
            bindings_disabled: false,
            bindings: legacy,
        };
        kb.save_to_file(&path);

        let loaded = Keybindings::from_file_or_default(&path);
        assert!(loaded.bindings.contains_key(&Binding::Advance));
        assert_eq!(loaded.binding_display(Binding::ToggleTasAssist), "Ctrl+T");
        assert_eq!(loaded.binding_display(Binding::ToggleFuturePreview), "Ctrl+P");
        assert_eq!(loaded.binding_display(Binding::ToggleMagnifier), "Ctrl+G");
        assert_eq!(loaded.binding_display(Binding::ToggleWindowTrick), "Ctrl+W");
        assert_eq!(loaded.binding_display(Binding::WindowTrickArm), "Alt+W");
        assert_eq!(loaded.binding_display(Binding::WindowTrickApplyAdvance), "Ctrl+Alt+W");
        assert_eq!(loaded.binding_display(Binding::WindowTrickHold), "F6");
        assert_eq!(loaded.binding_display(Binding::WindowTrickReleaseAll), "Alt+R");
        assert_eq!(loaded.binding_display(Binding::WindowTrickCancel), "Alt+Backspace");
        assert_eq!(loaded.binding_display(Binding::CameraFit), "Home");
        assert_eq!(loaded.binding_display(Binding::CameraReset), "End");

        let mut custom = loaded;
        custom.update_binding(Binding::WindowTrickHold, None);
        assert_eq!(custom.binding_display(Binding::WindowTrickHold), "Not set");
        custom.reset_subset_defaults(WINDOW_TRICK_BINDINGS);
        assert_eq!(custom.binding_display(Binding::WindowTrickHold), "F6");

        let _ = std::fs::remove_file(&path);
    }
}

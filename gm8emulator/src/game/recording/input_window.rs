use crate::{
    game::recording::{
        self,
        keybinds::Binding,
        window::{EmulatorContext, Window},
        InputMode, KeyState,
    },
    imgui_utils::*,
    input,
    types::Colour,
};
use imgui::StyleColor;
use ramen::input::Key;

pub enum ContextMenuType {
    Key(Key),
    Mouse(i8),
}

pub struct InputWindows {
    context_menu_type: Option<ContextMenuType>,
    request_context_menu: bool,
}

// Keyboard & Mouse window
impl Window for InputWindows {
    fn name(&self) -> String {
        "Input".to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        self.show_input_windows(info);
    }

    fn is_open(&self) -> bool {
        true
    }

    fn show_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        self.display_context_menu(info)
    }

    fn context_menu_close(&mut self) {
        self.context_menu_type = None;
    }
}

// Keyboard window
impl InputWindows {
    pub fn new() -> Self {
        InputWindows {
            context_menu_type: None,
            request_context_menu: false,
        }
    }

    fn request_context_menu(&mut self, menu_type: ContextMenuType) {
        self.context_menu_type = Some(menu_type);
        self.request_context_menu = true;
    }

    fn show_input_windows(&mut self, info: &mut EmulatorContext) {
        let config = &info.config;
        let lang = info.client_settings.language;
        let frame = info.frame;

        frame
            .window(if config.full_keyboard {
                if lang == crate::client_settings::Language::Russian {
                    "Клавиатура###FullKeyboard"
                } else {
                    "Keyboard###FullKeyboard"
                }
            } else if lang == crate::client_settings::Language::Russian {
                "Клавиатура###SimpleKeyboard"
            } else {
                "Keyboard###SimpleKeyboard"
            })
            .resizable(false)
            .scroll_bar(false)
            .scrollable(false)
            .position(if config.full_keyboard { [8.0, 350.0] } else { [50.0, 354.0] }, imgui::Condition::FirstUseEver)
            .size(if config.full_keyboard { [917.0, 362.0] } else { [365.0, 192.0] }, imgui::Condition::Always)
            .size_constraints(if config.full_keyboard { [440.0, 200.0] } else { [201.0, 122.0] }, [-1.0, -1.0])
            .build(|| {
                self.render_keyboard_window(info);
            });

        frame
            .window(crate::client_settings::tr(lang, "Mouse###Mouse", "Мышь###Mouse"))
            .position([2.0, 210.0], imgui::Condition::FirstUseEver)
            .size([300.0, 138.0], imgui::Condition::Always)
            .build(|| self.render_mouse_window(info));

        if self.request_context_menu {
            if !info.request_context_menu() {
                self.context_menu_type = None;
            }
            self.request_context_menu = false;
        }
    }

    /// Renders the keyboard state menu into an imgui window
    fn render_keyboard_window(&mut self, info: &mut EmulatorContext) {
        let win_frame_height = info.win_frame_height;
        let win_padding = info.win_padding;
        let dummy_col = crate::client_settings::VisualColors::to_colour(info.client_settings.visual_colors.btn_neutral);
        let frame = info.frame;

        if info.config.full_keyboard {
            frame.rect(
                Vec2(0.0, win_frame_height) + Vec2::from(frame.window_pos()),
                Vec2(frame.window_size()[0], win_frame_height + 20.0) + Vec2::from(frame.window_pos()),
                Colour::new(0.14, 0.14, 0.14),
                255,
            );

            let content_min = win_padding + Vec2(0.0, win_frame_height * 2.0);
            let content_max = Vec2::from(frame.window_size()) - win_padding;

            let mut cur_x = content_min.0;
            let mut cur_y = content_min.1;
            let left_part_edge = ((content_max.0 - content_min.0) * (15.0 / 18.5)).floor();
            let button_width = ((left_part_edge - content_min.0 - 14.0) / 15.0).floor();
            let button_height = ((content_max.1 - content_min.1 - 4.0 - (win_padding.1 * 2.0)) / 6.5).floor();
            let button_size = Vec2(button_width, button_height);
            self.render_keyboard_button(
                info,
                "Esc",
                Vec2((button_width * 1.5).floor(), button_height),
                cur_x,
                cur_y,
                Key::Escape,
            );
            cur_x = left_part_edge - (button_width * 12.0 + 11.0);
            self.render_keyboard_button(info, "F1", button_size, cur_x, cur_y, Key::F1);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F2", button_size, cur_x, cur_y, Key::F2);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F3", button_size, cur_x, cur_y, Key::F3);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F4", button_size, cur_x, cur_y, Key::F4);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F5", button_size, cur_x, cur_y, Key::F5);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F6", button_size, cur_x, cur_y, Key::F6);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F7", button_size, cur_x, cur_y, Key::F7);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F8", button_size, cur_x, cur_y, Key::F8);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F9", button_size, cur_x, cur_y, Key::F9);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F10", button_size, cur_x, cur_y, Key::F10);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F11", button_size, cur_x, cur_y, Key::F11);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F12", button_size, cur_x, cur_y, Key::F12);
            cur_x = content_max.0 - (button_width * 3.0 + 2.0);
            self.render_keyboard_button(info, "PrSc", button_size, cur_x, cur_y, Key::PrintScreen);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "ScrLk", button_size, cur_x, cur_y, Key::ScrollLock);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Pause", button_size, cur_x, cur_y, Key::Pause);
            cur_x = content_min.0;
            cur_y = (content_max.1 - (win_padding.1 * 2.0)).ceil() - (button_height * 5.0 + 4.0);
            self.render_dummy_button(frame, "`", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "1", button_size, cur_x, cur_y, Key::Alpha1);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "2", button_size, cur_x, cur_y, Key::Alpha2);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "3", button_size, cur_x, cur_y, Key::Alpha3);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "4", button_size, cur_x, cur_y, Key::Alpha4);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "5", button_size, cur_x, cur_y, Key::Alpha5);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "6", button_size, cur_x, cur_y, Key::Alpha6);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "7", button_size, cur_x, cur_y, Key::Alpha7);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "8", button_size, cur_x, cur_y, Key::Alpha8);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "9", button_size, cur_x, cur_y, Key::Alpha9);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "0", button_size, cur_x, cur_y, Key::Alpha0);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "-", button_size, cur_x, cur_y, Key::Minus);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "=", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(
                info,
                "Back",
                Vec2(left_part_edge - cur_x, button_height),
                cur_x,
                cur_y,
                Key::Backspace,
            );
            cur_x = content_max.0 - (button_width * 3.0 + 2.0);
            self.render_keyboard_button(info, "Ins", button_size, cur_x, cur_y, Key::Insert);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Home", button_size, cur_x, cur_y, Key::Home);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "PgUp", button_size, cur_x, cur_y, Key::PageUp);
            cur_x = content_min.0;
            cur_y += button_height + 1.0;
            self.render_keyboard_button(
                info,
                "Tab",
                Vec2((button_width * 1.5).floor(), button_height),
                cur_x,
                cur_y,
                Key::Tab,
            );
            cur_x += (button_width * 1.5).floor() + 1.0;
            self.render_keyboard_button(info, "Q", button_size, cur_x, cur_y, Key::Q);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "W", button_size, cur_x, cur_y, Key::W);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "E", button_size, cur_x, cur_y, Key::E);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "R", button_size, cur_x, cur_y, Key::R);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "T", button_size, cur_x, cur_y, Key::T);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Y", button_size, cur_x, cur_y, Key::Y);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "U", button_size, cur_x, cur_y, Key::U);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "I", button_size, cur_x, cur_y, Key::I);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "O", button_size, cur_x, cur_y, Key::O);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "P", button_size, cur_x, cur_y, Key::P);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "[", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "]", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(
                info,
                "Enter",
                Vec2(left_part_edge - cur_x, button_height * 2.0 + 1.0),
                cur_x,
                cur_y,
                Key::Return,
            );
            cur_x = content_max.0 - (button_width * 3.0 + 2.0);
            self.render_keyboard_button(info, "Del", button_size, cur_x, cur_y, Key::Delete);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "End", button_size, cur_x, cur_y, Key::End);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "PgDn", button_size, cur_x, cur_y, Key::PageDown);
            cur_x = content_min.0;
            cur_y += button_height + 1.0;
            self.render_keyboard_button(
                info,
                "Caps",
                Vec2((button_width * 1.5).floor(), button_height),
                cur_x,
                cur_y,
                Key::CapsLock,
            );
            cur_x += (button_width * 1.5).floor() + 1.0;
            self.render_keyboard_button(info, "A", button_size, cur_x, cur_y, Key::A);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "S", button_size, cur_x, cur_y, Key::S);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "D", button_size, cur_x, cur_y, Key::D);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "F", button_size, cur_x, cur_y, Key::F);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "G", button_size, cur_x, cur_y, Key::G);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "H", button_size, cur_x, cur_y, Key::H);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "J", button_size, cur_x, cur_y, Key::J);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "K", button_size, cur_x, cur_y, Key::K);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "L", button_size, cur_x, cur_y, Key::L);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, ";", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "'", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "#", button_size, cur_x, cur_y, dummy_col);
            cur_x = content_min.0;
            cur_y += button_height + 1.0;
            self.render_keyboard_button(
                info,
                "Shift",
                Vec2(button_width * 2.0, button_height),
                cur_x,
                cur_y,
                Key::LeftShift,
            );
            cur_x += button_width * 2.0 + 1.0;
            self.render_dummy_button(frame, "\\", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Z", button_size, cur_x, cur_y, Key::Z);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "X", button_size, cur_x, cur_y, Key::X);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "C", button_size, cur_x, cur_y, Key::C);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "V", button_size, cur_x, cur_y, Key::V);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "B", button_size, cur_x, cur_y, Key::B);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "N", button_size, cur_x, cur_y, Key::N);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "M", button_size, cur_x, cur_y, Key::M);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, ",", button_size, cur_x, cur_y, Key::Comma);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, ".", button_size, cur_x, cur_y, Key::Period);
            cur_x += button_width + 1.0;
            self.render_dummy_button(frame, "/", button_size, cur_x, cur_y, dummy_col);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(
                info,
                "RShift",
                Vec2(left_part_edge - cur_x, button_height),
                cur_x,
                cur_y,
                Key::RightShift,
            );
            cur_x = content_min.0;
            cur_y += button_height + 1.0;
            self.render_keyboard_button(
                info,
                "Ctrl",
                Vec2((button_width * 1.5).floor(), button_height),
                cur_x,
                cur_y,
                Key::LeftControl,
            );
            cur_x += (button_width * 1.5).floor() + 1.0;
            self.render_keyboard_button(info, "Win", button_size, cur_x, cur_y, Key::LeftSuper);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Alt", button_size, cur_x, cur_y, Key::LeftAlt);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(
                info,
                "Space",
                Vec2((left_part_edge - cur_x) - (button_width * 3.5 + 3.0).floor(), button_height),
                cur_x,
                cur_y,
                Key::Space,
            );
            cur_x = left_part_edge - (button_width * 3.5 + 2.0).floor();
            self.render_keyboard_button(info, "RAlt", button_size, cur_x, cur_y, Key::RightAlt);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "Pg", button_size, cur_x, cur_y, Key::Applications);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(
                info,
                "RCtrl",
                Vec2(left_part_edge - cur_x, button_height),
                cur_x,
                cur_y,
                Key::RightControl,
            );
            cur_x = content_max.0 - (button_width * 3.0 + 2.0);
            self.render_keyboard_button(info, "<", button_size, cur_x, cur_y, Key::LeftArrow);
            cur_x += button_width + 1.0;
            self.render_keyboard_button(info, "v", button_size, cur_x, cur_y, Key::DownArrow);
            cur_y -= button_height + 1.0;
            self.render_keyboard_button(info, "^", button_size, cur_x, cur_y, Key::UpArrow);
            cur_x += button_width + 1.0;
            cur_y += button_height + 1.0;
            self.render_keyboard_button(info, ">", button_size, cur_x, cur_y, Key::RightArrow);
        } else {
            frame.rect(
                Vec2(0.0, win_frame_height) + Vec2::from(frame.window_pos()),
                Vec2(frame.window_size()[0], win_frame_height + 20.0) + Vec2::from(frame.window_pos()),
                Colour::new(0.14, 0.14, 0.14),
                255,
            );
            let content_min = win_padding + Vec2(0.0, win_frame_height * 2.0);
            let content_max = Vec2::from(frame.window_size()) - win_padding;

            let button_width = (((content_max.0 - content_min.0) - 2.0) / 6.0).floor();
            let button_height = ((content_max.1 - content_min.1) / 2.5).floor();
            let button_size = Vec2(button_width, button_height);
            let arrows_left_bound =
                content_min.0 + ((content_max.0 - content_min.0) / 2.0 - (button_width * 1.5)).floor();
            self.render_keyboard_button(
                info,
                "<",
                button_size,
                arrows_left_bound,
                content_max.1 - button_height - 8.0,
                Key::LeftArrow,
            );
            self.render_keyboard_button(
                info,
                "v",
                button_size,
                arrows_left_bound + button_width + 1.0,
                content_max.1 - button_height - 8.0,
                Key::DownArrow,
            );
            self.render_keyboard_button(
                info,
                ">",
                button_size,
                arrows_left_bound + (button_width * 2.0 + 2.0),
                content_max.1 - button_height - 8.0,
                Key::RightArrow,
            );
            self.render_keyboard_button(
                info,
                "^",
                button_size,
                arrows_left_bound + button_width + 1.0,
                content_max.1 - (button_height * 2.0) - 9.0,
                Key::UpArrow,
            );
            self.render_keyboard_button(info, "R", button_size, content_min.0, content_min.1, Key::R);
            self.render_keyboard_button(
                info,
                "Shift",
                button_size,
                content_min.0,
                content_max.1 - button_height - 8.0,
                Key::LeftShift,
            );
            self.render_keyboard_button(info, "F2", button_size, content_max.0 - button_width, content_min.1, Key::F2);
            self.render_keyboard_button(
                info,
                "Z",
                button_size,
                content_max.0 - button_width,
                content_max.1 - button_height - 8.0,
                Key::Z,
            );
        }
    }

    /// Renders the mouse state menu into an imgui window
    fn render_mouse_window(&mut self, info: &mut EmulatorContext) {
        let lang = info.client_settings.language;
        let frame = info.frame;

        frame.rect(
            Vec2(0.0, info.win_frame_height) + Vec2::from(frame.window_pos()),
            Vec2(frame.window_size()[0], info.win_frame_height + 20.0) + Vec2::from(frame.window_pos()),
            Colour::new(0.14, 0.14, 0.14),
            255,
        );

        let button_size = Vec2(40.0, 40.0);
        self.render_mouse_button(info, "Left", button_size, 4.0, 65.0, 0);
        self.render_mouse_button(info, "Middle", button_size, 48.0, 65.0, 2);
        self.render_mouse_button(info, "Right", button_size, 92.0, 65.0, 1);
        let set_mouse_lbl = format!("{}##btn_set_mouse", crate::client_settings::tr(lang, "Set Mouse", "Позиция мыши"));
        if frame.button_with_size_and_pos(&set_mouse_lbl, Vec2(150.0, 20.0), Vec2(150.0, 50.0))
            || info.keybind_pressed(Binding::SetMouse)
        {
            if *info.game_running {
                *info.setting_mouse_pos = true;
            } else {
                *info.err_string = Some(
                    crate::client_settings::tr(
                        lang,
                        "The game is not running. Please load a savestate.",
                        "Игра не запущена. Пожалуйста, загрузите сохранение.",
                    )
                    .to_owned(),
                );
            }
        }

        if let Some((x, y)) = info.new_mouse_pos {
            let color_stack = frame.push_style_color(StyleColor::Text, [1.0, 0.5, 0.5, 1.0]);
            frame.text_centered(&format!("x: {}*", x), Vec2(225.0, 80.0));
            frame.text_centered(&format!("y: {}*", y), Vec2(225.0, 96.0));
            color_stack.end();
        } else {
            frame.text_centered(&format!("x: {}", info.game.input.mouse_x()), Vec2(225.0, 80.0));
            frame.text_centered(&format!("y: {}", info.game.input.mouse_y()), Vec2(225.0, 96.0));
        }
    }

    /// Renders a single keyboard control button
    fn render_keyboard_button(
        &mut self,
        info: &mut EmulatorContext,
        name: &str,
        size: Vec2<f32>,
        x: f32,
        y: f32,
        code: ramen::input::Key,
    ) {
        let EmulatorContext {
            frame,
            keyboard_state,
            armed_special,
            config,
            keybindings,
            record_settings,
            client_settings,
            ..
        } = info;

        let vk = input::ramen2vk(code);
        let phys_key = record_settings.physical_key_for(code);
        let state = &mut keyboard_state[usize::from(vk)];
        let clicked = frame.invisible_button_with_size_and_pos(name, size, Vec2(x, y));
        let hovered = frame.is_item_hovered();
        let active_special = if keybindings.keybind_down(Binding::FuncPressRelease, frame) {
            Some(recording::SpecialInputFunc::PressRelease)
        } else if keybindings.keybind_down(Binding::FuncPressReleasePress, frame) {
            Some(recording::SpecialInputFunc::PressReleasePress)
        } else if keybindings.keybind_down(Binding::FuncTapEveryFrame, frame) {
            Some(recording::SpecialInputFunc::TapEveryFrame)
        } else if keybindings.keybind_down(Binding::FuncCactusRelease, frame) {
            Some(recording::SpecialInputFunc::CactusRelease)
        } else {
            None
        };
        let pressed_special = if keybindings.keybind_pressed(Binding::FuncPressRelease, frame) {
            Some(recording::SpecialInputFunc::PressRelease)
        } else if keybindings.keybind_pressed(Binding::FuncPressReleasePress, frame) {
            Some(recording::SpecialInputFunc::PressReleasePress)
        } else if keybindings.keybind_pressed(Binding::FuncTapEveryFrame, frame) {
            Some(recording::SpecialInputFunc::TapEveryFrame)
        } else if keybindings.keybind_pressed(Binding::FuncCactusRelease, frame) {
            Some(recording::SpecialInputFunc::CactusRelease)
        } else {
            None
        };

        match config.input_mode {
            InputMode::Mouse => {
                if clicked {
                    if let Some(func) = active_special {
                        state.apply_special(func);
                        armed_special[usize::from(vk)] = state.badge().is_some();
                    } else {
                        state.click();
                        armed_special[usize::from(vk)] = false;
                    }
                } else if hovered && !frame.io().want_text_input {
                    let toggle_pressed = keybindings.keybind_pressed(Binding::ToggleHoveredInput, frame);
                    let own_key_pressed = !keybindings.is_reserved_hotkey(phys_key, frame)
                        && !record_settings.is_physical_hijacked_by_other_slot(code, phys_key)
                        && frame.is_key_pressed(phys_key);
                    apply_hover_bind_in_mouse_mode(
                        state,
                        &mut armed_special[usize::from(vk)],
                        true,
                        toggle_pressed,
                        own_key_pressed,
                        pressed_special,
                    );
                }
                if frame.is_mouse_clicked(imgui::MouseButton::Right) && hovered {
                    frame.focus_current_window();
                    self.request_context_menu(ContextMenuType::Key(code));
                }
                if frame.is_mouse_clicked(imgui::MouseButton::Middle) && hovered {
                    frame.focus_current_window();
                    *state = if state.is_held() { KeyState::HeldWillDouble } else { KeyState::NeutralWillDouble };
                    armed_special[usize::from(vk)] = state.badge().is_some();
                }
            },
            InputMode::Direct => {
                let skip_direct = keybindings.is_reserved_hotkey(phys_key, frame)
                    || record_settings.is_physical_hijacked_by_other_slot(code, phys_key)
                    || active_special.is_some();
                if !skip_direct {
                    if frame.is_key_pressed(phys_key) {
                        *state = match state {
                            // if neutral and setting would stay neutral => will press
                            KeyState::Neutral | KeyState::NeutralWillDouble | KeyState::NeutralWillCactus => {
                                KeyState::NeutralWillPress
                            },
                            // if held but would release => keep held
                            KeyState::HeldWillRelease | KeyState::HeldWillTriple => KeyState::Held,
                            // otherwise just keep the state
                            _ => *state,
                        };
                        armed_special[usize::from(vk)] = false;
                    } else if frame.is_key_released(phys_key) && !armed_special[usize::from(vk)] {
                        *state = match state {
                            // if held and setting would stay held => will release
                            KeyState::Held | KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                                KeyState::HeldWillRelease
                            },
                            // if neutral but would press => keep neutral
                            KeyState::NeutralWillPress | KeyState::NeutralWillTriple => KeyState::Neutral,
                            // otherwise just keep the state
                            _ => *state,
                        };
                    }
                }
            },
        }
        state.draw_keystate_colored(*frame, Vec2(x, y), size, &client_settings.visual_colors);
        if hovered && matches!(config.input_mode, InputMode::Mouse) {
            let wp = Vec2::from(frame.window_pos());
            frame.rect_outline(Vec2(x, y) + wp, Vec2(x, y) + size + wp, Colour::new(1.0, 0.92, 0.45), u8::MAX);
        }
        frame.text_centered(name, Vec2(x, y) + Vec2(size.0 / 2.0, size.1 / 2.0));
        if let Some(badge) = state.badge() {
            let win_pos = Vec2::from(frame.window_pos());
            let bpos = Vec2(x + 2.0, y + size.1 - 13.0) + win_pos;
            frame
                .get_window_draw_list()
                .add_text([bpos.0, bpos.1], imgui::ImColor32::from_rgba(255, 255, 150, 245), badge);
        }
        if hovered {
            frame.set_cursor_pos([8.0, 22.0]);
            frame.text(state.repr_localized(client_settings.language));
        }
    }

    /// Renders a single mouse control button
    fn render_mouse_button(
        &mut self,
        info: &mut EmulatorContext,
        name: &str,
        size: Vec2<f32>,
        x: f32,
        y: f32,
        button: i8,
    ) {
        let EmulatorContext {
            frame,
            mouse_state,
            armed_mouse_special,
            config,
            keybindings,
            client_settings,
            ..
        } = info;

        let idx = button as usize;
        let state: &mut KeyState = &mut mouse_state[idx];
        let clicked = frame.invisible_button_with_size_and_pos(name, size, Vec2(x, y));
        let hovered = frame.is_item_hovered();
        let active_special = if keybindings.keybind_down(Binding::FuncPressRelease, frame) {
            Some(recording::SpecialInputFunc::PressRelease)
        } else if keybindings.keybind_down(Binding::FuncPressReleasePress, frame) {
            Some(recording::SpecialInputFunc::PressReleasePress)
        } else if keybindings.keybind_down(Binding::FuncTapEveryFrame, frame) {
            Some(recording::SpecialInputFunc::TapEveryFrame)
        } else if keybindings.keybind_down(Binding::FuncCactusRelease, frame) {
            Some(recording::SpecialInputFunc::CactusRelease)
        } else {
            None
        };
        let pressed_special = if keybindings.keybind_pressed(Binding::FuncPressRelease, frame) {
            Some(recording::SpecialInputFunc::PressRelease)
        } else if keybindings.keybind_pressed(Binding::FuncPressReleasePress, frame) {
            Some(recording::SpecialInputFunc::PressReleasePress)
        } else if keybindings.keybind_pressed(Binding::FuncTapEveryFrame, frame) {
            Some(recording::SpecialInputFunc::TapEveryFrame)
        } else if keybindings.keybind_pressed(Binding::FuncCactusRelease, frame) {
            Some(recording::SpecialInputFunc::CactusRelease)
        } else {
            None
        };

        if clicked {
            if let Some(func) = active_special {
                state.apply_special(func);
                armed_mouse_special[idx] = state.badge().is_some();
            } else {
                state.click();
                armed_mouse_special[idx] = false;
            }
        } else if hovered && matches!(config.input_mode, InputMode::Mouse) && !frame.io().want_text_input {
            let toggle_pressed = keybindings.keybind_pressed(Binding::ToggleHoveredInput, frame);
            apply_hover_bind_in_mouse_mode(
                state,
                &mut armed_mouse_special[idx],
                true,
                toggle_pressed,
                false,
                pressed_special,
            );
        }
        if frame.is_mouse_clicked(imgui::MouseButton::Right) && hovered {
            frame.focus_current_window();
            self.request_context_menu(ContextMenuType::Mouse(button));
        }
        if frame.is_mouse_clicked(imgui::MouseButton::Middle) && hovered {
            frame.focus_current_window();
            *state = if state.is_held() { KeyState::HeldWillDouble } else { KeyState::NeutralWillDouble };
            armed_mouse_special[idx] = state.badge().is_some();
        }
        state.draw_keystate_colored(*frame, Vec2(x, y), size, &client_settings.visual_colors);
        if hovered && matches!(config.input_mode, InputMode::Mouse) {
            let wp = Vec2::from(frame.window_pos());
            frame.rect_outline(Vec2(x, y) + wp, Vec2(x, y) + size + wp, Colour::new(1.0, 0.92, 0.45), u8::MAX);
        }
        frame.text_centered(name, Vec2(x, y) + Vec2(size.0 / 2.0, size.1 / 2.0));
        if let Some(badge) = state.badge() {
            let win_pos = Vec2::from(frame.window_pos());
            let bpos = Vec2(x + 2.0, y + size.1 - 13.0) + win_pos;
            frame
                .get_window_draw_list()
                .add_text([bpos.0, bpos.1], imgui::ImColor32::from_rgba(255, 255, 150, 245), badge);
        }
        if hovered {
            frame.set_cursor_pos([8.0, 22.0]);
            frame.text(state.repr_localized(client_settings.language));
        }
    }

    /// Renders a single "dummy" button which does nothing, used only to fill space on the keyboard layout
    fn render_dummy_button(
        &mut self,
        frame: &imgui::Ui,
        name: &str,
        size: Vec2<f32>,
        x: f32,
        y: f32,
        neutral_col: Colour,
    ) {
        let pos = Vec2::from(frame.window_pos());
        frame.invisible_button_with_size_and_pos(name, size, Vec2(x, y));
        frame.rect(Vec2(x, y) + pos, Vec2(x, y) + size + pos, neutral_col, 190);
        frame.rect_outline(Vec2(x, y) + pos, Vec2(x, y) + size + pos, Colour::new(0.4, 0.4, 0.65), u8::MAX);
        frame.text_centered(name, Vec2(x, y) + Vec2(size.0 / 2.0, size.1 / 2.0));
    }

    fn display_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        let lang = info.client_settings.language;
        match self.context_menu_type {
            Some(ContextMenuType::Key(key)) => {
                let vk = usize::from(input::ramen2vk(key));
                let key_state = &mut info.keyboard_state[vk];
                let keep_open = key_state.menu_localized(info.frame, lang);
                if !keep_open {
                    info.armed_special[vk] = key_state.badge().is_some();
                }
                keep_open
            },
            Some(ContextMenuType::Mouse(button)) => {
                let idx = button as usize;
                let key_state = &mut info.mouse_state[idx];
                let keep_open = key_state.menu_localized(info.frame, lang);
                if !keep_open {
                    info.armed_mouse_special[idx] = key_state.badge().is_some();
                }
                keep_open
            },
            None => false,
        }
    }
}

pub fn apply_hover_bind_in_mouse_mode(
    state: &mut KeyState,
    armed_flag: &mut bool,
    hovered: bool,
    toggle_bind_pressed: bool,
    own_key_pressed: bool,
    pressed_special: Option<recording::SpecialInputFunc>,
) -> bool {
    if !hovered {
        return false;
    }
    if let Some(func) = pressed_special {
        state.apply_special(func);
        *armed_flag = state.badge().is_some();
        true
    } else if toggle_bind_pressed || own_key_pressed {
        state.click();
        *armed_flag = false;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::apply_hover_bind_in_mouse_mode;
    use crate::game::recording::{KeyState, SpecialInputFunc};

    #[test]
    fn hover_bind_in_mouse_mode_applies_toggle_and_special_functions() {
        let mut ks = KeyState::Neutral;
        let mut armed = false;

        // Nothing happens when not hovered
        assert!(!apply_hover_bind_in_mouse_mode(
            &mut ks,
            &mut armed,
            false,
            true,
            true,
            Some(SpecialInputFunc::PressRelease),
        ));
        assert!(matches!(ks, KeyState::Neutral));
        assert!(!armed);

        // Hover + special function arms it for the next frame
        assert!(apply_hover_bind_in_mouse_mode(
            &mut ks,
            &mut armed,
            true,
            false,
            false,
            Some(SpecialInputFunc::PressReleasePress),
        ));
        assert!(matches!(ks, KeyState::NeutralWillTriple));
        assert!(armed);
        assert_eq!(ks.badge(), Some("P-R-P"));

        // Hover + ToggleHoveredInput clicks/resets back cleanly
        assert!(apply_hover_bind_in_mouse_mode(&mut ks, &mut armed, true, true, false, None));
        assert!(matches!(ks, KeyState::Neutral));
        assert!(!armed);

        // Hover + own physical key toggles press/neutral on next frame
        assert!(apply_hover_bind_in_mouse_mode(&mut ks, &mut armed, true, false, true, None));
        assert!(matches!(ks, KeyState::NeutralWillPress));
        assert!(!armed);
    }
}

use crate::{
    client_settings::tr,
    game::recording::{
        console::ConsoleWindow, input_edit::InputEditWindow, keybinds::KeybindWindow, macro_window::MacroWindow,
        replay_player::WorkspaceTab, replay_settings::ReplaySettingsWindow, watch_window::WatchWindow,
        window::Openable, UIState,
    },
};
use imgui::StyleColor;

pub enum MenuBarAction {
    Continue,
    Close,
    ReturnToLauncher,
}

impl UIState<'_> {
    pub fn show_menu_bar(&mut self, frame: &mut imgui::Ui) -> MenuBarAction {
        let mut action = MenuBarAction::Continue;
        let lang = self.client_settings.language;
        if let Some(main_menu_bar_token) = frame.begin_main_menu_bar() {
            if let Some(file_menu_token) = frame.begin_menu(format!("{}###menu_file", tr(lang, "File", "Файл"))) {
                if frame.menu_item(tr(lang, "Open Replay (.gmtas / .bin)...", "Открыть реплей (.gmtas / .bin)...")) {
                    self.open_replay_from_dialog();
                }
                if frame.menu_item(tr(lang, "Export .gmtas...", "Экспорт в .gmtas...")) {
                    self.export_gmtas_dialog();
                }
                let has_any_video_tas = (self.active_tab == WorkspaceTab::Replay
                    && self.replay_player.has_loaded_replay
                    && self.replay_player.active_replay.frame_count() > 0)
                    || self.replay.frame_count() > 0;
                if has_any_video_tas
                    && frame.menu_item(tr(
                        lang,
                        "Export TAS Video (.mp4 / .mkv)...",
                        "Экспорт видео TAS (.mp4 / .mkv)...",
                    ))
                {
                    self.export_tas_video_dialog(true);
                }
                frame.separator();
                if frame.menu_item(tr(lang, "Return to Launcher", "Вернуться в главное меню")) {
                    action = MenuBarAction::ReturnToLauncher;
                }
                if frame.menu_item(tr(lang, "Close", "Закрыть")) {
                    action = MenuBarAction::Close;
                }
                file_menu_token.end();
            }

            if self.active_tab == WorkspaceTab::Record {
                if let Some(window_menu_token) = frame.begin_menu(format!("{}###menu_windows", tr(lang, "Windows", "Окна"))) {
                    if let Some(active_window_menu_token) =
                        frame.begin_menu(format!("{}###menu_active_wins", tr(lang, "Active Windows", "Открытые окна")))
                    {
                        for (window, focus) in &mut self.windows {
                            if frame.menu_item(&window.name()) {
                                *focus = true;
                            }
                        }
                        active_window_menu_token.end();
                    }

                    macro_rules! openable {
                        (@single $type:ty) => {
                            // see if a window of this type is already open
                            if let Some((_, focus)) = self.windows.iter_mut().find(|(win, _)| win.window_type_self() == <$type>::window_type()) {
                                // focus the window if it's already open
                                *focus = true;
                            } else {
                                // or create it
                                self.windows.push((Box::new(<$type>::open(0)), true));
                            }
                        };
                        (@multi $type:ty) => {{
                            // figure out all used ids for the windows
                            let mut ids: Vec<usize> = self.windows.iter().filter_map(|(win, _)| {
                                if win.window_type_self() == <$type>::window_type() {
                                    Some(win.window_id())
                                } else {
                                    None
                                }
                            }).collect();
                            // and select the smallest number not in use
                            let mut id: usize = 0;
                            if ids.len() > 0 {
                                ids.sort();
                                if let Some(new_id) = ids.iter().enumerate().position(|(i, id)| i != *id) {
                                    id = new_id;
                                } else {
                                    id = ids.len();
                                }
                            }
                            self.windows.push((Box::new(<$type>::open(id)), true));
                        }};
                        ($($id:ident $type:ty),* $(,)?) => {{
                            $(
                                // create the menu item for the window
                                if frame.menu_item(<$type>::window_name()) {
                                    // and add the code for clicking on it, depending on whether multiple instances are allowed or not
                                    openable!(@$id $type)
                                }
                            )*
                        }};
                    }

                    if let Some(open_menu_token) =
                        frame.begin_menu(format!("{}###menu_open_win", tr(lang, "Open", "Открыть")))
                    {
                        openable! {
                            single KeybindWindow,
                            single InputEditWindow,
                            single ReplaySettingsWindow,
                            single WatchWindow,
                            multi ConsoleWindow,
                        }
                        if frame.menu_item(tr(lang, "TAS Macros", "Макросы TAS")) {
                            openable!(@multi MacroWindow);
                        }
                        if frame.menu_item(tr(lang, "TAS Assist / Solvers", "TAS Assist / Брутфорсер")) {
                            self.record_settings.tas_assist_open = true;
                            self.record_settings.save();
                        }
                        if frame.menu_item(tr(lang, "Find Shortcut", "Поиск шортката")) {
                            self.record_settings.shortcut_finder_open = true;
                            self.record_settings.save();
                        }
                        if frame.menu_item(tr(lang, "Window Trick", "Window Trick (Трюк окна)")) {
                            self.record_settings.window_trick_open = true;
                            self.record_settings.save();
                        }
                        if frame.menu_item(tr(lang, "Record Settings", "Настройки Record")) {
                            self.record_settings.window_open = true;
                        }
                        if frame.menu_item(tr(lang, "Client Settings", "Настройки клиента")) {
                            self.client_settings.window_open = true;
                        }

                        open_menu_token.end();
                    }

                    window_menu_token.end();
                }
            }

            if let Some(replay_menu_token) = frame.begin_menu(format!("{}###menu_replay", tr(lang, "Replay", "Реплей"))) {
                let has_project_tas = self.replay.frame_count() > 0;
                let has_any_active_tas = (self.active_tab == WorkspaceTab::Replay
                    && self.replay_player.has_loaded_replay
                    && self.replay_player.active_replay.frame_count() > 0)
                    || has_project_tas;

                if has_project_tas
                    && frame.menu_item(tr(
                        lang,
                        "Watch Project TAS in TAS Editor",
                        "Просмотр TAS проекта через TAS-редактор",
                    ))
                {
                    self.load_project_tas_into_replay();
                }
                if has_any_active_tas
                    && frame.menu_item(tr(
                        lang,
                        "Watch Current TAS in Game (Run + TAS)",
                        "Просмотр текущего TAS через игру (запуск + TAS)",
                    ))
                {
                    self.launch_active_replay_in_game();
                }
                if has_any_active_tas
                    && frame.menu_item(tr(
                        lang,
                        "3. Record Current TAS to Video (.mp4 / .mkv)...",
                        "3. Записать текущий TAS в видео (.mp4 / .mkv)...",
                    ))
                {
                    self.export_tas_video_dialog(true);
                }
                if self.persist_record_project
                    && frame.menu_item(tr(lang, "Open Project Folder", "Открыть папку проекта"))
                {
                    let _ = std::fs::create_dir_all(&self.project_path);
                    crate::win_dialogs::open_folder_in_explorer(&self.project_path);
                }
                if has_project_tas || has_any_active_tas {
                    frame.separator();
                }
                if frame.menu_item(tr(
                    lang,
                    "Open Replay in TAS Editor (.gmtas / .bin)...",
                    "Открыть реплей через TAS-редактор (.gmtas / .bin)...",
                )) {
                    self.open_replay_from_dialog();
                }
                if frame.menu_item(tr(
                    lang,
                    "Open Replay in Game (.gmtas / .bin)...",
                    "Открыть реплей через игру (.gmtas / .bin)...",
                )) {
                    self.open_replay_in_game_from_dialog();
                }
                if self.replay_player.has_loaded_replay
                    && frame.menu_item(tr(
                        lang,
                        "Continue TAS from Current Frame (Record)",
                        "Продолжить TAS с текущего кадра (Record)",
                    ))
                {
                    self.replay_player.playing = false;
                    self.game.audio.set_output_enabled(false);
                    self.confirm_continue_tas_open = true;
                }
                frame.separator();
                if frame.menu_item(tr(lang, "Toggle Replay Settings Window", "Показать/скрыть настройки Replay")) {
                    if self.active_tab == WorkspaceTab::Replay {
                        self.replay_settings_window.is_open = !self.replay_settings_window.is_open;
                    } else if let Some((_, focus)) = self
                        .windows
                        .iter_mut()
                        .find(|(win, _)| win.window_type_self() == ReplaySettingsWindow::window_type())
                    {
                        *focus = true;
                    } else {
                        self.windows.push((Box::new(ReplaySettingsWindow::open(0)), true));
                    }
                }
                replay_menu_token.end();
            }

            frame.separator();
            let rec_active = self.active_tab == WorkspaceTab::Record;
            let rec_tok = if rec_active {
                Some(frame.push_style_color(StyleColor::Button, [0.22, 0.50, 0.34, 1.0]))
            } else {
                Some(frame.push_style_color(StyleColor::Button, [0.18, 0.20, 0.25, 1.0]))
            };
            if frame.small_button(format!("{}##tab_record", tr(lang, "Record", "Запись"))) && !rec_active {
                self.switch_tab(WorkspaceTab::Record);
            }
            if let Some(t) = rec_tok {
                t.end();
            }

            let rep_active = self.active_tab == WorkspaceTab::Replay;
            let rep_tok = if rep_active {
                Some(frame.push_style_color(StyleColor::Button, [0.22, 0.45, 0.72, 1.0]))
            } else {
                Some(frame.push_style_color(StyleColor::Button, [0.18, 0.20, 0.25, 1.0]))
            };
            if frame.small_button(format!("{}##tab_replay", tr(lang, "Replay", "Реплей"))) && !rep_active {
                self.switch_tab(WorkspaceTab::Replay);
            }
            if let Some(t) = rep_tok {
                t.end();
            }

            if rec_active {
                frame.separator();
                let rset_tok = frame.push_style_color(
                    StyleColor::Button,
                    if self.record_settings.window_open {
                        [0.24, 0.46, 0.68, 1.0]
                    } else {
                        [0.18, 0.20, 0.25, 1.0]
                    },
                );
                if frame.small_button(format!("{}##btn_rec_settings", tr(lang, "Record Settings", "Настройки Record"))) {
                    self.record_settings.window_open = !self.record_settings.window_open;
                    self.record_settings.save();
                }
                rset_tok.end();

                frame.same_line();
                let ta_tok = frame.push_style_color(
                    StyleColor::Button,
                    if self.record_settings.tas_assist_open {
                        [0.24, 0.50, 0.36, 1.0]
                    } else {
                        [0.18, 0.20, 0.25, 1.0]
                    },
                );
                if frame.small_button(format!("{}##btn_tas_assist", tr(lang, "TAS Assist", "TAS Assist"))) {
                    self.record_settings.tas_assist_open = !self.record_settings.tas_assist_open;
                    self.record_settings.save();
                }
                ta_tok.end();

                frame.same_line();
                let wt_tok = frame.push_style_color(
                    StyleColor::Button,
                    if self.new_time_delta_ms.is_some() {
                        [0.72, 0.45, 0.14, 1.0]
                    } else if self.record_settings.window_trick_open {
                        [0.24, 0.50, 0.36, 1.0]
                    } else {
                        [0.18, 0.20, 0.25, 1.0]
                    },
                );
                if frame.small_button(format!("{}##btn_window_trick", tr(lang, "Window Trick", "Window Trick"))) {
                    self.record_settings.window_trick_open = !self.record_settings.window_trick_open;
                    self.record_settings.save();
                }
                wt_tok.end();
            }

            frame.separator();
            let cs_tok = frame.push_style_color(
                StyleColor::Button,
                if self.client_settings.window_open {
                    [0.26, 0.48, 0.72, 1.0]
                } else {
                    [0.18, 0.20, 0.25, 1.0]
                },
            );
            if frame.small_button(format!(
                "{}###btn_client_settings",
                tr(lang, "Themes & Client", "Темы и клиент")
            )) {
                self.client_settings.window_open = !self.client_settings.window_open;
                self.client_settings.save();
            }
            cs_tok.end();

            frame.same_line();
            let lang_code = match lang {
                crate::client_settings::Language::English => "EN###btn_quick_lang",
                crate::client_settings::Language::Russian => "RU###btn_quick_lang",
            };
            if frame.small_button(lang_code) {
                self.client_settings.language = match lang {
                    crate::client_settings::Language::English => crate::client_settings::Language::Russian,
                    crate::client_settings::Language::Russian => crate::client_settings::Language::English,
                };
                self.client_settings.save();
            }

            main_menu_bar_token.end();
        }
        action
    }
}

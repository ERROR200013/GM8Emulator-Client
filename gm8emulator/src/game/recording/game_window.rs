use crate::{
    game::{
        recording::{
            instance_report::InstanceReport,
            set_mouse_dialog::{MouseDialogResult, SetMouseDialog},
            tas_assist::{self, MagnifierBlitData},
            window::{EmulatorContext, Window},
        },
        Renderer,
    },
    imgui_utils::*,
};

// for imgui callback
struct GameViewData {
    scene: Option<super::room_camera::Scene>,
    renderer: *mut Renderer,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

pub struct GameWindow {
    camera: super::room_camera::RoomCamera,
    callback_data: GameViewData,
    magnifier_data: MagnifierBlitData,
    context_menu_options: Option<Vec<(String, i32)>>,
    mouse_dialog: SetMouseDialog,
    set_screencover_focus: bool,
}

// Game window
impl Window for GameWindow {
    fn name(&self) -> String {
        "Game".to_owned()
    }

    fn show_window(&mut self, info: &mut EmulatorContext) {
        if *info.game_running {
            self.display_window(info);
        } else {
            *info.setting_mouse_pos = false;
        }
    }

    fn is_open(&self) -> bool {
        true
    }

    fn show_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        self.display_context_menu(info)
    }
}

impl GameWindow {
    pub fn new() -> GameWindow {
        GameWindow {
            camera: Default::default(),
            callback_data: GameViewData {
                scene: None,
                w: 0,
                h: 0,
                x: 0,
                y: 0,
                renderer: std::ptr::null_mut(),
            },
            magnifier_data: MagnifierBlitData::default(),
            context_menu_options: None,
            mouse_dialog: SetMouseDialog::new(),
            set_screencover_focus: true,
        }
    }

    fn display_window(&mut self, info: &mut EmulatorContext) {
        if *info.setting_mouse_pos {
            let cover = info.frame.begin_screen_cover(self.set_screencover_focus);
            let screencover_focused = info.frame.is_window_focused();
            cover.end();

            if self.set_screencover_focus {
                info.frame.set_next_window_focus();
            }

            if info.config.set_mouse_using_textbox {
                self.mouse_dialog.init_if_closed(info.new_mouse_pos.unwrap_or_else(|| {
                    // Take the mouse x/y from the previous frame if we don't have one set for this frame
                    // Technically it would be better if this took the current frame if it existed,
                    //   the previous if not and (0, 0) if neither exist but if we're in a state where
                    //   the current frame already exists we're most likely in read-only anyway and
                    //   can't edit the mouse using this window regardless.
                    // TODO: allow editing current frame using this window too?
                    if let Some(current_frame) =
                        info.replay.get_frame(info.config.current_frame.checked_sub(1).unwrap_or(0))
                    {
                        (current_frame.mouse_x, current_frame.mouse_y)
                    } else {
                        (0, 0)
                    }
                }));
                self.mouse_dialog.show_window(info);

                match self.mouse_dialog.get_result() {
                    Some(MouseDialogResult::Ok(new_mouse_pos)) => {
                        *info.new_mouse_pos = new_mouse_pos;
                        *info.setting_mouse_pos = false;
                    },
                    Some(MouseDialogResult::Cancel) => {
                        *info.setting_mouse_pos = false;
                    },
                    None => {
                        if screencover_focused && !self.set_screencover_focus {
                            // if we clicked outside the window, cancel setting the mouse
                            *info.setting_mouse_pos = false;
                        }
                    },
                }
            }

            self.set_screencover_focus = false;
        } else {
            // Next time we open a screencover we need to initially focus that one again
            self.set_screencover_focus = true;
        }

        let (w, h) = info.game.renderer.stored_size();
        info.frame
            .window(format!("{}###{}", info.game.get_window_title(), self.name()))
            .position([f32::from(info.config.ui_width) - w as f32 - 8.0, 8.0], imgui::Condition::FirstUseEver)
            .size([
                    w as f32 + (2.0 * info.win_border_size),
                    h as f32 + info.win_border_size + info.win_frame_height
                ], imgui::Condition::Always)
            .resizable(false)
            .menu_bar(false)
            .build(|| {
                let [x, y] = info.frame.window_pos();
                let origin = [x + info.win_border_size, y + info.win_frame_height];
                let size = [w as f32, h as f32];
                let camera = if *info.setting_mouse_pos {
                    self.camera.reset();
                    None
                } else {
                    self.camera.update(info.game, info.frame, info.keybindings, origin, size)
                };
                if camera.is_some() {
                    info.frame.get_window_draw_list().add_rect(
                        origin, [origin[0]+size[0], origin[1]+size[1]], imgui::ImColor32::from_rgba(11,13,19,255),
                    ).filled(true).build();
                }
                self.callback_data = GameViewData {
                    scene: camera.map(|vp| super::room_camera::Scene::capture(info.game, vp, origin, size)),
                    renderer: (&mut info.game.renderer) as *mut _,
                    x: (x + info.win_border_size) as i32,
                    y: (y + info.win_frame_height) as i32,
                    w: w,
                    h: h,
                };
                unsafe extern "C" fn callback(
                    _draw_list: *const imgui::sys::ImDrawList,
                    ptr: *const imgui::sys::ImDrawCmd,
                ) {
                    let data = &*((*ptr).UserCallbackData as *mut GameViewData);
                    if let Some(scene) = &data.scene {
                        scene.draw(&mut *data.renderer);
                    } else {
                        (*data.renderer).draw_stored(data.x, data.y, data.w, data.h);
                    }
                }

                info.frame.callback(callback, &mut self.callback_data);

                let params = crate::game::recording::overlay::RecordOverlayParams {
                    current_frame: info.config.current_frame,
                    total_frames: info.replay.frame_count(),
                    is_read_only: info.config.is_read_only,
                    measured_fps: info.frame.io().framerate,
                    show_frames: info.record_settings.show_frames,
                    show_fps_in_frames: info.record_settings.show_fps_in_frames,
                    show_trajectory: info.record_settings.show_trajectory_in_record,
                    show_hitboxes: info.record_settings.show_hitboxes,
                    show_player_hitbox: info.record_settings.show_player_hitbox,
                    show_hazard_hitbox: info.record_settings.show_hazard_hitbox,
                    show_solid_hitbox: info.record_settings.show_solid_hitbox,
                    show_trigger_hitbox: info.record_settings.show_trigger_hitbox,
                    show_other_hitbox: info.record_settings.show_other_hitbox,
                    enable_visual_triggers: info.record_settings.enable_visual_triggers,
                    show_trigger_labels: info.record_settings.show_trigger_labels,
                    show_invisible_colliders: info.record_settings.show_invisible_colliders,
                    visual_colors: &info.client_settings.visual_colors,
                    hitbox_shape: info.record_settings.hitbox_shape,
                    hitbox_fill_alpha: info.record_settings.hitbox_fill_alpha,
                    low_end_mode: info.client_settings.low_end_mode,
                    player_object_override: info.record_settings.player_object_override,
                    player_mask_override: info.record_settings.player_mask_override,
                    object_overrides: &info.record_settings.object_overrides,
                    settings_revision: info.record_settings.revision,
                    trajectory: info.record_trajectory,
                    trajectory_version: *info.record_trajectory_version,
                };
                crate::game::recording::overlay::draw_record_overlays(
                    info.frame,
                    info.game,
                    camera,
                    [self.callback_data.x as f32, self.callback_data.y as f32],
                    [w as f32, h as f32],
                    info.object_classifier,
                    info.mesh_cache,
                    &params,
                );

                tas_assist::draw_game_assist_overlays(
                    info.frame,
                    info.game,
                    camera,
                    [self.callback_data.x as f32, self.callback_data.y as f32],
                    [w as f32, h as f32],
                    info.config.current_frame,
                    info.record_settings,
                    info.object_classifier,
                    info.tas_assist,
                    &mut self.magnifier_data,
                    self.callback_data.renderer,
                    info.client_settings,
                );

                crate::game::recording::shortcut_finder::draw_shortcut_overlay(
                    info.frame,
                    info.game,
                    camera,
                    [self.callback_data.x as f32, self.callback_data.y as f32],
                    [w as f32, h as f32],
                    info.record_settings,
                    info.shortcut_finder,
                    info.tas_assist.shortcut_playback_progress(),
                    info.client_settings.language,
                );

                crate::game::recording::watch_window::draw_hud_overlay(
                    info.frame,
                    info.game,
                    [self.callback_data.x as f32, self.callback_data.y as f32],
                    [w as f32, h as f32],
                    info.watch_store,
                    info.object_classifier,
                    info.record_settings,
                    info.config.current_frame,
                );

                if let Some(vp) = camera {
                    let list = info.frame.get_window_draw_list();
                    let label = crate::client_settings::tr(info.client_settings.language, "Free camera", "Свободная камера");
                    let reset = info.keybindings.binding_display(super::keybinds::Binding::CameraReset);
                    let zoom = 100.0 * vp.port_w / vp.src_w;
                    let back = crate::client_settings::tr(info.client_settings.language, "Back", "Назад");
                    let text = format!("{label}   {zoom:.0}%   ·   {back} [{reset}]");
                    let [tw, th] = info.frame.calc_text_size(&text);
                    let bottom = origin[1] + size[1] - 6.0;
                    list.add_rect([origin[0]+6.0, bottom-th-8.0], [origin[0]+tw+22.0,bottom],
                        imgui::ImColor32::from_rgba(12,16,24,224)).filled(true).rounding(4.0).build();
                    list.add_text([origin[0]+14.0,bottom-th-4.0], imgui::ImColor32::from_rgba(155,228,255,255), text);
                }

                if *info.setting_mouse_pos && !info.config.set_mouse_using_textbox {
                    let Vec2(mouse_x, mouse_y) = info.frame.mouse_pos();
                    let position =
                        (-(x + info.win_border_size - mouse_x) as i32, -(y + info.win_frame_height - mouse_y) as i32);
                    info.frame
                        .text_centered_float(&format!("{}, {}", position.0, position.1), Vec2(mouse_x, mouse_y - 15.0));
                    if info.frame.is_mouse_clicked(imgui::MouseButton::Left)
                        || info.frame.is_mouse_clicked(imgui::MouseButton::Right)
                        || info.frame.is_mouse_clicked(imgui::MouseButton::Middle)
                    {
                        *info.setting_mouse_pos = false;
                        *info.new_mouse_pos = Some(position);
                    }
                }

                if info.frame.is_window_hovered()
                    && info.shortcut_finder.pick_mode == crate::game::recording::shortcut_finder::ShortcutPickMode::None
                    && info.frame.is_mouse_clicked(imgui::MouseButton::Right)
                {
                    self.set_context_menu_instances(info, camera);
                }
            });
    }

    fn display_context_menu(&mut self, info: &mut EmulatorContext) -> bool {
        for (label, id) in self.context_menu_options.as_ref().unwrap() {
            if info.frame.menu_item(&label) {
                if !info.config.watched_ids.contains(&id) {
                    info.config.watched_ids.push(*id);
                    info.instance_reports.push((*id, InstanceReport::new(info.game, *id)));
                    if let Some(error) = info.config.save() { *info.err_string = Some(error); }
                }
                self.context_menu_options = None;
                break;
            }
        }

        self.context_menu_options.is_some()
    }

    /// Gets all the instances the mouse is hovered over and puts them in a context menu
    fn set_context_menu_instances(&mut self, info: &mut EmulatorContext, camera: Option<super::overlay::RoomViewport>) {
        info.frame.focus_current_window();
        let offset = Vec2::from(info.frame.window_pos()) + Vec2(info.win_border_size, info.win_frame_height);
        let Vec2(x, y) = info.frame.mouse_pos() - offset;
        let (x, y) = if let Some(vp) = camera {
            let (w,h) = info.game.renderer.stored_size();
            let Some((rx,ry)) = vp.screen_to_room(x, y, [0.0; 2],
                w as f32 / info.game.unscaled_width.max(1) as f32,
                h as f32 / info.game.unscaled_height.max(1) as f32) else { return };
            (rx.floor() as i32, ry.floor() as i32)
        } else {
            info.game.translate_screen_to_room(x as _, y as _)
        };

        let mut options: Vec<(String, i32)> = Vec::new();
        let mut iter = info.game.room.instance_list.iter_by_drawing();
        while let Some(handle) = iter.next(&info.game.room.instance_list) {
            let instance = info.game.room.instance_list.get(handle);
            instance.update_bbox(info.game.get_instance_mask_sprite(handle));
            if x >= instance.bbox_left.get() && x <= instance.bbox_right.get()
              && y >= instance.bbox_top.get() && y <= instance.bbox_bottom.get()
            {
                use crate::game::GetAsset;
                let id = instance.id.get();
                let description = match info.game.assets.objects.get_asset(instance.object_index.get()) {
                    Some(obj) => format!("{} ({})", obj.name, id.to_string()),
                    None => format!("<deleted instance> ({})", id.to_string()),
                };
                options.push((description, id));
            }
        }

        if options.len() > 0 {
            if info.request_context_menu() {
                self.context_menu_options = Some(options);
            }
        }
    }
}

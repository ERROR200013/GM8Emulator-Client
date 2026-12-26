use crate::{
    client_settings::ClientSettings,
    game::{
        recording::{
            instance_report::InstanceReport,
            keybinds::{Binding, Keybindings},
            overlay::{ColliderMeshCache, ObjectClassifier, TrajectoryPoint},
            popup_dialog::Dialog,
            record_settings::{RecordFrameHistory, RecordSettings},
            replay_settings::ReplaySettings,
            savestate_window::SaveStateMetaStore,
            tas_assist::TasAssistState,
            KeyState, ProjectConfig, WindowKind,
        },
        replay::{FrameRng, Replay},
        savestate::{self, SaveState, SimSnapshot},
        Game,
    },
    imgui_utils::Vec2,
    render::RendererState,
};
use std::{path::PathBuf, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FrameStepperRequest {
    None,
    Backward,
    Forward,
    SeekTo(usize),
}

pub struct EmulatorContext<'a> {
    pub game: &'a mut Game,
    pub frame: &'a imgui::Ui,
    pub game_running: &'a mut bool,
    pub setting_mouse_pos: &'a mut bool,
    pub new_mouse_pos: &'a mut Option<(i32, i32)>,
    pub new_rand: &'a mut Option<FrameRng>,
    pub new_time_delta_ms: &'a mut Option<u64>,
    pub window_trick_advance_req: &'a mut bool,
    pub window_trick_holding_ms: Option<u64>,
    pub config: &'a mut ProjectConfig,
    pub err_string: &'a mut Option<String>,
    pub replay: &'a mut Replay,

    pub keyboard_state: &'a mut [KeyState; 256],
    pub mouse_state: &'a mut [KeyState; 3],
    pub armed_special: &'a mut [bool; 256],
    pub armed_mouse_special: &'a mut [bool; 3],
    pub savestate: &'a mut SaveState,
    pub renderer_state: &'a mut RendererState,
    pub save_buffer: &'a mut savestate::Buffer,
    pub instance_reports: &'a mut Vec<(i32, Option<InstanceReport>)>,

    pub clean_state: &'a mut bool,
    pub run_until_frame: &'a mut Option<usize>,

    pub save_paths: &'a Vec<PathBuf>,
    pub fps_text: &'a String,
    pub ui_renderer_state: &'a RendererState,
    pub startup_successful: &'a bool,
    pub project_path: &'a PathBuf,
    pub keybind_path: &'a PathBuf,

    pub win_padding: Vec2<f32>,
    pub win_frame_height: f32,
    pub win_border_size: f32,

    pub keybindings: &'a mut Keybindings,
    pub replay_settings: &'a mut ReplaySettings,
    pub record_settings: &'a mut RecordSettings,
    pub client_settings: &'a mut ClientSettings,
    pub record_history: &'a mut RecordFrameHistory,
    pub object_classifier: &'a mut ObjectClassifier,
    pub mesh_cache: &'a mut ColliderMeshCache,
    pub record_trajectory: &'a mut Vec<Option<TrajectoryPoint>>,
    pub record_trajectory_version: &'a mut u64,
    pub tas_assist: &'a mut TasAssistState,
    pub shortcut_finder: &'a mut crate::game::recording::shortcut_finder::ShortcutFinderState,
    pub savestate_meta: &'a mut SaveStateMetaStore,
    pub watch_store: &'a mut crate::game::recording::watch_window::WatchStore,
    pub frame_stepper_req: &'a mut FrameStepperRequest,
    pub stepped_this_frame: &'a mut bool,
    pub replay_edit_rev: &'a mut u64,
    pub pending_seek_progress: Option<(usize, usize)>,

    // These probably shouldn't be pub. I just don't know how to initialize the struct otherwise.
    pub(crate) _clear_context_menu: bool,
    pub(crate) _request_context_menu: bool,
    pub(crate) _context_menu_requested: bool,
    pub(crate) _modal_dialog: Option<&'static str>,
}

pub trait WindowType {
    fn window_type_self(&self) -> std::any::TypeId;
}

pub trait Window: WindowType {
    fn show_window(&mut self, info: &mut EmulatorContext);

    fn is_open(&self) -> bool;

    fn name(&self) -> String;

    fn window_id(&self) -> usize {
        0
    }

    /// Returns the WindowType that is stored in the config. If it returns None it will not be stored in the config and won't automatically open on startup.
    fn stored_kind(&self) -> Option<WindowKind> {
        None
    }

    /// Displays the context menu. Returns false if the context menu is not open anymore.
    fn show_context_menu(&mut self, _info: &mut EmulatorContext) -> bool {
        false
    }

    /// Runs when an open context menu on this window is closed.
    fn context_menu_close(&mut self) {}

    /// Handles potential modal windows that can be opened from this window. Returns true if any of the modal windows are currently open, false otherwise
    fn handle_modal(&mut self, _info: &mut EmulatorContext) -> bool {
        false
    }

    /// Returns true while the window drives automatic multi-frame playback / animation.
    fn is_actively_animating(&self) -> bool {
        false
    }

    /// Runs when the OS window loses focus or is minimized.
    fn on_focus_lost(&mut self) {}
}

impl<T> WindowType for T
where
    T: Window + 'static,
{
    fn window_type_self(&self) -> std::any::TypeId {
        std::any::TypeId::of::<T>()
    }
}

pub trait Openable<T>: Window
where
    T: 'static,
{
    fn window_type() -> std::any::TypeId {
        std::any::TypeId::of::<T>()
    }

    fn window_name() -> &'static str;

    fn open(id: usize) -> Self;
}

impl EmulatorContext<'_> {
    pub fn update_instance_reports(&mut self) {
        *self.instance_reports =
            self.config.watched_ids.iter().map(|id| (*id, InstanceReport::new(self.game, *id))).collect();
    }

    pub fn keybind_pressed(&self, binding: Binding) -> bool {
        self.keybindings.keybind_pressed(binding, self.frame)
    }

    pub fn save_project_config(&mut self) {
        if let Some(error) = self.config.save() { *self.err_string = Some(error); }
    }

    pub fn savestate_exists(&mut self, slot: usize) -> bool {
        slot < self.save_paths.len() && self.save_paths[slot].exists()
    }

    pub fn savestate_save(&mut self, slot: usize) -> bool {
        if slot >= self.save_paths.len() {
            false
        } else {
            let mut savestate_replay = self.replay.clone();

            // make sure the saved replay is only up to the savestate.
            savestate_replay.truncate_frames(self.config.current_frame);

            let state = SaveState::from(self.game, savestate_replay, self.renderer_state.clone(), *self.clean_state);
            let result = self.savestate_save_to_file(slot, &state);
            if result {
                self.savestate_meta.record_saved_state(slot, &state, self.game);
            }
            if slot == self.config.quicksave_slot {
                *self.savestate = state;
            }
            result
        }
    }

    pub fn savestate_peek_slot(&mut self, slot: usize) -> Option<SaveState> {
        if slot >= self.save_paths.len() {
            return None;
        }
        let path = &self.save_paths[slot];
        if !path.exists() {
            return None;
        }
        SaveState::from_file_for_game(path, self.save_buffer, self.game).ok()
    }

    pub fn savestate_load(&mut self, slot: usize) -> bool {
        if slot == self.config.quicksave_slot {
            self.savestate_load_from_state(self.savestate.clone())
        } else {
            self.savestate_load_from_slot(slot)
        }
    }

    pub fn savestate_set_quicksave_slot(&mut self, slot: usize) -> bool {
        if let Some(state) = self.savestate_from_slot(slot) {
            *self.savestate = state;
            self.config.quicksave_slot = slot;
            self.save_project_config();
            true
        } else {
            false
        }
    }

    fn savestate_save_to_file(&mut self, slot: usize, state: &SaveState) -> bool {
        let path = &self.save_paths[slot];
        match state.save_to_file(&path, self.save_buffer) {
            Ok(()) => true,
            Err(err) => {
                *self.err_string = Some(match err {
                    savestate::WriteError::IOErr(err) => format!("Failed to write savestate #{}: {}", slot, err),
                    savestate::WriteError::CompressErr(err) => {
                        format!("Failed to compress savestate #{}: {}", slot, err)
                    },
                    savestate::WriteError::SerializeErr(err) => {
                        format!("Failed to serialize savestate #{}: {}", slot, err)
                    },
                });
                false
            },
        }
    }

    fn savestate_from_slot(&mut self, slot: usize) -> Option<SaveState> {
        if slot < self.save_paths.len() {
            let path = &self.save_paths[slot];
            if !path.exists() {
                return None;
            }

            match SaveState::from_file(&path, self.save_buffer) {
                Ok(state) => match state.validate_game(self.game) {
                    Ok(()) => Some(state),
                    Err(message) => {
                        *self.err_string = Some(message);
                        None
                    },
                },
                Err(err) => {
                    let filename = path.to_string_lossy();
                    *self.err_string = Some(match err {
                        savestate::ReadError::IOErr(err) => format!("Error reading {}:\n\n{}", filename, err),
                        savestate::ReadError::DecompressErr(err) => {
                            format!("Error decompressing {}:\n\n{}", filename, err)
                        },
                        savestate::ReadError::DeserializeErr(err) => {
                            format!("Error deserializing {}:\n\n{}", filename, err)
                        },
                    });
                    None
                },
            }
        } else {
            None
        }
    }

    fn savestate_load_from_slot(&mut self, slot: usize) -> bool {
        if let Some(state) = self.savestate_from_slot(slot) {
            self.savestate_load_from_state(state)
        } else {
            false
        }
    }

    fn savestate_load_from_state(&mut self, state: SaveState) -> bool {
        if let Err(message) = state.validate_game(self.game) {
            *self.err_string = Some(message);
            return false;
        }
        // A rejected load must leave the live session, input and replay history untouched.
        if self.config.is_read_only && !self.replay.contains_part(state.replay()) {
            *self.err_string = Some("Savestate is not part of recording.\nPlease load a savestate that's part of the current recording or try again in Read/Write mode.".into());
            return false;
        }
        *self.run_until_frame = None;
        let state_backup = state.clone();
        *self.clean_state = state.clean_state;
        let (new_replay, new_renderer_state) = state.load_into(self.game);
        *self.renderer_state = new_renderer_state;

        for (i, state) in self.keyboard_state.iter_mut().enumerate() {
            *state = if self.game.input.keyboard_check_direct(i as u8) { KeyState::Held } else { KeyState::Neutral };
        }
        for (i, state) in self.mouse_state.iter_mut().enumerate() {
            *state = if self.game.input.mouse_check_button(i as i8 + 1) { KeyState::Held } else { KeyState::Neutral };
        }
        self.armed_special.fill(false);
        self.armed_mouse_special.fill(false);

        self.clear_context_menu();
        *self.new_rand = None;
        *self.new_time_delta_ms = None;
        *self.new_mouse_pos = None;
        *self.frame_stepper_req = FrameStepperRequest::None;
        *self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
        *self.err_string = None;
        *self.game_running = true;

        self.config.current_frame = new_replay.frame_count();

        if !self.config.is_read_only {
            *self.replay = new_replay;
            self.record_history.truncate_after(self.config.current_frame);
        }
        let p_hash = self.replay.prefix_hash(self.config.current_frame);
        let snap = Rc::new(SimSnapshot::capture(self.game, self.renderer_state.clone()));
        self.record_history
            .seed_full(self.config.current_frame, p_hash, state_backup, snap);
        if !self.config.is_read_only {
            self.record_trajectory.truncate(self.config.current_frame + 1);
        }
        if self.record_trajectory.len() <= self.config.current_frame {
            self.record_trajectory.resize(self.config.current_frame + 1, None);
        }
        if let Some((room_id, x, y)) = crate::game::recording::overlay::find_primary_player_position_cfg(
            self.game,
            self.object_classifier,
            self.record_settings.player_object_override,
            &self.record_settings.object_overrides,
            self.record_settings.revision,
            2,
        ) {
            self.record_trajectory[self.config.current_frame] = Some(TrajectoryPoint {
                room_id,
                x,
                y,
                is_action_frame: false,
            });
        }
        *self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
        *self.stepped_this_frame = true;
        self.tas_assist.invalidate_preview();
        self.config.rerecords += 1;
        self.save_project_config();

        self.update_instance_reports();
        true
    }

    pub fn clear_context_menu(&mut self) {
        self._clear_context_menu = true;
    }

    pub fn context_menu_clear_requested(&self) -> bool {
        self._clear_context_menu
    }

    pub fn request_context_menu(&mut self) -> bool {
        if !self._clear_context_menu && !self._context_menu_requested {
            self._request_context_menu = true;
            // don't allow another context menu to be requested in the same frame
            self._context_menu_requested = true;
            true
        } else {
            false
        }
    }

    pub fn context_menu_requested(&self) -> bool {
        self._request_context_menu
    }

    pub fn reset_context_menu_state(&mut self, clear_context_menu: bool) {
        self._clear_context_menu = clear_context_menu;
        self._request_context_menu = false;
    }

    pub fn request_modal(&mut self, modal: &mut dyn Dialog) {
        modal.reset();
        self._modal_dialog = Some(modal.get_name());
    }
}

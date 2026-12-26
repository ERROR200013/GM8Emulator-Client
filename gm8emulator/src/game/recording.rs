mod console;
mod control_window;
mod game_window;
mod room_camera;
mod input_edit;
mod input_window;
mod instance_report;
mod keybinds;
mod macro_window;
mod menu_bar;
pub mod overlay;
mod popup_dialog;
pub(super) mod project_config_store;
pub mod record_settings;
pub mod replay_player;
pub mod replay_settings;
mod savestate_window;
mod set_mouse_dialog;
pub mod shortcut_finder;
pub mod tas_assist;
pub mod watch_window;
mod window;
pub mod window_trick;

use crate::{
    client_settings::{tr, ClientSettings, ClientSettingsUiState, Language, VisualColors},
    discord_rpc::{self, ActivityMode, ActivitySnapshot, DiscordRpcClient},
    game::{
        recording::{
            instance_report::InstanceReport,
            keybinds::Binding,
            menu_bar::MenuBarAction,
            overlay::{find_primary_player_position_cfg, ColliderMeshCache, ObjectClassifier, TrajectoryPoint},
            record_settings::{RecordFrameHistory, RecordSettings, RecordSettingsWindow},
            replay_player::{
                end_replay_batch, prepare_replay_draw_frame, step_replay_frame, step_replay_frame_in_batch,
                ReplayPlayerState, ReplayUiAction,
            },
            replay_settings::{ReplaySettings, ReplaySettingsWindow},
            window::{EmulatorContext, FrameStepperRequest, Openable, Window},
        },
        replay::{self, Replay},
        savestate::{self, SaveState, SimSnapshot},
        Game, GameClock, SceneChange, ScreenVisualFilter,
    },
    imgui_utils::*,
    input,
    render::{atlas::AtlasRef, RendererState},
    types::Colour,
    util::Shared,
    win_dialogs,
};
use imgui::{self, internal::RawWrapper, DrawCmd};
use ramen::{event::Event, input::Key};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub fn create_tas_safety_backup(
    backup_root: &Path,
    replay: &Replay,
    cut_frame: usize,
    reason_tag: &str,
) -> Result<PathBuf, String> {
    let backups_dir = backup_root.join("backups");
    std::fs::create_dir_all(&backups_dir).map_err(|e| format!("Failed to create backups dir: {}", e))?;
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let clean_tag: String = reason_tag
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let total_frames = replay.frame_count();
    let mut candidate = backups_dir.join(format!(
        "tas_backup_{}_f{}_of_{}_{}.gmtas",
        clean_tag, cut_frame, total_frames, millis
    ));
    let mut seq = 1usize;
    while candidate.exists() {
        candidate = backups_dir.join(format!(
            "tas_backup_{}_f{}_of_{}_{}_{}.gmtas",
            clean_tag, cut_frame, total_frames, millis, seq
        ));
        seq += 1;
    }
    replay.to_file(&candidate).map_err(|e| format!("{:?}", e))?;
    Ok(candidate)
}

// Replay::to_file writes a sibling temporary file and renames it only after
// successful serialization. A failed exit must leave the live replay available.
fn save_exit_backup(replay: &Replay, path: &PathBuf) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    }
    replay.to_file(path).map_err(|e| format!("{}: {:?}", path.display(), e))
}

// Keep the damaged bytes even after the next autosave.
fn restore_project_file(path: &Path, source: &Path) -> std::io::Result<String> {
    let dir = path.parent().unwrap().join("backups");
    std::fs::create_dir_all(&dir)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let original = dir.join(format!("{}.{}.corrupt", path.file_name().unwrap().to_string_lossy(), stamp));
    let mut copy = File::create_new(&original)?;
    std::io::copy(&mut File::open(path)?, &mut copy)?;
    copy.sync_all()?;
    project_config_store::replace_with(path, |out| {
        std::io::copy(&mut File::open(source)?, out)?;
        Ok(())
    })?;
    Ok(format!("Restored {} from {}. Original saved in {}", path.display(), source.display(), original.display()))
}

fn project_backup(path: &PathBuf, prefix: Option<&Replay>, notice: &mut Option<String>) -> Result<Replay, replay::ReadError> {
    let error = match Replay::from_file(path) {
        Ok(rep) => return Ok(rep),
        Err(replay::ReadError::IOErr(e)) if !matches!(e.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof) =>
            return Err(replay::ReadError::IOErr(e)),
        Err(e @ replay::ReadError::UnknownVersion(_)) => return Err(e),
        Err(e) => e,
    };
    let root = path.parent().unwrap();
    let mut candidates = vec![root.join("save.gmtas")];
    if let Ok(files) = std::fs::read_dir(root.join("backups")) {
        candidates.extend(files.flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_file()))
            .map(|f| f.path()).filter(|p| p.extension().is_some_and(|ext| ext == "gmtas")));
    }
    candidates.sort_by_cached_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    for candidate in candidates {
        let Ok(rep) = Replay::from_file(&candidate) else { continue };
        if rep.frame_count() == 0 || prefix.is_some_and(|r| !rep.contains_part(r)) { continue; }
        *notice = Some(restore_project_file(path, &candidate).map_err(replay::ReadError::IOErr)?);
        return Ok(rep);
    }
    Err(error)
}

fn project_quicksave(
    paths: &[PathBuf], slot: usize, buffer: &mut savestate::Buffer, game: &Game, notice: &mut Option<String>,
) -> Result<SaveState, savestate::ReadError> {
    let path = &paths[slot];
    let error = match SaveState::from_file(path, buffer) {
        Ok(state) => {
            state.validate_game(game).map_err(|s| savestate::ReadError::IOErr(std::io::Error::new(std::io::ErrorKind::InvalidData, s)))?;
            return Ok(state);
        },
        Err(savestate::ReadError::IOErr(e)) if !matches!(e.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof) =>
            return Err(savestate::ReadError::IOErr(e)),
        Err(e) => e,
    };
    let Ok(rep) = Replay::from_file(&path.with_file_name("backup.gmtas")) else { return Err(error) };
    let mut candidates: Vec<_> = paths.iter().filter(|p| *p != path && p.is_file()).collect();
    candidates.sort_by_cached_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    for candidate in candidates {
        let Ok(state) = SaveState::from_file_for_game(candidate, buffer, game) else { continue };
        if !rep.contains_part(state.replay()) { continue; }
        *notice = Some(restore_project_file(path, candidate).map_err(savestate::ReadError::IOErr)?);
        return Ok(state);
    }
    Err(error)
}

pub use replay_player::WorkspaceTab;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionExit {
    Quit,
    ReturnToLauncher,
}

struct RecordSnapshot {
    savestate: SaveState,
    keyboard_state: [KeyState; 256],
    mouse_state: [KeyState; 3],
    new_mouse_pos: Option<(i32, i32)>,
    new_rand: Option<FrameRng>,
    new_time_delta_ms: Option<u64>,
    current_frame: usize,
    clean_state: bool,
    game_running: bool,
    startup_successful: bool,
    err_string: Option<String>,
}

use super::replay::FrameRng;

struct RecordTrajectoryScanner {
    next_frame: usize,
    target_end: usize,
    replay_hash: u64,
    snapshot: Rc<SimSnapshot>,
}

struct PendingRecordSeek {
    target_frame: usize,
    next_frame: usize,
    game_state_active: bool,
    edit_rev: u64,
}

// How long the grid takes to switch between colors, in miliseconds.
const GRID_CHANGE_TIME: u32 = 500;

struct PendingShortcut {
    steps: Vec<u16>,
    room: i32,
    frame: usize,
    edit_rev: u64,
}

struct UIState<'g> {
    /// The Game struct, constructed outside this file, to be controlled by the TAS UI
    game: &'g mut Game,

    /// Path to the project folder for this project
    project_path: PathBuf,

    /// Project configuration file, contains metadata such as UI size and re-record count, and is
    /// serialised to and from a file, to be retained when the program is not running
    config: ProjectConfig,

    /// Replay struct for what's currently on screen
    /// Gets updated with new frames when the user advances, or gets overwritten from a file when loading a savestate
    replay: Replay,

    /// Buffer for lz4 stuff
    lz4_buffer: savestate::Buffer,

    /// Atlas ref for grid background
    grid_ref: AtlasRef,

    /// Instant for calculating grid background delta time
    grid_start: Instant,

    /// True if the game is running, false if the game has crashed or exited in any way
    game_running: bool,

    /// Whether the game started up successfully without crashing
    /// If false, the UI will still show, but no features will be usable, there is no game state to work with
    startup_successful: bool,

    /// Important informational string to be displayed to the user, if any
    /// Will be displayed above all windows and prevent doing anything else until the message is closed
    err_string: Option<String>,

    /// What the game thinks is the current state of the keyboard keys we care about
    keyboard_state: [KeyState; 256],

    /// What the game thinks is the current state of the mouse buttons we care about
    mouse_state: [KeyState; 3],

    /// Mouse position set by the user to be taken into use next time they advance a frame
    new_mouse_pos: Option<(i32, i32)>,

    /// Whether the user is currently in the process of setting a mouse position
    /// If so, mouse inputs should be "eaten" by this process and not sent to imgui windows
    setting_mouse_pos: bool,

    /// OpenGL state for the UI
    ui_renderer_state: RendererState,

    /// A SaveState cached in memory to prevent having to load it from a file
    /// Usually used for whichever savestate is "selected" for quick access
    cached_savestate: SaveState,

    /// What the game thinks the current OpenGL state is, and will be briefly taken into use during frame advance
    game_renderer_state: RendererState,

    /// Whether or not context menus should close. Reset at the start of the frameloop then updated accordingly by io and windows
    clear_context_menu: bool,

    /// Index of the window that currently has control over the context menu
    context_menu_window: Option<usize>,

    /// Index of the window that currently has control over the modal dialog
    modal_window_handler: Option<usize>,

    /// Position of the context menu
    context_menu_pos: Vec2<f32>,

    /// Cached reports on the current state of any instances the user is "watching"
    instance_reports: Vec<(i32, Option<InstanceReport>)>,

    /// Until which frame the game should advance
    run_until_frame: Option<usize>,

    /// Whether or not the current state of the game is clean or has potentially been modified
    clean_state: bool,

    /// Previous value of clean_state, used to switch between grid colors
    clean_state_previous: bool,

    /// Time instant of when the last clean_state switch occured, used to fade between grid colors
    clean_state_instant: Option<Instant>,

    /// Current blend color of the grid
    grid_colour: Colour,

    /// Current clear color
    grid_colour_background: Colour,

    /// New RNG seed selected by the user, if they have changed it, to be taken into use on next frame advance
    new_rand: Option<FrameRng>,

    /// Pending Window Trick clock jump (ms) to be applied on the next frame advance
    new_time_delta_ms: Option<u64>,
    window_trick_advance_req: bool,
    window_trick: window_trick::WindowTrickState,

    /// The currently open windows
    windows: Vec<(Box<dyn Window>, bool)>,

    /// List of PathBufs to savestate files
    save_paths: Vec<PathBuf>,

    /// Path of the keybind file
    keybind_path: PathBuf,

    /// Active keybindings
    keybindings: keybinds::Keybindings,

    win_frame_height: f32,
    win_border_size: f32,
    win_padding: Vec2<f32>,

    active_tab: WorkspaceTab,
    persist_record_project: bool,
    record_initialized: bool,
    pre_init_state: SaveState,
    record_snapshot: Option<RecordSnapshot>,
    replay_resume_state: Option<SaveState>,
    replay_resume_vfs: Option<Shared<HashMap<PathBuf, Option<Vec<u8>>>>>,
    replay_player: ReplayPlayerState,
    replay_settings: ReplaySettings,
    replay_settings_window: ReplaySettingsWindow,
    object_classifier: ObjectClassifier,
    mesh_cache: ColliderMeshCache,
    record_trajectory: Vec<Option<TrajectoryPoint>>,
    record_trajectory_version: u64,
    record_trajectory_scanner: Option<RecordTrajectoryScanner>,
    record_trajectory_scan_failed_hash: Option<u64>,
    armed_special: [bool; 256],
    armed_mouse_special: [bool; 3],
    client_settings: ClientSettings,
    client_settings_ui: ClientSettingsUiState,
    theme_dirty: bool,
    confirm_continue_tas_open: bool,
    pending_shortcut: Option<PendingShortcut>,
    record_settings: RecordSettings,
    record_settings_window: RecordSettingsWindow,
    record_history: RecordFrameHistory,
    tas_assist: tas_assist::TasAssistState,
    shortcut_finder: shortcut_finder::ShortcutFinderState,
    savestate_meta: savestate_window::SaveStateMetaStore,
    watch_store: watch_window::WatchStore,
    frame_stepper_req: FrameStepperRequest,
    stepped_this_frame: bool,
    replay_edit_rev: u64,
    pending_seek: Option<PendingRecordSeek>,
    window_focused: bool,
    window_minimized: bool,
    last_mouse_pos: Option<[f32; 2]>,
    exit_action: Option<SessionExit>,
    discord_rpc: Option<&'g DiscordRpcClient>,
    rpc_mode_start_unix: i64,
    rpc_last_mode: WorkspaceTab,
    rpc_last_sync: Instant,
    rpc_dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpecialInputFunc {
    PressRelease,
    PressReleasePress,
    TapEveryFrame,
    CactusRelease,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum KeyState {
    Neutral,
    NeutralWillPress,
    NeutralWillDouble,
    NeutralWillTriple,
    NeutralWillCactus,
    NeutralDoubleEveryFrame,
    Held,
    HeldWillRelease,
    HeldWillDouble,
    HeldWillTriple,
    HeldDoubleEveryFrame,
}

impl KeyState {
    pub fn apply_special(&mut self, func: SpecialInputFunc) {
        *self = match func {
            SpecialInputFunc::PressRelease => {
                if self.is_held() {
                    Self::HeldWillDouble
                } else {
                    Self::NeutralWillDouble
                }
            },
            SpecialInputFunc::PressReleasePress => {
                if self.is_held() {
                    Self::HeldWillTriple
                } else {
                    Self::NeutralWillTriple
                }
            },
            SpecialInputFunc::TapEveryFrame => {
                if self.is_held() {
                    if *self == Self::HeldDoubleEveryFrame {
                        Self::Held
                    } else {
                        Self::HeldDoubleEveryFrame
                    }
                } else {
                    if *self == Self::NeutralDoubleEveryFrame {
                        Self::Neutral
                    } else {
                        Self::NeutralDoubleEveryFrame
                    }
                }
            },
            SpecialInputFunc::CactusRelease => {
                if self.is_held() {
                    Self::HeldWillRelease
                } else {
                    Self::NeutralWillCactus
                }
            },
        };
    }

    pub fn badge(&self) -> Option<&'static str> {
        match self {
            Self::NeutralWillDouble | Self::HeldWillDouble => Some("P-R"),
            Self::NeutralWillTriple | Self::HeldWillTriple => Some("P-R-P"),
            Self::NeutralDoubleEveryFrame | Self::HeldDoubleEveryFrame => Some("TAP*"),
            Self::NeutralWillCactus => Some("CAC"),
            Self::Neutral | Self::NeutralWillPress | Self::Held | Self::HeldWillRelease => None,
        }
    }

    fn is_held(&self) -> bool {
        matches!(
            self,
            Self::Held
                | Self::HeldWillRelease
                | Self::HeldWillDouble
                | Self::HeldWillTriple
                | Self::HeldDoubleEveryFrame
        )
    }

    pub fn ends_in_press(&self) -> bool {
        matches!(
            self,
            Self::Held
                | Self::NeutralWillPress
                | Self::HeldWillDouble
                | Self::HeldDoubleEveryFrame
                | Self::NeutralWillTriple
        )
    }
    pub fn starts_with_press(&self) -> bool {
        matches!(
            self,
            Self::Held
                | Self::HeldWillRelease
                | Self::HeldWillDouble
                | Self::HeldWillTriple
                | Self::HeldDoubleEveryFrame
        )
    }

    fn reset_to_state(&mut self, target_state: KeyState) {
        let starts_with_press = self.starts_with_press();
        if target_state.starts_with_press() == starts_with_press {
            *self = target_state;
        } else if starts_with_press {
            // target state expects button released, previous state is held
            *self = match target_state {
                KeyState::Neutral
                    | KeyState::NeutralWillCactus
                    | KeyState::NeutralWillDouble
                    | KeyState::NeutralDoubleEveryFrame
                    => KeyState::HeldWillRelease,
                KeyState::NeutralWillTriple
                    | KeyState::NeutralWillPress
                    => KeyState::HeldWillDouble,
                _ => unreachable!(),
            };
        } else {
            // target state expects button held, previous state is released
            *self = match target_state {
                KeyState::Held
                    | KeyState::HeldWillDouble
                    | KeyState::HeldDoubleEveryFrame
                    => KeyState::NeutralWillPress,
                KeyState::HeldWillTriple
                    | KeyState::HeldWillRelease
                    => KeyState::NeutralWillDouble,
                _ => unreachable!(),
            };
        }
    }

    fn click(&mut self) {
        *self = match self {
            Self::Neutral => Self::NeutralWillPress,
            Self::NeutralWillPress
            | Self::NeutralWillDouble
            | Self::NeutralWillTriple
            | Self::NeutralWillCactus
            | Self::NeutralDoubleEveryFrame => Self::Neutral,
            Self::Held => Self::HeldWillRelease,
            Self::HeldWillRelease | Self::HeldWillDouble | Self::HeldWillTriple | Self::HeldDoubleEveryFrame => {
                Self::Held
            },
        }
    }

    fn reset_to(&mut self, pressed: bool) {
        *self = if pressed {
            if *self == Self::HeldDoubleEveryFrame {
                Self::HeldDoubleEveryFrame
            } else {
                Self::Held
            }
        } else {
            if *self == Self::NeutralDoubleEveryFrame {
                Self::NeutralDoubleEveryFrame
            } else {
                Self::Neutral
            }
        };
    }

    fn menu(&mut self, frame: &imgui::Ui) -> bool {
        self.menu_localized(frame, Language::English)
    }

    pub fn menu_localized(&mut self, frame: &imgui::Ui, lang: Language) -> bool {
        if self.is_held() {
            if frame.menu_item(tr(lang, "(Keep Held)", "(Удерживать)")) {
                *self = KeyState::Held;
                false
            } else if frame.menu_item(tr(lang, "Release", "Отпустить")) {
                *self = KeyState::HeldWillRelease;
                false
            } else if frame.menu_item(tr(lang, "Release, Press", "Отпустить, Нажать")) {
                *self = KeyState::HeldWillDouble;
                false
            } else if frame.menu_item(tr(lang, "Release, Press, Release", "Отпустить, Нажать, Отпустить")) {
                *self = KeyState::HeldWillTriple;
                false
            } else if frame.menu_item(tr(lang, "Tap Every Frame", "Нажимать каждый кадр")) {
                *self = KeyState::HeldDoubleEveryFrame;
                false
            } else {
                true
            }
        } else {
            if frame.menu_item(tr(lang, "(Keep Neutral)", "(Не нажимать)")) {
                *self = KeyState::Neutral;
                false
            } else if frame.menu_item(tr(lang, "Press", "Нажать")) {
                *self = KeyState::NeutralWillPress;
                false
            } else if frame.menu_item(tr(lang, "Press, Release", "Нажать, Отпустить")) {
                *self = KeyState::NeutralWillDouble;
                false
            } else if frame.menu_item(tr(lang, "Press, Release, Press", "Нажать, Отпустить, Нажать")) {
                *self = KeyState::NeutralWillTriple;
                false
            } else if frame.menu_item(tr(lang, "Tap Every Frame", "Нажимать каждый кадр")) {
                *self = KeyState::NeutralDoubleEveryFrame;
                false
            } else if frame.menu_item(tr(lang, "Cactus-Release", "Cactus-Release")) {
                *self = KeyState::NeutralWillCactus;
                false
            } else {
                true
            }
        }
    }

    pub fn repr(&self) -> &'static str {
        self.repr_localized(Language::English)
    }

    pub fn repr_localized(&self, lang: Language) -> &'static str {
        match self {
            Self::Neutral => tr(lang, "Neutral", "Отпущена"),
            Self::NeutralWillPress => tr(lang, "Neutral; will press", "Отпущена; будет нажата"),
            Self::NeutralWillDouble => tr(lang, "Neutral; will press and release", "Отпущена; нажать и отпустить"),
            Self::NeutralWillTriple => tr(lang, "Neutral; will press, release, press", "Отпущена; нажать, отпустить, нажать"),
            Self::NeutralDoubleEveryFrame => tr(lang, "Neutral; will tap on each frame", "Отпущена; тап каждый кадр"),
            Self::NeutralWillCactus => tr(lang, "Neutral; will cactus-release", "Отпущена; cactus-release"),
            Self::Held => tr(lang, "Held", "Удерживается"),
            Self::HeldWillRelease => tr(lang, "Held; will release", "Удерживается; будет отпущена"),
            Self::HeldWillDouble => tr(lang, "Held; will release and press", "Удерживается; отпустить и нажать"),
            Self::HeldWillTriple => tr(lang, "Held; will release, press, release", "Удерживается; отпустить, нажать, отпустить"),
            Self::HeldDoubleEveryFrame => tr(lang, "Held; will tap on each frame", "Удерживается; тап каждый кадр"),
        }
    }

    /// Draws the coloured rectangle according to the current state of the button.
    /// Doesn't render any text on it.
    pub fn draw_keystate(&self, frame: &imgui::Ui, position: Vec2<f32>, size: Vec2<f32>) {
        self.draw_keystate_colored(frame, position, size, &VisualColors::default());
    }

    pub fn draw_keystate_colored(
        &self,
        frame: &imgui::Ui,
        position: Vec2<f32>,
        size: Vec2<f32>,
        colors: &VisualColors,
    ) {
        let btn_neutral = VisualColors::to_colour(colors.btn_neutral);
        let btn_held = VisualColors::to_colour(colors.btn_held);
        let btn_cactus = VisualColors::to_colour(colors.btn_cactus);
        let (btn_ndouble, btn_ntriple, btn_hdouble, btn_htriple) = colors.derived_button_shades();

        let window_position: Vec2<f32> = frame.window_pos().into();
        let alpha = if frame.is_item_hovered() { 255 } else { 190 };
        let r1_min = position + window_position;
        let r1_max = r1_min + Vec2((size.0 / 2.0).floor(), size.1);
        let r2_min = Vec2(position.0 + (size.0 / 2.0).floor(), position.1) + window_position;
        let r2_max = position + size + window_position;
        match self {
            KeyState::Neutral => {
                frame.rect(position + window_position, position + size + window_position, btn_neutral, alpha)
            },
            KeyState::Held => {
                frame.rect(position + window_position, position + size + window_position, btn_held, alpha)
            },
            KeyState::NeutralWillPress => {
                frame.rect(r1_min, r1_max, btn_neutral, alpha);
                frame.rect(r2_min, r2_max, btn_held, alpha);
            },
            KeyState::NeutralWillDouble | KeyState::NeutralDoubleEveryFrame => {
                frame.rect(r1_min, r1_max, btn_neutral, alpha);
                frame.rect(r2_min, r2_max, btn_hdouble, alpha);
            },
            KeyState::NeutralWillTriple => {
                frame.rect(r1_min, r1_max, btn_neutral, alpha);
                frame.rect(r2_min, r2_max, btn_htriple, alpha);
            },
            KeyState::NeutralWillCactus => {
                frame.rect(r1_min, r1_max, btn_neutral, alpha);
                frame.rect(r2_min, r2_max, btn_cactus, alpha);
            },
            KeyState::HeldWillRelease => {
                frame.rect(r1_min, r1_max, btn_held, alpha);
                frame.rect(r2_min, r2_max, btn_neutral, alpha);
            },
            KeyState::HeldWillDouble | KeyState::HeldDoubleEveryFrame => {
                frame.rect(r1_min, r1_max, btn_held, alpha);
                frame.rect(r2_min, r2_max, btn_ndouble, alpha);
            },
            KeyState::HeldWillTriple => {
                frame.rect(r1_min, r1_max, btn_held, alpha);
                frame.rect(r2_min, r2_max, btn_ntriple, alpha);
            },
        }
        frame.rect_outline(
            position + window_position,
            position + size + window_position,
            Colour::new(0.4, 0.4, 0.65),
            u8::MAX,
        );
    }

    pub fn push_key_inputs(&self, key: u8, inputs: &mut Vec<replay::Input>) {
        match self {
            Self::NeutralWillPress => {
                inputs.push(replay::Input::KeyPress(key));
            },
            Self::NeutralWillDouble | Self::NeutralDoubleEveryFrame => {
                inputs.push(replay::Input::KeyPress(key));
                inputs.push(replay::Input::KeyRelease(key));
            },
            Self::NeutralWillTriple => {
                inputs.push(replay::Input::KeyPress(key));
                inputs.push(replay::Input::KeyRelease(key));
                inputs.push(replay::Input::KeyPress(key));
            },
            Self::HeldWillRelease | Self::NeutralWillCactus => {
                inputs.push(replay::Input::KeyRelease(key));
            },
            Self::HeldWillDouble | Self::HeldDoubleEveryFrame => {
                inputs.push(replay::Input::KeyRelease(key));
                inputs.push(replay::Input::KeyPress(key));
            },
            Self::HeldWillTriple => {
                inputs.push(replay::Input::KeyRelease(key));
                inputs.push(replay::Input::KeyPress(key));
                inputs.push(replay::Input::KeyRelease(key));
            },
            Self::Neutral | Self::Held => (),
        }
    }

    pub fn push_mouse_inputs(&self, button: i8, inputs: &mut Vec<replay::Input>) {
        match self {
            Self::NeutralWillPress => {
                inputs.push(replay::Input::MousePress(button));
            },
            Self::NeutralWillDouble | Self::NeutralDoubleEveryFrame => {
                inputs.push(replay::Input::MousePress(button));
                inputs.push(replay::Input::MouseRelease(button));
            },
            Self::NeutralWillTriple => {
                inputs.push(replay::Input::MousePress(button));
                inputs.push(replay::Input::MouseRelease(button));
                inputs.push(replay::Input::MousePress(button));
            },
            Self::HeldWillRelease | Self::NeutralWillCactus => {
                inputs.push(replay::Input::MouseRelease(button));
            },
            Self::HeldWillDouble | Self::HeldDoubleEveryFrame => {
                inputs.push(replay::Input::MouseRelease(button));
                inputs.push(replay::Input::MousePress(button));
            },
            Self::HeldWillTriple => {
                inputs.push(replay::Input::MouseRelease(button));
                inputs.push(replay::Input::MousePress(button));
                inputs.push(replay::Input::MouseRelease(button));
            },
            Self::Neutral | Self::Held => (),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub enum InputMode {
    Mouse,
    Direct,
}

#[derive(Deserialize, Serialize)]
pub enum WindowKind {
    Control,
    Game,
    InstanceReports,
    Input,
    Savestates,
    InputEditor,
    Keybindings,
    Macro(usize),
    Console(usize),
}

#[derive(Deserialize, Serialize)]
pub struct ProjectConfig {
    ui_width: u16,
    ui_height: u16,
    ui_maximised: bool,
    rerecords: u64,
    watched_ids: Vec<i32>,
    open_windows: Vec<WindowKind>,
    full_keyboard: bool,
    input_mode: InputMode,
    quicksave_slot: usize,
    config_path: PathBuf,
    is_read_only: bool,
    current_frame: usize,
    set_mouse_using_textbox: bool,
}

const SAVE_SLOT_COUNT: usize = 16;

fn checked_quicksave_slot(slot: usize) -> usize {
    if slot < SAVE_SLOT_COUNT { slot } else { 0 }
}

#[cfg(test)]
#[test]
fn config_accepts_only_existing_quicksave_slots() {
    assert_eq!(checked_quicksave_slot(SAVE_SLOT_COUNT - 1), SAVE_SLOT_COUNT - 1);
    assert_eq!(checked_quicksave_slot(SAVE_SLOT_COUNT), 0);
}

impl ProjectConfig {
    fn from_file_or_default(config_path: &PathBuf) -> Self {
        let default_config = Self {
            ui_width: 1280,
            ui_height: 720,
            ui_maximised: false,
            rerecords: 0,
            watched_ids: Vec::new(),
            open_windows: Vec::new(),
            full_keyboard: false,
            input_mode: InputMode::Mouse,
            quicksave_slot: 0,
            config_path: config_path.clone(),
            is_read_only: false,
            current_frame: 0,
            set_mouse_using_textbox: false,
        };

        if let Some(parent) = config_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let backup = config_path.with_extension("cfg.bak");
        let read = |path: &Path| File::open(path).ok().and_then(|f| bincode::deserialize_from::<_, Self>(f).ok());
        let mut config = if let Some(config) = read(config_path) {
            config
        } else if let Some(config) = read(&backup) {
            if config_path.exists() {
                match restore_project_file(config_path, &backup) {
                    Ok(message) => eprintln!("{message}"),
                    Err(error) => eprintln!("Could not restore project.cfg on disk: {error}"),
                }
            }
            config
        } else {
            if !config_path.exists() {
                if let Some(error) = default_config.save() { eprintln!("{error}"); }
            } else {
                eprintln!("Cannot parse project.cfg or its backup. Using defaults.");
            }
            default_config
        };
        // Old projects could persist a built-in window, which would panic during startup.
        config.open_windows.retain(|kind| !matches!(kind, WindowKind::Control | WindowKind::Game
            | WindowKind::InstanceReports | WindowKind::Input | WindowKind::Savestates));
        // update path in case the project was moved
        config.config_path = config_path.clone();
        let slot = checked_quicksave_slot(config.quicksave_slot);
        if slot != config.quicksave_slot {
            eprintln!("Warning: Invalid quicksave slot {} in project.cfg; using slot 1.", config.quicksave_slot);
            config.quicksave_slot = slot;
        }
        config
    }

    /// Saves the configuration file. If that failed it will return a description of the error, otherwise None
    pub fn save(&self) -> Option<String> {
        use std::io::Write;
        let bytes = match bincode::serialize(self) {
            Ok(bytes) => bytes,
            Err(error) => return Some(format!("Could not serialize project.cfg: {error}")),
        };
        if let Err(error) = project_config_store::replace_with(&self.config_path, |f| f.write_all(&bytes)) {
            return Some(format!("Could not save project.cfg: {error}"));
        }
        let backup = self.config_path.with_extension("cfg.bak");
        project_config_store::replace_with(&backup, |f| f.write_all(&bytes)).err()
            .map(|error| format!("Could not save project.cfg backup: {error}"))
    }
}

impl Game {
    pub fn record(&mut self, project_path: PathBuf, pause: bool, start_save_path: Option<&PathBuf>) {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let _ = self.run_studio(
            project_path,
            pause,
            start_save_path,
            WorkspaceTab::Record,
            None,
            true,
            &exe_dir,
            None,
            None,
            None,
        );
    }

    pub fn run_studio(
        &mut self,
        project_path: PathBuf,
        pause: bool,
        start_save_path: Option<&PathBuf>,
        initial_tab: WorkspaceTab,
        initial_replay: Option<(Replay, String, Option<SaveState>, Option<PathBuf>)>,
        persist_record_project: bool,
        exe_dir: &Path,
        fast_forward_to: Option<usize>,
        output_bin: Option<&PathBuf>,
        discord_rpc: Option<&DiscordRpcClient>,
    ) -> SessionExit {
        if persist_record_project {
            let _ = std::fs::create_dir_all(&project_path);
        }

        let mut save_buffer = savestate::Buffer::new();
        let mut startup_successful = true;
        // An explicitly opened .bin is already parsed by the launcher. Reject it
        // before the record workspace can create/truncate any project checkpoint.
        if let Some(state) = initial_replay.as_ref().and_then(|(_, _, state, _)| state.as_ref()) {
            if let Err(message) = state.validate_game(self) {
                win_dialogs::show_error_box("OpenGMK", &message);
                return SessionExit::ReturnToLauncher;
            }
        }


        let config_path = {
            let mut p = project_path.clone();
            p.push("project.cfg");
            p
        };
        let mut config = if persist_record_project {
            ProjectConfig::from_file_or_default(&config_path)
        } else {
            ProjectConfig {
                ui_width: 1280,
                ui_height: 720,
                ui_maximised: false,
                rerecords: 0,
                watched_ids: Vec::new(),
                open_windows: Vec::new(),
                full_keyboard: false,
                input_mode: InputMode::Mouse,
                quicksave_slot: 0,
                config_path: config_path.clone(),
                is_read_only: false,
                current_frame: 0,
                set_mouse_using_textbox: false,
            }
        };
        let mut replay = Replay::new(if let GameClock::SpoofedNanos(t) = self.clock { t } else { 0 }, self.rand.seed());

        let ini_filename = if persist_record_project {
            let mut p = project_path.clone();
            p.push("imgui.ini");
            p
        } else {
            exe_dir.join("replay_imgui.ini")
        };

        let client_settings = ClientSettings::load_or_default(exe_dir);
        let mut context = imgui::Context::create();
        context.set_clipboard_backend(EmuClipboardProvider);
        context.set_ini_filename(ini_filename);
        setup_imgui_font(&mut context, false);
        client_settings.apply_to_imgui(context.style_mut());

        let io = context.io_mut();
        io.backend_flags.insert(imgui::BackendFlags::RENDERER_HAS_VTX_OFFSET);
        io.display_size = [f32::from(config.ui_width), f32::from(config.ui_height)];

        // TODO probably don't store these textures in the same places as the game textures
        let fonts = context.fonts();
        let font_tex = fonts.build_rgba32_texture();
        let font = self
            .renderer
            .upload_sprite(font_tex.data.into(), font_tex.width as _, font_tex.height as _, 0, 0)
            .expect("Failed to upload UI font");

        if font.0 < 0 {
            panic!("Failed to upload UI font");
        } else {
            fonts.tex_id = imgui::TextureId::new(font.0 as usize);
        }

        let mut clean_state = true;
        // Generate white grid sprite. Color is blended in when drawn.
        // It's not entirely accurate to the K3 one anymore, someone's probably going to be upset at that.
        let grid = (0i32..(64 * 64 * 4))
            .map(|i| {
                let n = i >> 2; // pixel index (floor(index/4))
                let x = n % 64;
                let y = n / 64;
                let c = (31..34).contains(&(y - x).abs()) || (31..34).contains(&(y + x - 63).abs());
                match (i & 1 != 0, i & 2 != 0) {
                    (false, false) => u8::from(c) * 255, // r
                    (true, false)  => u8::from(c) * 255, // g
                    (false, true)  => u8::from(c) * 255, // b
                    (true, true)   => u8::from(c) * 255, // a
                }
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        let grid_ref = self.renderer.upload_sprite(grid, 64, 64, 0, 0).expect("Failed to upload UI images");
        let grid_start = Instant::now();

        let mut keyboard_state = [KeyState::Neutral; 256];
        let mut mouse_state = [KeyState::Neutral; 3];

        let ui_renderer_state = RendererState {
            model_matrix: self.renderer.get_model_matrix(),
            alpha_blending: true,
            colour_blending: true,
            blend_mode: self.renderer.get_blend_mode(),
            pixel_interpolation: true,
            texture_repeat: false,
            texture_rects: self.renderer.get_texture_rects(),
            vsync: client_settings.effective_vsync(),
            ambient_colour: self.renderer.get_ambient_colour(),
            using_3d: false,
            depth: self.renderer.get_depth(),
            depth_test: false,
            write_depth: false,
            culling: false,
            perspective: false,
            fog: None,
            gouraud: false,
            lighting_enabled: false,
            lights: self.renderer.get_lights(),
            circle_precision: self.renderer.get_circle_precision(),
            primitive_2d: self.renderer.get_primitive_2d(),
            primitive_3d: self.renderer.get_primitive_3d(),
            zbuf_trashed: self.renderer.get_zbuf_trashed(),
        };
        self.renderer.set_vsync(ui_renderer_state.vsync);

        // Capture pristine pre-init state AFTER uploading the 2 UI sprites (font & grid)
        let pre_init_state = SaveState::from(
            self,
            Replay::new(if let GameClock::SpoofedNanos(t) = self.clock { t } else { 0 }, self.rand.seed()),
            ui_renderer_state.clone(),
            true,
        );

        let save_paths = (0..SAVE_SLOT_COUNT)
            .map(|i| {
                let mut path = project_path.clone();
                path.push(&format!("save{}.bin", i + 1));
                path
            })
            .collect::<Vec<_>>();

        let mut game_running = true; // false indicates the game closed or crashed, and so advancing is not allowed
        let mut err_string: Option<String> = None;

        let mut savestate;
        let mut renderer_state;

        let mut pause_loaded_backup = false;
        macro_rules! load_backup_recording {
            () => {
                let mut backup_path = project_path.clone();
                backup_path.push("backup.gmtas");

                if backup_path.exists() {
                    match project_backup(&backup_path, if pause { None } else { Some(&replay) }, &mut err_string) {
                        Ok(backup_replay) => {
                            if pause {
                                self.rand.set_seed(backup_replay.start_seed);
                                self.clock = GameClock::SpoofedNanos(backup_replay.start_time);
                                replay.start_seed = backup_replay.start_seed;
                                replay.start_time = backup_replay.start_time;
                                replay.startup_events = backup_replay.startup_events.clone();
                                #[allow(unused_assignments)]
                                {
                                    pause_loaded_backup = true;
                                }
                            }

                            if backup_replay.contains_part(&replay) {
                                replay = backup_replay;
                            } else if pause {
                                println!("Warning: Game is not part of backup replay");
                            }
                        },
                        Err(e) => err_string = Some(format!("Warning: Failed to load backup replay: {:?}", e)),
                    }
                }
            };
        }

        if pause {
            config.is_read_only = true;
            load_backup_recording!();
        }

        let start_save_loaded = if initial_tab == WorkspaceTab::Replay {
            match start_save_path {
                Some(path) => match SaveState::from_file_for_game(path, &mut save_buffer, self) {
                    Ok(state) => Some(state),
                    Err(err) => {
                        win_dialogs::show_error_box("OpenGMK", &format!("Cannot load {}: {:?}", path.display(), err));
                        return SessionExit::ReturnToLauncher;
                    }
                },
                None => None,
            }
        } else {
            None
        };

        let mut record_initialized = true;
        let skip_record_init = initial_tab == WorkspaceTab::Replay && initial_replay.is_some();

        if skip_record_init {
            record_initialized = false;
            renderer_state = ui_renderer_state.clone();
            savestate = pre_init_state.clone();
        } else if start_save_path.is_none() && (!save_paths[config.quicksave_slot].exists() || pause) {
            if pause_loaded_backup {
                self.stored_events.extend(replay.startup_events.iter().cloned());
                self.replay_consume_events = true;
            }
            if let Err(e) = match self.init() {
                Ok(()) => match self.scene_change {
                    Some(SceneChange::Room(id)) => self.load_room(id),
                    Some(SceneChange::Restart) => self.restart(),
                    Some(SceneChange::End) => match self.run_game_end_events() {
                        Ok(()) => {
                            err_string = Some("Warning: Game ended during startup.".into());
                            Ok(())
                        },
                        Err(e) => Err(format!("Game ended during startup and crashed during Game End: {}", e).into()),
                    },
                    Some(SceneChange::Load(ref mut path)) => {
                        let path = std::mem::take(path);
                        self.load_gm_save(path)
                    },
                    None => Ok(()),
                },
                Err(e) => Err(e),
            } {
                game_running = false;
                startup_successful = false;
                err_string = Some(format!("(Fatal) Game crashed during startup: {}", e));
            }
            self.replay_consume_events = false;
            if !pause_loaded_backup {
                for ev in self.stored_events.iter() {
                    replay.startup_events.push(ev.clone());
                }
            }
            self.stored_events.clear();

            self.renderer.resize_framebuffer(config.ui_width.into(), config.ui_height.into(), true);
            renderer_state = self.renderer.state();
            self.renderer.set_state(&ui_renderer_state);

            config.current_frame = 0;

            if pause && save_paths[config.quicksave_slot].exists() {
                match project_quicksave(&save_paths, config.quicksave_slot, &mut save_buffer, self, &mut err_string) {
                    Ok(save) => savestate = save,
                    Err(e) => {
                        // Just to initialize renderer_state and keep the compiler happy, this won't be used...
                        renderer_state = ui_renderer_state.clone();
                        err_string = Some(format!("(Fatal) Error loading quicksave file: {:?}", e));
                        savestate = SaveState::from(self, replay.clone(), renderer_state.clone(), false);
                        startup_successful = false;
                        game_running = false;
                    },
                }
            } else {
                let mut save_replay = replay.clone();
                save_replay.truncate_frames(config.current_frame);
                savestate = SaveState::from(self, save_replay, renderer_state.clone(), true);

                if let Err(err) = savestate.save_to_file(&save_paths[config.quicksave_slot], &mut save_buffer) {
                    err_string = Some(format!(
                        concat!(
                            "Warning: failed to create {:?} (it has still been saved in memory)\n\n",
                            "Error message: {:?}",
                        ),
                        save_paths[config.quicksave_slot].file_name(),
                        err,
                    ));
                }
                if config.is_read_only {
                    load_backup_recording!();
                }
            }
        } else {
            let state = match start_save_path {
                Some(path) => SaveState::from_file_for_game(path, &mut save_buffer, self),
                None => project_quicksave(&save_paths, config.quicksave_slot, &mut save_buffer, self, &mut err_string),
            };
            if state.is_ok() && err_string.is_some() && start_save_path.is_none() {
                config.is_read_only = true;
            }
            match state {
                Ok(state) => {
                    let (rep, ren) = state.clone().load_into(self);
                    config.current_frame = rep.frame_count();

                    if config.is_read_only {
                        let mut backup_path = project_path.clone();
                        backup_path.push("backup.gmtas");

                        if backup_path.exists() {
                            match project_backup(&backup_path, Some(&rep), &mut err_string) {
                                Ok(backup_replay) => {
                                    if backup_replay.contains_part(&rep) {
                                        replay = backup_replay;
                                    } else {
                                        replay = rep;
                                    }
                                },
                                Err(e) => {
                                    err_string = Some(format!("Warning: Failed to load backup replay: {:?}", e));
                                    replay = rep
                                },
                            }
                        } else {
                            replay = rep;
                        }
                    } else {
                        replay = rep;
                    }
                    clean_state = state.clean_state;
                    renderer_state = ren;

                    for (i, state) in keyboard_state.iter_mut().enumerate() {
                        *state =
                            if self.input.keyboard_check_direct(i as u8) { KeyState::Held } else { KeyState::Neutral };
                    }

                    for (i, state) in mouse_state.iter_mut().enumerate() {
                        *state =
                            if self.input.mouse_check_button(i as i8 + 1) { KeyState::Held } else { KeyState::Neutral };
                    }

                    self.renderer.resize_framebuffer(config.ui_width.into(), config.ui_height.into(), false);
                    self.renderer.set_state(&ui_renderer_state);
                    savestate = state;
                },
                Err(e) => {
                    // Just to initialize renderer_state and keep the compiler happy, this won't be used...
                    renderer_state = ui_renderer_state.clone();
                    err_string = Some(format!("(Fatal) Error loading quicksave file: {:?}", e));
                    savestate = SaveState::from(self, replay.clone(), renderer_state.clone(), false);
                    startup_successful = false;
                    game_running = false;
                },
            }
        }

        if config.ui_maximised {
            self.window.set_maximised(true);
        } else {
            self.window.set_size((config.ui_width, config.ui_height));
        }

        for (i, state) in keyboard_state.iter_mut().enumerate() {
            if self.input.keyboard_check_direct(i as u8) {
                *state = KeyState::Held;
            }
        }
        for (i, state) in mouse_state.iter_mut().enumerate() {
            if self.input.mouse_check_button(i as i8 + 1) {
                *state = KeyState::Held;
            }
        }

        let mut keybind_path = project_path.clone();
        keybind_path.push("keybindings.cfg");

        let instance_reports = config.watched_ids.iter().map(|id| (*id, InstanceReport::new(&*self, *id))).collect();
        let keybindings = if persist_record_project {
            keybinds::Keybindings::from_file_or_default(&keybind_path)
        } else {
            keybinds::Keybindings::default()
        };

        let replay_settings = ReplaySettings::load_or_default(exe_dir);
        let replay_settings_window = ReplaySettingsWindow::new();
        let record_settings = RecordSettings::load_or_default(exe_dir);
        let record_settings_window = RecordSettingsWindow::new();
        let mut record_history = RecordFrameHistory::new();
        record_history.apply_settings(record_settings.greenzone_max_mb, record_settings.greenzone_interval);
        let mut object_classifier = ObjectClassifier::new();
        let mesh_cache = ColliderMeshCache::new();
        let mut savestate_meta =
            savestate_window::SaveStateMetaStore::load_or_default(&project_path, 16, persist_record_project);
        let watch_store = watch_window::WatchStore::load_or_default(&project_path, persist_record_project);
        self.render_filter = if initial_tab == WorkspaceTab::Record {
            record_settings.to_visual_filter()
        } else {
            ScreenVisualFilter::default()
        };
        let mut replay_player = ReplayPlayerState::new(
            pre_init_state.clone(),
            initial_replay
                .as_ref()
                .and_then(|(_, _, _, dir)| dir.clone())
                .or_else(|| persist_record_project.then(|| project_path.clone())),
        );

        let mut record_trajectory = Vec::new();
        if record_initialized {
            if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                self,
                &mut object_classifier,
                record_settings.player_object_override,
                &record_settings.object_overrides,
                record_settings.revision,
                2,
            ) {
                let idx = config.current_frame;
                record_trajectory.resize(idx + 1, None);
                record_trajectory[idx] = Some(TrajectoryPoint {
                    room_id,
                    x,
                    y,
                    is_action_frame: false,
                });
            }
        }

        if let Some((rep, name, bin_st, _)) = initial_replay.filter(|_| startup_successful) {
            if initial_tab == WorkspaceTab::Replay {
                replay = rep.clone();
                replay_player.load_replay_data(
                    self,
                    rep,
                    name,
                    bin_st,
                    start_save_loaded,
                    &mut renderer_state,
                    &ui_renderer_state,
                    config.ui_width,
                    config.ui_height,
                    &mut object_classifier,
                    &replay_settings,
                    fast_forward_to.is_none(),
                );
                replay_player.is_project_tas = true;
                if let Some(ff) = fast_forward_to {
                    let total = replay_player.active_replay.frame_count();
                    let target = if ff == 0 || output_bin.is_some() { total } else { ff.min(total) };
                    replay_player.cancel_scan();
                    replay_player.seek_to_frame(
                        target,
                        self,
                        &mut renderer_state,
                        &ui_renderer_state,
                        config.ui_width,
                        config.ui_height,
                        &mut object_classifier,
                        &replay_settings,
                    );
                    if let Some(bin_path) = output_bin {
                        let mut rep_out = replay_player.active_replay.clone();
                        rep_out.truncate_frames(replay_player.current_frame);
                        let st = SaveState::from(self, rep_out, renderer_state.clone(), true);
                        if let Err(e) = st.save_to_file(bin_path, &mut save_buffer) {
                            replay_player.err_string = Some(format!("Failed to write {:?}: {:?}", bin_path, e));
                        }
                    }
                    replay_player.playing = target < total;
                }
            } else {
                replay = rep.clone();
                if let Some(ff) = fast_forward_to {
                    let total = rep.frame_count();
                    let target = if ff == 0 || output_bin.is_some() { total } else { ff.min(total) };
                    replay_player.load_replay_data(
                        self,
                        rep,
                        name,
                        bin_st,
                        None,
                        &mut renderer_state,
                        &ui_renderer_state,
                        config.ui_width,
                        config.ui_height,
                        &mut object_classifier,
                        &replay_settings,
                        false,
                    );
                    replay_player.is_project_tas = true;
                    replay_player.cancel_scan();
                    replay_player.seek_to_frame(
                        target,
                        self,
                        &mut renderer_state,
                        &ui_renderer_state,
                        config.ui_width,
                        config.ui_height,
                        &mut object_classifier,
                        &replay_settings,
                    );
                    config.current_frame = replay_player.current_frame;
                    config.is_read_only = config.current_frame < replay.frame_count();
                    record_trajectory = replay_player.trajectory.clone();
                    for (i, state) in keyboard_state.iter_mut().enumerate() {
                        *state = if self.input.keyboard_check_direct(i as u8) {
                            KeyState::Held
                        } else {
                            KeyState::Neutral
                        };
                    }
                    for (i, state) in mouse_state.iter_mut().enumerate() {
                        *state = if self.input.mouse_check_button(i as i8 + 1) {
                            KeyState::Held
                        } else {
                            KeyState::Neutral
                        };
                    }
                    let mut save_rep = replay.clone();
                    save_rep.truncate_frames(config.current_frame);
                    savestate = SaveState::from(self, save_rep, renderer_state.clone(), true);
                    if let Some(bin_path) = output_bin {
                        if let Err(e) = savestate.save_to_file(bin_path, &mut save_buffer) {
                            err_string = Some(format!("Failed to write {:?}: {:?}", bin_path, e));
                        }
                    }
                } else {
                    replay_player.seeds = Default::default();
                    replay_player.active_replay = rep;
                    replay_player.source_name = name;
                }
            }
        }

        let mut windows: Vec<(Box<dyn Window>, bool)> = vec![
            (Box::new(game_window::GameWindow::new()), true),
            (Box::new(control_window::ControlWindow::new()), false),
            (Box::new(savestate_window::SaveStateWindow::new(16)), false),
            (Box::new(input_window::InputWindows::new()), false),
            (Box::new(instance_report::InstanceReportWindow::new()), false),
        ];

        for window in &config.open_windows {
            match window {
                WindowKind::InputEditor => windows.push((Box::new(input_edit::InputEditWindow::open(0)), false)),
                WindowKind::Keybindings => windows.push((Box::new(keybinds::KeybindWindow::open(0)), false)),
                WindowKind::Macro(id) => windows.push((Box::new(macro_window::MacroWindow::open(*id)), false)),
                WindowKind::Console(id) => windows.push((Box::new(console::ConsoleWindow::open(*id)), false)),
                WindowKind::Control
                | WindowKind::Game
                | WindowKind::InstanceReports
                | WindowKind::Input
                | WindowKind::Savestates => panic!("Control windows can not be stored in project config"),
            }
        }

        if record_initialized && startup_successful && game_running {
            let p_hash = replay.prefix_hash(config.current_frame);
            let sim_snap = Rc::new(SimSnapshot::capture(self, renderer_state.clone()));
            record_history.seed_full(config.current_frame, p_hash, savestate.clone(), sim_snap);
            if save_paths[config.quicksave_slot].exists() {
                savestate_meta.populate_from_existing_file(
                    config.quicksave_slot,
                    &savestate,
                    self,
                    &save_paths[config.quicksave_slot],
                );
            }
        }

        let (grid_good, clear_good, grid_bad, clear_bad) = client_settings.active_palette().studio_grid_colours();

        /* ----------------------
        Frame loop begins here
        ---------------------- */
        UIState {
            game: self,
            project_path,
            config,
            replay,
            lz4_buffer: save_buffer,
            grid_ref,
            grid_start,
            game_running,
            startup_successful,
            err_string,
            keyboard_state,
            mouse_state,
            new_mouse_pos: None,
            setting_mouse_pos: false,
            ui_renderer_state,
            cached_savestate: savestate,
            game_renderer_state: renderer_state,
            clear_context_menu: false,
            context_menu_window: None,
            context_menu_pos: Vec2(0.0, 0.0),
            run_until_frame: None,
            clean_state,
            clean_state_previous: clean_state,
            clean_state_instant: None,
            grid_colour: if clean_state { grid_good } else { grid_bad },
            grid_colour_background: if clean_state { clear_good } else { clear_bad },
            instance_reports,
            new_rand: None,
            new_time_delta_ms: None,
            window_trick_advance_req: false,
            window_trick: window_trick::WindowTrickState::new(),
            save_paths,
            keybind_path,
            keybindings,
            windows,
            win_border_size: 0.0,
            win_frame_height: 0.0,
            win_padding: Vec2(0.0, 0.0),
            modal_window_handler: None,
            active_tab: initial_tab,
            persist_record_project,
            record_initialized,
            pre_init_state,
            record_snapshot: None,
            replay_resume_state: None,
            replay_resume_vfs: None,
            replay_player,
            replay_settings,
            replay_settings_window,
            object_classifier,
            mesh_cache,
            record_trajectory,
            record_trajectory_version: 1,
            record_trajectory_scanner: None,
            record_trajectory_scan_failed_hash: None,
            armed_special: [false; 256],
            armed_mouse_special: [false; 3],
            client_settings,
            client_settings_ui: ClientSettingsUiState::new(),
            theme_dirty: false,
            confirm_continue_tas_open: false,
            pending_shortcut: None,
            record_settings,
            record_settings_window,
            record_history,
            tas_assist: tas_assist::TasAssistState::new(),
            shortcut_finder: shortcut_finder::ShortcutFinderState::new(),
            savestate_meta,
            watch_store,
            frame_stepper_req: FrameStepperRequest::None,
            stepped_this_frame: false,
            replay_edit_rev: 1,
            pending_seek: None,
            window_focused: true,
            window_minimized: false,
            last_mouse_pos: None,
            exit_action: None,
            discord_rpc,
            rpc_mode_start_unix: discord_rpc::current_unix_secs(),
            rpc_last_mode: initial_tab,
            rpc_last_sync: Instant::now(),
            rpc_dirty: false,
        }
        .run(&mut context)
    }
}

impl UIState<'_> {
    fn sync_discord_rpc(&mut self, mut force: bool) {
        let Some(rpc) = self.discord_rpc else {
            return;
        };
        if self.active_tab != self.rpc_last_mode {
            self.rpc_last_mode = self.active_tab;
            self.rpc_mode_start_unix = discord_rpc::current_unix_secs();
            force = true;
        }
        let interval = Duration::from_secs(u64::from(
            self.client_settings.discord_rpc.update_interval_secs.clamp(1, 15),
        ));
        if !force && !self.rpc_dirty && self.rpc_last_sync.elapsed() < interval {
            return;
        }

        let game_title = self
            .game
            .game_exe_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.game.get_window_title().into_owned());
        let project_title = if self.persist_record_project {
            self.project_path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| game_title.clone())
        } else {
            game_title.clone()
        };
        let room_name = savestate_window::SaveStateMetaStore::resolve_room_name(self.game, self.game.room.id);
        let fps = self.game.room.speed.max(1);

        let snap = match self.active_tab {
            WorkspaceTab::Record => {
                let slot_num = self.config.quicksave_slot + 1;
                let slot_title = self
                    .savestate_meta
                    .slot(self.config.quicksave_slot)
                    .map(|m| m.title.trim())
                    .unwrap_or("");
                let save_label = if !slot_title.is_empty() {
                    format!("Save #{} - {}", slot_num, slot_title)
                } else {
                    format!("Save #{}", slot_num)
                };
                let save_title = if !slot_title.is_empty() {
                    slot_title.to_owned()
                } else {
                    format!("#{}", slot_num)
                };
                let current_frame = self.config.current_frame;
                let total_frames = self.replay.frame_count().max(current_frame);
                let percent_text = if total_frames > 0 {
                    format!(
                        "{}%",
                        ((current_frame as f64 / total_frames as f64) * 100.0)
                            .round()
                            .clamp(0.0, 100.0) as u32
                    )
                } else {
                    "0%".to_owned()
                };
                ActivitySnapshot {
                    mode: ActivityMode::TasEditor,
                    project_title: project_title.clone(),
                    title: project_title,
                    game_title,
                    time_text: discord_rpc::format_frame_timecode(current_frame, fps),
                    save_label,
                    save_title,
                    current_frame,
                    total_frames,
                    room_name,
                    percent_text,
                    start_unix_secs: self.rpc_mode_start_unix,
                }
            },
            WorkspaceTab::Replay => {
                let current_frame = self.replay_player.current_frame;
                let total_frames = self.replay_player.active_replay.frame_count();
                let title = if !self.replay_player.source_name.trim().is_empty() {
                    self.replay_player.source_name.trim().to_owned()
                } else {
                    project_title.clone()
                };
                let time_text = if total_frames > 0 {
                    format!(
                        "{} / {}",
                        discord_rpc::format_frame_timecode(current_frame, fps),
                        discord_rpc::format_frame_timecode(total_frames, fps)
                    )
                } else {
                    discord_rpc::format_frame_timecode(current_frame, fps)
                };
                let percent_text = if total_frames > 0 {
                    format!(
                        "{}%",
                        ((current_frame as f64 / total_frames as f64) * 100.0)
                            .round()
                            .clamp(0.0, 100.0) as u32
                    )
                } else {
                    "0%".to_owned()
                };
                ActivitySnapshot {
                    mode: ActivityMode::WatchingReplay,
                    project_title,
                    title,
                    game_title,
                    time_text,
                    save_label: String::new(),
                    save_title: String::new(),
                    current_frame,
                    total_frames,
                    room_name,
                    percent_text,
                    start_unix_secs: self.rpc_mode_start_unix,
                }
            },
        };

        rpc.update(&self.client_settings.discord_rpc, &snap, force || self.rpc_dirty);
        self.rpc_dirty = false;
        self.rpc_last_sync = Instant::now();
    }

    fn run(mut self, context: &mut imgui::Context) -> SessionExit {
        self.sync_discord_rpc(true);
        let mut exit_save_error: Option<String> = None;
        'gui: loop {
            let time_start = Instant::now();
            self.stepped_this_frame = false;
            self.sync_discord_rpc(false);

            if self.theme_dirty {
                let palette = self.client_settings.active_palette();
                self.client_settings.apply_to_imgui(context.style_mut());
                let (g_good, c_good, g_bad, c_bad) = palette.studio_grid_colours();
                if self.clean_state {
                    self.grid_colour = g_good;
                    self.grid_colour_background = c_good;
                } else {
                    self.grid_colour = g_bad;
                    self.grid_colour_background = c_bad;
                }
                self.clean_state_instant = None;
                self.theme_dirty = false;
            }

            // refresh io state
            let io = context.io_mut();
            io.mouse_wheel = 0.0;
            self.clear_context_menu = false;

            // poll window events
            let os_close = !self.poll_window_events(io);
            if os_close && exit_save_error.is_none() {
                self.exit_action = Some(SessionExit::Quit);
            }

            let is_busy_now = |state: &Self| {
                (state.active_tab == WorkspaceTab::Replay
                    && (state.replay_player.playing
                        || (state.replay_settings.show_trajectory && state.replay_player.is_scanning())))
                    || (state.active_tab == WorkspaceTab::Record
                        && (state.stepped_this_frame
                            || state.run_until_frame.is_some()
                            || state.tas_assist.is_stepping_active()
                            || state.shortcut_finder.is_scanning()
                            || state.tas_assist.needs_preview_refresh(&state.record_settings, state.game_running)
                            || (state.record_settings.show_trajectory_in_record
                                && state.record_trajectory_scanner.is_some())
                            || state.windows.iter().any(|(w, _)| w.is_actively_animating())))
                    || state.clean_state_instant.is_some()
            };
            let busy = is_busy_now(&self);

            let replay_unlimited_active = self.active_tab == WorkspaceTab::Replay
                && self.replay_settings.unlimited_fps
                && self.replay_player.playing
                && self.replay_player.has_loaded_replay;
            let (pause_render, min_sleep) = if replay_unlimited_active {
                (false, Duration::ZERO)
            } else {
                self.client_settings.ui_frame_pacing(self.window_focused, self.window_minimized, busy, 66)
            };
            if pause_render && !os_close && exit_save_error.is_none() {
                crate::gml::datetime::sleep_relaxed(min_sleep);
                context.io_mut().delta_time = time_start.elapsed().as_secs_f32().clamp(1e-6, 0.1);
                continue 'gui;
            }

            // present imgui
            let fps_text = format!("FPS: {}", io.framerate.round());
            self.win_border_size = context.style().window_border_size;
            self.win_padding = context.style().window_padding.into();
            let mut frame = context.new_frame();
            self.win_frame_height = frame.frame_height();

            // Defer all exit paths until the replay has been saved or explicitly discarded.
            // Suspend normal editor updates while the user is deciding how to recover.
            let mut allow_exit = false;
            let lang = self.client_settings.language;
            let exit_popup = tr(lang, "Unable to save recording###exit_backup", "Не удалось сохранить запись###exit_backup");
            if exit_save_error.is_none() {
                let mut wants_exit = os_close || !self.update_windows(&mut frame, &fps_text);
                if !wants_exit && self.active_tab == WorkspaceTab::Record {
                    if let Some(err) = &self.err_string {
                        if !frame.popup_notification(err) {
                            if self.startup_successful {
                                self.err_string = None;
                            } else {
                                wants_exit = true;
                            }
                        }
                    }
                }
                if wants_exit {
                    if self.persist_record_project && self.record_initialized && self.startup_successful {
                        match save_exit_backup(&self.replay, &self.project_path.join("backup.gmtas")) {
                            Ok(()) => allow_exit = true,
                            Err(e) => {
                                exit_save_error = Some(e);
                                frame.open_popup(exit_popup);
                            },
                        }
                    } else {
                        allow_exit = true;
                    }
                }
            }
            if let Some(error) = exit_save_error.as_mut() {
                let mut keep_editing = false;
                frame.modal_popup_config(exit_popup).always_auto_resize(true).build(|| {
                    frame.text_wrapped(&*error);
                    let mut target = None;
                    if frame.button(tr(lang, "Retry", "Повторить")) {
                        target = Some(self.project_path.join("backup.gmtas"));
                    }
                    #[cfg(windows)]
                    {
                        frame.same_line();
                        if frame.button(tr(lang, "Save as...", "Сохранить как...")) {
                            target = win_dialogs::save_gmtas_file(Some(&self.project_path), "recovered.gmtas");
                        }
                    }
                    if let Some(path) = target {
                        match save_exit_backup(&self.replay, &path) {
                            Ok(()) => allow_exit = true,
                            Err(e) => *error = e,
                        }
                    }
                    frame.same_line();
                    if frame.button(tr(lang, "Keep editing", "Продолжить работу")) {
                        keep_editing = true;
                    }
                    frame.same_line();
                    if frame.button(tr(lang, "Exit without saving", "Выйти без сохранения")) {
                        allow_exit = true;
                    }
                    if keep_editing || allow_exit {
                        frame.close_current_popup();
                    }
                });
                if keep_editing {
                    exit_save_error = None;
                    self.exit_action = None;
                }
            }

            if allow_exit {
                context.render(); // Finish the ImGui frame without drawing a closing window.
                break 'gui;
            }
            self.update_grid_colour();
            self.render_ui_frame(context);

            let busy_after = is_busy_now(&self);
            let replay_unlimited_after = self.active_tab == WorkspaceTab::Replay
                && self.replay_settings.unlimited_fps
                && self.replay_player.playing
                && self.replay_player.has_loaded_replay;
            let (_, target_dur) = if replay_unlimited_after {
                (false, Duration::ZERO)
            } else {
                self.client_settings.ui_frame_pacing(self.window_focused, self.window_minimized, busy_after, 66)
            };
            let elapsed = time_start.elapsed();
            if elapsed < target_dur {
                crate::gml::datetime::sleep_relaxed(target_dur - elapsed);
            }

            context.io_mut().delta_time = time_start.elapsed().as_secs_f32().clamp(1e-6, 0.1);
        }

        if self.startup_successful { self.save_config(); }

        if let Some(e) = self.err_string {
            println!("Warning: recording.rs exited with an error present: {}", e);
        }
        self.exit_action.unwrap_or(SessionExit::Quit)
    }

    pub fn switch_tab(&mut self, target: WorkspaceTab) {
        if self.active_tab == target {
            return;
        }
        self.armed_special.fill(false);
        self.armed_mouse_special.fill(false);
        self.tas_assist.cancel_active_stepping();
        self.tas_assist.invalidate_preview();
        self.shortcut_finder.cancel_scan();
        self.frame_stepper_req = FrameStepperRequest::None;
        self.pending_seek = None;
        self.window_trick.hotkey_hold_start = None;
        self.window_trick.hold_start = None;
        match target {
            WorkspaceTab::Replay => {
                self.run_until_frame = None;
                let mut rec_replay = self.replay.clone();
                rec_replay.truncate_frames(self.config.current_frame);
                let snap = RecordSnapshot {
                    savestate: SaveState::from(
                        self.game,
                        rec_replay,
                        self.game_renderer_state.clone(),
                        self.clean_state,
                    ),
                    keyboard_state: self.keyboard_state,
                    mouse_state: self.mouse_state,
                    new_mouse_pos: self.new_mouse_pos,
                    new_rand: self.new_rand.clone(),
                    new_time_delta_ms: self.new_time_delta_ms,
                    current_frame: self.config.current_frame,
                    clean_state: self.clean_state,
                    game_running: self.game_running,
                    startup_successful: self.startup_successful,
                    err_string: self.err_string.clone(),
                };
                self.record_snapshot = Some(snap);
                self.game.render_filter = ScreenVisualFilter::default();
                self.game.virtual_fs = true;

                let needs_project_reload = !self.replay_player.has_loaded_replay
                    || (self.replay_player.is_project_tas && self.replay_player.active_replay != self.replay);
                if needs_project_reload && self.replay.frame_count() > 0 {
                    self.replay_resume_state = None;
                    self.replay_resume_vfs = None;
                    let name = format!("Project TAS ({} frames)", self.replay.frame_count());
                    let target_f = self.config.current_frame.min(self.replay.frame_count());
                    self.replay_player.load_replay_data(
                        self.game,
                        self.replay.clone(),
                        name,
                        None,
                        None,
                        &mut self.game_renderer_state,
                        &self.ui_renderer_state,
                        self.config.ui_width,
                        self.config.ui_height,
                        &mut self.object_classifier,
                        &self.replay_settings,
                        false,
                    );
                    self.replay_player.is_project_tas = true;
                    if target_f > 0 {
                        self.replay_player.seek_to_frame(
                            target_f,
                            self.game,
                            &mut self.game_renderer_state,
                            &self.ui_renderer_state,
                            self.config.ui_width,
                            self.config.ui_height,
                            &mut self.object_classifier,
                            &self.replay_settings,
                        );
                    }
                } else if let Some(resume_st) = self.replay_resume_state.take() {
                    let (_, ren) = resume_st.load_into(self.game);
                    if let Some(vfs) = self.replay_resume_vfs.take() {
                        self.game.vfs_files = vfs;
                    }
                    self.game_renderer_state = ren;
                    self.game.renderer.resize_framebuffer(
                        u32::from(self.config.ui_width.max(1)),
                        u32::from(self.config.ui_height.max(1)),
                        false,
                    );
                    self.game.renderer.set_state(&self.ui_renderer_state);
                    self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
                }
                self.game.render_filter = ScreenVisualFilter::default();
                self.active_tab = WorkspaceTab::Replay;
            },
            WorkspaceTab::Record => {
                self.replay_player.playing = false;
                self.game.audio.set_output_enabled(false);
                self.game.render_filter = self.record_settings.to_visual_filter();
                self.replay_resume_vfs = Some(self.game.vfs_files.clone());
                self.game.virtual_fs = true;
                if self.replay_player.has_loaded_replay {
                    let mut rep = self.replay_player.active_replay.clone();
                    rep.truncate_frames(self.replay_player.current_frame);
                    self.replay_resume_state = Some(SaveState::from(
                        self.game,
                        rep,
                        self.game_renderer_state.clone(),
                        true,
                    ));
                }

                if let Some(snap) = self.record_snapshot.take() {
                    let (_, ren) = snap.savestate.load_into(self.game);
                    self.game.render_filter = self.record_settings.to_visual_filter();
                    self.game_renderer_state = ren;
                    self.keyboard_state = snap.keyboard_state;
                    self.mouse_state = snap.mouse_state;
                    self.new_mouse_pos = snap.new_mouse_pos;
                    self.new_rand = snap.new_rand;
                    self.new_time_delta_ms = snap.new_time_delta_ms;
                    self.config.current_frame = snap.current_frame;
                    self.clean_state = snap.clean_state;
                    self.game_running = snap.game_running;
                    self.startup_successful = snap.startup_successful;
                    self.err_string = snap.err_string;
                    self.game.renderer.resize_framebuffer(
                        u32::from(self.config.ui_width.max(1)),
                        u32::from(self.config.ui_height.max(1)),
                        false,
                    );
                    self.game.renderer.set_state(&self.ui_renderer_state);
                    self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
                } else if !self.record_initialized && self.replay_player.has_loaded_replay {
                    if self.replay_player.current_frame < self.replay_player.active_replay.frame_count() {
                        self.confirm_continue_tas_open = true;
                    } else {
                        self.continue_tas_from_replay();
                    }
                    return;
                } else if !self.record_initialized {
                    let _ = self.pre_init_state.clone().load_into(self.game);
                    self.game.render_filter = self.record_settings.to_visual_filter();
                    self.game.rand.set_seed(self.replay.start_seed);
                    self.game.clock = GameClock::SpoofedNanos(self.replay.start_time);
                    self.game.stored_events.clear();
                    let init_res = match self.game.init() {
                        Ok(()) => match self.game.scene_change {
                            Some(SceneChange::Room(id)) => self.game.load_room(id),
                            Some(SceneChange::Restart) => self.game.restart(),
                            Some(SceneChange::End) => Ok(()),
                            Some(SceneChange::Load(ref mut path)) => {
                                let path = std::mem::take(path);
                                self.game.load_gm_save(path)
                            },
                            None => Ok(()),
                        },
                        Err(e) => Err(e),
                    };
                    self.replay.startup_events = self.game.stored_events.iter().cloned().collect();
                    self.game.stored_events.clear();
                    self.game.renderer.resize_framebuffer(
                        u32::from(self.config.ui_width.max(1)),
                        u32::from(self.config.ui_height.max(1)),
                        true,
                    );
                    self.game_renderer_state = self.game.renderer.state();
                    self.game.renderer.set_state(&self.ui_renderer_state);
                    self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
                    self.config.current_frame = 0;
                    self.clean_state = true;
                    let mut save_replay = self.replay.clone();
                    save_replay.truncate_frames(0);
                    self.cached_savestate = SaveState::from(
                        self.game,
                        save_replay,
                        self.game_renderer_state.clone(),
                        true,
                    );
                    self.record_history.clear();
                    let p_hash = self.replay.prefix_hash(0);
                    let sim_snap = Rc::new(SimSnapshot::capture(self.game, self.game_renderer_state.clone()));
                    self.record_history
                        .seed_full(0, p_hash, self.cached_savestate.clone(), sim_snap);
                    self.record_trajectory_scanner = None;
                    self.record_trajectory_scan_failed_hash = None;
                    if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                        self.game,
                        &mut self.object_classifier,
                        self.record_settings.player_object_override,
                        &self.record_settings.object_overrides,
                        self.record_settings.revision,
                        2,
                    ) {
                        if self.record_trajectory.is_empty() {
                            self.record_trajectory.resize(1, None);
                        }
                        self.record_trajectory[0] = Some(TrajectoryPoint {
                            room_id,
                            x,
                            y,
                            is_action_frame: false,
                        });
                        self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
                    }
                    self.startup_successful = init_res.is_ok();
                    self.game_running = init_res.is_ok();
                    if let Err(e) = init_res {
                        self.err_string = Some(format!("(Fatal) Game crashed during startup: {}", e));
                    }
                    self.record_initialized = true;
                }
                self.instance_reports = self
                    .config
                    .watched_ids
                    .iter()
                    .map(|id| (*id, InstanceReport::new(&*self.game, *id)))
                    .collect();
                self.active_tab = WorkspaceTab::Record;
            },
        }
    }

    pub fn continue_tas_from_replay(&mut self) {
        if !self.replay_player.has_loaded_replay {
            self.switch_tab(WorkspaceTab::Record);
            return;
        }
        self.replay_player.playing = false;
        self.replay_player.cancel_scan();
        self.game.audio.set_output_enabled(false);
        self.armed_special.fill(false);
        self.armed_mouse_special.fill(false);
        self.tas_assist.cancel_active_stepping();
        self.tas_assist.invalidate_preview();
        self.shortcut_finder.cancel_scan();
        self.frame_stepper_req = FrameStepperRequest::None;
        self.pending_seek = None;
        self.window_trick.hotkey_hold_start = None;
        self.window_trick.hold_start = None;
        self.game.render_filter = self.record_settings.to_visual_filter();

        self.game.virtual_fs = true;
        self.replay_resume_vfs = None;

        self.persist_record_project = true;
        let _ = std::fs::create_dir_all(&self.project_path);

        self.replay = self.replay_player.active_replay.clone();
        self.replay_player.is_project_tas = true;
        self.config.current_frame = self.replay_player.current_frame;
        self.replay.truncate_frames(self.config.current_frame);
        self.replay_player.seeds = Default::default();
        self.replay_player.active_replay = self.replay.clone();
        self.config.is_read_only = false;
        self.run_until_frame = None;

        for (i, state) in self.keyboard_state.iter_mut().enumerate() {
            *state = if self.game.input.keyboard_check_direct(i as u8) {
                KeyState::Held
            } else {
                KeyState::Neutral
            };
        }
        for (i, state) in self.mouse_state.iter_mut().enumerate() {
            *state = if self.game.input.mouse_check_button(i as i8 + 1) {
                KeyState::Held
            } else {
                KeyState::Neutral
            };
        }
        self.new_mouse_pos = None;
        self.new_rand = None;
        self.new_time_delta_ms = None;
        self.err_string = None;
        self.clean_state = true;
        self.game_running = true;
        self.startup_successful = true;
        self.record_initialized = true;
        self.record_snapshot = None;
        self.replay_resume_state = None;
        self.record_trajectory = self.replay_player.trajectory.clone();
        self.record_trajectory.truncate(self.config.current_frame + 1);
        self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
        self.record_trajectory_scanner = None;
        self.record_trajectory_scan_failed_hash = None;
        self.pending_seek = None;
        self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
        if let Err(e) = self.replay.to_file(&self.project_path.join("backup.gmtas")) {
            self.err_string = Some(format!("Failed to save backup.gmtas: {:?}", e));
        }

        self.game.renderer.resize_framebuffer(
            u32::from(self.config.ui_width.max(1)),
            u32::from(self.config.ui_height.max(1)),
            false,
        );
        self.game.renderer.set_state(&self.ui_renderer_state);

        let mut save_rep = self.replay.clone();
        save_rep.truncate_frames(self.config.current_frame);
        let st = SaveState::from(self.game, save_rep, self.game_renderer_state.clone(), true);
        if let Some(slot_path) = self.save_paths.get(self.config.quicksave_slot) {
            match st.save_to_file(slot_path, &mut self.lz4_buffer) {
                Ok(()) => {
                    self.savestate_meta
                        .record_saved_state(self.config.quicksave_slot, &st, self.game);
                },
                Err(e) => {
                    if self.err_string.is_none() {
                        self.err_string = Some(format!("Failed to save quicksave slot: {:?}", e));
                    }
                },
            }
        }
        self.record_history.clear();
        let p_hash = self.replay.prefix_hash(self.config.current_frame);
        let sim_snap = Rc::new(SimSnapshot::capture(self.game, self.game_renderer_state.clone()));
        self.record_history
            .seed_full(self.config.current_frame, p_hash, st.clone(), sim_snap);
        self.cached_savestate = st;

        self.instance_reports = self
            .config
            .watched_ids
            .iter()
            .map(|id| (*id, InstanceReport::new(&*self.game, *id)))
            .collect();
        if let Some(error) = self.config.save() {
            if self.err_string.is_none() {
                self.err_string = Some(error);
            }
        }
        self.active_tab = WorkspaceTab::Record;
    }

    pub fn open_replay_from_dialog(&mut self) {
        if self.active_tab != WorkspaceTab::Replay {
            self.switch_tab(WorkspaceTab::Replay);
        }
        self.replay_player.open_file_dialog(
            self.game,
            &mut self.game_renderer_state,
            &self.ui_renderer_state,
            self.config.ui_width,
            self.config.ui_height,
            &mut self.object_classifier,
            &self.replay_settings,
        );
    }

    pub fn load_project_tas_into_replay(&mut self) {
        if self.active_tab != WorkspaceTab::Replay {
            self.switch_tab(WorkspaceTab::Replay);
        }
        let name = format!("Project TAS ({} frames)", self.replay.frame_count());
        self.replay_player.load_replay_data(
            self.game,
            self.replay.clone(),
            name,
            None,
            None,
            &mut self.game_renderer_state,
            &self.ui_renderer_state,
            self.config.ui_width,
            self.config.ui_height,
            &mut self.object_classifier,
            &self.replay_settings,
            false,
        );
        self.replay_player.is_project_tas = true;
    }

    pub fn export_gmtas_dialog(&mut self) {
        let rep = if self.active_tab == WorkspaceTab::Replay && self.replay_player.has_loaded_replay {
            &self.replay_player.active_replay
        } else {
            &self.replay
        };
        let init_dir = self
            .persist_record_project
            .then(|| self.project_path.as_path())
            .or_else(|| self.replay_player.source_dir.as_deref());
        if let Some(path) = win_dialogs::save_gmtas_file(init_dir, "save.gmtas") {
            if let Err(err) = rep.to_file(&path) {
                let msg = format!("Failed to export .gmtas: {:?}", err);
                if self.active_tab == WorkspaceTab::Replay {
                    self.replay_player.err_string = Some(msg);
                } else {
                    self.err_string = Some(msg);
                }
            }
        }
    }

    pub fn launch_replay_file_in_game(&mut self, replay_path: &Path) {
        self.replay_player.playing = false;
        self.game.audio.set_output_enabled(false);

        let set_err = |this: &mut Self, msg: String| {
            if this.active_tab == WorkspaceTab::Replay {
                this.replay_player.err_string = Some(msg);
            } else {
                this.err_string = Some(msg);
            }
        };

        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                set_err(self, format!("Failed to resolve emulator executable: {}", e));
                return;
            },
        };

        let resolved_replay = std::fs::canonicalize(replay_path).unwrap_or_else(|_| replay_path.to_path_buf());
        #[cfg(target_os = "windows")]
        let replay_arg = PathBuf::from(resolved_replay.to_string_lossy().trim_start_matches("\\\\?\\"));
        #[cfg(not(target_os = "windows"))]
        let replay_arg = resolved_replay;

        let mut cmd = std::process::Command::new(cur_exe);
        cmd.arg(&self.game.game_exe_path)
            .arg("-f")
            .arg(&replay_arg)
            .arg("--ingame-replay");
        if self.replay_settings.unlimited_fps {
            cmd.arg("-l");
        }
        if let Err(e) = cmd.spawn() {
            set_err(self, format!("Failed to launch in-game replay window: {}", e));
        }
    }

    pub fn launch_active_replay_in_game(&mut self) {
        let use_player = self.active_tab == WorkspaceTab::Replay && self.replay_player.has_loaded_replay;
        let rep_len = if use_player {
            self.replay_player.active_replay.frame_count()
        } else {
            self.replay.frame_count()
        };
        if rep_len == 0 {
            let msg = tr(
                self.client_settings.language,
                "No recorded TAS frames to play in game.",
                "Нет записанных кадров TAS для проигрывания в игре.",
            )
            .to_owned();
            if self.active_tab == WorkspaceTab::Replay {
                self.replay_player.err_string = Some(msg);
            } else {
                self.err_string = Some(msg);
            }
            return;
        }

        let preview_path = if self.persist_record_project {
            let _ = std::fs::create_dir_all(&self.project_path);
            self.project_path.join("ingame_preview.gmtas")
        } else {
            std::env::temp_dir().join("opengmk_ingame_preview.gmtas")
        };

        let write_res = if use_player {
            self.replay_player.active_replay.to_file(&preview_path)
        } else {
            self.replay.to_file(&preview_path)
        };
        if let Err(e) = write_res {
            let msg = format!("Failed to write temporary replay file: {:?}", e);
            if self.active_tab == WorkspaceTab::Replay {
                self.replay_player.err_string = Some(msg);
            } else {
                self.err_string = Some(msg);
            }
            return;
        }
        self.launch_replay_file_in_game(&preview_path);
    }

    pub fn open_replay_in_game_from_dialog(&mut self) {
        let init_dir = self
            .persist_record_project
            .then(|| self.project_path.as_path())
            .or_else(|| self.replay_player.source_dir.as_deref());
        if let Some(picked) = win_dialogs::pick_replay_file(init_dir) {
            self.launch_replay_file_in_game(&picked);
        }
    }

    pub fn export_tas_video_dialog(&mut self, default_mp4: bool) {
        self.replay_player.playing = false;
        self.game.audio.set_output_enabled(false);
        let lang = self.client_settings.language;

        let use_player = self.active_tab == WorkspaceTab::Replay && self.replay_player.has_loaded_replay;
        let rep_len = if use_player {
            self.replay_player.active_replay.frame_count()
        } else {
            self.replay.frame_count()
        };
        if rep_len == 0 {
            let msg = tr(
                lang,
                "No recorded TAS frames to export to video.",
                "Нет записанных кадров TAS для записи в видео.",
            )
            .to_owned();
            if self.active_tab == WorkspaceTab::Replay {
                self.replay_player.err_string = Some(msg);
            } else {
                self.err_string = Some(msg);
            }
            return;
        }

        let cur_exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("Failed to resolve emulator executable: {}", e);
                if self.active_tab == WorkspaceTab::Replay {
                    self.replay_player.err_string = Some(msg);
                } else {
                    self.err_string = Some(msg);
                }
                return;
            },
        };
        let exe_dir = cur_exe.parent().unwrap_or_else(|| Path::new("."));
        if let Err(err) = crate::game::resolve_ffmpeg_bin(exe_dir) {
            if self.active_tab == WorkspaceTab::Replay {
                self.replay_player.err_string = Some(err);
            } else {
                self.err_string = Some(err);
            }
            return;
        }

        let init_dir = if self.persist_record_project {
            let _ = std::fs::create_dir_all(&self.project_path);
            Some(self.project_path.as_path())
        } else {
            self.replay_player.source_dir.as_deref()
        };
        let default_name = if default_mp4 { "tas_recording.mp4" } else { "tas_recording.mkv" };
        let Some(chosen_video) = win_dialogs::save_video_file(init_dir, default_name, default_mp4) else {
            return;
        };

        let preview_path = if self.persist_record_project {
            let _ = std::fs::create_dir_all(&self.project_path);
            self.project_path.join("ingame_preview.gmtas")
        } else {
            std::env::temp_dir().join("opengmk_ingame_preview.gmtas")
        };

        let write_res = if use_player {
            self.replay_player.active_replay.to_file(&preview_path)
        } else {
            self.replay.to_file(&preview_path)
        };
        if let Err(e) = write_res {
            let msg = format!("Failed to write replay for video capture: {:?}", e);
            if self.active_tab == WorkspaceTab::Replay {
                self.replay_player.err_string = Some(msg);
            } else {
                self.err_string = Some(msg);
            }
            return;
        }

        let resolved_replay = std::fs::canonicalize(&preview_path).unwrap_or(preview_path);
        #[cfg(target_os = "windows")]
        let replay_arg = PathBuf::from(resolved_replay.to_string_lossy().trim_start_matches("\\\\?\\"));
        #[cfg(not(target_os = "windows"))]
        let replay_arg = resolved_replay;

        let mut cmd = std::process::Command::new(&cur_exe);
        cmd.arg(&self.game.game_exe_path)
            .arg("-f")
            .arg(&replay_arg)
            .arg("-V")
            .arg(&chosen_video);
        if self.replay_settings.unlimited_fps {
            cmd.arg("-l");
        }
        match cmd.spawn() {
            Ok(_) => {
                self.replay_player.last_backup_notice = Some(format!(
                    "{}: {}",
                    tr(lang, "Recording video to", "Идёт запись видео в"),
                    chosen_video.display()
                ));
                self.replay_player.last_notice_dir = chosen_video.parent().map(Path::to_path_buf);
            },
            Err(e) => {
                let msg = format!("Failed to start video recorder process: {}", e);
                if self.active_tab == WorkspaceTab::Replay {
                    self.replay_player.err_string = Some(msg);
                } else {
                    self.err_string = Some(msg);
                }
            },
        }
    }

    fn sync_ui_vsync(&mut self, force: bool) {
        let desired_ui_vsync = if self.active_tab == WorkspaceTab::Replay && self.replay_settings.unlimited_fps {
            false
        } else {
            self.client_settings.effective_vsync()
        };
        if force || self.ui_renderer_state.vsync != desired_ui_vsync {
            self.ui_renderer_state.vsync = desired_ui_vsync;
            self.game.renderer.set_vsync(desired_ui_vsync);
        }
    }

    fn update_grid_colour(&mut self) {
        if self.clean_state != self.clean_state_previous {
            self.clean_state_previous = self.clean_state;
            self.clean_state_instant = Some(Instant::now());
        }

        if self.clean_state_instant.is_some() {
            let (g_good, c_good, g_bad, c_bad) = self.client_settings.active_palette().studio_grid_colours();
            let target_grid_colour = if self.clean_state { g_good } else { g_bad };
            let target_grid_background = if self.clean_state { c_good } else { c_bad };

            let time = self.clean_state_instant.unwrap().elapsed().as_millis();
            if time < GRID_CHANGE_TIME as _ {
                self.grid_colour = self.grid_colour.lerp(target_grid_colour, time as f64 / GRID_CHANGE_TIME as f64);
                self.grid_colour_background = self.grid_colour_background.lerp(target_grid_background, time as f64 / GRID_CHANGE_TIME as f64);
            } else {
                self.clean_state_instant = None;
                self.grid_colour = target_grid_colour;
                self.grid_colour_background = target_grid_background;
            }
        }
    }

    fn render_ui_frame(&mut self, context: &mut imgui::Context) {
        let ui_w = u32::from(self.config.ui_width.max(1));
        let ui_h = u32::from(self.config.ui_height.max(1));
        self.game.renderer.set_suppress_draws(false);
        self.game.renderer.reset_target();
        self.game.renderer.resize_framebuffer(ui_w, ui_h, false);
        self.game.renderer.set_state(&self.ui_renderer_state);
        self.game.renderer.set_view(0, 0, ui_w as i32, ui_h as i32, 0.0, 0, 0, ui_w as i32, ui_h as i32);
        self.game.renderer.clear_view(self.grid_colour_background, 1.0);

        if !self.client_settings.low_end_mode {
            let grid_ms = if self.client_settings.power_saving_idle && (!self.window_focused || self.window_minimized) {
                0i16
            } else {
                self.grid_start.elapsed().as_millis().rem_euclid(2048) as i16
            };
            let start_xy = f64::from(grid_ms) / -32.0;
            self.game.renderer.draw_sprite_tiled(
                self.grid_ref,
                start_xy,
                start_xy,
                1.0,
                1.0,
                self.grid_colour.as_decimal() as _,
                0.5,
                Some(self.config.ui_width.into()),
                Some(self.config.ui_height.into()),
            );
        }

        let draw_data = context.render();
        let fb_w = i32::from(self.config.ui_width.max(1));
        let fb_h = i32::from(self.config.ui_height.max(1));
        // A newly opened, still-measuring modal can be the only visible window.
        // imgui 0.12's draw_lists() expects a non-null command-list pointer.
        let lists = (draw_data.draw_lists_count() != 0).then(|| draw_data.draw_lists());
        for draw_list in lists.into_iter().flatten() {
            let vertex_buffer = draw_list.vtx_buffer();
            let index_buffer = draw_list.idx_buffer();
            for cmd in draw_list.commands() {
                match cmd {
                    DrawCmd::Elements { count, cmd_params } => {
                        let clip_x0 = (cmd_params.clip_rect[0].floor() as i32).clamp(0, fb_w);
                        let clip_y0 = (cmd_params.clip_rect[1].floor() as i32).clamp(0, fb_h);
                        let clip_x1 = (cmd_params.clip_rect[2].ceil() as i32).clamp(0, fb_w);
                        let clip_y1 = (cmd_params.clip_rect[3].ceil() as i32).clamp(0, fb_h);
                        let clip_w = clip_x1 - clip_x0;
                        let clip_h = clip_y1 - clip_y0;
                        if clip_w <= 0 || clip_h <= 0 {
                            continue;
                        }
                        let tex = if cmd_params.texture_id.id() == 0 {
                            None
                        } else {
                            Some(AtlasRef(cmd_params.texture_id.id() as i32))
                        };
                        let vtx_slice = vertex_buffer.get(cmd_params.vtx_offset..).unwrap_or(&[]);
                        let idx_slice = index_buffer
                            .get(cmd_params.idx_offset..cmd_params.idx_offset.saturating_add(count))
                            .unwrap_or(&[]);
                        self.game
                            .renderer
                            .set_view(clip_x0, clip_y0, clip_w, clip_h, 0.0, clip_x0, clip_y0, clip_w, clip_h);
                        self.game.renderer.draw_imgui_triangles(tex, vtx_slice, idx_slice);
                    },
                    DrawCmd::RawCallback { callback, raw_cmd } => {
                        unsafe { callback(draw_list.raw(), raw_cmd) };
                    },
                    DrawCmd::ResetRenderState => {},
                }
            }
        }

        self.game.renderer.finish(
            self.config.ui_width.into(),
            self.config.ui_height.into(),
            self.grid_colour_background,
        );
    }

    /// Polls new window events from operating system and updates config, imgui and renderer accordingly.
    /// Returns false if the program should exit (eg. the 'X' button was pressed), otherwise true.
    fn poll_window_events(&mut self, io: &mut imgui::Io) -> bool {
        self.game.window.poll_events();
        for event in self.game.window.events().into_iter().copied() {
            match event {
                ev @ Event::KeyboardDown(key) | ev @ Event::KeyboardUp(key) => {
                    let state = matches!(ev, Event::KeyboardDown(_));
                    if state {
                        self.window_minimized = false;
                        self.window_focused = true;
                        if !matches!(
                            key,
                            Key::LeftShift
                                | Key::RightShift
                                | Key::LeftControl
                                | Key::RightControl
                                | Key::LeftAlt
                                | Key::RightAlt
                                | Key::LeftSuper
                                | Key::RightSuper
                        ) {
                            io.sync_platform_inputs(false);
                        }
                        // Only cancel mouse selection when pressing down a key
                        if key == Key::Escape {
                            if self.setting_mouse_pos {
                                // Unset new mouse position if we pressed escape
                                self.new_mouse_pos = None;
                            }
                            // Cancel running until a frame when Escape was pressed
                            self.run_until_frame = None;
                            self.tas_assist.cancel_active_stepping();
                            self.shortcut_finder.cancel_scan();
                        }

                        if !self.config.set_mouse_using_textbox {
                            // If we are not setting the mouse using a textbox, let any keypress cancel out of it
                            self.setting_mouse_pos = false;
                        }
                    }

                    if let Some(key) = input::ramen2imgui(key) {
                        io.add_key_event(key, state);
                    }
                    match key {
                        Key::LeftShift | Key::RightShift => io.add_key_event(imgui::Key::ModShift, state),
                        Key::LeftControl | Key::RightControl => io.add_key_event(imgui::Key::ModCtrl, state),
                        Key::LeftAlt | Key::RightAlt => io.add_key_event(imgui::Key::ModAlt, state),
                        Key::LeftSuper | Key::RightSuper => io.add_key_event(imgui::Key::ModSuper, state),
                        _ => (),
                    }
                },
                Event::Input(chr) => {
                    io.add_input_character(chr);
                },
                Event::MouseMove((x, y)) => {
                    let pos = [x as f32, y as f32];
                    self.last_mouse_pos = Some(pos);
                    io.add_mouse_pos_event(pos);
                },
                Event::MouseEnter => {
                    io.sync_platform_inputs(true);
                    io.sync_window_cursor_pos(&self.game.window, self.last_mouse_pos);
                },
                ev @ Event::MouseDown(btn) | ev @ Event::MouseUp(btn) => {
                    let down = matches!(ev, Event::MouseDown(_));
                    if down {
                        self.window_minimized = false;
                        io.sync_platform_inputs(false);
                        if !io.mouse_pos[0].is_finite() || io.mouse_pos[0] < -1.0e30 {
                            io.sync_window_cursor_pos(&self.game.window, self.last_mouse_pos);
                        }
                    }
                    io.add_mouse_button_event(ramen_mb_to_imgui(btn), down);
                },
                Event::ScrollUp => {
                    io.add_mouse_wheel_event([0.0, 1.0]);
                },
                Event::ScrollDown => {
                    io.add_mouse_wheel_event([0.0, -1.0]);
                },
                Event::Resize((width, height)) => {
                    if width > 0 && height > 0 {
                        self.window_minimized = false;
                        self.config.ui_width = u16::try_from(width).unwrap_or(u16::MAX);
                        self.config.ui_height = u16::try_from(height).unwrap_or(u16::MAX);
                        io.display_size = [f32::from(width), f32::from(height)];
                        self.game.renderer.resize_framebuffer(width as _, height as _, false);
                    }
                    self.clear_context_menu = true;
                },
                Event::Minimise(minimized) => {
                    self.window_minimized = minimized;
                    if minimized {
                        self.window_focused = false;
                        io.set_focus(false);
                        self.record_settings_window.cancel_capture();
                        for (win, _) in &mut self.windows {
                            win.on_focus_lost();
                        }
                        self.clear_context_menu = true;
                    }
                },
                Event::Focus(focused) => {
                    self.window_focused = focused;
                    io.set_focus(focused);
                    if focused {
                        self.window_minimized = false;
                        io.sync_platform_inputs(true);
                        io.sync_window_cursor_pos(&self.game.window, self.last_mouse_pos);
                    } else {
                        self.clear_context_menu = true;
                        self.record_settings_window.cancel_capture();
                        for (win, _) in &mut self.windows {
                            win.on_focus_lost();
                        }
                        if !self.config.set_mouse_using_textbox {
                            self.setting_mouse_pos = false;
                        }
                    }
                },
                Event::Maximise(b) => {
                    self.window_minimized = false;
                    self.config.ui_maximised = b;
                    self.clear_context_menu = true;
                },
                Event::CloseRequest => return false,
                _ => (),
            }
        }
        true
    }

    /// Updates all imgui windows (including the context menus and menu bar)
    /// Returns false if the application should exit
    fn update_windows(&mut self, frame: &mut imgui::Ui, fps_text: &String) -> bool {
        // Update menu bar
        match self.show_menu_bar(frame) {
            MenuBarAction::Continue => (),
            MenuBarAction::Close => {
                self.exit_action = Some(SessionExit::Quit);
                return false;
            },
            MenuBarAction::ReturnToLauncher => {
                self.exit_action = Some(SessionExit::ReturnToLauncher);
                return false;
            },
        }

        let cs_events = self.client_settings_ui.draw_studio_window(
            frame,
            &mut self.client_settings,
            self.discord_rpc.map(|r| r.status()),
        );
        if cs_events.theme_changed {
            self.theme_dirty = true;
        }
        if cs_events.discord_changed {
            self.rpc_dirty = true;
        }
        self.sync_ui_vsync(cs_events.fps_changed);

        if self.active_tab == WorkspaceTab::Replay {
            let proj_rep = if self.replay.frame_count() > 0 { Some(&self.replay) } else { None };
            let action = self.replay_player.tick_and_show(
                frame,
                self.game,
                &mut self.game_renderer_state,
                &self.ui_renderer_state,
                self.config.ui_width,
                self.config.ui_height,
                self.win_border_size,
                self.win_frame_height,
                proj_rep,
                &mut self.replay_settings,
                &mut self.replay_settings_window,
                &mut self.object_classifier,
                &mut self.mesh_cache,
                &mut self.client_settings,
            );
            self.sync_ui_vsync(false);
            match action {
                ReplayUiAction::RequestContinueTas => {
                    self.confirm_continue_tas_open = true;
                },
                ReplayUiAction::LaunchInGame => {
                    self.launch_active_replay_in_game();
                },
                ReplayUiAction::RecordVideo => {
                    self.export_tas_video_dialog(true);
                },
                ReplayUiAction::None => {},
            }
        } else {
            self.keybindings.update_disable_bindings();

            let was_capturing = self.record_settings_window.is_capturing() || self.window_trick.is_capturing();
            let visual_filter_changed = self.record_settings_window.draw(
                frame,
                self.game,
                &mut self.record_settings,
                &mut self.keybindings,
                &self.keybind_path,
                &mut self.object_classifier,
                &mut self.client_settings,
            );
            if was_capturing
                || self.record_settings_window.is_capturing()
                || self.window_trick.is_capturing()
                || frame.io().want_text_input
            {
                self.keybindings.disable_bindings();
                self.window_trick.hotkey_hold_start = None;
            } else {
                self.apply_simultaneous_special_functions(frame);
                if self.keybindings.keybind_pressed(Binding::ToggleTasAssist, frame) {
                    self.record_settings.tas_assist_open = !self.record_settings.tas_assist_open;
                    self.record_settings.save();
                }
                self.window_trick.process_hotkeys(
                    frame,
                    &self.keybindings,
                    &mut self.record_settings,
                    &mut self.new_time_delta_ms,
                    &mut self.window_trick_advance_req,
                    &mut self.keyboard_state,
                    &mut self.armed_special,
                    self.game_running && self.err_string.is_none(),
                );
                if self.keybindings.keybind_pressed(Binding::ToggleFuturePreview, frame) {
                    self.record_settings.show_future_preview = !self.record_settings.show_future_preview;
                    self.record_settings.save();
                }
                if self.keybindings.keybind_pressed(Binding::ToggleBulletPrediction, frame) {
                    self.record_settings.show_bullet_prediction = !self.record_settings.show_bullet_prediction;
                    self.record_settings.save();
                }
                if self.keybindings.keybind_pressed(Binding::ToggleMagnifier, frame) {
                    self.record_settings.magnifier_enabled = !self.record_settings.magnifier_enabled;
                    self.record_settings.save();
                }
            }
            if visual_filter_changed {
                self.game.render_filter = self.record_settings.to_visual_filter();
                self.refresh_record_frame_visuals();
            }

            macro_rules! make_context {
                () => {
                    EmulatorContext {
                        game: self.game,
                        frame,
                        game_running: &mut self.game_running,
                        setting_mouse_pos: &mut self.setting_mouse_pos,
                        new_mouse_pos: &mut self.new_mouse_pos,
                        new_rand: &mut self.new_rand,
                        new_time_delta_ms: &mut self.new_time_delta_ms,
                        window_trick_advance_req: &mut self.window_trick_advance_req,
                        window_trick_holding_ms: self.window_trick.active_hold_ms(),
                        err_string: &mut self.err_string,
                        replay: &mut self.replay,
                        config: &mut self.config,

                        keyboard_state: &mut self.keyboard_state,
                        mouse_state: &mut self.mouse_state,
                        armed_special: &mut self.armed_special,
                        armed_mouse_special: &mut self.armed_mouse_special,
                        savestate: &mut self.cached_savestate,
                        renderer_state: &mut self.game_renderer_state,
                        save_buffer: &mut self.lz4_buffer,
                        instance_reports: &mut self.instance_reports,

                        clean_state: &mut self.clean_state,
                        run_until_frame: &mut self.run_until_frame,

                        startup_successful: &self.startup_successful,
                        ui_renderer_state: &self.ui_renderer_state,
                        fps_text: &fps_text,
                        save_paths: &self.save_paths,
                        project_path: &self.project_path,
                        keybind_path: &self.keybind_path,

                        win_frame_height: self.win_frame_height,
                        win_border_size: self.win_border_size,
                        win_padding: self.win_padding,

                        keybindings: &mut self.keybindings,
                        replay_settings: &mut self.replay_settings,
                        record_settings: &mut self.record_settings,
                        client_settings: &mut self.client_settings,
                        record_history: &mut self.record_history,
                        object_classifier: &mut self.object_classifier,
                        mesh_cache: &mut self.mesh_cache,
                        record_trajectory: &mut self.record_trajectory,
                        record_trajectory_version: &mut self.record_trajectory_version,
                        tas_assist: &mut self.tas_assist,
                        shortcut_finder: &mut self.shortcut_finder,
                        savestate_meta: &mut self.savestate_meta,
                        watch_store: &mut self.watch_store,
                        frame_stepper_req: &mut self.frame_stepper_req,
                        stepped_this_frame: &mut self.stepped_this_frame,
                        replay_edit_rev: &mut self.replay_edit_rev,
                        pending_seek_progress: self.pending_seek.as_ref().map(|s| (s.next_frame, s.target_frame)),

                        _clear_context_menu: self.clear_context_menu,
                        _request_context_menu: false,
                        _context_menu_requested: false,
                        _modal_dialog: None,
                    }
                };
            }

            let mut new_context_menu_window: Option<usize> = self.context_menu_window;
            let mut new_modal_window: Option<(usize, &'static str)> = None;

            {
                let mut context = make_context!();
                self.window_trick.draw_window(&mut context);
                for (index, (win, focus)) in self.windows.iter_mut().enumerate().skip(1) {
                    if *focus {
                        context.frame.set_next_window_focus();
                        *focus = false;
                    }
                    win.show_window(&mut context);

                    if !self.clear_context_menu {
                        if context.context_menu_clear_requested() {
                            self.clear_context_menu = true;
                        } else if context.context_menu_requested() {
                            new_context_menu_window = Some(index);
                            self.context_menu_pos = context.frame.mouse_pos();
                        }
                    }
                    context.reset_context_menu_state(self.clear_context_menu);

                    if let Some(modal) = context._modal_dialog {
                        new_modal_window = Some((index, modal));
                    }
                    context._modal_dialog = None;
                }
            }

            {
                let mut assist_ctx = tas_assist::TasAssistUiCtx {
                    frame,
                    game: self.game,
                    game_running: &mut self.game_running,
                    err_string: &mut self.err_string,
                    replay: &self.replay,
                    config: &self.config,
                    keyboard_state: &mut self.keyboard_state,
                    mouse_state: &self.mouse_state,
                    armed_special: &mut self.armed_special,
                    new_mouse_pos: &self.new_mouse_pos,
                    new_rand: &mut self.new_rand,
                    renderer_state: &self.game_renderer_state,
                    ui_renderer_state: &self.ui_renderer_state,
                    run_until_frame: &mut self.run_until_frame,
                    record_settings: &mut self.record_settings,
                    client_settings: &self.client_settings,
                    object_classifier: &mut self.object_classifier,
                };
                self.tas_assist.draw_window(&mut assist_ctx);
            }

            {
                let sc_action = self.shortcut_finder.draw_window(
                    frame,
                    self.game,
                    self.game_running,
                    self.err_string.as_ref(),
                    &self.config,
                    &self.game_renderer_state,
                    &self.ui_renderer_state,
                    &mut self.object_classifier,
                    &mut self.record_settings,
                    &self.client_settings,
                    self.tas_assist.shortcut_playback_progress(),
                    self.replay_edit_rev,
                );
                if let shortcut_finder::ShortcutUiAction::UsePath { steps, start_room, scan_revision } = sc_action {
                    self.run_until_frame = None;
                    self.pending_seek = None;
                    if scan_revision != self.replay_edit_rev {
                        self.shortcut_finder.discard_stale_scan(self.replay_edit_rev);
                        self.err_string = Some(
                            tr(self.client_settings.language, "TAS changed. Re-scan the path.", "TAS изменился. Повторите поиск.").into(),
                        );
                    } else if self.config.current_frame < self.replay.frame_count() {
                        self.tas_assist.cancel_active_stepping();
                        self.pending_shortcut = Some(PendingShortcut {
                            steps,
                            room: start_room,
                            frame: self.config.current_frame,
                            edit_rev: scan_revision,
                        });
                        self.confirm_continue_tas_open = true;
                    } else {
                        // Normal frame advance leaves read-only mode at the end of the TAS.
                        self.tas_assist.start_play_shortcut(steps, start_room);
                    }
                }
            }

            if self.stepped_this_frame {
                self.pending_seek = None;
            }
            match std::mem::replace(&mut self.frame_stepper_req, FrameStepperRequest::None) {
                FrameStepperRequest::Backward => self.step_record_backward(),
                FrameStepperRequest::Forward => self.step_record_forward(),
                FrameStepperRequest::SeekTo(target) => {
                    if self.startup_successful {
                        self.err_string = None;
                        self.game_running = true;
                        self.seek_record_frame(target);
                    }
                },
                FrameStepperRequest::None => {},
            }
            if !self.stepped_this_frame && self.pending_seek.is_some() {
                let esc = frame.is_key_pressed(imgui::Key::Escape);
                self.tick_pending_record_seek(esc);
            }

            if !self.stepped_this_frame {
                self.shortcut_finder.discard_stale_scan(self.replay_edit_rev);
                if self.shortcut_finder.is_scanning() && self.game_running && self.err_string.is_none() {
                    let scan_budget_us = self.shortcut_finder.scan_budget_us(self.client_settings.low_end_mode);
                    self.shortcut_finder.tick_search(
                        self.game,
                        &self.game_renderer_state,
                        &self.ui_renderer_state,
                        &mut self.object_classifier,
                        &self.record_settings,
                        scan_budget_us,
                        self.client_settings.language,
                    );
                } else {
                    if self.record_settings.show_trajectory_in_record && self.game_running && self.err_string.is_none() {
                        self.tick_record_trajectory_scan();
                    }

                    let preview_budget_us = if self.client_settings.low_end_mode { 1500 } else { 3500 };
                    let next_frame_new_time = self.new_time_delta_ms.and_then(|d| {
                        window_trick::compute_window_trick_target_time(self.game.clock.as_nanos(), d)
                    });
                    self.tas_assist.refresh_preview(
                        self.game,
                        &self.game_renderer_state,
                        &self.ui_renderer_state,
                        &self.config,
                        &self.replay,
                        &self.keyboard_state,
                        &self.mouse_state,
                        self.new_mouse_pos,
                        self.new_rand.as_ref(),
                        next_frame_new_time,
                        &self.record_settings,
                        &mut self.object_classifier,
                        self.client_settings.low_end_mode,
                        self.game_running,
                        preview_budget_us,
                    );
                }
            }

            let mut context = make_context!();
            if let Some((win, focus)) = self.windows.first_mut() {
                if *focus {
                    context.frame.set_next_window_focus();
                    *focus = false;
                }
                win.show_window(&mut context);

                if !self.clear_context_menu {
                    if context.context_menu_clear_requested() {
                        self.clear_context_menu = true;
                    } else if context.context_menu_requested() {
                        new_context_menu_window = Some(0);
                        self.context_menu_pos = context.frame.mouse_pos();
                    }
                }
                context.reset_context_menu_state(self.clear_context_menu);

                if let Some(modal) = context._modal_dialog {
                    new_modal_window = Some((0, modal));
                }
                context._modal_dialog = None;
            }

            if self.clear_context_menu {
                new_context_menu_window = None;
            }

            if self.context_menu_window != new_context_menu_window {
                if self.context_menu_window.is_some() {
                    // Close old context menu
                    match self.windows.get_mut(self.context_menu_window.unwrap()) {
                        Some((win, _)) => win.context_menu_close(),
                        None => {},
                    }
                }

                self.context_menu_window = new_context_menu_window;
            }

            if self.context_menu_window.is_some() {
                let index = self.context_menu_window.unwrap();
                match self.windows.get_mut(index) {
                    Some((win, _)) => {
                        let context_menu = context.frame.begin_context_menu(self.context_menu_pos);
                        if !context.frame.is_window_focused() || !win.show_context_menu(&mut context) {
                            win.context_menu_close();
                            self.context_menu_window = None;
                        }
                        context_menu.end();

                        if let Some(modal) = context._modal_dialog {
                            new_modal_window = Some((index, modal));
                        }
                    },
                    None => self.context_menu_window = None,
                }
            }

            if let Some((modal_index, name)) = new_modal_window {
                // If we have requested a new modal window, set handling window index and open it
                self.modal_window_handler = Some(modal_index);
                context.frame.open_popup(name);
            }

            if let Some(index) = self.modal_window_handler {
                match self.windows.get_mut(index) {
                    Some((win, _)) => {
                        if !win.handle_modal(&mut context) {
                            self.modal_window_handler = None;
                        }
                    },
                    None => self.modal_window_handler = None,
                }
            }

            self.windows.retain(|(win, _)| win.is_open());
            drop(context);
        }

        self.draw_confirm_continue_modal(frame);
        true
    }

    fn create_continue_tas_backups(&mut self, reason_tag: &str) -> Result<(), String> {
        let lang = self.client_settings.language;
        let backup_root = if self.persist_record_project {
            self.project_path.clone()
        } else {
            self.replay_player.source_dir.clone().unwrap_or_else(|| self.project_path.clone())
        };
        let mut notes = Vec::new();
        let mut backup = |root: &Path, replay: &Replay, cut: usize, tag: &str| -> Result<(), String> {
            let path = create_tas_safety_backup(root, replay, cut, tag)?;
            if let Some(name) = path.file_name() {
                notes.push(format!("backups/{}", name.to_string_lossy()));
            }
            Ok(())
        };
        if self.replay_player.has_loaded_replay {
            backup(&backup_root, &self.replay_player.active_replay, self.replay_player.current_frame, reason_tag)?;
        }
        if self.record_initialized
            && self.replay.frame_count() > 0
            && (!self.replay_player.has_loaded_replay || self.replay != self.replay_player.active_replay)
        {
            backup(&self.project_path, &self.replay, self.config.current_frame, &format!("{}_project", reason_tag))?;
        }
        if !notes.is_empty() {
            self.replay_player.last_backup_notice = Some(format!(
                "{}: {}",
                tr(lang, "Backup saved", "Бэкап сохранён"),
                notes.join(", ")
            ));
        }
        Ok(())
    }

    fn draw_confirm_continue_modal(&mut self, frame: &imgui::Ui) {
        let lang = self.client_settings.language;
        let shortcut = self.pending_shortcut.is_some();
        let popup_title = format!(
            "{}###confirm_continue_tas_modal",
            if shortcut {
                tr(lang, "Apply shortcut?", "Применить маршрут?")
            } else {
                tr(lang, "Continue TAS from this frame?", "Продолжить TAS с этого кадра?")
            }
        );
        if self.confirm_continue_tas_open {
            frame.open_popup(&popup_title);
            self.confirm_continue_tas_open = false;
        }
        frame
            .modal_popup_config(&popup_title)
            .resizable(false)
            .always_auto_resize(true)
            .build(|| {
                let _ = frame.invisible_button("##cont_tas_width_spacer", [500.0, 1.0]);
                let (cur_f, tot_f) = if let Some(p) = &self.pending_shortcut {
                    frame.text_wrapped(tr(lang,
                        "Applying this path will replace all remaining frames and enable recording. A full backup will be saved first.",
                        "Применение маршрута заменит все последующие кадры и включит запись. Сначала будет создана полная резервная копия."));
                    (p.frame, self.replay.frame_count())
                } else {
                    frame.text_wrapped(tr(lang,
                        "Continuing will remove all remaining frames. A backup will be saved even if you cancel.",
                        "Продолжение удалит все последующие кадры. Резервная копия будет создана даже при отмене."));
                    (self.replay_player.current_frame, self.replay_player.active_replay.frame_count())
                };
                frame.spacing();
                frame.text_disabled(&format!(
                    "{}: {} / {}",
                    tr(lang, "Selected frame", "Выбранный кадр"),
                    cur_f,
                    tot_f
                ));
                frame.spacing();
                frame.separator();
                frame.spacing();

                let confirm_tok = frame.push_style_color(imgui::StyleColor::Button, [0.18, 0.54, 0.32, 1.0]);
                if frame.button_with_size(
                    format!(
                        "{}###btn_confirm_cont_tas",
                        tr(lang, "Continue & Create Backup", "Продолжить (создать бэкап)")
                    ),
                    [242.0, 28.0],
                ) {
                    if let Some(p) = self.pending_shortcut.take() {
                        if (p.frame, p.room, p.edit_rev) != (self.config.current_frame, self.game.room.id, self.replay_edit_rev) {
                            self.err_string = Some(tr(lang, "TAS changed. Re-scan the path.", "TAS изменился. Повторите поиск.").into());
                        } else if let Err(e) = create_tas_safety_backup(&self.project_path, &self.replay, p.frame, "before_shortcut") {
                            self.err_string = Some(e);
                        } else {
                            let was_read_only = self.config.is_read_only;
                            self.config.is_read_only = false;
                            if let Some(error) = self.config.save() {
                                self.config.is_read_only = was_read_only;
                                self.err_string = Some(error);
                            } else {
                                self.tas_assist.start_play_shortcut(p.steps, p.room);
                            }
                        }
                    } else if let Err(e) = self.create_continue_tas_backups("before_continue") {
                        self.replay_player.err_string = Some(e);
                    } else {
                        self.continue_tas_from_replay();
                    }
                    frame.close_current_popup();
                }
                confirm_tok.end();

                frame.same_line();
                if frame.button_with_size(
                    format!(
                        "{}###btn_cancel_cont_tas",
                        if shortcut { tr(lang, "Cancel", "Отмена") }
                        else { tr(lang, "Cancel (Keep & Backup)", "Отмена (сохранить бэкап)") }
                    ),
                    [242.0, 28.0],
                ) || frame.is_key_pressed(imgui::Key::Escape)
                {
                    if self.pending_shortcut.take().is_none() {
                        if let Err(e) = self.create_continue_tas_backups("on_cancel") {
                            self.replay_player.err_string = Some(e);
                        }
                    }
                    frame.close_current_popup();
                }
            });
    }

    fn save_config(&mut self) {
        self.client_settings.save();
        self.replay_settings.save();
        self.record_settings.save();
        if !self.persist_record_project {
            return;
        }
        let _ = std::fs::create_dir_all(&self.project_path);
        self.config.open_windows = self.windows.iter().filter_map(|(win, _)| win.stored_kind()).collect();
        if let Some(error) = self.config.save() {
            self.err_string = Some(error);
        }

        self.keybindings.save_to_file(&self.keybind_path);
    }

    fn refresh_instance_reports(&mut self) {
        self.instance_reports = self
            .config
            .watched_ids
            .iter()
            .map(|id| (*id, InstanceReport::new(&*self.game, *id)))
            .collect();
    }

    fn sync_input_states_from_game(&mut self) {
        for (i, state) in self.keyboard_state.iter_mut().enumerate() {
            *state = if self.game.input.keyboard_check_direct(i as u8) {
                KeyState::Held
            } else {
                KeyState::Neutral
            };
        }
        for (i, state) in self.mouse_state.iter_mut().enumerate() {
            *state = if self.game.input.mouse_check_button(i as i8 + 1) {
                KeyState::Held
            } else {
                KeyState::Neutral
            };
        }
        self.armed_special.fill(false);
        self.armed_mouse_special.fill(false);
        self.new_mouse_pos = None;
        self.new_rand = None;
        self.new_time_delta_ms = None;
    }

    fn apply_simultaneous_special_functions(&mut self, frame: &imgui::Ui) {
        use crate::game::recording::record_settings::GameKeySlot;

        const FUNCS: [(Binding, SpecialInputFunc); 4] = [
            (Binding::FuncPressRelease, SpecialInputFunc::PressRelease),
            (Binding::FuncPressReleasePress, SpecialInputFunc::PressReleasePress),
            (Binding::FuncTapEveryFrame, SpecialInputFunc::TapEveryFrame),
            (Binding::FuncCactusRelease, SpecialInputFunc::CactusRelease),
        ];
        const EXTRA_KEYS: &[Key] = &[
            Key::LeftArrow,
            Key::RightArrow,
            Key::UpArrow,
            Key::DownArrow,
            Key::LeftShift,
            Key::RightShift,
            Key::LeftControl,
            Key::RightControl,
            Key::LeftAlt,
            Key::RightAlt,
            Key::Space,
            Key::Return,
            Key::Escape,
            Key::Backspace,
            Key::Tab,
            Key::A,
            Key::B,
            Key::C,
            Key::D,
            Key::E,
            Key::F,
            Key::G,
            Key::H,
            Key::I,
            Key::J,
            Key::K,
            Key::L,
            Key::M,
            Key::N,
            Key::O,
            Key::P,
            Key::Q,
            Key::R,
            Key::S,
            Key::T,
            Key::U,
            Key::V,
            Key::W,
            Key::X,
            Key::Y,
            Key::Z,
            Key::Alpha0,
            Key::Alpha1,
            Key::Alpha2,
            Key::Alpha3,
            Key::Alpha4,
            Key::Alpha5,
            Key::Alpha6,
            Key::Alpha7,
            Key::Alpha8,
            Key::Alpha9,
            Key::F1,
            Key::F2,
            Key::F3,
            Key::F4,
            Key::F5,
            Key::F6,
            Key::F7,
            Key::F8,
            Key::F9,
            Key::F10,
            Key::F11,
            Key::F12,
        ];

        let mut active: Option<(Binding, SpecialInputFunc, bool)> = None;
        for (bind, func) in FUNCS {
            if self.keybindings.keybind_pressed(bind, frame) {
                active = Some((bind, func, true));
                break;
            }
        }
        if active.is_none() {
            for (bind, func) in FUNCS {
                if self.keybindings.keybind_down(bind, frame) {
                    active = Some((bind, func, false));
                    break;
                }
            }
        }
        let Some((active_bind, func, func_just_pressed)) = active else {
            return;
        };

        let mut candidates: Vec<(u8, imgui::Key)> = Vec::with_capacity(64);
        for (vk, phys_key) in self.record_settings.mapped_slot_vk_pairs() {
            candidates.push((vk, phys_key));
        }
        for &code in EXTRA_KEYS {
            if GameKeySlot::ALL.iter().any(|slot| slot.target_ramen_key() == code) {
                continue;
            }
            if let Some(phys_key) = input::ramen2imgui(code) {
                if self.record_settings.is_physical_hijacked_by_other_slot(code, phys_key) {
                    continue;
                }
                let vk = input::ramen2vk(code);
                if vk != 0 {
                    candidates.push((vk, phys_key));
                }
            }
        }

        for (vk, phys_key) in candidates {
            if self.keybindings.keybind_contains_key(active_bind, phys_key)
                || self.keybindings.is_reserved_hotkey(phys_key, frame)
            {
                continue;
            }
            let trigger = if matches!(self.config.input_mode, InputMode::Direct) {
                (func_just_pressed && frame.is_key_down(phys_key)) || frame.is_key_pressed(phys_key)
            } else {
                func_just_pressed && frame.is_key_down(phys_key)
            };
            if trigger {
                let state = &mut self.keyboard_state[usize::from(vk)];
                state.apply_special(func);
                self.armed_special[usize::from(vk)] = state.badge().is_some();
            }
        }
    }

    fn reset_record_to_frame_zero(&mut self) -> bool {
        let _ = self.pre_init_state.clone().load_into(self.game);
        self.game.render_filter = self.record_settings.to_visual_filter();
        self.game.rand.set_seed(self.replay.start_seed);
        self.game.clock = GameClock::SpoofedNanos(self.replay.start_time);
        self.game.stored_events.clear();
        self.game.stored_events.extend(self.replay.startup_events.iter().cloned());
        self.game.replay_consume_events = true;
        let init_res = match self.game.init() {
            Ok(()) => match self.game.scene_change {
                Some(SceneChange::Room(id)) => self.game.load_room(id),
                Some(SceneChange::Restart) => self.game.restart(),
                Some(SceneChange::End) => Ok(()),
                Some(SceneChange::Load(ref mut path)) => {
                    let path = std::mem::take(path);
                    self.game.load_gm_save(path)
                },
                None => Ok(()),
            },
            Err(e) => Err(e),
        };
        self.game.replay_consume_events = false;
        self.game.stored_events.clear();

        if let Err(e) = init_res {
            self.game.renderer.set_suppress_draws(false);
            self.game.renderer.set_state(&self.ui_renderer_state);
            self.err_string = Some(format!("Game crashed during frame seek: {}", e));
            self.game_running = false;
            return false;
        }

        self.game.renderer.resize_framebuffer(
            u32::from(self.config.ui_width.max(1)),
            u32::from(self.config.ui_height.max(1)),
            true,
        );
        self.game_renderer_state = self.game.renderer.state();
        self.game.renderer.set_state(&self.ui_renderer_state);

        let mut zero_rep = self.replay.clone();
        zero_rep.truncate_frames(0);
        let st = SaveState::from(self.game, zero_rep, self.game_renderer_state.clone(), true);
        let p_hash = self.replay.prefix_hash(0);
        let sim_snap = Rc::new(SimSnapshot::capture(self.game, self.game_renderer_state.clone()));
        self.record_history.seed_full(0, p_hash, st, sim_snap);

        if let Some((room_id, x, y)) = find_primary_player_position_cfg(
            self.game,
            &mut self.object_classifier,
            self.record_settings.player_object_override,
            &self.record_settings.object_overrides,
            self.record_settings.revision,
            2,
        ) {
            if self.record_trajectory.is_empty() {
                self.record_trajectory.resize(1, None);
            }
            self.record_trajectory[0] = Some(TrajectoryPoint {
                room_id,
                x,
                y,
                is_action_frame: false,
            });
            self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
        }
        true
    }

    fn tick_record_trajectory_scan(&mut self) {
        let total = self.replay.frame_count();
        if self.record_trajectory.len() < total + 1 {
            self.record_trajectory.resize(total + 1, None);
        }
        if total == 0 {
            if self.record_trajectory[0].is_none() {
                if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                    self.game,
                    &mut self.object_classifier,
                    self.record_settings.player_object_override,
                    &self.record_settings.object_overrides,
                    self.record_settings.revision,
                    2,
                ) {
                    self.record_trajectory[0] = Some(TrajectoryPoint {
                        room_id,
                        x,
                        y,
                        is_action_frame: false,
                    });
                    self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
                }
            }
            self.record_trajectory_scanner = None;
            return;
        }

        let cur_hash = self.replay.prefix_hash(total);
        if self.record_trajectory_scan_failed_hash == Some(cur_hash) {
            self.record_trajectory_scanner = None;
            return;
        }

        // Find the earliest missing frame in 1..=total whose predecessor has a usable checkpoint (or any existing scanner).
        if let Some(ref sc) = self.record_trajectory_scanner {
            if sc.replay_hash != cur_hash || sc.target_end != total || sc.next_frame >= total {
                self.record_trajectory_scanner = None;
            }
        }

        let mut scanner = if let Some(sc) = self.record_trajectory_scanner.take() {
            sc
        } else {
            let mut chosen: Option<(usize, Rc<SimSnapshot>)> = None;
            for f in 1..=total {
                if self.record_trajectory[f].is_none() {
                    if let Some((ckpt_f, ckpt_snap)) = self.record_history.best_sim_checkpoint_before(f - 1, &self.replay)
                    {
                        chosen = Some((ckpt_f, ckpt_snap));
                        break;
                    }
                }
            }
            let Some((start_f, start_snap)) = chosen else {
                return;
            };
            RecordTrajectoryScanner {
                next_frame: start_f,
                target_end: total,
                replay_hash: cur_hash,
                snapshot: start_snap,
            }
        };

        let saved_live = SimSnapshot::capture(self.game, self.game_renderer_state.clone());
        let _ = scanner.snapshot.restore(self.game);
        let prev_sup = self.game.renderer.set_suppress_draws(true);
        let prev_sup_audio = self.game.audio.set_suppress_output(true);
        self.game.speculative_sim = true;

        let budget = Duration::from_micros(if self.client_settings.low_end_mode { 2000 } else { 4500 });
        let t0 = Instant::now();
        let mut stepped = 0usize;
        let mut scan_ok = true;
        let mut added_traj = false;

        while scanner.next_frame < scanner.target_end && (stepped == 0 || t0.elapsed() < budget) {
            let f = scanner.next_frame;
            let Some(frame_data) = self.replay.get_frame(f).cloned() else {
                break;
            };
            if step_replay_frame_in_batch(self.game, &frame_data, true).is_some() {
                self.record_trajectory_scan_failed_hash = Some(cur_hash);
                scan_ok = false;
                break;
            }
            let next_f = f + 1;
            if self.record_trajectory[next_f].is_none() {
                if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                    self.game,
                    &mut self.object_classifier,
                    self.record_settings.player_object_override,
                    &self.record_settings.object_overrides,
                    self.record_settings.revision,
                    2,
                ) {
                    let has_action = frame_data
                        .inputs
                        .iter()
                        .any(|inp| matches!(inp, replay::Input::KeyPress(_) | replay::Input::MousePress(_)));
                    self.record_trajectory[next_f] = Some(TrajectoryPoint {
                        room_id,
                        x,
                        y,
                        is_action_frame: has_action,
                    });
                    added_traj = true;
                }
            }
            if next_f % 16 == 0 && self.record_history.will_record_sim_checkpoint(next_f) {
                let p_hash = self.replay.prefix_hash(next_f);
                let ren_state = self.game.renderer.state();
                self.record_history.record_sim_checkpoint(next_f, p_hash, || {
                    SimSnapshot::capture(self.game, ren_state)
                });
            }
            scanner.next_frame = next_f;
            stepped += 1;
        }
        if added_traj {
            self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
        }

        let more_missing = scan_ok
            && scanner.next_frame < scanner.target_end
            && self
                .record_trajectory
                .get(scanner.next_frame + 1..=total)
                .map(|s| s.iter().any(|p| p.is_none()))
                .unwrap_or(false);

        if more_missing {
            scanner.snapshot = Rc::new(SimSnapshot::capture(self.game, self.game.renderer.state()));
            self.record_trajectory_scanner = Some(scanner);
        }

        let restored_ren = saved_live.restore(self.game);
        self.game_renderer_state = restored_ren;
        self.game.speculative_sim = false;
        self.game.renderer.set_suppress_draws(prev_sup);
        self.game.audio.set_suppress_output(prev_sup_audio);
        self.game.renderer.set_state(&self.ui_renderer_state);
    }

    fn seek_record_frame_with_max_checkpoint(&mut self, target_frame: usize, max_checkpoint_frame: usize) {
        self.pending_seek = None;
        let target = target_frame.min(self.replay.frame_count());
        let cap = max_checkpoint_frame.min(target);
        self.stepped_this_frame = true;
        self.tas_assist.invalidate_preview();

        enum SeekStart {
            Sim(usize),
            Full(usize),
        }

        let seek_start = if target > 0 {
            let seek_cap = cap.min(target - 1);
            if let Some((ckpt_frame, ckpt_snap)) = self.record_history.best_sim_checkpoint_before(seek_cap, &self.replay) {
                let ren = ckpt_snap.restore(self.game);
                self.game.render_filter = self.record_settings.to_visual_filter();
                self.game_renderer_state = ren;
                if self.game.room.show_colour && self.game.auto_draw {
                    SeekStart::Sim(ckpt_frame)
                } else if let Some((full_frame, ckpt_full)) =
                    self.record_history.best_full_checkpoint_before(cap, &self.replay)
                {
                    let (_, ren) = (*ckpt_full).clone().load_into(self.game);
                    self.game.render_filter = self.record_settings.to_visual_filter();
                    self.game_renderer_state = ren;
                    SeekStart::Full(full_frame)
                } else {
                    if !self.reset_record_to_frame_zero() {
                        return;
                    }
                    SeekStart::Full(0)
                }
            } else if let Some((ckpt_frame, ckpt_full)) =
                self.record_history.best_full_checkpoint_before(cap, &self.replay)
            {
                let (_, ren) = (*ckpt_full).clone().load_into(self.game);
                self.game.render_filter = self.record_settings.to_visual_filter();
                self.game_renderer_state = ren;
                SeekStart::Full(ckpt_frame)
            } else {
                if !self.reset_record_to_frame_zero() {
                    return;
                }
                SeekStart::Full(0)
            }
        } else if let Some((ckpt_frame, ckpt_full)) =
            self.record_history.best_full_checkpoint_before(cap, &self.replay)
        {
            let (_, ren) = (*ckpt_full).clone().load_into(self.game);
            self.game.render_filter = self.record_settings.to_visual_filter();
            self.game_renderer_state = ren;
            SeekStart::Full(ckpt_frame)
        } else {
            if !self.reset_record_to_frame_zero() {
                return;
            }
            SeekStart::Full(0)
        };

        let (start_frame, game_state_active) = match seek_start {
            SeekStart::Sim(f) => (f, true),
            SeekStart::Full(f) => (f, false),
        };

        if start_frame == target {
            if !game_state_active {
                self.game.renderer.resize_framebuffer(
                    u32::from(self.config.ui_width.max(1)),
                    u32::from(self.config.ui_height.max(1)),
                    false,
                );
            }
            self.game.renderer.set_suppress_draws(false);
            self.game.renderer.set_state(&self.ui_renderer_state);
            self.config.current_frame = target;
            self.clean_state = true;
            self.sync_input_states_from_game();
            self.refresh_instance_reports();
            self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
            return;
        }

        self.pending_seek = Some(PendingRecordSeek {
            target_frame: target,
            next_frame: start_frame,
            game_state_active,
            edit_rev: self.replay_edit_rev,
        });
        self.tick_pending_record_seek(false);
    }

    fn tick_pending_record_seek(&mut self, cancel_requested: bool) {
        let Some(mut seek) = self.pending_seek.take() else {
            return;
        };
        if seek.edit_rev != self.replay_edit_rev || !self.startup_successful {
            return;
        }
        if seek.target_frame > self.replay.frame_count() {
            seek.target_frame = self.replay.frame_count();
        }
        if cancel_requested || seek.next_frame >= seek.target_frame {
            self.game.renderer.set_suppress_draws(false);
            self.game.renderer.set_state(&self.ui_renderer_state);
            self.config.current_frame = seek.next_frame.min(self.replay.frame_count());
            self.clean_state = true;
            self.sync_input_states_from_game();
            self.refresh_instance_reports();
            self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
            return;
        }

        self.stepped_this_frame = true;
        self.tas_assist.invalidate_preview();

        let prev_sup_audio = self.game.audio.set_suppress_output(true);
        let mut game_state_active = seek.game_state_active;
        let mut batch_open = false;
        let t0 = Instant::now();
        let time_budget = Duration::from_millis(12);
        let allow_yield = seek.target_frame.saturating_sub(seek.next_frame) > 40;
        let mut stepped = 0usize;
        let mut crashed = false;

        while seek.next_frame < seek.target_frame {
            if allow_yield && stepped > 0 && t0.elapsed() >= time_budget {
                break;
            }
            let f = seek.next_frame;
            let Some(frame_data) = self.replay.get_frame(f).cloned() else {
                seek.target_frame = f;
                break;
            };
            let next_f = f + 1;
            let is_last = next_f >= seek.target_frame;
            let is_yield_edge = allow_yield && !is_last && stepped > 0 && t0.elapsed() >= Duration::from_millis(11);
            let can_suppress = !is_last && !is_yield_edge && self.game.room.show_colour && self.game.auto_draw;

            if !can_suppress && !batch_open {
                let draw_stored_prev = !game_state_active || !self.game.room.show_colour || !self.game.auto_draw;
                prepare_replay_draw_frame(
                    self.game,
                    if game_state_active { None } else { Some(&self.game_renderer_state) },
                    draw_stored_prev,
                );
                game_state_active = true;
                batch_open = true;
            } else if can_suppress && !game_state_active {
                self.game.renderer.set_state(&self.game_renderer_state);
                game_state_active = true;
            }

            if let Some(err) = step_replay_frame_in_batch(self.game, &frame_data, can_suppress) {
                if batch_open {
                    end_replay_batch(
                        self.game,
                        &mut self.game_renderer_state,
                        &self.ui_renderer_state,
                        self.config.ui_width,
                        self.config.ui_height,
                    );
                    batch_open = false;
                    game_state_active = false;
                } else {
                    self.game.renderer.set_suppress_draws(false);
                    self.game.renderer.set_state(&self.ui_renderer_state);
                    self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
                    game_state_active = false;
                }
                self.err_string = Some(err);
                self.game_running = false;
                crashed = true;
                break;
            }

            seek.next_frame = next_f;
            stepped += 1;

            if self.record_trajectory.len() <= next_f {
                self.record_trajectory.resize(next_f + 1, None);
            }
            if is_last || self.record_settings.show_trajectory_in_record {
                if let Some((room_id, x, y)) = find_primary_player_position_cfg(
                    self.game,
                    &mut self.object_classifier,
                    self.record_settings.player_object_override,
                    &self.record_settings.object_overrides,
                    self.record_settings.revision,
                    2,
                ) {
                    let has_action = frame_data
                        .inputs
                        .iter()
                        .any(|inp| matches!(inp, replay::Input::KeyPress(_) | replay::Input::MousePress(_)));
                    self.record_trajectory[next_f] = Some(TrajectoryPoint {
                        room_id,
                        x,
                        y,
                        is_action_frame: has_action,
                    });
                    self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
                }
            }

            let near_end = seek.target_frame.saturating_sub(next_f) <= 24;
            let needs_full_ckpt =
                (!self.game.room.show_colour || !self.game.auto_draw) && (next_f % 60 == 0 || is_last);
            if needs_full_ckpt {
                if batch_open {
                    end_replay_batch(
                        self.game,
                        &mut self.game_renderer_state,
                        &self.ui_renderer_state,
                        self.config.ui_width,
                        self.config.ui_height,
                    );
                    batch_open = false;
                    game_state_active = false;
                }
                let p_hash = self.replay.prefix_hash(next_f);
                let ren_state = self.game_renderer_state.clone();
                self.record_history.record_full_checkpoint(next_f, p_hash, || {
                    let mut rep = self.replay.clone();
                    rep.truncate_frames(next_f);
                    SaveState::from(self.game, rep, ren_state, true)
                });
            }

            if self.game.room.show_colour
                && self.game.auto_draw
                && (near_end || next_f % self.record_history.greenzone_interval() == 0)
                && self.record_history.will_record_sim_checkpoint(next_f)
            {
                let p_hash = self.replay.prefix_hash(next_f);
                let ren_state = if is_last || !game_state_active {
                    self.game_renderer_state.clone()
                } else {
                    self.game.renderer.state()
                };
                self.record_history.record_sim_checkpoint(next_f, p_hash, || {
                    SimSnapshot::capture(self.game, ren_state)
                });
            }

            if is_last || is_yield_edge {
                break;
            }
        }

        if !crashed {
            if batch_open {
                end_replay_batch(
                    self.game,
                    &mut self.game_renderer_state,
                    &self.ui_renderer_state,
                    self.config.ui_width,
                    self.config.ui_height,
                );
            } else if game_state_active {
                self.game_renderer_state = self.game.renderer.state();
                self.game.renderer.set_suppress_draws(false);
                self.game.renderer.set_state(&self.ui_renderer_state);
            }
        }
        self.game.audio.set_suppress_output(prev_sup_audio);

        if crashed || seek.next_frame >= seek.target_frame {
            self.config.current_frame = seek.next_frame.min(self.replay.frame_count());
            self.clean_state = !crashed;
            self.sync_input_states_from_game();
            self.refresh_instance_reports();
            self.replay_edit_rev = self.replay_edit_rev.wrapping_add(1);
        } else {
            // Preserve live current frame counter during incremental seek, keep game_state_active=false because renderer_state is saved
            self.config.current_frame = seek.next_frame;
            self.clean_state = true;
            seek.game_state_active = false;
            self.pending_seek = Some(seek);
        }
    }

    fn seek_record_frame(&mut self, target_frame: usize) {
        self.seek_record_frame_with_max_checkpoint(target_frame, target_frame);
    }

    fn step_record_backward(&mut self) {
        if !self.game_running || self.err_string.is_some() || self.config.current_frame == 0 {
            return;
        }
        let target = self.config.current_frame - 1;
        self.seek_record_frame(target);
    }

    fn step_record_forward(&mut self) {
        self.pending_seek = None;
        if !self.game_running || self.err_string.is_some() {
            return;
        }
        let cur = self.config.current_frame;
        if cur >= self.replay.frame_count() {
            return;
        }
        if !self.clean_state {
            self.seek_record_frame(cur + 1);
            return;
        }

        let Some(frame_data) = self.replay.get_frame(cur).cloned() else {
            return;
        };
        if let Some(err) = step_replay_frame(
            self.game,
            &frame_data,
            &mut self.game_renderer_state,
            &self.ui_renderer_state,
            self.config.ui_width,
            self.config.ui_height,
            true,
        ) {
            self.err_string = Some(err);
            self.game_running = false;
            return;
        }

        let next_f = cur + 1;
        self.config.current_frame = next_f;
        self.stepped_this_frame = true;
        self.tas_assist.on_frame_advanced();
        if self.record_trajectory.len() <= next_f {
            self.record_trajectory.resize(next_f + 1, None);
        }
        if let Some((room_id, x, y)) = find_primary_player_position_cfg(
            self.game,
            &mut self.object_classifier,
            self.record_settings.player_object_override,
            &self.record_settings.object_overrides,
            self.record_settings.revision,
            2,
        ) {
            let has_action = frame_data
                .inputs
                .iter()
                .any(|inp| matches!(inp, replay::Input::KeyPress(_) | replay::Input::MousePress(_)));
            self.record_trajectory[next_f] = Some(TrajectoryPoint {
                room_id,
                x,
                y,
                is_action_frame: has_action,
            });
            self.record_trajectory_version = self.record_trajectory_version.wrapping_add(1);
        }
        self.sync_input_states_from_game();
        self.refresh_instance_reports();
        if self.record_history.will_record_sim_checkpoint(next_f) {
            let p_hash = self.replay.prefix_hash(next_f);
            let ren_state = self.game_renderer_state.clone();
            self.record_history.record_sim_checkpoint(next_f, p_hash, || {
                SimSnapshot::capture(self.game, ren_state)
            });
        }
        if !self.game.room.show_colour || !self.game.auto_draw {
            let p_hash = self.replay.prefix_hash(next_f);
            let ren_state = self.game_renderer_state.clone();
            self.record_history.record_full_checkpoint(next_f, p_hash, || {
                let mut rep = self.replay.clone();
                rep.truncate_frames(next_f);
                SaveState::from(self.game, rep, ren_state, true)
            });
        }
    }

    fn refresh_record_frame_visuals(&mut self) {
        if !self.game_running || self.err_string.is_some() || !self.clean_state {
            return;
        }
        let cur = self.config.current_frame;
        if cur == 0 || cur > self.replay.frame_count() {
            return;
        }
        let from_f = self
            .record_history
            .best_sim_checkpoint_before(cur - 1, &self.replay)
            .map(|(f, _)| f)
            .or_else(|| {
                self.record_history
                    .best_full_checkpoint_before(cur - 1, &self.replay)
                    .map(|(f, _)| f)
            });
        let Some(from_f) = from_f else {
            return;
        };
        if cur.saturating_sub(from_f) > 60 {
            return;
        }
        let saved_kb = self.keyboard_state;
        let saved_mb = self.mouse_state;
        let saved_armed = self.armed_special;
        let saved_mouse = self.new_mouse_pos;
        let saved_rand = self.new_rand.clone();
        let saved_wt = self.new_time_delta_ms;
        self.seek_record_frame_with_max_checkpoint(cur, cur - 1);
        self.keyboard_state = saved_kb;
        self.mouse_state = saved_mb;
        self.armed_special = saved_armed;
        self.new_mouse_pos = saved_mouse;
        self.new_rand = saved_rand;
        self.new_time_delta_ms = saved_wt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static IMGUI_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn damaged_config_keeps_selected_slot_and_filters_builtin_windows() {
        let root = std::env::temp_dir().join(format!("opengmk-config-recovery-{}-{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let path = root.join("project.cfg");
        let mut config = ProjectConfig::from_file_or_default(&path);
        config.quicksave_slot = 3;
        config.open_windows.push(WindowKind::Control);
        assert!(config.save().is_none());
        std::fs::write(&path, b"bad").unwrap();
        let recovered = ProjectConfig::from_file_or_default(&path);
        assert_eq!(recovered.quicksave_slot, 3);
        assert!(recovered.open_windows.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(path.with_extension("cfg.bak")).unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn damaged_project_restores_only_matching_recording_and_keeps_original() {
        let root = std::env::temp_dir().join(format!("opengmk-recovery-{}-{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("backup.gmtas");
        let mut rep = Replay::new(1, 2);
        rep.new_frame();
        let mut notice = None;
        std::fs::write(&path, b"bad").unwrap();
        let other = root.join("save.gmtas");
        rep.to_file(&other).unwrap();
        assert!(project_backup(&path, Some(&Replay::new(1, 3)), &mut notice).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"bad");
        let prefix = rep.clone();
        rep.new_frame();
        let valid = create_tas_safety_backup(&root, &rep, 1, "restore").unwrap();
        std::fs::remove_file(other).unwrap();
        assert_eq!(project_backup(&path, Some(&prefix), &mut notice).unwrap(), rep);
        assert_eq!(Replay::from_file(&path).unwrap(), rep);
        assert!(notice.is_some());
        std::fs::remove_file(valid).unwrap();
        let original = std::fs::read_dir(root.join("backups")).unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read(&original).unwrap(), b"bad");
        std::fs::remove_file(original).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root.join("backups")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn exit_backup_error_preserves_replay_for_save_as_or_retry() {
        let root = std::env::temp_dir().join(format!("opengmk_exit_backup_{}_{}", std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let backup = root.join("backup.gmtas");
        let mut replay = Replay::new(0, 0);
        save_exit_backup(&replay, &backup).unwrap();
        replay.new_frame();
        // A directory cannot be replaced with a file.
        assert!(save_exit_backup(&replay, &root).is_err());
        assert_eq!(Replay::from_file(&backup).unwrap().frame_count(), 0);
        let alternative = root.join("recovered.gmtas");
        save_exit_backup(&replay, &alternative).unwrap();
        assert_eq!(Replay::from_file(&alternative).unwrap(), replay);
        let concurrent = root.join("backup.gmtas.tmp");
        std::fs::write(&concurrent, b"other writer").unwrap();
        save_exit_backup(&replay, &backup).unwrap();
        assert_eq!(Replay::from_file(&backup).unwrap(), replay);
        assert_eq!(std::fs::read(&concurrent).unwrap(), b"other writer");
        std::fs::remove_file(concurrent).unwrap();
        std::fs::remove_file(backup).unwrap();
        std::fs::remove_file(alternative).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn special_input_functions_apply_and_badge() {
        let mut ks = KeyState::Neutral;
        ks.apply_special(SpecialInputFunc::PressRelease);
        assert_eq!(ks.badge(), Some("P-R"));
        let mut inputs = Vec::new();
        ks.push_key_inputs(37, &mut inputs);
        assert!(matches!(inputs.as_slice(), [replay::Input::KeyPress(37), replay::Input::KeyRelease(37)]));

        let mut ks = KeyState::Neutral;
        ks.apply_special(SpecialInputFunc::PressReleasePress);
        assert_eq!(ks.badge(), Some("P-R-P"));
        inputs.clear();
        ks.push_key_inputs(37, &mut inputs);
        assert!(matches!(
            inputs.as_slice(),
            [replay::Input::KeyPress(37), replay::Input::KeyRelease(37), replay::Input::KeyPress(37)]
        ));

        let mut ks = KeyState::Neutral;
        ks.apply_special(SpecialInputFunc::TapEveryFrame);
        assert_eq!(ks.badge(), Some("TAP*"));
        ks.apply_special(SpecialInputFunc::TapEveryFrame);
        assert_eq!(ks.badge(), None);

        let mut ks = KeyState::Neutral;
        ks.apply_special(SpecialInputFunc::CactusRelease);
        assert_eq!(ks.badge(), Some("CAC"));
        inputs.clear();
        ks.push_key_inputs(37, &mut inputs);
        assert!(matches!(inputs.as_slice(), [replay::Input::KeyRelease(37)]));

        let mut held = KeyState::Held;
        held.apply_special(SpecialInputFunc::CactusRelease);
        assert!(matches!(held, KeyState::HeldWillRelease));
        assert_eq!(held.badge(), None);
    }

    #[test]
    fn large_hitbox_draw_list_exceeding_64k_vertices_does_not_abort() {
        let _imgui_guard = IMGUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = imgui::Context::create();
        ctx.set_ini_filename(None);
        setup_imgui_font(&mut ctx, false);
        let _ = ctx.fonts().build_rgba32_texture();
        {
            let io = ctx.io_mut();
            io.display_size = [1280.0, 720.0];
            io.delta_time = 1.0 / 60.0;
        }

        let ui = ctx.new_frame();
        ui.window("Game")
            .size([800.0, 608.0], imgui::Condition::Always)
            .build(|| {
                let dl = ui.get_window_draw_list();
                let col = imgui::ImColor32::from_rgba(45, 255, 115, 235);
                for _ in 0..9_500 {
                    dl.add_line([10.0, 10.0], [200.0, 50.0], col).thickness(1.25).build();
                }
            });

        let draw_data = ctx.render();
        let mut total_vtx = 0usize;
        for draw_list in draw_data.draw_lists() {
            let vb = draw_list.vtx_buffer();
            let ib = draw_list.idx_buffer();
            total_vtx += vb.len();
            for cmd in draw_list.commands() {
                if let DrawCmd::Elements { count, cmd_params } = cmd {
                    for i in 0..count {
                        let idx = cmd_params.vtx_offset + usize::from(ib[i + cmd_params.idx_offset]);
                        assert!(idx < vb.len());
                    }
                }
            }
        }
        assert!(total_vtx > 65_536);
    }

    #[test]
    fn continue_tas_backup_creates_gmtas_on_both_confirm_and_cancel() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_bkp_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut rep = Replay::new(100, 42);
        rep.new_frame();
        rep.new_frame();
        rep.new_frame();

        let b_confirm = create_tas_safety_backup(&dir, &rep, 1, "before_continue").unwrap();
        assert!(b_confirm.exists());
        assert_eq!(b_confirm.parent().unwrap().file_name().unwrap(), "backups");
        let parsed_confirm = Replay::from_file(&b_confirm).unwrap();
        assert_eq!(parsed_confirm.frame_count(), 3);
        // A regular file cannot hold the backups directory.
        assert!(create_tas_safety_backup(&b_confirm, &rep, 1, "before_shortcut").is_err());
        assert_eq!(Replay::from_file(&b_confirm).unwrap().frame_count(), 3);

        let b_cancel = create_tas_safety_backup(&dir, &rep, 1, "on_cancel").unwrap();
        assert!(b_cancel.exists());
        let parsed_cancel = Replay::from_file(&b_cancel).unwrap();
        assert_eq!(parsed_cancel.frame_count(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn focus_loss_recovers_advance_keybind_and_same_tick_button_click() {
        let _imgui_guard = IMGUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = imgui::Context::create();
        ctx.set_ini_filename(None);
        setup_imgui_font(&mut ctx, false);
        let _ = ctx.fonts().build_rgba32_texture();
        {
            let io = ctx.io_mut();
            io.display_size = [800.0, 600.0];
            io.delta_time = 1.0 / 60.0;
        }

        // Frame 1: lay out a Control window with Advance button and simulate Alt+Tab while Space is held
        let mut btn_center = [60.0f32, 35.0f32];
        {
            let io = ctx.io_mut();
            io.add_mouse_pos_event(btn_center);
            io.add_key_event(imgui::Key::LeftAlt, true);
            io.add_key_event(imgui::Key::ModAlt, true);
            io.add_key_event(imgui::Key::Space, true);
        }
        {
            let ui = ctx.new_frame();
            assert!(ui.io().key_alt);
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    let pos = ui.cursor_screen_pos();
                    btn_center = [pos[0] + 60.0, pos[1] + 15.0];
                    let _ = ui.button_with_size("Advance###Advance", [120.0, 30.0]);
                });
            let _ = ctx.render();
        }

        // Lose focus while Alt & Space were held, run an unfocused frame
        ctx.io_mut().set_focus(false);
        {
            let ui = ctx.new_frame();
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    let _ = ui.button_with_size("Advance###Advance", [120.0, 30.0]);
                });
            let _ = ctx.render();
        }

        // Regain focus, move to exact Advance button center, and press Space (Advance bind)
        let keybindings = keybinds::Keybindings::default();
        {
            let io = ctx.io_mut();
            io.set_focus(true);
            io.add_mouse_pos_event(btn_center);
            io.add_key_event(imgui::Key::Space, true);
        }
        {
            let ui = ctx.new_frame();
            assert!(!ui.io().key_alt, "ModAlt should be cleared on focus loss");
            assert!(!ui.io().key_ctrl, "ModCtrl should not be stuck");
            assert!(
                keybindings.keybind_pressed(keybinds::Binding::Advance, ui),
                "Advance keybind must trigger after focus recovery"
            );
            assert_eq!(ui.io().mouse_pos, btn_center);
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    let _ = ui.button_with_size("Advance###Advance", [120.0, 30.0]);
                });
            let _ = ctx.render();
        }

        // Release Space cleanly
        ctx.io_mut().add_key_event(imgui::Key::Space, false);
        {
            let ui = ctx.new_frame();
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    let _ = ui.button_with_size("Advance###Advance", [120.0, 30.0]);
                });
            let _ = ctx.render();
        }

        // Enqueue MouseDown + MouseUp in the same poll_events batch and run two frames
        {
            let io = ctx.io_mut();
            io.add_mouse_button_event(imgui::MouseButton::Left, true);
            io.add_mouse_button_event(imgui::MouseButton::Left, false);
        }
        let mut clicked_count = 0usize;
        for _ in 0..2 {
            let ui = ctx.new_frame();
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    if ui.button_with_size("Advance###Advance", [120.0, 30.0]) {
                        clicked_count += 1;
                    }
                });
            let _ = ctx.render();
        }
        assert_eq!(clicked_count, 1, "Same-tick press+release must click Advance button");

        // Verify unfocused frame clears stale input state and restoring fallback mouse_pos on focus allows click without MouseMove
        ctx.io_mut().set_focus(false);
        {
            let ui = ctx.new_frame();
            assert!(ui.io().mouse_pos[0] < -1.0e30);
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    let _ = ui.button_with_size("Advance###Advance", [120.0, 30.0]);
                });
            let _ = ctx.render();
        }
        {
            let io = ctx.io_mut();
            io.set_focus(true);
            io.add_mouse_pos_event(btn_center);
            io.add_mouse_button_event(imgui::MouseButton::Left, true);
            io.add_mouse_button_event(imgui::MouseButton::Left, false);
        }
        let mut clicked_after_refocus = 0usize;
        for _ in 0..2 {
            let ui = ctx.new_frame();
            assert_eq!(ui.io().mouse_pos, btn_center);
            ui.window("Control")
                .position([0.0, 0.0], imgui::Condition::Always)
                .size([200.0, 120.0], imgui::Condition::Always)
                .build(|| {
                    if ui.button_with_size("Advance###Advance", [120.0, 30.0]) {
                        clicked_after_refocus += 1;
                    }
                });
            let _ = ctx.render();
        }
        assert_eq!(clicked_after_refocus, 1);
    }

    #[test]
    fn record_settings_cancel_capture_restores_keybinds_on_unfocus() {
        let mut win = RecordSettingsWindow::new();
        assert!(!win.is_capturing());
        win.cancel_capture();
        assert!(!win.is_capturing());

        let mut kb = keybinds::Keybindings::default();
        kb.disable_bindings();
        kb.update_disable_bindings();

        let mut editor = keybinds::KeybindEditorState::new();
        assert!(!editor.is_capturing());
        editor.cancel_capture();
        assert!(!editor.is_capturing());
    }
}

impl Colour {
    fn lerp(&self, target: Colour, amount: f64) -> Colour {
        Colour {
            r: (target.r - self.r) * amount + self.r,
            g: (target.g - self.g) * amount + self.g,
            b: (target.b - self.b) * amount + self.b,
        }
    }
}

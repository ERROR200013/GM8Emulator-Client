use crate::{
    game::{
        audio::{
            ext_audio::{ExtAudioSavedState, ExtAudioSnapshot},
            AudioState,
        },
        draw, external, includedfile::IncludedFile, model::Model, particle,
        pathfinding::{MpGrid, PotentialStepSettings}, replay::Event as ReplayEvent, surface::Surface,
        transition::UserTransition, Assets, Game, GameClock, Replay, RoomState, Version, View,
    },
    gml::{self, ds, rand::Random, Compiler},
    handleman::{HandleList, HandleManager},
    input::Input,
    instance::DummyFieldHolder,
    instancelist::InstanceList,
    math::Real,
    render::{DynamicTextureSnapshot, RendererState, SavedTexture, Scaling},
    types::{Colour, ID},
    util::{packed_file, Shared},
};
use byteorder::{WriteBytesExt, LE};
use indexmap::IndexMap;
use lzzzz::lz4;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    rc::Rc,
};

const SAVESTATE_EXT_MAGIC: &[u8; 8] = b"OGMKEXT1";

#[derive(Clone, Serialize, Deserialize)]
struct SaveStateExt {
    ext_audio: ExtAudioSavedState,
    mpgrids: HandleList<MpGrid>,
    vfs_files: HashMap<PathBuf, Option<Vec<u8>>>,
    open_ini: Option<(String, gml::String)>,
    swap_creation_events: bool,
    window_caption: String,
    window_border: bool,
    window_cursor_gml: i32,
    keyboard_lastchar: gml::String,
    keyboard_string: gml::String,
}

impl SaveStateExt {
    fn from_game(game: &Game) -> Self {
        let open_ini = game.open_ini.as_ref().and_then(|(ini, path)| {
            let mut buf = Vec::new();
            ini.write_to(&mut buf).ok()?;
            Some((String::from_utf8_lossy(&buf).into_owned(), path.clone()))
        });
        Self {
            ext_audio: game.audio.ext_audio_snapshot().to_saved(),
            mpgrids: game.mpgrids.clone(),
            vfs_files: (*game.vfs_files).clone(),
            open_ini,
            swap_creation_events: game.swap_creation_events,
            window_caption: game.window_caption.clone(),
            window_border: game.window_border,
            window_cursor_gml: game.window_cursor_gml,
            keyboard_lastchar: game.keyboard_lastchar.clone(),
            keyboard_string: game.keyboard_string.clone(),
        }
    }
}

fn rebase_vfs_files_with_dirs(
    files: HashMap<PathBuf, Option<Vec<u8>>>,
    old_prog_dir: &Path,
    new_prog_dir: Option<&Path>,
) -> HashMap<PathBuf, Option<Vec<u8>>> {
    if files.is_empty() || old_prog_dir.as_os_str().is_empty() {
        return files;
    }
    let old_key = gml::file::speculative_key(&old_prog_dir.to_string_lossy());
    let Some(new_base) = new_prog_dir else {
        return files;
    };
    let new_key = gml::file::speculative_key(&new_base.to_string_lossy());
    if old_key.as_os_str().is_empty() || old_key == new_key {
        return files;
    }

    let mut out = HashMap::with_capacity(files.len());
    for (k, v) in files {
        let k_norm = {
            #[cfg(windows)]
            {
                PathBuf::from(k.to_string_lossy().to_lowercase())
            }
            #[cfg(not(windows))]
            {
                k.clone()
            }
        };
        if let Ok(rel) = k_norm.strip_prefix(&old_key) {
            let joined = new_key.join(rel);
            let final_key = {
                #[cfg(windows)]
                {
                    PathBuf::from(joined.to_string_lossy().to_lowercase())
                }
                #[cfg(not(windows))]
                {
                    joined
                }
            };
            out.insert(final_key, v);
        } else {
            out.insert(k, v);
        }
    }
    out
}

fn rebase_vfs_files(
    files: HashMap<PathBuf, Option<Vec<u8>>>,
    old_prog_dir: &Path,
) -> HashMap<PathBuf, Option<Vec<u8>>> {
    let cwd = std::env::current_dir().ok();
    rebase_vfs_files_with_dirs(files, old_prog_dir, cwd.as_deref())
}

/// Represents a savestate. Very similar to the Game struct, but without things which aren't serialized.
#[derive(Clone, Serialize, Deserialize)]
pub struct SaveState {
    pub compiler: Compiler,
    pub rand: Random,
    pub input: Input,
    pub assets: Assets,
    pub event_holders: [IndexMap<u32, Rc<RefCell<Vec<ID>>>>; 12],
    pub custom_draw_objects: HashSet<ID>,

    pub background_colour: Colour,
    pub textures: Vec<Option<SavedTexture>>,

    pub externals: external::ExternalState,
    pub surface_fix: bool,

    pub view_current: usize,

    pub last_instance_id: ID,
    pub last_tile_id: ID,

    pub particles: particle::Manager,

    pub room: RoomState,
    pub stored_rooms: Vec<RoomState>,
    pub room_order: Box<[i32]>,
    pub user_transitions: HashMap<i32, UserTransition>,

    pub globals: DummyFieldHolder,
    pub globalvars: HashSet<usize>,
    pub game_start: bool,

    pub stacks: HandleList<ds::Stack>,
    pub queues: HandleList<ds::Queue>,
    pub lists: HandleList<ds::List>,
    pub maps: HandleList<ds::Map>,
    pub priority_queues: HandleList<ds::Priority>,
    pub grids: HandleList<ds::Grid>,
    pub ds_precision: Real,

    pub draw_font_id: ID,
    pub draw_colour: Colour,
    pub draw_alpha: Real,
    pub draw_halign: draw::Halign,
    pub draw_valign: draw::Valign,
    pub surfaces: HandleList<Surface>,
    pub surface_target: Option<i32>,
    pub models: HandleList<Model>,
    pub model_matrix_stack: Vec<[f32; 16]>,
    pub auto_draw: bool,
    pub renderer_state: RendererState,

    pub uninit_fields_are_zero: bool,
    pub uninit_args_are_zero: bool,

    pub potential_step_settings: PotentialStepSettings,

    pub fps: u32,
    pub frame_counter: u32,
    pub transition_kind: i32,
    pub transition_steps: i32,
    pub cursor_sprite: i32,
    pub cursor_sprite_frame: u32,
    pub score: i32,
    pub score_capt: gml::String,
    pub score_capt_d: bool,
    pub has_set_show_score: bool,
    pub lives: i32,
    pub lives_capt: gml::String,
    pub lives_capt_d: bool,
    pub health: Real,
    pub health_capt: gml::String,
    pub health_capt_d: bool,
    pub error_occurred: bool,
    pub error_last: gml::String,

    pub game_id: i32,
    pub program_directory: gml::String,
    pub included_files: Vec<IncludedFile>,
    pub gm_version: Version,
    pub clock: GameClock,

    pub clean_state: bool,

    scaling: Scaling,
    unscaled_width: u32,
    unscaled_height: u32,
    window_width: u32,
    window_height: u32,

    audio_state: AudioState,

    replay: Replay,
    screenshot: Box<[u8]>,
    zbuffer: Box<[f32]>,

    #[serde(skip)]
    ext: Option<SaveStateExt>,
}

impl SaveState {
    /// Creates a new SaveState from the given components.
    pub fn from(game: &Game, replay: Replay, renderer_state: RendererState, clean_state: bool) -> Self {
        let (window_width, window_height) = game.renderer.stored_size();
        let screenshot = game.renderer.stored_pixels();
        let zbuffer = game.renderer.stored_zbuffer();

        Self {
            compiler: (*game.compiler).clone(),
            rand: game.rand.clone(),
            input: game.input.clone(),
            assets: game.assets.clone(),
            event_holders: (*game.event_holders).clone(),
            custom_draw_objects: (*game.custom_draw_objects).clone(),
            background_colour: game.background_colour,
            textures: game.renderer.dump_dynamic_textures(),
            externals: game.externals.save_state(),
            surface_fix: game.surface_fix.clone(),
            view_current: game.view_current,
            last_instance_id: game.last_instance_id.clone(),
            last_tile_id: game.last_tile_id.clone(),
            particles: game.particles.clone(),
            room: game.room.clone(),
            stored_rooms: (*game.stored_rooms).clone(),
            room_order: game.room_order.clone(),
            user_transitions: game.user_transitions.clone(),
            globals: game.globals.clone(),
            globalvars: game.globalvars.clone(),
            game_start: game.game_start.clone(),
            stacks: game.stacks.clone(),
            queues: game.queues.clone(),
            lists: game.lists.clone(),
            maps: game.maps.clone(),
            priority_queues: game.priority_queues.clone(),
            grids: game.grids.clone(),
            ds_precision: game.ds_precision.clone(),
            draw_font_id: game.draw_font_id.clone(),
            draw_colour: game.draw_colour.clone(),
            draw_alpha: game.draw_alpha.clone(),
            draw_halign: game.draw_halign.clone(),
            draw_valign: game.draw_valign.clone(),
            surfaces: game.surfaces.clone(),
            surface_target: game.surface_target,
            models: game.models.clone(),
            model_matrix_stack: game.model_matrix_stack.clone(),
            auto_draw: game.auto_draw,
            renderer_state,
            uninit_fields_are_zero: game.uninit_fields_are_zero.clone(),
            uninit_args_are_zero: game.uninit_args_are_zero.clone(),
            potential_step_settings: game.potential_step_settings.clone(),
            fps: game.fps,
            frame_counter: game.frame_counter,
            transition_kind: game.transition_kind.clone(),
            transition_steps: game.transition_steps.clone(),
            cursor_sprite: game.cursor_sprite.clone(),
            cursor_sprite_frame: game.cursor_sprite_frame.clone(),
            score: game.score.clone(),
            score_capt: game.score_capt.clone(),
            score_capt_d: game.score_capt_d.clone(),
            has_set_show_score: game.has_set_show_score.clone(),
            lives: game.lives.clone(),
            lives_capt: game.lives_capt.clone(),
            lives_capt_d: game.lives_capt_d.clone(),
            health: game.health.clone(),
            health_capt: game.health_capt.clone(),
            health_capt_d: game.health_capt_d.clone(),
            error_occurred: game.error_occurred,
            error_last: game.error_last.clone(),
            game_id: game.game_id.clone(),
            program_directory: game.program_directory.clone(),
            included_files: (*game.included_files).clone(),
            gm_version: game.gm_version.clone(),
            clock: game.clock.clone(),
            scaling: game.scaling,
            unscaled_width: game.unscaled_width,
            unscaled_height: game.unscaled_height,
            window_width,
            window_height,
            audio_state: game.audio.state(),
            replay,
            screenshot,
            zbuffer,
            clean_state,
            ext: Some(SaveStateExt::from_game(game)),
        }
    }

    /// Loads this SaveState into the given Game struct, returning the Replay and RendererState it contained.
    pub fn load_into(mut self, game: &mut Game) -> (Replay, RendererState) {
        game.renderer.upload_dynamic_textures(&self.textures);

        game.renderer.set_stored(self.screenshot, self.zbuffer, self.window_width, self.window_height);

        if self.surface_target.is_some() {
            game.renderer.set_texture_rects(&self.renderer_state.texture_rects);
        }
        if let Some(surf) = self.surface_target.and_then(|id| self.surfaces.get(id)) {
            game.renderer.set_target(surf.atlas_ref);
        } else {
            game.renderer.reset_target();
        }

        game.externals.load_state(self.externals);

        game.surface_fix = self.surface_fix;

        for sprite in self.assets.sprites.iter_mut().flatten() {
            sprite.revision = crate::asset::sprite::next_sprite_revision();
        }

        game.compiler = Shared::new(self.compiler);
        game.rand = self.rand;
        game.input = self.input;
        game.assets = self.assets;
        game.sync_sprite_origins_to_renderer();
        game.event_holders = Shared::new(self.event_holders);
        game.custom_draw_objects = Shared::new(self.custom_draw_objects);
        game.background_colour = self.background_colour;
        game.last_instance_id = self.last_instance_id;
        game.last_tile_id = self.last_tile_id;
        game.view_current = self.view_current;
        game.particles = self.particles;
        game.room = self.room;
        game.stored_rooms = Shared::new(self.stored_rooms);
        game.room_order = self.room_order;
        game.user_transitions = self.user_transitions;
        game.globals = self.globals;
        game.globalvars = self.globalvars;
        game.game_start = self.game_start;
        game.stacks = self.stacks;
        game.queues = self.queues;
        game.lists = self.lists;
        game.maps = self.maps;
        game.priority_queues = self.priority_queues;
        game.grids = self.grids;
        game.ds_precision = self.ds_precision;
        game.draw_font_id = self.draw_font_id;
        game.draw_colour = self.draw_colour;
        game.draw_alpha = self.draw_alpha;
        game.draw_halign = self.draw_halign;
        game.draw_valign = self.draw_valign;
        game.surfaces = self.surfaces;
        game.surface_target = self.surface_target;
        game.models = self.models;
        game.model_matrix_stack = self.model_matrix_stack;
        game.auto_draw = self.auto_draw;
        game.uninit_fields_are_zero = self.uninit_fields_are_zero;
        game.uninit_args_are_zero = self.uninit_args_are_zero;
        game.potential_step_settings = self.potential_step_settings;
        game.fps = self.fps;
        game.frame_counter = self.frame_counter;
        game.transition_kind = self.transition_kind;
        game.transition_steps = self.transition_steps;
        game.cursor_sprite = self.cursor_sprite;
        game.cursor_sprite_frame = self.cursor_sprite_frame;
        game.score = self.score;
        game.score_capt = self.score_capt;
        game.score_capt_d = self.score_capt_d;
        game.has_set_show_score = self.has_set_show_score;
        game.lives = self.lives;
        game.lives_capt = self.lives_capt;
        game.lives_capt_d = self.lives_capt_d;
        game.health = self.health;
        game.health_capt = self.health_capt;
        game.health_capt_d = self.health_capt_d;
        game.error_occurred = self.error_occurred;
        game.error_last = self.error_last;
        game.game_id = self.game_id;
        let encoding = match self.gm_version {
            Version::GameMaker8_0 => encoding_rs::SHIFT_JIS,
            Version::GameMaker8_1 => encoding_rs::UTF_8,
        };
        let old_prog_dir_str = self.program_directory.decode(encoding).into_owned();
        game.program_directory = self.program_directory;
        game.included_files = Shared::new(self.included_files);
        game.gm_version = self.gm_version;
        game.clock = self.clock;
        game.audio.set_state(self.audio_state);
        if let Some(ext) = self.ext {
            game.audio.restore_ext_audio_snapshot(ext.ext_audio.into_snapshot());
            game.mpgrids = ext.mpgrids;
            game.vfs_files = Shared::new(rebase_vfs_files(ext.vfs_files, Path::new(&old_prog_dir_str)));
            game.open_ini = ext
                .open_ini
                .map(|(text, path)| (ini::Ini::load_from_str(&text).unwrap_or_default(), path));
            game.swap_creation_events = ext.swap_creation_events;
            game.window_caption = ext.window_caption;
            game.window_border = ext.window_border;
            game.window_cursor_gml = ext.window_cursor_gml;
            game.keyboard_lastchar = ext.keyboard_lastchar;
            game.keyboard_string = ext.keyboard_string;
        } else {
            game.vfs_files = Shared::new(HashMap::new());
        }
        game.scaling = self.scaling;
        game.unscaled_width = self.unscaled_width;
        game.unscaled_height = self.unscaled_height;
        (self.replay, self.renderer_state)
    }

    /// Consumes this SaveState and returns just its Replay component.
    pub fn into_replay(self) -> Replay {
        self.replay
    }

    pub fn replay(&self) -> &Replay {
        &self.replay
    }

    /// Legacy files already contain these identifiers. Never use program_directory as
    /// identity: users may legitimately move the game. Built-in script, object, and room
    /// IDs/names are immutable in GM8 and distinguish fangames built from the same template
    /// game ID; trailing runtime-added `__newobject{id}` / `__newroom{id}` slots are ignored.
    pub fn validate_game(&self, game: &Game) -> Result<(), String> {
        let scripts_ok = asset_names_match(&self.assets.scripts, &game.assets.scripts, |s| &s.name);
        let objects_ok = asset_names_match(
            builtin_asset_slice(&self.assets.objects, |o| &o.name, b"__newobject"),
            builtin_asset_slice(&game.assets.objects, |o| &o.name, b"__newobject"),
            |o| &o.name,
        );
        let rooms_ok = asset_names_match(
            builtin_asset_slice(&self.assets.rooms, |r| &r.name, b"__newroom"),
            builtin_asset_slice(&game.assets.rooms, |r| &r.name, b"__newroom"),
            |r| &r.name,
        );
        if self.game_id != game.game_id || !scripts_ok || !objects_ok || !rooms_ok {
            return Err(format!("Savestate belongs to a different game or game version (saved in {}). Select the original game executable or use a separate TAS project. No state was loaded.",
                self.program_directory.decode(game.encoding)));
        }
        Ok(())
    }

    pub fn from_file_for_game(path: &PathBuf, buffer: &mut Buffer, game: &Game) -> Result<Self, ReadError> {
        let state = Self::from_file(path, buffer)?;
        state.validate_game(game).map_err(|s| ReadError::IOErr(io::Error::new(io::ErrorKind::InvalidData,s)))?;
        Ok(state)
    }

    pub fn room_id(&self) -> i32 {
        self.room.id
    }

    pub fn screenshot_data(&self) -> (&[u8], u32, u32) {
        (&self.screenshot, self.window_width, self.window_height)
    }

    /// Loads a SaveState from a file. The format will always match the one used by `save_to_file()`.
    pub fn from_file(path: &PathBuf, buffer: &mut Buffer) -> Result<Self, ReadError> {
        let file = File::open(path).map_err(ReadError::IOErr)?;
        packed_file::read_block(file, &mut buffer.lz4_buf, &mut buffer.bin_buf, packed_file::SAVESTATE_LIMIT)
            .map_err(|e| match e {
                packed_file::ReadError::Io(e) => ReadError::IOErr(e),
                packed_file::ReadError::Lz4(e) => ReadError::DecompressErr(e),
            })?;
        let mut cursor = io::Cursor::new(buffer.bin_buf.as_slice());
        let mut state: SaveState = bincode::deserialize_from(&mut cursor).map_err(ReadError::DeserializeErr)?;
        let tail = &buffer.bin_buf[cursor.position() as usize..];
        if let Some(ext_bytes) = tail.strip_prefix(SAVESTATE_EXT_MAGIC) {
            state.ext = Some(bincode::deserialize(ext_bytes).map_err(ReadError::DeserializeErr)?);
        }
        Ok(state)
    }

    /// Saves a SaveState to a file. The SaveState object is formatted with Serde/bincode and compressed with lz4.
    /// A Buffer object is needed for the lz4 compression. Ideally, the same buffer should be re-used on each call.
    pub fn save_to_file(&self, path: &PathBuf, buffer: &mut Buffer) -> Result<(), WriteError> {
        buffer.bin_buf.clear();
        buffer.lz4_buf.clear();
        bincode::serialize_into(&mut buffer.bin_buf, self).map_err(WriteError::SerializeErr)?;
        if let Some(ext) = &self.ext {
            buffer.bin_buf.extend_from_slice(SAVESTATE_EXT_MAGIC);
            bincode::serialize_into(&mut buffer.bin_buf, ext).map_err(WriteError::SerializeErr)?;
        }
        packed_file::check_size(buffer.bin_buf.len() as u64, packed_file::SAVESTATE_LIMIT)
            .map_err(WriteError::IOErr)?;
        lz4::compress_to_vec(buffer.bin_buf.as_slice(), buffer.lz4_buf.as_mut(), lz4::ACC_LEVEL_DEFAULT)
            .map_err(WriteError::CompressErr)?;

        super::recording::project_config_store::replace_with(path, |f| {
            f.write_u64::<LE>(buffer.bin_buf.len() as u64)?;
            f.write_all(buffer.lz4_buf.as_slice())?;
            f.flush()
        }).map_err(WriteError::IOErr)
    }
}

fn builtin_asset_slice<'a, T: Clone>(
    list: &'a [Option<Shared<T>>],
    name: fn(&T) -> &gml::String,
    dynamic_prefix: &[u8],
) -> &'a [Option<Shared<T>>] {
    let mut end = list.len();
    while end > 0 {
        let idx = end - 1;
        let is_dynamic = list[idx].as_deref().is_some_and(|item| {
            let bytes: &[u8] = name(item).as_ref();
            bytes
                .strip_prefix(dynamic_prefix)
                .is_some_and(|suffix| suffix == idx.to_string().as_bytes())
        });
        if is_dynamic {
            end = idx;
        } else {
            break;
        }
    }
    &list[..end]
}

fn asset_names_match<T: Clone>(
    a: &[Option<Shared<T>>],
    b: &[Option<Shared<T>>],
    name: fn(&T) -> &gml::String,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.as_deref().map(name) == y.as_deref().map(name))
}

pub struct Buffer {
    bin_buf: Vec<u8>,
    lz4_buf: Vec<u8>,
}

impl Buffer {
    pub fn new() -> Self {
        Self { bin_buf: Vec::new(), lz4_buf: Vec::new() }
    }
}

#[derive(Debug)]
pub enum ReadError {
    IOErr(io::Error),
    DecompressErr(lzzzz::Error),
    DeserializeErr(Box<bincode::ErrorKind>),
}

#[derive(Debug)]
pub enum WriteError {
    IOErr(io::Error),
    CompressErr(lzzzz::Error),
    SerializeErr(Box<bincode::ErrorKind>),
}

/// Lightweight in-memory snapshot for fast speculative TAS lookahead & solvers.
/// Skips GPU framebuffer readbacks (`stored_pixels` / `stored_zbuffer`), `Replay` cloning,
/// and deep-clones of unchanged immutable/CoW structures via `Shared<T>` + versioned textures.
pub struct SimSnapshot {
    compiler: Shared<Compiler>,
    rand: Random,
    input: Input,
    assets: Assets,
    event_holders: Shared<[IndexMap<u32, Rc<RefCell<Vec<ID>>>>; 12]>,
    custom_draw_objects: Shared<HashSet<ID>>,
    background_colour: Colour,
    dynamic_texture_id: u64,
    textures: DynamicTextureSnapshot,
    externals: external::ExternalState,
    surface_fix: bool,
    view_current: usize,
    last_instance_id: ID,
    last_tile_id: ID,
    particles: particle::Manager,
    room: RoomState,
    stored_rooms: Shared<Vec<RoomState>>,
    room_order: Box<[i32]>,
    user_transitions: HashMap<i32, UserTransition>,
    globals: DummyFieldHolder,
    globalvars: HashSet<usize>,
    game_start: bool,
    stacks: HandleList<ds::Stack>,
    queues: HandleList<ds::Queue>,
    lists: HandleList<ds::List>,
    maps: HandleList<ds::Map>,
    priority_queues: HandleList<ds::Priority>,
    grids: HandleList<ds::Grid>,
    mpgrids: HandleList<MpGrid>,
    ds_precision: Real,
    draw_font_id: ID,
    draw_colour: Colour,
    draw_alpha: Real,
    draw_halign: draw::Halign,
    draw_valign: draw::Valign,
    surfaces: HandleList<Surface>,
    surface_target: Option<i32>,
    models: HandleList<Model>,
    model_matrix_stack: Vec<[f32; 16]>,
    auto_draw: bool,
    renderer_state: RendererState,
    uninit_fields_are_zero: bool,
    uninit_args_are_zero: bool,
    swap_creation_events: bool,
    potential_step_settings: PotentialStepSettings,
    fps: u32,
    frame_counter: u32,
    transition_kind: i32,
    transition_steps: i32,
    cursor_sprite: i32,
    cursor_sprite_frame: u32,
    score: i32,
    score_capt: gml::String,
    score_capt_d: bool,
    has_set_show_score: bool,
    lives: i32,
    lives_capt: gml::String,
    lives_capt_d: bool,
    health: Real,
    health_capt: gml::String,
    health_capt_d: bool,
    error_occurred: bool,
    error_last: gml::String,
    game_id: i32,
    program_directory: gml::String,
    included_files: Shared<Vec<IncludedFile>>,
    gm_version: Version,
    clock: GameClock,
    scaling: Scaling,
    unscaled_width: u32,
    unscaled_height: u32,
    audio_state: AudioState,
    audio_global_volume_bits: u32,
    ext_audio_state: ExtAudioSnapshot,
    open_ini: Option<(ini::Ini, gml::String)>,
    stored_events: VecDeque<ReplayEvent>,
    replay_consume_events: bool,
    window_border: bool,
    window_caption: String,
    window_cursor_gml: i32,
    window_inner_size: (u32, u32),
    window_offset_spoof: (i32, i32),
    window_sizeable: bool,
    close_requested: bool,
    keyboard_lastchar: gml::String,
    keyboard_string: gml::String,
    occupied_text: [bool; 32],
    occupied_bin: [bool; 32],
    vfs_files: Shared<HashMap<PathBuf, Option<Vec<u8>>>>,
}

impl SimSnapshot {
    pub fn capture(game: &mut Game, renderer_state: RendererState) -> Self {
        let mut occupied_text = [false; 32];
        for (i, slot) in occupied_text.iter_mut().enumerate() {
            *slot = game.text_files.get(i as i32).is_some();
        }
        let mut occupied_bin = [false; 32];
        for (i, slot) in occupied_bin.iter_mut().enumerate() {
            *slot = game.binary_files.get(i as i32).is_some();
        }
        let (dynamic_texture_id, textures) = game.renderer.dump_dynamic_textures_shared();

        Self {
            compiler: game.compiler.clone(),
            rand: game.rand.clone(),
            input: game.input.clone(),
            assets: game.assets.clone(),
            event_holders: game.event_holders.clone(),
            custom_draw_objects: game.custom_draw_objects.clone(),
            background_colour: game.background_colour,
            dynamic_texture_id,
            textures,
            externals: game.externals.save_state(),
            surface_fix: game.surface_fix,
            view_current: game.view_current,
            last_instance_id: game.last_instance_id,
            last_tile_id: game.last_tile_id,
            particles: game.particles.clone(),
            room: game.room.clone(),
            stored_rooms: game.stored_rooms.clone(),
            room_order: game.room_order.clone(),
            user_transitions: game.user_transitions.clone(),
            globals: game.globals.clone(),
            globalvars: game.globalvars.clone(),
            game_start: game.game_start,
            stacks: game.stacks.clone(),
            queues: game.queues.clone(),
            lists: game.lists.clone(),
            maps: game.maps.clone(),
            priority_queues: game.priority_queues.clone(),
            grids: game.grids.clone(),
            mpgrids: game.mpgrids.clone(),
            ds_precision: game.ds_precision,
            draw_font_id: game.draw_font_id,
            draw_colour: game.draw_colour,
            draw_alpha: game.draw_alpha,
            draw_halign: game.draw_halign,
            draw_valign: game.draw_valign,
            surfaces: game.surfaces.clone(),
            surface_target: game.surface_target,
            models: game.models.clone(),
            model_matrix_stack: game.model_matrix_stack.clone(),
            auto_draw: game.auto_draw,
            renderer_state,
            uninit_fields_are_zero: game.uninit_fields_are_zero,
            uninit_args_are_zero: game.uninit_args_are_zero,
            swap_creation_events: game.swap_creation_events,
            potential_step_settings: game.potential_step_settings,
            fps: game.fps,
            frame_counter: game.frame_counter,
            transition_kind: game.transition_kind,
            transition_steps: game.transition_steps,
            cursor_sprite: game.cursor_sprite,
            cursor_sprite_frame: game.cursor_sprite_frame,
            score: game.score,
            score_capt: game.score_capt.clone(),
            score_capt_d: game.score_capt_d,
            has_set_show_score: game.has_set_show_score,
            lives: game.lives,
            lives_capt: game.lives_capt.clone(),
            lives_capt_d: game.lives_capt_d,
            health: game.health,
            health_capt: game.health_capt.clone(),
            health_capt_d: game.health_capt_d,
            error_occurred: game.error_occurred,
            error_last: game.error_last.clone(),
            game_id: game.game_id,
            program_directory: game.program_directory.clone(),
            included_files: game.included_files.clone(),
            gm_version: game.gm_version,
            clock: game.clock.clone(),
            scaling: game.scaling,
            unscaled_width: game.unscaled_width,
            unscaled_height: game.unscaled_height,
            audio_state: game.audio.state(),
            audio_global_volume_bits: game.audio.global_volume_bits(),
            ext_audio_state: game.audio.ext_audio_snapshot(),
            open_ini: game.open_ini.clone(),
            stored_events: game.stored_events.clone(),
            replay_consume_events: game.replay_consume_events,
            window_border: game.window_border,
            window_caption: game.window_caption.clone(),
            window_cursor_gml: game.window_cursor_gml,
            window_inner_size: game.window_inner_size,
            window_offset_spoof: game.window_offset_spoof,
            window_sizeable: game.window_sizeable,
            close_requested: game.close_requested,
            keyboard_lastchar: game.keyboard_lastchar.clone(),
            keyboard_string: game.keyboard_string.clone(),
            occupied_text,
            occupied_bin,
            vfs_files: game.vfs_files.clone(),
        }
    }

    pub fn renderer_state(&self) -> &RendererState {
        &self.renderer_state
    }

    pub fn restore(&self, game: &mut Game) -> RendererState {
        game.renderer
            .upload_dynamic_textures_if_changed(self.dynamic_texture_id, &self.textures);
        game.renderer.set_state(&self.renderer_state);
        if let Some(surf) = self.surface_target.and_then(|id| self.surfaces.get(id)) {
            game.renderer.set_target(surf.atlas_ref);
        } else {
            game.renderer.reset_target();
        }

        for i in 0..32 {
            if !self.occupied_text[i] {
                let _ = game.text_files.remove(i as i32);
            }
            if !self.occupied_bin[i] {
                let _ = game.binary_files.remove(i as i32);
            }
        }
        // Restoring the renderer above already retired the abandoned branch's
        // dynamic textures. The old surface handles can refer to an AtlasRef
        // now owned by a different resource in the checkpoint. Do not delete
        // or reset a target through those stale handles; the saved surface
        // table and target replace them below.

        game.externals.restore_state_if_changed(&self.externals);
        game.surface_fix = self.surface_fix;
        game.compiler = self.compiler.clone();
        game.rand = self.rand.clone();
        game.input = self.input.clone();
        let sprites_changed = !Shared::ptr_eq(&game.assets.sprites, &self.assets.sprites);
        game.assets = self.assets.clone();
        if sprites_changed {
            game.sync_sprite_origins_to_renderer();
        }
        game.event_holders = self.event_holders.clone();
        game.custom_draw_objects = self.custom_draw_objects.clone();
        game.background_colour = self.background_colour;
        game.last_instance_id = self.last_instance_id;
        game.last_tile_id = self.last_tile_id;
        game.view_current = self.view_current;
        game.particles = self.particles.clone();
        game.room = self.room.clone();
        game.stored_rooms = self.stored_rooms.clone();
        game.room_order = self.room_order.clone();
        game.scene_change = None;
        game.user_transitions = self.user_transitions.clone();
        game.globals = self.globals.clone();
        game.globalvars = self.globalvars.clone();
        game.game_start = self.game_start;
        game.stacks = self.stacks.clone();
        game.queues = self.queues.clone();
        game.lists = self.lists.clone();
        game.maps = self.maps.clone();
        game.priority_queues = self.priority_queues.clone();
        game.grids = self.grids.clone();
        game.mpgrids = self.mpgrids.clone();
        game.ds_precision = self.ds_precision;
        game.draw_font_id = self.draw_font_id;
        game.draw_colour = self.draw_colour;
        game.draw_alpha = self.draw_alpha;
        game.draw_halign = self.draw_halign;
        game.draw_valign = self.draw_valign;
        game.surfaces = self.surfaces.clone();
        game.surface_target = self.surface_target;
        game.models = self.models.clone();
        game.model_matrix_stack = self.model_matrix_stack.clone();
        game.auto_draw = self.auto_draw;
        game.uninit_fields_are_zero = self.uninit_fields_are_zero;
        game.uninit_args_are_zero = self.uninit_args_are_zero;
        game.swap_creation_events = self.swap_creation_events;
        game.potential_step_settings = self.potential_step_settings;
        game.fps = self.fps;
        game.frame_counter = self.frame_counter;
        game.transition_kind = self.transition_kind;
        game.transition_steps = self.transition_steps;
        game.cursor_sprite = self.cursor_sprite;
        game.cursor_sprite_frame = self.cursor_sprite_frame;
        game.score = self.score;
        game.score_capt = self.score_capt.clone();
        game.score_capt_d = self.score_capt_d;
        game.has_set_show_score = self.has_set_show_score;
        game.lives = self.lives;
        game.lives_capt = self.lives_capt.clone();
        game.lives_capt_d = self.lives_capt_d;
        game.health = self.health;
        game.health_capt = self.health_capt.clone();
        game.health_capt_d = self.health_capt_d;
        game.error_occurred = self.error_occurred;
        game.error_last = self.error_last.clone();
        game.game_id = self.game_id;
        game.program_directory = self.program_directory.clone();
        game.included_files = self.included_files.clone();
        game.gm_version = self.gm_version;
        game.clock = self.clock.clone();
        game.audio.set_state(self.audio_state.clone());
        game.audio.set_global_volume_bits(self.audio_global_volume_bits);
        game.audio.restore_ext_audio_snapshot(self.ext_audio_state.clone());
        game.scaling = self.scaling;
        game.unscaled_width = self.unscaled_width;
        game.unscaled_height = self.unscaled_height;
        game.open_ini = self.open_ini.clone();
        game.stored_events = self.stored_events.clone();
        game.replay_consume_events = self.replay_consume_events;
        game.vfs_files = self.vfs_files.clone();
        game.speculative_sim = false;
        game.window_border = self.window_border;
        game.window_caption = self.window_caption.clone();
        game.window_cursor_gml = self.window_cursor_gml;
        game.window_inner_size = self.window_inner_size;
        game.window_offset_spoof = self.window_offset_spoof;
        game.window_sizeable = self.window_sizeable;
        game.close_requested = self.close_requested;
        game.keyboard_lastchar = self.keyboard_lastchar.clone();
        game.keyboard_string = self.keyboard_string.clone();

        self.renderer_state.clone()
    }

    pub fn compress(&self) -> CompressedSimSnapshot {
        let payload = SimMutablePayload {
            rand: self.rand.clone(),
            input: self.input.clone(),
            background_colour: self.background_colour,
            externals: self.externals.clone(),
            surface_fix: self.surface_fix,
            view_current: self.view_current,
            last_instance_id: self.last_instance_id,
            last_tile_id: self.last_tile_id,
            particles: self.particles.clone(),
            room: self.room.clone(),
            room_order: self.room_order.clone(),
            user_transitions: self.user_transitions.clone(),
            globals: self.globals.clone(),
            globalvars: self.globalvars.clone(),
            game_start: self.game_start,
            stacks: self.stacks.clone(),
            queues: self.queues.clone(),
            lists: self.lists.clone(),
            maps: self.maps.clone(),
            priority_queues: self.priority_queues.clone(),
            grids: self.grids.clone(),
            mpgrids: self.mpgrids.clone(),
            ds_precision: self.ds_precision,
            draw_font_id: self.draw_font_id,
            draw_colour: self.draw_colour,
            draw_alpha: self.draw_alpha,
            draw_halign: self.draw_halign,
            draw_valign: self.draw_valign,
            surfaces: self.surfaces.clone(),
            surface_target: self.surface_target,
            models: self.models.clone(),
            model_matrix_stack: self.model_matrix_stack.clone(),
            auto_draw: self.auto_draw,
            uninit_fields_are_zero: self.uninit_fields_are_zero,
            uninit_args_are_zero: self.uninit_args_are_zero,
            swap_creation_events: self.swap_creation_events,
            potential_step_settings: self.potential_step_settings,
            fps: self.fps,
            frame_counter: self.frame_counter,
            transition_kind: self.transition_kind,
            transition_steps: self.transition_steps,
            cursor_sprite: self.cursor_sprite,
            cursor_sprite_frame: self.cursor_sprite_frame,
            score: self.score,
            score_capt: self.score_capt.clone(),
            score_capt_d: self.score_capt_d,
            has_set_show_score: self.has_set_show_score,
            lives: self.lives,
            lives_capt: self.lives_capt.clone(),
            lives_capt_d: self.lives_capt_d,
            health: self.health,
            health_capt: self.health_capt.clone(),
            health_capt_d: self.health_capt_d,
            error_occurred: self.error_occurred,
            error_last: self.error_last.clone(),
            game_id: self.game_id,
            program_directory: self.program_directory.clone(),
            gm_version: self.gm_version,
            clock: self.clock.clone(),
            scaling: self.scaling,
            unscaled_width: self.unscaled_width,
            unscaled_height: self.unscaled_height,
            audio_state: self.audio_state.clone(),
            audio_global_volume_bits: self.audio_global_volume_bits,
            stored_events: self.stored_events.clone(),
            replay_consume_events: self.replay_consume_events,
            window_border: self.window_border,
            window_caption: self.window_caption.clone(),
            window_cursor_gml: self.window_cursor_gml,
            window_inner_size: self.window_inner_size,
            window_offset_spoof: self.window_offset_spoof,
            window_sizeable: self.window_sizeable,
            close_requested: self.close_requested,
            keyboard_lastchar: self.keyboard_lastchar.clone(),
            keyboard_string: self.keyboard_string.clone(),
            occupied_text: self.occupied_text,
            occupied_bin: self.occupied_bin,
        };
        let bin_buf = bincode::serialize(&payload).expect("serialize SimMutablePayload");
        let raw_len = bin_buf.len();
        let mut lz4_buf = Vec::new();
        lz4::compress_to_vec(&bin_buf, &mut lz4_buf, lz4::ACC_LEVEL_DEFAULT).expect("lz4 compress SimSnapshot");

        CompressedSimSnapshot {
            compiler: self.compiler.clone(),
            assets: self.assets.clone(),
            event_holders: self.event_holders.clone(),
            custom_draw_objects: self.custom_draw_objects.clone(),
            dynamic_texture_id: self.dynamic_texture_id,
            textures: self.textures.clone(),
            stored_rooms: self.stored_rooms.clone(),
            included_files: self.included_files.clone(),
            renderer_state: self.renderer_state.clone(),
            ext_audio_state: self.ext_audio_state.clone(),
            open_ini: self.open_ini.clone(),
            vfs_files: self.vfs_files.clone(),
            lz4_payload: lz4_buf.into_boxed_slice(),
            raw_len,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SimMutablePayload {
    rand: Random,
    input: Input,
    background_colour: Colour,
    externals: external::ExternalState,
    surface_fix: bool,
    view_current: usize,
    last_instance_id: ID,
    last_tile_id: ID,
    particles: particle::Manager,
    room: RoomState,
    room_order: Box<[i32]>,
    user_transitions: HashMap<i32, UserTransition>,
    globals: DummyFieldHolder,
    globalvars: HashSet<usize>,
    game_start: bool,
    stacks: HandleList<ds::Stack>,
    queues: HandleList<ds::Queue>,
    lists: HandleList<ds::List>,
    maps: HandleList<ds::Map>,
    priority_queues: HandleList<ds::Priority>,
    grids: HandleList<ds::Grid>,
    mpgrids: HandleList<MpGrid>,
    ds_precision: Real,
    draw_font_id: ID,
    draw_colour: Colour,
    draw_alpha: Real,
    draw_halign: draw::Halign,
    draw_valign: draw::Valign,
    surfaces: HandleList<Surface>,
    surface_target: Option<i32>,
    models: HandleList<Model>,
    model_matrix_stack: Vec<[f32; 16]>,
    auto_draw: bool,
    uninit_fields_are_zero: bool,
    uninit_args_are_zero: bool,
    swap_creation_events: bool,
    potential_step_settings: PotentialStepSettings,
    fps: u32,
    frame_counter: u32,
    transition_kind: i32,
    transition_steps: i32,
    cursor_sprite: i32,
    cursor_sprite_frame: u32,
    score: i32,
    score_capt: gml::String,
    score_capt_d: bool,
    has_set_show_score: bool,
    lives: i32,
    lives_capt: gml::String,
    lives_capt_d: bool,
    health: Real,
    health_capt: gml::String,
    health_capt_d: bool,
    error_occurred: bool,
    error_last: gml::String,
    game_id: i32,
    program_directory: gml::String,
    gm_version: Version,
    clock: GameClock,
    scaling: Scaling,
    unscaled_width: u32,
    unscaled_height: u32,
    audio_state: AudioState,
    audio_global_volume_bits: u32,
    stored_events: VecDeque<ReplayEvent>,
    replay_consume_events: bool,
    window_border: bool,
    window_caption: String,
    window_cursor_gml: i32,
    window_inner_size: (u32, u32),
    window_offset_spoof: (i32, i32),
    window_sizeable: bool,
    close_requested: bool,
    keyboard_lastchar: gml::String,
    keyboard_string: gml::String,
    occupied_text: [bool; 32],
    occupied_bin: [bool; 32],
}

/// In-memory LZ4-compressed `SimSnapshot` with zero-copy shared handles for heavy immutable assets.
#[derive(Clone)]
pub struct CompressedSimSnapshot {
    compiler: Shared<Compiler>,
    assets: Assets,
    event_holders: Shared<[IndexMap<u32, Rc<RefCell<Vec<ID>>>>; 12]>,
    custom_draw_objects: Shared<HashSet<ID>>,
    dynamic_texture_id: u64,
    textures: DynamicTextureSnapshot,
    stored_rooms: Shared<Vec<RoomState>>,
    included_files: Shared<Vec<IncludedFile>>,
    renderer_state: RendererState,
    ext_audio_state: ExtAudioSnapshot,
    open_ini: Option<(ini::Ini, gml::String)>,
    vfs_files: Shared<HashMap<PathBuf, Option<Vec<u8>>>>,
    lz4_payload: Box<[u8]>,
    raw_len: usize,
}

impl CompressedSimSnapshot {
    pub fn compressed_bytes(&self) -> usize {
        self.lz4_payload.len()
    }

    pub fn raw_bytes(&self) -> usize {
        self.raw_len
    }

    pub fn decompress(&self) -> SimSnapshot {
        let mut bin_buf = vec![0u8; self.raw_len];
        let decomp_len = lz4::decompress(&self.lz4_payload, &mut bin_buf).expect("lz4 decompress SimSnapshot");
        bin_buf.truncate(decomp_len);
        let p: SimMutablePayload = bincode::deserialize(&bin_buf).expect("deserialize SimMutablePayload");
        SimSnapshot {
            compiler: self.compiler.clone(),
            rand: p.rand,
            input: p.input,
            assets: self.assets.clone(),
            event_holders: self.event_holders.clone(),
            custom_draw_objects: self.custom_draw_objects.clone(),
            background_colour: p.background_colour,
            dynamic_texture_id: self.dynamic_texture_id,
            textures: self.textures.clone(),
            externals: p.externals,
            surface_fix: p.surface_fix,
            view_current: p.view_current,
            last_instance_id: p.last_instance_id,
            last_tile_id: p.last_tile_id,
            particles: p.particles,
            room: p.room,
            stored_rooms: self.stored_rooms.clone(),
            room_order: p.room_order,
            user_transitions: p.user_transitions,
            globals: p.globals,
            globalvars: p.globalvars,
            game_start: p.game_start,
            stacks: p.stacks,
            queues: p.queues,
            lists: p.lists,
            maps: p.maps,
            priority_queues: p.priority_queues,
            grids: p.grids,
            mpgrids: p.mpgrids,
            ds_precision: p.ds_precision,
            draw_font_id: p.draw_font_id,
            draw_colour: p.draw_colour,
            draw_alpha: p.draw_alpha,
            draw_halign: p.draw_halign,
            draw_valign: p.draw_valign,
            surfaces: p.surfaces,
            surface_target: p.surface_target,
            models: p.models,
            model_matrix_stack: p.model_matrix_stack,
            auto_draw: p.auto_draw,
            renderer_state: self.renderer_state.clone(),
            uninit_fields_are_zero: p.uninit_fields_are_zero,
            uninit_args_are_zero: p.uninit_args_are_zero,
            swap_creation_events: p.swap_creation_events,
            potential_step_settings: p.potential_step_settings,
            fps: p.fps,
            frame_counter: p.frame_counter,
            transition_kind: p.transition_kind,
            transition_steps: p.transition_steps,
            cursor_sprite: p.cursor_sprite,
            cursor_sprite_frame: p.cursor_sprite_frame,
            score: p.score,
            score_capt: p.score_capt,
            score_capt_d: p.score_capt_d,
            has_set_show_score: p.has_set_show_score,
            lives: p.lives,
            lives_capt: p.lives_capt,
            lives_capt_d: p.lives_capt_d,
            health: p.health,
            health_capt: p.health_capt,
            health_capt_d: p.health_capt_d,
            error_occurred: p.error_occurred,
            error_last: p.error_last,
            game_id: p.game_id,
            program_directory: p.program_directory,
            included_files: self.included_files.clone(),
            gm_version: p.gm_version,
            clock: p.clock,
            scaling: p.scaling,
            unscaled_width: p.unscaled_width,
            unscaled_height: p.unscaled_height,
            audio_state: p.audio_state,
            audio_global_volume_bits: p.audio_global_volume_bits,
            ext_audio_state: self.ext_audio_state.clone(),
            open_ini: self.open_ini.clone(),
            stored_events: p.stored_events,
            replay_consume_events: p.replay_consume_events,
            window_border: p.window_border,
            window_caption: p.window_caption,
            window_cursor_gml: p.window_cursor_gml,
            window_inner_size: p.window_inner_size,
            window_offset_spoof: p.window_offset_spoof,
            window_sizeable: p.window_sizeable,
            close_requested: p.close_requested,
            keyboard_lastchar: p.keyboard_lastchar,
            keyboard_string: p.keyboard_string,
            occupied_text: p.occupied_text,
            occupied_bin: p.occupied_bin,
            vfs_files: self.vfs_files.clone(),
        }
    }

    pub fn restore(&self, game: &mut Game) -> RendererState {
        self.decompress().restore(game)
    }
}

/// In-memory LZ4-compressed `SaveState` used to keep full fallback checkpoints lightweight.
#[derive(Clone)]
pub struct CompressedSaveState {
    lz4_data: Box<[u8]>,
    raw_len: usize,
}

impl CompressedSaveState {
    pub fn compress(state: &SaveState) -> Self {
        let mut bin_buf = Vec::new();
        bincode::serialize_into(&mut bin_buf, state).expect("serialize SaveState");
        if let Some(ext) = &state.ext {
            bin_buf.extend_from_slice(SAVESTATE_EXT_MAGIC);
            bincode::serialize_into(&mut bin_buf, ext).expect("serialize SaveStateExt");
        }
        let raw_len = bin_buf.len();
        let mut lz4_buf = Vec::new();
        lz4::compress_to_vec(&bin_buf, &mut lz4_buf, lz4::ACC_LEVEL_DEFAULT).expect("lz4 compress SaveState");
        Self { lz4_data: lz4_buf.into_boxed_slice(), raw_len }
    }

    pub fn decompress(&self) -> SaveState {
        let mut bin_buf = vec![0u8; self.raw_len];
        let decomp_len = lz4::decompress(&self.lz4_data, &mut bin_buf).expect("lz4 decompress SaveState");
        bin_buf.truncate(decomp_len);
        let mut cursor = io::Cursor::new(bin_buf.as_slice());
        let mut state: SaveState = bincode::deserialize_from(&mut cursor).expect("deserialize SaveState");
        let pos = cursor.position() as usize;
        if let Some(ext_bytes) = bin_buf[pos..].strip_prefix(SAVESTATE_EXT_MAGIC) {
            state.ext = bincode::deserialize(ext_bytes).ok();
        }
        state
    }

    pub fn compressed_bytes(&self) -> usize {
        self.lz4_data.len()
    }
}

/// Ultra-lightweight in-memory snapshot dedicated to headless shortcut solver branches.
/// Skips OpenGL texture uploads, audio/ext_audio snapshots, external DLL state, and static room tiles/backgrounds.
pub struct FastSearchSnapshot {
    compiler: Shared<Compiler>,
    rand: Random,
    input: Input,
    assets: Assets,
    event_holders: Shared<[IndexMap<u32, Rc<RefCell<Vec<ID>>>>; 12]>,
    custom_draw_objects: Shared<HashSet<ID>>,
    last_instance_id: ID,
    view_current: usize,
    particles: particle::Manager,
    instance_list: InstanceList,
    room_id: i32,
    room_width: i32,
    room_height: i32,
    room_speed: u32,
    views_enabled: bool,
    views: Vec<View>,
    room_persistent: bool,
    stored_rooms: Shared<Vec<RoomState>>,
    globals: DummyFieldHolder,
    globalvars: HashSet<usize>,
    game_start: bool,
    stacks: HandleList<ds::Stack>,
    queues: HandleList<ds::Queue>,
    lists: HandleList<ds::List>,
    maps: HandleList<ds::Map>,
    priority_queues: HandleList<ds::Priority>,
    grids: HandleList<ds::Grid>,
    mpgrids: HandleList<MpGrid>,
    ds_precision: Real,
    potential_step_settings: PotentialStepSettings,
    fps: u32,
    frame_counter: u32,
    score: i32,
    lives: i32,
    health: Real,
    clock: GameClock,
    occupied_text: [bool; 32],
    occupied_bin: [bool; 32],
    occupied_surfaces: Vec<i32>,
    vfs_files: Shared<HashMap<PathBuf, Option<Vec<u8>>>>,
}

impl FastSearchSnapshot {
    pub fn capture(game: &Game) -> Self {
        let mut occupied_text = [false; 32];
        for (i, slot) in occupied_text.iter_mut().enumerate() {
            *slot = game.text_files.get(i as i32).is_some();
        }
        let mut occupied_bin = [false; 32];
        for (i, slot) in occupied_bin.iter_mut().enumerate() {
            *slot = game.binary_files.get(i as i32).is_some();
        }
        Self {
            compiler: game.compiler.clone(),
            rand: game.rand.clone(),
            input: game.input.clone(),
            assets: game.assets.clone(),
            event_holders: game.event_holders.clone(),
            custom_draw_objects: game.custom_draw_objects.clone(),
            last_instance_id: game.last_instance_id,
            view_current: game.view_current,
            particles: game.particles.clone(),
            instance_list: game.room.instance_list.clone_compact(),
            room_id: game.room.id,
            room_width: game.room.width,
            room_height: game.room.height,
            room_speed: game.room.speed,
            views_enabled: game.room.views_enabled,
            views: game.room.views.clone(),
            room_persistent: game.room.persistent,
            stored_rooms: game.stored_rooms.clone(),
            globals: game.globals.clone(),
            globalvars: game.globalvars.clone(),
            game_start: game.game_start,
            stacks: game.stacks.clone(),
            queues: game.queues.clone(),
            lists: game.lists.clone(),
            maps: game.maps.clone(),
            priority_queues: game.priority_queues.clone(),
            grids: game.grids.clone(),
            mpgrids: game.mpgrids.clone(),
            ds_precision: game.ds_precision,
            potential_step_settings: game.potential_step_settings,
            fps: game.fps,
            frame_counter: game.frame_counter,
            score: game.score,
            lives: game.lives,
            health: game.health,
            clock: game.clock.clone(),
            occupied_text,
            occupied_bin,
            occupied_surfaces: game.surfaces.occupied_ids(),
            vfs_files: game.vfs_files.clone(),
        }
    }

    pub fn approx_bytes(&self) -> usize {
        let ds_slots = self.stacks.len()
            + self.queues.len()
            + self.lists.len()
            + self.maps.len()
            + self.priority_queues.len()
            + self.grids.len()
            + self.mpgrids.len();
        let bytes = std::mem::size_of::<Self>()
            + self.instance_list.approx_bytes()
            + (self.globals.fields.capacity() + self.globals.vars.capacity()) * 64
            + self.globalvars.capacity() * std::mem::size_of::<usize>()
            + self.views.capacity() * std::mem::size_of::<View>()
            + ds_slots * 512;
        bytes.max(64 * 1024)
    }

    pub fn restore(&self, game: &mut Game) {
        for i in 0..32 {
            if !self.occupied_text[i] {
                let _ = game.text_files.remove(i as i32);
            }
            if !self.occupied_bin[i] {
                let _ = game.binary_files.remove(i as i32);
            }
        }
        game.surfaces.retain_ids_with(&self.occupied_surfaces, |id, surf| {
            if game.surface_target == Some(id) {
                game.renderer.reset_target();
                game.surface_target = None;
            }
            game.renderer.delete_sprite(surf.atlas_ref);
        });
        game.compiler = self.compiler.clone();
        game.rand = self.rand.clone();
        game.input = self.input.clone();
        game.assets = self.assets.clone();
        game.event_holders = self.event_holders.clone();
        game.custom_draw_objects = self.custom_draw_objects.clone();
        game.last_instance_id = self.last_instance_id;
        game.view_current = self.view_current;
        game.particles = self.particles.clone();
        game.room.instance_list = self.instance_list.clone();
        game.room.id = self.room_id;
        game.room.width = self.room_width;
        game.room.height = self.room_height;
        game.room.speed = self.room_speed;
        game.room.views_enabled = self.views_enabled;
        game.room.views = self.views.clone();
        game.room.persistent = self.room_persistent;
        game.stored_rooms = self.stored_rooms.clone();
        game.scene_change = None;
        game.globals = self.globals.clone();
        game.globalvars = self.globalvars.clone();
        game.game_start = self.game_start;
        game.stacks = self.stacks.clone();
        game.queues = self.queues.clone();
        game.lists = self.lists.clone();
        game.maps = self.maps.clone();
        game.priority_queues = self.priority_queues.clone();
        game.grids = self.grids.clone();
        game.mpgrids = self.mpgrids.clone();
        game.ds_precision = self.ds_precision;
        game.potential_step_settings = self.potential_step_settings;
        game.fps = self.fps;
        game.frame_counter = self.frame_counter;
        game.score = self.score;
        game.lives = self.lives;
        game.health = self.health;
        game.clock = self.clock.clone();
        game.vfs_files = self.vfs_files.clone();
        game.replay_consume_events = false;
        game.stored_events.clear();
        game.speculative_sim = true;
    }
}

#[cfg(test)]
mod tests {
    use super::{rebase_vfs_files_with_dirs, SaveStateExt, SAVESTATE_EXT_MAGIC};
    use crate::{
        game::audio::ext_audio::ExtAudioManager,
        handleman::HandleManager,
        types::ID,
    };
    use std::{
        collections::{HashMap, HashSet},
        path::{Path, PathBuf},
    };

    #[test]
    #[ignore = "requires an external checkpoint and a compatible or incompatible local game, with OpenGL"]
    fn disk_checkpoint_game_binding() {
        use super::{Buffer, SaveState};
        use crate::game::{Game, PlayType};
        let exe = PathBuf::from(std::env::var_os("OPENGMK_TEST_GAME_EXE").unwrap());
        let checkpoint = PathBuf::from(std::env::var_os("OPENGMK_TEST_CHECKPOINT").unwrap());
        let expected = std::env::var("OPENGMK_TEST_COMPATIBLE").unwrap() == "1";
        let root = std::env::temp_dir().join(format!("opengmk-game-binding-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let copy = root.join("relocated-fixture.exe");
        std::fs::copy(exe, &copy).unwrap();
        let mut bytes = std::fs::read(&copy).unwrap();
        let assets = gm8exe::reader::from_exe(&mut bytes, None::<fn(&str)>, false, true).unwrap();
        let g = Game::launch(assets, copy, vec![], Some(root), encoding_rs::SHIFT_JIS,
                             false, 0, None, PlayType::Record).unwrap();
        let id = g.game_id;
        let result = SaveState::from_file_for_game(&checkpoint, &mut Buffer::new(), &g);
        assert_eq!(result.is_ok(), expected);
        if !expected { assert!(format!("{:?}", result.err().unwrap()).contains("different game")); }
        assert_eq!(g.game_id,id);
    }

    #[test]
    #[ignore = "requires a local GM8 fixture (OPENGMK_TEST_GAME_EXE) and OpenGL"]
    fn restore_keeps_checkpoint_atlas_slot_when_branch_used_it_as_surface() {
        use super::{Buffer, SaveState, SimSnapshot};
        use crate::game::{Game, PlayType, replay::Replay};
        use crate::gml::Value;
        let game_exe = std::path::PathBuf::from(std::env::var_os("OPENGMK_TEST_GAME_EXE").expect("OPENGMK_TEST_GAME_EXE"));
        let original_cwd = std::env::current_dir().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root_dir = std::env::temp_dir().join(format!("opengmk-texture-restore-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root_dir).unwrap();
        // Game::launch changes cwd; keep the game and its writes isolated.
        let game_copy = root_dir.join("fixture.exe");
        std::fs::copy(game_exe, &game_copy).unwrap();
        let mut bytes = std::fs::read(&game_copy).unwrap();
        let assets = gm8exe::reader::from_exe(&mut bytes, None::<fn(&str)>, false, true).unwrap();
        let mut game = Game::launch(assets, game_copy, vec![], Some(root_dir.clone()), encoding_rs::SHIFT_JIS,
            false, 0, None, PlayType::Record).unwrap();
        // Reserve the recorder's font and grid slots, as the real editor does.
        for _ in 0..2 {
            game.renderer.upload_sprite(vec![255; 4].into_boxed_slice(), 1, 1, 0, 0).unwrap();
        }
        let base_state = game.renderer.state();
        let root = SimSnapshot::capture(&mut game, base_state);
        let red = [255, 0, 0, 255].repeat(16).into_boxed_slice();
        let saved_ref = game.renderer.upload_sprite(red.clone(), 4, 4, 0, 0).unwrap();
        assert_eq!(game.renderer.dump_sprite(saved_ref), red);
        let saved_state = game.renderer.state();
        let saved = SimSnapshot::capture(&mut game, saved_state.clone());
        let disk = SaveState::from(&game, Replay::new(0, 424242), saved_state, true);
        let path = root_dir.join("fixture.bin");
        disk.save_to_file(&path, &mut Buffer::new()).unwrap();

        // The alternate branch has a surface, not a sprite, at the same AtlasRef.
        // In particular, it is still the active target when we rewind.
        let alternate = |game: &mut Game| {
            root.restore(game);
            let id = game.surface_create(&[Value::from(4i32), Value::from(4i32)]).unwrap().as_real().unwrap().to_i32();
            assert_eq!(game.surfaces.get(id).unwrap().atlas_ref.0, saved_ref.0);
            game.surface_set_target(&[Value::from(id)]).unwrap();
            game.renderer.clear_view(crate::types::Colour::new(0.0, 0.0, 1.0), 1.0);
            game.renderer.flush_queue();
            assert_ne!(game.renderer.dump_sprite(saved_ref), red);
            id
        };

        let transient_id = alternate(&mut game);
        let (_, renderer_state) = SaveState::from_file(&path, &mut Buffer::new()).unwrap().load_into(&mut game);
        game.renderer.set_state(&renderer_state);
        assert_eq!(game.renderer.dump_sprite(saved_ref), red, "disk load must recover the saved sprite");
        assert!(game.surfaces.get(transient_id).is_none());
        assert!(game.surface_target.is_none());

        let transient_id = alternate(&mut game);
        saved.restore(&mut game);
        assert!(game.surface_target.is_none());
        assert!(game.surfaces.get(transient_id).is_none());
        assert_eq!(game.renderer.dump_sprite(saved_ref), red, "rewind must not delete the saved atlas slot while discarding its old surface");

        // When the saved checkpoint has its own active target, the discarded live
        // branch's old target must not redirect draws back to the main framebuffer.
        root.restore(&mut game);
        let make_surface = |game: &mut Game| {
            game.surface_create(&[Value::from(4i32), Value::from(4i32)]).unwrap().as_real().unwrap().to_i32()
        };
        let saved_target = make_surface(&mut game);
        let saved_target_ref = game.surfaces.get(saved_target).unwrap().atlas_ref;
        game.surface_set_target(&[Value::from(saved_target)]).unwrap();
        game.renderer.clear_view(crate::types::Colour::new(0.0, 0.0, 1.0), 1.0);
        let state = game.renderer.state();
        let target_checkpoint = SimSnapshot::capture(&mut game, state);
        let other_target = make_surface(&mut game);
        game.surface_set_target(&[Value::from(other_target)]).unwrap();
        target_checkpoint.restore(&mut game);
        assert_eq!(game.surface_target, Some(saved_target));
        assert!(game.surfaces.get(other_target).is_none());
        game.renderer.clear_view(crate::types::Colour::new(0.0, 1.0, 0.0), 1.0);
        assert_eq!(game.renderer.dump_sprite(saved_target_ref).as_ref(), [0, 255, 0, 255].repeat(16).as_slice());

        drop(game);
        std::env::set_current_dir(original_cwd).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_file(root_dir.join("fixture.exe")).unwrap();
        // Some games have extra included files, left in the dedicated temp folder.
        let _ = std::fs::remove_dir(&root_dir);

    }

    #[test]
    fn savestate_ext_bincode_roundtrip_and_legacy_tail_parse() {
        let mut mpgrids = crate::handleman::HandleList::new();
        let gid = mpgrids.add(crate::game::pathfinding::MpGrid::new(0, 0, 4, 4, 32, 32)).unwrap();

        let mut vfs_files = HashMap::new();
        vfs_files.insert(PathBuf::from("c:/games/cultured2/save1"), Some(vec![1, 2, 3, 4]));

        let ext = SaveStateExt {
            ext_audio: ExtAudioManager::new().snapshot().to_saved(),
            mpgrids,
            vfs_files,
            open_ini: Some(("[sec]\nkey=val\n".to_owned(), "settings.ini".to_owned().into())),
            swap_creation_events: true,
            window_caption: "Test Caption".to_owned(),
            window_border: false,
            window_cursor_gml: -1,
            keyboard_lastchar: "A".to_owned().into(),
            keyboard_string: "ABC".to_owned().into(),
        };

        let mut buf = Vec::new();
        bincode::serialize_into(&mut buf, &42u32).unwrap();
        let base_end = buf.len();
        buf.extend_from_slice(SAVESTATE_EXT_MAGIC);
        bincode::serialize_into(&mut buf, &ext).unwrap();

        // Legacy payload (no trailing magic) yields None
        assert!(!buf[..base_end].ends_with(SAVESTATE_EXT_MAGIC));

        let tail = &buf[base_end..];
        let ext_bytes = tail.strip_prefix(SAVESTATE_EXT_MAGIC).expect("magic present");
        let decoded: SaveStateExt = bincode::deserialize(ext_bytes).unwrap();
        assert_eq!(decoded.window_caption, "Test Caption");
        assert!(!decoded.window_border);
        assert!(decoded.swap_creation_events);
        assert_eq!(decoded.window_cursor_gml, -1);
        assert!(decoded.mpgrids.get(gid as ID).is_some());
        assert_eq!(
            decoded.vfs_files.get(&PathBuf::from("c:/games/cultured2/save1")).cloned().flatten(),
            Some(vec![1, 2, 3, 4])
        );
        assert_eq!(decoded.open_ini.as_ref().map(|(s, _)| s.as_str()), Some("[sec]\nkey=val\n"));
    }

    #[test]
    fn rebase_vfs_files_remaps_moved_game_directory() {
        let mut files = HashMap::new();
        let old_dir = Path::new("D:\\Fangames\\Cultured2");
        let new_dir = Path::new("C:\\Temp\\TestCopy");
        let save_key = crate::gml::file::speculative_key("D:\\Fangames\\Cultured2\\save1");
        let other_key = crate::gml::file::speculative_key("Z:\\External\\other.dat");
        files.insert(save_key, Some(vec![9, 8, 7]));
        files.insert(other_key.clone(), Some(vec![1]));

        let rebased = rebase_vfs_files_with_dirs(files, old_dir, Some(new_dir));
        let expected_key = {
            let joined = crate::gml::file::speculative_key(&new_dir.to_string_lossy()).join("save1");
            #[cfg(windows)]
            {
                PathBuf::from(joined.to_string_lossy().to_lowercase())
            }
            #[cfg(not(windows))]
            {
                joined
            }
        };
        assert_eq!(rebased.get(&expected_key).cloned().flatten(), Some(vec![9, 8, 7]));
        assert_eq!(rebased.get(&other_key).cloned().flatten(), Some(vec![1]));
    }

    #[test]
    fn sim_mutable_payload_lz4_roundtrip_and_ratio() {
        let mut mpgrids = crate::handleman::HandleList::new();
        let gid = mpgrids.add(crate::game::pathfinding::MpGrid::new(0, 0, 32, 32, 16, 16)).unwrap();
        let mut grids = crate::handleman::HandleList::new();
        let grid_id = grids.add(crate::game::ds::Grid::new(24, 24)).unwrap();

        let payload = super::SimMutablePayload {
            rand: crate::gml::rand::Random::with_seed(123456),
            input: crate::input::Input::new(),
            background_colour: crate::types::Colour::new(0.0, 0.0, 0.0),
            externals: crate::game::external::ExternalManager::new(true).save_state(),
            surface_fix: true,
            view_current: 0,
            last_instance_id: 100500,
            last_tile_id: 200000,
            particles: crate::game::particle::Manager::new(Vec::new()),
            room: crate::game::RoomState {
                instance_list: crate::instancelist::InstanceList::new(),
                tile_list: crate::instancelist::TileList::new(),
                id: 1,
                width: 800,
                height: 608,
                speed: 50,
                colour: crate::types::Colour::new(0.0, 0.0, 0.0),
                show_colour: true,
                views_enabled: false,
                views: Vec::new(),
                backgrounds: Vec::new(),
                caption: "TestRoom".to_owned().into(),
                persistent: false,
            },
            room_order: vec![0, 1, 2].into_boxed_slice(),
            user_transitions: HashMap::new(),
            globals: Default::default(),
            globalvars: HashSet::new(),
            game_start: false,
            stacks: crate::handleman::HandleList::new(),
            queues: crate::handleman::HandleList::new(),
            lists: crate::handleman::HandleList::new(),
            maps: crate::handleman::HandleList::new(),
            priority_queues: crate::handleman::HandleList::new(),
            grids,
            mpgrids,
            ds_precision: Default::default(),
            draw_font_id: 0,
            draw_colour: crate::types::Colour::new(1.0, 1.0, 1.0),
            draw_alpha: Default::default(),
            draw_halign: crate::game::draw::Halign::Left,
            draw_valign: crate::game::draw::Valign::Top,
            surfaces: crate::handleman::HandleList::new(),
            surface_target: None,
            models: crate::handleman::HandleList::new(),
            model_matrix_stack: Vec::new(),
            auto_draw: true,
            uninit_fields_are_zero: true,
            uninit_args_are_zero: true,
            swap_creation_events: false,
            potential_step_settings: Default::default(),
            fps: 50,
            frame_counter: 12,
            transition_kind: 0,
            transition_steps: 40,
            cursor_sprite: -1,
            cursor_sprite_frame: 0,
            score: 42,
            score_capt: "Score:".to_owned().into(),
            score_capt_d: true,
            has_set_show_score: false,
            lives: 3,
            lives_capt: "Lives:".to_owned().into(),
            lives_capt_d: true,
            health: Default::default(),
            health_capt: "Health:".to_owned().into(),
            health_capt_d: true,
            error_occurred: false,
            error_last: String::new().into(),
            game_id: 777,
            program_directory: "D:\\Test".to_owned().into(),
            gm_version: crate::game::Version::GameMaker8_0,
            clock: crate::game::GameClock::SpoofedNanos(500_000_000),
            scaling: crate::render::Scaling::Full,
            unscaled_width: 800,
            unscaled_height: 608,
            audio_state: crate::game::audio::AudioManager::new(false, false, None).unwrap().state(),
            audio_global_volume_bits: 1.0f32.to_bits(),
            stored_events: Default::default(),
            replay_consume_events: true,
            window_border: true,
            window_caption: "LZ4 Test".to_owned(),
            window_cursor_gml: 0,
            window_inner_size: (800, 608),
            window_offset_spoof: (0, 0),
            window_sizeable: false,
            close_requested: false,
            keyboard_lastchar: String::new().into(),
            keyboard_string: String::new().into(),
            occupied_text: [false; 32],
            occupied_bin: [false; 32],
        };

        let raw = bincode::serialize(&payload).unwrap();
        let mut comp = Vec::new();
        super::lz4::compress_to_vec(&raw, &mut comp, super::lz4::ACC_LEVEL_DEFAULT).unwrap();
        assert!(comp.len() * 2 < raw.len(), "expected >2x compression: raw={} comp={}", raw.len(), comp.len());

        let mut decomp = vec![0u8; raw.len()];
        let n = super::lz4::decompress(&comp, &mut decomp).unwrap();
        let out: super::SimMutablePayload = bincode::deserialize(&decomp[..n]).unwrap();
        assert_eq!(out.score, 42);
        assert_eq!(out.fps, 50);
        assert_eq!(out.window_caption, "LZ4 Test");
        assert!(out.mpgrids.get(gid as ID).is_some());
        assert!(out.grids.get(grid_id as ID).is_some());
    }

    #[test]
    fn validate_asset_identity_distinguishes_template_fangames_and_ignores_dynamic_tail() {
        use super::{asset_names_match, builtin_asset_slice};
        use crate::{gml, util::Shared};

        let make = |names: &[Option<&str>]| -> Vec<Option<Shared<gml::String>>> {
            names.iter().map(|n| n.map(|s| Shared::new(gml::String::from(s)))).collect()
        };

        // 1. Trailing dynamic __newroom{idx} / __newobject{idx} slots are stripped.
        let base_rooms = make(&[Some("rInit"), Some("rStage1")]);
        let with_dyn_rooms = make(&[Some("rInit"), Some("rStage1"), Some("__newroom2"), Some("__newroom3")]);
        assert!(asset_names_match(
            builtin_asset_slice(&base_rooms, |s| s, b"__newroom"),
            builtin_asset_slice(&with_dyn_rooms, |s| s, b"__newroom"),
            |s| s,
        ));
        let base_objs = make(&[Some("objPlayer"), None, Some("objBlock")]);
        let with_dyn_objs = make(&[Some("objPlayer"), None, Some("objBlock"), Some("__newobject3")]);
        assert!(asset_names_match(
            builtin_asset_slice(&base_objs, |s| s, b"__newobject"),
            builtin_asset_slice(&with_dyn_objs, |s| s, b"__newobject"),
            |s| s,
        ));

        // 2. Different built-in room/object names or counts are rejected even if scripts match.
        let scripts = make(&[Some("scrInit"), Some("scrPlayerJump")]);
        assert!(asset_names_match(&scripts, &scripts, |s| s));
        let other_rooms = make(&[Some("rInit"), Some("rOtherGame")]);
        assert!(!asset_names_match(
            builtin_asset_slice(&base_rooms, |s| s, b"__newroom"),
            builtin_asset_slice(&other_rooms, |s| s, b"__newroom"),
            |s| s,
        ));
        let fewer_objs = make(&[Some("objPlayer"), None]);
        assert!(!asset_names_match(
            builtin_asset_slice(&base_objs, |s| s, b"__newobject"),
            builtin_asset_slice(&fewer_objs, |s| s, b"__newobject"),
            |s| s,
        ));

        // 3. A built-in asset whose name starts with __newroom but does not match its index is kept.
        let custom_named = make(&[Some("rInit"), Some("rStage1"), Some("__newroom99")]);
        assert_eq!(builtin_asset_slice(&custom_named, |s| s, b"__newroom").len(), 3);
        assert!(!asset_names_match(
            builtin_asset_slice(&base_rooms, |s| s, b"__newroom"),
            builtin_asset_slice(&custom_named, |s| s, b"__newroom"),
            |s| s,
        ));
    }
}

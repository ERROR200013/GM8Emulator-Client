use crate::{
    game::{
        audio::{ext_audio::ExtAudioSnapshot, AudioState},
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
    util::Shared,
};
use byteorder::{ReadBytesExt, WriteBytesExt, LE};
use indexmap::IndexMap;
use lzzzz::lz4;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::PathBuf,
    rc::Rc,
};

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
        game.program_directory = self.program_directory;
        game.included_files = Shared::new(self.included_files);
        game.gm_version = self.gm_version;
        game.clock = self.clock;
        game.audio.set_state(self.audio_state);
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

    pub fn room_id(&self) -> i32 {
        self.room.id
    }

    pub fn screenshot_data(&self) -> (&[u8], u32, u32) {
        (&self.screenshot, self.window_width, self.window_height)
    }

    /// Loads a SaveState from a file. The format will always match the one used by `save_to_file()`.
    pub fn from_file(path: &PathBuf, buffer: &mut Buffer) -> Result<Self, ReadError> {
        match File::open(path).map(|f| (f.metadata().map(|m| m.len() as usize + 1).unwrap_or(0), f)) {
            Ok((init_size, mut file)) => {
                buffer.lz4_buf.clear();
                buffer.lz4_buf.reserve(init_size);
                match file.read_to_end(&mut buffer.lz4_buf) {
                    Ok(_) => {
                        match (buffer.lz4_buf.as_slice().read_u64::<LE>().map(|x| x as usize), buffer.lz4_buf.get(8..))
                        {
                            (Ok(len), Some(block)) => {
                                buffer.bin_buf.clear();
                                buffer.bin_buf.reserve(len);
                                unsafe { buffer.bin_buf.set_len(len) };
                                match lz4::decompress(block, buffer.bin_buf.as_mut_slice()) {
                                    Ok(len) => {
                                        unsafe { buffer.bin_buf.set_len(len) };
                                        bincode::deserialize::<'_, SaveState>(buffer.bin_buf.as_slice())
                                            .map_err(ReadError::DeserializeErr)
                                    },
                                    Err(err) => Err(ReadError::DecompressErr(err)),
                                }
                            },
                            (Ok(_), None) => Err(ReadError::IOErr(io::Error::from(io::ErrorKind::UnexpectedEof))),
                            (Err(err), _) => Err(ReadError::IOErr(err)),
                        }
                    },
                    Err(err) => Err(ReadError::IOErr(err)),
                }
            },
            Err(err) => Err(ReadError::IOErr(err)),
        }
    }

    /// Saves a SaveState to a file. The SaveState object is formatted with Serde/bincode and compressed with lz4.
    /// A Buffer object is needed for the lz4 compression. Ideally, the same buffer should be re-used on each call.
    pub fn save_to_file(&self, path: &PathBuf, buffer: &mut Buffer) -> Result<(), WriteError> {
        buffer.bin_buf.clear();
        buffer.lz4_buf.clear();
        match bincode::serialize_into(&mut buffer.bin_buf, self) {
            Ok(()) => {
                match lz4::compress_to_vec(buffer.bin_buf.as_slice(), buffer.lz4_buf.as_mut(), lz4::ACC_LEVEL_DEFAULT) {
                    Ok(_length) => {
                        match OpenOptions::new().create(true).write(true).truncate(true).open(path).and_then(|mut f| {
                            f.write_u64::<LE>(buffer.bin_buf.len() as u64)
                                .and_then(|_| f.write_all(buffer.lz4_buf.as_slice()))
                        }) {
                            Ok(()) => Ok(()),
                            Err(e) => Err(WriteError::IOErr(e)),
                        }
                    },
                    Err(err) => Err(WriteError::CompressErr(err)),
                }
            },
            Err(err) => Err(WriteError::SerializeErr(err)),
        }
    }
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
            instance_list: game.room.instance_list.clone(),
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
            vfs_files: game.vfs_files.clone(),
        }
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

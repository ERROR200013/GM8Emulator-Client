pub mod audio;
pub mod background;
pub mod draw;
pub mod events;
pub mod external;
pub mod gm_save;
pub mod includedfile;
pub mod model;
pub mod movement;
pub mod particle;
pub mod pathfinding;
pub mod platform;
pub mod recording;
pub mod replay;
pub mod savestate;
pub mod surface;
pub mod transition;
pub mod view;

pub use background::Background;
pub use replay::Replay;
pub use savestate::SaveState;
pub use view::View;

use crate::{
    action::Tree,
    discord_rpc::{self, ActivityMode, ActivitySnapshot, DiscordRpcClient, DiscordRpcSettings},
    asset::{
        self,
        font::{Character, Font},
        path::{self, Path},
        room::{self, Room},
        sprite::{Collider, Frame, Sprite},
        trigger::{self, Trigger},
        Object, Script, Sound, Timeline,
    },
    game::gm_save::GMSave,
    game::replay::FrameRng,
    gml::{self, ds, ev, file, rand::Random, runtime::Instruction, Compiler, Context},
    handleman::{HandleArray, HandleList, HandleManager},
    input::{self, Input},
    instance::{DummyFieldHolder, Instance, InstanceState},
    instancelist::{InstanceList, TileList},
    math::Real,
    render::{atlas::AtlasBuilder, Renderer, RendererOptions, Scaling},
    tile,
    types::{Colour, ID},
    util::{self, Shared},
};
use encoding_rs::Encoding;
use gm8exe::asset::{
    extension::{CallingConvention, FileKind, FunctionValueKind},
    PascalString,
};
use includedfile::IncludedFile;
use indexmap::IndexMap;
use ramen::{
    event::Event,
    window::{Controls, Window},
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::File,
    io::{BufWriter, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VideoFormat {
    Mp4,
    Mkv,
}

impl VideoFormat {
    pub fn from_path(path: &std::path::Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("mkv") => Self::Mkv,
            _ => Self::Mp4,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }

    pub fn with_extension(self, path: &std::path::Path) -> PathBuf {
        let mut p = path.to_path_buf();
        p.set_extension(self.extension());
        p
    }
}

#[derive(Clone, Debug)]
pub struct VideoCaptureConfig {
    pub ffmpeg_bin: PathBuf,
    pub output_path: PathBuf,
    pub temp_video_path: PathBuf,
    pub temp_audio_path: PathBuf,
    pub format: VideoFormat,
    pub stop_at_frame: Option<usize>,
    pub auto_close_when_done: bool,
}

pub fn resolve_ffmpeg_bin(exe_dir: &std::path::Path) -> Result<PathBuf, String> {
    let local = exe_dir.join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
    if local.is_file() {
        return Ok(local);
    }

    let check_cmd = |bin: &std::path::Path| -> bool {
        let mut cmd = Command::new(bin);
        cmd.arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.status().map(|s| s.success()).unwrap_or(false)
    };

    let bare = PathBuf::from("ffmpeg");
    if check_cmd(&bare) {
        return Ok(bare);
    }

    #[cfg(windows)]
    {
        if let Some(up) = std::env::var_os("USERPROFILE") {
            let cand = PathBuf::from(up).join(".local").join("bin").join("ffmpeg.exe");
            if cand.is_file() {
                return Ok(cand);
            }
        }
        if let Some(la) = std::env::var_os("LOCALAPPDATA") {
            let cand = PathBuf::from(la).join("Microsoft").join("WinGet").join("Links").join("ffmpeg.exe");
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }

    Err("FFmpeg was not found. Install FFmpeg (in PATH) or place ffmpeg.exe next to gm8emulator.exe.".to_owned())
}

impl VideoCaptureConfig {
    pub fn new(
        exe_dir: &std::path::Path,
        base_cwd: &std::path::Path,
        output_path: PathBuf,
        stop_at_frame: Option<usize>,
        auto_close_when_done: bool,
    ) -> Result<Self, String> {
        let ffmpeg_bin = resolve_ffmpeg_bin(exe_dir)?;
        let mut abs_output = if output_path.is_absolute() {
            output_path
        } else {
            base_cwd.join(output_path)
        };
        let format = VideoFormat::from_path(&abs_output);
        if abs_output
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| !e.eq_ignore_ascii_case("mp4") && !e.eq_ignore_ascii_case("mkv"))
            .unwrap_or(true)
        {
            abs_output.set_extension(format.extension());
        }
        let parent_dir = abs_output.parent().unwrap_or(base_cwd).to_path_buf();
        std::fs::create_dir_all(&parent_dir)
            .map_err(|e| format!("Failed to create video output folder '{}': {}", parent_dir.display(), e))?;

        // A failed export's streams are recoverable even after another capture starts.
        let capture_id = video_temp_id()?;
        let temp_video_path = parent_dir.join(format!(".opengmk_vtmp_{}.{}", capture_id, format.extension()));
        let audio_ext = match format {
            VideoFormat::Mp4 => "m4a",
            VideoFormat::Mkv => "flac",
        };
        let temp_audio_path = parent_dir.join(format!(".opengmk_atmp_{}.{}", capture_id, audio_ext));

        Ok(Self {
            ffmpeg_bin,
            output_path: abs_output,
            temp_video_path,
            temp_audio_path,
            format,
            stop_at_frame,
            auto_close_when_done,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoEncoderBackend {
    Libx264,
    Nvenc,
}

fn append_video_codec_args(args: &mut Vec<std::ffi::OsString>, format: VideoFormat, backend: VideoEncoderBackend) {
    use std::ffi::OsString;
    match backend {
        VideoEncoderBackend::Nvenc => {
            args.extend([OsString::from("-c:v"), OsString::from("h264_nvenc")]);
            match format {
                VideoFormat::Mp4 => {
                    args.extend([
                        OsString::from("-profile:v"),
                        OsString::from("high"),
                        OsString::from("-preset"),
                        OsString::from("p4"),
                        OsString::from("-tune"),
                        OsString::from("hq"),
                        OsString::from("-rc"),
                        OsString::from("vbr"),
                        OsString::from("-cq"),
                        OsString::from("12"),
                        OsString::from("-b:v"),
                        OsString::from("0"),
                        OsString::from("-bf"),
                        OsString::from("3"),
                        OsString::from("-spatial-aq"),
                        OsString::from("1"),
                        OsString::from("-pix_fmt"),
                        OsString::from("yuv420p"),
                    ]);
                },
                VideoFormat::Mkv => {
                    // NVENC does not support B-frames with YUV 4:4:4; omit -bf here.
                    args.extend([
                        OsString::from("-preset"),
                        OsString::from("p4"),
                        OsString::from("-tune"),
                        OsString::from("hq"),
                        OsString::from("-rc"),
                        OsString::from("vbr"),
                        OsString::from("-cq"),
                        OsString::from("10"),
                        OsString::from("-b:v"),
                        OsString::from("0"),
                        OsString::from("-spatial-aq"),
                        OsString::from("1"),
                        OsString::from("-pix_fmt"),
                        OsString::from("yuv444p"),
                    ]);
                },
            }
        },
        VideoEncoderBackend::Libx264 => {
            args.extend([OsString::from("-c:v"), OsString::from("libx264")]);
            match format {
                VideoFormat::Mp4 => {
                    args.extend([
                        OsString::from("-profile:v"),
                        OsString::from("high"),
                        OsString::from("-preset"),
                        OsString::from("veryfast"),
                        OsString::from("-crf"),
                        OsString::from("9"),
                        OsString::from("-x264-params"),
                        OsString::from("aq-mode=2:deblock=-1,-1"),
                        OsString::from("-pix_fmt"),
                        OsString::from("yuv420p"),
                    ]);
                },
                VideoFormat::Mkv => {
                    args.extend([
                        OsString::from("-preset"),
                        OsString::from("veryfast"),
                        OsString::from("-crf"),
                        OsString::from("7"),
                        OsString::from("-x264-params"),
                        OsString::from("aq-mode=2:deblock=-1,-1"),
                        OsString::from("-pix_fmt"),
                        OsString::from("yuv444p"),
                    ]);
                },
            }
        },
    }
}

pub fn build_video_encoder_args_with_backend(
    cfg: &VideoCaptureConfig,
    width: u32,
    height: u32,
    backend: VideoEncoderBackend,
) -> Vec<std::ffi::OsString> {
    use std::ffi::OsString;
    let w = width.max(1);
    let h = height.max(1);
    let upscale_2x = w < 1280 && h < 1080;
    let vf = match (cfg.format, upscale_2x) {
        (VideoFormat::Mp4, true) => {
            "scale=in_range=full:out_color_matrix=bt709:out_range=tv:flags=neighbor+full_chroma_int+accurate_rnd,format=yuv444p,scale=iw*2:ih*2:flags=neighbor,format=yuv420p"
        },
        (VideoFormat::Mp4, false) => {
            "scale=in_range=full:out_color_matrix=bt709:out_range=tv:flags=neighbor+full_chroma_int+accurate_rnd,format=yuv444p,pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p"
        },
        (VideoFormat::Mkv, true) => {
            "scale=in_range=full:out_color_matrix=bt709:out_range=tv:flags=neighbor+full_chroma_int+accurate_rnd,format=yuv444p,scale=iw*2:ih*2:flags=neighbor"
        },
        (VideoFormat::Mkv, false) => {
            "scale=in_range=full:out_color_matrix=bt709:out_range=tv:flags=neighbor+full_chroma_int+accurate_rnd,format=yuv444p,pad=ceil(iw/2)*2:ceil(ih/2)*2"
        },
    };

    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        "rgba".into(),
        "-video_size".into(),
        format!("{}x{}", w, h).into(),
        "-framerate".into(),
        "50".into(),
        "-an".into(),
        "-i".into(),
        "-".into(),
        "-filter_threads".into(),
        "4".into(),
        "-vf".into(),
        vf.into(),
        "-sws_flags".into(),
        "neighbor+full_chroma_int+accurate_rnd".into(),
        "-colorspace".into(),
        "bt709".into(),
        "-color_primaries".into(),
        "bt709".into(),
        "-color_trc".into(),
        "bt709".into(),
        "-color_range".into(),
        "tv".into(),
    ];

    append_video_codec_args(&mut args, cfg.format, backend);
    args.push(cfg.temp_video_path.as_os_str().to_os_string());
    args
}

#[allow(dead_code)]
pub fn build_video_encoder_args(cfg: &VideoCaptureConfig, width: u32, height: u32) -> Vec<std::ffi::OsString> {
    build_video_encoder_args_with_backend(cfg, width, height, VideoEncoderBackend::Libx264)
}

pub fn detect_best_video_encoder(cfg: &VideoCaptureConfig, width: u32, height: u32) -> VideoEncoderBackend {
    use std::ffi::OsString;
    let w = width.max(1);
    let h = height.max(1);
    let upscale_2x = w < 1280 && h < 1080;
    let out_w = if upscale_2x { w * 2 } else { (w + 1) & !1 };
    let out_h = if upscale_2x { h * 2 } else { (h + 1) & !1 };
    if !(160..=4096).contains(&out_w) || !(128..=4096).contains(&out_h) {
        return VideoEncoderBackend::Libx264;
    }

    let mut args: Vec<OsString> = vec![
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "color=c=black:s=160x128:r=50:d=0.04".into(),
        "-frames:v".into(),
        "1".into(),
        "-an".into(),
    ];
    append_video_codec_args(&mut args, cfg.format, VideoEncoderBackend::Nvenc);
    args.push("-f".into());
    args.push("null".into());
    args.push("-".into());

    let mut cmd = Command::new(&cfg.ffmpeg_bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    if cmd.status().map(|s| s.success()).unwrap_or(false) {
        VideoEncoderBackend::Nvenc
    } else {
        VideoEncoderBackend::Libx264
    }
}

pub struct ActiveVideoRecorder {
    pub config: VideoCaptureConfig,
    pub child: Child,
    pub width: u32,
    pub height: u32,
    pub backend: VideoEncoderBackend,
    writer_tx: Option<mpsc::SyncSender<(Vec<u8>, u32)>>,
    free_tx: mpsc::Sender<Vec<u8>>,
    free_rx: mpsc::Receiver<Vec<u8>>,
    writer_handle: Option<std::thread::JoinHandle<()>>,
    pending_repeats: VecDeque<u32>,
    last_preview_present: Instant,
    last_title_update: Instant,
}

impl ActiveVideoRecorder {
    fn spawn(cfg: VideoCaptureConfig, width: u32, height: u32) -> Result<Self, String> {
        let backend = detect_best_video_encoder(&cfg, width, height);
        println!(
            "Video encoder: {} ({})",
            match backend {
                VideoEncoderBackend::Nvenc => "h264_nvenc",
                VideoEncoderBackend::Libx264 => "libx264",
            },
            cfg.format.extension()
        );
        let mut cmd = Command::new(&cfg.ffmpeg_bin);
        cmd.args(build_video_encoder_args_with_backend(&cfg, width, height, backend))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "Failed to start FFmpeg video encoder ({}): {}",
                cfg.ffmpeg_bin.display(),
                e
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to acquire FFmpeg video encoder stdin pipe".to_owned())?;

        let (writer_tx, writer_rx) = mpsc::sync_channel::<(Vec<u8>, u32)>(32);
        let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
        let expected_bytes = (width as usize) * (height as usize) * 4;
        for _ in 0..6 {
            let _ = free_tx.send(Vec::with_capacity(expected_bytes));
        }
        let writer_free_tx = free_tx.clone();
        let writer_handle = std::thread::Builder::new()
            .name("opengmk-vid-writer".into())
            .spawn(move || {
                let mut writer = BufWriter::with_capacity(8 * 1024 * 1024, stdin);
                while let Ok((buf, repeat)) = writer_rx.recv() {
                    let mut ok = true;
                    for _ in 0..repeat {
                        if writer.write_all(&buf).is_err() {
                            ok = false;
                            break;
                        }
                    }
                    let _ = writer_free_tx.send(buf);
                    if !ok {
                        break;
                    }
                }
                let _ = writer.flush();
            })
            .map_err(|e| format!("Failed to spawn video pipe writer thread: {}", e))?;

        let now = Instant::now();
        Ok(Self {
            config: cfg,
            child,
            width,
            height,
            backend,
            writer_tx: Some(writer_tx),
            free_tx,
            free_rx,
            writer_handle: Some(writer_handle),
            pending_repeats: VecDeque::with_capacity(4),
            last_preview_present: now,
            last_title_update: now,
        })
    }

    fn abort_and_cleanup(&mut self) {
        self.pending_repeats.clear();
        drop(self.writer_tx.take());
        if let Some(handle) = self.writer_handle.take() {
            let _ = handle.join();
        }
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.config.temp_video_path);
    }
}

fn video_temp_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("Failed to create a temporary video name: {}", e))?;
    Ok(hex::encode(bytes))
}

fn publish_video_mux(
    cfg: &VideoCaptureConfig,
    mux: impl FnOnce(&std::path::Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let parent = cfg.output_path.parent().filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {}", parent.display(), e))?;
    // Use the real container extension so FFmpeg can still infer the muxer.
    let staged = parent.join(format!(".opengmk_mux_{}.{}", video_temp_id()?, cfg.format.extension()));
    std::fs::OpenOptions::new().write(true).create_new(true).open(&staged)
        .map_err(|e| format!("Cannot create {}: {}", staged.display(), e))?;
    let result = mux(&staged).and_then(|()| {
        if std::fs::metadata(&staged).map_err(|e| e.to_string())?.len() == 0 {
            return Err("FFmpeg produced an empty output file".to_owned());
        }
        // Same-directory rename replaces the destination only after a complete mux.
        std::fs::rename(&staged, &cfg.output_path)
            .map_err(|e| format!("Cannot replace {}: {}", cfg.output_path.display(), e))
    });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("{}; capture streams retained at {} and {}", e,
            cfg.temp_video_path.display(), cfg.temp_audio_path.display()));
    }
    let _ = std::fs::remove_file(&cfg.temp_video_path);
    let _ = std::fs::remove_file(&cfg.temp_audio_path);
    Ok(cfg.output_path.clone())
}

pub fn run_video_audio_mux(cfg: &VideoCaptureConfig) -> Result<PathBuf, String> {
    publish_video_mux(cfg, |path| mux_to_path(cfg, path))
}

fn mux_to_path(cfg: &VideoCaptureConfig, path: &std::path::Path) -> Result<(), String> {
    let mut cmd = Command::new(&cfg.ffmpeg_bin);
    cmd.arg("-y")
        .arg("-i")
        .arg(&cfg.temp_video_path)
        .arg("-i")
        .arg(&cfg.temp_audio_path)
        .arg("-c")
        .arg("copy");
    if cfg.format == VideoFormat::Mp4 {
        cmd.arg("-movflags").arg("+faststart");
    }
    cmd.arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }

    let out = cmd.output().map_err(|e| format!("Failed to launch FFmpeg muxer: {}", e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("FFmpeg mux failed ({}): {}", out.status, stderr.trim()));
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
pub enum GameClock {
    StartupEpoch(#[serde(with = "game_epoch_serde")] Instant),
    SpoofedNanos(u128), // use this instead of real time if this is set
}

impl GameClock {
    pub fn measure(&self) -> gml::datetime::DateTime {
        if let Self::SpoofedNanos(t) = self {
            gml::datetime::DateTime::from_nanos(*t)
        } else {
            gml::datetime::DateTime::now()
        }
    }

    pub fn as_nanos(&self) -> u128 {
        if let Self::SpoofedNanos(t) = self {
            *t
        } else {
            gml::datetime::now_as_nanos()
        }
    }
}

// https://github.com/serde-rs/serde/issues/1375#issuecomment-532418773
mod game_epoch_serde {
    use super::{Deserialize, Duration, Instant, Serialize};

    pub fn serialize<S>(instant: &Instant, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let duration = instant.elapsed();
        duration.serialize(serializer)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Instant, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let duration = Duration::deserialize(deserializer)?;
        let now = Instant::now();
        let instant = now.checked_add(duration).ok_or(serde::de::Error::custom("bad game epoch"))?;
        Ok(instant)
    }
}

/// Structure which contains all the components of a game.
pub struct Game {
    pub compiler: Shared<Compiler>,
    pub text_files: HandleArray<file::TextHandle, 32>,
    pub binary_files: HandleArray<file::BinaryHandle, 32>,
    pub rand: Random,
    pub input: Input,
    pub assets: Assets,
    pub event_holders: Shared<[IndexMap<u32, Rc<RefCell<Vec<ID>>>>; 12]>,
    pub custom_draw_objects: Shared<HashSet<ID>>,

    pub renderer: Renderer,
    pub background_colour: Colour,

    pub library_init_strings: Vec<Box<[u8]>>,
    pub extension_functions: Vec<Option<ExtensionFunction>>,
    pub extension_initializers: Vec<usize>,
    pub extension_finalizers: Vec<usize>,

    pub externals: external::ExternalManager,
    pub surface_fix: bool,

    pub last_instance_id: ID,
    pub last_tile_id: ID,
    pub particles: particle::Manager,

    pub room: RoomState,
    pub stored_rooms: Shared<Vec<RoomState>>, // persistent rooms which have been backed up
    pub room_order: Box<[i32]>,
    pub view_current: usize,
    pub scene_change: Option<SceneChange>, // Queued scene change which has been requested by GML, if any
    pub user_transitions: HashMap<i32, transition::UserTransition>,

    pub constants: Vec<gml::Value>,
    pub globals: DummyFieldHolder,
    pub globalvars: HashSet<usize>,
    pub game_start: bool,

    pub stacks: HandleList<ds::Stack>,
    pub queues: HandleList<ds::Queue>,
    pub lists: HandleList<ds::List>,
    pub maps: HandleList<ds::Map>,
    pub priority_queues: HandleList<ds::Priority>,
    pub grids: HandleList<ds::Grid>,
    pub mpgrids: HandleList<pathfinding::MpGrid>,
    pub ds_precision: Real,

    pub default_font: Font,
    pub draw_font_id: ID,
    pub draw_colour: Colour,
    pub draw_alpha: Real,
    pub draw_halign: draw::Halign,
    pub draw_valign: draw::Valign,
    pub surfaces: HandleList<surface::Surface>,
    pub surface_target: Option<i32>,
    pub models: HandleList<model::Model>,
    pub model_matrix_stack: Vec<[f32; 16]>,
    pub auto_draw: bool,
    pub uninit_fields_are_zero: bool,
    pub uninit_args_are_zero: bool,
    pub swap_creation_events: bool,

    pub potential_step_settings: pathfinding::PotentialStepSettings,

    pub fps: u32,                 // initially 0
    pub frame_counter: u32,       // for FPS - gets set to 0 about once per second
    pub transition_kind: i32,     // default 0
    pub transition_steps: i32,    // default 80
    pub cursor_sprite: i32,       // default -1
    pub cursor_sprite_frame: u32, // default 0
    pub score: i32,               // default 0
    pub score_capt: gml::String,  // default "Score: "
    pub score_capt_d: bool,       // display in caption?
    pub has_set_show_score: bool, // if false, score displays if > 0
    pub lives: i32,               // default -1
    pub lives_capt: gml::String,  // default "Lives: "
    pub lives_capt_d: bool,       // display in caption?
    pub health: Real,             // default 100.0
    pub health_capt: gml::String, // default "Health: "
    pub health_capt_d: bool,      // display in caption?

    pub error_occurred: bool,
    pub error_last: gml::String,
    pub keyboard_lastchar: gml::String,
    pub keyboard_string: gml::String,

    pub game_id: i32,
    pub game_exe_path: PathBuf,
    pub program_directory: gml::String,
    pub temp_directory: gml::String,
    pub included_files: Shared<Vec<IncludedFile>>,
    pub gm_version: Version,
    pub open_ini: Option<(ini::Ini, gml::String)>, // keep the filename for writing
    pub open_file: Option<file::TextHandle>,       // for legacy file functions from GM <= 5.1
    pub file_finder: Option<Box<dyn Iterator<Item = PathBuf>>>,
    pub clock: GameClock,
    pub parameters: Vec<String>,
    pub encoding: &'static Encoding,

    pub esc_close_game: bool,

    pub play_type: PlayType,
    pub replay_consume_events: bool,
    pub speculative_sim: bool,
    pub virtual_fs: bool,
    pub vfs_files: Shared<HashMap<PathBuf, Option<Vec<u8>>>>,
    pub render_filter: ScreenVisualFilter,
    pub stored_events: VecDeque<replay::Event>,
    pub frame_limiter: bool, // whether to limit FPS of gameplay by room_speed
    pub frame_limit_at: usize, // on which frame to start limiting FPS
    pub video_recorder: Option<ActiveVideoRecorder>,

    pub audio: audio::AudioManager,

    // winit windowing
    // Must remain declared after `renderer` and before `window` so Drop runs:
    // renderer -> _window_drop_guard (sync DestroyWindow) -> window (frees WindowState).
    _window_drop_guard: util::WindowDropGuard,
    pub window: Window,
    pub window_border: bool,
    pub window_caption: String,
    pub window_cursor_gml: i32,
    pub window_icons: bool,
    pub window_inner_size: (u32, u32),
    pub window_offset_spoof: (i32, i32),
    pub window_is_logical_dpi: bool,
    pub window_sizeable: bool,
    pub window_visible: bool,
    pub close_requested: bool,
    // Scaling type
    pub scaling: Scaling,
    // Width the window is supposed to have, assuming it hasn't been resized by the user
    pub unscaled_width: u32,
    // Height the window is supposed to have, assuming it hasn't been resized by the user
    pub unscaled_height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenVisualFilter {
    pub show_backgrounds: bool,
    pub show_foregrounds: bool,
    pub show_effects_particles: bool,
    pub show_transitions_fades: bool,
    pub show_tiles: bool,
}

impl Default for ScreenVisualFilter {
    fn default() -> Self {
        Self {
            show_backgrounds: true,
            show_foregrounds: true,
            show_effects_particles: true,
            show_transitions_fades: true,
            show_tiles: true,
        }
    }
}

/// Enum indicating which GameMaker version a game was built with
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Version {
    GameMaker8_0,
    GameMaker8_1,
}

/// Enum indicating how this game is being played - normal, recording or replaying
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PlayType {
    Normal,
    Record,
    Replay,
}

/// Various different types of scene change which can be requested by GML
#[derive(Clone)]
pub enum SceneChange {
    Room(ID),      // Go to the specified room
    Restart,       // Restart the game and go to the first room
    End,           // End the game
    Load(PathBuf), // Load savegame
}

/// A function defined in an extension, which could either be a DLL external or some compiled GML
pub enum ExtensionFunction {
    Dll(String, ID),
    Gml(Rc<[Instruction]>),
}

/// A room state originally loaded from a room asset.
/// This will be backed up if the room_persistent flag is true.
#[derive(Clone, Serialize, Deserialize)]
pub struct RoomState {
    pub instance_list: InstanceList,
    pub tile_list: TileList,
    pub id: i32,
    pub width: i32,
    pub height: i32,
    pub speed: u32,
    pub colour: Colour,
    pub show_colour: bool,
    pub views_enabled: bool,
    pub views: Vec<View>,
    pub backgrounds: Vec<background::Background>,
    pub caption: gml::String,
    pub persistent: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Assets {
    pub backgrounds: Shared<Vec<Option<Shared<asset::Background>>>>,
    pub fonts: Shared<Vec<Option<Shared<Font>>>>,
    pub objects: Shared<Vec<Option<Shared<Object>>>>,
    pub paths: Shared<Vec<Option<Shared<Path>>>>,
    pub rooms: Shared<Vec<Option<Shared<Room>>>>,
    pub scripts: Shared<Vec<Option<Shared<Script>>>>,
    pub sounds: Shared<Vec<Option<Shared<Sound>>>>,
    pub sprites: Shared<Vec<Option<Shared<Sprite>>>>,
    pub timelines: Shared<Vec<Option<Shared<Timeline>>>>,
    pub triggers: Shared<Vec<Option<Shared<Trigger>>>>,
}

impl From<PascalString> for gml::String {
    fn from(s: PascalString) -> Self {
        s.0.as_ref().into()
    }
}

macro_rules! handle_scene_change {
    ($self:ident) => {{
        match $self.scene_change {
            Some(SceneChange::Room(id)) => $self.load_room(id)?,
            Some(SceneChange::Restart) => $self.restart()?,
            Some(SceneChange::End) => return Ok($self.run_game_end_events()?),
            Some(SceneChange::Load(ref mut path)) => {
                let path = std::mem::take(path);
                $self.load_gm_save(path)?
            },
            None => (),
        }
    }};
}

impl Game {
    pub fn launch(
        assets: gm8exe::GameAssets,
        file_path: PathBuf,
        game_arguments: Vec<String>,
        temp_dir: Option<PathBuf>,
        encoding: &'static Encoding,
        frame_limiter: bool,
        frame_limit_at: usize,
        video_capture: Option<VideoCaptureConfig>,
        play_type: PlayType,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        // Parse file path
        let mut file_path2 = file_path.clone();
        file_path2.pop();
        // Game Maker doesn't change working directory on load but doing it anyway makes life easier
        std::env::set_current_dir(&file_path2)?;
        let mut param_string: &str = &file_path.to_string_lossy();
        let mut program_directory: &str = &file_path2.to_string_lossy();

        if cfg!(target_os = "windows") {
            param_string = param_string.trim_start_matches("\\\\?\\");
            program_directory = program_directory.trim_start_matches("\\\\?\\");
        }
        // TODO: store these as gml::String probably?
        eprintln!(
            "launching game\n  > param_string: \"{}\"\n  > program_directory: \"{}\"",
            param_string, program_directory
        );

        // Improve framepacing on Windows
        #[cfg(target_os = "windows")]
        {
            #[link(name = "Winmm")]
            extern "system" {
                fn timeBeginPeriod(uPeriod: u32) -> u32;
            }
            unsafe {
                timeBeginPeriod(1);
            }
        }

        // Destructure assets
        let gm8exe::GameAssets {
            game_id,
            backgrounds,
            constants,
            extensions,
            fonts,
            included_files,
            last_instance_id,
            last_tile_id,
            library_init_strings,
            objects,
            paths,
            room_order,
            rooms,
            scripts,
            settings,
            sounds,
            sprites,
            timelines,
            triggers,
            version,
            ..
        } = assets;

        let gm_version = match version {
            gm8exe::GameVersion::GameMaker8_0 => Version::GameMaker8_0,
            gm8exe::GameVersion::GameMaker8_1 => Version::GameMaker8_1,
        };

        // If there are no rooms, you can't build a GM8 game. Fatal error.
        // We need a lot of the initialization info from the first room,
        // the window size, and title, etc. is based on it.
        let room1_id = *room_order.first().ok_or("Room order is empty")?;
        let room1 = match rooms.get(room1_id as usize) {
            Some(Some(r)) => r,
            _ => return Err("First room does not exist".into()),
        };
        let room1_width = room1.width;
        let room1_height = room1.height;
        let room1_speed = room1.speed;
        let room1_colour = room1.bg_colour.as_decimal().into();
        let room1_show_colour = room1.clear_screen;
        let room1_caption = String::from_utf8_lossy(room1.caption.0.as_ref()).into_owned();

        let _ = room1;

        let mut rand = Random::new();

        // manual decode to avoid errors
        let decode_str_maybe = |bytes: Vec<u8>| match gm_version {
            Version::GameMaker8_0 => {
                encoding.decode_without_bom_handling_and_without_replacement(&bytes).map(|x| x.into_owned())
            },
            Version::GameMaker8_1 => String::from_utf8(bytes).ok(),
        };

        let mut temp_directory = match temp_dir {
            Some(path) => path,
            None => {
                // read path from tempdir.txt or if that's not possible get std::env::temp_dir()
                let mut dir = if let Some(path) =
                    std::fs::read("tempdir.txt").ok().and_then(decode_str_maybe).map(|path| PathBuf::from(path))
                {
                    path
                } else {
                    std::env::temp_dir()
                };
                // closure to make a gm_ttt folder within a given path
                let mut make_temp_dir = |path: &mut PathBuf| {
                    let mut folder = "gm_ttt_".to_string();
                    folder += &rand.next_int(99999).to_string();
                    path.push(&folder);
                    while path.exists() {
                        path.pop();
                        folder.truncate(7); // length of "gm_ttt_"
                        folder += &rand.next_int(99999).to_string();
                        path.push(&folder);
                    }
                    std::fs::create_dir_all(path)
                };
                // try making folders
                if let Err(e) = make_temp_dir(&mut dir) {
                    eprintln!("Could not create temp folder in {:?}: {}", dir, e);
                    // GM8 would try C:\temp but let's skip that
                    match std::env::current_dir().map(|x| {
                        dir = x;
                        make_temp_dir(&mut dir)
                    }) {
                        Ok(_) => eprintln!("Using game directory instead."),
                        Err(e) => {
                            eprintln!("Could not use game directory either: {}", e);
                            eprintln!("Trying to run anyway. If this game uses the temp folder, it will likely crash.");
                            dir = PathBuf::new();
                        },
                    }
                }
                dir
            },
        };

        let included_files = included_files
            .into_iter()
            .map(|i| {
                use gm8exe::asset::included_file::ExportSetting;
                let export_settings = match i.export_settings {
                    ExportSetting::NoExport => includedfile::ExportSetting::NoExport,
                    ExportSetting::TempFolder => includedfile::ExportSetting::TempFolder,
                    ExportSetting::GameFolder => includedfile::ExportSetting::GameFolder,
                    ExportSetting::CustomFolder(dir) => match decode_str_maybe(dir.0.to_vec()) {
                        Some(s) => includedfile::ExportSetting::CustomFolder(s),
                        None => {
                            panic!("could not decode includedfile export directory {}", String::from_utf8_lossy(&dir.0))
                        },
                    },
                };
                let mut i = IncludedFile {
                    name: match decode_str_maybe(i.file_name.0.to_vec()) {
                        Some(s) => s,
                        None => {
                            panic!("could not decode includedfile name {}", String::from_utf8_lossy(&i.file_name.0))
                        },
                    },
                    data: i.embedded_data,
                    export_settings,
                    overwrite: i.overwrite_file,
                    free_after_export: i.free_memory,
                    remove_at_end: i.remove_at_end,
                };
                i.export(temp_directory.clone(), program_directory.to_string().into())?;
                Ok(i)
            })
            .collect::<Result<Vec<_>, std::io::Error>>()
            .expect("failed to extract included files");

        // Set up a GML compiler
        let mut compiler = Compiler::new();
        compiler.reserve_scripts(scripts.iter().flatten().count());
        compiler.reserve_constants(
            backgrounds.iter().flatten().count()
                + fonts.iter().flatten().count()
                + objects.iter().flatten().count()
                + paths.iter().flatten().count()
                + rooms.iter().flatten().count()
                + scripts.iter().flatten().count()
                + sounds.iter().flatten().count()
                + sprites.iter().flatten().count()
                + timelines.iter().flatten().count()
                + triggers.iter().flatten().count(),
        );
        compiler.reserve_user_constants(constants.len());

        // Helper fn for registering asset names as constants
        fn register_all<T>(compiler: &mut Compiler, assets: &[Option<T>], get_name: fn(&T) -> &PascalString) {
            assets
                .iter()
                .enumerate()
                .filter_map(|(i, x)| x.as_ref().map(|x| (i, x)))
                .for_each(|(i, x)| compiler.register_constant(get_name(x).0.clone(), i as f64))
        }

        // Register all asset names
        // These are in order of asset precedence, please don't change the order
        register_all(&mut compiler, &objects, |x| &x.name);
        register_all(&mut compiler, &sprites, |x| &x.name);
        register_all(&mut compiler, &sounds, |x| &x.name);
        register_all(&mut compiler, &backgrounds, |x| &x.name);
        register_all(&mut compiler, &paths, |x| &x.name);
        register_all(&mut compiler, &fonts, |x| &x.name);
        register_all(&mut compiler, &timelines, |x| &x.name);
        register_all(&mut compiler, &scripts, |x| &x.name);
        register_all(&mut compiler, &rooms, |x| &x.name);
        register_all(&mut compiler, &triggers, |x| &x.constant_name);

        // Register scripts
        scripts
            .iter()
            .enumerate()
            .filter_map(|(i, x)| x.as_ref().map(|x| (i, x)))
            .for_each(|(i, x)| compiler.register_script(x.name.0.clone(), i));

        // Register extension function names and constants
        compiler.reserve_extension_functions(
            extensions.iter().map(|x| x.files.iter().map(|x| x.functions.len()).sum::<usize>()).sum::<usize>(),
        );
        let mut fn_index = 0;
        let mut const_index = 0;
        let mut extension_initializers = Vec::new();
        let mut extension_finalizers = Vec::new();
        for extension in extensions.iter() {
            for file in extension.files.iter() {
                for function in file.functions.iter() {
                    compiler.register_extension_function(function.name.0.as_ref().into(), fn_index);
                    if function.name.0 == file.initializer.0 {
                        extension_initializers.push(fn_index);
                    }
                    if function.name.0 == file.finalizer.0 {
                        extension_finalizers.push(fn_index);
                    }
                    fn_index += 1;
                }
                for constant in file.consts.iter() {
                    compiler.register_user_constant(constant.name.0.clone(), const_index);
                    const_index += 1;
                }
            }
        }

        // Register user constants
        constants
            .iter()
            .enumerate()
            .for_each(|(i, x)| compiler.register_user_constant(x.name.0.clone(), i + const_index));

        // Set up a Renderer
        let options = RendererOptions {
            size: (room1_width, room1_height),
            vsync: if !frame_limiter { false } else { settings.vsync }, // TODO: Overrideable
            interpolate_pixels: settings.interpolate_pixels,
            normalize_normals: gm_version == Version::GameMaker8_1,
            zbuf_24: gm_version == Version::GameMaker8_1, // TODO: set to true if surface fix is found
        };

        let (width, height) = options.size;
        let window_border = !settings.dont_draw_border;
        let window_icons = !settings.dont_show_buttons;

        let connection = ramen::connection::Connection::new()?;
        #[cfg(unix)]
        unsafe {
            let display = connection.xdisplay();
            let screen = connection.xscreenid();
            crate::render::opengl::glx::glx_init(display, screen);
        }

        #[allow(unused_mut)]
        let mut builder = connection
            .builder()
            .class_name("OpenGMK")
            .visible(false)
            .size((width as _, height as _))
            .borderless(!window_border && play_type != PlayType::Record)
            .title(room1_caption.to_owned())
            .resizable(match play_type {
                PlayType::Normal => settings.allow_resize,
                PlayType::Record => true,
                PlayType::Replay => false,
            })
            .controls(if play_type == PlayType::Record {
                Some(Controls::new())
            } else if window_icons {
                Some(Controls::new().minimise(settings.allow_resize).maximise(settings.allow_resize))
            } else {
                None
            });

        // if unix... pass visual...
        #[cfg(unix)]
        unsafe {
            let glx = crate::render::opengl::glx::GLX.as_ref().unwrap();
            builder = builder.depth(glx.depth).visual(glx.visual);
        }

        let window = builder.build()?;
        let window_drop_guard = util::WindowDropGuard::new(&window);
        let video_recorder = if let Some(cfg) = video_capture {
            Some(ActiveVideoRecorder::spawn(cfg, width, height)?)
        } else {
            None
        };

        // Set up audio manager (mute speakers while unlocking FPS during video dump, while keeping mixer active!)
        let monitor_speakers = video_recorder.is_none() || frame_limiter;
        let mut audio = match audio::AudioManager::new(
            play_type != PlayType::Record,
            monitor_speakers,
            video_recorder.as_ref().map(|r| &r.config),
        ) {
            Ok(a) => a,
            Err(e) => {
                if let Some(mut rec) = video_recorder {
                    rec.abort_and_cleanup();
                }
                return Err(e.into());
            },
        };

        // TODO: specific flags here (make wb mutable)

        let mut renderer = Renderer::new((), &connection, &options, &window, settings.clear_colour.into())?;

        let mut atlases = AtlasBuilder::new(renderer.max_texture_size() as _);

        let scaling = match settings.scaling {
            0 => Scaling::Full,
            n if n < 0 => Scaling::Aspect(f64::from(n) / 100.0),
            n => Scaling::Fixed(f64::from(n) / 100.0),
        };

        println!("GPU Max Texture Size: {}", renderer.max_texture_size());

        let particle_shapes = particle::load_shapes(&mut atlases);

        let default_font = asset::font::load_default_font(&mut atlases)?;

        let mut externals = external::ExternalManager::new(play_type == PlayType::Record);

        // Code compiling starts here. The order in which things are compiled is important for
        // keeping savestates compatible. This isn't 100% accurate right now, but it's mostly right.

        let mut extension_functions = Vec::with_capacity(
            extensions.iter().map(|x| x.files.iter().map(|f| f.functions.len()).sum::<usize>()).sum::<usize>(),
        );
        for extension in extensions.iter() {
            temp_directory.push(&*String::from_utf8_lossy(extension.folder_name.0.as_ref()));
            std::fs::create_dir_all(&temp_directory)?;

            // Pass 1: Extract FileKind::Other helper files (e.g. fmodex.dll, bass.dll, ogg.dll)
            // before any DynamicLibrary executes LoadLibrary on the main extension DLL.
            let mut has_ext_binaries = false;
            for file in extension.files.iter() {
                if matches!(file.kind, FileKind::DynamicLibrary) {
                    has_ext_binaries = true;
                } else if matches!(file.kind, FileKind::Other) {
                    has_ext_binaries = true;
                    temp_directory.push(&*String::from_utf8_lossy(file.name.0.as_ref()));
                    let mut f = File::create(&temp_directory)?;
                    f.write_all(&file.contents)?;
                    temp_directory.pop();
                }
            }
            if has_ext_binaries {
                let mut paths = vec![temp_directory.clone()];
                if let Some(cur_path) = std::env::var_os("PATH") {
                    for p in std::env::split_paths(&cur_path) {
                        if p != temp_directory {
                            paths.push(p);
                        }
                    }
                }
                if let Ok(joined) = std::env::join_paths(paths) {
                    std::env::set_var("PATH", joined);
                }
            }

            // Pass 2: Register DLL functions and compile GML scripts in deterministic order.
            for file in extension.files.iter() {
                match file.kind {
                    FileKind::DynamicLibrary => {
                        // DLL - save this to disk then define all the externals in it
                        let dll_name = gml::String::from(file.name.0.clone().as_ref());
                        temp_directory.push(&*String::from_utf8_lossy(dll_name.as_ref()));

                        File::create(&temp_directory)?.write_all(&file.contents)?;
                        for function in file.functions.iter() {
                            let dll = &*temp_directory.to_string_lossy();
                            let symbol = gml::String::from(if function.external_name.0.len() == 0 {
                                &*function.name.0
                            } else {
                                &*function.external_name.0
                            });
                            let sym = &*symbol.decode(match gm_version {
                                Version::GameMaker8_0 => encoding,
                                Version::GameMaker8_1 => encoding_rs::UTF_8,
                            });
                            match externals.define(external::dll::ExternalSignature {
                                dll: dll.to_string(),
                                symbol: sym.to_string(),
                                call_conv: match function.convention {
                                    CallingConvention::Cdecl => external::dll::CallConv::Cdecl,
                                    _ => external::dll::CallConv::Stdcall,
                                },
                                type_args: function
                                    .arg_types
                                    .iter()
                                    .take(function.arg_count as usize)
                                    .map(|x| match x {
                                        FunctionValueKind::GMReal => external::dll::ValueType::Real,
                                        FunctionValueKind::GMString => external::dll::ValueType::Str,
                                    })
                                    .collect::<Vec<_>>(),
                                type_return: match function.return_type {
                                    FunctionValueKind::GMReal => external::dll::ValueType::Real,
                                    FunctionValueKind::GMString => external::dll::ValueType::Str,
                                },
                            }) {
                                Ok(id) => extension_functions.push(Some(ExtensionFunction::Dll(sym.into(), id))),
                                Err(e) => {
                                    println!(
                                        "WARNING: failed to load extension function {} (from {}): {}",
                                        function.name, dll_name, e
                                    );
                                    extension_functions.push(None);
                                },
                            }
                        }
                        temp_directory.pop();
                    },
                    FileKind::GmlScript => {
                        // GML - compile, then set up all the functions defined in it
                        // Note: GameMaker does a lazy search for #define to look for function definitions,
                        // not caring if the #define is in the middle of a string or comment, so we do the same here
                        for function in file.functions.iter() {
                            let define_string = "#define ".as_bytes();
                            let function_name = if function.external_name.0.len() == 0 {
                                function.name.0.as_ref()
                            } else {
                                function.external_name.0.as_ref()
                            };

                            let len = define_string.len() + function_name.len() + 1;
                            match file
                                .contents
                                .as_ref()
                                .windows(len)
                                .position(|x| {
                                    &x[..define_string.len()] == define_string
                                        && &x[define_string.len()..(len - 1)] == function_name
                                        && (x[len - 1] == 10 || x[len - 1] == 13)
                                })
                                .map(|x| x + len)
                            {
                                Some(start) => {
                                    let fn_code = if let Some(len) = file.contents[start..]
                                        .windows(define_string.len())
                                        .position(|x| x == define_string)
                                    {
                                        &file.contents[start..(start + len)]
                                    } else {
                                        &file.contents[start..]
                                    };
                                    extension_functions.push(Some(ExtensionFunction::Gml(compiler.compile(fn_code)?)));
                                },
                                None => {
                                    println!(
                                        "WARNING: failed to load extension function {} (from {})",
                                        function.name, file.name
                                    );
                                    extension_functions.push(None);
                                },
                            }
                        }
                    },
                    FileKind::ActionLibrary | FileKind::Other => (),
                }
            }

            temp_directory.pop();
        }

        let sounds = sounds
            .into_iter()
            .enumerate()
            .map(|(sound_id, o)| {
                o.map(|b| {
                    use asset::sound::FileType;
                    use gm8exe::asset::sound::SoundKind;
                    let handle = match b.data {
                        Some(data) => {
                            let loaded = audio.load_sound_data(
                                b.extension.0.as_ref(),
                                data,
                                sound_id as i32,
                                b.volume,
                                b.kind == SoundKind::ThreeDimensional,
                                b.kind == SoundKind::Multimedia,
                            );
                            if matches!(loaded, FileType::None) {
                                println!(
                                    "WARNING: unsupported or invalid audio data in sound '{}' (ext '{}')",
                                    String::from_utf8_lossy(b.name.0.as_ref()),
                                    String::from_utf8_lossy(b.extension.0.as_ref()),
                                );
                            }
                            loaded
                        },
                        None => FileType::None,
                    };
                    Shared::new(Sound {
                        name: b.name.into(),
                        handle,
                        gml_kind: f64::from(b.kind as u8).into(),
                        gml_preload: f64::from(u8::from(b.preload)).into(),
                    })
                })
            })
            .collect::<Vec<_>>();

        let sprites = sprites
            .into_iter()
            .map(|o| {
                o.map(|b| {
                    let (w, h) = b.frames.first().map_or((0, 0), |f| (f.width, f.height));
                    let origin_x = b.origin_x;
                    let origin_y = b.origin_y;
                    let bbox_left = b.colliders.iter().map(|x| x.bbox_left).min().unwrap_or(0);
                    let bbox_right = b.colliders.iter().map(|x| x.bbox_right).max().unwrap_or(0);
                    let bbox_top = b.colliders.iter().map(|x| x.bbox_top).min().unwrap_or(0);
                    let bbox_bottom = b.colliders.iter().map(|x| x.bbox_bottom).max().unwrap_or(0);
                    Ok(Shared::new(Sprite {
                        name: b.name.into(),
                        frames: b
                            .frames
                            .into_iter()
                            .map(|f| {
                                Ok(Frame {
                                    width: f.width,
                                    height: f.height,
                                    atlas_ref: atlases
                                        .texture(f.width as _, f.height as _, origin_x, origin_y, f.data)
                                        .ok_or(())?,
                                })
                            })
                            .collect::<Result<_, ()>>()?,
                        colliders: b
                            .colliders
                            .into_iter()
                            .map(|c| Collider {
                                width: c.width,
                                height: c.height,
                                bbox_left: c.bbox_left,
                                bbox_right: c.bbox_right,
                                bbox_top: c.bbox_top,
                                bbox_bottom: c.bbox_bottom,
                                data: c.data,
                            })
                            .collect(),
                        width: w,
                        height: h,
                        origin_x,
                        origin_y,
                        per_frame_colliders: b.per_frame_colliders,
                        bbox_left,
                        bbox_right,
                        bbox_top,
                        bbox_bottom,
                        revision: asset::sprite::next_sprite_revision(),
                    }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, ()>>()
            .expect("failed to pack sprites");

        let backgrounds = backgrounds
            .into_iter()
            .map(|o| {
                o.map(|b| {
                    let width = b.width;
                    let height = b.height;
                    Ok(Shared::new(asset::Background {
                        name: b.name.into(),
                        width,
                        height,
                        atlas_ref: match b.data {
                            Some(data) => Some(atlases.texture(width as _, height as _, 0, 0, data).ok_or(())?),
                            None => None,
                        },
                    }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, ()>>()
            .expect("failed to pack backgrounds");

        let fonts = fonts
            .into_iter()
            .map(|o| {
                o.map(|b| {
                    let mut tallest_char_height = 0;
                    let charset = match gm_version {
                        Version::GameMaker8_0 => 1, // DEFAULT_CHARSET
                        Version::GameMaker8_1 => b.charset,
                    };
                    let chars = b
                        .dmap
                        .chunks_exact(6)
                        .skip(b.range_start as usize)
                        .take(((b.range_end - b.range_start) + 1) as usize)
                        .map(|char_blob| {
                            if tallest_char_height < char_blob[3] {
                                tallest_char_height = char_blob[3];
                            }
                            let mut data: Vec<u8> = Vec::with_capacity((char_blob[2] * char_blob[3] * 4) as usize);
                            for y in 0..char_blob[3] {
                                for x in 0..char_blob[2] {
                                    data.push(0xFF);
                                    data.push(0xFF);
                                    data.push(0xFF);
                                    data.push(
                                        b.pixel_map[((y + char_blob[1]) * b.map_width + x + char_blob[0]) as usize],
                                    );
                                }
                            }
                            Ok(Character {
                                offset: char_blob[4] as _,
                                distance: char_blob[5] as _,
                                atlas_ref: atlases
                                    .texture(char_blob[2] as _, char_blob[3] as _, 0, 0, data.into_boxed_slice())
                                    .ok_or(())?,
                            })
                        })
                        .collect::<Result<Box<_>, ()>>()?;
                    Ok(Shared::new(Font {
                        name: b.name.into(),
                        sys_name: b.sys_name.into(),
                        charset,
                        size: b.size,
                        bold: b.bold,
                        italic: b.italic,
                        first: b.range_start as _,
                        last: b.range_end as _,
                        tallest_char_height,
                        chars,
                        own_graphics: true,
                    }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, ()>>()
            .expect("failed to pack fonts");

        let paths = paths
            .into_iter()
            .map(|t| {
                t.map(|b| {
                    let mut path = Path {
                        name: b.name.into(),
                        points: b
                            .points
                            .into_iter()
                            .map(|point| path::Point {
                                x: Real::from(point.x),
                                y: Real::from(point.y),
                                speed: Real::from(point.speed),
                            })
                            .collect(),
                        control_nodes: Default::default(),
                        length: Default::default(),
                        curve: b.connection as u32 == 1,
                        closed: b.closed,
                        precision: b.precision.min(8) as _, // ghetto clamp
                        start: Default::default(),
                        end: Default::default(),
                    };
                    path.update();
                    Shared::new(path)
                })
            })
            .collect();

        let triggers = triggers
            .into_iter()
            .map(|t| {
                t.map(|b| {
                    let condition = match compiler.compile(&b.condition.0) {
                        Ok(s) => s,
                        Err(e) => return Err(format!("Compiler error in trigger {}: {}", b.name, e)),
                    };
                    Ok(Shared::new(Trigger { name: b.name.into(), condition, moment: b.moment.into() }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;

        let scripts = scripts
            .into_iter()
            .map(|t| {
                t.map(|b| {
                    let compiled = match compiler.compile(&b.source.0) {
                        Ok(s) => s,
                        Err(e) => return Err(format!("Compiler error in script {}: {}", b.name, e)),
                    };
                    Ok(Shared::new(Script { name: b.name.into(), source: b.source.into(), compiled }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;

        let timelines = timelines
            .into_iter()
            .map(|t| {
                t.map(|b| {
                    let mut moments: BTreeMap<i32, Rc<RefCell<Tree>>> = BTreeMap::new();
                    for (moment, actions) in b.moments.iter() {
                        match Tree::from_list(actions, &mut compiler) {
                            Ok(t) => {
                                moments.insert(*moment as i32, Rc::new(RefCell::new(t)));
                            },
                            Err(e) => {
                                return Err(format!("Compiler error in timeline {} moment {}: {}", b.name, moment, e))
                            },
                        };
                    }
                    Ok(Shared::new(Timeline { name: b.name.into(), moments: Rc::new(RefCell::new(moments)) }))
                })
                .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;

        let objects = {
            let mut object_parents: Vec<Option<i32>> = Vec::with_capacity(objects.len());
            let mut objects = objects
                .into_iter()
                .map(|o| {
                    object_parents.push(match &o {
                        Some(b) => Some(b.parent_index),
                        None => None,
                    });
                    o.map(|b| {
                        let mut events: [HashMap<u32, Rc<RefCell<Tree>>>; 12] = std::default::Default::default();
                        for ((i, map), input) in events.iter_mut().enumerate().zip(b.events.iter()) {
                            map.reserve(input.len());
                            for (sub, actions) in input {
                                map.insert(
                                    *sub,
                                    match Tree::from_list(actions, &mut compiler) {
                                        Ok(t) => Rc::new(RefCell::new(t)),
                                        Err(e) => {
                                            return Err(format!(
                                                "Compiler error in object {} event {},{}: {}",
                                                b.name, i, sub, e
                                            ))
                                        },
                                    },
                                );
                            }
                        }
                        Ok(Shared::new(Object {
                            name: b.name.into(),
                            solid: b.solid,
                            visible: b.visible,
                            persistent: b.persistent,
                            depth: b.depth,
                            sprite_index: b.sprite_index,
                            mask_index: b.mask_index,
                            parent_index: b.parent_index,
                            events,
                            children: Rc::new(RefCell::new(HashSet::new())),
                            parents: Rc::new(RefCell::new(HashSet::new())),
                        }))
                    })
                    .transpose()
                })
                .collect::<Result<Vec<_>, _>>()?;

            // Populate identity lists
            for (i, object) in objects.iter_mut().enumerate().filter_map(|(i, x)| x.as_mut().map(|x| (i, x))) {
                object.children.borrow_mut().insert(i as _);
                object.parents.borrow_mut().insert(i as _);
            }
            for (i, mut parent_index) in
                object_parents.iter().enumerate().filter_map(|(i, x)| x.as_ref().map(|x| (i, *x)))
            {
                while parent_index >= 0 {
                    if let Some(Some(parent)) = objects.get_mut(parent_index as usize) {
                        parent.children.borrow_mut().insert(i as _);
                        let next_parent_index = parent.parent_index;
                        objects.get_asset_mut(i as _).unwrap().parents.borrow_mut().insert(parent_index);
                        parent_index = next_parent_index;
                    } else {
                        return Err(format!(
                            "Invalid parent tree for object {}: non-existent object: {}",
                            i, parent_index
                        )
                        .into());
                    }
                }
            }

            objects
        };

        let rooms = rooms
            .into_iter()
            .map(|t| {
                t.map(|b| {
                    let creation_code = compiler
                        .compile(&b.creation_code.0)
                        .map_err(|e| format!("Compiler error in room {} creation code: {}", b.name, e));
                    let width = b.width;
                    let height = b.height;
                    Shared::new(Room {
                        name: b.name.into(),
                        caption: b.caption.into(),
                        width,
                        height,
                        speed: b.speed,
                        persistent: b.persistent,
                        bg_colour: (b.bg_colour.r, b.bg_colour.g, b.bg_colour.b).into(),
                        clear_screen: b.clear_screen,
                        creation_code,
                        backgrounds: b
                            .backgrounds
                            .into_iter()
                            .map(|bg| Background {
                                visible: bg.visible_on_start,
                                is_foreground: bg.is_foreground,
                                background_id: bg.source_bg,
                                x_offset: Real::from(bg.xoffset),
                                y_offset: Real::from(bg.yoffset),
                                tile_horizontal: bg.tile_horz,
                                tile_vertical: bg.tile_vert,
                                hspeed: Real::from(bg.hspeed),
                                vspeed: Real::from(bg.vspeed),
                                xscale: if bg.stretch {
                                    if let Some(bg_asset) = backgrounds.get_asset(bg.source_bg) {
                                        Real::from(width) / Real::from(bg_asset.width)
                                    } else {
                                        Real::from(width)
                                    }
                                } else {
                                    Real::from(1.0)
                                },
                                yscale: if bg.stretch {
                                    if let Some(bg_asset) = backgrounds.get_asset(bg.source_bg) {
                                        Real::from(height) / Real::from(bg_asset.height)
                                    } else {
                                        Real::from(height)
                                    }
                                } else {
                                    Real::from(1.0)
                                },
                                blend: 0xFFFFFF,
                                alpha: Real::from(1.0),
                            })
                            .collect::<Vec<_>>()
                            .into(),
                        views_enabled: b.views_enabled,
                        views: b
                            .views
                            .into_iter()
                            .map(|v| View {
                                visible: v.visible,
                                source_x: v.source_x,
                                source_y: v.source_y,
                                source_w: v.source_w as _,
                                source_h: v.source_h as _,
                                port_x: v.port_x,
                                port_y: v.port_y,
                                port_w: v.port_w,
                                port_h: v.port_h,
                                angle: Real::from(0.0),
                                follow_target: v.following.target,
                                follow_hborder: v.following.hborder,
                                follow_vborder: v.following.vborder,
                                follow_hspeed: v.following.hspeed,
                                follow_vspeed: v.following.vspeed,
                            })
                            .collect::<Vec<_>>()
                            .into(),
                        instances: b
                            .instances
                            .into_iter()
                            .map(|i| room::Instance {
                                x: i.x,
                                y: i.y,
                                object: i.object,
                                id: i.id,
                                creation: compiler.compile(&i.creation_code.0).map_err(|e| {
                                    format!("Compiler error in creation code of instance {}: {}", i.id, e)
                                }),
                                xscale: i.xscale,
                                yscale: i.yscale,
                                blend: i.blend,
                                angle: i.angle,
                            })
                            .collect::<Vec<_>>()
                            .into(),
                        tiles: b
                            .tiles
                            .into_iter()
                            .map(|t| tile::Tile {
                                x: Cell::new(t.x.into()),
                                y: Cell::new(t.y.into()),
                                background_index: Cell::new(t.source_bg),
                                tile_x: Cell::new(t.tile_x as _),
                                tile_y: Cell::new(t.tile_y as _),
                                width: Cell::new(t.width as _),
                                height: Cell::new(t.height as _),
                                depth: Cell::new(t.depth.into()),
                                id: Cell::new(t.id),
                                alpha: Cell::new(Real::from(t.blend >> 24) / Real::from(255)),
                                blend: Cell::new((t.blend & 0xFFFFFF) as i32),
                                xscale: Cell::new(t.xscale.into()),
                                yscale: Cell::new(t.yscale.into()),
                                visible: Cell::new(true),
                            })
                            .collect::<Vec<_>>()
                            .into(),
                    })
                })
            })
            .collect::<Vec<_>>();

        // Make event holder lists
        let mut event_holders: [IndexMap<u32, Rc<RefCell<Vec<i32>>>>; 12] = Default::default();
        Self::fill_event_holders(&mut event_holders, &objects);

        // Make list of objects with custom draw events
        let custom_draw_objects =
            event_holders[ev::DRAW].iter().flat_map(|(_, x)| x.borrow().iter().copied().collect::<Vec<_>>()).collect();

        renderer.push_atlases(atlases)?;

        let mut game = Self {
            compiler: Shared::new(compiler),
            text_files: HandleArray::new(),
            binary_files: HandleArray::new(),
            rand,
            renderer: renderer,
            background_colour: settings.clear_colour.into(),
            library_init_strings: library_init_strings.into_iter().map(|x| x.0).collect(),
            extension_functions,
            extension_initializers,
            extension_finalizers,
            externals,
            surface_fix: false,
            input: Input::new(),
            assets: Assets {
                backgrounds: Shared::new(backgrounds),
                fonts: Shared::new(fonts),
                objects: Shared::new(objects),
                paths: Shared::new(paths),
                rooms: Shared::new(rooms),
                scripts: Shared::new(scripts),
                sprites: Shared::new(sprites),
                sounds: Shared::new(sounds),
                timelines: Shared::new(timelines),
                triggers: Shared::new(triggers),
            },
            event_holders: Shared::new(event_holders),
            custom_draw_objects: Shared::new(custom_draw_objects),
            particles: particle::Manager::new(particle_shapes),
            room: RoomState {
                instance_list: InstanceList::new(),
                tile_list: TileList::new(),
                id: room1_id,
                width: room1_width as i32,
                height: room1_height as i32,
                speed: room1_speed,
                colour: room1_colour,
                show_colour: room1_show_colour,
                views_enabled: false,
                views: Vec::new(),
                backgrounds: Vec::new(),
                caption: "".to_string().into(),
                persistent: false,
            },
            stored_rooms: Shared::new(Vec::new()),
            room_order: room_order.into_boxed_slice(),
            view_current: 0,
            scene_change: None,
            user_transitions: HashMap::new(),
            constants: Vec::with_capacity(constants.len()),
            globals: DummyFieldHolder::new(),
            globalvars: HashSet::new(),
            game_start: true,
            stacks: HandleList::new(),
            queues: HandleList::new(),
            lists: HandleList::new(),
            maps: HandleList::new(),
            priority_queues: HandleList::new(),
            grids: HandleList::new(),
            mpgrids: HandleList::new(),
            ds_precision: Real::from(0.00000001),
            default_font,
            draw_font_id: -1,
            draw_colour: Colour::new(0.0, 0.0, 0.0),
            draw_alpha: Real::from(1.0),
            draw_halign: draw::Halign::Left,
            draw_valign: draw::Valign::Top,
            surfaces: HandleList::new(),
            surface_target: None,
            models: HandleList::new(),
            model_matrix_stack: Vec::new(),
            auto_draw: true,
            last_instance_id,
            last_tile_id,
            uninit_fields_are_zero: settings.zero_uninitialized_vars,
            uninit_args_are_zero: !settings.error_on_uninitialized_args,
            swap_creation_events: settings.swap_creation_events,
            potential_step_settings: Default::default(),
            transition_kind: 0,
            transition_steps: 80,
            cursor_sprite: -1,
            cursor_sprite_frame: 0,
            score: 0,
            score_capt: "Score: ".to_string().into(),
            lives: -1,
            lives_capt: "Lives: ".to_string().into(),
            health: Real::from(100.0),
            health_capt: "Health: ".to_string().into(),
            game_id: game_id as i32,
            game_exe_path: PathBuf::from(param_string),
            program_directory: program_directory.into(),
            temp_directory: "".into(),
            included_files: Shared::new(included_files),
            gm_version,
            open_ini: None,
            open_file: None,
            file_finder: None,
            clock: GameClock::SpoofedNanos(0), // to avoid accessing the system timer for now
            frame_limiter,
            frame_limit_at,
            video_recorder,
            fps: 0,
            frame_counter: 0,
            parameters: game_arguments,
            encoding,
            esc_close_game: settings.esc_close_game,
            score_capt_d: true,
            has_set_show_score: false,
            lives_capt_d: false,
            health_capt_d: false,
            error_occurred: false,
            error_last: "".to_string().into(),
            keyboard_lastchar: "".to_string().into(),
            keyboard_string: "".to_string().into(),
            audio,
            _window_drop_guard: window_drop_guard,
            window,
            window_border,
            window_icons,
            close_requested: false,
            scaling,
            play_type,
            replay_consume_events: false,
            speculative_sim: false,
            virtual_fs: !matches!(play_type, PlayType::Normal),
            vfs_files: Shared::new(HashMap::new()),
            render_filter: ScreenVisualFilter::default(),
            stored_events: VecDeque::new(),

            // load_room sets this
            unscaled_width: 0,
            unscaled_height: 0,

            // lazy state
            window_caption: room1_caption.clone(),
            window_cursor_gml: gml::mappings::constants::CR_DEFAULT as _,
            window_inner_size: (width, height),
            window_is_logical_dpi: false,
            window_offset_spoof: (0, 0),
            window_sizeable: settings.allow_resize,
            window_visible: true,
        };

        game.temp_directory = game.encode_str_maybe(temp_directory.to_str().unwrap()).unwrap().into_owned().into();

        // Evaluate constants
        for extension in extensions {
            for file in extension.files {
                for constant in file.consts {
                    let expr = game.compiler.compile_expression(&constant.value.0)?;
                    let dummy_instance = game
                        .room
                        .instance_list
                        .insert_dummy(Instance::new_dummy(game.assets.objects.get_asset(0).map(|x| x.as_ref())));
                    let value = game.eval(&expr, &mut Context::with_single_instance(dummy_instance))?;
                    game.constants.push(value);
                    game.room.instance_list.remove_dummy(dummy_instance);
                }
            }
        }

        for c in &constants {
            let expr = game.compiler.compile_expression(&c.expression.0)?;
            let dummy_instance = game
                .room
                .instance_list
                .insert_dummy(Instance::new_dummy(game.assets.objects.get_asset(0).map(|x| x.as_ref())));
            let value = game.eval(&expr, &mut Context::with_single_instance(dummy_instance))?;
            game.constants.push(value);
            game.room.instance_list.remove_dummy(dummy_instance);
        }

        // Re-initialization after constants are done
        game.globals.fields.clear();
        game.globals.vars.clear();
        game.globalvars.clear();

        game.window.set_visible(true);

        Ok(game)
    }

    pub(crate) fn use_vfs(&self) -> bool {
        self.speculative_sim || self.virtual_fs
    }

    pub(crate) fn vfs_file_exists(&self, path: &str) -> bool {
        let key = gml::file::speculative_key(path);
        match self.vfs_files.get(&key) {
            Some(Some(_)) => true,
            Some(None) => false,
            None => gml::file::file_exists(path),
        }
    }

    pub(crate) fn vfs_read_file(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        let key = gml::file::speculative_key(path);
        match self.vfs_files.get(&key) {
            Some(Some(bytes)) => Ok(Some(bytes.clone())),
            Some(None) => Ok(None),
            None => {
                if std::path::Path::new(path).is_file() {
                    Ok(Some(std::fs::read(path)?))
                } else {
                    Ok(None)
                }
            },
        }
    }

    pub(crate) fn vfs_write_file(&mut self, key: PathBuf, data: Vec<u8>) {
        self.vfs_files.insert(key, Some(data));
    }

    pub(crate) fn vfs_delete_file(&mut self, key: PathBuf) {
        self.vfs_files.insert(key, None);
    }

    #[allow(dead_code)]
    pub(crate) fn flush_vfs_to_disk(&self) {
        for (path, entry) in self.vfs_files.iter() {
            match entry {
                Some(bytes) => {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(path, bytes);
                },
                None => {
                    let _ = std::fs::remove_file(path);
                },
            }
        }
    }

    pub fn refresh_event_holders(&mut self) {
        // It might be better to not redo the entire holder list from scratch?

        // Clear holder lists
        for holder_list in self.event_holders.iter_mut() {
            holder_list.clear();
        }

        // Refill holder lists
        Self::fill_event_holders(&mut *self.event_holders, &self.assets.objects);

        // Make list of objects with custom draw events
        self.custom_draw_objects = Shared::new(
            self.event_holders[ev::DRAW]
                .iter()
                .flat_map(|(_, x)| x.borrow().iter().copied().collect::<Vec<_>>())
                .collect(),
        );
    }

    fn fill_event_holders(
        event_holders: &mut [IndexMap<u32, Rc<RefCell<Vec<ID>>>>],
        objects: &[Option<Shared<Object>>],
    ) {
        for object in objects.iter().flatten() {
            for (holder_list, object_events) in event_holders.iter_mut().zip(object.events.iter()) {
                for (sub, _) in object_events.iter() {
                    let mut sub_list = holder_list.entry(*sub).or_insert(Default::default()).borrow_mut();
                    for object_id in object.children.borrow().iter() {
                        if !sub_list.contains(object_id) {
                            sub_list.push(*object_id);
                        }
                    }
                }
            }
        }

        // Swap collision events over to targets and their children etc...
        let collision_holders = &mut event_holders[ev::COLLISION];
        let mut i = 0;
        while let Some(key) = collision_holders.get_index(i).map(|(x, _)| *x) {
            if let Some(Some(object)) = objects.get(key as usize) {
                let list = collision_holders[&key].clone();
                let mut j = 0;
                while let Some(collider) = {
                    let a = list.borrow();
                    a.get(j).copied()
                } {
                    {
                        let mut sub_list =
                            collision_holders.entry(collider as _).or_insert(Default::default()).borrow_mut();
                        for child in object.children.borrow().iter() {
                            if !sub_list.contains(child) {
                                sub_list.push(*child);
                            }
                        }
                    }
                    for child in object.children.borrow().iter().copied() {
                        let mut sub_list =
                            collision_holders.entry(child as _).or_insert(Default::default()).borrow_mut();
                        if !sub_list.contains(&collider) {
                            sub_list.push(collider);
                        }
                    }
                    j += 1;
                }
            }
            i += 1;
        }
        for (sub, list) in collision_holders.iter() {
            list.borrow_mut().retain(|x| *x >= *sub as _);
        }
        event_holders[ev::COLLISION].retain(|_, x| !x.borrow_mut().is_empty());

        // Sort all the event holder lists into ascending order
        for map in event_holders.iter_mut() {
            map.sort_by(|x, _, y, _| x.cmp(y));
            for list in map.values_mut() {
                list.borrow_mut().sort();
            }
        }
    }

    fn resize_window(&mut self, width: u32, height: u32) {
        // GameMaker only actually resizes the window if the expected (unscaled) size is changing.
        if self.unscaled_width != width || self.unscaled_height != height {
            self.unscaled_width = width;
            self.unscaled_height = height;
            self.window_inner_size = (width, height);
            self.renderer.resize_framebuffer(width, height, false);
            let (width, height) = match self.scaling {
                Scaling::Fixed(scale) => ((f64::from(width) * scale) as u32, (f64::from(height) * scale) as u32),
                _ => (width, height),
            };
            if self.play_type != PlayType::Record {
                self.window_inner_size = (width, height);
                self.window.set_size((width as _, height as _));
            }
        }
    }

    pub fn decode_str<'a>(&self, string: &'a [u8]) -> Cow<'a, str> {
        match self.gm_version {
            Version::GameMaker8_0 => self.encoding.decode_without_bom_handling(string).0,
            Version::GameMaker8_1 => String::from_utf8_lossy(string),
        }
    }

    pub fn encode_str_maybe<'a>(&self, utf8: &'a str) -> Option<Cow<'a, [u8]>> {
        match self.gm_version {
            Version::GameMaker8_0 => {
                let (encoded, _, is_bad) = self.encoding.encode(utf8);
                if is_bad { None } else { Some(encoded) }
            },
            Version::GameMaker8_1 => Some(Cow::from(utf8.as_bytes())),
        }
    }

    pub fn load_room(&mut self, room_id: i32) -> Result<(), Box<dyn std::error::Error>> {
        let (room, room_state, is_stored) = if let Some(room) = self.assets.rooms.get_asset(room_id) {
            if let Some(p) = self.stored_rooms.iter().position(|x| x.id == room_id) {
                (room.clone(), self.stored_rooms.remove(p), true)
            } else {
                (
                    room.clone(),
                    RoomState {
                        instance_list: InstanceList::new(),
                        tile_list: TileList::new(),
                        id: room_id,
                        width: room.width as _,
                        height: room.height as _,
                        speed: room.speed,
                        colour: room.bg_colour,
                        show_colour: room.clear_screen,
                        views_enabled: room.views_enabled,
                        views: room.views.clone(),
                        backgrounds: room.backgrounds.clone(),
                        caption: room.caption.clone(),
                        persistent: room.persistent,
                    },
                    false,
                )
            }
        } else {
            return Err(gml::Error::NonexistentAsset(asset::Type::Room, room_id).into());
        };

        // Update this early so the other events run
        self.scene_change = None;

        // Initialize room transition surface
        let transition_kind = self.transition_kind;
        let (trans_surf_old, trans_surf_new) = if self.get_transition(transition_kind).is_some() {
            let (width, height) = self.window_inner_size;

            let make_zbuf = self.gm_version == Version::GameMaker8_1 || self.surface_fix;
            let old_surf = surface::Surface {
                width: width as _,
                height: height as _,
                atlas_ref: self.renderer.create_surface(width as _, height as _, make_zbuf)?,
            };
            let new_surf = surface::Surface {
                width: width as _,
                height: height as _,
                atlas_ref: self.renderer.create_surface(width as _, height as _, make_zbuf)?,
            };
            self.renderer.set_target(old_surf.atlas_ref);
            self.draw()?;
            self.renderer.set_target(new_surf.atlas_ref);
            (self.surfaces.put(old_surf), self.surfaces.put(new_surf))
        } else {
            (-1, -1)
        };

        // Run room end event for each instance
        self.run_other_event(5)?;
        // You can't change room during room end
        self.scene_change = None;

        // Backup persistent instances
        let persistent_instances = self.room.instance_list.remove_as_vec(|instance| instance.persistent.get());

        // Update renderer
        let (view_width, view_height) = {
            if !room_state.views_enabled {
                (room_state.width, room_state.height)
            } else {
                let xw = |view: &View| view.port_x + (view.port_w as i32);
                let yh = |view: &View| view.port_y + (view.port_h as i32);
                let x_max = room_state
                    .views
                    .iter()
                    .filter(|view| view.visible)
                    .max_by(|v1, v2| xw(v1).cmp(&xw(v2)))
                    .map(xw)
                    .unwrap_or(room_state.width as i32);
                let y_max = room_state
                    .views
                    .iter()
                    .filter(|view| view.visible)
                    .max_by(|v1, v2| yh(v1).cmp(&yh(v2)))
                    .map(yh)
                    .unwrap_or(room_state.height as i32);
                if x_max < 0 || y_max < 0 {
                    return Err(format!("Bad room width/height {},{} loading room {}", x_max, y_max, room_id).into());
                }
                (x_max, y_max)
            }
        };

        self.resize_window(view_width as u32, view_height as u32);

        // Update some stored vars
        let mut room_state = room_state;
        std::mem::swap(&mut self.room, &mut room_state);
        if room_state.persistent && !self.game_start {
            self.stored_rooms.push(room_state);
        }
        // clearing input here breaks direct keyboard checks, so just step instead
        // self.input.keyboard_clear_all();
        // self.input.mouse_clear_all();
        self.input.step();
        self.particles.effect_clear();
        self.cursor_sprite_frame = 0;

        // Load all tiles in new room, unless they already exist due to persistence
        if !is_stored {
            for tile in room.tiles.iter() {
                self.room.tile_list.insert(tile.clone());
            }
        }

        // Load all instances in new room, unless they already exist due to persistence
        let mut new_handles: Vec<(usize, &asset::room::Instance)> =
            if is_stored { Vec::new() } else { Vec::with_capacity(room.instances.len()) };
        if !is_stored {
            for instance in room.instances.iter() {
                if self.room.instance_list.get_by_instid(instance.id).is_none() {
                    // Get object
                    let object = match self.assets.objects.get_asset(instance.object) {
                        Some(o) => o.as_ref(),
                        _ => return Err(format!("Instance of invalid Object in room {}", room.name).into()),
                    };

                    // Add instance to list
                    new_handles.push((
                        self.room.instance_list.insert(Instance::new_ext(
                            instance.id as _,
                            Real::from(instance.x),
                            Real::from(instance.y),
                            instance.object,
                            Some(object),
                            Real::from(instance.xscale),
                            Real::from(instance.yscale),
                            (instance.blend & 0xFFFFFF) as i32,
                            Real::from(instance.blend >> 24) / Real::from(255),
                            Real::from(instance.angle),
                        )),
                        instance,
                    ));
                }
            }
        }
        for instance in persistent_instances {
            // Re-add persistent instances, overwriting any in the stored room with the same ID
            // TODO: these might not be in the right order because InstanceList::remove_as_vec is unordered?
            if let Some(i) = self.room.instance_list.get_by_instid(instance.id.get()) {
                self.room.instance_list.mark_deleted(i);
            }
            self.room.instance_list.insert(instance);
        }

        for (handle, instance) in &new_handles {
            if self.room.instance_list.get(*handle).is_active() {
                if self.swap_creation_events {
                    // Run create event for this instance
                    self.run_instance_event(ev::CREATE, 0, *handle, *handle, None)?;
                }

                // Run this instance's room creation code
                let mut new_context = Context::with_single_instance(*handle);
                new_context.event_object = instance.object;
                self.execute(&instance.creation.clone()?, &mut new_context)?;

                if !self.swap_creation_events {
                    // Run create event for this instance
                    self.run_instance_event(ev::CREATE, 0, *handle, *handle, None)?;
                }
            }
        }

        if self.game_start {
            // Run game start event for each instance
            self.run_other_event(2)?;
            self.game_start = false;
        }

        // Run room creation code
        if !is_stored {
            let dummy_instance = self
                .room
                .instance_list
                .insert_dummy(Instance::new_dummy(self.assets.objects.get_asset(0).map(|x| x.as_ref())));
            let mut new_context = Context::with_single_instance(dummy_instance);
            let creation_code = room.creation_code.clone()?;
            self.execute(&creation_code, &mut new_context)?;
            self.room.instance_list.remove_dummy(dummy_instance);
        }

        // Run room start event for each instance
        self.run_other_event(4)?;

        if self.scene_change.is_some() {
            // GM8 would have a memory leak here. We're not doing that.
            if let Some(surf) = self.surfaces.remove(trans_surf_old) {
                self.renderer.delete_sprite(surf.atlas_ref);
            }
            if let Some(surf) = self.surfaces.remove(trans_surf_new) {
                self.renderer.delete_sprite(surf.atlas_ref);
            }

            // Let then next frame handle it
            Ok(())
        } else {
            // Draw "frame 0", perform transition if applicable, and then return
            if self.auto_draw {
                self.draw()?;
                if let Some(transition) = self.get_transition(transition_kind) {
                    let (width, height) = self.window_inner_size;
                    self.renderer.reset_target();
                    // Here, we see the limitations of GM8's vsync.
                    // Room transitions don't have a specific framerate, they just vsync. Unfortunately, this gets
                    // messy. Instead of telling the display driver to use vsync like a sane program, GM8 manually waits
                    // for vsync before drawing. It does this by calling WaitForVBlank(DDWAITVB_BLOCKBEGIN) from
                    // DirectDraw (the only use of ddraw in the entire runner). According to experimentation, this
                    // function will wait until the next vblank, unless a vblank just happened, in which case it returns
                    // instantly. There's usually enough processing between vblanks that this isn't a problem, but when
                    // using builtin room transitions, the processing is so lightweight it will skip frames. This means
                    // the builtin transitions will run too fast.
                    // This would be hell to emulate, so let's just standardize the framerate and call it a day.
                    // Most of the builtin transitions seem to run at around 120FPS in our tests, so let's go with that.
                    const TRANSITION_FRAMERATE: u32 = 120;
                    const FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / TRANSITION_FRAMERATE as u64);
                    let mut current_time = Instant::now();
                    let perspective = self.renderer.get_perspective();
                    // the fps of the room transition minus 1 so that we don't dump a frame immediately.
                    // If you start at 120 the transitions are 1 frame too long.
                    let mut current_frame_time: u32 = TRANSITION_FRAMERATE - 1;
                    for i in 0..self.transition_steps + 1 {
                        let progress = Real::from(i) / self.transition_steps.into();
                        if self.surface_fix {
                            self.renderer.set_perspective(false);
                            self.renderer.set_projection_ortho(
                                0.0,
                                0.0,
                                self.unscaled_width.into(),
                                self.unscaled_height.into(),
                                0.0,
                            );
                        }
                        transition(self, trans_surf_old, trans_surf_new, width as _, height as _, progress)?;
                        if self.play_type != PlayType::Record {
                            self.present_or_flush_for_capture(width, height, self.scaling);
                            self.capture_recording_frame(&mut current_frame_time, TRANSITION_FRAMERATE);
                            if self.frame_limiter {
                                let diff = current_time.elapsed();
                                if let Some(dur) = FRAME_TIME.checked_sub(diff) {
                                    gml::datetime::sleep(dur);
                                }
                            }
                        }
                        if let GameClock::SpoofedNanos(t) = &mut self.clock {
                            *t += FRAME_TIME.as_nanos();
                        }
                        current_time += FRAME_TIME;
                    }
                    if self.surface_fix {
                        self.renderer.set_perspective(perspective);
                    }
                }
            }
            if let Some(surf) = self.surfaces.remove(trans_surf_old) {
                self.renderer.delete_sprite(surf.atlas_ref);
            }
            if let Some(surf) = self.surfaces.remove(trans_surf_new) {
                self.renderer.delete_sprite(surf.atlas_ref);
            }
            self.transition_kind = 0;
            Ok(())
        }
    }

    /// Restarts the game in the same half-baked way GM8 does, including running all relevant events.
    pub fn restart(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Room end, game end events
        self.run_game_end_events()?;

        // Clear some stored variables
        self.room.instance_list = InstanceList::new();
        self.stored_rooms.clear();
        self.globals = DummyFieldHolder::new();
        self.game_start = true;
        self.keyboard_lastchar = "".into();
        self.keyboard_string = "".into();

        // Go to first room
        self.room.id = self.room_order.first().copied().ok_or("Empty room order during Game::restart()")?;
        self.init()
    }

    pub fn load_gm_save(&mut self, path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Read;
        self.input.keyboard_clear_all();
        self.input.mouse_clear_all();
        let save: GMSave = if self.use_vfs() {
            let p_str = path.to_string_lossy();
            let p = gml::file::to_path(&p_str);
            let bytes = match self.vfs_read_file(p.as_ref()) {
                Ok(Some(b)) => b,
                Ok(None) => {
                    return Err(Box::new(gml::Error::FunctionError(
                        "game_load".into(),
                        std::io::Error::from(std::io::ErrorKind::NotFound).to_string(),
                    )));
                },
                Err(e) => return Err(Box::new(gml::Error::FunctionError("game_load".into(), e.to_string()))),
            };
            let mut cursor = std::io::Cursor::new(bytes);
            let mut magnum = [0u8; 4];
            cursor.read(&mut magnum).map_err(|e| gml::Error::FunctionError("game_load".into(), format!("{}", e)))?;
            if magnum != [0x1d, 0x02, 0x00, 0x00] {
                return Err(Box::new(gml::Error::FunctionError(
                    "game_load".into(),
                    "tried to load wrong version of save file".into(),
                )));
            }
            bincode::deserialize_from(cursor)
                .map_err(|e| gml::Error::FunctionError("game_load".into(), format!("{}", e)))?
        } else {
            let mut file = std::fs::File::open(path)
                .map(std::io::BufReader::new)
                .map_err(|e| gml::Error::FunctionError("game_load".into(), format!("{}", e)))?;
            let mut magnum = [0u8; 4];
            file.read(&mut magnum).map_err(|e| gml::Error::FunctionError("game_load".into(), format!("{}", e)))?;
            if magnum != [0x1d, 0x02, 0x00, 0x00] {
                return Err(Box::new(gml::Error::FunctionError(
                    "game_load".into(),
                    "tried to load wrong version of save file".into(),
                )));
            }
            bincode::deserialize_from(file)
                .map_err(|e| gml::Error::FunctionError("game_load".into(), format!("{}", e)))?
        };
        save.into_game(self).map_err(|e| gml::Error::FunctionError("game_load".into(), e))?;
        self.scene_change = None;
        Ok(Default::default())
    }

    /// Runs a frame loop and draws the screen. Exits immediately, without waiting for any FPS limitation.
    pub fn frame(&mut self) -> gml::Result<()> {
        if self.esc_close_game && self.input.keyboard_lastkey() == input::Button::Escape as u8 {
            self.scene_change = Some(SceneChange::End);
            return Ok(());
        }

        // Update xprevious and yprevious for all instances
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(instance) = iter.next(&self.room.instance_list).map(|x| self.room.instance_list.get(x)) {
            instance.xprevious.set(instance.x.get());
            instance.yprevious.set(instance.y.get());
            instance.path_positionprevious.set(instance.path_position.get().clamp(0.into(), 1.into()));
        }

        // Begin step trigger events
        self.run_triggers(trigger::TriggerTime::BeginStep)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Begin step event
        self.run_object_event(ev::STEP, 1, None)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Advance timelines for all instances
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(handle) = iter.next(&self.room.instance_list) {
            let instance = self.room.instance_list.get(handle);
            let object_index = instance.object_index.get();
            if instance.timeline_running.get() {
                if let Some(timeline) = self.assets.timelines.get_asset(instance.timeline_index.get()) {
                    let moments = timeline.moments.clone();
                    let timeline_len = Real::from(*moments.borrow().keys().max().unwrap_or(&0));
                    let old_position = instance.timeline_position.get();
                    let speed = instance.timeline_speed.get();
                    let new_position = old_position + speed;

                    if (new_position > timeline_len || new_position < Real::from(0)) && instance.timeline_loop.get() {
                        if speed >= Real::from(0) {
                            instance.timeline_position.set(Real::from(0));
                        } else {
                            instance.timeline_position.set(timeline_len);
                        }
                    } else {
                        instance.timeline_position.set(new_position)
                    }

                    if timeline_len >= Real::from(0) {
                        let matched_trees: Vec<_> = {
                            let borrowed = moments.borrow();
                            if speed > Real::from(0) {
                                borrowed
                                    .iter()
                                    .filter(|(&x, _)| Real::from(x) >= old_position && Real::from(x) < new_position)
                                    .map(|(_, tree)| tree.clone())
                                    .collect()
                            } else if speed < Real::from(0) {
                                borrowed
                                    .iter()
                                    .filter(|(&x, _)| Real::from(x) <= old_position && Real::from(x) > new_position)
                                    .rev()
                                    .map(|(_, tree)| tree.clone())
                                    .collect()
                            } else {
                                Vec::new()
                            }
                        };
                        for tree in matched_trees {
                            if self.scene_change.is_some() || !self.room.instance_list.get(handle).is_active() {
                                break;
                            }
                            self.execute_tree(tree, handle, handle, 0, 0, object_index)?;
                        }
                    }
                }
            }
        }

        if self.scene_change.is_some() {
            return Ok(());
        }

        // Alarm events
        self.run_alarms()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Key events
        self.run_keyboard_events()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Key press events
        self.run_key_press_events()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Key release events
        self.run_key_release_events()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // All mouse events
        self.run_mouse_events()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Step trigger events
        self.run_triggers(trigger::TriggerTime::Step)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Step event
        self.run_object_event(ev::STEP, 0, None)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Movement: apply friction, gravity, and hspeed/vspeed
        self.process_speeds();
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(handle) = iter.next(&self.room.instance_list) {
            if self.apply_speeds(handle) {
                // Path end event
                self.run_instance_event(ev::OTHER, 8, handle, handle, None)?;
            }
        }

        // Outside room, intersect boundary, outside/intersect view
        self.run_bound_events()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // Run collision events
        self.run_collisions()?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // End step trigger events
        self.run_triggers(trigger::TriggerTime::EndStep)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        // End step event
        self.run_object_event(ev::STEP, 2, None)?;
        if self.scene_change.is_some() {
            return Ok(());
        }

        self.particles.auto_update_systems(&mut self.rand);

        // Clear out any deleted instances
        self.room.instance_list.remove_with(|instance| instance.state.get() == InstanceState::Deleted);

        // Draw everything, including running draw events
        if self.auto_draw {
            self.draw()?;
        }

        // Move backgrounds
        for bg in self.room.backgrounds.iter_mut() {
            bg.x_offset += bg.hspeed;
            bg.y_offset += bg.vspeed;
        }

        // Advance sprite animations
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(handle) = iter.next(&self.room.instance_list) {
            let instance = self.room.instance_list.get(handle);
            let new_index = instance.image_index.get() + instance.image_speed.get();
            instance.image_index.set(new_index);
            let frame_count = self
                .assets
                .sprites
                .get_asset(instance.sprite_index.get())
                .map(|s| s.frames.len() as f64)
                .unwrap_or(0.0);
            if new_index.into_inner() >= frame_count {
                instance.image_index.set(new_index - Real::from(frame_count));
                self.run_instance_event(ev::OTHER, 7, handle, handle, None)?; // animation end event
            }
        }
        self.cursor_sprite_frame += 1;

        // Tell renderer to finish the frame
        if self.auto_draw && self.scene_change.is_none() && self.play_type != PlayType::Record {
            self.present_or_flush_for_capture(self.window_inner_size.0, self.window_inner_size.1, self.scaling);
        }

        // Clear inputs for this frame
        self.input.step();

        Ok(())
    }

    pub fn process_window_events(&mut self) {
        self.input.mouse_step();
        self.window.poll_events();
        match self.play_type {
            PlayType::Normal => {
                for event in self.window.events().into_iter().copied() {
                    match event {
                        Event::KeyboardDown(key) => self.input.button_press(input::ramen2vk(key), true),
                        Event::KeyboardUp(key) => self.input.button_release(input::ramen2vk(key), true),
                        Event::MouseMove((x, y)) => {
                            if let (Ok(x), Ok(y)) = (i32::try_from(x), i32::try_from(y)) {
                                self.input.mouse_move_to((x, y));
                            }
                        },
                        Event::MouseDown(button) => self.input.mouse_press(input::ramen2mb(button), true),
                        Event::MouseUp(button) => self.input.mouse_release(input::ramen2mb(button), true),
                        Event::ScrollUp => self.input.mouse_scroll_up(),
                        Event::ScrollDown => self.input.mouse_scroll_down(),
                        Event::Resize((width, height)) => self.window_inner_size = (width as _, height as _),
                        Event::CloseRequest => self.close_requested = true,
                        _ => (),
                    }
                }
            },
            _ => (),
        }
    }

    /// Synchronizes all sprite frame origins from `self.assets.sprites` into the renderer atlas metadata.
    pub fn sync_sprite_origins_to_renderer(&mut self) {
        for sprite in self.assets.sprites.iter().flatten() {
            for frame in &sprite.frames {
                self.renderer.set_sprite_origin(frame.atlas_ref, sprite.origin_x, sprite.origin_y);
            }
        }
    }

    /// Marks instance bounding boxes stale for every instance referencing `sprite_id`.
    pub fn invalidate_bboxes_for_sprite(&mut self, sprite_id: i32) {
        self.room.instance_list.mark_bboxes_stale_for_sprite(sprite_id);
        let has_stored_match = self.stored_rooms.iter().any(|r| {
            let mut match_found = false;
            let mut it = r.instance_list.iter_by_drawing();
            while let Some(h) = it.next(&r.instance_list) {
                let inst = r.instance_list.get(h);
                if inst.sprite_index.get() == sprite_id || inst.mask_index.get() == sprite_id {
                    match_found = true;
                    break;
                }
            }
            if !match_found {
                let mut it = r.instance_list.iter_inactive();
                while let Some(h) = it.next(&r.instance_list) {
                    let inst = r.instance_list.get(h);
                    if inst.sprite_index.get() == sprite_id || inst.mask_index.get() == sprite_id {
                        match_found = true;
                        break;
                    }
                }
            }
            match_found
        });
        if has_stored_match {
            for r in self.stored_rooms.iter_mut() {
                r.instance_list.mark_bboxes_stale_for_sprite(sprite_id);
            }
        }
    }

    pub fn call_external(&mut self, id: i32, context: &mut Context, args: &[gml::Value]) -> gml::Result<gml::Value> {
        use external::dll;
        if let Some(external) = self.externals.get_external(id) {
            if args.len() != external.signature.type_args.len() {
                return Ok(Default::default()); // unfortunately required
            }
            let convert_args = || {
                args.iter()
                    .zip(&external.signature.type_args)
                    .map(|(a, t)| match (a, t) {
                        (gml::Value::Real(x), dll::ValueType::Real) => dll::Value::Real((*x).into()),
                        (gml::Value::Str(_), dll::ValueType::Real) => dll::Value::Real(0.0),
                        (gml::Value::Str(s), dll::ValueType::Str) => {
                            dll::Value::Str(dll::PascalString::new(s.as_ref()))
                        },
                        (gml::Value::Real(_), dll::ValueType::Str) => dll::Value::Str(dll::PascalString::empty()),
                    })
                    .collect::<Vec<_>>()
            };
            match &external.call {
                external::Call::Dummy(x) => Ok(x.clone()),
                &external::Call::Emulated(func) => func.invoke(self, context, args),
                external::Call::AudioEmulated(dll_kind) => {
                    let dll_kind = *dll_kind;
                    let sym = external.signature.symbol.clone();
                    let ret_type = external.signature.type_return;
                    let encoding = match self.gm_version {
                        Version::GameMaker8_0 => self.encoding,
                        Version::GameMaker8_1 => encoding_rs::UTF_8,
                    };
                    let cwd = std::env::current_dir().unwrap_or_default();
                    let temp_path = PathBuf::from(self.temp_directory.decode(encoding).into_owned());
                    let prog_path = PathBuf::from(self.program_directory.decode(encoding).into_owned());
                    let search_dirs = [cwd.as_path(), temp_path.as_path(), prog_path.as_path()];
                    let now = self.clock.as_nanos();
                    let spec = self.speculative_sim;
                    let decode_fn = |s: &gml::String| s.decode(encoding).into_owned();
                    Ok(self.audio.call_external_audio(
                        dll_kind,
                        &sym,
                        ret_type,
                        args,
                        &decode_fn,
                        &search_dirs,
                        now,
                        spec,
                    ))
                },
                external::Call::Native(_) => {
                    if self.speculative_sim {
                        return match external.signature.type_return {
                            dll::ValueType::Real => Ok(gml::Value::Real(0.0.into())),
                            dll::ValueType::Str => Ok(gml::Value::Str("".into())),
                        };
                    }
                    let args = convert_args();
                    Ok(self.externals.call_native(id as _, &args).into())
                },
                external::Call::Ipc(_) => {
                    if self.speculative_sim {
                        return match external.signature.type_return {
                            dll::ValueType::Real => Ok(gml::Value::Real(0.0.into())),
                            dll::ValueType::Str => Ok(gml::Value::Str("".into())),
                        };
                    }
                    let args = convert_args();
                    Ok(self.externals.call_ipc(id as _, &args).into())
                },
            }
        } else {
            Ok(Default::default()) // unfortunately required
        }
    }

    /// Runs an ExtensionFunction by its ID
    pub fn run_extension_function(
        &mut self,
        id: usize,
        context: &mut Context,
        args: [gml::Value; 16],
        arg_count: usize,
    ) -> gml::Result<gml::Value> {
        match &self.extension_functions[id] {
            Some(ExtensionFunction::Dll(sym, id)) => {
                let sym = sym.clone();
                let id = *id;
                self.call_external(id, context, &args[..arg_count])
                    .map(gml::Value::from)
                    .map_err(|err| gml::Error::ExternalFunction(sym, err.to_string()))
            },
            Some(ExtensionFunction::Gml(gml)) => {
                let instructions = gml.clone();
                let mut context = Context::copy_with_args(context, args, arg_count);
                self.execute(&instructions, &mut context)?;
                Ok(context.return_value)
            },
            None => Ok(Default::default()), // unfortunately required
        }
    }

    /// Starts the game, loading the first room. Does not need to be called immediately before loading a savestate.
    pub fn init(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Library initialization code
        for i in 0..self.library_init_strings.len() {
            let dummy_instance = self
                .room
                .instance_list
                .insert_dummy(Instance::new_dummy(self.assets.objects.get_asset(0).map(|x| x.as_ref())));
            let instructions = self.compiler.compile(&self.library_init_strings[i])?;
            self.execute(&instructions, &mut Context::with_single_instance(dummy_instance))?;
            self.room.instance_list.remove_dummy(dummy_instance);
        }

        // Extension initializers
        for i in 0..self.extension_initializers.len() {
            let dummy_instance = self
                .room
                .instance_list
                .insert_dummy(Instance::new_dummy(self.assets.objects.get_asset(0).map(|x| x.as_ref())));
            self.run_extension_function(
                self.extension_initializers[i],
                &mut Context::with_single_instance(dummy_instance),
                Default::default(),
                0,
            )?;
            self.room.instance_list.remove_dummy(dummy_instance);
        }

        // Load first room
        self.load_room(self.room.id)
    }

    /// Gets the whole String to be used as the window title, including score and lives if applicable
    pub fn get_window_title(&self) -> Cow<'_, str> {
        use std::fmt::Write;

        let show_score = self.score_capt_d && (self.has_set_show_score || self.score > 0);
        if show_score || self.lives_capt_d {
            let mut caption = self.decode_str(self.room.caption.as_ref()).into_owned();
            // write!() on a String never panics
            if show_score {
                write!(caption, " {}{}", self.decode_str(self.score_capt.as_ref()), self.score).unwrap();
            }
            if self.lives_capt_d {
                write!(caption, " {}{}", self.decode_str(self.lives_capt.as_ref()), self.lives).unwrap();
            }
            caption.into()
        } else {
            self.decode_str(self.room.caption.as_ref())
        }
    }

    fn discord_game_and_room_titles(&self) -> (String, String) {
        let game_title = self
            .game_exe_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.get_window_title().into_owned());
        let room_name = self
            .assets
            .rooms
            .get_asset(self.room.id)
            .map(|r| r.name.decode(self.encoding).replace('\0', ""))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("room_{}", self.room.id));
        (game_title, room_name)
    }

    // Plays the game normally. Returns Ok(true) if closed by user (window 'X'), Ok(false) if ended by game_end/Escape.
    pub fn run(
        &mut self,
        discord_rpc: Option<&DiscordRpcClient>,
        discord_settings: &DiscordRpcSettings,
    ) -> Result<bool, Box<dyn std::error::Error>> {
        self.init()?;
        match self.scene_change {
            Some(SceneChange::Room(id)) => self.load_room(id)?,
            Some(SceneChange::Restart) => self.restart()?,
            Some(SceneChange::End) => {
                self.run_game_end_events()?;
                return Ok(false);
            },
            Some(SceneChange::Load(ref mut path)) => {
                let path = std::mem::take(path);
                self.load_gm_save(path)?
            },
            None => (),
        }

        let rpc_start = Instant::now();
        let rpc_start_unix = discord_rpc::current_unix_secs();
        let rpc_interval = Duration::from_secs(u64::from(discord_settings.update_interval_secs.clamp(1, 15)));
        let mut last_rpc_sync = Instant::now().checked_sub(rpc_interval).unwrap_or_else(Instant::now);
        let mut run_frame_count: usize = 0;

        let mut time_now = Instant::now();
        let mut time_last = time_now;
        let mut current_frame_time: u32 = 0;
        loop {
            if let Some(rpc) = discord_rpc {
                if run_frame_count == 0 || last_rpc_sync.elapsed() >= rpc_interval {
                    let (game_title, room_name) = self.discord_game_and_room_titles();
                    let (mode, title) = if let Some(ref rec) = self.video_recorder {
                        let rec_title = rec
                            .config
                            .output_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.trim().is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| game_title.clone());
                        (ActivityMode::RecordingReplay, rec_title)
                    } else {
                        (ActivityMode::PlayingGame, game_title.clone())
                    };
                    let snap = ActivitySnapshot {
                        mode,
                        project_title: game_title.clone(),
                        title,
                        game_title,
                        time_text: discord_rpc::format_duration_secs(rpc_start.elapsed().as_secs_f64()),
                        save_label: String::new(),
                        save_title: String::new(),
                        current_frame: run_frame_count,
                        total_frames: 0,
                        room_name,
                        percent_text: String::new(),
                        start_unix_secs: rpc_start_unix,
                    };
                    rpc.update(discord_settings, &snap, run_frame_count == 0);
                    last_rpc_sync = Instant::now();
                }
            }

            self.process_window_events();

            self.frame()?;

            self.capture_recording_frame(&mut current_frame_time, self.room.speed);
            if let Some(SceneChange::End) = self.scene_change {
                println!("game ending");
                if let Some(recorder) = self.video_recorder.take() {
                    self.stop_recording_capture(recorder)?;
                }
                self.run_game_end_events()?;
                return Ok(false);
            }
            match self.scene_change {
                Some(SceneChange::Room(id)) => self.load_room(id)?,
                Some(SceneChange::Restart) => self.restart()?,
                Some(SceneChange::End) => unreachable!(),
                Some(SceneChange::Load(ref mut path)) => {
                    let path = std::mem::take(path);
                    self.load_gm_save(path)?
                },
                None => (),
            }

            // Exit if the window was closed by the user, such as by pressing 'X'
            if self.close_requested {
                if let Some(recorder) = self.video_recorder.take() {
                    if let Err(e) = self.stop_recording_capture(recorder) {
                        eprintln!("Video capture warning: {}", e);
                    }
                }
                self.run_game_end_events()?;
                return Ok(true);
            }

            // frame limiter
            let diff = Instant::now().duration_since(time_now);
            let duration = Duration::from_nanos(1_000_000_000 / self.room.speed.max(1) as u64);
            if let GameClock::SpoofedNanos(t) = &mut self.clock {
                *t += duration.as_nanos();
                self.fps = self.room.speed.into();
            } else {
                // gm8 just ignores any leftover time after a second has passed, so we do the same
                if time_now.duration_since(time_last) >= Duration::from_secs(1) {
                    time_last = time_now;
                    self.fps = self.frame_counter;
                    self.frame_counter = 0;
                }
            }
            self.frame_counter += 1;
            run_frame_count += 1;

            if let (Some(time), true) = (duration.checked_sub(diff), self.frame_limiter) {
                gml::datetime::sleep(time);
                time_now += duration;
            } else {
                time_now = Instant::now();
            }
        }
    }

    pub(crate) fn present_or_flush_for_capture(&mut self, width: u32, height: u32, scaling: Scaling) {
        let throttle_preview = !self.frame_limiter
            && self
                .video_recorder
                .as_mut()
                .map(|rec| {
                    if rec.last_preview_present.elapsed() >= Duration::from_millis(50) {
                        rec.last_preview_present = Instant::now();
                        false
                    } else {
                        true
                    }
                })
                .unwrap_or(false);
        if throttle_preview {
            self.renderer.flush_queue();
        } else {
            self.renderer.present(width, height, scaling);
        }
    }

    fn queue_video_frame(&mut self, repeat_count: u32) {
        if let Some(rec) = self.video_recorder.as_mut() {
            let w: i32 = rec.width.try_into().unwrap_or(0);
            let h: i32 = rec.height.try_into().unwrap_or(0);
            if w > 0 && h > 0 {
                let expected = (w as usize) * (h as usize) * 4;
                let mut buf = rec.free_rx.try_recv().unwrap_or_else(|_| Vec::with_capacity(expected));
                let got_prev = self.renderer.capture_pixels_async(w, h, &mut buf);
                if got_prev {
                    let prev_rep = rec.pending_repeats.pop_front().unwrap_or(0);
                    if prev_rep > 0 {
                        if let Some(tx) = rec.writer_tx.as_ref() {
                            let _ = tx.send((buf, prev_rep));
                        }
                    } else {
                        let _ = rec.free_tx.send(buf);
                    }
                } else {
                    let _ = rec.free_tx.send(buf);
                }
                rec.pending_repeats.push_back(repeat_count);
            }
        }
    }

    pub fn sync_audio_to_mixer(&mut self) {
        let now = self.clock.as_nanos();
        self.audio.sync_active_sounds_to_mixer(&self.assets.sounds, now);
    }

    fn capture_recording_frame(&mut self, current_frame_time: &mut u32, game_speed: u32) {
        if self.video_recorder.is_some() {
            let speed = game_speed.max(1);
            let mut repeat_count: u32 = 0;
            while *current_frame_time < 50 {
                repeat_count += 1;
                *current_frame_time += speed;
                self.audio.capture_audio();
            }

            *current_frame_time -= 50;
            if repeat_count > 0 {
                self.queue_video_frame(repeat_count);
            }
        }
    }

    fn unused_rng_event(&self) -> Option<String> {
        self.stored_events.iter().find_map(|ev| match ev {
            replay::Event::Randomize(seed) => Some(format!(
                "RNG desync: unused randomize event with seed {seed}, current seed {}", self.rand.seed()
            )),
            _ => None,
        })
    }

    pub fn set_input_from_frame(&mut self, frame: &crate::game::replay::Frame) {
        for ev in frame.events.iter() {
            self.stored_events.push_back(ev.clone());
        }

        if let Some(seed) = &frame.new_seed {
            match seed {
                FrameRng::Override(new_seed) => self.rand.set_seed(*new_seed),
                FrameRng::Increment(count) => self.rand.advance(*count),
            }
        }

        if let Some(time) = frame.new_time {
            let prev_time = self.clock.as_nanos();
            self.clock = GameClock::SpoofedNanos(time);
            if !self.speculative_sim && self.audio.output_enabled() && time > prev_time.saturating_add(100_000_000) {
                self.audio.sync_active_sounds_to_mixer(&self.assets.sounds, time);
            }
        }

        self.input.mouse_move_to((frame.mouse_x as i32, frame.mouse_y as i32));
        for ev in frame.inputs.iter() {
            match ev {
                replay::Input::KeyPress(v) => self.input.button_press(*v as u8, true),
                replay::Input::KeyRelease(v) => self.input.button_release(*v as u8, true),
                replay::Input::MousePress(b) => self.input.mouse_press(*b as i8, true),
                replay::Input::MouseRelease(b) => self.input.mouse_release(*b as i8, true),
                replay::Input::MouseWheelUp => self.input.mouse_scroll_up(),
                replay::Input::MouseWheelDown => self.input.mouse_scroll_down(),
            }
        }
    }

    // Replays some recorded inputs to the game
    pub fn replay(
        mut self,
        replay: Replay,
        output_bin: Option<PathBuf>,
        start_save_path: Option<&PathBuf>,
        discord_rpc: Option<&DiscordRpcClient>,
        discord_settings: &DiscordRpcSettings,
        display_title: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.virtual_fs = true;
        let mut frame_count: usize = 0;
        self.rand.set_seed(replay.start_seed);
        self.clock = GameClock::SpoofedNanos(replay.start_time);
        let mut current_frame_time: u32 = 0;

        // the tas ui creates some sprites, so as a hotfix we need to generate them here too
        // TODO don't
        for _ in 0..2 {
            self.renderer.upload_sprite(Box::new([0, 0, 0, 0]), 1, 1, 0, 0).expect("Failed to upload blank sprite");
        }

        let mut clean_state = true;
        if start_save_path.is_some() {
            let mut save_buffer = savestate::Buffer::new();
            match SaveState::from_file_for_game(start_save_path.unwrap(), &mut save_buffer, &self) {
                Ok(state) => {
                    let (rep, ren) = state.clone().load_into(&mut self);
                    if !replay.contains_part(&rep) {
                        return Err("Savestate is not part of replay".into());
                    }

                    frame_count = rep.frame_count();
                    clean_state = state.clean_state;
                    self.renderer.set_state(&ren);
                    self.sync_audio_to_mixer();
                },
                Err(e) => {
                    return Err(format!("Error loading savestate file: {:?}", e).into());
                },
            }
        } else {
            self.vfs_files = Shared::new(HashMap::new());
            for ev in replay.startup_events.iter() {
                self.stored_events.push_back(ev.clone());
            }
            self.init()?;
            handle_scene_change!(self);
        }

        let mut time_now = Instant::now();
        let mut finished_replay = false;
        let mut rec_fps_last_frame = frame_count;
        let mut rec_fps_last_instant = Instant::now();
        let effective_end_frame = self
            .video_recorder
            .as_ref()
            .and_then(|r| r.config.stop_at_frame)
            .map(|f| f.min(replay.frame_count()))
            .unwrap_or_else(|| replay.frame_count());
        let rpc_start = Instant::now();
        let rpc_start_unix = discord_rpc::current_unix_secs();
        let rpc_interval = Duration::from_secs(u64::from(discord_settings.update_interval_secs.clamp(1, 15)));
        let mut last_rpc_sync = Instant::now().checked_sub(rpc_interval).unwrap_or_else(Instant::now);
        let mut rpc_last_mode: Option<ActivityMode> = None;

        return loop {
            if let Some(rpc) = discord_rpc {
                let desired_mode = if self.video_recorder.is_some() {
                    ActivityMode::RecordingReplay
                } else if finished_replay {
                    ActivityMode::PlayingGame
                } else {
                    ActivityMode::WatchingReplay
                };
                let mode_changed = rpc_last_mode != Some(desired_mode);
                if mode_changed || last_rpc_sync.elapsed() >= rpc_interval {
                    rpc_last_mode = Some(desired_mode);
                    let (game_title, room_name) = self.discord_game_and_room_titles();
                    let fallback_title = if !display_title.trim().is_empty() {
                        display_title.trim().to_owned()
                    } else {
                        game_title.clone()
                    };
                    let fps = self.room.speed.max(1);
                    let (title, time_text, percent_text, cur_f, tot_f) = match desired_mode {
                        ActivityMode::RecordingReplay => {
                            let rec_title = self
                                .video_recorder
                                .as_ref()
                                .and_then(|r| {
                                    r.config
                                        .output_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .filter(|s| !s.trim().is_empty())
                                        .map(str::to_owned)
                                })
                                .unwrap_or_else(|| fallback_title.clone());
                            let time_text = if effective_end_frame > 0 {
                                format!(
                                    "{} / {}",
                                    discord_rpc::format_frame_timecode(frame_count, fps),
                                    discord_rpc::format_frame_timecode(effective_end_frame, fps)
                                )
                            } else {
                                discord_rpc::format_frame_timecode(frame_count, fps)
                            };
                            let pct = if effective_end_frame > 0 {
                                ((frame_count as f64 / effective_end_frame as f64) * 100.0)
                                    .round()
                                    .clamp(0.0, 100.0) as u32
                            } else {
                                0
                            };
                            (rec_title, time_text, format!("{}%", pct), frame_count, effective_end_frame)
                        },
                        ActivityMode::WatchingReplay => {
                            let time_text = if effective_end_frame > 0 {
                                format!(
                                    "{} / {}",
                                    discord_rpc::format_frame_timecode(frame_count, fps),
                                    discord_rpc::format_frame_timecode(effective_end_frame, fps)
                                )
                            } else {
                                discord_rpc::format_frame_timecode(frame_count, fps)
                            };
                            let pct = if effective_end_frame > 0 {
                                ((frame_count as f64 / effective_end_frame as f64) * 100.0)
                                    .round()
                                    .clamp(0.0, 100.0) as u32
                            } else {
                                0
                            };
                            (
                                fallback_title.clone(),
                                time_text,
                                format!("{}%", pct),
                                frame_count,
                                effective_end_frame,
                            )
                        },
                        _ => (
                            game_title.clone(),
                            discord_rpc::format_duration_secs(rpc_start.elapsed().as_secs_f64()),
                            String::new(),
                            frame_count,
                            0,
                        ),
                    };
                    let snap = ActivitySnapshot {
                        mode: desired_mode,
                        project_title: fallback_title,
                        title,
                        game_title,
                        time_text,
                        save_label: String::new(),
                        save_title: String::new(),
                        current_frame: cur_f,
                        total_frames: tot_f,
                        room_name,
                        percent_text,
                        start_unix_secs: rpc_start_unix,
                    };
                    rpc.update(discord_settings, &snap, mode_changed);
                    last_rpc_sync = Instant::now();
                }
            }
            if !finished_replay && effective_end_frame > 0 {
                let frame_limiter_off = !self.frame_limiter;
                if let Some(rec) = self.video_recorder.as_mut() {
                    let elapsed = rec_fps_last_instant.elapsed();
                    if elapsed >= Duration::from_millis(200) && rec.last_title_update.elapsed() >= Duration::from_millis(200) {
                        let df = frame_count.saturating_sub(rec_fps_last_frame);
                        rec_fps_last_frame = frame_count;
                        rec_fps_last_instant = Instant::now();
                        let rec_measured_fps = df as f64 / elapsed.as_secs_f64().max(1e-6);
                        rec.last_title_update = Instant::now();
                        let pct = (frame_count as f64 / effective_end_frame as f64 * 100.0).min(100.0);
                        let mode_tag = if frame_limiter_off { " Unlimited" } else { "" };
                        self.window.set_title(&format!(
                            "Recording Video ({:.0}% - {}/{} | {:.0} fps{}) - OpenGMK",
                            pct, frame_count, effective_end_frame, rec_measured_fps, mode_tag
                        ));
                    }
                }
            }
            if finished_replay || frame_count >= effective_end_frame {
                if !finished_replay {
                    finished_replay = true;
                    if let Some(bin) = &output_bin {
                        if start_save_path.is_some() {
                            self.renderer.resize_framebuffer(self.renderer.stored_size().0, self.renderer.stored_size().1, true);
                        }
                        let render_state = self.renderer.state();
                        let mut new_replay = replay.clone();
                        new_replay.truncate_frames(frame_count);
                        if let Err(e) = SaveState::from(&self, new_replay, render_state, clean_state)
                            .save_to_file(bin, &mut savestate::Buffer::new())
                        {
                            break Err(format!("Error saving to {:?}: {:?}", output_bin, e).into());
                        }
                    }
                    let auto_close = self
                        .video_recorder
                        .as_ref()
                        .map(|r| r.config.auto_close_when_done)
                        .unwrap_or(false);
                    if let Some(recorder) = self.video_recorder.take() {
                        self.stop_recording_capture(recorder)?;
                    }
                    if auto_close {
                        break Ok(self.run_game_end_events()?);
                    }
                    self.play_type = PlayType::Normal;
                    self.frame_limiter = true;
                    self.input.keyboard_clear_all();
                    self.input.mouse_clear_all();
                }
                self.process_window_events();
            } else {
                if self.frame_limiter || (frame_count & 7 == 0) {
                    self.window.poll_events();
                    for event in self.window.events().into_iter().copied() {
                        match event {
                            Event::Resize((width, height)) => self.window_inner_size = (width as _, height as _),
                            Event::CloseRequest => self.close_requested = true,
                            _ => (),
                        }
                    }
                }
                if self.close_requested {
                    if let Some(recorder) = self.video_recorder.take() {
                        if let Err(e) = self.stop_recording_capture(recorder) {
                            eprintln!("Video capture warning: {}", e);
                        }
                    }
                    break Ok(self.run_game_end_events()?);
                }
                self.input.mouse_step();

                if self.frame_limit_at > 0 && frame_count == self.frame_limit_at {
                    if let Some(bin) = &output_bin {
                        if start_save_path.is_some() {
                            // Store the current framebuffer since it's used by the savestate.
                            // Only matters if there already is a framebuffer stored which is the case when loading a savestate.
                            self.renderer.resize_framebuffer(self.renderer.stored_size().0, self.renderer.stored_size().1, true);
                        }
                        let render_state = self.renderer.state();
                        let mut new_replay = replay.clone();
                        new_replay.truncate_frames(frame_count);
                        if let Err(e) = SaveState::from(&self, new_replay, render_state, clean_state)
                            .save_to_file(bin, &mut savestate::Buffer::new())
                        {
                            break Err(format!("Error saving to {:?}: {:?}", output_bin, e).into());
                        }
                    }
                }

                if let Some(frame) = replay.get_frame(frame_count) {
                    if !self.stored_events.is_empty() {
                        break Err(format!(
                            "ERROR: {} stored events remaining at beginning of frame {}; aborting",
                            self.stored_events.len(),
                            frame_count,
                        )
                        .into());
                    }

                    self.set_input_from_frame(frame);
                }
            }

            self.frame()?;
            self.capture_recording_frame(&mut current_frame_time, self.room.speed);

            match self.scene_change {
                Some(SceneChange::Room(id)) => self.load_room(id)?,
                Some(SceneChange::Restart) => self.restart()?,
                Some(SceneChange::End) => {
                    if finished_replay {
                        if let Some(recorder) = self.video_recorder.take() {
                            self.stop_recording_capture(recorder)?;
                        }
                        break Ok(self.run_game_end_events()?);
                    } else {
                        self.restart()?;
                    }
                },
                Some(SceneChange::Load(ref mut path)) => {
                    let path = std::mem::take(path);
                    self.load_gm_save(path)?
                },
                None => (),
            }

            if !finished_replay {
                if let Some(error) = self.unused_rng_event() {
                    break Err(format!("Frame {frame_count}: {error}").into());
                }
            }

            // exit if X pressed
            if self.close_requested {
                if let Some(recorder) = self.video_recorder.take() {
                    if let Err(e) = self.stop_recording_capture(recorder) {
                        eprintln!("Video capture warning: {}", e);
                    }
                }
                break Ok(self.run_game_end_events()?);
            }

            // frame limiter
            let diff = Instant::now().duration_since(time_now);
            let duration = Duration::from_nanos(1_000_000_000 / self.room.speed.max(1) as u64);
            if let GameClock::SpoofedNanos(t) = &mut self.clock {
                *t += duration.as_nanos();
            }

            if self.frame_counter == self.room.speed {
                self.fps = self.room.speed;
                self.frame_counter = 0;
            }
            self.frame_counter += 1;

            self.frame_limiter |= frame_count == self.frame_limit_at && self.frame_limit_at != 0;

            if let (Some(time), true) = (duration.checked_sub(diff), self.frame_limiter) {
                gml::datetime::sleep(time);
                time_now += duration;
            } else {
                time_now = Instant::now();
            }

            frame_count += 1;
        };
    }

    fn stop_recording_capture(&mut self, mut recorder: ActiveVideoRecorder) -> Result<PathBuf, String> {
        let expected = (recorder.width as usize) * (recorder.height as usize) * 4;
        while let Some(rep) = recorder.pending_repeats.pop_front() {
            let mut buf = recorder.free_rx.try_recv().unwrap_or_else(|_| Vec::with_capacity(expected));
            if self.renderer.flush_capture_pixels(&mut buf) && rep > 0 {
                if let Some(tx) = recorder.writer_tx.as_ref() {
                    let _ = tx.send((buf, rep));
                }
            }
        }
        drop(recorder.writer_tx.take());
        if let Some(handle) = recorder.writer_handle.take() {
            let _ = handle.join();
        }
        let status = recorder
            .child
            .wait()
            .map_err(|e| format!("Failed waiting for FFmpeg video encoder: {}", e))?;
        self.audio.stop_audio_capture();
        if !status.success() {
            let _ = std::fs::remove_file(&recorder.config.temp_video_path);
            let _ = std::fs::remove_file(&recorder.config.temp_audio_path);
            return Err(format!("FFmpeg video encoder exited with {}", status));
        }
        let out_path = run_video_audio_mux(&recorder.config)?;
        println!("Saved TAS video: {}", out_path.display());
        Ok(out_path)
    }

    // Gets the mouse position in room coordinates
    pub fn get_mouse_in_room(&self) -> (i32, i32) {
        let (x, y) = (self.input.mouse_x(), self.input.mouse_y());
        self.translate_screen_to_room(x, y)
    }

    // Gets the previous mouse position in room coordinates
    pub fn get_mouse_previous_in_room(&self) -> (i32, i32) {
        let (x, y) = (self.input.mouse_x_previous(), self.input.mouse_y_previous());
        self.translate_screen_to_room(x, y)
    }

    // Translates screen coordinates to room coordinates
    pub fn translate_screen_to_room(&self, x: i32, y: i32) -> (i32, i32) {
        if self.room.views_enabled {
            match self.room.views.iter().rev().find(|view| view.visible && view.contains_point(x, y)) {
                Some(view) => view.transform_point(x, y),
                None => match self.room.views.iter().find(|view| view.visible) {
                    Some(view) => view.transform_point(x, y),
                    None => (x, y),
                },
            }
        } else {
            (x, y)
        }
    }

    // Checks for collision between two instances
    pub fn check_collision(&self, i1: usize, i2: usize) -> bool {
        // Don't check for collision with yourself
        if i1 == i2 {
            return false;
        }
        // Get the sprite masks we're going to use and update instances' bbox vars
        let inst1 = self.room.instance_list.get(i1);
        let inst2 = self.room.instance_list.get(i2);
        let sprite1 = self
            .assets
            .sprites
            .get_asset(if inst1.mask_index.get() < 0 { inst1.sprite_index.get() } else { inst1.mask_index.get() })
            .map(|x| x.as_ref());
        let sprite2 = self
            .assets
            .sprites
            .get_asset(if inst2.mask_index.get() < 0 { inst2.sprite_index.get() } else { inst2.mask_index.get() })
            .map(|x| x.as_ref());
        inst1.update_bbox(sprite1);
        inst2.update_bbox(sprite2);

        // First, an AABB. This is specifically matching how it's coded in GM8 runner.
        if inst1.bbox_right < inst2.bbox_left
            || inst2.bbox_right < inst1.bbox_left
            || inst1.bbox_bottom < inst2.bbox_top
            || inst2.bbox_bottom < inst1.bbox_top
        {
            return false;
        }

        // AABB passed - now we do precise pixel checks in the intersection of the two rectangles.
        // Collision cannot be true if either instance does not have a sprite.
        if let (Some(sprite1), Some(sprite2)) = (sprite1, sprite2) {
            if sprite1.colliders.is_empty() || sprite2.colliders.is_empty() {
                return false;
            }
            // Get the colliders we're going to be colliding with
            let collider1 = match if sprite1.per_frame_colliders {
                sprite1
                    .colliders
                    .get((inst1.image_index.get().floor().to_i32().rem_euclid(sprite1.colliders.len() as i32)) as usize)
            } else {
                sprite1.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };

            let collider2 = match if sprite2.per_frame_colliders {
                sprite2
                    .colliders
                    .get((inst2.image_index.get().floor().to_i32().rem_euclid(sprite2.colliders.len() as i32)) as usize)
            } else {
                sprite2.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };

            // round x and y values, and get sin and cos of each angle...
            let x1 = inst1.x.get().round();
            let y1 = inst1.y.get().round();
            let x2 = inst2.x.get().round();
            let y2 = inst2.y.get().round();
            let angle1 = inst1.image_angle.get().to_radians();
            let sin1 = angle1.sin().into_inner();
            let cos1 = angle1.cos().into_inner();
            let angle2 = inst2.image_angle.get().to_radians();
            let sin2 = angle2.sin().into_inner();
            let cos2 = angle2.cos().into_inner();

            // Get intersect rectangle
            let intersect_top = inst1.bbox_top.get().max(inst2.bbox_top.get());
            let intersect_bottom = inst1.bbox_bottom.get().min(inst2.bbox_bottom.get());
            let intersect_left = inst1.bbox_left.get().max(inst2.bbox_left.get());
            let intersect_right = inst1.bbox_right.get().min(inst2.bbox_right.get());

            // Go through each pixel in the intersect
            for intersect_y in intersect_top..=intersect_bottom {
                for intersect_x in intersect_left..=intersect_right {
                    // check precise collisions for this pixel
                    if collider1.check_collision_point_precise(
                        intersect_x,
                        intersect_y,
                        x1.to_i32(),
                        y1.to_i32(),
                        sprite1.origin_x,
                        sprite1.origin_y,
                        inst1.image_xscale.get(),
                        inst1.image_yscale.get(),
                        sin1,
                        cos1,
                    ) && collider2.check_collision_point_precise(
                        intersect_x,
                        intersect_y,
                        x2.to_i32(),
                        y2.to_i32(),
                        sprite2.origin_x,
                        sprite2.origin_y,
                        inst2.image_xscale.get(),
                        inst2.image_yscale.get(),
                        sin2,
                        cos2,
                    ) {
                        return true;
                    }
                }
            }

            false
        } else {
            false
        }
    }

    // Checks if an instance is colliding with a point
    pub fn check_collision_point(&self, inst: usize, x: Real, y: Real, precise: bool) -> bool {
        // Get sprite mask, update bbox
        let inst = self.room.instance_list.get(inst);
        let sprite = self
            .assets
            .sprites
            .get_asset(if inst.mask_index.get() < 0 { inst.sprite_index.get() } else { inst.mask_index.get() })
            .map(|x| x.as_ref());
        inst.update_bbox(sprite);

        // AABB with the point
        if Real::from(inst.bbox_right.get()) < x
            || x < Real::from(inst.bbox_left.get())
            || Real::from(inst.bbox_bottom.get()) < y
            || y < Real::from(inst.bbox_top.get())
        {
            return false;
        }

        // Stop now if precise collision is disabled
        if !precise {
            true
        } else if let Some(sprite) = sprite {
            if sprite.colliders.is_empty() {
                return false;
            }
            // Get collider
            let collider = match if sprite.per_frame_colliders {
                let idx = inst.image_index.get().floor().to_i32().rem_euclid(sprite.colliders.len() as i32) as usize;
                sprite.colliders.get(idx)
            } else {
                sprite.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };
            let angle = inst.image_angle.get().to_radians();
            collider.check_collision_point_precise(
                x.round().to_i32(),
                y.round().to_i32(),
                inst.x.get().round().to_i32(),
                inst.y.get().round().to_i32(),
                sprite.origin_x,
                sprite.origin_y,
                inst.image_xscale.get(),
                inst.image_yscale.get(),
                angle.sin().into_inner(),
                angle.cos().into_inner(),
            )
        } else {
            false
        }
    }

    // Checks if an instance is colliding with a rectangle
    pub fn check_collision_rectangle(&self, inst: usize, x1: i32, y1: i32, x2: i32, y2: i32, precise: bool) -> bool {
        // Get sprite mask, update bbox
        let inst = self.room.instance_list.get(inst);
        let sprite = self
            .assets
            .sprites
            .get_asset(if inst.mask_index.get() < 0 { inst.sprite_index.get() } else { inst.mask_index.get() })
            .map(|x| x.as_ref());
        inst.update_bbox(sprite);

        let rect_left = x1.min(x2);
        let rect_top = y1.min(y2);
        let rect_right = x1.max(x2);
        let rect_bottom = y1.max(y2);

        // AABB with the rectangle
        if inst.bbox_right.get() < rect_left
            || rect_right < inst.bbox_left.get()
            || inst.bbox_bottom.get() < rect_top
            || rect_bottom < inst.bbox_top.get()
        {
            return false;
        }

        // Stop now if precise collision is disabled
        if !precise {
            return true;
        }

        // Can't collide if no sprite or no associated collider
        if let Some(sprite) = sprite {
            if sprite.colliders.is_empty()
                || inst.image_xscale.get() == Real::from(0.0)
                || inst.image_yscale.get() == Real::from(0.0)
            {
                return false;
            }
            // Get collider
            let collider = match if sprite.per_frame_colliders {
                let idx = inst.image_index.get().floor().to_i32().rem_euclid(sprite.colliders.len() as i32) as usize;
                sprite.colliders.get(idx)
            } else {
                sprite.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };

            let inst_x = inst.x.get().round().to_i32();
            let inst_y = inst.y.get().round().to_i32();
            let angle = inst.image_angle.get().to_radians();
            let sin = angle.sin().into_inner();
            let cos = angle.cos().into_inner();

            // Get intersect rectangle
            let intersect_top = inst.bbox_top.get().max(rect_top);
            let intersect_bottom = inst.bbox_bottom.get().min(rect_bottom);
            let intersect_left = inst.bbox_left.get().max(rect_left);
            let intersect_right = inst.bbox_right.get().min(rect_right);

            // Go through each pixel in the intersect
            for intersect_y in intersect_top..=intersect_bottom {
                for intersect_x in intersect_left..=intersect_right {
                    if collider.check_collision_point_precise(
                        intersect_x,
                        intersect_y,
                        inst_x,
                        inst_y,
                        sprite.origin_x,
                        sprite.origin_y,
                        inst.image_xscale.get(),
                        inst.image_yscale.get(),
                        sin,
                        cos,
                    ) {
                        return true;
                    }
                }
            }

            false
        } else {
            false
        }
    }

    pub fn check_collision_ellipse(&self, inst: usize, x1: Real, y1: Real, x2: Real, y2: Real, precise: bool) -> bool {
        // Get sprite mask, update bbox
        let inst = self.room.instance_list.get(inst);
        let sprite = self
            .assets
            .sprites
            .get_asset(if inst.mask_index.get() < 0 { inst.sprite_index.get() } else { inst.mask_index.get() })
            .map(|x| x.as_ref());
        inst.update_bbox(sprite);

        let bbox_left: Real = inst.bbox_left.get().into();
        let bbox_right: Real = inst.bbox_right.get().into();
        let bbox_top: Real = inst.bbox_top.get().into();
        let bbox_bottom: Real = inst.bbox_bottom.get().into();

        let rect_left = x1.min(x2);
        let rect_right = x1.max(x2);
        let rect_top = y1.min(y2);
        let rect_bottom = y1.max(y2);

        // AABB with the rectangle
        if bbox_right + Real::from(1.0) <= rect_left
            || rect_right < bbox_left
            || bbox_bottom + Real::from(1.0) <= rect_top
            || rect_bottom < bbox_top
        {
            return false;
        }

        let rect_left = rect_left.round().to_i32();
        let rect_right = rect_right.round().to_i32();
        let rect_top = rect_top.round().to_i32();
        let rect_bottom = rect_bottom.round().to_i32();

        let ellipse_xcenter = Real::from(rect_right + rect_left) / 2.into();
        let ellipse_ycenter = Real::from(rect_bottom + rect_top) / 2.into();
        let ellipse_xrad = Real::from(rect_right - rect_left) / 2.into();
        let ellipse_yrad = Real::from(rect_bottom - rect_top) / 2.into();

        let point_in_ellipse = |x: Real, y: Real| {
            let x_dist = (x - ellipse_xcenter) / ellipse_xrad;
            let y_dist = (y - ellipse_ycenter) / ellipse_yrad;
            x_dist * x_dist + y_dist * y_dist <= 1.into()
        };

        // The AABB passed, so if the ellipse's center isn't diagonally separated from the instance's bbox,
        // that means the leftmost or rightmost or whatever point of the circle is inside the bbox, so we're colliding.
        if (ellipse_xcenter < bbox_left || ellipse_xcenter > bbox_right)
            && (ellipse_ycenter < bbox_top || ellipse_ycenter > bbox_bottom)
        {
            // If this isn't the case, there can only be collision if the closest corner is inside the ellipse.
            if !point_in_ellipse(bbox_left.into(), bbox_top.into())
                && !point_in_ellipse(bbox_left.into(), bbox_bottom.into())
                && !point_in_ellipse(bbox_right.into(), bbox_top.into())
                && !point_in_ellipse(bbox_right.into(), bbox_bottom.into())
            {
                return false;
            }
        }

        // Stop now if precise collision is disabled
        if !precise {
            return true;
        } else if let Some(sprite) = sprite {
            if sprite.colliders.is_empty() {
                return false;
            }
            // Get collider
            let collider = match if sprite.per_frame_colliders {
                let idx = inst.image_index.get().floor().to_i32().rem_euclid(sprite.colliders.len() as i32) as usize;
                sprite.colliders.get(idx)
            } else {
                sprite.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };

            // Round everything, as GM does
            let inst_x = inst.x.get().round();
            let inst_y = inst.y.get().round();
            let angle = inst.image_angle.get().to_radians();
            let sin = angle.sin().into_inner();
            let cos = angle.cos().into_inner();

            // Get intersect rectangle
            let intersect_top = inst.bbox_top.get().max(rect_top);
            let intersect_bottom = inst.bbox_bottom.get().min(rect_bottom);
            let intersect_left = inst.bbox_left.get().max(rect_left);
            let intersect_right = inst.bbox_right.get().min(rect_right);

            // Go through each pixel in the intersect
            for intersect_y in intersect_top..=intersect_bottom {
                for intersect_x in intersect_left..=intersect_right {
                    // Check if point is in ellipse
                    if point_in_ellipse(intersect_x.into(), intersect_y.into())
                        && collider.check_collision_point_precise(
                            intersect_x,
                            intersect_y,
                            inst_x.to_i32(),
                            inst_y.to_i32(),
                            sprite.origin_x,
                            sprite.origin_y,
                            inst.image_xscale.get(),
                            inst.image_yscale.get(),
                            sin,
                            cos,
                        )
                    {
                        return true;
                    }
                }
            }

            false
        } else {
            false
        }
    }

    pub fn check_collision_line(&self, inst: usize, x1: Real, y1: Real, x2: Real, y2: Real, precise: bool) -> bool {
        // Get sprite mask, update bbox
        let inst = self.room.instance_list.get(inst);
        let sprite = self
            .assets
            .sprites
            .get_asset(if inst.mask_index.get() < 0 { inst.sprite_index.get() } else { inst.mask_index.get() })
            .map(|x| x.as_ref());
        inst.update_bbox(sprite);

        let bbox_left: Real = inst.bbox_left.get().into();
        let bbox_right: Real = inst.bbox_right.get().into();
        let bbox_top: Real = inst.bbox_top.get().into();
        let bbox_bottom: Real = inst.bbox_bottom.get().into();

        let rect_left = x1.min(x2);
        let rect_right = x1.max(x2);
        let rect_top = y1.min(y2);
        let rect_bottom = y1.max(y2);

        // AABB with the rectangle
        if bbox_right + Real::from(1.0) <= rect_left
            || rect_right < bbox_left
            || bbox_bottom + Real::from(1.0) <= rect_top
            || rect_bottom < bbox_top
        {
            return false;
        }

        // Truncate to the line horizontally
        let (mut x1, mut y1, mut x2, mut y2) = if x2 < x1 { (x2, y2, x1, y1) } else { (x1, y1, x2, y2) };
        if x1 < bbox_left {
            y1 = (y2 - y1) * (bbox_left - x1) / (x2 - x1) + y1;
            x1 = bbox_left;
        }
        if x2 > bbox_right + Real::from(1.0) {
            let new_x2 = bbox_right + Real::from(1.0);
            y2 = (y2 - y1) * (new_x2 - x2) / (x2 - x1) + y2;
            x2 = new_x2;
        }

        // Check for overlap
        if (bbox_top > y1 && bbox_top > y2)
            || (y1 >= bbox_bottom + Real::from(1.0) && y2 >= bbox_bottom + Real::from(1.0))
        {
            return false;
        }

        // Stop now if precise collision is disabled
        if !precise {
            return true;
        }

        // Can't collide if no sprite or no associated collider
        if let Some(sprite) = sprite {
            if sprite.colliders.is_empty()
                || inst.image_xscale.get() == Real::from(0.0)
                || inst.image_yscale.get() == Real::from(0.0)
            {
                return false;
            }
            // Get collider
            let collider = match if sprite.per_frame_colliders {
                let idx = inst.image_index.get().floor().to_i32().rem_euclid(sprite.colliders.len() as i32) as usize;
                sprite.colliders.get(idx)
            } else {
                sprite.colliders.first()
            } {
                Some(c) => c,
                None => return false,
            };

            // Round everything, as GM does
            let inst_x = inst.x.get().round();
            let inst_y = inst.y.get().round();
            let angle = inst.image_angle.get().to_radians();
            let sin = angle.sin().into_inner();
            let cos = angle.cos().into_inner();

            let x1 = x1.round().to_i32();
            let y1 = y1.round().to_i32();
            let x2 = x2.round().to_i32();
            let y2 = y2.round().to_i32();

            // Set up the iterator
            let iter_vert = (x2 - x1).abs() < (y2 - y1).abs();
            // If iterating vertically, make sure we're going top to bottom
            let (x1, y1, x2, y2) = if iter_vert && y2 < y1 { (x2, y2, x1, y1) } else { (x1, y1, x2, y2) };
            let point_count = (if iter_vert { y2 - y1 } else { x2 - x1 }) + 1;
            // Helper function for getting points on the line
            let get_point = |i: i32| {
                // Avoid dividing by zero
                if point_count == 1 {
                    return (Real::from(x1), Real::from(y1));
                }
                if iter_vert {
                    let slope = Real::from(x2 - x1) / Real::from(y2 - y1);
                    (Real::from(x1) + Real::from(i) * slope, Real::from(y1 + i))
                } else {
                    let slope = Real::from(y2 - y1) / Real::from(x2 - x1);
                    (Real::from(x1 + i), Real::from(y1) + Real::from(i) * slope)
                }
            };

            for i in 0..point_count {
                // Note this is probably not correct - doesn't use collision_point_precise and x and y are not rounded
                // as they would be if that function was used - check disasm before doing anything else with this code
                let (mut x, mut y) = get_point(i);

                // Transform point to be relative to collider
                x -= inst_x.into();
                y -= inst_y.into();
                util::rotate_around_center(x.as_mut_ref(), y.as_mut_ref(), sin, cos);
                let x = (Real::from(sprite.origin_x) + (x / inst.image_xscale.get()).floor()).to_i32();
                let y = (Real::from(sprite.origin_y) + (y / inst.image_yscale.get()).floor()).to_i32();

                // And finally, look up this point in the collider
                if x >= collider.bbox_left as i32
                    && y >= collider.bbox_top as i32
                    && x <= collider.bbox_right as i32
                    && y <= collider.bbox_bottom as i32
                    && collider.data.get((y as usize * collider.width as usize) + x as usize).copied().unwrap_or(false)
                {
                    return true;
                }
            }
            false
        } else {
            false
        }
    }

    // Checks if an instance is colliding with any solid, returning the solid if it is, otherwise None
    pub fn check_collision_solid(&self, inst: usize) -> Option<usize> {
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(target) = iter.next(&self.room.instance_list) {
            if self.room.instance_list.get(target).solid.get() {
                if self.check_collision(inst, target) {
                    return Some(target);
                }
            }
        }
        None
    }

    // Checks if an instance is colliding with any instance, returning the target if it is, otherwise None
    pub fn check_collision_any(&self, inst: usize) -> Option<usize> {
        let mut iter = self.room.instance_list.iter_by_drawing();
        while let Some(target) = iter.next(&self.room.instance_list) {
            if inst != target {
                if self.check_collision(inst, target) {
                    return Some(target);
                }
            }
        }
        None
    }

    /// Finds an instance that matches the predicate.
    /// `object_id` can be -3 for `all`, an object ID, or an instance ID.
    /// The predicate should take an instance handle as an argument, and return true if it matches.
    pub fn find_instance_with(&self, object_id: i32, pred: impl Fn(usize) -> bool) -> Option<usize> {
        match object_id {
            gml::ALL => {
                let mut iter = self.room.instance_list.iter_by_drawing();
                loop {
                    match iter.next(&self.room.instance_list) {
                        Some(handle) => {
                            if pred(handle) {
                                break Some(handle);
                            }
                        },
                        None => break None,
                    }
                }
            },
            _ if object_id < 0 => None,
            object_id if object_id < 100000 => {
                let mut iter = self.room.instance_list.iter_by_identity(object_id);
                loop {
                    match iter.next(&self.room.instance_list) {
                        Some(handle) => {
                            if pred(handle) {
                                break Some(handle);
                            }
                        },
                        None => break None,
                    }
                }
            },
            instance_id => {
                if let Some(handle) = self.room.instance_list.get_by_instid(instance_id) {
                    if self.room.instance_list.get(handle).is_active() && pred(handle) {
                        Some(handle)
                    } else {
                        None
                    }
                } else {
                    None
                }
            },
        }
    }
}

pub trait GetAsset<T> {
    fn get_asset(&self, index: ID) -> Option<&T>;
    fn get_asset_mut(&mut self, index: ID) -> Option<&mut T>;
}

impl<T> GetAsset<T> for Vec<Option<T>> {
    fn get_asset(&self, index: ID) -> Option<&T> {
        self.get(usize::try_from(index).ok()?)?.as_ref()
    }

    fn get_asset_mut(&mut self, index: ID) -> Option<&mut T> {
        self.get_mut(usize::try_from(index).ok()?)?.as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_video_encoder_args, build_video_encoder_args_with_backend, detect_best_video_encoder,
        run_video_audio_mux, VideoCaptureConfig, VideoEncoderBackend, VideoFormat,
    };
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn mux_publish_keeps_recoverable_files_until_success() {
        let root = std::env::temp_dir().join(format!("opengmk_mux_test_{}", super::video_temp_id().unwrap()));
        std::fs::create_dir(&root).unwrap();
        let cfg = VideoCaptureConfig {
            ffmpeg_bin: root.join("missing-ffmpeg"), output_path: root.join("out.mp4"),
            temp_video_path: root.join("video.mp4"), temp_audio_path: root.join("audio.m4a"),
            format: VideoFormat::Mp4, stop_at_frame: None, auto_close_when_done: false,
        };
        std::fs::write(&cfg.output_path, b"old video").unwrap();
        std::fs::write(&cfg.temp_video_path, b"video stream").unwrap();
        std::fs::write(&cfg.temp_audio_path, b"audio stream").unwrap();
        assert!(run_video_audio_mux(&cfg).is_err()); // failed to launch
        assert!(super::publish_video_mux(&cfg, |path| {
            assert_ne!(path, cfg.output_path);
            std::fs::write(path, b"partial mux").unwrap();
            Err("mux failed".into())
        }).is_err());
        assert!(super::publish_video_mux(&cfg, |_| Ok(())).is_err()); // empty output
        assert_eq!(std::fs::read(&cfg.output_path).unwrap(), b"old video");
        assert_eq!(std::fs::read(&cfg.temp_video_path).unwrap(), b"video stream");
        assert_eq!(std::fs::read(&cfg.temp_audio_path).unwrap(), b"audio stream");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
        assert_eq!(super::publish_video_mux(&cfg, |path| {
            std::fs::write(path, b"complete mux").map_err(|e| e.to_string())
        }).unwrap(), cfg.output_path);
        assert_eq!(std::fs::read(&cfg.output_path).unwrap(), b"complete mux");
        assert!(!cfg.temp_video_path.exists() && !cfg.temp_audio_path.exists());
        std::fs::remove_file(&cfg.output_path).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn video_encoder_args_use_sharp_integer_scaling_and_high_quality() {
        let dummy_cfg = |fmt: VideoFormat, ext: &str| VideoCaptureConfig {
            ffmpeg_bin: PathBuf::from("ffmpeg"),
            output_path: PathBuf::from(format!("out.{}", ext)),
            temp_video_path: PathBuf::from(format!("tmp.{}", ext)),
            temp_audio_path: PathBuf::from("tmp.m4a"),
            format: fmt,
            stop_at_frame: None,
            auto_close_when_done: true,
        };
        let to_strings = |args: Vec<std::ffi::OsString>| -> Vec<String> {
            args.into_iter().map(|s| s.to_string_lossy().into_owned()).collect()
        };

        let mp4_small = to_strings(build_video_encoder_args(&dummy_cfg(VideoFormat::Mp4, "mp4"), 800, 608));
        assert!(mp4_small.iter().any(|s| s.contains("scale=iw*2:ih*2:flags=neighbor")));
        assert!(mp4_small.windows(2).any(|w| w == ["-filter_threads", "4"]));
        assert!(mp4_small.windows(2).any(|w| w == ["-preset", "veryfast"]));
        assert!(mp4_small.windows(2).any(|w| w == ["-crf", "9"]));
        assert!(mp4_small.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(mp4_small.iter().any(|s| s.contains("bt709")));
        assert!(mp4_small.iter().any(|s| s.contains("deblock=-1,-1")));

        let mkv_small = to_strings(build_video_encoder_args(&dummy_cfg(VideoFormat::Mkv, "mkv"), 800, 608));
        assert!(mkv_small.iter().any(|s| s.contains("scale=iw*2:ih*2:flags=neighbor")));
        assert!(mkv_small.windows(2).any(|w| w == ["-filter_threads", "4"]));
        assert!(mkv_small.windows(2).any(|w| w == ["-preset", "veryfast"]));
        assert!(mkv_small.windows(2).any(|w| w == ["-crf", "7"]));
        assert!(mkv_small.windows(2).any(|w| w == ["-pix_fmt", "yuv444p"]));
        assert!(mkv_small.iter().any(|s| s.contains("bt709")));

        let mp4_hd = to_strings(build_video_encoder_args(&dummy_cfg(VideoFormat::Mp4, "mp4"), 1920, 1080));
        assert!(!mp4_hd.iter().any(|s| s.contains("scale=iw*2:ih*2")));
    }

    #[test]
    fn video_encoder_args_nvenc_and_bounds_guard() {
        let dummy_cfg = |fmt: VideoFormat, ext: &str| VideoCaptureConfig {
            ffmpeg_bin: PathBuf::from("ffmpeg"),
            output_path: PathBuf::from(format!("out.{}", ext)),
            temp_video_path: PathBuf::from(format!("tmp.{}", ext)),
            temp_audio_path: PathBuf::from("tmp.m4a"),
            format: fmt,
            stop_at_frame: None,
            auto_close_when_done: true,
        };
        let to_strings = |args: Vec<std::ffi::OsString>| -> Vec<String> {
            args.into_iter().map(|s| s.to_string_lossy().into_owned()).collect()
        };

        let nv_mp4 = to_strings(build_video_encoder_args_with_backend(
            &dummy_cfg(VideoFormat::Mp4, "mp4"),
            800,
            608,
            VideoEncoderBackend::Nvenc,
        ));
        assert!(nv_mp4.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(nv_mp4.windows(2).any(|w| w == ["-cq", "12"]));
        assert!(nv_mp4.windows(2).any(|w| w == ["-bf", "3"]));
        assert!(nv_mp4.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(nv_mp4.iter().any(|s| s.contains("scale=iw*2:ih*2:flags=neighbor")));
        assert!(nv_mp4.iter().any(|s| s.contains("bt709")));

        let nv_mkv = to_strings(build_video_encoder_args_with_backend(
            &dummy_cfg(VideoFormat::Mkv, "mkv"),
            800,
            608,
            VideoEncoderBackend::Nvenc,
        ));
        assert!(nv_mkv.windows(2).any(|w| w == ["-c:v", "h264_nvenc"]));
        assert!(nv_mkv.windows(2).any(|w| w == ["-cq", "10"]));
        assert!(!nv_mkv.iter().any(|s| s == "-bf"));
        assert!(nv_mkv.windows(2).any(|w| w == ["-pix_fmt", "yuv444p"]));
        assert!(nv_mkv.iter().any(|s| s.contains("scale=iw*2:ih*2:flags=neighbor")));
        assert!(nv_mkv.iter().any(|s| s.contains("bt709")));

        // Tiny resolutions upscale to < 160x128 so NVENC must not be selected.
        assert_eq!(
            detect_best_video_encoder(&dummy_cfg(VideoFormat::Mp4, "mp4"), 16, 16),
            VideoEncoderBackend::Libx264
        );
    }

    #[test]
    #[ignore = "requires FFmpeg with libx264, AAC and FLAC; run the optional FFmpeg integration tests"]
    fn ffmpeg_end_to_end_encodes_and_muxes_both_mp4_and_mkv() {
        // Match the recorder: closing a temporary console can interrupt an encoder on Windows.
        let encoder = |cfg: &VideoCaptureConfig| {
            let mut cmd = Command::new(&cfg.ffmpeg_bin);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            cmd
        };
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("opengmk_fftest_{}", nanos));
        std::fs::create_dir_all(&root).unwrap();

        for format in [VideoFormat::Mp4, VideoFormat::Mkv] {
            for (name, w, h, use_detected_backend) in [
                ("tas_recording_cpu", 16u32, 16u32, false),
                ("tas_recording_best", 320u32, 240u32, true),
            ] {
                let out_path = root.join(format!("{}.{}", name, format.extension()));
                let cfg = VideoCaptureConfig::new(Path::new("."), &root, out_path.clone(), None, true)
                    .expect("FFmpeg must be resolvable for end-to-end video export test");
                assert_eq!(cfg.format, format);

                let backend = if use_detected_backend {
                    detect_best_video_encoder(&cfg, w, h)
                } else {
                    VideoEncoderBackend::Libx264
                };

                let mut vcmd = encoder(&cfg);
                vcmd.args(build_video_encoder_args_with_backend(&cfg, w, h, backend))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let mut vchild = vcmd.spawn().expect("spawn video ffmpeg");
                {
                    let stdin = vchild.stdin.as_mut().unwrap();
                    let frame = [255u8, 40, 40, 255].repeat((w * h) as usize);
                    for _ in 0..10 {
                        stdin.write_all(&frame).unwrap();
                    }
                }
                drop(vchild.stdin.take());
                assert!(vchild.wait().unwrap().success());

                let mut acmd = encoder(&cfg);
                acmd.args([
                    "-y",
                    "-f",
                    "s16le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-i",
                    "-",
                    "-vn",
                ]);
                match format {
                    VideoFormat::Mp4 => acmd.args(["-c:a", "aac", "-b:a", "320k"]),
                    VideoFormat::Mkv => acmd.args(["-c:a", "flac", "-compression_level", "1"]),
                };
                acmd.arg(&cfg.temp_audio_path)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let mut achild = acmd.spawn().expect("spawn audio ffmpeg");
                {
                    let stdin = achild.stdin.as_mut().unwrap();
                    let pcm = vec![0u8; 10 * (48000 / 50) * 2 * 2];
                    stdin.write_all(&pcm).unwrap();
                }
                drop(achild.stdin.take());
                assert!(achild.wait().unwrap().success());

                let muxed = run_video_audio_mux(&cfg).expect("mux must succeed");
                assert_eq!(muxed, out_path);
                let data = std::fs::read(&out_path).expect("output video exists");
                assert!(data.len() > 256, "video too small: {} bytes", data.len());
                assert!(!cfg.temp_video_path.exists());
                assert!(!cfg.temp_audio_path.exists());
                match format {
                    VideoFormat::Mp4 => assert_eq!(&data[4..8], b"ftyp"),
                    VideoFormat::Mkv => assert_eq!(&data[0..4], &[0x1A, 0x45, 0xDF, 0xA3]),
                }
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn triple_pbo_ring_fifo_order_invariants() {
        fn sim_sequence(frames: &[u32]) -> Vec<u32> {
            let mut slots = [0u32; 3];
            let mut write_idx = 0usize;
            let mut queued = 0usize;
            let mut pending_repeats = std::collections::VecDeque::new();
            let mut out = Vec::new();

            for &f in frames {
                slots[write_idx] = f;
                let drained = if queued >= 2 {
                    let read_idx = (write_idx + 3 - queued) % 3;
                    Some(slots[read_idx])
                } else {
                    None
                };
                if let Some(val) = drained {
                    let rep = pending_repeats.pop_front().unwrap();
                    out.push(val);
                    assert_eq!(val, rep);
                } else {
                    queued += 1;
                }
                write_idx = (write_idx + 1) % 3;
                pending_repeats.push_back(f);
            }

            while let Some(rep) = pending_repeats.pop_front() {
                assert!(queued > 0);
                let read_idx = (write_idx + 3 - queued) % 3;
                let val = slots[read_idx];
                queued -= 1;
                out.push(val);
                assert_eq!(val, rep);
            }
            assert_eq!(queued, 0);
            out
        }

        assert_eq!(sim_sequence(&[10]), vec![10]);
        assert_eq!(sim_sequence(&[10, 20]), vec![10, 20]);
        assert_eq!(sim_sequence(&[1, 2, 3, 4, 5]), vec![1, 2, 3, 4, 5]);
    }
}

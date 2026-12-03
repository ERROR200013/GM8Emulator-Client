#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod action;
mod asset;
pub mod client_settings;
pub mod discord_rpc;
mod game;
mod gml;
mod handleman;
mod imgui_key_utils;
mod imgui_utils;
mod input;
mod instance;
mod instancelist;
mod launcher;
mod math;
mod render;
mod tile;
mod types;
mod util;
mod win_dialogs;

use game::{
    recording::{SessionExit, WorkspaceTab},
    savestate::{self, SaveState},
    Game, GameClock, PlayType, Replay, VideoCaptureConfig, VideoFormat,
};
use launcher::LaunchRequest;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
};

const EXIT_SUCCESS: i32 = 0;
const EXIT_FAILURE: i32 = 1;

fn help(argv0: &str, opts: getopts::Options) {
    print!(
        "{}",
        opts.usage(&format!(
            "Usage: {} [FILE] [options]\nRun with no arguments to open the OpenGMK GUI Client.",
            match Path::new(argv0).file_name() {
                Some(file) => file.to_str().unwrap_or(argv0),
                None => argv0,
            }
        ))
    );
}

fn find_or_create_project_temp_dir(proj_path: &Path) -> PathBuf {
    std::fs::read_dir(proj_path)
        .ok()
        .and_then(|iter| {
            iter.filter_map(|x| x.ok())
                .find(|p| {
                    p.metadata().ok().filter(|m| m.is_dir()).is_some()
                        && p.file_name().to_str().filter(|s| s.starts_with("gm_ttt_")).is_some()
                })
                .map(|entry| entry.path())
        })
        .unwrap_or_else(|| {
            let mut random_int = [0u8; 4];
            getrandom::getrandom(&mut random_int).expect("Couldn't generate a random number");
            let path = [
                proj_path.to_path_buf(),
                format!("gm_ttt_{}", u32::from_le_bytes(random_int) % 100000).into(),
            ]
            .iter()
            .collect();
            if let Err(e) = std::fs::create_dir_all(&path) {
                println!("Could not create temp folder: {}", e);
                println!("If this game uses the temp folder, it will most likely crash.");
            }
            path
        })
}

fn load_replay_arg(filepath: &PathBuf) -> Result<(Replay, String, Option<SaveState>, Option<PathBuf>), String> {
    let source_name = filepath.file_name().and_then(|n| n.to_str()).unwrap_or("replay").to_owned();
    let source_dir = filepath.parent().map(Path::to_path_buf);
    match filepath.extension().and_then(|x| x.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("bin") => match SaveState::from_file(filepath, &mut savestate::Buffer::new()) {
            Ok(state) => {
                let rep = state.clone().into_replay();
                Ok((rep, source_name, Some(state), source_dir))
            },
            Err(e) => Err(format!("couldn't load {:?}: {:?}", filepath, e)),
        },
        Some(ext) if ext.eq_ignore_ascii_case("gmtas") => match Replay::from_file(filepath) {
            Ok(rep) => Ok((rep, source_name, None, source_dir)),
            Err(e) => Err(format!("couldn't load {:?}: {:?}", filepath, e)),
        },
        _ => Err("unknown filetype for replay, expected '.bin' or '.gmtas'".into()),
    }
}

fn resolve_project_for_replay(projects_root: &Path, game_file: &Path, replay_file: &Path) -> PathBuf {
    if let Some(parent) = replay_file.parent() {
        let has_cfg = parent.join("project.cfg").is_file();
        let in_projects_dir = parent
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("projects"))
            .unwrap_or(false);
        if has_cfg || in_projects_dir {
            return parent.to_path_buf();
        }
    }
    let stem = game_file.file_stem().and_then(|s| s.to_str()).unwrap_or("tas_project");
    let sanitized: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let dir_name = if sanitized.trim_matches('_').is_empty() {
        "tas_project".to_owned()
    } else {
        format!("{}_tas", sanitized)
    };
    projects_root.join(dir_name)
}

pub fn default_video_output_path(
    projects_root: &Path,
    game_file: &Path,
    replay_file: &Path,
    format: VideoFormat,
) -> PathBuf {
    let proj_dir = resolve_project_for_replay(projects_root, game_file, replay_file);
    let raw_stem = replay_file.file_stem().and_then(|s| s.to_str()).unwrap_or("tas_recording");
    let stem = if raw_stem.eq_ignore_ascii_case("save")
        || raw_stem.eq_ignore_ascii_case("backup")
        || raw_stem.eq_ignore_ascii_case("ingame_preview")
    {
        "tas_recording".to_owned()
    } else {
        let sanitized: String = raw_stem
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        if sanitized.trim_matches('_').is_empty() {
            "tas_recording".to_owned()
        } else {
            format!("{}_tas", sanitized)
        }
    };
    proj_dir.join(format!("{}.{}", stem, format.extension()))
}

fn find_existing_project_temp_dir(replay_file: &Path) -> Option<PathBuf> {
    let mut dirs_to_check = Vec::new();
    if let Some(parent) = replay_file.parent() {
        dirs_to_check.push(parent.to_path_buf());
        if parent.file_name().and_then(|n| n.to_str()).map(|n| n.eq_ignore_ascii_case("backups")).unwrap_or(false) {
            if let Some(grand) = parent.parent() {
                dirs_to_check.push(grand.to_path_buf());
            }
        }
    }

    for dir in dirs_to_check {
        let has_cfg = dir.join("project.cfg").is_file();
        let in_projects_dir = dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("projects"))
            .unwrap_or(false);
        if !has_cfg && !in_projects_dir {
            continue;
        }
        let mut matches: Vec<PathBuf> = fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.metadata().ok().map(|m| m.is_dir()).unwrap_or(false)
                    && entry
                        .file_name()
                        .to_str()
                        .map(|s| s.starts_with("gm_ttt_"))
                        .unwrap_or(false)
            })
            .map(|entry| entry.path())
            .collect();
        matches.sort();
        if let Some(found) = matches.into_iter().next() {
            return Some(found);
        }
    }
    None
}

enum SessionKind {
    Record {
        project_path: PathBuf,
        pause: bool,
        start_save_path: Option<PathBuf>,
        initial_tab: WorkspaceTab,
        initial_replay: Option<(Replay, String, Option<SaveState>, Option<PathBuf>)>,
        persist_project: bool,
        fast_forward_to: Option<usize>,
        output_bin: Option<PathBuf>,
    },
    InGameReplay {
        replay: Replay,
        display_title: String,
        output_bin: Option<PathBuf>,
        start_save_path: Option<PathBuf>,
        project_temp_dir: Option<PathBuf>,
        video_capture: Option<VideoCaptureConfig>,
        frame_limiter: bool,
        frame_limit_at: usize,
        return_to_launcher: bool,
    },
    Normal {
        frame_limiter: bool,
        spoof_time: bool,
        video_capture: Option<VideoCaptureConfig>,
        frame_limit_at: usize,
    },
}

fn run_game_session(
    file_path: &Path,
    game_args: Vec<String>,
    strict: bool,
    multithread: bool,
    verbose: bool,
    exe_dir: &Path,
    discord_rpc: &discord_rpc::DiscordRpcClient,
    kind: SessionKind,
) -> Result<SessionExit, String> {
    let mut file = fs::read(file_path).map_err(|err| format!("failed to open '{}': {}", file_path.display(), err))?;

    if verbose {
        println!("loading '{}'...", file_path.display());
    }

    #[rustfmt::skip]
    let assets = gm8exe::reader::from_exe(
        &mut file,
        if verbose { Some(|s: &str| println!("{}", s)) } else { None },
        strict,
        multithread,
    )
    .map_err(|err| format!("failed to load '{}' - {}", file_path.display(), err))?;

    let absolute_path = file_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve game path: {}", e))?;

    let encoding = encoding_rs::SHIFT_JIS;

    match kind {
        SessionKind::Record {
            project_path,
            pause,
            start_save_path,
            initial_tab,
            initial_replay,
            persist_project,
            fast_forward_to,
            output_bin,
        } => {
            let temp_dir = persist_project.then(|| find_or_create_project_temp_dir(&project_path));
            let mut components = Game::launch(
                assets,
                absolute_path,
                game_args,
                temp_dir,
                encoding,
                false,
                0,
                None,
                PlayType::Record,
            )
            .map_err(|e| format!("Failed to launch game: {}", e))?;

            components.clock = GameClock::SpoofedNanos(gml::datetime::now_as_nanos());
            let exit = components.run_studio(
                project_path,
                pause,
                start_save_path.as_ref(),
                initial_tab,
                initial_replay,
                persist_project,
                exe_dir,
                fast_forward_to,
                output_bin.as_ref(),
                Some(discord_rpc),
            );
            Ok(exit)
        },
        SessionKind::InGameReplay {
            replay,
            display_title,
            output_bin,
            start_save_path,
            project_temp_dir,
            video_capture,
            frame_limiter,
            frame_limit_at,
            return_to_launcher,
        } => {
            let client_settings = client_settings::ClientSettings::load_or_default(exe_dir);
            let components = Game::launch(
                assets,
                absolute_path,
                game_args,
                project_temp_dir.clone(),
                encoding,
                frame_limiter,
                frame_limit_at,
                video_capture,
                PlayType::Replay,
            )
            .map_err(|e| format!("Failed to launch game: {}", e))?;

            let temp_dir: PathBuf = components.decode_str(components.temp_directory.as_ref()).into_owned().into();
            let files_to_delete = components
                .included_files
                .iter()
                .filter(|i| i.remove_at_end)
                .map(|i| PathBuf::from(components.decode_str(i.name.as_ref()).into_owned()))
                .collect::<Vec<_>>();

            let result = components.replay(
                replay,
                output_bin,
                start_save_path.as_ref(),
                Some(discord_rpc),
                &client_settings.discord_rpc,
                &display_title,
            );
            for f in files_to_delete {
                let _ = fs::remove_file(f);
            }
            if project_temp_dir.is_none() {
                let _ = fs::remove_dir_all(temp_dir);
            }
            result
                .map(|()| {
                    if return_to_launcher {
                        SessionExit::ReturnToLauncher
                    } else {
                        SessionExit::Quit
                    }
                })
                .map_err(|e| format!("Runtime error: {}", e))
        },
        SessionKind::Normal {
            frame_limiter,
            spoof_time,
            video_capture,
            frame_limit_at,
        } => {
            let client_settings = client_settings::ClientSettings::load_or_default(exe_dir);
            let mut components = Game::launch(
                assets,
                absolute_path,
                game_args,
                None,
                encoding,
                frame_limiter,
                frame_limit_at,
                video_capture,
                PlayType::Normal,
            )
            .map_err(|e| format!("Failed to launch game: {}", e))?;

            let temp_dir: PathBuf = components.decode_str(components.temp_directory.as_ref()).into_owned().into();
            let files_to_delete = components
                .included_files
                .iter()
                .filter(|i| i.remove_at_end)
                .map(|i| PathBuf::from(components.decode_str(i.name.as_ref()).into_owned()))
                .collect::<Vec<_>>();

            components.clock = if spoof_time {
                GameClock::SpoofedNanos(gml::datetime::now_as_nanos())
            } else {
                GameClock::StartupEpoch(std::time::Instant::now())
            };
            let result = components.run(Some(discord_rpc), &client_settings.discord_rpc);
            for f in files_to_delete {
                let _ = fs::remove_file(f);
            }
            let _ = fs::remove_dir_all(temp_dir);
            match result {
                Ok(true) => Ok(SessionExit::Quit),
                Ok(false) => Ok(SessionExit::ReturnToLauncher),
                Err(e) => Err(format!("Runtime error: {}", e)),
            }
        },
    }
}

fn run_gui_client(exe_dir: &Path, initial_cwd: &Path, discord_rpc: &discord_rpc::DiscordRpcClient) -> i32 {
    let mut last_error: Option<String> = None;
    let mut last_notice: Option<(String, Option<PathBuf>)> = None;
    loop {
        let _ = env::set_current_dir(initial_cwd);
        let req = match launcher::run_launcher(exe_dir, last_error.as_deref(), last_notice.as_ref(), discord_rpc) {
            Ok(Some(req)) => {
                last_error = None;
                last_notice = None;
                req
            },
            Ok(None) => return EXIT_SUCCESS,
            Err(err) => {
                win_dialogs::show_error_box("OpenGMK Launcher Error", &err);
                return EXIT_FAILURE;
            },
        };

        let mut pending_notice_on_return: Option<(String, Option<PathBuf>)> = None;
        let result = match req {
            LaunchRequest::Record {
                game_exe,
                project_path,
                pause_read_only,
            } => {
                let args = vec![game_exe.to_string_lossy().into_owned()];
                run_game_session(
                    &game_exe,
                    args,
                    false,
                    true,
                    false,
                    exe_dir,
                    discord_rpc,
                    SessionKind::Record {
                        project_path,
                        pause: pause_read_only,
                        start_save_path: None,
                        initial_tab: WorkspaceTab::Record,
                        initial_replay: None,
                        persist_project: true,
                        fast_forward_to: None,
                        output_bin: None,
                    },
                )
            },
            LaunchRequest::ReplayInTasEditor {
                game_exe,
                replay_path,
                start_save_path,
            } => match load_replay_arg(&replay_path) {
                Ok(loaded_replay) => {
                    let args = vec![game_exe.to_string_lossy().into_owned()];
                    let project_path =
                        resolve_project_for_replay(&exe_dir.join("projects"), &game_exe, &replay_path);
                    run_game_session(
                        &game_exe,
                        args,
                        false,
                        true,
                        false,
                        exe_dir,
                        discord_rpc,
                        SessionKind::Record {
                            project_path,
                            pause: false,
                            start_save_path,
                            initial_tab: WorkspaceTab::Replay,
                            initial_replay: Some(loaded_replay),
                            persist_project: true,
                            fast_forward_to: None,
                            output_bin: None,
                        },
                    )
                },
                Err(e) => Err(e),
            },
            LaunchRequest::ReplayInGame {
                game_exe,
                replay_path,
                start_save_path,
                frame_limiter,
            } => match load_replay_arg(&replay_path) {
                Ok((replay, source_name, _bin_state, _source_dir)) => {
                    let args = vec![game_exe.to_string_lossy().into_owned()];
                    let project_temp_dir = find_existing_project_temp_dir(&replay_path);
                    run_game_session(
                        &game_exe,
                        args,
                        false,
                        true,
                        false,
                        exe_dir,
                        discord_rpc,
                        SessionKind::InGameReplay {
                            replay,
                            display_title: source_name,
                            output_bin: None,
                            start_save_path,
                            project_temp_dir,
                            video_capture: None,
                            frame_limiter,
                            frame_limit_at: 0,
                            return_to_launcher: true,
                        },
                    )
                },
                Err(e) => Err(e),
            },
            LaunchRequest::VideoDump {
                game_exe,
                replay_path,
                start_save_path,
                output_video_path,
                unlock_fps,
                stop_at_frame,
                output_bin,
            } => match load_replay_arg(&replay_path)
                .and_then(|(replay, source_name, _, _)| {
                    VideoCaptureConfig::new(
                        exe_dir,
                        initial_cwd,
                        output_video_path.clone(),
                        stop_at_frame,
                        true,
                    )
                    .map(|vc| (replay, source_name, vc))
                }) {
                Ok((replay, source_name, vc)) => {
                    let final_out = vc.output_path.clone();
                    let folder = final_out.parent().map(Path::to_path_buf);
                    pending_notice_on_return = Some((final_out.display().to_string(), folder));
                    let args = vec![game_exe.to_string_lossy().into_owned()];
                    let project_temp_dir = find_existing_project_temp_dir(&replay_path);
                    run_game_session(
                        &game_exe,
                        args,
                        false,
                        true,
                        false,
                        exe_dir,
                        discord_rpc,
                        SessionKind::InGameReplay {
                            replay,
                            display_title: source_name,
                            output_bin,
                            start_save_path,
                            project_temp_dir,
                            video_capture: Some(vc),
                            frame_limiter: !unlock_fps,
                            frame_limit_at: 0,
                            return_to_launcher: true,
                        },
                    )
                },
                Err(e) => Err(e),
            },
            LaunchRequest::PlayNormal {
                game_exe,
                frame_limiter,
                spoof_time,
            } => {
                let args = vec![game_exe.to_string_lossy().into_owned()];
                run_game_session(
                    &game_exe,
                    args,
                    false,
                    true,
                    false,
                    exe_dir,
                    discord_rpc,
                    SessionKind::Normal {
                        frame_limiter,
                        spoof_time,
                        video_capture: None,
                        frame_limit_at: 0,
                    },
                )
            },
        };

        match result {
            Ok(SessionExit::ReturnToLauncher) => {
                last_notice = pending_notice_on_return;
                continue;
            },
            Ok(SessionExit::Quit) => return EXIT_SUCCESS,
            Err(err) => {
                win_dialogs::show_error_box("OpenGMK Error", &err);
                last_error = Some(err);
            },
        }
    }
}

fn main() {
    process::exit(xmain());
}

fn xmain() -> i32 {
    let args: Vec<String> = env::args().collect();
    let initial_cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| initial_cwd.clone());
    let discord_rpc = discord_rpc::DiscordRpcClient::new();

    if args.len() < 2 {
        return run_gui_client(&exe_dir, &initial_cwd, &discord_rpc);
    }

    let has_console = win_dialogs::try_attach_parent_console();
    let process = args[0].clone();

    let mut opts = getopts::Options::new();
    opts.optflag("h", "help", "prints this help message");
    opts.optflag("s", "strict", "enable various data integrity checks");
    opts.optflag("t", "singlethread", "parse gamedata synchronously");
    opts.optflag("v", "verbose", "enables verbose logging");
    opts.optflag("r", "realtime", "disables clock spoofing");
    opts.optflag("c", "capture", "captures a recording");
    opts.optopt("V", "video-out", "render replay/game video to .mp4 or .mkv file", "FILE");
    opts.optopt("", "stop-frame", "stop video capture / replay at frame index", "FRAME");
    opts.optflag("g", "ingame-replay", "plays the replay file directly inside the standalone game window");
    opts.optflagopt("l", "no-framelimit-until", "disables the frame-limiter until specified frame", "FRAME");
    opts.optopt("n", "project-name", "name of TAS project to create or load", "NAME");
    opts.optopt("f", "replay-file", "path to savestate file to replay", "FILE");
    opts.optopt("o", "output-file", "output savestate name in replay mode", "FILE.bin");
    opts.optmulti("a", "game-arg", "argument to pass to the game", "ARG");
    opts.optflagopt("p", "start-save", "Either loads the savestate specified after this parameter or starts at the first frame. If a .gmtas is specified by -f this will start the replay from this savestate instead", "savestate");

    let matches = match opts.parse(&args[1..]) {
        Ok(matches) => matches,
        Err(fail) => {
            use getopts::Fail::*;
            let msg = match fail {
                ArgumentMissing(arg) => format!("missing argument {}", arg),
                UnrecognizedOption(opt) => format!("unrecognized option {}", opt),
                OptionMissing(opt) => format!("missing option {}", opt),
                OptionDuplicated(opt) => format!("duplicated option {}", opt),
                UnexpectedArgument(arg) => format!("unexpected argument {}", arg),
            };
            eprintln!("{}", msg);
            if !has_console {
                win_dialogs::show_error_box("OpenGMK Error", &msg);
            }
            return EXIT_FAILURE;
        },
    };

    if matches.opt_present("h") {
        help(&process, opts);
        return EXIT_SUCCESS;
    }

    let strict = matches.opt_present("s");
    let multithread = !matches.opt_present("t");
    let spoof_time = !matches.opt_present("r");
    let capture_recording = matches.opt_present("c");
    let video_out_arg = matches.opt_str("V").map(PathBuf::from);
    let stop_at_frame = match matches.opt_str("stop-frame") {
        Some(s) => match s.trim().parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            Ok(_) => None,
            Err(_) => {
                let msg = format!("invalid --stop-frame argument: {}", s);
                eprintln!("{}", msg);
                if !has_console {
                    win_dialogs::show_error_box("OpenGMK Error", &msg);
                }
                return EXIT_FAILURE;
            },
        },
        None => None,
    };
    let ingame_replay = matches.opt_present("g");
    let frame_limit_at = matches
        .opt_str("l")
        .map(|frame| frame.parse::<usize>().expect("invalid -l frame argument"))
        .unwrap_or(0);
    let frame_limiter = !matches.opt_present("l");
    let verbose = matches.opt_present("v");
    let output_bin = matches.opt_str("o").map(PathBuf::from);
    let pause = matches.opt_present("p");
    let start_save_path = matches.opt_str("p").map(PathBuf::from);
    let project_path = matches.opt_str("n").map(|name| {
        let mut p = initial_cwd.clone();
        p.push("projects");
        p.push(name);
        p
    });

    if let Some(bin) = &output_bin {
        if bin.extension().and_then(|x| x.to_str()) != Some("bin") {
            eprintln!("invalid output file for -o: must be a .bin file");
            return EXIT_FAILURE;
        }
    }

    let replay_arg_path = matches.opt_str("f").map(PathBuf::from);
    let loaded_replay = match replay_arg_path
        .as_ref()
        .map(load_replay_arg)
        .transpose()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}", e);
            if !has_console {
                win_dialogs::show_error_box("OpenGMK Error", &e);
            }
            return EXIT_FAILURE;
        },
    };

    let input = {
        if matches.free.len() == 1 {
            &matches.free[0]
        } else if matches.free.len() > 1 {
            let msg = format!("unexpected second input {}", matches.free[1]);
            eprintln!("{}", msg);
            if !has_console {
                win_dialogs::show_error_box("OpenGMK Error", &msg);
            }
            return EXIT_FAILURE;
        } else {
            let msg = "no input file";
            eprintln!("{}", msg);
            if !has_console {
                win_dialogs::show_error_box("OpenGMK Error", msg);
            }
            return EXIT_FAILURE;
        }
    };

    let mut game_args = matches.opt_strs("game-arg");
    game_args.insert(0, input.to_string());

    let file_path = Path::new(&input);
    let projects_root = initial_cwd.join("projects");
    let video_capture = if let Some(out_path) = video_out_arg {
        match VideoCaptureConfig::new(
            &exe_dir,
            &initial_cwd,
            out_path,
            stop_at_frame,
            loaded_replay.is_some(),
        ) {
            Ok(vc) => Some(vc),
            Err(e) => {
                eprintln!("{}", e);
                if !has_console {
                    win_dialogs::show_error_box("OpenGMK Error", &e);
                }
                return EXIT_FAILURE;
            },
        }
    } else if capture_recording {
        let out_path = if let Some(ref rpath) = replay_arg_path {
            default_video_output_path(&projects_root, file_path, rpath, VideoFormat::Mkv)
        } else {
            initial_cwd.join("tas recording.mkv")
        };
        match VideoCaptureConfig::new(
            &exe_dir,
            &initial_cwd,
            out_path,
            stop_at_frame,
            loaded_replay.is_some(),
        ) {
            Ok(vc) => Some(vc),
            Err(e) => {
                eprintln!("{}", e);
                if !has_console {
                    win_dialogs::show_error_box("OpenGMK Error", &e);
                }
                return EXIT_FAILURE;
            },
        }
    } else {
        None
    };

    let session_kind = if let Some(proj_path) = project_path {
        SessionKind::Record {
            project_path: proj_path,
            pause,
            start_save_path,
            initial_tab: WorkspaceTab::Record,
            initial_replay: loaded_replay,
            persist_project: true,
            fast_forward_to: (!frame_limiter || output_bin.is_some()).then_some(frame_limit_at),
            output_bin,
        }
    } else if let Some(loaded) = loaded_replay {
        if video_capture.is_some() || ingame_replay {
            SessionKind::InGameReplay {
                replay: loaded.0,
                display_title: loaded.1,
                output_bin,
                start_save_path,
                project_temp_dir: replay_arg_path.as_deref().and_then(find_existing_project_temp_dir),
                video_capture,
                frame_limiter,
                frame_limit_at,
                return_to_launcher: false,
            }
        } else {
            let resolved_project = resolve_project_for_replay(
                &projects_root,
                file_path,
                replay_arg_path.as_deref().unwrap_or(file_path),
            );
            SessionKind::Record {
                project_path: resolved_project,
                pause: false,
                start_save_path,
                initial_tab: WorkspaceTab::Replay,
                initial_replay: Some(loaded),
                persist_project: true,
                fast_forward_to: (!frame_limiter || output_bin.is_some()).then_some(frame_limit_at),
                output_bin,
            }
        }
    } else {
        SessionKind::Normal {
            frame_limiter,
            spoof_time,
            video_capture,
            frame_limit_at,
        }
    };

    match run_game_session(
        file_path,
        game_args,
        strict,
        multithread,
        verbose,
        &exe_dir,
        &discord_rpc,
        session_kind,
    ) {
        Ok(SessionExit::Quit) => EXIT_SUCCESS,
        Ok(SessionExit::ReturnToLauncher) => run_gui_client(&exe_dir, &initial_cwd, &discord_rpc),
        Err(err) => {
            eprintln!("{}", err);
            if !has_console {
                win_dialogs::show_error_box("OpenGMK Error", &err);
            }
            EXIT_FAILURE
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{default_video_output_path, find_existing_project_temp_dir, resolve_project_for_replay, VideoFormat};
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn resolve_project_uses_parent_inside_projects_dir() {
        let projects_root = Path::new("d:/Projects/OpenGMK/projects");
        let game = Path::new("d:/Games/iwbtg.exe");
        let replay = Path::new("d:/Projects/OpenGMK/projects/my_tas/backup.gmtas");
        assert_eq!(
            resolve_project_for_replay(projects_root, game, replay),
            Path::new("d:/Projects/OpenGMK/projects/my_tas")
        );
    }

    #[test]
    fn resolve_project_generates_name_for_external_replay() {
        let projects_root = Path::new("d:/Projects/OpenGMK/projects");
        let game = Path::new("d:/Games/I Wanna Boshy (v1.0).exe");
        let replay = Path::new("d:/Replays/clear.gmtas");
        assert_eq!(
            resolve_project_for_replay(projects_root, game, replay),
            Path::new("d:/Projects/OpenGMK/projects/I_Wanna_Boshy__v1_0__tas")
        );
    }

    #[test]
    fn find_existing_project_temp_dir_locates_gm_ttt_in_project_and_backups() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("opengmk_tmp_{}", nanos));
        let proj = root.join("projects").join("my_tas");
        let gm_ttt = proj.join("gm_ttt_12345");
        let backups = proj.join("backups");
        std::fs::create_dir_all(&gm_ttt).unwrap();
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(proj.join("project.cfg"), b"").unwrap();

        assert_eq!(
            find_existing_project_temp_dir(&proj.join("save.gmtas")),
            Some(gm_ttt.clone())
        );
        assert_eq!(
            find_existing_project_temp_dir(&backups.join("bak.gmtas")),
            Some(gm_ttt)
        );
        assert_eq!(
            find_existing_project_temp_dir(&root.join("external.gmtas")),
            None
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn default_video_output_path_places_mp4_and_mkv_inside_project_dir() {
        let projects_root = Path::new("d:/Projects/OpenGMK/projects");
        let game = Path::new("d:/Games/iwbtg.exe");
        let project_save = Path::new("d:/Projects/OpenGMK/projects/my_tas/save.gmtas");
        assert_eq!(
            default_video_output_path(projects_root, game, project_save, VideoFormat::Mp4),
            Path::new("d:/Projects/OpenGMK/projects/my_tas/tas_recording.mp4")
        );
        assert_eq!(
            default_video_output_path(projects_root, game, project_save, VideoFormat::Mkv),
            Path::new("d:/Projects/OpenGMK/projects/my_tas/tas_recording.mkv")
        );

        let named_replay = Path::new("d:/Replays/boss_run.gmtas");
        assert_eq!(
            default_video_output_path(projects_root, game, named_replay, VideoFormat::Mkv),
            Path::new("d:/Projects/OpenGMK/projects/iwbtg_tas/boss_run_tas.mkv")
        );
    }
}

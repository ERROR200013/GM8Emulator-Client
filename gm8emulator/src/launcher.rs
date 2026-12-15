use crate::{
    client_settings::{tr, ClientSettings, ClientSettingsUiState, Language, ThemePreset},
    discord_rpc::{self, ActivitySnapshot, DiscordRpcClient},
    game::VideoFormat,
    imgui_utils::{ramen_mb_to_imgui, setup_imgui_font, EmuClipboardProvider, IoCustomFunctions},
    input,
    render::{atlas::AtlasBuilder, Renderer, RendererOptions},
    types::Colour,
    util::WindowDropGuard,
    win_dialogs,
};
use imgui::{Condition, DrawCmd, StyleColor, TabBar, TabItem, WindowFlags};
use ramen::{
    connection::Connection,
    event::Event,
    input::Key,
    window::Controls,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub enum LaunchRequest {
    Record {
        game_exe: PathBuf,
        project_path: PathBuf,
        pause_read_only: bool,
    },
    ReplayInTasEditor {
        game_exe: PathBuf,
        replay_path: PathBuf,
        start_save_path: Option<PathBuf>,
    },
    ReplayInGame {
        game_exe: PathBuf,
        replay_path: PathBuf,
        start_save_path: Option<PathBuf>,
        frame_limiter: bool,
    },
    VideoDump {
        game_exe: PathBuf,
        replay_path: PathBuf,
        start_save_path: Option<PathBuf>,
        output_video_path: PathBuf,
        unlock_fps: bool,
        stop_at_frame: Option<usize>,
        output_bin: Option<PathBuf>,
    },
    PlayNormal {
        game_exe: PathBuf,
        frame_limiter: bool,
        spoof_time: bool,
    },
}

struct ProjectEntry {
    name: String,
    path: PathBuf,
    best_replay: Option<PathBuf>,
    has_saves: bool,
}

struct ReplayEntry {
    label: String,
    path: PathBuf,
}

struct LauncherConfig {
    ini_path: PathBuf,
    last_game: String,
    last_project: String,
    last_replay: String,
    use_start_save: bool,
    start_save_path: String,
    video_format: VideoFormat,
    output_video_path: String,
    video_unlock_fps: bool,
    recent_games: Vec<String>,
    pause_read_only: bool,
    frame_limiter: bool,
    replay_frame_limiter: bool,
    spoof_time: bool,
}

impl LauncherConfig {
    fn load(exe_dir: &Path) -> Self {
        let ini_path = exe_dir.join("launcher.ini");
        let mut cfg = Self {
            ini_path: ini_path.clone(),
            last_game: String::new(),
            last_project: "default".to_owned(),
            last_replay: String::new(),
            use_start_save: false,
            start_save_path: String::new(),
            video_format: VideoFormat::Mp4,
            output_video_path: String::new(),
            video_unlock_fps: true,
            recent_games: Vec::new(),
            pause_read_only: false,
            frame_limiter: true,
            replay_frame_limiter: true,
            spoof_time: true,
        };

        if let Ok(ini) = ini::Ini::load_from_file(&ini_path) {
            if let Some(sec) = ini.section(Some("launcher")) {
                if let Some(v) = sec.get("last_game") {
                    cfg.last_game = v.to_owned();
                }
                if let Some(v) = sec.get("last_project") {
                    if !v.trim().is_empty() {
                        cfg.last_project = v.to_owned();
                    }
                }
                if let Some(v) = sec.get("last_replay") {
                    cfg.last_replay = v.to_owned();
                }
                if let Some(v) = sec.get("use_start_save") {
                    cfg.use_start_save = v == "1" || v.eq_ignore_ascii_case("true");
                }
                if let Some(v) = sec.get("start_save_path") {
                    cfg.start_save_path = v.to_owned();
                }
                if let Some(v) = sec.get("video_format") {
                    cfg.video_format = if v.eq_ignore_ascii_case("mkv") {
                        VideoFormat::Mkv
                    } else {
                        VideoFormat::Mp4
                    };
                }
                if let Some(v) = sec.get("output_video_path") {
                    cfg.output_video_path = v.to_owned();
                }
                if let Some(v) = sec.get("video_unlock_fps") {
                    cfg.video_unlock_fps = v != "0" && !v.eq_ignore_ascii_case("false");
                }
                if let Some(v) = sec.get("pause_read_only") {
                    cfg.pause_read_only = v == "1" || v.eq_ignore_ascii_case("true");
                }
                if let Some(v) = sec.get("frame_limiter") {
                    cfg.frame_limiter = v != "0" && !v.eq_ignore_ascii_case("false");
                }
                if let Some(v) = sec.get("replay_frame_limiter") {
                    cfg.replay_frame_limiter = v != "0" && !v.eq_ignore_ascii_case("false");
                }
                if let Some(v) = sec.get("spoof_time") {
                    cfg.spoof_time = v != "0" && !v.eq_ignore_ascii_case("false");
                }
            }
            if let Some(sec) = ini.section(Some("recent")) {
                for i in 0..8 {
                    let key = format!("game_{}", i);
                    if let Some(v) = sec.get(&key) {
                        if !v.trim().is_empty() && !cfg.recent_games.iter().any(|x| x == v) {
                            cfg.recent_games.push(v.to_owned());
                        }
                    }
                }
            }
        }
        cfg
    }

    fn record_last_game(&mut self) {
        let trimmed = self.last_game.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        self.recent_games.retain(|x| !x.eq_ignore_ascii_case(&trimmed));
        self.recent_games.insert(0, trimmed);
        self.recent_games.truncate(8);
    }

    fn save(&self) {
        let mut ini = ini::Ini::new();
        ini.with_section(Some("launcher"))
            .set("last_game", self.last_game.trim())
            .set("last_project", self.last_project.trim())
            .set("last_replay", self.last_replay.trim())
            .set("use_start_save", if self.use_start_save { "1" } else { "0" })
            .set("start_save_path", self.start_save_path.trim())
            .set("video_format", self.video_format.extension())
            .set("output_video_path", self.output_video_path.trim())
            .set("video_unlock_fps", if self.video_unlock_fps { "1" } else { "0" })
            .set("pause_read_only", if self.pause_read_only { "1" } else { "0" })
            .set("frame_limiter", if self.frame_limiter { "1" } else { "0" })
            .set("replay_frame_limiter", if self.replay_frame_limiter { "1" } else { "0" })
            .set("spoof_time", if self.spoof_time { "1" } else { "0" });
        for (i, g) in self.recent_games.iter().enumerate() {
            ini.with_section(Some("recent")).set(&format!("game_{}", i), g);
        }
        let _ = ini.write_to_file(&self.ini_path);
    }
}

fn scan_projects(projects_dir: &Path) -> (Vec<ProjectEntry>, Vec<ReplayEntry>) {
    let mut projects = Vec::new();
    let mut replays = Vec::new();

    if let Ok(entries) = fs::read_dir(projects_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let save_gmtas = path.join("save.gmtas");
            let backup_gmtas = path.join("backup.gmtas");
            let save1_bin = path.join("save1.bin");
            let best_replay = if save_gmtas.is_file() {
                Some(save_gmtas)
            } else if backup_gmtas.is_file() {
                Some(backup_gmtas)
            } else if save1_bin.is_file() {
                Some(save1_bin)
            } else {
                None
            };
            let has_saves = (1..=16).any(|i| path.join(format!("save{}.bin", i)).is_file());

            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub in sub_entries.flatten() {
                    let sub_path = sub.path();
                    if !sub_path.is_file() {
                        continue;
                    }
                    let ext = sub_path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if ext.eq_ignore_ascii_case("gmtas") || ext.eq_ignore_ascii_case("bin") {
                        let fname = sub.file_name().to_string_lossy().into_owned();
                        replays.push(ReplayEntry {
                            label: format!("{} / {}", name, fname),
                            path: sub_path,
                        });
                    }
                }
            }

            let backups_dir = path.join("backups");
            if let Ok(bkp_entries) = fs::read_dir(&backups_dir) {
                for bkp in bkp_entries.flatten() {
                    let bkp_path = bkp.path();
                    if !bkp_path.is_file() {
                        continue;
                    }
                    let ext = bkp_path.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if ext.eq_ignore_ascii_case("gmtas") || ext.eq_ignore_ascii_case("bin") {
                        let fname = bkp.file_name().to_string_lossy().into_owned();
                        replays.push(ReplayEntry {
                            label: format!("{} / backups / {}", name, fname),
                            path: bkp_path,
                        });
                    }
                }
            }

            projects.push(ProjectEntry {
                name,
                path,
                best_replay,
                has_saves,
            });
        }
    }

    projects.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    replays.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()));
    (projects, replays)
}

fn apply_launcher_style(style: &mut imgui::Style, settings: &ClientSettings) {
    settings.apply_to_imgui(style);
    style.window_padding = [14.0, 12.0];
    style.frame_padding = [8.0, 5.0];
    style.item_spacing = [8.0, 7.0];
}

fn launcher_bg_colour(settings: &ClientSettings) -> Colour {
    let c = settings.active_palette().window_bg;
    Colour::new(f64::from(c[0]) * 0.85, f64::from(c[1]) * 0.85, f64::from(c[2]) * 0.85)
}

fn compute_default_video_path(
    projects_dir: &Path,
    game_str: &str,
    replay_str: &str,
    format: VideoFormat,
) -> String {
    let trimmed = replay_str.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let game = if game_str.trim().is_empty() {
        Path::new("game.exe")
    } else {
        Path::new(game_str.trim())
    };
    crate::default_video_output_path(projects_dir, game, Path::new(trimmed), format)
        .to_string_lossy()
        .into_owned()
}

fn validate_start_save_input(
    use_start_save: bool,
    start_save_str: &str,
    lang: Language,
) -> Result<Option<PathBuf>, String> {
    if !use_start_save {
        return Ok(None);
    }
    let p = PathBuf::from(start_save_str.trim());
    if p.is_file() && p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("bin")).unwrap_or(false) {
        Ok(Some(p))
    } else {
        Err(tr(
            lang,
            "Please select a valid .bin savestate file for 'Start from save'.",
            "Пожалуйста, выберите корректный файл .bin для 'Начать с сохранения'.",
        )
        .to_owned())
    }
}

pub fn run_launcher(
    exe_dir: &Path,
    initial_error: Option<&str>,
    initial_notice: Option<&(String, Option<PathBuf>)>,
    discord_rpc: &DiscordRpcClient,
) -> Result<Option<LaunchRequest>, String> {
    let mut ui_width: u16 = 880;
    let mut ui_height: u16 = 620;

    let mut client_settings = ClientSettings::load_or_default(exe_dir);
    let mut client_settings_ui = ClientSettingsUiState::new();
    let mut theme_dirty = false;

    let connection = Connection::new().map_err(|e| format!("Failed to create window connection: {:?}", e))?;
    #[cfg(unix)]
    unsafe {
        let display = connection.xdisplay();
        let screen = connection.xscreenid();
        crate::render::opengl::glx::glx_init(display, screen);
    }

    #[allow(unused_mut)]
    let mut builder = connection
        .builder()
        .class_name("OpenGMKLauncher")
        .visible(false)
        .size((ui_width, ui_height))
        .resizable(true)
        .title("OpenGMK Client")
        .controls(Some(Controls::new().minimise(true).maximise(true)));

    #[cfg(unix)]
    unsafe {
        let glx = crate::render::opengl::glx::GLX.as_ref().unwrap();
        builder = builder.depth(glx.depth).visual(glx.visual);
    }

    let mut window = builder.build().map_err(|e| format!("Failed to build launcher window: {:?}", e))?;
    let window_drop_guard = WindowDropGuard::new(&window);
    let mut bg_colour = launcher_bg_colour(&client_settings);
    let options = RendererOptions {
        size: (ui_width as u32, ui_height as u32),
        vsync: client_settings.effective_vsync(),
        interpolate_pixels: true,
        normalize_normals: false,
        zbuf_24: false,
    };
    let mut renderer = Renderer::new((), &connection, &options, &window, bg_colour)?;
    let atlases = AtlasBuilder::new(renderer.max_texture_size() as _);
    renderer.push_atlases(atlases)?;
    renderer.set_alpha_blending(true);
    renderer.set_colour_blending(true);
    renderer.set_pixel_interpolation(true);
    renderer.set_texture_repeat(false);

    let mut context = imgui::Context::create();
    context.set_clipboard_backend(EmuClipboardProvider);
    context.set_ini_filename(None);
    apply_launcher_style(context.style_mut(), &client_settings);
    setup_imgui_font(&mut context, true);

    {
        let fonts = context.fonts();
        let font_tex = fonts.build_rgba32_texture();
        let font_ref = renderer.upload_sprite(font_tex.data.into(), font_tex.width as _, font_tex.height as _, 0, 0)?;
        fonts.tex_id = imgui::TextureId::new(font_ref.0 as usize);
    }
    {
        let io = context.io_mut();
        io.backend_flags.insert(imgui::BackendFlags::RENDERER_HAS_VTX_OFFSET);
        io.display_size = [f32::from(ui_width), f32::from(ui_height)];
    }
    window.set_visible(true);

    let mut cfg = LauncherConfig::load(exe_dir);
    let projects_dir = exe_dir.join("projects");
    if cfg.output_video_path.trim().is_empty() && !cfg.last_replay.trim().is_empty() {
        cfg.output_video_path = compute_default_video_path(
            &projects_dir,
            &cfg.last_game,
            &cfg.last_replay,
            cfg.video_format,
        );
    }
    let (mut projects, mut discovered_replays) = scan_projects(&projects_dir);
    let mut error_msg: Option<String> = initial_error.map(str::to_owned);
    let mut notice_msg: Option<(String, Option<PathBuf>)> = initial_notice.cloned();
    let mut stop_at_custom = false;
    let mut stop_at_frame_str = String::new();
    let mut pending_request: Option<LaunchRequest> = None;
    let mut window_focused = true;
    let mut window_minimized = false;
    let mut last_mouse_pos: Option<[f32; 2]> = None;

    let launcher_rpc_snap = ActivitySnapshot::launcher(discord_rpc::current_unix_secs());
    discord_rpc.update(&client_settings.discord_rpc, &launcher_rpc_snap, true);
    let mut last_rpc_sync = Instant::now();
    let mut rpc_dirty = false;

    'launcher: loop {
        let frame_start = Instant::now();
        let rpc_interval = Duration::from_secs(u64::from(client_settings.discord_rpc.update_interval_secs.clamp(1, 15)));
        if rpc_dirty || last_rpc_sync.elapsed() >= rpc_interval {
            discord_rpc.update(&client_settings.discord_rpc, &launcher_rpc_snap, rpc_dirty);
            rpc_dirty = false;
            last_rpc_sync = Instant::now();
        }
        if theme_dirty {
            apply_launcher_style(context.style_mut(), &client_settings);
            bg_colour = launcher_bg_colour(&client_settings);
            theme_dirty = false;
        }

        let io = context.io_mut();
        io.mouse_wheel = 0.0;

        window.poll_events();
        for event in window.events().into_iter().copied() {
            match event {
                ev @ Event::KeyboardDown(key) | ev @ Event::KeyboardUp(key) => {
                    let state = matches!(ev, Event::KeyboardDown(_));
                    if state {
                        window_minimized = false;
                        window_focused = true;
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
                    }
                    if let Some(im_key) = input::ramen2imgui(key) {
                        io.add_key_event(im_key, state);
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
                    last_mouse_pos = Some(pos);
                    io.add_mouse_pos_event(pos);
                },
                Event::MouseEnter => {
                    io.sync_platform_inputs(true);
                    io.sync_window_cursor_pos(&window, last_mouse_pos);
                },
                ev @ Event::MouseDown(btn) | ev @ Event::MouseUp(btn) => {
                    let down = matches!(ev, Event::MouseDown(_));
                    if down {
                        window_minimized = false;
                        io.sync_platform_inputs(false);
                        if !io.mouse_pos[0].is_finite() || io.mouse_pos[0] < -1.0e30 {
                            io.sync_window_cursor_pos(&window, last_mouse_pos);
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
                Event::Resize((w, h)) => {
                    if w > 0 && h > 0 {
                        window_minimized = false;
                        ui_width = u16::try_from(w).unwrap_or(u16::MAX);
                        ui_height = u16::try_from(h).unwrap_or(u16::MAX);
                        io.display_size = [f32::from(ui_width), f32::from(ui_height)];
                        renderer.resize_framebuffer(u32::from(ui_width), u32::from(ui_height), false);
                    }
                },
                Event::Minimise(min) => {
                    window_minimized = min;
                    if min {
                        window_focused = false;
                        io.set_focus(false);
                    }
                },
                Event::Focus(focused) => {
                    window_focused = focused;
                    io.set_focus(focused);
                    if focused {
                        window_minimized = false;
                        io.sync_platform_inputs(true);
                        io.sync_window_cursor_pos(&window, last_mouse_pos);
                    }
                },
                Event::CloseRequest => break 'launcher,
                _ => (),
            }
        }

        let (pause_render, min_sleep) = client_settings.ui_frame_pacing(window_focused, window_minimized, false, 80);
        if pause_render {
            crate::gml::datetime::sleep_relaxed(min_sleep);
            context.io_mut().delta_time = frame_start.elapsed().as_secs_f32().clamp(1e-6, 0.1);
            continue 'launcher;
        }

        let lang = client_settings.language;

        {
            let ui = context.new_frame();
            ui.window("OpenGMK Client##launcher_root")
                .flags(
                    WindowFlags::NO_TITLE_BAR
                        | WindowFlags::NO_RESIZE
                        | WindowFlags::NO_MOVE
                        | WindowFlags::NO_COLLAPSE
                        | WindowFlags::NO_BRING_TO_FRONT_ON_FOCUS,
                )
                .position([0.0, 0.0], Condition::Always)
                .size([f32::from(ui_width), f32::from(ui_height)], Condition::Always)
                .build(|| {
                    ui.text_colored([0.45, 0.82, 1.0, 1.0], "OpenGMK Client");
                    ui.same_line();
                    ui.text_disabled(tr(
                        lang,
                        "GameMaker Classic TAS Studio & Replay Player",
                        "TAS-редактор и плеер реплеев GameMaker Classic",
                    ));
                    ui.same_line_with_spacing(0.0, 14.0);
                    let en_active = lang == Language::English;
                    let en_tok = en_active.then(|| ui.push_style_color(StyleColor::Button, [0.22, 0.52, 0.78, 1.0]));
                    if ui.small_button("EN##hdr_en") && !en_active {
                        client_settings.language = Language::English;
                        client_settings.save();
                    }
                    if let Some(t) = en_tok {
                        t.end();
                    }
                    ui.same_line();
                    let ru_active = lang == Language::Russian;
                    let ru_tok = ru_active.then(|| ui.push_style_color(StyleColor::Button, [0.22, 0.52, 0.78, 1.0]));
                    if ui.small_button("RU##hdr_ru") && !ru_active {
                        client_settings.language = Language::Russian;
                        client_settings.save();
                    }
                    if let Some(t) = ru_tok {
                        t.end();
                    }
                    ui.same_line();
                    ui.set_next_item_width(150.0);
                    if let Some(_cb) = ui.begin_combo("##hdr_theme", client_settings.theme_preset.label(lang)) {
                        for preset in ThemePreset::ALL {
                            let selected = client_settings.theme_preset == preset;
                            if ui
                                .selectable_config(format!("{}###hdr_th_{}", preset.label(lang), preset.as_str()))
                                .selected(selected)
                                .build()
                            {
                                client_settings.theme_preset = preset;
                                client_settings.save();
                                theme_dirty = true;
                            }
                        }
                    }
                    ui.separator();

                    if let Some(err) = error_msg.clone() {
                        ui.text_colored([1.0, 0.42, 0.42, 1.0], &err);
                        ui.same_line();
                        if ui.small_button(format!("{}###btn_dismiss_err", tr(lang, "Dismiss", "Скрыть"))) {
                            error_msg = None;
                        }
                        ui.separator();
                    }

                    if let Some((saved_path, saved_dir)) = notice_msg.clone() {
                        ui.text_colored(
                            [0.42, 0.92, 0.58, 1.0],
                            format!("{}: {}", tr(lang, "Video saved", "Видео сохранено"), saved_path),
                        );
                        if let Some(dir) = saved_dir {
                            ui.same_line();
                            if ui.small_button(format!(
                                "{}###btn_notice_open_dir",
                                tr(lang, "Open Folder", "Открыть папку")
                            )) {
                                win_dialogs::open_folder_in_explorer(&dir);
                            }
                        }
                        ui.same_line();
                        if ui.small_button(format!("{}###btn_dismiss_notice", tr(lang, "Dismiss", "Скрыть"))) {
                            notice_msg = None;
                        }
                        ui.separator();
                    }

                    // Game executable selector
                    ui.text(tr(lang, "Game Executable (.exe):", "Исполняемый файл игры (.exe):"));
                    let avail_w = ui.content_region_avail()[0];
                    let browse_w = 110.0;
                    let recent_w = 145.0;
                    ui.set_next_item_width((avail_w - browse_w - recent_w - 16.0).max(160.0));
                    ui.input_text("##game_exe_path", &mut cfg.last_game).build();
                    ui.same_line();
                    if ui.button_with_size(
                        format!("{}###btn_game_browse", tr(lang, "Browse...", "Обзор...")),
                        [browse_w, 0.0],
                    ) {
                        let init_dir = Path::new(cfg.last_game.trim()).parent().filter(|p| p.is_dir());
                        if let Some(picked) = win_dialogs::pick_game_exe(init_dir.or(Some(exe_dir))) {
                            cfg.last_game = picked.to_string_lossy().into_owned();
                            cfg.record_last_game();
                            cfg.save();
                            error_msg = None;
                        }
                    }
                    ui.same_line();
                    ui.set_next_item_width(recent_w);
                    if let Some(_combo) = ui.begin_combo("##recent_games", tr(lang, "Recent Games", "Недавние игры")) {
                        if cfg.recent_games.is_empty() {
                            ui.text_disabled(tr(lang, "No recent games", "Нет недавних игр"));
                        } else {
                            let recents = cfg.recent_games.clone();
                            for item in recents {
                                let label = Path::new(&item)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .map(|n| format!("{}###{}", n, item))
                                    .unwrap_or_else(|| item.clone());
                                if ui.selectable_config(&label).selected(item == cfg.last_game).build() {
                                    cfg.last_game = item.clone();
                                    cfg.save();
                                    error_msg = None;
                                }
                                if ui.is_item_hovered() {
                                    ui.tooltip_text(&item);
                                }
                            }
                        }
                    }

                    ui.spacing();

                    TabBar::new("##launcher_tabs").build(ui, || {
                        TabItem::new(format!("{}###tab_tas", tr(lang, "TAS / Record", "TAS / Запись"))).build(ui, || {
                            ui.spacing();
                            ui.text(tr(lang, "TAS Project Name:", "Имя TAS-проекта:"));
                            let avail = ui.content_region_avail()[0];
                            ui.set_next_item_width((avail - 160.0).max(180.0));
                            ui.input_text("##project_name", &mut cfg.last_project).build();
                            ui.same_line();
                            if ui.button_with_size(
                                format!("{}###btn_refresh_proj", tr(lang, "Refresh List", "Обновить список")),
                                [150.0, 0.0],
                            ) {
                                let (p, r) = scan_projects(&projects_dir);
                                projects = p;
                                discovered_replays = r;
                            }

                            ui.checkbox(
                                format!("{}##chk_ro", tr(lang, "Start in Read-Only mode", "Запуск в режиме чтения (Read-Only)")),
                                &mut cfg.pause_read_only,
                            );

                            ui.spacing();
                            ui.text(tr(lang, "Existing Projects (projects/):", "Проекты (projects/):"));
                            let list_h = (ui.content_region_avail()[1] - 52.0).max(110.0);
                            ui.child_window("##projects_list")
                                .size([0.0, list_h])
                                .border(true)
                                .build(|| {
                                    if projects.is_empty() {
                                        ui.text_disabled(tr(
                                            lang,
                                            "No existing projects found. Enter a name above to create one.",
                                            "Проекты не найдены. Введите имя выше, чтобы создать новый.",
                                        ));
                                    } else {
                                        for proj in &projects {
                                            let selected = proj.name == cfg.last_project.trim();
                                            let tag = if proj.has_saves {
                                                tr(lang, "[saves]", "[сохр.]")
                                            } else {
                                                tr(lang, "[empty]", "[пусто]")
                                            };
                                            let label = format!("{}  {}###proj_{}", proj.name, tag, proj.name);
                                            if ui.selectable_config(&label).selected(selected).build() {
                                                cfg.last_project = proj.name.clone();
                                                if let Some(rep) = &proj.best_replay {
                                                    cfg.last_replay = rep.to_string_lossy().into_owned();
                                                    cfg.output_video_path = compute_default_video_path(
                                                        &projects_dir,
                                                        &cfg.last_game,
                                                        &cfg.last_replay,
                                                        cfg.video_format,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                });

                            ui.spacing();
                            if ui.button_with_size(
                                format!("{}###btn_launch_tas", tr(lang, "Launch TAS Editor", "Открыть TAS-редактор")),
                                [220.0, 34.0],
                            ) {
                                let game_path = PathBuf::from(cfg.last_game.trim());
                                let proj_name = cfg.last_project.trim().to_owned();
                                if !game_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid GameMaker .exe file.",
                                            "Пожалуйста, выберите корректный .exe файл игры.",
                                        )
                                        .to_owned(),
                                    );
                                } else if proj_name.is_empty()
                                    || proj_name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
                                {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please enter a valid project name.",
                                            "Пожалуйста, введите корректное имя проекта.",
                                        )
                                        .to_owned(),
                                    );
                                } else {
                                    cfg.record_last_game();
                                    cfg.save();
                                    pending_request = Some(LaunchRequest::Record {
                                        game_exe: game_path,
                                        project_path: projects_dir.join(proj_name),
                                        pause_read_only: cfg.pause_read_only,
                                    });
                                }
                            }

                            if let Some(proj_rep_path) = projects
                                .iter()
                                .find(|p| p.name == cfg.last_project.trim())
                                .and_then(|p| p.best_replay.clone())
                            {
                                ui.same_line();
                                if ui.button_with_size(
                                    format!("{}###btn_proj_rep_tas", tr(lang, "Replay in TAS Editor", "Реплей в TAS-редакторе")),
                                    [200.0, 34.0],
                                ) {
                                    let game_path = PathBuf::from(cfg.last_game.trim());
                                    if !game_path.is_file() {
                                        error_msg = Some(
                                            tr(
                                                lang,
                                                "Please select a valid GameMaker .exe file.",
                                                "Пожалуйста, выберите корректный .exe файл игры.",
                                            )
                                            .to_owned(),
                                        );
                                    } else {
                                        cfg.record_last_game();
                                        cfg.last_replay = proj_rep_path.to_string_lossy().into_owned();
                                        cfg.save();
                                        pending_request = Some(LaunchRequest::ReplayInTasEditor {
                                            game_exe: game_path,
                                            replay_path: proj_rep_path.clone(),
                                            start_save_path: None,
                                        });
                                    }
                                }
                                ui.same_line();
                                let ig_tok = ui.push_style_color(StyleColor::Button, [0.20, 0.52, 0.34, 1.0]);
                                let ig_hov = ui.push_style_color(StyleColor::ButtonHovered, [0.25, 0.62, 0.40, 1.0]);
                                let ig_act = ui.push_style_color(StyleColor::ButtonActive, [0.16, 0.44, 0.28, 1.0]);
                                if ui.button_with_size(
                                    format!("{}###btn_proj_rep_game", tr(lang, "Watch in Game", "Просмотр через игру")),
                                    [185.0, 34.0],
                                ) {
                                    let game_path = PathBuf::from(cfg.last_game.trim());
                                    if !game_path.is_file() {
                                        error_msg = Some(
                                            tr(
                                                lang,
                                                "Please select a valid GameMaker .exe file.",
                                                "Пожалуйста, выберите корректный .exe файл игры.",
                                            )
                                            .to_owned(),
                                        );
                                    } else {
                                        cfg.record_last_game();
                                        cfg.last_replay = proj_rep_path.to_string_lossy().into_owned();
                                        cfg.save();
                                        pending_request = Some(LaunchRequest::ReplayInGame {
                                            game_exe: game_path,
                                            replay_path: proj_rep_path.clone(),
                                            start_save_path: None,
                                            frame_limiter: cfg.replay_frame_limiter,
                                        });
                                    }
                                }
                                ig_act.end();
                                ig_hov.end();
                                ig_tok.end();

                                ui.same_line();
                                let vr_tok = ui.push_style_color(StyleColor::Button, [0.64, 0.24, 0.34, 1.0]);
                                let vr_hov = ui.push_style_color(StyleColor::ButtonHovered, [0.76, 0.30, 0.42, 1.0]);
                                let vr_act = ui.push_style_color(StyleColor::ButtonActive, [0.52, 0.18, 0.28, 1.0]);
                                if ui.button_with_size(
                                    format!(
                                        "{} (.{})###btn_proj_rec_video",
                                        tr(lang, "Record Video", "Запись видео"),
                                        cfg.video_format.extension()
                                    ),
                                    [175.0, 34.0],
                                ) {
                                    let game_path = PathBuf::from(cfg.last_game.trim());
                                    if !game_path.is_file() {
                                        error_msg = Some(
                                            tr(
                                                lang,
                                                "Please select a valid GameMaker .exe file.",
                                                "Пожалуйста, выберите корректный .exe файл игры.",
                                            )
                                            .to_owned(),
                                        );
                                    } else {
                                        let out_video = crate::default_video_output_path(
                                            &projects_dir,
                                            &game_path,
                                            &proj_rep_path,
                                            cfg.video_format,
                                        );
                                        cfg.record_last_game();
                                        cfg.last_replay = proj_rep_path.to_string_lossy().into_owned();
                                        cfg.output_video_path = out_video.to_string_lossy().into_owned();
                                        cfg.save();
                                        pending_request = Some(LaunchRequest::VideoDump {
                                            game_exe: game_path,
                                            replay_path: proj_rep_path,
                                            start_save_path: None,
                                            output_video_path: out_video,
                                            unlock_fps: cfg.video_unlock_fps,
                                            stop_at_frame: None,
                                            output_bin: None,
                                        });
                                    }
                                }
                                vr_act.end();
                                vr_hov.end();
                                vr_tok.end();
                            }
                        });

                        TabItem::new(format!("{}###tab_replay", tr(lang, "Replay", "Реплей"))).build(ui, || {
                            ui.spacing();
                            ui.text(tr(
                                lang,
                                "Movie File (.gmtas / .bin):",
                                "Файл реплея или сохранения (.gmtas / .bin):",
                            ));
                            let avail = ui.content_region_avail()[0];
                            let browse_w = 110.0;
                            ui.set_next_item_width((avail - browse_w - 8.0).max(160.0));
                            ui.input_text("##replay_file_path", &mut cfg.last_replay).build();
                            ui.same_line();
                            if ui.button_with_size(
                                format!("{}###rep_browse", tr(lang, "Browse...", "Обзор...")),
                                [browse_w, 0.0],
                            ) {
                                let init_dir = Path::new(cfg.last_replay.trim())
                                    .parent()
                                    .filter(|p| p.is_dir())
                                    .or_else(|| projects_dir.is_dir().then_some(projects_dir.as_path()));
                                if let Some(picked) = win_dialogs::pick_replay_file(init_dir) {
                                    cfg.last_replay = picked.to_string_lossy().into_owned();
                                    cfg.output_video_path = compute_default_video_path(
                                        &projects_dir,
                                        &cfg.last_game,
                                        &cfg.last_replay,
                                        cfg.video_format,
                                    );
                                    cfg.save();
                                    error_msg = None;
                                }
                            }

                            if ui.checkbox(
                                format!("{}##chk_start_save", tr(lang, "Start from save (.bin)", "Начать с сохранения (.bin)")),
                                &mut cfg.use_start_save,
                            ) {
                                cfg.save();
                            }
                            if cfg.use_start_save {
                                ui.same_line();
                                let rem = ui.content_region_avail()[0];
                                ui.set_next_item_width((rem - browse_w - 8.0).max(120.0));
                                ui.input_text("##start_save_path", &mut cfg.start_save_path).build();
                                ui.same_line();
                                if ui.button_with_size(
                                    format!("{}###ss_browse", tr(lang, "Browse...", "Обзор...")),
                                    [browse_w, 0.0],
                                ) {
                                    let init_dir = Path::new(cfg.start_save_path.trim())
                                        .parent()
                                        .filter(|p| p.is_dir())
                                        .or_else(|| Path::new(cfg.last_replay.trim()).parent().filter(|p| p.is_dir()))
                                        .or_else(|| projects_dir.is_dir().then_some(projects_dir.as_path()));
                                    if let Some(picked) = win_dialogs::pick_replay_file(init_dir) {
                                        cfg.start_save_path = picked.to_string_lossy().into_owned();
                                        cfg.save();
                                        error_msg = None;
                                    }
                                }
                            }

                            ui.spacing();
                            ui.text(tr(
                                lang,
                                "Discovered Replays & Savestates in projects/:",
                                "Найденные реплеи и бэкапы в projects/:",
                            ));
                            ui.same_line();
                            if ui.small_button(format!("{}###rep_refresh", tr(lang, "Refresh", "Обновить"))) {
                                let (p, r) = scan_projects(&projects_dir);
                                projects = p;
                                discovered_replays = r;
                            }

                            let list_h = (ui.content_region_avail()[1] - 205.0).max(65.0);
                            ui.child_window("##replays_list")
                                .size([0.0, list_h])
                                .border(true)
                                .build(|| {
                                    if discovered_replays.is_empty() {
                                        ui.text_disabled(tr(
                                            lang,
                                            "No .gmtas or .bin files found under projects/. Use Browse... to pick any file.",
                                            "Файлы .gmtas / .bin в projects/ не найдены. Нажмите Обзор..., чтобы выбрать вручную.",
                                        ));
                                    } else {
                                        for rep in &discovered_replays {
                                            let path_str = rep.path.to_string_lossy();
                                            let selected = cfg.last_replay.trim() == path_str.as_ref();
                                            if ui.selectable_config(&rep.label).selected(selected).build() {
                                                cfg.last_replay = path_str.into_owned();
                                                cfg.output_video_path = compute_default_video_path(
                                                    &projects_dir,
                                                    &cfg.last_game,
                                                    &cfg.last_replay,
                                                    cfg.video_format,
                                                );
                                            }
                                        }
                                    }
                                });

                            ui.separator();
                            ui.text(tr(lang, "Video Dump Output (.mp4 / .mkv):", "Запись видео (.mp4 / .mkv):"));
                            ui.same_line();
                            if ui.radio_button(".MP4##vid_fmt_mp4", &mut cfg.video_format, VideoFormat::Mp4) {
                                if cfg.output_video_path.trim().is_empty() {
                                    cfg.output_video_path = compute_default_video_path(
                                        &projects_dir,
                                        &cfg.last_game,
                                        &cfg.last_replay,
                                        VideoFormat::Mp4,
                                    );
                                } else {
                                    let mut p = PathBuf::from(cfg.output_video_path.trim());
                                    p.set_extension("mp4");
                                    cfg.output_video_path = p.to_string_lossy().into_owned();
                                }
                                cfg.save();
                            }
                            ui.same_line();
                            if ui.radio_button(".MKV##vid_fmt_mkv", &mut cfg.video_format, VideoFormat::Mkv) {
                                if cfg.output_video_path.trim().is_empty() {
                                    cfg.output_video_path = compute_default_video_path(
                                        &projects_dir,
                                        &cfg.last_game,
                                        &cfg.last_replay,
                                        VideoFormat::Mkv,
                                    );
                                } else {
                                    let mut p = PathBuf::from(cfg.output_video_path.trim());
                                    p.set_extension("mkv");
                                    cfg.output_video_path = p.to_string_lossy().into_owned();
                                }
                                cfg.save();
                            }
                            ui.same_line();
                            if ui.checkbox(
                                format!(
                                    "{}##chk_vid_unlock_fps",
                                    tr(lang, "Unlimited FPS (Uncapped)", "Unlimited FPS (Без лимита)")
                                ),
                                &mut cfg.video_unlock_fps,
                            ) {
                                cfg.save();
                            }
                            if ui.is_item_hovered() {
                                ui.tooltip_text(tr(
                                    lang,
                                    "Removes all FPS limits during Replay video recording and bypasses VSync completely (swap interval 0, no frame sleep).",
                                    "Полностью снимает ограничения FPS при записи видео реплея и не привязан к VSync (отключает swap interval и задержку кадра).",
                                ));
                            }

                            let avail_v = ui.content_region_avail()[0];
                            let folder_w = 95.0;
                            ui.set_next_item_width((avail_v - browse_w - folder_w - 16.0).max(160.0));
                            ui.input_text("##output_video_path", &mut cfg.output_video_path).build();
                            ui.same_line();
                            if ui.button_with_size(
                                format!("{}###vid_browse", tr(lang, "Browse...", "Обзор...")),
                                [browse_w, 0.0],
                            ) {
                                let cur_out = Path::new(cfg.output_video_path.trim());
                                let init_dir = cur_out
                                    .parent()
                                    .filter(|p| p.is_dir())
                                    .or_else(|| Path::new(cfg.last_replay.trim()).parent().filter(|p| p.is_dir()))
                                    .or_else(|| projects_dir.is_dir().then_some(projects_dir.as_path()));
                                let def_name = cur_out
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("tas_recording");
                                if let Some(picked) = win_dialogs::save_video_file(
                                    init_dir,
                                    def_name,
                                    cfg.video_format == VideoFormat::Mp4,
                                ) {
                                    cfg.video_format = VideoFormat::from_path(&picked);
                                    cfg.output_video_path = picked.to_string_lossy().into_owned();
                                    cfg.save();
                                    error_msg = None;
                                }
                            }
                            ui.same_line();
                            if ui.button_with_size(
                                format!("{}###vid_open_dir", tr(lang, "Folder", "Папка")),
                                [folder_w, 0.0],
                            ) {
                                let dir = Path::new(cfg.output_video_path.trim())
                                    .parent()
                                    .map(Path::to_path_buf)
                                    .or_else(|| {
                                        if !cfg.last_replay.trim().is_empty() {
                                            let game = Path::new(cfg.last_game.trim());
                                            crate::default_video_output_path(
                                                &projects_dir,
                                                game,
                                                Path::new(cfg.last_replay.trim()),
                                                cfg.video_format,
                                            )
                                            .parent()
                                            .map(Path::to_path_buf)
                                        } else {
                                            None
                                        }
                                    })
                                    .unwrap_or_else(|| projects_dir.clone());
                                let _ = fs::create_dir_all(&dir);
                                win_dialogs::open_folder_in_explorer(&dir);
                            }

                            ui.text(tr(lang, "Save at:", "Остановить на:"));
                            ui.same_line();
                            if ui.radio_button(
                                format!("{}##stop_end", tr(lang, "End of Movie", "Конце реплея")),
                                &mut stop_at_custom,
                                false,
                            ) {}
                            ui.same_line();
                            if ui.radio_button(
                                format!("{}##stop_frame", tr(lang, "Frame:", "Кадре:")),
                                &mut stop_at_custom,
                                true,
                            ) {}
                            if stop_at_custom {
                                ui.same_line();
                                ui.set_next_item_width(85.0);
                                ui.input_text("##stop_at_frame", &mut stop_at_frame_str)
                                    .chars_decimal(true)
                                    .build();
                            }

                            if ui.checkbox(
                                format!(
                                    "{}##chk_rep_flim",
                                    tr(
                                        lang,
                                        "Normal Game Speed / Frame Limiter (for In-Game Replay)",
                                        "Обычная скорость игры / ограничитель FPS (просмотр в игре)"
                                    )
                                ),
                                &mut cfg.replay_frame_limiter,
                            ) {
                                cfg.save();
                            }

                            ui.spacing();
                            if ui.button_with_size(
                                format!(
                                    "{}###btn_open_rep_tas",
                                    tr(lang, "1. Watch via TAS Editor", "1. Просмотр в TAS-редакторе")
                                ),
                                [250.0, 34.0],
                            ) {
                                let game_path = PathBuf::from(cfg.last_game.trim());
                                let rep_path = PathBuf::from(cfg.last_replay.trim());
                                if !game_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid GameMaker .exe file.",
                                            "Пожалуйста, выберите корректный .exe файл игры.",
                                        )
                                        .to_owned(),
                                    );
                                } else if !rep_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid .gmtas or .bin replay file.",
                                            "Пожалуйста, выберите корректный файл .gmtas или .bin.",
                                        )
                                        .to_owned(),
                                    );
                                } else {
                                    match validate_start_save_input(cfg.use_start_save, &cfg.start_save_path, lang) {
                                        Ok(start_save_path) => {
                                            cfg.record_last_game();
                                            cfg.save();
                                            pending_request = Some(LaunchRequest::ReplayInTasEditor {
                                                game_exe: game_path,
                                                replay_path: rep_path,
                                                start_save_path,
                                            });
                                        },
                                        Err(e) => error_msg = Some(e),
                                    }
                                }
                            }
                            if ui.is_item_hovered() {
                                ui.tooltip_text(tr(
                                    lang,
                                    "Open in TAS Editor with timeline scrubber, frame stepping, trajectories & hitboxes.",
                                    "Открыть в TAS-редакторе с покадровой перемоткой, траекториями и хитбоксами.",
                                ));
                            }

                            ui.same_line();
                            let ig_tok = ui.push_style_color(StyleColor::Button, [0.20, 0.52, 0.34, 1.0]);
                            let ig_hov = ui.push_style_color(StyleColor::ButtonHovered, [0.25, 0.62, 0.40, 1.0]);
                            let ig_act = ui.push_style_color(StyleColor::ButtonActive, [0.16, 0.44, 0.28, 1.0]);
                            if ui.button_with_size(
                                format!(
                                    "{}###btn_open_rep_game",
                                    tr(lang, "Watch in Game", "Просмотр через игру")
                                ),
                                [210.0, 34.0],
                            ) {
                                let game_path = PathBuf::from(cfg.last_game.trim());
                                let rep_path = PathBuf::from(cfg.last_replay.trim());
                                if !game_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid GameMaker .exe file.",
                                            "Пожалуйста, выберите корректный .exe файл игры.",
                                        )
                                        .to_owned(),
                                    );
                                } else if !rep_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid .gmtas or .bin replay file.",
                                            "Пожалуйста, выберите корректный файл .gmtas или .bin.",
                                        )
                                        .to_owned(),
                                    );
                                } else {
                                    match validate_start_save_input(cfg.use_start_save, &cfg.start_save_path, lang) {
                                        Ok(start_save_path) => {
                                            cfg.record_last_game();
                                            cfg.save();
                                            pending_request = Some(LaunchRequest::ReplayInGame {
                                                game_exe: game_path,
                                                replay_path: rep_path,
                                                start_save_path,
                                                frame_limiter: cfg.replay_frame_limiter,
                                            });
                                        },
                                        Err(e) => error_msg = Some(e),
                                    }
                                }
                            }
                            ig_act.end();
                            ig_hov.end();
                            ig_tok.end();
                            if ui.is_item_hovered() {
                                ui.tooltip_text(tr(
                                    lang,
                                    "Launch the standalone game window and play back the recorded TAS.",
                                    "Запустить саму игру в отдельном окне и проиграть записанный TAS.",
                                ));
                            }

                            ui.same_line();
                            let vd_tok = ui.push_style_color(StyleColor::Button, [0.64, 0.24, 0.34, 1.0]);
                            let vd_hov = ui.push_style_color(StyleColor::ButtonHovered, [0.76, 0.30, 0.42, 1.0]);
                            let vd_act = ui.push_style_color(StyleColor::ButtonActive, [0.52, 0.18, 0.28, 1.0]);
                            if ui.button_with_size(
                                format!(
                                    "{}###btn_open_rep_video",
                                    tr(lang, "3. Record Video (.MP4/.MKV)", "3. Запись видео (.MP4/.MKV)")
                                ),
                                [255.0, 34.0],
                            ) {
                                let game_path = PathBuf::from(cfg.last_game.trim());
                                let rep_path = PathBuf::from(cfg.last_replay.trim());
                                if !game_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid GameMaker .exe file.",
                                            "Пожалуйста, выберите корректный .exe файл игры.",
                                        )
                                        .to_owned(),
                                    );
                                } else if !rep_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid .gmtas or .bin replay file.",
                                            "Пожалуйста, выберите корректный файл .gmtas или .bin.",
                                        )
                                        .to_owned(),
                                    );
                                } else {
                                    let parsed_stop = if stop_at_custom {
                                        match stop_at_frame_str.trim().parse::<usize>() {
                                            Ok(n) if n > 0 => Ok(Some(n)),
                                            _ => Err(tr(
                                                lang,
                                                "Please enter a positive frame number for 'Save at Frame'.",
                                                "Введите положительный номер кадра для остановки записи.",
                                            )
                                            .to_owned()),
                                        }
                                    } else {
                                        Ok(None)
                                    };
                                    match parsed_stop.and_then(|stop_at| {
                                        validate_start_save_input(cfg.use_start_save, &cfg.start_save_path, lang)
                                            .map(|ss| (stop_at, ss))
                                    }) {
                                        Ok((stop_at_frame, start_save_path)) => {
                                            let mut out_video = if cfg.output_video_path.trim().is_empty() {
                                                crate::default_video_output_path(
                                                    &projects_dir,
                                                    &game_path,
                                                    &rep_path,
                                                    cfg.video_format,
                                                )
                                            } else {
                                                PathBuf::from(cfg.output_video_path.trim())
                                            };
                                            if out_video.extension().is_none() {
                                                out_video.set_extension(cfg.video_format.extension());
                                            }
                                            cfg.output_video_path = out_video.to_string_lossy().into_owned();
                                            cfg.record_last_game();
                                            cfg.save();
                                            pending_request = Some(LaunchRequest::VideoDump {
                                                game_exe: game_path,
                                                replay_path: rep_path,
                                                start_save_path,
                                                output_video_path: out_video,
                                                unlock_fps: cfg.video_unlock_fps,
                                                stop_at_frame,
                                                output_bin: None,
                                            });
                                        },
                                        Err(e) => error_msg = Some(e),
                                    }
                                }
                            }
                            vd_act.end();
                            vd_hov.end();
                            vd_tok.end();
                            if ui.is_item_hovered() {
                                ui.tooltip_text(tr(
                                    lang,
                                    "Play the TAS through the game and render an .mp4 or .mkv video with audio into the project folder.",
                                    "Проиграть TAS через игру и сохранить видео .mp4 или .mkv со звуком в папку проекта.",
                                ));
                            }
                        });

                        TabItem::new(format!("{}###tab_play", tr(lang, "Play Game", "Запуск игры"))).build(ui, || {
                            ui.spacing();
                            ui.text_wrapped(tr(
                                lang,
                                "Launch the selected GameMaker Classic game directly without opening a console window.",
                                "Запуск выбранной игры GameMaker Classic напрямую без консольного окна.",
                            ));
                            ui.spacing();
                            ui.checkbox(
                                format!("{}##chk_fps_lim", tr(lang, "Enable Frame Limiter", "Ограничитель FPS")),
                                &mut cfg.frame_limiter,
                            );
                            ui.checkbox(
                                format!(
                                    "{}##chk_spoof_tm",
                                    tr(lang, "Deterministic Clock Spoofing", "Детерминированные часы (TAS время)")
                                ),
                                &mut cfg.spoof_time,
                            );
                            ui.spacing();
                            if ui.button_with_size(
                                format!("{}###btn_play_game", tr(lang, "Play Game", "Запустить игру")),
                                [210.0, 34.0],
                            ) {
                                let game_path = PathBuf::from(cfg.last_game.trim());
                                if !game_path.is_file() {
                                    error_msg = Some(
                                        tr(
                                            lang,
                                            "Please select a valid GameMaker .exe file.",
                                            "Пожалуйста, выберите корректный .exe файл игры.",
                                        )
                                        .to_owned(),
                                    );
                                } else {
                                    cfg.record_last_game();
                                    cfg.save();
                                    pending_request = Some(LaunchRequest::PlayNormal {
                                        game_exe: game_path,
                                        frame_limiter: cfg.frame_limiter,
                                        spoof_time: cfg.spoof_time,
                                    });
                                }
                            }
                        });

                        TabItem::new(format!(
                            "{}###tab_client_settings",
                            tr(lang, "Client Settings", "Настройки клиента")
                        ))
                        .build(ui, || {
                            ui.child_window("##launcher_cs_scroll")
                                .size([0.0, -4.0])
                                .border(false)
                                .build(|| {
                                    let events = client_settings_ui.draw_contents(
                                        ui,
                                        &mut client_settings,
                                        Some(discord_rpc.status()),
                                    );
                                    if events.theme_changed {
                                        theme_dirty = true;
                                    }
                                    if events.discord_changed {
                                        rpc_dirty = true;
                                    }
                                    if events.fps_changed {
                                        renderer.set_vsync(client_settings.effective_vsync());
                                    }
                                });
                        });
                    });
                });
        }

        let draw_data = context.render();
        let fb_w = i32::from(ui_width.max(1));
        let fb_h = i32::from(ui_height.max(1));
        for draw_list in draw_data.draw_lists() {
            let vertex_buffer = draw_list.vtx_buffer();
            let index_buffer = draw_list.idx_buffer();
            for cmd in draw_list.commands() {
                if let DrawCmd::Elements { count, cmd_params } = cmd {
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
                        Some(crate::render::atlas::AtlasRef(cmd_params.texture_id.id() as i32))
                    };
                    let vtx_slice = vertex_buffer.get(cmd_params.vtx_offset..).unwrap_or(&[]);
                    let idx_slice = index_buffer
                        .get(cmd_params.idx_offset..cmd_params.idx_offset.saturating_add(count))
                        .unwrap_or(&[]);
                    renderer.set_view(clip_x0, clip_y0, clip_w, clip_h, 0.0, clip_x0, clip_y0, clip_w, clip_h);
                    renderer.draw_imgui_triangles(tex, vtx_slice, idx_slice);
                }
            }
        }
        renderer.finish(u32::from(ui_width), u32::from(ui_height), bg_colour);

        let elapsed = frame_start.elapsed();
        let (_, target_dur) = client_settings.ui_frame_pacing(window_focused, window_minimized, false, 80);
        if elapsed < target_dur {
            crate::gml::datetime::sleep_relaxed(target_dur - elapsed);
        }
        context.io_mut().delta_time = frame_start.elapsed().as_secs_f32().clamp(1e-6, 0.1);

        if pending_request.is_some() {
            break 'launcher;
        }
    }

    window.set_visible(false);
    drop(renderer);
    drop(window_drop_guard);
    drop(window);
    drop(connection);
    Ok(pending_request)
}

#[cfg(test)]
mod tests {
    use super::LauncherConfig;
    use crate::game::VideoFormat;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn launcher_config_roundtrip_preserves_replay_frame_limiter() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("opengmk_lcfg_{}", nanos));
        std::fs::create_dir_all(&dir).unwrap();

        let mut cfg = LauncherConfig::load(&dir);
        assert!(cfg.replay_frame_limiter);
        assert_eq!(cfg.video_format, VideoFormat::Mp4);
        assert!(cfg.video_unlock_fps);
        assert!(!cfg.use_start_save);

        cfg.last_game = "C:/Games/iwbtg.exe".to_owned();
        cfg.last_replay = "C:/Replays/clear.gmtas".to_owned();
        cfg.replay_frame_limiter = false;
        cfg.use_start_save = true;
        cfg.start_save_path = "C:/Replays/start.bin".to_owned();
        cfg.video_format = VideoFormat::Mkv;
        cfg.output_video_path = "C:/Projects/my_tas/tas_recording.mkv".to_owned();
        cfg.video_unlock_fps = false;
        cfg.save();

        let loaded = LauncherConfig::load(&dir);
        assert_eq!(loaded.last_game, "C:/Games/iwbtg.exe");
        assert_eq!(loaded.last_replay, "C:/Replays/clear.gmtas");
        assert!(!loaded.replay_frame_limiter);
        assert!(loaded.use_start_save);
        assert_eq!(loaded.start_save_path, "C:/Replays/start.bin");
        assert_eq!(loaded.video_format, VideoFormat::Mkv);
        assert_eq!(loaded.output_video_path, "C:/Projects/my_tas/tas_recording.mkv");
        assert!(!loaded.video_unlock_fps);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

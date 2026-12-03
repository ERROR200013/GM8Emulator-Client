use std::{
    io::{self, Read, Write},
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_DISCORD_CLIENT_ID: &str = "1577843861617774594";
pub const DEFAULT_DISCORD_ICON_URL: &str =
    "https://raw.githubusercontent.com/OpenGMK/OpenGMK/master/assets/logo/opengmk_sqr_crop.png";
pub const DEFAULT_DISCORD_ICON_TEXT: &str = "OpenGMK (gm8emulator)";

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

const MAX_IPC_FRAME_LEN: usize = 256 * 1024;
const RECONNECT_BACKOFF: Duration = Duration::from_secs(5);
const IDLE_WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordRpcSettings {
    pub enabled: bool,
    pub client_id: String,
    pub icon_url_or_key: String,
    pub icon_tooltip: String,
    pub update_interval_secs: u32,
    pub show_elapsed_timer: bool,
    pub show_in_launcher: bool,
    pub show_project_title: bool,
    pub show_time: bool,
    pub show_save: bool,
    pub show_frames: bool,
    pub tas_editor_details: String,
    pub tas_editor_state: String,
    pub watching_replay_details: String,
    pub watching_replay_state: String,
    pub recording_replay_details: String,
    pub recording_replay_state: String,
    pub launcher_details: String,
    pub launcher_state: String,
    pub playing_game_details: String,
    pub playing_game_state: String,
}

impl Default for DiscordRpcSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            client_id: DEFAULT_DISCORD_CLIENT_ID.to_owned(),
            icon_url_or_key: DEFAULT_DISCORD_ICON_URL.to_owned(),
            icon_tooltip: DEFAULT_DISCORD_ICON_TEXT.to_owned(),
            update_interval_secs: 3,
            show_elapsed_timer: true,
            show_in_launcher: true,
            show_project_title: true,
            show_time: true,
            show_save: true,
            show_frames: true,
            tas_editor_details: "TAS Editor: {project}".to_owned(),
            tas_editor_state: "{time} | {save} | {frames}".to_owned(),
            watching_replay_details: "Watching Replay: {title}".to_owned(),
            watching_replay_state: "{time}".to_owned(),
            recording_replay_details: "Recording Replay: {title}".to_owned(),
            recording_replay_state: "{time} ({percent})".to_owned(),
            launcher_details: "OpenGMK Studio".to_owned(),
            launcher_state: "In Launcher".to_owned(),
            playing_game_details: "Playing: {title}".to_owned(),
            playing_game_state: "{time}".to_owned(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActivityMode {
    Launcher,
    TasEditor,
    WatchingReplay,
    RecordingReplay,
    PlayingGame,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivitySnapshot {
    pub mode: ActivityMode,
    pub project_title: String,
    pub title: String,
    pub game_title: String,
    pub time_text: String,
    pub save_label: String,
    pub save_title: String,
    pub current_frame: usize,
    pub total_frames: usize,
    pub room_name: String,
    pub percent_text: String,
    pub start_unix_secs: i64,
}

impl ActivitySnapshot {
    pub fn launcher(start_unix_secs: i64) -> Self {
        Self {
            mode: ActivityMode::Launcher,
            project_title: String::new(),
            title: String::new(),
            game_title: String::new(),
            time_text: String::new(),
            save_label: String::new(),
            save_title: String::new(),
            current_frame: 0,
            total_frames: 0,
            room_name: String::new(),
            percent_text: String::new(),
            start_unix_secs,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RpcStatus {
    Disabled,
    MissingClientId,
    Disconnected,
    Connected,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedPresence {
    pub details: Option<String>,
    pub state: Option<String>,
    pub start_unix_secs: Option<i64>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
}

pub fn current_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn format_duration_secs(total_secs: f64) -> String {
    let whole = if total_secs.is_finite() && total_secs > 0.0 {
        total_secs.floor() as u64
    } else {
        0
    };
    let hours = whole / 3600;
    let mins = (whole % 3600) / 60;
    let secs = whole % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, mins, secs)
    } else {
        format!("{:02}:{:02}", mins, secs)
    }
}

pub fn format_frame_timecode(frame: usize, fps: u32) -> String {
    let secs = frame as f64 / f64::from(fps.max(1));
    format_duration_secs(secs)
}

pub fn format_frames_text(current: usize, total: usize) -> String {
    if total > 0 && total != current {
        format!("{} / {}f", current, total)
    } else {
        format!("{}f", current)
    }
}

pub fn sanitize_setting_text(s: &str) -> String {
    s.replace(['\0', '\r', '\n'], " ").trim().to_owned()
}

pub fn clean_rendered_line(raw: &str) -> String {
    let mut s = raw.replace(['\0', '\r', '\n'], " ");
    loop {
        let next = s
            .replace("()", "")
            .replace("[]", "")
            .replace("  ", " ")
            .replace("| |", "|")
            .replace("||", "|");
        if next == s {
            break;
        }
        s = next;
    }

    let mut parts: Vec<&str> = s
        .split('|')
        .map(|part| part.trim().trim_matches(':').trim_matches('-').trim())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    let mut joined = parts.drain(..).collect::<Vec<_>>().join(" | ");
    joined = joined.trim().trim_end_matches(':').trim_end_matches('-').trim().to_owned();
    if joined.is_empty() {
        return String::new();
    }

    if joined.len() > 128 {
        let mut end = 0usize;
        for (idx, ch) in joined.char_indices() {
            let next_end = idx + ch.len_utf8();
            if next_end > 125 {
                break;
            }
            end = next_end;
        }
        joined.truncate(end);
        while joined.ends_with(' ') || joined.ends_with('|') {
            joined.pop();
        }
        joined.push_str("...");
    }

    if joined.chars().count() == 1 {
        joined.push(' ');
    }
    joined
}

fn expand_template(template: &str, settings: &DiscordRpcSettings, snap: &ActivitySnapshot) -> Option<String> {
    let project = if settings.show_project_title {
        if !snap.project_title.trim().is_empty() {
            snap.project_title.trim()
        } else if !snap.title.trim().is_empty() {
            snap.title.trim()
        } else {
            snap.game_title.trim()
        }
    } else {
        ""
    };
    let title = if settings.show_project_title {
        if !snap.title.trim().is_empty() {
            snap.title.trim()
        } else if !snap.project_title.trim().is_empty() {
            snap.project_title.trim()
        } else {
            snap.game_title.trim()
        }
    } else {
        ""
    };
    let game = if settings.show_project_title {
        snap.game_title.trim()
    } else {
        ""
    };
    let time = if settings.show_time { snap.time_text.trim() } else { "" };
    let save = if settings.show_save { snap.save_label.trim() } else { "" };
    let save_title = if settings.show_save { snap.save_title.trim() } else { "" };
    let frames = if settings.show_frames {
        format_frames_text(snap.current_frame, snap.total_frames)
    } else {
        String::new()
    };
    let frame = if settings.show_frames {
        snap.current_frame.to_string()
    } else {
        String::new()
    };
    let total_frames = if settings.show_frames {
        snap.total_frames.to_string()
    } else {
        String::new()
    };

    let out = template
        .replace("{project}", project)
        .replace("{title}", title)
        .replace("{game}", game)
        .replace("{time}", time)
        .replace("{save_title}", save_title)
        .replace("{save}", save)
        .replace("{frames}", &frames)
        .replace("{frame}", &frame)
        .replace("{total_frames}", &total_frames)
        .replace("{room}", snap.room_name.trim())
        .replace("{percent}", snap.percent_text.trim());

    let cleaned = clean_rendered_line(&out);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub fn render_presence(settings: &DiscordRpcSettings, snap: &ActivitySnapshot) -> Option<RenderedPresence> {
    if !settings.enabled || settings.client_id.trim().is_empty() {
        return None;
    }
    if snap.mode == ActivityMode::Launcher && !settings.show_in_launcher {
        return None;
    }

    let (details_tpl, state_tpl) = match snap.mode {
        ActivityMode::Launcher => (&settings.launcher_details, &settings.launcher_state),
        ActivityMode::TasEditor => (&settings.tas_editor_details, &settings.tas_editor_state),
        ActivityMode::WatchingReplay => (&settings.watching_replay_details, &settings.watching_replay_state),
        ActivityMode::RecordingReplay => (&settings.recording_replay_details, &settings.recording_replay_state),
        ActivityMode::PlayingGame => (&settings.playing_game_details, &settings.playing_game_state),
    };

    let details = expand_template(details_tpl, settings, snap);
    let state = expand_template(state_tpl, settings, snap);
    let large_image = {
        let trimmed = settings.icon_url_or_key.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    };
    let large_text = {
        let trimmed = clean_rendered_line(&settings.icon_tooltip);
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    };
    let start_unix_secs = (settings.show_elapsed_timer && snap.start_unix_secs > 0).then_some(snap.start_unix_secs);

    Some(RenderedPresence {
        details,
        state,
        start_unix_secs,
        large_image,
        large_text,
    })
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            },
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn build_handshake_json(client_id: &str) -> String {
    let mut out = String::with_capacity(32 + client_id.len());
    out.push_str("{\"v\":1,\"client_id\":");
    push_json_str(&mut out, client_id.trim());
    out.push('}');
    out
}

pub fn build_set_activity_json(pid: u32, nonce: u64, activity: Option<&RenderedPresence>) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(256);
    let _ = write!(out, "{{\"cmd\":\"SET_ACTIVITY\",\"args\":{{\"pid\":{},\"activity\":", pid);
    match activity {
        None => out.push_str("null"),
        Some(act) => {
            out.push_str("{\"type\":0");
            if let Some(ref details) = act.details {
                out.push_str(",\"details\":");
                push_json_str(&mut out, details);
            }
            if let Some(ref state) = act.state {
                out.push_str(",\"state\":");
                push_json_str(&mut out, state);
            }
            if let Some(start) = act.start_unix_secs {
                let _ = write!(out, ",\"timestamps\":{{\"start\":{}}}", start);
            }
            if act.large_image.is_some() || act.large_text.is_some() {
                out.push_str(",\"assets\":{");
                let mut first = true;
                if let Some(ref img) = act.large_image {
                    out.push_str("\"large_image\":");
                    push_json_str(&mut out, img);
                    first = false;
                }
                if let Some(ref txt) = act.large_text {
                    if !first {
                        out.push(',');
                    }
                    out.push_str("\"large_text\":");
                    push_json_str(&mut out, txt);
                }
                out.push('}');
            }
            out.push('}');
        },
    }
    let _ = write!(out, "}},\"nonce\":\"{}-{}\"}}", pid, nonce);
    out
}

pub fn encode_ipc_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut buf = Vec::with_capacity(8 + bytes.len());
    buf.extend_from_slice(&opcode.to_le_bytes());
    buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(bytes);
    buf
}

#[cfg(windows)]
type RawIpcStream = std::fs::File;
#[cfg(unix)]
type RawIpcStream = std::os::unix::net::UnixStream;

struct IpcConnection {
    stream: RawIpcStream,
    client_id: String,
    nonce: u64,
}

impl IpcConnection {
    #[cfg(windows)]
    fn open_raw_stream() -> io::Result<RawIpcStream> {
        let mut last_err = io::Error::new(io::ErrorKind::NotFound, "Discord IPC pipe not found");
        for idx in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{}", idx);
            match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => return Ok(file),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    #[cfg(unix)]
    fn open_raw_stream() -> io::Result<RawIpcStream> {
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Ok(val) = std::env::var(key) {
                if !val.trim().is_empty() {
                    dirs.push(std::path::PathBuf::from(val));
                }
            }
        }
        dirs.push(std::path::PathBuf::from("/tmp"));

        let mut last_err = io::Error::new(io::ErrorKind::NotFound, "Discord IPC socket not found");
        for dir in dirs {
            for idx in 0..10 {
                let candidate = dir.join(format!("discord-ipc-{}", idx));
                match std::os::unix::net::UnixStream::connect(&candidate) {
                    Ok(sock) => {
                        let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
                        let _ = sock.set_write_timeout(Some(Duration::from_secs(3)));
                        return Ok(sock);
                    },
                    Err(e) => last_err = e,
                }
            }
        }
        Err(last_err)
    }

    fn connect(client_id: &str) -> io::Result<Self> {
        let stream = Self::open_raw_stream()?;
        let mut conn = Self {
            stream,
            client_id: client_id.to_owned(),
            nonce: 0,
        };
        let handshake = build_handshake_json(client_id);
        conn.write_frame(OP_HANDSHAKE, &handshake)?;
        let (op, _body) = conn.read_frame_handling_pings()?;
        if op == OP_CLOSE {
            return Err(io::Error::new(io::ErrorKind::ConnectionReset, "Discord closed handshake"));
        }
        Ok(conn)
    }

    fn write_frame(&mut self, opcode: u32, payload: &str) -> io::Result<()> {
        let frame = encode_ipc_frame(opcode, payload);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }

    fn read_single_frame(&mut self) -> io::Result<(u32, Vec<u8>)> {
        let mut header = [0u8; 8];
        self.stream.read_exact(&mut header)?;
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        if len > MAX_IPC_FRAME_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Discord IPC frame too large"));
        }
        let mut body = vec![0u8; len];
        if len > 0 {
            self.stream.read_exact(&mut body)?;
        }
        Ok((opcode, body))
    }

    fn read_frame_handling_pings(&mut self) -> io::Result<(u32, Vec<u8>)> {
        loop {
            let (op, body) = self.read_single_frame()?;
            match op {
                OP_PING => {
                    let pong_str = String::from_utf8_lossy(&body);
                    self.write_frame(OP_PONG, &pong_str)?;
                },
                _ => return Ok((op, body)),
            }
        }
    }

    fn set_activity(&mut self, activity: Option<&RenderedPresence>) -> io::Result<()> {
        self.nonce = self.nonce.wrapping_add(1);
        let payload = build_set_activity_json(std::process::id(), self.nonce, activity);
        self.write_frame(OP_FRAME, &payload)?;
        let (op, _body) = self.read_frame_handling_pings()?;
        if op == OP_CLOSE {
            return Err(io::Error::new(io::ErrorKind::ConnectionReset, "Discord closed IPC connection"));
        }
        Ok(())
    }

    fn close(mut self) {
        let _ = self.set_activity(None);
        let _ = self.write_frame(OP_CLOSE, "{}");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DesiredState {
    Disabled,
    MissingClientId,
    Clear {
        client_id: String,
    },
    Active {
        client_id: String,
        presence: RenderedPresence,
    },
}

struct RpcShared {
    desired: DesiredState,
    generation: u64,
    status: RpcStatus,
    shutdown: bool,
    worker_exited: bool,
}

pub struct DiscordRpcClient {
    shared: Arc<(Mutex<RpcShared>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl DiscordRpcClient {
    pub fn new() -> Self {
        let shared = Arc::new((
            Mutex::new(RpcShared {
                desired: DesiredState::Disabled,
                generation: 0,
                status: RpcStatus::Disabled,
                shutdown: false,
                worker_exited: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("discord-rpc".to_owned())
            .spawn(move || rpc_worker_loop(&worker_shared))
            .ok();
        Self {
            shared,
            worker: handle,
        }
    }

    pub fn update(&self, settings: &DiscordRpcSettings, snapshot: &ActivitySnapshot, force: bool) {
        let next_desired = if !settings.enabled {
            DesiredState::Disabled
        } else {
            let cid = settings.client_id.trim();
            if cid.is_empty() {
                DesiredState::MissingClientId
            } else {
                match render_presence(settings, snapshot) {
                    Some(presence) => DesiredState::Active {
                        client_id: cid.to_owned(),
                        presence,
                    },
                    None => DesiredState::Clear {
                        client_id: cid.to_owned(),
                    },
                }
            }
        };

        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            if guard.shutdown {
                return;
            }
            if force || guard.desired != next_desired {
                guard.desired = next_desired;
                guard.generation = guard.generation.wrapping_add(1);
                cvar.notify_one();
            }
        }
    }

    pub fn clear(&self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            if guard.shutdown {
                return;
            }
            let next = match &guard.desired {
                DesiredState::Active { client_id, .. } | DesiredState::Clear { client_id } => {
                    DesiredState::Clear {
                        client_id: client_id.clone(),
                    }
                },
                other => other.clone(),
            };
            if guard.desired != next {
                guard.desired = next;
                guard.generation = guard.generation.wrapping_add(1);
                cvar.notify_one();
            }
        }
    }

    pub fn status(&self) -> RpcStatus {
        let (lock, _) = &*self.shared;
        lock.lock().map(|g| g.status).unwrap_or(RpcStatus::Disconnected)
    }
}

impl Default for DiscordRpcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DiscordRpcClient {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.shutdown = true;
            cvar.notify_one();
            let deadline = Instant::now() + Duration::from_millis(250);
            while !guard.worker_exited {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next_guard, res) = match cvar.wait_timeout(guard, rem) {
                    Ok(pair) => pair,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard = next_guard;
                if res.timed_out() {
                    break;
                }
            }
        }
        if let Some(handle) = self.worker.take() {
            let guard = lock.lock().ok();
            let exited = guard.as_ref().map(|g| g.worker_exited).unwrap_or(false);
            drop(guard);
            if exited {
                let _ = handle.join();
            }
        }
    }
}

fn rpc_worker_loop(shared: &Arc<(Mutex<RpcShared>, Condvar)>) {
    let (lock, cvar) = &**shared;
    let mut conn: Option<IpcConnection> = None;
    let mut last_sent_gen: u64 = u64::MAX;
    let mut last_connect_attempt: Option<Instant> = None;

    loop {
        let (desired, generation, shutdown) = {
            let guard = match lock.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            (guard.desired.clone(), guard.generation, guard.shutdown)
        };

        if shutdown {
            if let Some(c) = conn.take() {
                c.close();
            }
            if let Ok(mut guard) = lock.lock() {
                guard.status = RpcStatus::Disabled;
                guard.worker_exited = true;
                cvar.notify_all();
            }
            return;
        }

        match &desired {
            DesiredState::Disabled | DesiredState::MissingClientId => {
                if let Some(c) = conn.take() {
                    c.close();
                }
                last_sent_gen = generation;
                let next_status = if matches!(desired, DesiredState::Disabled) {
                    RpcStatus::Disabled
                } else {
                    RpcStatus::MissingClientId
                };
                if let Ok(mut guard) = lock.lock() {
                    guard.status = next_status;
                    if guard.shutdown || guard.generation != generation {
                        continue;
                    }
                    let _ = cvar.wait_timeout(guard, IDLE_WAIT);
                }
            },
            DesiredState::Clear { client_id } | DesiredState::Active { client_id, .. } => {
                if conn.as_ref().map(|c| c.client_id.as_str() != client_id.as_str()).unwrap_or(false) {
                    if let Some(old) = conn.take() {
                        old.close();
                    }
                    last_sent_gen = u64::MAX;
                }

                if conn.is_none() {
                    if let Some(prev) = last_connect_attempt {
                        if let Some(wait_dur) = RECONNECT_BACKOFF.checked_sub(prev.elapsed()) {
                            if let Ok(guard) = lock.lock() {
                                if guard.shutdown {
                                    continue;
                                }
                                let _ = cvar.wait_timeout(guard, wait_dur);
                            }
                            continue;
                        }
                    }
                    last_connect_attempt = Some(Instant::now());
                    match IpcConnection::connect(client_id) {
                        Ok(new_conn) => {
                            conn = Some(new_conn);
                            last_sent_gen = u64::MAX;
                            if let Ok(mut guard) = lock.lock() {
                                guard.status = RpcStatus::Connected;
                            }
                        },
                        Err(_) => {
                            if let Ok(mut guard) = lock.lock() {
                                guard.status = RpcStatus::Disconnected;
                                if guard.shutdown {
                                    continue;
                                }
                                let _ = cvar.wait_timeout(guard, RECONNECT_BACKOFF);
                            }
                            continue;
                        },
                    }
                }

                if generation != last_sent_gen {
                    let act = match &desired {
                        DesiredState::Active { presence, .. } => Some(presence),
                        DesiredState::Clear { .. } => None,
                        _ => unreachable!(),
                    };
                    let send_res = if let Some(ref mut c) = conn {
                        c.set_activity(act)
                    } else {
                        Ok(())
                    };
                    match send_res {
                        Ok(()) => {
                            last_sent_gen = generation;
                            if let Ok(mut guard) = lock.lock() {
                                guard.status = RpcStatus::Connected;
                            }
                        },
                        Err(_) => {
                            conn = None;
                            last_connect_attempt = Some(Instant::now());
                            if let Ok(mut guard) = lock.lock() {
                                guard.status = RpcStatus::Disconnected;
                                if guard.shutdown {
                                    continue;
                                }
                                let _ = cvar.wait_timeout(guard, RECONNECT_BACKOFF);
                            }
                            continue;
                        },
                    }
                }

                if let Ok(guard) = lock.lock() {
                    if guard.shutdown || guard.generation != generation {
                        continue;
                    }
                    let _ = cvar.wait_timeout(guard, IDLE_WAIT);
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_presence_formats_tas_editor_watching_and_recording_modes() {
        let mut settings = DiscordRpcSettings::default();
        assert_eq!(settings.client_id, "1577843861617774594");
        assert_eq!(
            settings.icon_url_or_key,
            "https://raw.githubusercontent.com/OpenGMK/OpenGMK/master/assets/logo/opengmk_sqr_crop.png"
        );
        assert_eq!(settings.update_interval_secs, 3);

        // 1. TAS Editor: [Title Project] [Time] [Save] [Frames]
        let tas_snap = ActivitySnapshot {
            mode: ActivityMode::TasEditor,
            project_title: "MyBoshyTAS".to_owned(),
            title: "MyBoshyTAS".to_owned(),
            game_title: "I Wanna Be The Boshy".to_owned(),
            time_text: "01:23".to_owned(),
            save_label: "Save #3 - Sonic".to_owned(),
            save_title: "Sonic".to_owned(),
            current_frame: 4150,
            total_frames: 5000,
            room_name: "rSonic".to_owned(),
            percent_text: "83%".to_owned(),
            start_unix_secs: 1700000000,
        };
        let p = render_presence(&settings, &tas_snap).unwrap();
        assert_eq!(p.details.as_deref(), Some("TAS Editor: MyBoshyTAS"));
        assert_eq!(p.state.as_deref(), Some("01:23 | Save #3 - Sonic | 4150 / 5000f"));
        assert_eq!(p.start_unix_secs, Some(1700000000));
        assert_eq!(p.large_image.as_deref(), Some(DEFAULT_DISCORD_ICON_URL));

        // 2. Toggle off Save -> separator collapses cleanly
        settings.show_save = false;
        let p_no_save = render_presence(&settings, &tas_snap).unwrap();
        assert_eq!(p_no_save.state.as_deref(), Some("01:23 | 4150 / 5000f"));

        // 3. Watching Replay with custom activity template
        settings.watching_replay_details = "Смотрю повтор: {title}".to_owned();
        let watch_snap = ActivitySnapshot {
            mode: ActivityMode::WatchingReplay,
            title: "boss_clear.gmtas".to_owned(),
            time_text: "00:45 / 02:10".to_owned(),
            current_frame: 2250,
            total_frames: 6500,
            start_unix_secs: 1700000100,
            ..ActivitySnapshot::launcher(1700000100)
        };
        let p_watch = render_presence(&settings, &watch_snap).unwrap();
        assert_eq!(p_watch.details.as_deref(), Some("Смотрю повтор: boss_clear.gmtas"));
        assert_eq!(p_watch.state.as_deref(), Some("00:45 / 02:10"));

        // 4. Recording Replay
        let rec_snap = ActivitySnapshot {
            mode: ActivityMode::RecordingReplay,
            title: "tas_recording.mkv".to_owned(),
            time_text: "00:30 / 01:00".to_owned(),
            percent_text: "50%".to_owned(),
            start_unix_secs: 1700000200,
            ..ActivitySnapshot::launcher(1700000200)
        };
        let p_rec = render_presence(&settings, &rec_snap).unwrap();
        assert_eq!(p_rec.details.as_deref(), Some("Recording Replay: tas_recording.mkv"));
        assert_eq!(p_rec.state.as_deref(), Some("00:30 / 01:00 (50%)"));

        // 5. Disabled returns None
        settings.enabled = false;
        assert!(render_presence(&settings, &tas_snap).is_none());
    }

    #[test]
    fn clean_rendered_line_handles_utf8_clamping_and_min_length() {
        assert_eq!(clean_rendered_line("X"), "X ");
        assert_eq!(clean_rendered_line("TAS Editor:   |   |  "), "TAS Editor");
        assert_eq!(clean_rendered_line("Recording Replay: test () []"), "Recording Replay: test");

        let long_ru = "Очень длинное название проекта ".repeat(8);
        let clamped = clean_rendered_line(&long_ru);
        assert!(clamped.len() <= 128);
        assert!(clamped.ends_with("..."));
    }

    #[test]
    fn build_set_activity_json_and_frame_encoding_are_valid() {
        let presence = RenderedPresence {
            details: Some("TAS Editor: \"Quote\"\\Slash".to_owned()),
            state: Some("00:10 | Save #1".to_owned()),
            start_unix_secs: Some(1700000000),
            large_image: Some(DEFAULT_DISCORD_ICON_URL.to_owned()),
            large_text: Some(DEFAULT_DISCORD_ICON_TEXT.to_owned()),
        };
        let json = build_set_activity_json(4242, 7, Some(&presence));
        assert!(json.contains("\"cmd\":\"SET_ACTIVITY\""));
        assert!(json.contains("\"pid\":4242"));
        assert!(json.contains("\"nonce\":\"4242-7\""));
        assert!(json.contains("\\\"Quote\\\"\\\\Slash"));
        assert!(json.contains(DEFAULT_DISCORD_ICON_URL));
        assert!(json.contains("\"timestamps\":{\"start\":1700000000}"));

        let cleared = build_set_activity_json(4242, 8, None);
        assert!(cleared.contains("\"activity\":null"));

        let frame = encode_ipc_frame(OP_FRAME, "{\"ok\":1}");
        assert_eq!(&frame[0..4], &1u32.to_le_bytes());
        assert_eq!(&frame[4..8], &8u32.to_le_bytes());
        assert_eq!(&frame[8..], b"{\"ok\":1}");
    }
}

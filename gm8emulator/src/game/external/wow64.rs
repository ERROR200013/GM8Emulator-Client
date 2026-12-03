#![cfg(not(all(target_os = "windows", target_arch = "x86")))]

use super::dll;
use byteorder::{ReadBytesExt, WriteBytesExt, LE};
use dll::PROTOCOL_VERSION;
use serde::de;
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

include!(concat!(env!("OUT_DIR"), "/embedded_wow64.rs"));

const PROCESS_DEFAULT_NAME: &str = "gm8emulator-wow64.exe";
const PROCESS_ENV_OVERRIDE: &str = "OPENGMK_WOW64_BINARY";
static TEMP_EXTRACT_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct IpcExternal(i32);

struct ChildProcess {
    pub child: process::Child,
    msgbuf: Vec<u8>,
    pub stdin: process::ChildStdin,
    pub stdout: process::ChildStdout,
    owned_temp_binary: Option<PathBuf>,
}

pub struct IpcManager {
    child: Option<ChildProcess>,
}

impl IpcManager {
    pub fn new() -> Self {
        Self { child: None }
    }

    pub fn define(&mut self, signature: &dll::ExternalSignature) -> Result<IpcExternal, String> {
        // would just use get_or_insert for this but then i can't throw errors
        let child = match &mut self.child {
            Some(child) => child,
            None => self.child.get_or_insert(ChildProcess::new()?),
        };
        child.send(dll::Wow64Message::Define(signature.clone())).map(IpcExternal)
    }

    pub fn call(&mut self, external: &IpcExternal, args: &[dll::Value]) -> dll::Value {
        self.child.as_mut().unwrap().send(dll::Wow64Message::Call(external.0, args.to_vec())).unwrap()
    }

    pub fn free(&mut self, external: IpcExternal) {
        // eh who cares, don't error here
        self.child.as_mut().and_then(|c| c.send::<()>(dll::Wow64Message::Free(external.0)).ok());
    }
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn is_valid_cached_binary(path: &Path, expected_len: usize) -> bool {
    match fs::read(path) {
        Ok(existing) => existing.len() == expected_len && fnv1a64(&existing) == EMBEDDED_WOW64_HASH,
        Err(_) => false,
    }
}

pub fn extract_embedded_wow64(cache_dir: &Path) -> Result<(PathBuf, Option<PathBuf>), String> {
    let bytes = EMBEDDED_WOW64_EXE.ok_or_else(|| {
        format!(
            "{} was not found and no embedded wow64 bridge was compiled into this binary",
            PROCESS_DEFAULT_NAME
        )
    })?;

    let cached = cache_dir.join(format!("gm8emulator-wow64-v{}-{:016x}.exe", PROTOCOL_VERSION, EMBEDDED_WOW64_HASH));
    if cached.is_file() && is_valid_cached_binary(&cached, bytes.len()) {
        return Ok((cached, None));
    }

    fs::create_dir_all(cache_dir)
        .map_err(|e| format!("failed to create wow64 bridge cache directory {:?}: {}", cache_dir, e))?;

    let seq = TEMP_EXTRACT_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = process::id();
    let tmp_path = cache_dir.join(format!(
        "gm8emulator-wow64-v{}-{:016x}.{}.{}.tmp",
        PROTOCOL_VERSION, EMBEDDED_WOW64_HASH, pid, seq
    ));

    {
        let mut f = fs::File::create(&tmp_path)
            .map_err(|e| format!("failed to write embedded wow64 bridge {:?}: {}", tmp_path, e))?;
        f.write_all(bytes)
            .map_err(|e| format!("failed to write embedded wow64 bridge bytes: {}", e))?;
        f.sync_all()
            .map_err(|e| format!("failed to flush embedded wow64 bridge {:?}: {}", tmp_path, e))?;
    }

    if cached.exists() && !is_valid_cached_binary(&cached, bytes.len()) {
        let _ = fs::remove_file(&cached);
    }

    if fs::rename(&tmp_path, &cached).is_ok() {
        return Ok((cached, None));
    }

    if cached.is_file() && is_valid_cached_binary(&cached, bytes.len()) {
        let _ = fs::remove_file(&tmp_path);
        return Ok((cached, None));
    }

    let pid_path = cache_dir.join(format!(
        "gm8emulator-wow64-v{}-{:016x}-pid{}-{}.exe",
        PROTOCOL_VERSION, EMBEDDED_WOW64_HASH, pid, seq
    ));
    fs::rename(&tmp_path, &pid_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to prepare embedded wow64 bridge executable: {}", e)
    })?;
    Ok((pid_path.clone(), Some(pid_path)))
}

fn resolve_wow64_binary() -> Result<(PathBuf, Option<PathBuf>), String> {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    if let Some(raw_override) = env::var_os(PROCESS_ENV_OVERRIDE).filter(|v| !v.is_empty()) {
        let candidate = PathBuf::from(&raw_override);
        let resolved = if candidate.is_absolute() {
            candidate
        } else if let Some(ref dir) = exe_dir {
            dir.join(&candidate)
        } else {
            candidate
        };
        if !resolved.is_file() {
            return Err(format!(
                "{} points to {:?}, which does not exist",
                PROCESS_ENV_OVERRIDE, resolved
            ));
        }
        return Ok((resolved, None));
    }

    if let Some(ref dir) = exe_dir {
        let sibling = dir.join(PROCESS_DEFAULT_NAME);
        if sibling.is_file() {
            return Ok((sibling, None));
        }
    }

    let cache_dir = env::temp_dir().join("OpenGMK");
    extract_embedded_wow64(&cache_dir)
}

impl ChildProcess {
    pub fn new() -> Result<Self, String> {
        let (process_path, owned_temp_binary) = resolve_wow64_binary()?;
        Self::spawn_from_path(process_path, owned_temp_binary)
    }

    pub fn spawn_from_path(process_path: PathBuf, owned_temp_binary: Option<PathBuf>) -> Result<Self, String> {
        let mut child = if cfg!(windows) {
            #[cfg(windows)]
            use std::os::windows::process::CommandExt;
            let mut cmd = process::Command::new(&process_path);
            cmd.arg(dll::PROTOCOL_VERSION.to_string())
                .stdin(process::Stdio::piped())
                .stdout(process::Stdio::piped());
            #[cfg(windows)]
            cmd.creation_flags(0x0800_0000);
            cmd.spawn()
        } else {
            let mut wineprefix = std::env::current_dir().unwrap();
            wineprefix.push("opengmk-wine");
            process::Command::new("wine")
                .env("WINEDEBUG", "-all")
                .env("WINEPREFIX", &wineprefix)
                .arg(&process_path)
                .arg(dll::PROTOCOL_VERSION.to_string())
                .stdin(process::Stdio::piped())
                .stdout(process::Stdio::piped())
                .spawn()
        }
        .map_err(|e| {
            if let Some(ref tmp) = owned_temp_binary {
                let _ = fs::remove_file(tmp);
            }
            format!("failed to spawn child process ({:?}): {}", process_path, e)
        })?;
        let stdin = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        // make sure we're talking to the right version
        let mut version = [0; 2];
        if let Err(e) = stdout.read_exact(&mut version) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(ref tmp) = owned_temp_binary {
                let _ = fs::remove_file(tmp);
            }
            return Err(format!("couldn't receive gm8emulator-wow64 version: {}", e));
        }
        let version = u16::from_le_bytes(version);
        if version != dll::PROTOCOL_VERSION {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(ref tmp) = owned_temp_binary {
                let _ = fs::remove_file(tmp);
            }
            return Err(format!(
                "gm8emulator-wow64 version mismatch (expected {}, got {})",
                PROTOCOL_VERSION, version
            ));
        }
        Ok(Self {
            child,
            msgbuf: Vec::new(),
            stdin,
            stdout,
            owned_temp_binary,
        })
    }

    pub fn send<T>(&mut self, message: dll::Wow64Message) -> Result<T, String>
    where
        T: for<'de> de::Deserialize<'de>,
    {
        self.msgbuf.clear();
        bincode::serialize_into(&mut self.msgbuf, &message).expect("failed to serialize message (client)");
        assert!(self.msgbuf.len() <= u32::MAX as usize);
        self.stdin
            .write_u32::<LE>(self.msgbuf.len() as u32)
            .and_then(|_| self.stdin.write_all(self.msgbuf.as_slice()))
            .and_then(|_| self.stdin.flush())
            .map_err(|io| format!("failed to write to child stdin: {}", io))?;
        self.stdout
            .read_u32::<LE>()
            .and_then(|len| {
                let length = len as usize;
                self.msgbuf.clear();
                self.msgbuf.reserve(length);
                unsafe { self.msgbuf.set_len(length) };
                self.stdout.read_exact(self.msgbuf.as_mut_slice())
            })
            .map_err(|io| format!("failed to read from child stdout: {}", io))?;
        let response = bincode::deserialize::<Result<T, String>>(self.msgbuf.as_slice())
            .expect("failed to deserialize message (client)");
        response
    }
}

impl Drop for ChildProcess {
    fn drop(&mut self) {
        if self.send::<()>(dll::Wow64Message::Stop).is_err() {
            // TODO: `log` stuff
            eprintln!("failed to naturally stop wow64 server process, killing");

            // what a beautiful line
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        if let Some(tmp_path) = self.owned_temp_binary.take() {
            let _ = fs::remove_file(tmp_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn embedded_wow64_binary_is_present_valid_pe_and_hash_matches() {
        let bytes = EMBEDDED_WOW64_EXE.expect("embedded wow64 bridge should be compiled in");
        assert!(bytes.len() > 100_000, "unexpectedly small wow64 bridge: {} bytes", bytes.len());
        assert_eq!(&bytes[..2], b"MZ");
        assert_eq!(fnv1a64(bytes), EMBEDDED_WOW64_HASH);
    }

    #[test]
    fn embedded_wow64_extracts_reuses_cache_and_completes_live_handshake() {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let cache_dir = env::temp_dir().join(format!("opengmk_wow64_test_{}", nanos));

        let (first_path, first_owned) = extract_embedded_wow64(&cache_dir).expect("first extract should succeed");
        assert!(first_path.is_file());
        assert!(first_owned.is_none());

        let (second_path, second_owned) = extract_embedded_wow64(&cache_dir).expect("cache hit should succeed");
        assert_eq!(first_path, second_path);
        assert!(second_owned.is_none());

        let proc = ChildProcess::spawn_from_path(first_path, None).expect("embedded wow64 child handshake failed");
        drop(proc);

        let _ = fs::remove_dir_all(&cache_dir);
    }
}

use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
mod imp {
    use std::{
        ffi::OsString,
        mem,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
        ptr,
    };

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const MB_OK: u32 = 0x0000_0000;
    const MB_ICONERROR: u32 = 0x0000_0010;

    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;

    #[allow(non_snake_case)]
    #[repr(C)]
    struct OPENFILENAMEW {
        lStructSize: u32,
        hwndOwner: *mut std::ffi::c_void,
        hInstance: *mut std::ffi::c_void,
        lpstrFilter: *const u16,
        lpstrCustomFilter: *mut u16,
        nMaxCustFilter: u32,
        nFilterIndex: u32,
        lpstrFile: *mut u16,
        nMaxFile: u32,
        lpstrFileTitle: *mut u16,
        nMaxFileTitle: u32,
        lpstrInitialDir: *const u16,
        lpstrTitle: *const u16,
        Flags: u32,
        nFileOffset: u16,
        nFileExtension: u16,
        lpstrDefExt: *const u16,
        lCustData: usize,
        lpfnHook: *const std::ffi::c_void,
        lpTemplateName: *const u16,
        pvReserved: *mut std::ffi::c_void,
        dwReserved: u32,
        FlagsEx: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dwProcessId: u32) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hWnd: *mut std::ffi::c_void, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
        fn GetSaveFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn path_to_wide_null(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn try_attach_parent_console() -> bool {
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
    }

    pub fn show_error_box(title: &str, message: &str) {
        let title_w = to_wide_null(title);
        let msg_w = to_wide_null(message);
        unsafe {
            MessageBoxW(ptr::null_mut(), msg_w.as_ptr(), title_w.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }

    fn open_file_dialog(title: &str, filter_pairs: &[(&str, &str)], initial_dir: Option<&Path>) -> Option<PathBuf> {
        let mut filter_w: Vec<u16> = Vec::new();
        for (label, pattern) in filter_pairs {
            filter_w.extend(label.encode_utf16());
            filter_w.push(0);
            filter_w.extend(pattern.encode_utf16());
            filter_w.push(0);
        }
        filter_w.push(0);

        let title_w = to_wide_null(title);
        let dir_w = initial_dir.map(path_to_wide_null);
        let mut file_buf = vec![0u16; 32768];

        let mut ofn: OPENFILENAMEW = unsafe { mem::zeroed() };
        ofn.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.lpstrFilter = filter_w.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrInitialDir = dir_w.as_ref().map(|v| v.as_ptr()).unwrap_or(ptr::null());
        ofn.lpstrTitle = title_w.as_ptr();
        ofn.Flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST;

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok != 0 {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            Some(PathBuf::from(OsString::from_wide(&file_buf[..end])))
        } else {
            None
        }
    }

    fn save_file_dialog(
        title: &str,
        filter_pairs: &[(&str, &str)],
        default_ext: &str,
        default_name: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        let mut filter_w: Vec<u16> = Vec::new();
        for (label, pattern) in filter_pairs {
            filter_w.extend(label.encode_utf16());
            filter_w.push(0);
            filter_w.extend(pattern.encode_utf16());
            filter_w.push(0);
        }
        filter_w.push(0);

        let title_w = to_wide_null(title);
        let ext_w = to_wide_null(default_ext);
        let dir_w = initial_dir.map(path_to_wide_null);
        let mut file_buf = vec![0u16; 32768];
        for (i, ch) in default_name.encode_utf16().take(file_buf.len() - 1).enumerate() {
            file_buf[i] = ch;
        }

        let mut ofn: OPENFILENAMEW = unsafe { mem::zeroed() };
        ofn.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.lpstrFilter = filter_w.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrInitialDir = dir_w.as_ref().map(|v| v.as_ptr()).unwrap_or(ptr::null());
        ofn.lpstrTitle = title_w.as_ptr();
        ofn.lpstrDefExt = ext_w.as_ptr();
        ofn.Flags = OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT;

        let ok = unsafe { GetSaveFileNameW(&mut ofn) };
        if ok != 0 {
            let end = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let mut path = PathBuf::from(OsString::from_wide(&file_buf[..end]));
            if path.extension().is_none() {
                path.set_extension(default_ext);
            }
            Some(path)
        } else {
            None
        }
    }

    pub fn pick_game_exe(initial_dir: Option<&Path>) -> Option<PathBuf> {
        open_file_dialog(
            "Select GameMaker 8 Executable",
            &[("GameMaker Executables (*.exe)", "*.exe"), ("All Files (*.*)", "*.*")],
            initial_dir,
        )
    }

    pub fn pick_replay_file(initial_dir: Option<&Path>) -> Option<PathBuf> {
        open_file_dialog(
            "Select TAS Replay or Savestate",
            &[
                ("TAS / Savestate Files (*.gmtas;*.bin)", "*.gmtas;*.bin"),
                ("OpenGMK Replay (*.gmtas)", "*.gmtas"),
                ("OpenGMK Savestate (*.bin)", "*.bin"),
                ("All Files (*.*)", "*.*"),
            ],
            initial_dir,
        )
    }

    pub fn save_gmtas_file(initial_dir: Option<&Path>, default_name: &str) -> Option<PathBuf> {
        save_file_dialog(
            "Export TAS Replay (.gmtas)",
            &[("OpenGMK Replay (*.gmtas)", "*.gmtas"), ("All Files (*.*)", "*.*")],
            "gmtas",
            default_name,
            initial_dir,
        )
    }

    pub fn save_video_file(initial_dir: Option<&Path>, default_name: &str, default_mp4: bool) -> Option<PathBuf> {
        let (filters, def_ext): ([(&str, &str); 3], &str) = if default_mp4 {
            (
                [
                    ("MP4 Video (*.mp4)", "*.mp4"),
                    ("Matroska Video (*.mkv)", "*.mkv"),
                    ("All Files (*.*)", "*.*"),
                ],
                "mp4",
            )
        } else {
            (
                [
                    ("Matroska Video (*.mkv)", "*.mkv"),
                    ("MP4 Video (*.mp4)", "*.mp4"),
                    ("All Files (*.*)", "*.*"),
                ],
                "mkv",
            )
        };
        save_file_dialog("Save TAS Video (.mp4 / .mkv)", &filters, def_ext, default_name, initial_dir)
    }

    pub fn open_folder_in_explorer(dir: &Path) {
        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::path::{Path, PathBuf};

    pub fn try_attach_parent_console() -> bool {
        true
    }

    pub fn show_error_box(title: &str, message: &str) {
        eprintln!("{}: {}", title, message);
    }

    pub fn pick_game_exe(_initial_dir: Option<&Path>) -> Option<PathBuf> {
        None
    }

    pub fn pick_replay_file(_initial_dir: Option<&Path>) -> Option<PathBuf> {
        None
    }

    pub fn save_gmtas_file(_initial_dir: Option<&Path>, _default_name: &str) -> Option<PathBuf> {
        None
    }

    pub fn save_video_file(_initial_dir: Option<&Path>, _default_name: &str, _default_mp4: bool) -> Option<PathBuf> {
        None
    }

    pub fn open_folder_in_explorer(_dir: &Path) {}
}

pub fn try_attach_parent_console() -> bool {
    imp::try_attach_parent_console()
}

pub fn show_error_box(title: &str, message: &str) {
    imp::show_error_box(title, message);
}

pub fn pick_game_exe(initial_dir: Option<&Path>) -> Option<PathBuf> {
    imp::pick_game_exe(initial_dir)
}

pub fn pick_replay_file(initial_dir: Option<&Path>) -> Option<PathBuf> {
    imp::pick_replay_file(initial_dir)
}

pub fn save_gmtas_file(initial_dir: Option<&Path>, default_name: &str) -> Option<PathBuf> {
    imp::save_gmtas_file(initial_dir, default_name)
}

pub fn save_video_file(initial_dir: Option<&Path>, default_name: &str, default_mp4: bool) -> Option<PathBuf> {
    imp::save_video_file(initial_dir, default_name, default_mp4)
}

pub fn open_folder_in_explorer(dir: &Path) {
    imp::open_folder_in_explorer(dir)
}

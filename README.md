# OpenGMK Client

**OpenGMK Client** (`GM8Emulator-Client`) is an extended TAS client and emulator for **GameMaker 8 / 8.1** games (including IWBTG fangames and avoidance/precision games), built on top of [OpenGMK](https://github.com/OpenGMK/OpenGMK).

---

## 1. Project Goal

To make creating **TAS (Tool-Assisted Speedruns)**, playing back replays, and rendering high-quality GameMaker 8 videos as reliable, convenient, and accurate as possible — without emulator softlocks, physics/rendering desyncs, broken audio, or external launcher workarounds.

---

## 2. Project Concept

Instead of a barebones frame-stepping runner, OpenGMK Client brings everything together into a single standalone application:
- **Accurate deterministic GM8 emulation** (physics, collisions, timelines, alarms, surfaces, draw depth sorting, GML runtime);
- **Visual analysis and planning tools** (hitboxes, player & bullet trajectory prediction, magnifier, pixel ruler, TAS Assist / Solver);
- **Full-featured timeline and trick editing** (Input Editor with past/future frame editing, Window Trick with dedicated hotkeys, custom macros);
- **Production-ready playback & export pipeline** (reliable music and SFX in replays and `.mp4` / `.mkv` exports, customizable themes, EN/RU UI, and Discord Rich Presence).

At the same time, it maintains **100% compatibility** with existing `.gmtas`, `save*.bin`, `project.cfg`, and client configuration files.

---

## 3. Implemented Features & Fixes

### Standalone Launch & Usability
- **Embedded `gm8emulator-wow64` bridge**: `gm8emulator.exe` no longer depends on a separate external `gm8emulator-wow64` process to launch and run normally.
- **Separate FPS system**: independent **VSync** and **Unlimited FPS** toggles in Client Settings (applied live in both Launcher and TAS Studio).
- **Bilingual UI (EN / RU)**, custom color themes, and **Discord Rich Presence** (live mode, project name, frame count, room, and savestate info).

### TAS & Editing Tools
- **Window Trick**:
  - dedicated tool window with quick presets (`+50 ms` … `+1 min`), exact `delta_ms` input, and a live hold button (simulating dragging the GM8 window title bar);
  - keyboard/focus modes (`Time Jump Only`, `Release All / WM_KILLFOCUS`, `Cactus-Release Jump`, `Cactus-Release on Custom Key`);
  - **6 configurable hotkeys** (`Ctrl+W`, `Alt+W`, `Ctrl+Alt+W`, `F6` hold-to-freeze, `Alt+R`, `Alt+Backspace`);
  - automatic audio/music resync (including FMOD/SuperSound) on forward jumps `> 100 ms`, plus `Future Preview` integration.
- **Upgraded Input Editor**:
  - edit **past, current, and future** frames (key actions, `WT`, `RNG`, `Mouse`, insert/delete frames);
  - add any key column on the fly (`+ Key` / `Add Standard IWBTG Keys`);
  - dedicated **`WT`** column with amber badges and an inline editor popup;
  - **non-blocking time-budgeted re-simulation** (`12 ms` per UI frame), `O(N)` cached `WT` deltas, and an `Auto-Sync` toggle (cancellable anytime with `Esc`);
  - fixed Dear ImGui table assertion crashes when columns change or ranges are edited.
- **TAS Assist / Solver, Visual Overlays & Macros**:
  - hitbox overlays (player, hazards, solids, triggers), invisible colliders, and visual triggers;
  - player arc preview and bullet trajectory prediction (`ExactSim` & `Kinematic`), **Auto-Stop Before Death**, pixel magnifier, and ruler;
  - macro builder & presets (jumps, `Cactus-Release`, `Quick Restart + Wait 5f`, etc.), plus savestate titles and notes.

### GM8 Engine & Audio Fixes
- **Gameplay Accuracy & Softlock Prevention**:
  - fixed draw depth sorting, `create_sprite_colour` FBO, `persistent` rooms, paths, collisions, `bbox` updates, `sprite_index` / `mask_index` sync, and speculative simulation isolation;
  - fixed alarms, timelines, `continue` in `do..until` loops, `instance_change`, `InstanceList` deactivation, `position_empty`, keyboard string handling, and `ds_grid` bugs.
- **Audio, Music & Video Export**:
  - fixed replay SFX & BGM playback (new `LinearResampler`, `SkipSource`, WAV compatibility, mixer fades, and `sync_active_sounds_to_mixer`);
  - added built-in emulation for external audio DLLs (**`GMFMODSimple`**, **`SuperSound`**, **`Caster`**) and FFmpeg fallback decoding for `.ogg` and other formats;
  - resolved A/V desync during `.mp4` / `.mkv` video dumping.

---

## 4. Development Stage

The project is in **active development (Beta / Working Production Client)**:
- core TAS recording, frame-by-frame analysis, Window Trick, replay playback, and video rendering are fully functional and covered by unit tests;
- ongoing work focuses on edge-case GML compatibility, rare external DLLs, and performance optimizations for heavy fangames.

---

## 5. How OpenGMK Client Differs from Original OpenGMK

| Feature | Original OpenGMK | OpenGMK Client |
|---|---|---|
| Standalone launch without external `wow64` | Requires external `gm8emulator-wow64` | Embedded into a single `gm8emulator.exe` |
| Player & bullet trajectory prediction | No | Yes (`ExactSim` / `Kinematic`, `Future Preview`) |
| Hitboxes, colliders, triggers, magnifier | Minimal / No | Full customizable overlay suite |
| Window Trick + dedicated hotkeys | Raw `.gmtas` field only | Full UI, `F6` hold, presets, 6 hotkeys, audio resync |
| Input Editor | Future frames only | Past/current/future frames + `WT` column + `+ Key` + non-blocking sync |
| Replay & video music/SFX | Broken looping BGM, `.ogg`, FMOD issues | Mixer resync + `GMFMODSimple` / `SuperSound` / `Caster` emulation |
| FPS system | Coupled cap / VSync | Separate `VSync` and `Unlimited FPS` controls |
| Macros, EN/RU UI, Discord RPC | No | Built-in |

---

## 6. Build Instructions

### Prerequisites
- **OS**: Windows 10 / 11 (x64)
- **Rust**: current `stable` toolchain (note: `rust-toolchain.toml` historically pins `1.77`, while the current `Cargo.lock` requires up-to-date `stable`)
- **Optional (for video export & `.ogg` decoding)**: `ffmpeg` available in `PATH` or next to the executable

### Build Commands (PowerShell)

```powershell
# Clone the repository
git clone https://github.com/ERROR200013/GM8Emulator-Client.git
cd GM8Emulator-Client

# Ensure the stable toolchain is installed
rustup toolchain install stable

# Build the release binary
cargo +stable build --release -p gm8emulator

# Copy the built executable to the root folder (optional)
Copy-Item -Force .\target\release\gm8emulator.exe .\gm8emulator.exe
```

### Run Unit Tests

```powershell
cargo +stable test -q -p gm8emulator window_trick
cargo +stable test -q -p gm8emulator input_edit
cargo +stable test -q -p gm8emulator game::audio
cargo +stable test -q -p gm8emulator game::replay
cargo +stable test -q -p gm8emulator record_settings
```

---

## 7. User Guide

1. **Launch & Game Selection**
   - Run `gm8emulator.exe`.
   - Select your GameMaker 8 `.exe`, choose **TAS Studio / Record** or **Replay** mode, and configure language, theme, `VSync`, or `Unlimited FPS` in **Themes & Client** (`Client Settings`).

2. **Basic TAS Recording**
   - `Space` — advance 1 frame (`Advance`).
   - `Q` / `W` — quicksave / quickload the selected savestate slot (`save1.bin`…`save16.bin`).
   - `X` / `C` — step backward / forward through recorded frames.
   - `F2` (as a game key in the input keyboard) — records a full game restart (`game_restart()`) into the TAS, while `R` performs the usual save-point restart.

3. **Using `Input Editor`**
   - Open `Windows -> Open -> Input Editor`.
   - Click **`+ Key`** to add any key columns you need (e.g., `Add Standard IWBTG Keys`).
   - Left/right-click cells on any frame (including past frames) to edit key actions, `RNG`, and `Mouse`, or double-click a frame number to seek directly to it.
   - Click any **`WT`** cell to add/edit/clear Window Trick on a frame or range. When batch-editing many past frames, you can disable `Auto-Sync` temporarily and click **`Sync Now`** when done.

4. **Using `Window Trick`**
   - Open the `Window Trick` window from `Control` or press **`Ctrl+W`**.
   - Enter `delta_ms` (or use presets), or hold the drag button / **`F6`** key to measure real-time freeze duration.
   - Use **`Alt+W`** (arm next frame), **`Ctrl+Alt+W`** (apply & advance +1), **`Alt+R`** (release all held keys), or **`Alt+Backspace`** (cancel armed jump).

5. **Exporting Replays & Video**
   - Use **`Export .gmtas...`** in `Control` or `File` to save your TAS file.
   - Use **`File -> Export TAS Video (.mp4 / .mkv)...`** to render a video with synchronized game audio.

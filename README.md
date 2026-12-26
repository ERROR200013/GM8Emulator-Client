# OpenGMK Client

> [!WARNING]
> This client was written by AI. It can make mistakes, and the client may not work properly (at the moment, everything works great). If you encounter any malfunctions or bugs in the client, please open an issue.

**OpenGMK Client** (`GM8Emulator-Client`) is a custom fork of [OpenGMK](https://github.com/OpenGMK/OpenGMK) built specifically for making **GameMaker 8 / 8.1** TASes (especially *I Wanna* fangames and avoidance bosses), watching replays, and dumping clean video without fighting the emulator.

---

## Goal & Why This Exists

Anyone who has TASed GM8 fangames knows the usual pain points: visual glitches, physics breaking mid-run, broken music or missing sound effects in replays, external `wow64` process headaches, slow scrubbing in long runs, and clunky frame editing.

The goal of this project is simple — give TASers a single reliable tool where the game behaves properly, audio actually works, and all the tools you need for routing, live inspection, and fine-tuning are built right in.

---

## Project Concept

Instead of keeping OpenGMK as a barebones frame-stepper, OpenGMK Client wraps accurate GM8 emulation into an all-in-one studio:
- **Fix the game itself first** — accurate rendering, collisions, alarms, timelines, RNG preservation, and GML behavior so runs don't desync or softlock.
- **Give clear visual feedback** — hitboxes, player arc preview, bullet prediction, pixel ruler, magnifier, and a customizable viewport RAM Watch HUD right on top of the game.
- **Automate routing & cleanup** — Shortcut Finder and the Recorded Segment Optimizer find fast, deathless routes through needle rooms and shave extra frames from recorded segments.
- **Make editing painless** — edit any frame in Input Editor backed by an LZ4-compressed Greenzone, trigger Window Tricks with hotkeys, and scrub long replays smoothly.
- **Keep compatibility intact** — `.gmtas`, `save*.bin`, and `project.cfg` stay compatible.

---

## What's Been Added & Fixed

### Standalone Launch & QoL
- **No external `gm8emulator-wow64` needed**: the `wow64` bridge is embedded directly into `gm8emulator.exe`.
- **Separate VSync & Unlimited FPS**: toggle VSync or uncap FPS independently in Client Settings and in Replay mode without restarting.
- **Bilingual UI (English / Russian)**, custom themes, savestate slot names/notes, and **Discord Rich Presence**.

### Shortcut Finder & Recorded Segment Optimizer
- **Automated Room Routing**:
  - Two-stage solver (`FastSurrogatePlanner` + Go-Explore fallback) that analyzes room geometry, hazards, buttons/triggers, moving spikes, and warps, then draws the trajectory in the viewport so you can accept or rescan.
  - Supports **custom target points**, ordered **waypoints**, **multithreaded** landing/graph expansion (`std::thread::scope`), anti-zigzag smoothing, and low-RAM room caching.
- **Fangame Tech Support**:
  - One-way platforms (including mid-air edge touch double-jump refreshes without needing to stand on top).
  - Jump-reset orbs (`jumpreset`), block corner-jumps for fast vertical climbs, moving hazards, and save/trigger filtering.
- **Recorded Segment Optimizer (`Opt Seg`)**:
  - Accessible directly from Input Editor (`Opt Seg` toolbar button or context menu `Optimize Segment...`) to re-solve or trim redundant frames on any recorded slice and verify the replacement against the real engine before applying.

### TAS Tools
- **Window Trick**:
  - Dedicated panel with `delta_ms` presets (`+50 ms` to `+1 min`), custom millisecond input, and a live hold button that mimics dragging the GM8 window title bar.
  - Focus/keyboard side-effects (`Time Jump Only`, `Release All / WM_KILLFOCUS`, `Cactus-Release` on Jump or any custom key).
  - **6 rebindable hotkeys** (`Ctrl+W`, `Alt+W`, `Ctrl+Alt+W`, `F6` hold, `Alt+R`, `Alt+Backspace`).
  - Automatic music/FMOD resync on forward jumps over `100 ms`, plus Future Preview support.
- **Input Editor & Greenzone**:
  - Edit **any frame** (past, current, or future) — keys, `WT`, `RNG`, `Mouse`, insert/delete frames, or double-click a frame number to jump straight to it.
  - **`+ Key`** menu (including a one-click *Add Standard IWBTG Keys* button), a dedicated **`WT`** column, and **`Opt Seg`** modal.
  - **LZ4 Greenzone (`GZ: ...`)**: keeps hot uncompressed snapshots for recent stepping and LZ4-compressed checkpoints across the timeline with configurable RAM budget (`greenzone_max_mb`, default 256 MB) and interval (`greenzone_interval`, default 60f) plus color-coded frame numbers (verified/checkpoint/WT).
  - Time-budgeted background re-simulation (`12 ms` per UI frame, cancellable with `Esc`) and an `Auto-Sync` toggle so editing past frames doesn't freeze the app, plus fixes for ImGui table crashes.
- **RAM / Instance Watch**:
  - Open via `Windows -> Open -> RAM / Instance Watch` (`watch_list.ini` per project).
  - Watch built-in variables (`x`, `y`, `hspeed`, `vspeed`, `speed`, `direction`, `gravity`, `friction`, `bbox_*`, `alarm[...]`, etc.), custom instance fields, or global variables on **Player**, **Object ID**, **Instance ID**, or **Global**.
  - Live frame-to-frame deltas, optional variable **Freeze** values, quick presets (`+ Player X/Y`, `+ H/VSpeed`, `+ BBox`), and a toggleable viewport **HUD overlay**.
- **TAS Assist, Overlays & Macros**:
  - Hitboxes (player, hazards, solids, triggers), invisible colliders, and visual triggers.
  - Player trajectory preview, bullet prediction (`ExactSim` & `Kinematic`), **Auto-Stop Before Death**, pixel magnifier, and ruler.
  - Custom macro builder & presets (including `Cactus-Release` and `Quick Restart + Wait 5f`).

### Engine, Replay, Audio & Video Pipeline
- **GM8 & Replay Accuracy**:
  - Fixed draw depth sorting, `create_sprite_colour` FBOs, persistent rooms, paths, collisions, `bbox` / `sprite_index` / `mask_index` sync, alarms, timelines, `do..until` `continue`, `instance_change`, `InstanceList` deactivation, `position_empty`, keyboard strings, and `ds_grid`.
  - Fixed `.gmtas` RNG seed export/preservation and Replay scrubbing past 30k+ frames + trajectory scan errors.
- **In-Memory LZ4 Compression**:
  - `CompressedSimSnapshot` and `CompressedSaveState` keep zero-copy shared handles for heavy immutable assets while LZ4-compressing mutable state in both Record Greenzone and Replay Player keyframes (128 MiB keyframe budget with uniform neighbor-gap eviction).
- **Audio & High-Speed Video Export**:
  - Fixed missing music and dropped SFX in replays (`LinearResampler`, `SkipSource`, WAV compat, mixer fades, `sync_active_sounds_to_mixer`).
  - Built-in emulation for **`GMFMODSimple`**, **`SuperSound`**, and **`Caster`**, plus FFmpeg fallback for `.ogg` and other formats.
  - **Triple-PBO async GPU→CPU readback** with buffer orphaning, background FFmpeg pipe thread (8 MB `BufWriter`, recycled frame buffers), `h264_nvenc` auto-detection with `libx264` fallback, and clean `.mp4` / `.mkv` A/V muxing.

---

## Development Stage

**Active development (working beta / daily driver).**  
All core features — TAS recording, Shortcut Finder, Segment Optimizer, Greenzone, RAM Watch, Window Trick, Input Editor, replay playback, and async video dumping — work out of the box and are backed by unit and E2E tests.

---

## OpenGMK Client vs. Original OpenGMK

| | Original OpenGMK | OpenGMK Client |
|---|---|---|
| **Launch** | Needs external `gm8emulator-wow64` | Single standalone `gm8emulator.exe` |
| **Visuals & Prediction** | No overlays or prediction | Hitboxes, colliders, player & bullet prediction, magnifier |
| **Shortcut Finder & Opt** | None | Automated room router (platforms, orbs, corner-jumps, waypoints) + Segment Optimizer |
| **Window Trick** | Raw `.gmtas` field only | Full UI, `F6` hold, 6 hotkeys, audio resync |
| **Input Editor & Memory** | Future frames only, raw RAM snapshots | Past/current/future frames, `WT` column, `Opt Seg`, **LZ4 Greenzone** |
| **RAM / Instance Watch** | Basic static instance reports | Live Watch window with deltas, freezes, presets, `watch_list.ini`, and game HUD overlay |
| **Replay & Audio** | Looping BGM, `.ogg`, FMOD, and long seeks often break | Fast LZ4 keyframes, fixed RNG export, `GMFMODSimple` / `SuperSound` / `Caster` emulation |
| **Video Export** | Blocking readback | Triple-PBO async GPU readback, 8 MB buffered pipe, `h264_nvenc` / `libx264` |
| **FPS Control** | Coupled cap / VSync | Independent `VSync` and `Unlimited FPS` (Record & Replay) |
| **Extras** | — | Macros, EN/RU UI, themes, Discord Rich Presence |

---

## Building from Source

You'll need **Windows 10/11 (x64)** and the **Rust `stable` toolchain** (note: `rust-toolchain.toml` still points to `1.77` from upstream, but `Cargo.lock` requires `stable`). Have `ffmpeg` in your `PATH` if you plan to export videos or decode `.ogg` audio.

```powershell
git clone https://github.com/ERROR200013/GM8Emulator-Client.git
cd GM8Emulator-Client

rustup toolchain install stable
cargo +stable build --release -p gm8emulator

# Optional: copy the binary to the repo root
Copy-Item -Force .\target\release\gm8emulator.exe .\gm8emulator.exe
```

To run the unit test suites:

```powershell
cargo +stable test --release -p gm8emulator --bin gm8emulator -- game::
```

The standard suite skips the two FFmpeg integration tests. To test MP4/MKV export and Ogg audio decoding, put FFmpeg on your `PATH` (with libx264, AAC, FLAC and libvorbis encoders), then run:

```powershell
cargo +stable test --release -p gm8emulator --bin gm8emulator -- ::ffmpeg_ --ignored
```

---

## Quick Usage Guide

**Free camera in TAS Studio** — Hover over the game and scroll to zoom, or drag with the middle mouse button to pan. Press `Home` to fit the whole room. Use `Page Up` and `Page Down` to zoom, and numpad `4/6/8/2` to move left, right, up and down. Press `End` or double-click the middle button to return to the game camera. The keyboard shortcuts can be reassigned in Keybindings.

You can pick a Shortcut Finder goal or waypoint anywhere in the overview. The camera draws room backgrounds, tiles and sprites without running game scripts. Custom Draw effects and the magnifier are available in the normal game view. Entering a new room or setting the TAS mouse position restores that view.

1. **Start a project**: Run `gm8emulator.exe`, pick your GM8 `.exe`, and choose **TAS Studio / Record** or **Replay**. Language, themes, `VSync`, and `Unlimited FPS` live in **Themes & Client**.
2. **Basic controls**: `Space` advances 1 frame, `Q`/`W` quicksave & quickload, `X`/`C` step backward/forward. In the input keyboard, **`F2`** sends a full `game_restart()` to the game, while **`R`** does a normal save-point restart.
3. **Input Editor & Greenzone**: Open `Windows -> Open -> Input Editor`. Use **`+ Key`** to add columns, click cells on any frame to edit inputs/`RNG`/`Mouse`, double-click a frame number to seek, or click **`WT`** to edit Window Tricks. Click **`GZ...`** on the status bar to adjust Greenzone RAM limit/checkpoint interval, or **`Opt Seg`** to trim frames from a recorded range.
4. **Shortcut Finder**: Open `Windows -> Open -> Find Shortcut`. Pick a warp or custom target/waypoints and start the scan; inspect the drawn path in the viewport and either accept playback or rescan.
5. **RAM / Instance Watch**: Open `Windows -> Open -> RAM / Instance Watch` to monitor Player, Object, Instance, or Global variables with live deltas, frozen values, and a viewport HUD overlay.
6. **Window Trick**: Press **`Ctrl+W`** (or click `Window Trick` in `Control`). Type `delta_ms`, pick a preset, or hold **`F6`** for real-time timing. **`Alt+W`** arms it, **`Ctrl+Alt+W`** applies and advances 1 frame, **`Alt+R`** releases all held keys, and **`Alt+Backspace`** cancels.
7. **Exporting**: Save `.gmtas` from `Control` or `File -> Export .gmtas...`, or render a video via `File -> Export TAS Video (.mp4 / .mkv)...` (with optional Unlimited FPS in Replay mode).

# OpenGMK Client

**OpenGMK Client** (`GM8Emulator-Client`) is a custom fork of [OpenGMK](https://github.com/OpenGMK/OpenGMK) built specifically for making **GameMaker 8 / 8.1** TASes (especially *I Wanna* fangames and avoidance bosses), watching replays, and dumping clean video without fighting the emulator.

---

## Goal & Why This Exists

Anyone who has TASed GM8 fangames knows the usual pain points: visual glitches, physics breaking mid-run, broken music or missing sound effects in replays, external `wow64` process headaches, and clunky frame editing.

The goal of this project is simple — give TASers a single reliable tool where the game behaves properly, audio actually works, and all the tools you need for routing and fine-tuning are built right in.

---

## Project Concept

Instead of keeping OpenGMK as a barebones frame-stepper, OpenGMK Client wraps accurate GM8 emulation into an all-in-one studio:
- **Fix the game itself first** — accurate rendering, collisions, alarms, timelines, and GML behavior so runs don't desync or softlock.
- **Give clear visual feedback** — hitboxes, player arc preview, bullet prediction, pixel ruler, and magnifier right on top of the game.
- **Make editing painless** — edit past or future frames in Input Editor, trigger Window Tricks with hotkeys, and reuse macros instead of clicking the same keys every frame.
- **Keep compatibility intact** — `.gmtas`, `save*.bin`, and `project.cfg` stay 100% compatible.

---

## What's Been Added & Fixed

### Standalone Launch & QoL
- **No external `gm8emulator-wow64` needed**: the `wow64` bridge is embedded directly into `gm8emulator.exe`.
- **Separate VSync & Unlimited FPS**: toggle VSync or uncap FPS independently in Client Settings without restarting.
- **Bilingual UI (English / Russian)**, custom themes, savestate slot names/notes, and **Discord Rich Presence**.

### TAS Tools
- **Window Trick**:
  - Dedicated panel with `delta_ms` presets (`+50 ms` to `+1 min`), custom millisecond input, and a live hold button that mimics dragging the GM8 window title bar.
  - Focus/keyboard side-effects (`Time Jump Only`, `Release All / WM_KILLFOCUS`, `Cactus-Release` on Jump or any custom key).
  - **6 rebindable hotkeys** (`Ctrl+W`, `Alt+W`, `Ctrl+Alt+W`, `F6` hold, `Alt+R`, `Alt+Backspace`).
  - Automatic music/FMOD resync on forward jumps over `100 ms`, plus Future Preview support.
- **Input Editor Overhaul**:
  - Edit **any frame** (past, current, or future) — keys, `WT`, `RNG`, `Mouse`, insert/delete frames, or double-click a frame number to jump straight to it.
  - `+ Key` menu (including a one-click *Add Standard IWBTG Keys* button) and a dedicated **`WT`** column.
  - Time-budgeted background re-simulation (`12 ms` per UI frame, cancellable with `Esc`) plus an `Auto-Sync` toggle so editing past frames doesn't freeze the app.
  - Fixed ImGui table crashes when columns change or ranges are edited.
- **TAS Assist, Overlays & Macros**:
  - Hitboxes (player, hazards, solids, triggers), invisible colliders, and visual triggers.
  - Player trajectory preview, bullet prediction (`ExactSim` & `Kinematic`), **Auto-Stop Before Death**, pixel magnifier, and ruler.
  - Custom macro builder & presets (including `Cactus-Release` and `Quick Restart + Wait 5f`).

### Engine & Audio Fixes
- **GM8 Accuracy**: fixed draw depth sorting, `create_sprite_colour` FBOs, persistent rooms, paths, collisions, `bbox` / `sprite_index` / `mask_index` sync, alarms, timelines, `do..until` `continue`, `instance_change`, `InstanceList` deactivation, `position_empty`, keyboard string handling, and `ds_grid`.
- **Audio & Video Dump**:
  - Fixed missing music and dropped SFX in replays (replaced resampler with `LinearResampler`, added `SkipSource`, WAV compat, mixer fades, and `sync_active_sounds_to_mixer`).
  - Built-in emulation for **`GMFMODSimple`**, **`SuperSound`**, and **`Caster`**, plus FFmpeg fallback for `.ogg` and other formats.
  - Fixed A/V desync when exporting `.mp4` / `.mkv` videos.

---

## Development Stage

**Active development (working beta / daily driver).**  
All core features — TAS recording, Window Trick, Input Editor, replay playback, and video dumping — work out of the box and are backed by unit tests. Ongoing updates mostly target edge-case GML compatibility and performance in heavy fangames.

---

## OpenGMK Client vs. Original OpenGMK

| | Original OpenGMK | OpenGMK Client |
|---|---|---|
| **Launch** | Needs external `gm8emulator-wow64` | Single standalone `gm8emulator.exe` |
| **Visuals & Prediction** | No overlays or prediction | Hitboxes, colliders, player & bullet prediction, magnifier |
| **Window Trick** | Raw `.gmtas` field only | Full UI, `F6` hold, 6 hotkeys, audio resync |
| **Input Editor** | Future frames only | Past/current/future frames, `WT` column, `+ Key`, non-blocking sync |
| **Audio / Video** | Looping BGM, `.ogg`, and FMOD often break | Fixed mixer resync + `GMFMODSimple` / `SuperSound` / `Caster` emulation |
| **FPS Control** | Coupled cap / VSync | Independent `VSync` and `Unlimited FPS` |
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

To run the unit tests:

```powershell
cargo +stable test -q -p gm8emulator window_trick
cargo +stable test -q -p gm8emulator input_edit
cargo +stable test -q -p gm8emulator game::audio
cargo +stable test -q -p gm8emulator game::replay
cargo +stable test -q -p gm8emulator record_settings
```

---

## Quick Usage Guide

1. **Start a project**: Run `gm8emulator.exe`, pick your GM8 `.exe`, and choose **TAS Studio / Record** or **Replay**. Language, themes, `VSync`, and `Unlimited FPS` live in **Themes & Client**.
2. **Basic controls**: `Space` advances 1 frame, `Q`/`W` quicksave & quickload, `X`/`C` step backward/forward. In the input keyboard, **`F2`** sends a full `game_restart()` to the game, while **`R`** does a normal save-point restart.
3. **Input Editor**: Open `Windows -> Open -> Input Editor`. Use **`+ Key`** to add columns, click cells on any frame to edit inputs/`RNG`/`Mouse`, double-click a frame number to seek, or click a **`WT`** cell to add/edit a Window Trick. If you're editing a lot of past frames at once, uncheck `Auto-Sync` and hit **`Sync Now`** when you're done.
4. **Window Trick**: Press **`Ctrl+W`** (or click `Window Trick` in `Control`). Type `delta_ms`, pick a preset, or hold **`F6`** for real-time timing. **`Alt+W`** arms it, **`Ctrl+Alt+W`** applies and advances 1 frame, **`Alt+R`** releases all held keys, and **`Alt+Backspace`** cancels.
5. **Exporting**: Save `.gmtas` from `Control` or `File -> Export .gmtas...`, or render a video via `File -> Export TAS Video (.mp4 / .mkv)...`.

# MTC to OSC / UDP

Native cross-platform timecode-to-OSC/UDP trigger tool built with Rust and `eframe`/`egui` (no Python, browser, or WebView2 required).

## Features

- **Timecode Input (`MTC` / `LTC`):**
  - **MTC (MIDI Timecode):** Quarter-frame & Full-frame SysEx decoding via `midir`, with auto-reconnect.
  - **LTC (SMPTE Linear Timecode):** Native audio input capture via `cpal` (CoreAudio / WASAPI), selectable channel, live VU signal meter, and automatic FPS detection (24 / 25 / 29.97 DF / 30).
- **MIDI Thru:** Forwards incoming MTC (with feedback-loop protection) or converts incoming LTC to MTC on the selected MIDI output.
- **OSC & UDP Triggers:** Fire custom OSC messages (with argument highlighting) or UDP strings (including Photon cue presets) on exact timecodes, with global `Mute Output` and `Offset` (`+`/`-`, scrubbing, numpad math).
- **Resolume Arena REST API Integration:**
  - Live online/offline status indicator.
  - Non-blocking `Sync`, `Import` (non-empty columns), and `Fetch`.
  - Bidirectional `/HH:MM:SS:FF` column timecode naming with debounced auto-write.
  - Experimental `Auto-remap` by persistent Column ID or clip signature.
- **Live Show Safety & Workflow:**
  - Global `Lock` (Show Mode), `Simple Mode` compact badges, `Mini` always-on-top clock mode.
  - `Undo` (`Cmd/Ctrl+Z`, 30 steps), atomic `cues.json` saving with `.bak` backup recovery, JSON import/export.
  - Inline cue table editing, `Edit Cue` / `New Cue` (single & range), bulk `Shift Selected` and `Delete Selected`.

## Build

```bash
# Run unit tests
cargo test

# Build release binary for current OS
cargo build --release
```

On macOS, user data is stored at `~/Library/Application Support/MTC-to-OSC/cues.json`. On Windows, `cues.json` is stored next to the `.exe`.

## Cross-compile for Windows (from macOS)

```bash
cargo-xwin build --release --target x86_64-pc-windows-msvc
```

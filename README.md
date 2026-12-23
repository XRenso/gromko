<div align="center">

<img src="docs/images/logo.svg" width="140" alt="Gromko">

# Gromko

**A light microphone denoiser with silly voice effects. No graphics card needed.**

[![Download](https://img.shields.io/github/v/release/XRenso/gromko?style=for-the-badge&label=Download&color=4cc764)](https://github.com/XRenso/gromko/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/XRenso/gromko/build.yml?style=for-the-badge&label=Build)](https://github.com/XRenso/gromko/actions)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-3a3d47?style=for-the-badge)
[![MIT](https://img.shields.io/badge/License-MIT-3a3d47?style=for-the-badge)](LICENSE)

[![English](https://img.shields.io/badge/English-4cc764?style=for-the-badge)](README.md)
[![Русский](https://img.shields.io/badge/%D0%A0%D1%83%D1%81%D1%81%D0%BA%D0%B8%D0%B9-3a3d47?style=for-the-badge)](README.ru.md)

<img src="docs/images/window-en.png" width="330" alt="The Gromko window">

</div>

## What it does

- **Removes noise:** keyboard, mouse, fan, finger snaps, breath. Between phrases there is full silence.
- **Evens out the volume:** a quiet microphone gets louder by itself.
- **Tunes itself to your voice:** you say one phrase, and the program sets the knobs.
- **Changes your voice:** Skype 2011, a kid from CS 1.6, a walkie-talkie, or your own profile.
- **Works on weak computers:** about 15% of one core and 60 MB of memory on a Ryzen 7 7735HS.
- **Updates in one click,** and can go back to an older version.

## Install

1. Download `gromko.exe` from [Releases](https://github.com/XRenso/gromko/releases/latest) and put it in its own folder.
2. Start it. If there is no VB-CABLE yet, press **Install VB-CABLE**.
3. In Discord or a game choose the microphone `CABLE Output`. Turn off noise suppression, echo
   cancellation and automatic gain there.

> [!NOTE]
> Windows may warn about an unknown publisher: the program has no paid signature.

**Why VB-CABLE?** On Windows other programs see only microphones that have a driver. The free
[VB-CABLE](https://vb-audio.com/Cable/) by VB-Audio is such a driver. It is donationware: if you like it,
support its author.

**The network:** the program gets the version list from GitHub when you open the window, and VB-CABLE from
its author's site when you press the button. Your voice never leaves the computer.

## Build

You need [Rust](https://rustup.rs) and the Visual C++ build tools.

    cargo run --release

The close button hides the window in the tray, Quit is in the tray menu. `--start` turns the sound on at
once, `--tray` starts without a window. The settings are in `gromko.toml` next to the program,
errors and crashes are in `gromko.log`. The log has device names and folders but no voice, and the program sends it
nowhere.

## How it works

Microphone → auto volume → denoiser → profile effects → VB-CABLE → Discord and games

| File | What it does |
|---|---|
| `src/dsp/` | sound processing, one file per effect |
| `src/engine.rs` | devices, queue, latency |
| `src/fast_output.rs` | fast output for VB-CABLE |
| `src/cable.rs` | VB-CABLE installation |
| `src/capture.rs`, `src/calibrate.rs` | tuning for a voice |
| `src/settings.rs`, `src/profiles.rs` | settings and voice profiles |
| `src/app.rs` | program state |
| `src/tray.rs` | main process: the tray, starting the window |
| `src/ui.rs` | the window, a separate process: when it closes, its memory is free |
| `src/protocol.rs` | messages between the two processes |
| `src/update.rs`, `src/net.rs` | versions from GitHub: download, install, go back |
| `src/autostart.rs` | start with Windows |
| `src/lang.rs`, `lang/ru.txt` | languages |
| `src/log.rs` | the log of errors and crashes |
| `src/icon.rs`, `build.rs` | the slime: tray, window and file icon |

- **New text in the window:** write English inside `tr!`. Add the Russian line to `lang/ru.txt` if you can.
- **New standard profile:** a line in `STANDARD` (`src/profiles.rs`), the button appears by itself.
- **New effect:** a file in `src/dsp/` with a struct that has `Processor`, parameters in `VoiceParams`,
  a line in `Chain::effects_only`, a slider with a hint in `fun_ui`.

The reasons behind decisions and the measurements are in [docs/DECISIONS.md](docs/DECISIONS.md). Rules for AI
tools are in [AGENTS.md](AGENTS.md).

## Checks

    cargo test
    cargo audit               # known vulnerabilities, needs: cargo install cargo-audit
    cargo test -- --ignored   # is the known VB-CABLE pack still on the site (downloads it)
    pwsh scripts/update.ps1   # build and replace the running program
    cargo run --release --example bench
    cargo run --release --example compare -- speech.wav
    cargo run --release --example profiles -- voice.wav folder   # listen to all profiles
    cargo run --release --example gate -- voice.wav words.wav    # silence in pauses, whole words
    cargo run --release --example calibrate -- voice.wav         # what calibration decides
    cargo run --release --example live -- "Realtek" 15 mute

## Release

1. Raise `version` in `Cargo.toml`, write what is new in `CHANGELOG.md`, run `cargo check`, commit.
2. Tag it with the same number and push: `git tag v0.2.0`, then `git push origin master v0.2.0`.
3. GitHub checks the code, builds the program and publishes the release. After that people see **Update**.

## License

[MIT](LICENSE). Licences of the libraries are in `licenses.txt` in every release.

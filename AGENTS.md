# Gromko: rules for AI tools

Gromko removes noise from a microphone and adds voice effects. Windows only, Rust, no graphics card.
The goal: a clean voice, low latency, weak computers. Do not add what works against it.

The code map is in `README.md`. The reasons behind decisions and the measurements are in
`docs/DECISIONS.md`. Read the right section before you change an approach.

## Checks

The work is ready when all three commands pass without errors and warnings:

    cargo fmt --check
    cargo clippy --all-targets
    cargo test

- Changed the libraries: run `cargo audit`. GitHub runs it on every push too.
- Changed the sound: compare before and after with `examples/compare.rs`. For pauses and word starts there is
  `examples/gate.rs`.
- Changed the load: run `cargo run --release --example bench`.
- Changed the window: add a test with `Hands` in `src/ui.rs`. It presses buttons without a real window.
- A test failed: find the reason first. Do not weaken a test to make it pass.
- Say plainly what you did not check. A person checks live sound and the look of the window.

The first release build takes 5-6 minutes. Run it in the background.

## What must not break

- **Audio thread:** no memory allocation, locks or file reads in `Processor::process` and `set_params`.
  `Chain::new` loads the models, so a model change restarts the sound.
- **Format:** inside `Chain` the sound is always mono, 48 kHz, frames of 480 samples.
- **Latency:** a block that delays the sound returns the delay from `delay()`.
- **Block order:** auto volume, denoiser with the gate, tone, pitch, robot, headset, echo and room, volume.
- **Window:** it is a separate process (`--window`). This frees its memory when it closes.
- **Borders:** `dsp` knows nothing about devices. `engine` knows nothing about the window. `ui` changes the
  sound only through `protocol`.
- **Settings:** an old `gromko.toml` must still open. A new field needs a default value.
- **Settings file:** only `Settings::save` writes it, through a new file and a rename. A file that cannot be read
  is kept as `gromko-broken.toml`.
- **Log:** never write to it from the audio thread. No voice in it, and it is sent nowhere.
- **Updates:** the release file is called `gromko.exe`. Old versions look for exactly this name and this
  repository. Every version must understand `--after`, or going back to it will not restart the program.
- **Cable:** VB-CABLE must never be chosen as the microphone. The sound would loop into itself.
- **Cable installer:** it gets administrator rights, so `src/cable.rs` starts only a file with a known
  SHA-256. Before you change the hash, check that VB-Audio signed the new file.

## Be careful

- `scripts/update.ps1` replaces the running program and interrupts the microphone. Ask the person first.
  With `-BuildOnly` it only builds.
- A `v*` tag on GitHub releases the version to all users at once. Push one only when the person asked.
  The release page takes its text from `CHANGELOG.md`: write it for users, with a short Russian summary.
- `examples/live.rs` plays sound to a real device. Name the output and add `mute`.

## Style

- Code, comments, documents and commits are in English. Use short sentences and simple words.
- Window text goes through `tr!` in English, and its Russian translation goes to `lang/ru.txt`.
  Russian is informal ("ты"). `README.ru.md` is for users: update it together with `README.md`.
- The window is simple: few elements, calm colours. Every setting has a hint.
- Do not put names of people's own devices into code and documents.
- Add a new dependency only if things are much harder without it.
- A commit is one short line in plain words, no body, no `feat:`. One commit per task.
- Write an important decision into `docs/DECISIONS.md`: what was chosen, why, which measurements.

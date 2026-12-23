# Decisions

Measured on 2026-12-23 on a laptop (Ryzen 7 7735HS, RTX 4060 Laptop, 16 GB).
The speech in quality measurements is synthetic, and so are the key clicks.

## D-01. Rust, processing on the CPU
Go did not fit: a garbage collector in real time and extra work with C libraries.
NVIDIA Broadcast took ~670 MB (~1.6 GB committed) and hardly loaded the graphics card. We win memory and do
not promise a higher average FPS.

## D-02. VB-CABLE instead of our own driver
Our own virtual microphone needs a driver signed by Microsoft (see D-18).
- Both ends of the cable are needed. The author once turned CABLE Input off, and Discord heard silence.
- The name depends on the Windows language: "CABLE Input" or "Speakers (VB-Audio Virtual Cable)".
  We look for "VB-Audio Virtual Cable" and skip the "16 Ch" variant.
- The installer makes the cable the default output, a person has to switch it back.
- We never play to speakers or headphones automatically: the microphone would howl.

## D-03. egui, the window is a separate process
We checked that Spotifast uses the same egui (~68 MB) and Discord Phoenix uses GPUI (~220 MB).
Standard Windows controls are lighter but hard to customize.
Closing a window inside one process left 70-80 MB behind and leaked with every opening.
With a separate process the tray holds a steady 16 MB with RNNoise and ~45 MB with DeepFilterNet.
The processes talk in JSON lines through stdin and stdout of the window.

The window is a "compact panel", which the author chose from three variants (the others were cards and a side
menu). The font is Segoe UI from Windows: the standard one has no arrows.

## D-04. The queue adjusts its speed
The clocks of the microphone and the output differ. Without correction the queue runs dry or grows in an hour.
The reserve is 8 ms. After every glitch it grows by 2 ms (up to 25) until the sound restarts: one click is
better than a permanent delay for everybody. The virtual output of Steam once glitched at 8 and 3 ms.
Normal outputs with 10 ms portions always get 7 ms more: without them the test with different clocks catches a
glitch every few seconds.
Measured on the cable during a build: one glitch in 15 s at 3 ms, none at 6 and 10 ms.

## D-05. DeepFilterNet3 by default, RNNoise as "Light"
The `deep-filter-rt` crate is pure Rust with the model inside. We read its code: it does not use the network.

| | RNNoise | DeepFilterNet3 |
|---|---|---|
| Clicks in pauses | -4 dB | -24 dB |
| Clarity of speech with clicks (was 7.3 dB) | 9.1 dB | 14.1 dB |
| Latency | 10 ms | 30 ms |

The post filter (beta 0.01-0.05) did not help: the same clicks, slightly worse speech.

## D-06. DeepFilterNet thresholds (-15, 35, 35)
By default (-10, 30, 20) the network skips the deep filtering stage on clean speech and damages the voice.
With the stage always on, the clarity of speech without clicks rose from 10.8 to 24 dB, with the same clicks.

## D-07. Auto volume before the denoiser
DeepFilterNet took speech with a peak of 0.02 and lower for noise and suppressed it by 30-79 dB.
We measure loudness only in frames where RNNoise hears speech (0% false on clicks) and which are 10 dB louder
than the background: RNNoise sometimes takes steady hiss for speech.
The target is -23 dB, it adapts within the first words and remembers about two seconds.

## D-08. The headset effect
The order: overload → hiss and hum → narrow band → grit. Overload stands before the filters on purpose, so that
bass breaks the whole sound, as in real life. `badness` leads smoothly from clean sound to the preset.

## D-09. A short output for VB-CABLE
cpal asks Windows for the normal 10 ms period and keeps the buffer full. VB-CABLE can do 2.7 ms through
`IAudioClient3`, so it has its own output (`src/fast_output.rs`). If a device cannot do this (Realtek, Steam,
Bluetooth, many USB microphones), the usual way through cpal works.

| Estimate, ms | Microphone | Denoiser | Queue | Output | Total |
|---|---|---|---|---|---|
| Before, reserve 15 | 13 | 30 | 25 | 41 | 110 |
| After, reserve 6 | 13 | 30 | 12 | 12 | 68 |
| After, reserve 10 | 13 | 30 | 16 | 12 | 72 |

There is almost nothing left to cut: DeepFilterNet3 itself needs 30 ms, the microphone period is 10 ms.
Latency inside the cable and Discord is not included.

## D-10. Autostart through the registry
A line in `HKCU\...\Run` with `--start --tray`: no administrator rights, visible in Task Manager.
After login a USB microphone may appear late. We never take the cable instead of a microphone (the sound would
loop into itself), and for the first 90 seconds we check if a better microphone has appeared.
If the file from this line is gone, the program was moved: the next start writes its new place. If the file is
still there, this is a second copy, and the line does not change.

## D-11. Voice profiles
A profile holds only the character of the voice (`Effects`). The denoiser, auto volume and devices are shared:
they depend on the room and the microphone, and switching a profile does not restart the sound.
- Standard profiles are ordinary: people can change and delete them, and bring deleted ones back.
- Edits go into the profile at once (there was a "Save" button, removed in D-12).
- Pitch changes by jumps of a voice period (`src/dsp/pitch.rs`): ~12 ms of latency, and only when the knob is
  not at zero. A spectral method would be cleaner, but with 40 ms of latency or more.
- Check the loudness of profiles with `examples/profiles.rs` on a real recording.

## D-12. A window without scrolling, calibration, "Hear myself"
The author disliked the long window, cut tooltips and too many profiles. Friends will use the program too.
- The window size is fixed. The main page has only everyday things, the rest is on the "Voice" and "Settings"
  pages. Put a new setting there, not on the main page.
- Hints are in a line at the bottom: tooltips were cut by the window edge.
- There are three standard profiles. "Normal" means no effects. Edits save themselves, "Reset" undoes them.
- No names of other people's hardware: we know the cable and virtual devices by their maker.
- Nothing is recorded to disk any more. Instead there is "Hear myself": a second output with its own queue and
  counters. It does not turn on for the output that other people hear. It stops when the window closes.
- Calibration (`src/calibrate.rs`) compares the bands of the denoised speech with the average speech spectrum
  and corrects 70% of the difference. The result goes to the "My voice" profile, at about -20 dB.
  It does not touch the denoiser. Length: D-14. Tested on synthetic speech and one old recording, not by ear.

## D-13. A gate after the denoiser
In pauses the author heard finger snaps, the laptop, keys and breath. The network had not changed: it always
left -50 to -60 dB in pauses, in places up to -36. "Hear myself" just made it audible.
Now there is full silence between phrases (`src/dsp/gate.rs`). RNNoise listens to the sound before the denoiser
(30 ms earlier than the output, so latency did not grow) and after it. The load is about 10% of a core.
- Opening only when both agree does not work: some Russian words lost up to 80 ms of their first consonant.
  So a loud rest with at least a weak sign of speech also opens the gate.
- Measured with `examples/gate.rs`: finger snaps up to -59 → silence, breath up to -62 → -80 and lower, the
  worst key -32 → -41 dB, 40 ms cut out of 7.8 s of words (a Windows voice, 22 words).
- The gate does not remove noise during speech, that is still the work of the network.
- Test on dull background noise: RNNoise itself makes mistakes on flat white noise.

## D-14. Calibration from one phrase
2 s of silence and 12 s of reading felt clumsy. Now it is one phrase, ready after 2.5 s of speech (10 s limit).
On 2.5 s pieces the knobs differ from the full recording mostly by up to 1.5 dB, on 1.5 s pieces by up to 3 dB.
Background noise is measured in the pauses of the same recording, no separate silence is needed.

## D-15. The name Gromko and the slime
The author chose the name ("loudly" in Russian) and the picture: a cube slime, not a copy of the Minecraft one.
Shapes in `src/icon.rs` define the picture, and `build.rs` makes the file icon from them.
`docs/images/logo.svg` repeats the same shapes for the README.
On the first start the program reads the old `mic-fx.toml` settings (and saves to `gromko.toml`) and moves
autostart.

## D-16. A slime instead of a microphone button
A big green circle felt too bright, the author wants minimalism without extra details.
The slime is the button: its mouth opens with the voice, it sleeps without sound, it turns red on a problem.
Only the slime and the progress bars have colour. Selected and switched on is light, the rest is grey.

## D-17. Updates through GitHub releases
The window shows "Update", and the settings have a version list for going back. The program checks when the
window opens, at most once an hour. Windows networking downloads the file: it takes the system proxy by itself
and needs no new libraries.
The size and SHA-256 are compared with the GitHub answer. This catches damage, not a stolen GitHub account.
The previous version stays nearby as `gromko-old.exe`, the settings are copied to `gromko-backup.toml`.
The Visual C++ runtime is linked in (`.cargo/config.toml`): without it the program would not start on a clean
Windows.

## D-18. A button that installs VB-CABLE
On Windows every virtual microphone is a driver. NVIDIA Broadcast installs its own too. What we looked at:
- **Our own driver:** Microsoft requires an EV certificate and a hardware developer account for a company.
- **The open Virtual Audio Driver (MIT):** in December 2026 a beta with open signature issues.
- **An audio processing object inside the real microphone, like Equalizer APO:** no extra device, but it can
  come off after Windows updates, and programs that read the raw microphone bypass it.

So the button downloads VB-CABLE from its author's site and opens the author's installer. We do not hide the
installer and do not ship the file: VB-CABLE is donationware, and its terms want people to see that.
The SHA-256 is fixed in the code. If the file on the site changes, the program offers to open the site.
The button also clears the output choice once, so the new cable is used and a later choice stays. The hint about
headphones is shown only while Windows plays into the cable.
On Linux a program can create a microphone through PipeWire without a driver. A Linux version is possible later.
A Mac version is not planned.

## D-19. English code, two languages in the window
English is the main language, so that anybody can work on the code. The window follows the language of Windows,
and the settings have a button to switch. English text lives in the code inside `tr!`, Russian in `lang/ru.txt`:
a developer without Russian just writes English, and nothing breaks.
Standard profiles are stored under English names and shown in the current language. Russian names from older
settings are recognized.

## D-20. A log next to the program
On another computer there was nothing to look at: the release has no console, and a crash left no trace.
Now `gromko.log` keeps starts, sound restarts with glitches and latency, errors and crashes. The window runs the
graphics driver, so the main process also writes down the code with which the window closed.
A repeated error is written once. After 1 MB the file becomes `gromko-old.log`.
The program does not send reports by itself: that would need consent and a server, and a person can send the file.

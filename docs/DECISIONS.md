# Decisions

Measured in December 2026 on a laptop with a Ryzen 7 7735HS.
The speech in quality measurements is synthetic, and so are the key clicks.

## D-01. Rust, processing on the CPU
Go did not fit: a garbage collector in real time and extra work with C libraries.
NVIDIA Broadcast took ~670 MB (~1.6 GB committed) and hardly loaded the graphics card. We win memory and do
not promise a higher average FPS.

## D-02. VB-CABLE instead of our own driver
Our own virtual microphone needs a driver signed by Microsoft (see D-18).
- Both ends of the cable are needed. If CABLE Input is off, other programs hear silence.
- The name depends on the Windows language: "CABLE Input" or "Speakers (VB-Audio Virtual Cable)".
  We look for "VB-Audio Virtual Cable" and skip the "16 Ch" variant.
- The installer makes the cable the default output, a person has to switch it back.
- We never play to speakers or headphones automatically: the microphone would howl.

## D-03. egui, the window is a separate process
A window with egui takes ~68 MB, with GPUI ~220 MB. Standard Windows controls are lighter but hard to customize.
Closing a window inside one process left 70-80 MB behind and leaked with every opening.
With a separate process the tray holds a steady 16 MB with RNNoise and ~45 MB with DeepFilterNet.
The processes talk in JSON lines through stdin and stdout of the window.

The font is Segoe UI from Windows: the standard one has no arrows.

## D-04. The queue adjusts its speed
The clocks of the microphone and the output differ. Without correction the queue runs dry or grows in an hour.
The reserve is 8 ms. After every glitch it grows by 2 ms (up to 25): one click is better than a permanent delay for
everybody. The virtual output of Steam once glitched at 8 and 3 ms.
The extra reserve used to stay until the sound restarted, and after a few hours latency was about 20 ms higher.
Now, if a part of it was not needed for a minute, half of that part goes away. If the queue runs dry again after that,
the wait doubles, up to 16 minutes, so rare delays do not turn into regular clicks.
The reserve does not grow when the microphone lost the sound (D-23): it cannot bring that sound back.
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
A long window, cut tooltips and nine standard profiles were hard to use.
- The window size is fixed. The main page has only everyday things, the rest is on the "Voice" and "Settings"
  pages. Put a new setting there, not on the main page.
- Hints are in a line at the bottom: tooltips were cut by the window edge.
- There are three standard profiles. "Normal" means no effects. Edits save themselves, "Reset" undoes them.
- No names of other people's hardware: we know the cable and virtual devices by their maker.
- Nothing is recorded to disk any more. Instead there is "Hear myself": a second output with its own queue and
  counters. It does not turn on for the output that other people hear. It stops when the window closes.
- Calibration (`src/calibrate.rs`) compares the bands of the denoised speech with the average speech spectrum
  and corrects 70% of the difference. The result goes to the "My voice" profile, at about -20 dB.
  It does not touch the denoiser. Length: D-14. Tested on synthetic speech and one recording, not by ear.

## D-13. A gate after the denoiser
The network leaves -50 to -60 dB in pauses, in places up to -36: finger snaps, a fan, keys and breath can be heard.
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
The name means "loudly" in Russian. The picture is a cube slime, not a copy of the Minecraft one.
Shapes in `src/icon.rs` define the picture, and `build.rs` makes the file icon from them.
`docs/images/logo.svg` repeats the same shapes for the README.

## D-16. A slime instead of a microphone button
A big green circle was too bright. The window should be calm, without extra details.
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
and the settings have a switch. English text lives in the code inside `tr!`, Russian in `lang/ru.txt`:
a developer without Russian just writes English, and nothing breaks.
Standard profiles are stored under English names and shown in the current language.

## D-20. A log next to the program
On another computer there was nothing to look at: the release has no console, and a crash left no trace.
Now `gromko.log` keeps starts, sound restarts with glitches and latency, errors and crashes. The window runs the
graphics driver, so the main process also writes down the code with which the window closed.
Glitches go to the log once a minute, with the number that the microphone itself lost: Windows marks such gaps, and
no reserve can fix them. The times help to find what causes them.
A repeated error is written once. After 1 MB the file becomes `gromko-old.log`.
The program does not send reports by itself: that would need consent and a server, and a person can send the file.

## D-21. Order in the settings
Every new function got a button at the bottom of the settings. An action, a link, a language switch and statistics
looked the same there, and nobody could tell them apart.
- One look for one kind of thing: a switch for on and off, segments for 2-3 options, a list for devices, a row with
  an arrow for a page. Statistics are plain text. The right edges of all controls make one line.
- Settings: devices, sound, program. Things people need only when something is wrong are on the "Advanced" page:
  the click guard with the glitch count next to it, the log, the return of deleted profiles.
- There is no "Find devices" button: while the settings are open and in focus, the list is read again every 2 s.
  Reading takes about 8 ms and does not touch the sound.
- A new setting: first try to do it by itself or with a good default, then "Advanced", and only then the settings.
- The chosen voice has a "⋯" button with the same menu as the right click. Before, a label had to explain the click.

## D-22. The slime in the tray and a small plate show that the sound broke
The window is usually closed, and a person kept talking without knowing that nobody hears them. In 0.1.4 this was a
Windows notification after 5 s. It was ugly and distracted from the game, so it is gone.
Now the slime in the tray turns red, and the reason is shown when the mouse points at it. Windows only gives a number
for a lost device, so the program says in words what disconnected.
A small dark plate also appears in the top left corner, like in the Discord overlay, because the tray is hidden behind a
game. Rules: only when working sound broke by itself and did not come back in 5 s, once for every loss, 6 s on the
screen, no sound. If the person turned the sound off, or the microphone is silent, there is no plate. Clicks go through
it, and it does not take the focus. It is a bare Windows window in the main process. Nothing is put into the game, so a
game that takes the whole screen for itself (exclusive full screen) may cover it.

## D-23. A larger microphone buffer
Windows gave the microphone a buffer of about 20 ms. If our thread woke up later than that, the sound was lost, and
Windows marked it exactly like a fault of the microphone. Now the buffer is 100 ms. Portions still come every 10 ms, so
latency is the same. Measured on a USB microphone for 25 s, with the thread stopped once a second:

| Stop | Lost, buffer of 20 ms | Lost, buffer of 100 ms |
|---|---|---|
| 30 ms | 0.45 s, 49 gaps | nothing |
| 60 ms | 1.1 s, 47 gaps | nothing |

A long stop can still be heard if it is longer than the reserve, but then the reserve grows and hides the next one.
The log also keeps the longest processing of a frame and the longest pause between portions. A long frame means that
the denoiser is slow, a long pause with short frames means that Windows or a driver woke us up late.

## D-24. A silent microphone is shown quietly
A muted microphone sends pure zeros, and the window still said "People can hear you". Now after 5 s below -100 dB the
window says that the microphone is silent. A working microphone always has some noise, so a pause in speech does not
count.
The slime gets a cross instead of the mouth, in the window and in the tray, and its green is dimmer. It must not sleep:
a sleeping slime means "click to turn on", and a click changed nothing that people could see.
There is no notification and no red colour: people often mute the microphone on purpose.

## D-25. The cable belongs only to Gromko
When a person shared the whole screen in Discord, friends heard the voice twice. A capture of "all sound except one
program" also takes what goes to the cable, although nobody listens to it.
Now Gromko opens VB-CABLE in the exclusive mode of Windows. Measured with a quiet tone and a process loopback capture:

| Output | Capture hears | CABLE Output hears | Output latency |
|---|---|---|---|
| Shared, 3 ms | the whole tone | the whole tone | ~11 ms |
| Shared, 10 ms, hidden with the flag `0x01000000` | nothing | the whole tone | 20-30 ms more, an estimate |
| Exclusive, 5 ms | nothing | the whole tone | ~10 ms |

The short shared mode refuses the flag (`0x88890021`), and the flag is not in the Windows headers.
The price: other programs cannot play into the cable while Gromko works. If the exclusive mode is not possible, the
short shared mode works as before. Other outputs are never exclusive: that would silence everything else in them.
The cable accepts only 24-bit packed and 16-bit sound here, so we convert to 24 bits.
The log now also has the longest pause of the output and says if the microphone is silent: glitches during silence
are not heard by anybody.

# Gromko

Лёгкий шумодав для микрофона и эффект убитой гарнитуры из 2010-х. Rust, без видеокарты.

Микрофон → автогромкость → шумодав → эффекты профиля → VB-CABLE → Discord и игры

## Запуск

    cargo run --release

Готовая программа: `target/release/gromko.exe`. Крестик убирает окно в трей и выгружает его из памяти,
выход в меню иконки. Ключи: `--start` сразу включает звук, `--tray` запускает без окна.
Настройки (`gromko.toml`) лежат рядом с программой.

Нужен бесплатный [VB-CABLE](https://vb-audio.com/Cable/). Микрофон, кабель и наушники программа находит
сама, поменять можно в настройках.

В Discord выбери микрофон `CABLE Output` и выключи его шумодав, эхоподавление и автоусиление.

## Где что

| Файл | За что отвечает |
|---|---|
| `src/dsp/` | обработка звука, каждый эффект отдельно |
| `src/engine.rs` | устройства, очередь, задержка |
| `src/fast_output.rs` | быстрый выход для VB-CABLE |
| `src/autostart.rs` | запуск вместе с Windows |
| `src/capture.rs`, `src/calibrate.rs` | автонастройка под голос |
| `src/settings.rs` | сохранение настроек |
| `src/profiles.rs` | профили голоса и стандартный набор |
| `src/app.rs` | состояние: настройки, звук, автонастройка |
| `src/tray.rs` | основной процесс: трей и запуск окна |
| `src/protocol.rs` | сообщения между окном и основным процессом |
| `src/icon.rs`, `build.rs` | слизень: трей, окно и значок файла |
| `src/ui.rs` | окно, отдельный процесс: закрылось, и память свободна |
| `AGENTS.md` | правила для нейросетей |

**Новый стандартный профиль:** строка в `standard()` (`src/profiles.rs`), кнопка появится сама.

**Новый эффект:** файл в `src/dsp/` со структурой, у которой есть `Processor`; параметры в `VoiceParams`;
строка в `Chain::effects_only`; ползунок с пояснением в `fun_ui`.

## Проверки

    cargo test
    pwsh scripts/update.ps1   # собрать и заменить работающую программу
    cargo run --release --example bench
    cargo run --release --example compare -- речь.wav
    cargo run --release --example profiles -- запись.wav папка   # все профили на слух
    cargo run --release --example gate -- голос.wav слова.wav     # тишина в паузах и целы ли слова
    cargo run --release --example calibrate -- запись.wav         # что решит автонастройка
    cargo run --release --example live -- "Realtek" 15 mute

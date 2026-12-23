//! Разговор окна с основным процессом: по строке JSON через stdin и stdout окна.
//! На каждый `Request` приходит `Snapshot`. Ещё он приходит сам, если что-то нажали в трее.

use crate::{
    engine::{DeviceInfo, Stats},
    settings::Settings,
    update::Updates,
};
/// Что сейчас происходит с автонастройкой.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Calibration {
    /// Человек читает фразу. Сколько речи набралось, 0..1.
    Speak(f32),
    /// Готово: что изменилось, простыми словами.
    Done(Vec<String>),
    Failed(String),
}

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, BufRead, Write};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Poll,
    /// `seq` вернётся в снимке: так окно узнаёт, что его правка уже применена.
    Settings {
        seq: u64,
        settings: Box<Settings>,
    },
    ToggleSound,
    RescanDevices,
    /// Запускаться ли вместе с Windows.
    Autostart(bool),
    /// Слышать себя в наушниках.
    Monitor(bool),
    /// Начать автонастройку или убрать её (вместе с результатом).
    Calibrate(bool),
    /// Узнать список версий на GitHub.
    CheckUpdates,
    /// Поставить эту версию и перезапуститься.
    Install(String),
}

/// Всё, что нужно окну для отрисовки.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub seq: u64,
    /// Окно просят выйти на передний план.
    pub focus: bool,
    pub settings: Settings,
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
    pub auto_input: Option<String>,
    pub auto_output: Option<String>,
    pub auto_monitor: Option<String>,
    /// Пользователь включил звук. `stats` при этом может не быть, если звук прервался.
    pub sound_on: bool,
    pub autostart: bool,
    pub stats: Option<Stats>,
    pub monitor: bool,
    pub calibration: Option<Calibration>,
    pub updates: Updates,
    pub error: Option<String>,
}

pub fn send<T: Serialize>(to: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)?;
    to.flush()
}

/// Читает сообщения, пока другая сторона не закроется или `handle` не вернёт `false`.
pub fn receive<T: DeserializeOwned>(from: impl BufRead, mut handle: impl FnMut(T) -> bool) {
    for line in from.lines().map_while(Result::ok) {
        if let Ok(message) = serde_json::from_str(&line)
            && !handle(message)
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_pipe() {
        let mut pipe = Vec::new();
        let error = Some("две\nстроки".to_owned());
        send(
            &mut pipe,
            &Snapshot {
                seq: 7,
                error: error.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        pipe.extend(b"garbage\n");
        send(
            &mut pipe,
            &Snapshot {
                seq: 8,
                ..Default::default()
            },
        )
        .unwrap();

        let mut got = vec![];
        receive(&pipe[..], |s: Snapshot| {
            got.push(s);
            true
        });
        assert_eq!(got.iter().map(|s| s.seq).collect::<Vec<_>>(), [7, 8]);
        assert_eq!(got[0].error, error);
        assert_eq!(got[0].settings, Settings::default());
    }
}

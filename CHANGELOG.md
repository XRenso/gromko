# Changelog

## 0.1.4

- The settings are simpler. Things you rarely need are on the new "Advanced" page: the click guard, the error log and
  the return of deleted voices.
- If the microphone disconnects and the sound does not come back in 5 seconds, Windows shows a notification. The error
  is now in plain words, not a number.
- The chosen voice has a "⋯" button: rename, copy, delete. The right click still works.
- The device list updates by itself while the settings are open.
- The log shows when the sound glitched and whether the microphone caused it.

**По-русски:** настройки стали проще, а редкое переехало на страницу «Дополнительно»: ползунок «Против щелчков»,
журнал ошибок, возврат удалённых голосов. Если микрофон отключился и звук не вернулся за 5 секунд, Windows покажет
уведомление, а ошибка написана словами. У выбранного голоса есть кнопка «⋯»: переименовать, сделать копию, удалить.
Список устройств в настройках обновляется сам. В журнале видно, когда звук прерывался и виноват ли микрофон.

## 0.1.3

- Voice profiles survive a damaged settings file: it is kept as `gromko-broken.toml`.
- Errors and crashes are written to `gromko.log`. Settings → Log opens it. There is no voice in it, and it is sent nowhere.
- "Choose automatically" in the output list now also forgets an output that is no longer connected.

**По-русски:** профили не пропадут, если файл настроек повредится: он останется рядом как `gromko-broken.toml`.
Ошибки и падения пишутся в `gromko.log`, его открывает кнопка «Лог» в настройках. Голоса там нет, и программа его
никуда не отправляет. «Выбирать автоматически» в списке выходов стирает и выход, которого больше нет.

## 0.1.2

- Autostart works again after you move the program: start it once from the new place.
- If the chosen output was not connected, the sound returns to it when it appears.

**По-русски:** автозапуск не ломается, если перенести программу: запусти её один раз с нового места. Звук сам
возвращается к выбранному выходу, когда тот появился.

## 0.1.1

- The "Install VB-CABLE" button shows up again if the cable was removed.
- After the installation the new cable becomes the output by itself.
- The hint after the installation is shown only while it is needed.

**По-русски:** если кабель удалили, кнопка установки появляется снова. После установки новый кабель сам становится
выходом, а подсказка исчезает, когда она не нужна.

## 0.1.0

The first public version.

- Removes the keyboard, the mouse, the fan, finger snaps and breath. Full silence between phrases.
- Makes a quiet microphone louder and tunes itself to your voice from one phrase.
- Voice profiles: Skype 2011, a CS 1.6 kid, a walkie-talkie, and your own.
- "Hear myself" plays your voice in your headphones.
- Installs VB-CABLE with a button.
- Updates with a button and can go back to an older version.
- The window is in English and Russian.

**По-русски:** первая открытая версия. Убирает шум, выравнивает громкость, меняет голос. Кабель и обновления
ставятся кнопкой. Язык окна переключается в настройках.

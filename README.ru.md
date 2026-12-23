<div align="center">

<img src="docs/images/logo.svg" width="140" alt="Gromko">

# Gromko

**Лёгкий шумодав для микрофона и смешные эффекты голоса. Без видеокарты.**

[![Скачать](https://img.shields.io/github/v/release/XRenso/gromko?style=for-the-badge&label=%D0%A1%D0%BA%D0%B0%D1%87%D0%B0%D1%82%D1%8C&color=4cc764)](https://github.com/XRenso/gromko/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/XRenso/gromko/build.yml?style=for-the-badge&label=%D0%A1%D0%B1%D0%BE%D1%80%D0%BA%D0%B0)](https://github.com/XRenso/gromko/actions)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-3a3d47?style=for-the-badge)
[![MIT](https://img.shields.io/badge/%D0%9B%D0%B8%D1%86%D0%B5%D0%BD%D0%B7%D0%B8%D1%8F-MIT-3a3d47?style=for-the-badge)](LICENSE)

[![English](https://img.shields.io/badge/English-3a3d47?style=for-the-badge)](README.md)
[![Русский](https://img.shields.io/badge/%D0%A0%D1%83%D1%81%D1%81%D0%BA%D0%B8%D0%B9-4cc764?style=for-the-badge)](README.ru.md)

<img src="docs/images/window-ru.png" width="330" alt="Окно Gromko">

</div>

## Что умеет

- **Убирает шум:** клавиатуру, мышь, вентилятор, щелчки пальцами, дыхание. Между фразами полная тишина.
- **Выравнивает громкость:** тихий микрофон сам становится громче.
- **Подстраивается под голос:** ты говоришь одну фразу, программа сама ставит ручки.
- **Меняет голос:** Скайп 2011, школьник в CS 1.6, рация или твой профиль.
- **Работает на слабых компьютерах:** около 15% одного ядра и 60 МБ памяти на Ryzen 7 7735HS.
- **Обновляется одной кнопкой** и умеет вернуться на прошлую версию.

## Установка

1. Скачай `gromko.exe` со страницы [Releases](https://github.com/XRenso/gromko/releases/latest) и положи в отдельную папку.
2. Запусти. Если VB-CABLE ещё нет, нажми **Установить VB-CABLE**.
3. В Discord или игре выбери микрофон `CABLE Output`. Выключи там шумодав, эхоподавление и автоусиление.

> [!NOTE]
> Windows может предупредить о неизвестном издателе: у программы нет платной подписи.

**Зачем VB-CABLE?** В Windows другие программы видят только микрофоны с драйвером. Бесплатный
[VB-CABLE](https://vb-audio.com/Cable/) от VB-Audio и есть такой драйвер. Если он понравился, поддержи автора.

**Сеть:** список версий программа берёт с GitHub, когда ты открываешь окно. VB-CABLE она берёт с сайта
автора, когда ты нажимаешь кнопку. Твой голос не покидает компьютер.

## Обновление и откат

Когда выходит новая версия, в окне появляется кнопка **Обновить**. Прошлую версию можно вернуть:
**Настройки**, затем **Версия**. Настройки и профили остаются.

## Если что-то не так

| Проблема | Что сделать |
|---|---|
| Пропал звук компьютера после установки кабеля | В настройках звука Windows снова выбери свои наушники как выход |
| Кабель не появился | Перезагрузи компьютер |
| Щелчки в игре | Настройки, ползунок «Против щелчков» вправо |
| Слабый компьютер | Настройки, шумодав «Лёгкий» |

## Разработка

Сборка, карта кода и выпуск версий описаны в [английском README](README.md#build).

## Лицензия

[MIT](LICENSE). Лицензии библиотек лежат в каждом релизе в файле `licenses.txt`.

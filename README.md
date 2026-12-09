<div align="center">

<img src="docs/logo.png" width="96" alt="Mussie logo">

# Mussie

**A dark, GPU-rendered music player for Linux, with a 3D queue drum, synced lyrics and one-click YouTube Music downloads.**

[![Release](https://img.shields.io/github/v/release/nikitapolakov547-cloud/mussie?style=flat-square&color=white&labelColor=111)](https://github.com/nikitapolakov547-cloud/mussie/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-white?style=flat-square&labelColor=111)](LICENSE)
![Linux](https://img.shields.io/badge/Linux-Wayland%20%7C%20X11-white?style=flat-square&labelColor=111)
![Rust](https://img.shields.io/badge/Rust-Iced%20%2B%20wgpu-white?style=flat-square&labelColor=111)

<img src="docs/player.jpg" alt="Mussie: the player with the queue drum at the bottom">

[Install](#install) · [Features](#features) · [Shortcuts](#keyboard-shortcuts) · [Build](#build-from-source) · [Русский](#по-русски)

</div>

---

## Install

One command, no root:

```sh
curl -fsSL https://raw.githubusercontent.com/nikitapolakov547-cloud/mussie/main/install.sh | sh
```

It puts `mussie` in `~/.local/bin`, adds **Mussie** to your app menu, and tells you
if something it needs is missing. Run the same command again to update;
add `-s -- --uninstall` to remove it.

Mussie plays through GStreamer and downloads with yt-dlp, so you also want:

| Distro | Command |
| --- | --- |
| Arch / CachyOS / Manjaro | `sudo pacman -S --needed gstreamer gst-plugins-base gst-plugins-good gst-libav yt-dlp ffmpeg adwaita-icon-theme` |
| Debian / Ubuntu | `sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav yt-dlp ffmpeg adwaita-icon-theme` |
| Fedora | `sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-libav yt-dlp ffmpeg adwaita-icon-theme` |

Prebuilt binaries are x86_64 and need glibc 2.39+ (Ubuntu 24.04, Debian 13, Fedora 40, Arch).
Anything else: [build from source](#build-from-source).

## Features

- **Queue drum.** The queue is a 3D drum of album cards that curves along a half sine wave. Scroll it with the wheel or arrow keys, click a card to play.
  Put it under the player (left, centre or right) or in a full-height column on either side.
- **Colours from the cover.** The background, buttons and lyrics take their colours from the current artwork, or use a blurred copy of the cover.
- **Synced lyrics.** Lines scroll in time with the music, with a gradient, a glow, adjustable sizes and a timing offset.
  Lyrics are fetched from LRCLIB (with NetEase as a fallback) and cached.
- **YouTube Music downloads.** Search inside the app and press *Download*. You get an M4A with cover art and tags, added straight to the queue.
  Live progress, speed and time left; several downloads at once; retry on errors.
- **Waveform seek bar.** The waveform is computed in the background for every track.
- **Playlists.** Create, rename and switch between them; import from CSV.
- **Sound.** Bass boost, playback speed, ReplayGain (track/album).
- **Desktop integration.** MPRIS, so media keys, the GNOME/KDE media widgets and `playerctl` all work.
- **Fast.** Rendered on the GPU with [Iced](https://iced.rs) and wgpu; covers, waveforms and search results are cached.

<table>
  <tr>
    <td><img src="docs/side.jpg" alt="Queue as a column on the side"></td>
    <td><img src="docs/download.jpg" alt="YouTube Music downloads"></td>
  </tr>
  <tr>
    <td align="center"><sub>Queue as a full-height column: bigger cover and type</sub></td>
    <td align="center"><sub>Search YouTube Music and download in one click</sub></td>
  </tr>
  <tr>
    <td><img src="docs/settings.jpg" alt="Settings"></td>
    <td><img src="docs/playlists.jpg" alt="Playlists"></td>
  </tr>
  <tr>
    <td align="center"><sub>Settings</sub></td>
    <td align="center"><sub>Playlists</sub></td>
  </tr>
</table>

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| <kbd>Space</kbd> / <kbd>Ctrl</kbd>+<kbd>P</kbd> | Play / pause |
| <kbd>Ctrl</kbd>+<kbd>N</kbd> / <kbd>Ctrl</kbd>+<kbd>B</kbd> | Next / previous track |
| <kbd>Ctrl</kbd>+<kbd>←</kbd> / <kbd>Ctrl</kbd>+<kbd>→</kbd> | Seek 5 s |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>Alt</kbd>+<kbd>→</kbd>, <kbd>Alt</kbd>+<kbd>Enter</kbd> | Turn the drum, play the focused card |
| <kbd>Ctrl</kbd>+<kbd>Y</kbd> | Download music |
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | Lyrics |
| <kbd>Ctrl</kbd>+<kbd>U</kbd> / <kbd>F9</kbd> | Queue list |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> | Search the queue |
| <kbd>Ctrl</kbd>+<kbd>A</kbd> | Add a folder or file |
| <kbd>Ctrl</kbd>+<kbd>I</kbd> | Import a CSV playlist |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> | Shuffle now |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | Clear the queue |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings |
| <kbd>Esc</kbd> | Close the open panel |
| <kbd>Ctrl</kbd>+<kbd>Q</kbd> | Quit |

## Build from source

You need Rust 1.85+ and the GStreamer development files.

```sh
# Arch
sudo pacman -S --needed rust gstreamer gst-plugins-base gst-plugins-bad-libs
# Debian / Ubuntu
sudo apt install cargo pkg-config libglib2.0-dev libgstreamer1.0-dev \
  libgstreamer-plugins-base1.0-dev libgstreamer-plugins-bad1.0-dev libxkbcommon-dev libwayland-dev

git clone https://github.com/nikitapolakov547-cloud/mussie
cd mussie
cargo build --release
./target/release/mussie
```

### Where things are stored

| What | Where |
| --- | --- |
| Settings | `~/.config/mussie/settings.json`, or GSettings `io.bassi.Amberol` if GTK Amberol is installed |
| Session (queue, volume, layout) | `~/.cache/amberol/iced-session.json` |
| Playlists | `~/.local/share/amberol/playlists.json` |
| Covers, waveforms, lyrics, search cache | `~/.cache/amberol/` |
| Downloads | your Music folder, in `Imported/` |

The `amberol` folder names are kept on purpose, so a library set up with Amberol carries over as-is.

## Credits

Mussie started as a fork of [Amberol](https://gitlab.gnome.org/World/amberol) by Emmanuele Bassi.
The interface was rewritten from scratch in Iced/wgpu; Amberol's ideas, colour extraction and the settings schema live on.
Downloads use [yt-dlp](https://github.com/yt-dlp/yt-dlp), synced lyrics come from [LRCLIB](https://lrclib.net) and NetEase, and icons are from the Adwaita icon theme.

Licensed under [GPL-3.0-or-later](LICENSE), like Amberol.

Download only music you have the right to download.

---

## По-русски

**Mussie** — тёмный музыкальный плеер для Linux на GPU: 3D-барабан очереди, синхронный текст песен и скачивание с YouTube Music в один клик.

**Установка** — одна команда, без root:

```sh
curl -fsSL https://raw.githubusercontent.com/nikitapolakov547-cloud/mussie/main/install.sh | sh
```

Нужны GStreamer и yt-dlp (команды для разных дистрибутивов — [в таблице выше](#install)).
Обновить — запустить ту же команду. Удалить — добавить `-s -- --uninstall`.

**Что умеет:**
- **Барабан очереди** с обложками, изогнутый полуволной. Можно поставить снизу (слева, по центру, справа) или колонкой сбоку. В режиме колонки обложка и текст становятся крупнее.
- **Цвета интерфейса** берутся из обложки, или фоном ставится размытая обложка.
- **Синхронный текст песен** с градиентом и свечением, из LRCLIB (запасной вариант — NetEase).
- **Скачивание с YouTube Music**: поиск прямо в плеере. Получается M4A с обложкой и тегами, трек сразу встаёт в очередь. Видно прогресс, скорость и оставшееся время.
- **Остальное**: плейлисты, импорт из CSV, усиление баса, скорость воспроизведения, ReplayGain, MPRIS (медиаклавиши, виджеты, `playerctl`).

<div align="center">

<img src="public/logo.png" width="96" alt="Tarn logo">

# Tarn

**YouTube Music, on your desktop.**
A fast, self-contained player for Linux, Windows and macOS. Sign in with Google, or don't.

[![Latest release](https://img.shields.io/github/v/release/rexsystems/tarn?include_prereleases&label=release&color=e0a45a&labelColor=181715)](https://github.com/rexsystems/tarn/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0-e0a45a?labelColor=181715)](LICENSE)
[![Platforms](https://img.shields.io/badge/Linux%20%C2%B7%20Windows%20%C2%B7%20macOS-e0a45a?labelColor=181715)](https://github.com/rexsystems/tarn/releases/latest)
[![Built with](https://img.shields.io/badge/Rust%20%C2%B7%20GPUI-e0a45a?labelColor=181715)](#build-from-source)

[**Download**](https://github.com/rexsystems/tarn/releases/latest) · [Website](https://tarn.rexsystems.me) · [Features](#features) · [Build from source](#build-from-source)

<br>

<img src="docs/home.png" width="860" alt="Tarn home screen">

</div>

<br>

## Why Tarn

- **Nothing else to install.** Audio is decoded inside the app, and Tarn downloads yt-dlp itself and keeps it up to date. You don't need ffmpeg or other tools.
- **Works with or without an account.** Play without signing in, or sign in to get your library, likes and playlists.
- **Picks up where you left off.** The track and position, queue, volume, shuffle and repeat, the page you were on, and the window itself all come back on launch.
- **Light and quick.** The desktop app is Rust, drawn natively with GPUI. No bundled browser, no webview.

<div align="center">
<img src="docs/playing.png" width="860" alt="Tarn playing a track">
</div>

## Features

### Playback and mixing

- AutoMix blends each song into the next on the beat, with a Normal and a DJ style. Or set the crossfade yourself: length, curves, filter sweeps and tempo matching
- Auto-DJ reorders the queue by tempo and, if you want, by musical key
- A queue you can search, reorder and save as a playlist
- Speed control with nightcore and slowed + reverb presets, a five-band equalizer and volume normalization
- A-B loop (press <kbd>B</kbd> at the start, again at the end), waveform seek bar, sleep timer, and an alarm clock that wakes you with a playlist (desktop app)
- Skip talking and credits in music videos with SponsorBlock (off by default)
- Pick the output device, or let Tarn switch when headphones connect

### Lyrics and fullscreen

- Synced lyrics from YouTube Music and [LRCLIB](https://lrclib.net), filled in letter by letter as they are sung
- No synced lyrics for a song? Tarn can make them on your computer with Whisper, on the graphics card when there is one, and you can read along while it works. Words fill as they are sung. Needs a one-time model download of 82 to 547 MB. Not available on Windows ARM64 or on processors without AVX2
- Karaoke (switch it on in Settings, Sound): turn the singer down, or off, and sing along. It works live on what is playing, or cleaner with a neural network that runs on your computer (desktop app, one 67 MB download)
- Mashups: right-click a song, pick another, and Tarn puts the voice of one over the music of the other, on its beat and in its key. It suggests songs that fit from what you've played, and saves the result as an MP3. A notification tells you when it's ready, with buttons to play it next or queue it (desktop app)
- Ringtones: cut a piece of a song on its waveform, with fades, and scan a code to have it on your phone (desktop app)
- Videos of the lyrics: a few lines with the song's sound, sung word by word over the cover's colours, sized for a story or square, ready to scan onto your phone (desktop app)
- Find a song by humming it: Tarn learns the tunes of the songs you play, on your computer, and recognizes them when you hum, whistle or sing (desktop app)
- Running: pick your steps per minute, or tap them, and every song plays on that beat without changing its key (desktop app)
- A DJ between songs, like on the radio: what that was, what comes next, and now and then how often you've played it. The voice is made on your computer, in English or Romanian (desktop app, off by default)
- Each of these can be switched off in Settings, Extras
- Karaoke score: sing into the microphone, see your voice on the tune, and get points and stars at the end. Nothing is recorded (desktop app)
- Lyrics on the desktop: the line being sung floats over your other windows (desktop app)
- Share a few lines as a picture, with the cover and its colours, sized for a story or a post (desktop app)
- Translation under each line, and how Korean, Japanese and other scripts read in Latin letters. Off by default, because it sends the lyrics to Google Translate
- Fullscreen player with eight lyric styles, a visualizer and the song's music video in the background

### Library, downloads and stats

- Your liked songs, playlists, albums and artists once you sign in. Create, edit and reorder playlists, change who can see them and remove duplicates
- Smart playlists that fill themselves from your likes, downloads and history, with rules for tempo, length, artist and play count
- Daily mixes on Home, made on your computer from what you play: today's favourites, mornings, late nights, songs you haven't heard in a while, and what you were playing on this day a month or a year ago
- New from your artists: a shelf on Home and a notification when an artist you follow or play a lot puts something out (desktop app)
- Spotify as a second music source (desktop app, needs Spotify Premium): your library, search and playlists, played through Spotify's own Soloist player. Set it up in Settings, Spotify
- Import a playlist from a public Spotify or Apple Music link, a file exported from Apple Music or iTunes, or a pasted list of songs, and export one as CSV
- Local files: add folders from your computer and play MP3, M4A, FLAC, OGG and WAV next to everything else, crossfades included. The files are not changed or uploaded
- Podcasts: search for shows and episodes, and pick up an episode where you stopped. Episodes stay out of autoplay, crossfades, stats and scrobbling
- Offline downloads, and export to tagged MP3 files in your Music folder
- Listening stats and a yearly Wrapped, kept on your computer. The summary can be saved as a picture (desktop app)
- Guess the song: ten songs of yours, fifteen seconds each, four answers (desktop app)

### On your desktop

- Command palette: <kbd>Ctrl</kbd>+<kbd>K</kbd> finds songs, playlists, settings and actions
- Mini player, tray icon, media keys, and keyboard shortcuts you can change, including global hotkeys
- Control a running Tarn from a terminal or a script: `tarn --play-pause`, `--pause`, `--resume`, `--next` and `--prev`
- Dark, light and OLED black themes, with an accent colour that follows the cover or stays fixed
- English and Romanian interface
- A hidden party mode

### With other people and devices

- Listen along: play the same music in sync with friends, on your Wi-Fi or over the internet. You can host the relay yourself with [one command](#self-hosted-listen-along-server)
- Party: friends in the room scan a QR code, ask for songs and vote for what plays next. Same Wi-Fi, nothing to install (desktop app)
- Play on a TV or speaker of your network: Chromecast and DLNA, crossfades and equalizer included. Right click the volume to pick one (desktop app)
- Phone remote: scan a QR code and control Tarn from your phone's browser on the same Wi-Fi
- Discord Rich Presence, and scrobbling to Last.fm and ListenBrainz. What you play can also count in your YouTube history (off by default)
- Now playing page for OBS, Home Assistant controls, and the current song as your Slack status or in a Telegram message
- Lights that pulse with the bass through OpenRGB or WLED, and vibration on devices connected to Intiface Central

Packaged builds check for signed updates on their own. You can also press "Check for updates" in Settings.

## Install

Grab the latest build from the [releases page](https://github.com/rexsystems/tarn/releases/latest):

| Platform | Files |
| --- | --- |
| **Windows** | NSIS installer (`.exe`) or MSI |
| **macOS** | `.dmg` for Apple silicon or Intel |
| **Linux** | [apt or dnf](#debian-and-ubuntu), or AppImage, `.deb` and `.rpm`, for x86_64 and ARM64 |
| **Android** | APK, when the release includes one (early build) |
| **iOS** | Unsigned IPA for sideloading, when the release includes one |

### Debian and Ubuntu

```sh
sudo curl -fsSLo /usr/share/keyrings/tarn.asc https://updates.tarn.rexsystems.me/apt/tarn.asc
sudo curl -fsSLo /etc/apt/sources.list.d/tarn.sources https://updates.tarn.rexsystems.me/apt/tarn.sources
sudo apt update && sudo apt install tarn
```

### Fedora

```sh
sudo curl -fsSLo /etc/yum.repos.d/tarn.repo https://updates.tarn.rexsystems.me/rpm/tarn.repo
sudo dnf install tarn
```

New versions then come with `apt upgrade` and `dnf upgrade`.

> **macOS:** the app is not notarized yet, so macOS blocks it the first time. Open Tarn once and close the warning, then go to **System Settings → Privacy & Security**, scroll to **Security** and click **Open Anyway** next to Tarn. After you confirm, it opens normally.

## Tarn in the browser (Tarn Server)

Run Tarn on a computer or server at home and open it from any browser:
laptop, phone, TV. Same interface and features; the server plays and streams
the sound to the browser.

```sh
docker run -d --name tarn --restart unless-stopped -p 8484:8484 -v tarn:/data ghcr.io/rexsystems/tarn-server
docker logs tarn   # address + password
```

Works on x86-64 and ARM64 (Raspberry Pi). Details: [SERVER.md](SERVER.md).

## Self-hosted Listen Along server

Listen Along works on the same Wi-Fi out of the box. To listen together over the internet, run the small relay in [`server/`](server/). One command with Docker, listening on `127.0.0.1:47821` (point your tunnel or reverse proxy at it for HTTPS):

```sh
git clone --depth 1 https://github.com/rexsystems/tarn && cd tarn/server && docker compose up -d --build
```

Then in Tarn open **Settings → Listen together**, pick the server (or use the built-in public one), press **Host** and share the join code. Details, configuration and the security model are in [server/README.md](server/README.md).

## Build from source

The desktop app is the GPUI app in `src-tauri/src/bin/tarn-gpui/`. You need Rust 1.95 or newer, Node.js 22 (22.12 or newer) or 24, [pnpm](https://pnpm.io) 12, CMake and a C++ compiler. [CONTRIBUTING.md](CONTRIBUTING.md) lists what that means on Windows and macOS. On Linux, install these packages:

```sh
# Fedora
sudo dnf install gcc-c++ cmake webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel openssl-devel alsa-lib-devel dbus-devel pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel libX11-devel libxcb-devel wayland-devel wayland-protocols-devel vulkan-loader-devel mesa-libEGL-devel fontconfig-devel freetype-devel nasm

# Debian / Ubuntu
sudo apt install build-essential cmake libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libasound2-dev libdbus-1-dev pkg-config libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb-xkb-dev libwayland-dev wayland-protocols libvulkan-dev libegl-dev libfontconfig-dev libfreetype-dev nasm
```

Then:

```sh
pnpm install
pnpm run build          # web UI, still used by the Google sign-in window
cd src-tauri
cargo run --release --features native --bin tarn-gpui
```

[CONTRIBUTING.md](CONTRIBUTING.md) also covers installers, the Android and iOS apps and the two servers.

Tarn downloads an official [yt-dlp](https://github.com/yt-dlp/yt-dlp) the first time it needs one and keeps it up to date. End users don't need to install it.

## Project layout

| Path | What's in it |
| --- | --- |
| `src-tauri/src/bin/tarn-gpui/` | Desktop app, drawn natively with GPUI: UI, player controls, lists and settings. |
| `src-tauri/src/` | Rust backend shared by every app: playback, decoding, streams, YouTube Music API access, equalizer, downloads, integrations. |
| `src/` | Svelte UI for the Android and iOS apps, Tarn Server in the browser and the sign-in window. |
| `server/` | Self-hosted Listen Along relay (Rust + Docker). |
| `site/` | The static website, including the download page. |
| `scripts/` | Build helpers. |
| `packaging/` | Packaging assets, including macOS. |
| `.github/workflows/` | CI, releases, test builds for phones, the Tarn Server image and a daily YouTube playback check. |

## Privacy

Tarn sends one anonymous ping a day to `stats.rexsystems.me` so we know how many people use it: a random ID made on your device (not tied to any account), the app version, OS, CPU type and whether it's the desktop, mobile or server build. No songs, searches, accounts or IP addresses are stored. This count is always on; release builds only.

The optional **Anonymous statistics** setting (Settings → Connections & privacy) also shares which screens are used. Turn it off and only the daily count is sent.

## Contributing

Issues and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup and the checks to run.

## Disclaimer

Tarn is an unofficial client. It is not affiliated with or endorsed by YouTube or Google.

## License

[GPL-3.0](LICENSE)

Karaoke with AI uses a vocal removal model from [Ultimate Vocal Remover](https://github.com/Anjok07/ultimatevocalremovergui) (MIT), made by UVR and its developers. Lyrics are made with [whisper.cpp](https://github.com/ggml-org/whisper.cpp). The DJ's voice is Supertonic 3 by Supertone Inc. (code MIT, [weights OpenRAIL-M](https://huggingface.co/Supertone/supertonic-3)), in the packaging of [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), downloaded when the DJ is first turned on.

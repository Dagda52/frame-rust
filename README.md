<p align="center">
  <img src="crates/ui/assets/logo.png" alt="frame-rust logo" width="96" />
</p>

<h1 align="center">frame-rust</h1>

<p align="center">
  <b>Live wallpapers for Windows and Linux, written in Rust.</b><br />
  Your Wallpaper Engine scenes, videos, web pages, Live2D models and apps, running behind your desktop icons.
</p>

<p align="center">
  <a href="https://github.com/aliumutidiz/frame-rust/releases/latest"><img src="https://img.shields.io/badge/Download%20for%20Windows-2ea043?style=for-the-badge" alt="Download for Windows" /></a>
  <a href="#linux"><img src="https://img.shields.io/badge/Get%20it%20for%20Linux%20(experimental)-E95420?style=for-the-badge" alt="Get it for Linux (experimental)" /></a>
</p>

<p align="center">
  <a href="https://github.com/aliumutidiz/frame-rust/releases/latest"><img src="https://img.shields.io/github/v/release/aliumutidiz/frame-rust?color=2ea043&label=release" alt="Latest release" /></a>
  <a href="https://github.com/aliumutidiz/frame-rust/releases"><img src="https://img.shields.io/github/downloads/aliumutidiz/frame-rust/total?color=2ea043&label=downloads" alt="Total downloads" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-blue.svg" alt="License: GPL-3.0-only" /></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20(incl.%2024H2)-0078D4.svg" alt="Windows 10 and 11" />
  <img src="https://img.shields.io/badge/Linux-GNOME%2046%2B%20on%20Wayland-E95420.svg" alt="Linux with GNOME 46 or newer on Wayland" />
  <a href="https://rustyard.store/apps/frame-rust/"><img src="https://rustyard.store/badge.svg" alt="Listed on Rustyard"></a>
</p>

<p align="center">
  <a href="https://trendshift.io/repositories/426431?utm_source=trendshift-badge&amp;utm_medium=badge&amp;utm_campaign=badge-trendshift-426431" target="_blank" rel="noopener noreferrer">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://trendshift.io/api/badge/trendshift/repositories/426431/daily?language=Rust&amp;theme=dark" />
      <img src="https://trendshift.io/api/badge/trendshift/repositories/426431/daily?language=Rust" alt="frame-rust on Trendshift: Rust repository of the day" width="250" height="55" />
    </picture>
  </a>
</p>

<p align="center">
  <img src="docs/assets/hero.webp" alt="Applying a wallpaper in frame-rust, followed by four animated scenes" width="900" />
  <br />
  <sub>Pick a wallpaper, apply it, and it takes over the desktop. Scenes are drawn by frame-rust itself. <a href="#wallpapers-shown">Credits</a></sub>
</p>

<p align="center">
  <a href="#the-app">The app</a> ·
  <a href="#features">Features</a> ·
  <a href="#download">Download</a> ·
  <a href="#linux">Linux</a> ·
  <a href="#macos">macOS</a> ·
  <a href="#performance">Performance</a> ·
  <a href="#build-from-source">Build</a>
</p>

---

## Why frame-rust

- **Light.** Closing the window frees the whole interface; only the wallpaper and a tray icon stay. Wallpapers pause when a fullscreen or maximized app covers them, on battery saver and on the lock screen.
- **Plays what you already have.** It reads your Wallpaper Engine subscriptions straight from Steam, and works without Wallpaper Engine for videos, pictures, web pages, Live2D models and apps.
- **Stays out of the way.** On laptops with two GPUs, scenes and videos use the integrated one unless you ask otherwise.
- **Open and local.** Free, GPL-3.0, no account and no telemetry.

## The app

<p align="center">
  <img src="docs/assets/pages.webp" alt="The library, Discover, Now Playing, displays and settings pages of frame-rust" width="900" />
</p>

Library, Discover, Now Playing, displays and settings. The window takes its colour from whatever is playing.

## Features

### Wallpapers

| Type | What works |
| --- | --- |
| **Scene (2D and 3D)** | Wallpaper Engine `.pkg`, `.tex` and `.mdl` assets: effects, particles, puppet warp, 3D models, SceneScript, sound, audio reactivity, media info and Workshop presets |
| **Video and pictures** | `MP4`, `MKV`, `WebM`, `MOV`, `AVI`, `GIF`, `PNG`, `JPG`, `WebP`, hardware decoded |
| **Web** | HTML/JS wallpapers with Wallpaper Engine's web API: properties, audio spectrum, media metadata, FPS cap |
| **Live2D** | Cubism 3, 4 and 5 (`.model3.json`, `.zip`, `.7z`) with physics, blinking, idle motions, cursor tracking and hit areas |
| **Application** | Any Windows `.exe`, embedded behind the icons and closed cleanly with the app (Windows only) |
| **YouTube** | Stream or download through your own [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) |

### On your desktop

- **Try on desktop:** see a wallpaper on your real desktop first. Keep it, or it goes back by itself after a minute.
- **Several displays:** a different wallpaper on each one, the same on all, or one stretched across them (stretching is Windows only).
- **Playlists:** timed rotation, per display if you like, with *Next Wallpaper* and *Next Playlist* in the tray.
- **Your own music:** play a song of yours with any wallpaper.
- **Pause rules:** fullscreen, maximized, battery, other audio playing, or per application.
- **Per wallpaper:** alignment, speed, flip, volume and colour adjustments.
- **Extras:** matching lock screen and static wallpaper, hiding desktop icons while you are away, global hotkeys (`Ctrl+Alt+P` pause, `Ctrl+Alt+M` mute, `Ctrl+Alt+N` next).

### Finding wallpapers

- **Discover** searches Steam Workshop (with Wallpaper Engine), Wallhaven, NASA, Wikimedia Commons and MotionBGs, and links out to Wallsflow.
- **Browse a folder** to look through its wallpapers with moving previews and add the ones you want, or just drag files onto the window.

The interface is available in English, Turkish, Spanish, Arabic, Russian and Simplified Chinese.

## Now Playing

A wallpaper for whatever you are listening to in Spotify, Apple Music or any other media player on Windows and Linux, with the album cover and a visualizer that follows the sound.

<p align="center">
  <img src="docs/assets/now-playing.webp" alt="The Now Playing wallpaper with cover, track, progress and visualizer" width="820" />
</p>

---

## Download

### Windows

1. Get **`frame-rust-*-win64-setup.msi`** (installer) or **`frame-rust-*-win64-portable.zip`** from **[Releases](https://github.com/aliumutidiz/frame-rust/releases/latest)**.
2. Run **`frame-rust.exe`**. Video playback (`libmpv`, LGPL-2.1) is included.

The builds are not code signed yet, so Windows SmartScreen may ask before the first start, and an antivirus may now and then flag a new release by mistake. Every release file is built by GitHub Actions from this repository, and you can check that yours is one of them with the [GitHub CLI](https://cli.github.com/):

```powershell
gh attestation verify <the file you downloaded> --repo aliumutidiz/frame-rust
```

The manager window uses Microsoft Edge WebView2, which Windows 11 and current Windows 10 already have.

### Linux

Linux support is new and experimental. The main tested system is Ubuntu 26.04 with GNOME 50. The `.deb` is for x86_64, Ubuntu 24.04 or newer, and GNOME 46 or newer on Wayland.

1. Get **`frame-rust_*_amd64.deb`** from **[Releases](https://github.com/aliumutidiz/frame-rust/releases/latest)** and install it from the folder you saved it in:

   ```sh
   sudo apt install ./frame-rust_*_amd64.deb
   ```

2. Log out and back in, so GNOME finds the extension that comes with the package. It keeps the wallpaper behind your windows.
3. Open **frame-rust** and press **Enable** in the notice about the extension.

### Arch Linux

Download the `frame-rust-git-*-x86_64.pkg.tar.zst` package and `SHA256SUMS-arch.txt` from the same [release](https://github.com/aliumutidiz/frame-rust/releases) into an empty folder. On an up-to-date Arch system, run these commands in that folder.

```sh
sha256sum -c SHA256SUMS-arch.txt && sudo pacman -U ./frame-rust-git-*-x86_64.pkg.tar.zst
```

If a release does not include an Arch package, use the [PKGBUILD](linux/packaging/arch/README.md) to build it yourself. The package is not yet published on the AUR. Hyprland support is experimental and needs no extension. An AppImage build script is also available.

Not on Linux yet: application wallpapers, one wallpaper stretched across displays, matching the lock screen and static wallpaper, hiding desktop icons, and automatic updates. Clicks inside wallpapers work on Hyprland but not on GNOME, and global hotkeys need GNOME 48 or newer. The [Linux user guide](docs/linux/USER_GUIDE.md) and [troubleshooting page](docs/linux/TROUBLESHOOTING.md) cover the rest.

### macOS

There is a community port for Apple Silicon (macOS 14.2+), developed and maintained by [@ExorTek](https://github.com/ExorTek) in **[ExorTek/frame-rust-for-mac](https://github.com/ExorTek/frame-rust-for-mac)**. Download the DMG from its [releases](https://github.com/ExorTek/frame-rust-for-mac/releases) and report macOS issues there.

### Do I need Wallpaper Engine?

| What you want to play | Needs Wallpaper Engine on Steam? |
| --- | --- |
| Video, picture, GIF, web, Live2D, application, the free sources in Discover | **No** |
| YouTube | **No**, but needs `yt-dlp` (`winget install yt-dlp.yt-dlp`, or `sudo apt install yt-dlp`); `ffmpeg` is optional for HD downloads |
| Wallpaper Engine scenes and Steam Workshop | **Yes**: stock shaders and your subscriptions are read from your own installation |

## Performance

### Windows

Measured on Windows 11 (Ryzen 9 8945H, Radeon 780M, RTX 4070 idle), 1920×1080 at 30 FPS, on an earlier 2.x build.

<p align="center">
  <img src="docs/assets/benchmark-memory.svg" alt="Memory use of frame-rust and Wallpaper Engine" width="860" />
</p>

<details>
<summary>More numbers, and how to reproduce them</summary>

<p align="center">
  <img src="docs/assets/benchmark-gpu.svg" alt="GPU load and scene load time" width="860" />
</p>

| Scene (Steam Workshop) | Working set | Private commit | Cold load |
| --- | ---: | ---: | ---: |
| In The Early Morning Forest (`1959836574`, 11 particle systems) | 18.3 MB | 145.2 MB | 261 ms |
| Cat with Headphones on Roof (`3477054430`, 4× 3D models) | 31.4 MB | 169.8 MB | 314 ms |
| LoFi/Chill, Cozy Dreams (`2447397404`, 27 effects, clock, music) | 36.7 MB | 242.0 MB | 353 ms |
| Stray Feline (`3085606089`, 9 effects, 21-bone puppet, audio) | 44.9 MB | 226.0 MB | 527 ms |
| *Wallpaper Engine `wallpaper64.exe`, same machine, Stray Feline* | *202.3 MB* | *308.6 MB* | |

| Condition | Measured |
| --- | --- |
| Closed to the tray | 10.7 MB working set, 2.0 MB private for the manager |
| Fullscreen or maximized app | 0% GPU |
| Discrete GPU on a hybrid laptop | 0% |
| Web wallpaper at 30 FPS | 70% less WebView2 and 77% less DWM GPU time than uncapped |

```powershell
cargo build --release -p frame-ui -p frame-tools
.\target\release\frame-tools.exe render-scene "<workshop-dir>\3085606089" --out bench.png --size 1920x1080 --time 1.0
.\target\release\frame-tools.exe run-wallpaper 3085606089 --fps 30 --no-pause --no-tray --seconds 10
```

</details>

### Linux

Measured with the 3.0.0 `.deb` on Ubuntu 26.04 with GNOME 50 (i7-12650H, Intel UHD graphics, RTX 3050 Ti not used), on one virtual 1920×1080 display at 30 FPS.

| Wallpaper | Memory | Graphics memory | CPU (one core) | GPU: 3D | GPU: video |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1080p video (H.264) | 78 MB | 93 MB | 3% | 4% | 8% |
| 4K video (H.264) | 101 MB | 232 MB | 4% | 11% | 22% |
| Picture (1080p) | 74 MB | 96 MB | under 1% | 0% | 0% |
| GIF (480×270) | 71 MB | 59 MB | 2% | 1% | 0% |
| Small scene (3 layers, 1 particle system) | 41 MB | 64 MB | 2% | 1% | 0% |
| Web page (simple canvas animation) | 158 MB | 153 MB | 6% | 4% | 0% |
| *Manager closed to the tray* | *18 MB* | *0 MB* | *0%* | *0%* | *0%* |
| *Manager window open, empty library* | *223 MB* | *169 MB* | *under 1%* | *0%* | *0%* |

- **Memory** is proportional set size (PSS): private memory plus a fair share of shared libraries, added up over all processes. **Graphics memory** comes on top; integrated graphics take it from normal RAM.
- The manager is a separate process, so add its row to the wallpaper's.
- These numbers can't be compared with the Windows ones: the computer, the wallpapers and the way memory is counted are all different. Steam Workshop scenes have not been measured on Linux.

## Known limitations

- **Not every scene looks exactly like it does in Wallpaper Engine.** Some effects, custom shaders and lighting cases differ; 3D shadows and ambient occlusion are simplified.
- **Live2D** supports Cubism 3 to 5 models only.
- Found a wallpaper that looks wrong? [Open an issue](https://github.com/aliumutidiz/frame-rust/issues) with its Workshop ID and a screenshot.

## Build from source

**Windows** 10 or 11, stable Rust (edition 2024) and the MSVC build tools:

```powershell
cargo build --release -p frame-ui -p frame-tools
.\target\release\frame-ui.exe
```

**Linux**, with stable Rust (packages for Ubuntu. See [Linux build instructions](docs/linux.md) for Arch and other systems).

```sh
sudo apt install build-essential pkg-config libasound2-dev libwayland-dev libwebkit2gtk-4.1-dev libgtk-3-dev libmpv2
linux/packaging/build-deb.sh   # dist/frame-rust_<version>_amd64.deb
```

<details>
<summary>Command line tools and project layout</summary>

```powershell
.\target\release\frame-tools.exe list-library
.\target\release\frame-tools.exe run-wallpaper 3085606089 --fps 30 --save
.\target\release\frame-tools.exe render-scene <scene-dir> --out frame.png --size 1920x1080
.\target\release\frame-tools.exe compare reference.png frame.png --diff-out diff.png
.\target\release\frame-tools.exe pkg-extract scene.pkg out_dir
.\target\release\frame-tools.exe tex-to-png material.tex out_dir
cargo xtask ci   # fmt, clippy and tests
```

```text
crates/
├── desktop-host/  windows behind the desktop icons, monitors, pause rules, tray
├── pkg/           clean-room .pkg, .tex and .mdl parsers
├── scene/         project.json and scene.json, Steam library, settings
├── render/        wgpu renderer, GLSL to WGSL, particles, puppets, 3D, Live2D
├── script/        SceneScript (QuickJS)
├── audio/         audio spectrum, media sessions, scene sound
├── video/         libmpv playback
├── web/           WebView2 and WebKitGTK hosts, Wallpaper Engine web API
├── ui/            the desktop app
└── tools/         wallpaper worker and command line tools
linux/             GNOME Shell extension, packaging and test scripts
```

</details>

## Contributors

Much of what is here came from people who sent pull requests and detailed bug reports. Thank you. Want to join in? Read [CONTRIBUTING.md](CONTRIBUTING.md).

<a href="https://github.com/aliumutidiz/frame-rust/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=aliumutidiz/frame-rust" alt="Contributors to frame-rust" />
</a>

## Star history

<a href="https://www.star-history.com/?repos=aliumutidiz%2Fframe-rust&type=date&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=aliumutidiz/frame-rust&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=aliumutidiz/frame-rust&type=date&legend=top-left" />
   <img alt="Star history chart" src="https://api.star-history.com/chart?repos=aliumutidiz/frame-rust&type=date&legend=top-left" />
 </picture>
</a>

---

## Wallpapers shown

The artwork in the pictures belongs to its authors on Steam Workshop and, on the Discover page, on Wallhaven. It is shown only to illustrate what the app plays. No wallpaper is part of this repository or of the releases.

[Lonely Cat](https://steamcommunity.com/sharedfiles/filedetails/?id=3299228616) · [In The Early Morning Forest](https://steamcommunity.com/sharedfiles/filedetails/?id=1959836574) · [Moonlight](https://steamcommunity.com/sharedfiles/filedetails/?id=3293156956) · [Stray Feline](https://steamcommunity.com/sharedfiles/filedetails/?id=3085606089)

If one of these is yours and you would rather not have it here, open an issue and it will be removed.

## License and disclaimer

- Licensed under the [GNU General Public License v3.0 (`GPL-3.0-only`)](LICENSE). Releases up to `v2.5.0` were dual licensed `MIT OR Apache-2.0`; those notices are kept in [`THIRD_PARTY_NOTICES.txt`](THIRD_PARTY_NOTICES.txt).
- File parsers and shader translation are written from scratch from independent [format notes](docs/formats/). No Wallpaper Engine assets or shaders and no Live2D Cubism SDK binaries are bundled.
- `frame-rust` is an independent project, not affiliated with or endorsed by Wallpaper Engine, Steam, Valve or Live2D Inc.

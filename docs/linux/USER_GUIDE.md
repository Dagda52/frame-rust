# frame-rust on Linux: user guide

frame-rust shows live wallpapers (videos, pictures, web pages, scenes and Live2D models) behind
your windows and desktop icons. Linux support is experimental.

If something does not work, see [Troubleshooting](TROUBLESHOOTING.md). To make your own
wallpapers, see [Making wallpapers](MAKE_WALLPAPERS.md).

## What you need

- A 64-bit Intel or AMD computer (x86_64).
- A Wayland desktop, such as GNOME or Hyprland.
- A graphics driver with Vulkan support.

| System | State |
|---|---|
| Ubuntu 26.04, GNOME 50 | The main tested system. |
| Ubuntu 26.10, GNOME 51 | Passed tests in a virtual machine without a real graphics card. |
| GNOME 46 | The lowest supported version. It has [extra limits](GNOME.md#known-limits). The package on the releases page installs on Ubuntu 24.04; one you build on 26.04 does not. |
| GNOME 47, 48, 49 | Accepted by the extension, not tested. |
| KDE Plasma 6, Wayland | Experimental [Frame wallpaper plugin](#kde-plasma-6). |
| Arch Linux, Hyprland | Experimental native layer-shell support. |

Setups with several displays were tested with virtual displays only, not with real monitors.

## Install

### Arch Linux

Download `frame-rust-git-*-x86_64.pkg.tar.zst` and `SHA256SUMS-arch.txt` from the same
[GitHub release](https://github.com/aliumutidiz/frame-rust/releases) into an empty folder.
On an up-to-date Arch system, open a terminal in that folder and run the following.

```sh
sha256sum -c SHA256SUMS-arch.txt && sudo pacman -U ./frame-rust-git-*-x86_64.pkg.tar.zst
```

If no Arch package is attached to the release, use the [Arch package recipe](../../linux/packaging/arch/README.md)
to build it locally. The package installs the manager and wallpaper worker with their runtime
dependencies. Launch **frame-rust** from the app menu or run `frame-rust` in a terminal.
GNOME users follow the extension setup below.

### Debian and Ubuntu

Download the `frame-rust_<version>_amd64.deb` file from the project's [releases page](https://github.com/aliumutidiz/frame-rust/releases),
or [build it yourself](../linux.md#packaging).

1. Put the `.deb` file in your **Downloads** folder.
2. Open the Terminal: press the **Super** key (the Windows key), type `terminal`, press **Enter**.
3. Type these two lines, pressing **Enter** after each. Type your password when asked (nothing
   shows while you type it).

   ```sh
   cd ~/Downloads
   sudo apt install ./frame-rust_*_amd64.deb
   ```

4. **Log out and log back in.** This is needed once, after the first install. GNOME only finds a
   new extension when you log in.

## First start and the GNOME extension

Hyprland uses layer-shell and skips extension setup. GNOME needs a small extension, installed
with the package, to keep the wallpaper behind your windows. It is switched off until you turn it on.

1. Press **Super**, type `frame-rust` and open it.
2. On GNOME, after the first install the extension is installed but still off. The app shows the notice
   **The frame-rust GNOME extension is turned off.** Press **Enable** in that notice. Wallpapers
   do not show until you do.
3. The **Initial Setup** window opens. It has three steps:
   - **Quality**: a preset from Low to Ultra. High (30 frames per second) is the default.
   - **Power**: when to pause, what closing the window does, and **Start at login**.
   - **Library**: a summary of what was found.
4. Press **Finish**, or **Skip** at any point.

You can run it again with **Settings**, then **Run Setup Wizard**.

You can also turn the extension on from the Terminal:

```sh
gnome-extensions enable frame-rust@zamiul-rashid.github.io
```

## KDE Plasma 6

Plasma draws desktop icons and widgets in the same window as the wallpaper. Frame uses a
Plasma wallpaper plugin so that icons stay visible and Plasma handles desktop clicks.

1. Install the Qt 6 Wayland Compositor QML module including XdgShell. On Debian-based systems
   the package is `qml6-module-qtwayland-compositor`. On Arch install `qt6-wayland`.
   ```sh
   # Debian and Ubuntu
   sudo apt install qml6-module-qtwayland-compositor
   # Arch
   sudo pacman -S qt6-wayland
   ```
2. The Debian and Arch packages include the Frame plugin. For a source build, run this in the
   repository root:
   ```sh
   kpackagetool6 --type Plasma/Wallpaper --install linux/plasma/io.github.frame_rust.wallpaper
   ```

3. Right-click each desktop you want to use, open **Desktop and Wallpaper** settings, select
   **Frame** as the wallpaper type and apply. Then start a wallpaper in Frame.
4. To switch back, choose your previous wallpaper type in Plasma. Restart the wallpaper
   worker if you restart Plasma or reselect Frame.

The plugin uses a private Wayland display. If it is unavailable, the worker stops before
creating any windows. Interactive wallpaper input is disabled.

When Plasma only accepts shared-memory buffers, video wallpapers can render on a GPU
with Mesa surfaceless EGL and OpenGL 4.5. Frame copies the finished frames into shared
memory for Plasma. If GPU setup fails, Frame logs a warning and uses the regular Wayland
EGL path, which can increase CPU usage. Vulkan scene wallpapers may still require
Mesa's software Vulkan driver (lavapipe).

## The window

- Tabs: **Installed** (your library), **Discover** (find wallpapers online), **Favorites**,
  **Music** and **YouTube**. On the right: **Import**, **Displays** and **Settings**.
- Top buttons: Pause or Resume, Mute or Unmute, Reload and Next Wallpaper.
- The box next to them shows what is playing, or **Worker error** if a wallpaper failed.

Most changes on the **Settings** page only take effect after you press **Save & Apply**.
**Start at login** and the active playlist are saved at once.

## Add wallpapers

The **Import** button has four choices.

| Choice | What it does | Copies files? |
|---|---|---|
| **Browse Folder…** | Shows what is in a folder. You tick the ones you want. | No |
| **Import File or Archive…** | Adds one file. A `.zip` or `.7z` archive is unpacked. | Only archives (unpacked copy) |
| **Import Folder…** | Adds one wallpaper folder. If the folder holds many wallpapers, it is linked instead. | No |
| **Link Library Folder…** | Adds a whole folder to the library and looks through it again on every rescan. | No |

Because most choices do not copy, a wallpaper disappears from the library if you move or delete
its file.

### Browse Folder

1. Press **Import**, then **Browse Folder…** and choose a folder. When the library is empty you
   can also press **Add wallpapers**.
2. Click a tile to see a preview on the right. Videos play without sound.
3. Tick the tiles you want: click the tick box, double-click the tile, or press **Space**.
   **Select all** and **Clear** are at the top.
4. Press **Add … to library**.

Keys: arrow keys move, **Enter** adds the ticked items, **Esc** closes. Items marked **In
library** are already added. Programs are never listed. The picker searches up to 8 folder levels
and lists up to 2000 wallpapers. Videos over 256 MB have no moving preview but can still be added.

### Picking or linking?

- **Browse Folder** adds exactly what you ticked. Files you put in that folder later do not appear.
- **Link Library Folder** adds everything in the folder, and new files appear after you press the
  rescan button next to the thumbnail size buttons (or restart the app). It finds videos,
  pictures and GIFs directly in the folder and one folder level down, and wallpaper folders that
  contain a `project.json` file. Other loose files, such as a single `.html` file, are not listed.

To unlink a folder: **Settings**, **Library & System**, **Extra library folders**, remove it,
then **Save & Apply**.

### Drag and drop

Drag files or folders onto the window. One file is imported at once. A folder, or several files,
opens the Browse Folder picker. Archives are unpacked.

Which file types work is listed in [Making wallpapers](MAKE_WALLPAPERS.md#supported-files).

## Discover

The **Discover** tab has these sources. All of them need an internet connection.

| Source | What you get | Terms shown by the app |
|---|---|---|
| **Steam Workshop** | Wallpaper Engine items. **Subscribe in Steam** opens your Steam client. Needs Wallpaper Engine on Steam. | Set by each creator |
| **Wallhaven** | Still pictures | Personal use |
| **NASA Live** | Space and Earth videos | Public domain |
| **Wikimedia** | Looping videos | CC0, public domain or CC-BY (including CC-BY-SA) |
| **MotionBGs** | Animated wallpapers | Personal use |
| **Wallsflow** | Animated wallpapers, **browse only** | Personal use |
| **Free Catalog** | Small web wallpapers that come with the app | MIT |

The list goes on as you scroll; there are no page buttons. The top bar says how many are
shown. If a further page cannot be loaded, press **Retry** at the end of the list; what is
already there stays.

**Download & Apply** saves the wallpaper to your library and shows it. On **Wallsflow**, press
**Open on Wallsflow**, download the file in your browser, then add it with **Import**.

frame-rust looks for Steam in the usual normal and Flatpak folders. If Wallpaper Engine is not
found, set **Settings**, **Library & System**, **Wallpaper Engine assets folder**.

### YouTube

The **YouTube** tab downloads or streams a video with the separate program `yt-dlp`. YouTube
changes often, and an old `yt-dlp` can fail. This tab has had little testing on Linux.

## Choose a wallpaper

1. Open **Installed** and click a wallpaper. A panel opens on the right.
2. In **Display**, choose **All Displays** or one display (such as **Display 1 (Primary)**).
3. Press **Apply Wallpaper**. Double-clicking a tile does the same.

**Stop** removes the wallpaper.

- Choosing **one display** leaves the other displays as they were.
- Choosing **All Displays** replaces every per-display choice and covers every connected
  display, whatever **Default display** is set to.

The panel also has, depending on the wallpaper: **Wallpaper Audio** and **Volume**,
**Alignment**, **Playback Speed**, **Color & Tone** (saturation, hue, brightness, contrast and gamma
for scene, video and web wallpapers), **Playlist**, and the wallpaper's own **Properties**. A changed
property is saved and shown at once; **Reset** brings the original values back.

Right-click a wallpaper to add it to **Favorites** or a playlist, open its folder, or remove it.
**Remove from Library** only forgets an imported item. **Delete from Disk** appears for downloaded
and Free Catalog wallpapers, and for Workshop wallpapers in a copy outside Steam. It removes the
files for good. Wallpapers in a real Steam library are left to Steam: **Hide from Library** takes
them and items from linked folders out of the list, and **Settings**, **Hidden wallpapers**,
**Restore All** brings them back. The bin button in the panel does whichever of the three fits.

## Try on desktop

To see a wallpaper on your desktop before keeping it, click it and press **Try on desktop** in
the panel. It plays on the display chosen in **Display**, and nothing is saved.

A bar at the bottom shows **Trying**, the name and a countdown:

- **Keep** saves it, just as **Apply Wallpaper** would.
- **Go back** restores what was there before on every display, including a paused wallpaper.
- With no answer in 60 seconds it goes back by itself, even if the window is closed.

It works for installed wallpapers and for **MotionBGs**, **Wallhaven**, **NASA Live**,
**Wikimedia** and the **Free Catalog**. A Discover item is downloaded to a temporary folder first;
**Cancel** in the bar stops the download. **Go back** deletes the files, and **Keep** moves them
into your library. Steam Workshop items must be installed first, and **Wallsflow** has no
**Try on desktop** because the site gives apps only a short preview clip.

While you are trying a wallpaper:

- Applying another wallpaper or pressing next wallpaper ends the try and does what you asked.
  **Stop** removes all wallpapers as usual.
- Plugging in or unplugging a display ends the try and goes back.
- Playlist rotation waits.
- If you quit or the app crashes, the next start shows your saved wallpapers.

## Music wallpaper

The **Music** tab has a wallpaper that shows the track, cover and progress of your music player,
with a visualizer. Press **Apply to Desktop** to use it on the default display.

- Players are found through MPRIS, the standard Linux media interface. **App Filter** limits it
  to **Spotify** or **Apple Music**, and **Ignore Web Browsers** skips browser tabs.
- **Audio Visualizer** moves to the system sound. Off uses the least power.
- Changes on this page are saved and shown at once.

## Displays page

- The picture at the top shows where your displays are. Click one to choose its wallpaper.
- **Per Display**: each display can have its own wallpaper.
- **Clone**: the current wallpaper goes on every display. Your separate per-display choices are
  forgotten.
- **Default display** is where a wallpaper goes when you do not choose, for example one you
  download and apply at once. **All Displays** and **Clone** always cover every display.
- **Arrange displays…** opens the GNOME display settings. Move, rotate or scale your displays
  there; frame-rust follows.
- **Refresh** reads the display list again.

Stretching one wallpaper across several displays is not supported on Linux.

### Vertical and mixed-size displays

Each display gets its own copy at its own size, so a vertical display next to a horizontal one
works. A wide video on a vertical display is cut at the sides. To avoid that, give the vertical
display its own portrait wallpaper, or set **Alignment** to **Contain (Fit)**, which shows the
whole picture with empty bars.

If the display you chose as default is not connected, the wallpaper covers the displays that are.

## Sound

- **Settings**, **Playback & Rules**: **Master volume**, **Mute all wallpaper audio** and **Mute
  when another app plays audio**.
- Each wallpaper has its own **Wallpaper Audio** switch and **Volume** in the right panel.
- If two displays show the same wallpaper, only one plays its sound.
- Web wallpapers can be muted, but their volume slider has no effect.

## Interactive web wallpapers on layer-shell desktops

Open **Settings**, **Playback & Rules** and enable **Interactive web wallpapers**, then
**Save & Apply**. This lets web wallpapers receive mouse clicks and drags on exposed areas of
a layer-shell desktop such as Hyprland. Windows above the wallpaper still receive their own
input. The setting is off by default, and GNOME keeps its existing behavior.

For a single run, use `frame-tools run-web <path> --interactive` (or
`frame-tools run-wallpaper <path> --interactive`). Use `--no-interactive` to override the
saved setting for a single run.

## When the wallpaper pauses

A paused wallpaper uses much less power. Change these in **Settings**, **Playback & Rules**.

| Rule | Default |
|---|---|
| Pause on fullscreen application (only that display) | On |
| Pause on maximized window (only that display) | On |
| Pause in power saver mode (only while on battery) | On |
| Pause on battery power | Off |
| Free GPU memory when paused | Off |

It also pauses when the screen is locked. A window counts as maximized only when it is maximized
both across and up and down.

**Application rules** act while a program is in front: **Pause**, **Keep Running** or **Mute
Audio**. Type the program name without `.exe`, for example `firefox`, `obs` or `vlc`.

## Playlists and rotation

Open **Settings**, **Playlists & Hotkeys**.

1. To make a playlist, type a name and press **Create Playlist**.
2. Add wallpapers with the right-click menu or the **Playlist** box in the right panel.
3. Choose it under **Active rotation source**.
4. Set **Rotate wallpaper automatically** (every 5, 15, 30 or 60 minutes) and press **Save &
   Apply**.

With no active playlist, rotation uses the whole library, or only favorites if **Favorites only
when no playlist is active** is on. **Shuffle order** is on by default.

Under **Per-display playlists**, or on the **Displays** page, each display can have its own playlist
and interval, or none (**Off (Manual)**). **Next** moves only that display on. Once a display has its
own playlist, every display shows its own wallpaper; this has no effect in **Clone** mode.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Ctrl + Alt + P | Pause or resume |
| Ctrl + Alt + M | Mute or unmute |
| Ctrl + Alt + N | Next wallpaper |

These work everywhere on GNOME 48 and newer. GNOME asks you once to confirm them.
**Cancel** turns **Enable global shortcuts** off; you can turn it on again at any time in
**Settings**, **Playlists & Hotkeys**. On GNOME 46 and 47
they do not work, even though the Settings page still lists them.

Inside the app window: **/** searches, **Space** pauses, **Esc** closes menus.

## Tray icon

The icon sits at the top right of the screen. Its menu has **Open frame-rust**, **Pause**,
**Mute**, **Next Wallpaper**, **Reload** and **Exit**. Ubuntu shows it through its AppIndicator
extension, which is on by default.

Closing the window keeps the wallpaper running (**Minimize to system tray on close**). Without a
tray icon, open frame-rust again to get the window back. To quit: **Settings**, **Library &
System**, **Quit frame-rust**.

## Start at login

Turn on **Settings**, **Library & System**, **Start at login**. frame-rust then starts hidden in
the tray and shows your saved wallpaper.

## Update

frame-rust does not update itself on Linux. When a newer release is found, the app can open the
releases page. To install a newer package:

1. Quit frame-rust (tray icon, **Exit**).
2. Download the newer package and follow the commands for your distribution in [Install](#install).
3. On GNOME, log out and back in so GNOME loads the new extension.

You can turn the check off with **Check for updates automatically**.

## Uninstall

1. Turn off **Start at login**, then quit frame-rust.
2. Remove the package with the command for your distribution.

   Arch Linux

   ```sh
   sudo pacman -R frame-rust-git
   ```

   Debian and Ubuntu

   ```sh
   sudo apt remove frame-rust
   ```

3. On GNOME, log out and back in.

Your own files are not removed. These folders stay behind (the leading `.` hides them; press
**Ctrl + H** in the Files app to see them):

| Folder | Holds |
|---|---|
| `~/.config/frame-rust` | Settings |
| `~/.local/share/frame-rust` | Downloaded wallpapers, unpacked archives, web wallpaper data |
| `~/.cache/frame-rust` | Thumbnails and other temporary data |
| `~/.local/state/frame-rust` | Log files |

Delete them if you want no trace. Deleting `~/.local/share/frame-rust` also deletes the
wallpapers you downloaded in the app.

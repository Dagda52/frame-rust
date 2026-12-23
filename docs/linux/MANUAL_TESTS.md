# Linux manual test list

Checks that need a real GNOME Wayland session, real hardware or downloaded media. This is the
Linux counterpart of [`docs/MANUAL_TESTS.md`](../MANUAL_TESTS.md). Copy the tables into your
report and mark each row Pass, Fail or Not run.

## Record for each run

- Commit tested
- `lsb_release -d`, `gnome-shell --version`, `echo $XDG_SESSION_TYPE` (expect `wayland`)
- GPU and driver (`vulkaninfo --summary`)
- Monitors: count, resolutions, scale, orientation; real or virtual
- `dpkg -s libmpv2 | grep Version`

## Build prerequisites

```sh
sudo apt install build-essential pkg-config libasound2-dev libwayland-dev libvulkan1 \
  mesa-vulkan-drivers vulkan-tools fonts-dejavu-core libwebkit2gtk-4.1-dev libgtk-3-dev dbus
```

Runtime for video: `sudo apt install libmpv2`.

## Test files

Use files you may use: your own, public domain, or generated. `tests/fixtures/` is gitignored;
never commit media or Wallpaper Engine assets. A web and a scene example are in
[Making wallpapers](MAKE_WALLPAPERS.md).

## Automated checks first

```sh
env -u WAYLAND_DISPLAY -u DISPLAY cargo xtask ci
env -u WAYLAND_DISPLAY -u DISPLAY dbus-run-session -- bash linux/scripts/run-dbus-tests.sh
linux/packaging/build-deb.sh
```

Tests that need a compositor run in a private headless GNOME Shell. See the header of
`linux/scripts/headless-gnome.sh`. Do not run them against your own desktop session.

## Install and first start

| Check | Expected |
| --- | --- |
| Install the `.deb` on a clean system | Installs with its dependencies |
| Log out and in, open the app | Notice that the extension is turned off, with **Enable** |
| Press **Enable** | Notice disappears; `gnome-extensions info` shows the extension active |
| Initial Setup | Three steps; choices are kept after **Finish** |

## Wallpapers and library

| Check | Expected |
| --- | --- |
| Video, GIF, animated WebP, picture, web, scene, Live2D, stream | Each shows behind windows and desktop icons |
| Browse Folder: preview, tick, **Add … to library** | Only ticked items are added; nothing is copied |
| Import file, archive, folder; Link Library Folder; rescan | As in the [user guide](USER_GUIDE.md#add-wallpapers) |
| Drag and drop from the Files app | One file imports; a folder or several files open the picker |
| Each Discover source: search, page, download (Wallsflow: browse only) | Works or shows a clear error |
| Wallpaper properties, alignment, speed, volume | Change the running wallpaper |
| **Color & Tone** on a scene, video and web wallpaper | Change the running wallpaper; **Reset** restores it |
| Hide a wallpaper that plays on one display, then **Restore All** in Settings | Only that display stops; the item comes back |

## Displays (use real monitors when you can)

| Check | Expected |
| --- | --- |
| Different wallpaper on each display | Each keeps its own |
| Default display = All Displays, then **All Displays** / **Clone** | Every display shows it |
| Default display = one display, then **All Displays** / **Clone** | Every display shows it, also after quitting and reopening |
| Vertical and mixed-scale displays | Full coverage, correct size |
| Unplug and plug a display; change layout in **Arrange displays…** | Wallpapers follow, for each wallpaper type, also while paused |

## Behaviour

| Check | Expected |
| --- | --- |
| Maximize, fullscreen, minimize, Show Desktop | Pauses only for maximized or fullscreen, on that display |
| Lock and unlock; suspend and resume | Pauses and comes back |
| Power saver on battery; pause on battery | Follows the settings |
| Application rules | Pause, keep running, mute |
| Hybrid laptop, video wallpaper, VA-API driver installed | `hwdec` is `vaapi`; `nvidia-smi` does not list `frame-tools` |
| Hybrid laptop without the VA-API driver | `hwdec` is `no`, one warning names the package; NVIDIA unused |
| Hybrid laptop, scene or Live2D wallpaper, low power | `frame-tools` holds no `/dev/nvidia*` handle |
| Video, web and stream on several displays, sound on; maximize a window on the audible one | One audible display; the sound moves to a display that still plays |
| NVIDIA-only system, or high performance mode | `hwdec` is `nvdec` or `nvdec-copy` |
| Sound; same wallpaper on two displays; mute when another app plays | One sound source; no self-mute |
| Rotation with and without a playlist | Changes at the chosen interval |
| A playlist and interval of its own on each display, **Next** on one, **Off (Manual)** | Each display follows its own; **Off** never changes |
| Ctrl+Alt+P, M, N (GNOME 48+) | Confirmation from GNOME, then they work |
| Tray menu; close window; quit | Wallpaper keeps running after close; quit stops it |
| Start at login, reboot | App starts in the tray with the saved wallpaper |
| Upgrade the `.deb`, log out and in | Settings kept; extension still on |
| `sudo apt remove frame-rust` | Programs and extension gone; user folders stay |

## Try on desktop

| Step | Expected |
| --- | --- |
| Put a different wallpaper on each display, try one on All Displays, press Go back | Each display shows its old wallpaper; `settings.json` unchanged |
| Try, close the window, wait 60 s | Old wallpapers back |
| Try on one display, press Keep, restart the app | Only that display changed |
| Try, kill the app, start it again | Saved wallpapers; `trial` folder in the app's cache is empty |
| Pause, try, press Go back | Old wallpaper back and still paused |
| Try a Wallhaven item, press Keep | Moved to the downloads folder without a second download |
| Try a NASA item, press Cancel while it downloads | Nothing changes; no files left |
| Unplug a display during a try | Goes back and says the displays changed |
| Plug the display back in | Each display shows its saved wallpaper |
| Save a wallpaper for the default display only, unplug that display, plug it back in | The other display shows the wallpaper while it is away; afterwards only the default display does |
| During a try: Apply another, next wallpaper, Stop, playlist due | The try ends as in the user guide; rotation waits |
| Kill the tried wallpaper's `run-wallpaper` process | Old wallpapers back with a message |
| Make the cache's `trial` folder read-only, try a Discover item | Error message; desktop unchanged |
| Fill the disk holding the cache, try a Discover item | Error message; desktop unchanged |
| Reach the button and both bar buttons with Tab, press Enter | Each works |
| Switch the language to Turkish and Chinese | Button, bar and messages are translated |
| Windows: repeat the first eight rows | Same results (not run) |

## What has been run so far

| Area | State |
| --- | --- |
| Ubuntu 26.04, GNOME 50 | Main tested system. Install, uninstall, start at login, tray, pause shortcut and wallpaper types passed in a virtual machine. |
| Ubuntu 26.10, GNOME 51 | Passed in a virtual machine with software rendering. |
| GNOME 46 | Partial checks only; see [known limits](GNOME.md#known-limits). |
| GNOME 47, 48, 49 | Not run |
| Several real monitors, real hotplug | Not run (virtual displays only) |
| Drag and drop from a file manager | Not run |
| NVIDIA-only systems | Not run |
| Try on desktop | Headless GNOME 50, virtual displays: go back, keep, timeout, cancel, restart, unplug, crash, full disk. Real monitors and Windows not run. |

## Videos inside scenes

Build the test scenes with `ffmpeg`-cut clips packed into `.tex` (`TEXB0004`) files. Check that the video moves; that a stacked transparent video costs no decoding after 2 s (one decoder thread set in `top -H`); and that after covering the wallpaper with a fullscreen window and uncovering it, the video resumes.

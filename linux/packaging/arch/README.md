# Arch Linux package

The `frame-rust-git` package installs the manager and wallpaper worker on x86_64
Arch Linux. New releases built by the Arch workflow include a prebuilt package.
The VCS recipe builds from the current upstream commit and is intended for
future AUR submission.

## Install a release package

Download `frame-rust-git-*-x86_64.pkg.tar.zst` and `SHA256SUMS-arch.txt` from the
same [GitHub release](https://github.com/aliumutidiz/frame-rust/releases) into an
empty folder. On an up-to-date Arch installation, open a terminal in that folder
and run the following.

```bash
sha256sum -c SHA256SUMS-arch.txt && sudo pacman -U ./frame-rust-git-*-x86_64.pkg.tar.zst
```

The checksum must match before pacman installs the file. Pacman resolves the
runtime dependencies. Select the Vulkan driver that matches your GPU when
prompted. Launch `frame-rust` from your app menu or terminal. Hyprland needs no
extension. On GNOME, log out and back in and enable the included extension as
described in the [GNOME guide](../../../docs/linux/GNOME.md).

To upgrade, quit frame-rust, download the newer package and its checksum, and
repeat the install command. On GNOME, log out and back in to load the new
extension. If a release has no Arch package, build it locally using the
instructions below.

## Build and install from source

Install Arch's `base-devel` tools and Git with your package manager. Run the
following from the repository root as an ordinary user, on a filesystem with
enough space for a Rust release build:

```bash
build_dir=$(mktemp -d "$HOME/frame-rust-arch.XXXXXX")
cp linux/packaging/arch/{PKGBUILD,.SRCINFO} "$build_dir/"
# Build this exact checked-out commit, including an unmerged contribution.
git clone --mirror . "$build_dir/frame-rust"
cd "$build_dir"
SRCDEST="$build_dir" makepkg --holdver -s
```

The local mirror and `--holdver` keep the source at your checked-out commit.
For regular builds from upstream, copy the recipe into an empty directory and
run `makepkg -s` without creating a mirror.
`makepkg` updates the Git-based package version automatically, and Cargo uses
the committed lockfile. `-s` installs missing dependencies when authorized.

To install the resulting package, run `sudo pacman -U` with the path to the
`.pkg.tar.zst` file. Launch `frame-rust` from your app menu or terminal, and use
`frame-tools --help` for the worker commands. On GNOME, log out and back in and
enable the included extension as described in [the GNOME guide](../../../docs/linux/GNOME.md).
Hyprland uses layer-shell and needs no extension. The Vulkan driver is chosen
through Arch's `vulkan-driver` dependency; select a driver that matches your GPU.

To upgrade, get the latest recipe, rebuild in the package build directory using
`makepkg -s`, and install the new `.pkg.tar.zst` with `sudo pacman -U`. If you
are using a local Git mirror, update it to the intended revision before rebuilding.

## Uninstall

Turn off start at login and quit frame-rust. Remove the package with
`sudo pacman -R frame-rust-git`. User settings and wallpaper files remain in the
user's XDG directories.

## Build and test in a container

From a full Git checkout, run the following on a machine with Docker or Podman.
Use an empty output directory, or pass the exact archive path to the test.

```bash
linux/packaging/build-arch-in-container.sh --out dist
linux/packaging/test-arch-in-container.sh dist/frame-rust-git-*.pkg.tar.zst
```

The build uses the same recipe as the local package. It packages the committed
checkout and ignores uncommitted changes. CI and release packages use this
builder, and CI packages are available in the `frame-rust-arch` workflow artifact.
Set `CONTAINER_ENGINE=podman` on either command to use Podman. To reuse pacman's
downloaded archives across builds and installation checks, set `ARCH_PACMAN_CACHE` to a local directory.

## Verify a local build

From the source checkout, with `desktop-file-utils` and `appstream` installed,
run the following against the package produced above:

```bash
linux/packaging/test-arch.sh /path/to/frame-rust-git-*.pkg.tar.zst
```

The smoke test extracts the package to a temporary directory, checks its
runtime dependency metadata, binary symlinks, desktop entries, AppStream
metadata, icons, license and extension, then runs both staged CLI help commands.
It does not modify the installed system. To install and remove the package in a
disposable Arch container, run:

```bash
linux/packaging/test-arch-in-container.sh /path/to/current.pkg.tar.zst
```

Pass an older `frame-rust-git` package as the second argument to also check an
upgrade and verify that the settings and wallpaper files remain intact:

```bash
linux/packaging/test-arch-in-container.sh /path/to/current.pkg.tar.zst /path/to/previous.pkg.tar.zst
```

The container uses software Vulkan and validates installed executables,
runtime dependencies, a synthetic scene rendered by the installed worker,
desktop entries, and package removal. It requires Docker or Podman (set
`CONTAINER_ENGINE=podman`).

On a test Arch system with the package installed, `ffmpeg` available and an
active Wayland session, run the desktop smoke check as a regular user:

```bash
linux/packaging/test-arch-desktop.sh
```

It temporarily displays synthetic scene, video, picture, GIF and web wallpapers,
then opens the installed manager and checks that it restores a saved scene. Its
temporary XDG directories protect your settings and library. On GNOME, enable
the shell extension before running it. Web wallpapers require the WebKit
sandbox to be able to create unprivileged user namespaces.

To verify packaged binaries without installing them on the host, extract the
archive into a temporary directory and pass that directory as the argument to
the desktop smoke check. The host must have the package's runtime dependencies.

When changing the recipe's metadata, regenerate `.SRCINFO` from the recipe directory:

```bash
makepkg --printsrcinfo > .SRCINFO
```

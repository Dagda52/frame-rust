# Arch Linux package

`frame-rust-git` builds the manager and worker from the latest upstream commit.
The recipe is ready for local builds and future AUR submission once the Linux
desktop application is merged upstream. It does not enable services, change
user settings, or publish anything to the AUR.

## Build and install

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
For regular builds from upstream once Linux support is merged, copy the recipe
into an empty directory and run `makepkg -s` without creating a mirror.
`makepkg` updates the Git-based package version automatically, and Cargo uses
the committed lockfile. `-s` installs missing dependencies when authorized.

To install the resulting package, run `sudo pacman -U` with the path to the
`.pkg.tar.zst` file. Launch `frame-rust` from your app menu or terminal, and use
`frame-tools --help` for the worker commands. On GNOME, log out and back in and
enable the included extension as described in [the GNOME guide](../../../docs/linux/GNOME.md).
Hyprland uses layer-shell and needs no extension. The Vulkan driver is chosen
through Arch's `vulkan-driver` dependency; install a driver that matches your GPU.

Remove the package with `sudo pacman -R frame-rust-git`. User settings and
wallpaper files remain in the user's XDG directories.

## Verify a local build

From the source checkout, with `desktop-file-utils` and `appstream` installed,
run the following against the package produced above:

```bash
linux/packaging/test-arch.sh /path/to/frame-rust-git-*.pkg.tar.zst
```

The smoke test extracts the package to a temporary directory, checks its
runtime dependency metadata, binary symlinks, desktop entries, AppStream
metadata, icons, license and extension, then runs both staged CLI help commands.
It does not modify the installed system. For an end-to-end check, install the
package in an isolated Arch test system and verify a native wallpaper session.

When changing the recipe's metadata, regenerate `.SRCINFO` from the recipe directory:

```bash
makepkg --printsrcinfo > .SRCINFO
```

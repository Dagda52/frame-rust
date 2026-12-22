# Reference Project & Dependency License Audit

This file records the verified license of every external project we study and flags licensing implications for planned runtime dependencies. Always check a project's `LICENSE` before studying or depending on it.

Last verified: **2026-12-22**.

---

## 1. Reference Projects Studied (Clean-Room Policy)

| Project | Repository / Source | Verified License | Clean-Room Rules for `frame-rust` |
|---|---|---|---|
| **linux-wallpaperengine** | https://github.com/Almamu/linux-wallpaperengine | **GPL-3.0** | **DO NOT copy, adapt, or translate any source code.** Only read conceptually to understand file formats, shader conventions, and render pipeline architecture; write our own specs under `docs/formats/` first, then implement from scratch in Rust. |
| **Lively Wallpaper** | https://github.com/rocksdanister/lively | **GPL-3.0** | **DO NOT copy or translate any source code.** Study public issues and Win32 concepts (e.g., Windows 11 24H2 `Progman`/`WorkerW` hierarchy and Raw Input forwarding) only; implement our own Win32 RAII layer from Microsoft Learn docs and our own research notes. |
| **RePKG** | https://github.com/notscuffed/repkg | **MIT** | Permissive license, **but we still apply our clean-room workflow**: document `.pkg` and `.tex` binary formats in our own words under `docs/formats/` and implement idiomatic Rust parsers in `frame-pkg` from those notes. |
| **Wallpaper Engine Official Docs** | https://docs.wallpaperengine.io/ | Proprietary (documentation public for creators) | Read for documented `project.json`, Web API, SceneScript, and shader syntax behavior. **Never bundle or copy** any Wallpaper Engine binaries, shaders, effects, or assets into this repository. |
| **Gerald Degeneve's Desktop Embedding Article** | https://www.codeproject.com/Articles/856020/Draw-Behind-Desktop-Icons-in-Windows-plus | CPOL (Code Project Open License) | Read conceptually for the `0x052C` `Progman`/`WorkerW` technique; do not copy code snippets verbatim. |

---

## 2. Adopted & Planned Dependency License Audit

Project license (confirmed by owner): **`GPL-3.0-only`** (relicensed from `MIT OR Apache-2.0` after `v2.5.0`; see `DECISIONS.md` ADR-025 and `THIRD_PARTY_NOTICES.txt`). Every crate added via `cargo add` is audited below and recorded in `DECISIONS.md`. All listed dependencies (`MIT`, `Apache-2.0`, `ISC`, `Zlib`, `BSD`, `MPL-2.0`, and `LGPL-2.1-or-later`) are compatible with `GPL-3.0-only`.

| Component | Adopted / Candidate Crate | Verified Version | Verified License | Licensing Notes |
|---|---|---|---|---|
| Win32 / COM / WinRT | `windows` | `0.101.0` | `MIT OR Apache-2.0` | Permissive; covers Progman/WorkerW, DPI, WASAPI loopback, and WinRT SMTC (`Media_Control`). |
| GPU & Shader Translation | `wgpu`, `naga` | `31.0.1` | `MIT OR Apache-2.0` | Permissive; DX12 DirectComposition + Vulkan fallback + GLSL 450 -> WGSL. |
| Video Playback (Phase 2) | `libloading` + thin FFI loader against LGPL `libmpv-2.dll` (`zhongfly/mpv-winbuild` `mpv-dev-lgpl-x86_64-*`, `-Dgpl=false`) | `0.9.x` | `ISC` (loader) / **LGPL-2.1+** (dynamic DLL) | **LGPL-safe dynamic loading & bundling**: `frame-video` contains zero GPL/LGPL Rust code and dynamically loads `bin/libmpv-2.dll` at runtime. Release installers/ZIPs bundle only the LGPL-2.1 (`-Dgpl=false`) build fetched during release packaging (never committed to git), alongside `THIRD_PARTY_NOTICES.txt` documenting upstream source and user DLL replacement per LGPL-2.1. |
| WebView2 Host (Phase 3) | `wry` | `0.58.2` | `Apache-2.0 OR MIT` | Permissive; uses OS-provided WebView2 Runtime on Windows 10/11. |
| SceneScript JS Engine (Phase 4e) | `rquickjs` (QuickJS-NG) | `0.15.0` | `MIT` | Permissive; selected over `boa_engine` via `PD-005` benchmark (`0.35 µs/call`, 4 crates). |
| Text Rasterization (Phase 4e) | `fontdue` | `0.9.5` | `MIT OR Apache-2.0 OR Zlib` | Permissive pure-Rust TTF/OTF rasterizer. |
| Scene Ambient Audio (Phase 4f) | `rodio` (+ `cpal`, `symphonia` pure-Rust codecs) | `rodio 0.23.0` (`symphonia 0.5.5`, `cpal 0.18.2`) | `rodio`: `MIT OR Apache-2.0`; `cpal`: `Apache-2.0`; `symphonia`: **`MPL-2.0`** | `MPL-2.0` is weak file-level copyleft and is compatible with `MIT OR Apache-2.0` binaries as long as unmodified `symphonia` source files remain under MPL-2.0 (standard Cargo dependency usage). Pure-Rust MP3/Vorbis/WAV/FLAC decoding with zero external C DLLs. |
| UI Framework (Phase 6 — `PD-006`) | `egui` / `eframe` vs `tauri` | TBD | `MIT OR Apache-2.0` | Both permissive; to be chosen in Phase 6 after Phase 5 completes. |

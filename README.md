<p align="center"><img src="assets/icon.png" width="112" alt=""></p>
<h1 align="center">Pane Viewer</h1>
<p align="center">A lightweight image viewer for Windows and Linux, written in Rust,<br>with glass controls that really blur and refract the image behind them.</p>

![Pane Viewer](docs/screenshot.png)

## Install

**Windows 10/11** — download [`PaneViewer-setup.exe`](https://github.com/mellecs/pane-viewer/releases/latest/download/PaneViewer-setup.exe)
(no administrator needed) or [`PaneViewer-portable.exe`](https://github.com/mellecs/pane-viewer/releases/latest/download/PaneViewer-portable.exe).
They are not signed, so SmartScreen may ask: *More info → Run anyway*.

**Linux** (x86_64, glibc 2.35 or later):

```sh
curl -fsSL https://raw.githubusercontent.com/mellecs/pane-viewer/main/install.sh | sh
```

It installs into `~/.local`; add `-s -- --uninstall` after `sh` to remove it. There is also a
`.deb` and an AppImage in [Releases](https://github.com/mellecs/pane-viewer/releases/latest).

## Features

- **View**: JPEG, PNG/APNG, GIF, WebP, TIFF, SVG, JPEG XL, BMP, ICO, TGA, DDS, EXR, HDR,
  QOI and Netpbm. HEIC and AVIF through `libheif1` on Linux, and the HEIF and AV1 extensions
  from the Microsoft Store on Windows. Honors EXIF orientation and ICC color profiles.
- **Browse**: arrow keys, dragging or two fingers through the images of the folder, which
  updates by itself; thumbnail strip and slideshow.
- **Zoom**: towards the pointer, with inertia, up to 4000 %. SVGs are redrawn sharp.
- **Edit**: crop with aspect ratios, rotate and flip. Save in place (with undo) or as a copy.
- **Light**: draws on the CPU, without OpenGL. About 25 MB with no image and 35–130 MB with
  one, measured on Linux.
- **At home on the desktop**: open with, print, set as wallpaper, trash with undo, copy and
  paste, automatic, light or dark theme, optional glass, and reduced motion.

The interface is in English or Spanish, following the system. Press `F1` for the shortcuts.

## Build

```sh
cargo run --release -- photo.jpg
./install.sh --build         # install what you built into ~/.local
data/package-linux.sh        # tarball, .deb and AppImage (after cargo build --release)
```

On Windows, `cargo build --release` is enough; the installer is made with NSIS. The exact steps
are in [`ci.yml`](.github/workflows/ci.yml). Do not link it with MinGW from Linux: the result
crashes at startup.

| File | Contents |
| --- | --- |
| `app.rs` | State and window composition |
| `kit.rs`, `icons.rs`, `glass.rs` | Theme, buttons, menus, icons and panel material |
| `view.rs` | Camera: fit, zoom and rotation |
| `window.rs`, `wayland.rs` | Window, event loop and presentation |
| `raster.rs` | CPU painter: interface, images and glass |
| `decode.rs`, `heif*.rs`, `store.rs`, `pixels.rs` | Decoding, background loading and pixel memory |
| `edit.rs` | Crop, rotate and save |
| `desktop/` | Integration with each system: dialogs, trash, printing, theme |
| `script.rs` | Scripted visual tests (`--features uitest`) |

## License

[GPL-3.0-or-later](LICENSE). The bundled Inter typeface is under the
[SIL OFL 1.1](assets/fonts/OFL.txt).

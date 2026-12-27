First version for Windows, and undoing a deletion now works there with short paths too.

| System | File |
| --- | --- |
| Windows 10/11, installer | `PaneViewer-setup.exe` |
| Windows 10/11, no installation | `PaneViewer-portable.exe` |
| Debian 12+, Ubuntu 22.04+ | `pane-viewer_0.1.1_amd64.deb` |
| Any recent Linux (glibc 2.35+) | `PaneViewer-x86_64.AppImage` |

On Linux it can also be installed with:

```sh
curl -fsSL https://raw.githubusercontent.com/mellecs/pane-viewer/main/install.sh | sh
```

The Windows files are not signed, so SmartScreen may warn about an unknown publisher: choose *More info → Run anyway*. `SHA256SUMS` has the checksums of every file.

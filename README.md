<div align="center">

<img src="docs/images/logo.png" width="96" alt="LTF AV1 Encoder logo">

# LTF AV1 Encoder

**Encodes MKV and MP4 videos to AV1 in batches, with an automatic search for the right quality.**

[![Release](https://img.shields.io/github/v/release/LatinoF/LTF-AV1-Encoder?style=flat-square)](https://github.com/LatinoF/LTF-AV1-Encoder/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows)
![Rust](https://img.shields.io/badge/Rust-WinUI%203-B7410E?style=flat-square&logo=rust)
![AI-assisted](https://img.shields.io/badge/AI-assisted-8A2BE2?style=flat-square)

</div>

> [!NOTE]
> **AI-assisted project.** The code was written largely with AI tools, under the author's direction.

![Encoder](docs/images/encoder.png)

## Features

- **Batches**: add or drop MKV and MP4 files, then start, pause, or stop. Work goes on in the tray when the window is closed.
- **Automatic CRF**: searches the value of each file that reaches VMAF 95, then 90, and otherwise uses the one you chose.
- **Tracks**: keeps all of them, or only Italian, English, and Japanese audio and subtitles in that order, with the right defaults.
- **Covers**: cover images are kept unchanged as attachments, or left out.
- **VMAF check**: compares every tenth frame of the result with the source.
- **Clean results**: fresh Matroska statistics, no old title, and never a file that replaces another one.
- **Reports**: sizes, times, CRF, and scores of each batch as Markdown.
- **Your lists**: hide the CRF values and presets you never use.
- **Fluent design**: light and dark themes, accent colors, icon libraries, and fonts.
- **Updates** from GitHub releases, also of ab-av1 and FFmpeg: only what changed is downloaded.

![Encoding settings](docs/images/encoding.png)

## Install

1. Download `LTF-AV1-Encoder.zip` from the [latest release](https://github.com/LatinoF/LTF-AV1-Encoder/releases/latest), unpack it where you want to keep the app, and start `LTF-AV1-Encoder.exe`.
2. Keep the folder `tools` beside the app: it holds [ab-av1](https://github.com/alexheretic/ab-av1) and [FFmpeg](https://ffmpeg.org) with SVT-AV1 and libvmaf. Without it, the app uses the ones on PATH, or downloads them.
3. Install [MKVToolNix](https://mkvtoolnix.download) and add it to PATH.
4. It needs the [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) and the [Visual C++ Redistributable](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist).

New versions can be installed from **Settings > General**, or automatically.

## Build

```powershell
cargo build --release --target x86_64-pc-windows-msvc
```

This needs Rust with the `x86_64-pc-windows-msvc` target, Visual C++ Build Tools, and the Windows SDK. FFmpeg is not in the repository: put `ffmpeg.exe` and `ffprobe.exe` of a [full build](https://www.gyan.dev/ffmpeg/builds/) in `tools\ffmpeg`, or have them on PATH.

## License

[MIT](LICENSE). Bundled fonts and icons keep their own licenses, listed in [`assets/licenses`](assets/licenses). So do the bundled programs: `ab-av1` is under MIT, and the FFmpeg build from [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) in the release is under GPL v3, with its license and a link to its source in `tools\ffmpeg`. The vendored `windows-reactor` crate is under MIT or Apache 2.0.

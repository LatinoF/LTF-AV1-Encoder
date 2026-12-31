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
- **Automatic CRF**: searches the value of each file that reaches VMAF 95, then 90, and otherwise uses the one you chose. Its search tool, ab-av1, is only downloaded when you turn this on.
- **Checked results**: every new video is decoded to its end and compared with the length of its source before it gets its name.
- **Tracks**: keeps all of them, or only Italian, English, and Japanese audio and subtitles in that order, with the right defaults.
- **Covers**: cover images are kept unchanged as attachments, or left out.
- **VMAF check**: compares every tenth frame of the result with the source.
- **Clean results**: fresh Matroska statistics, no old title, and never a file that replaces another one.
- **Reports**: sizes, times, CRF, and scores of each batch as Markdown.
- **Your lists**: hide the CRF values and presets you never use.
- **Fluent design**: light and dark themes, accent colors, icon libraries, and fonts.
- **Updates** from GitHub releases, also of the tools it uses: only what changed is downloaded.

![Encoding settings](docs/images/encoding.png)

## Install

Download `LTF-AV1-Encoder.exe` from the [latest release](https://github.com/LatinoF/LTF-AV1-Encoder/releases/latest), put it in a folder of its own, and start it. Nothing else has to be installed: at the first start, the app downloads what it needs by itself, about 200 MB of tools into the folder `tools` beside it, and the Windows App Runtime of Microsoft if Windows does not have it yet.

`LTF-AV1-Encoder.zip` has the tools in it already.

New versions can be installed from **Settings > General**, or automatically.

## Build

```powershell
cargo build --release --target x86_64-pc-windows-msvc
```

This needs Rust with the `x86_64-pc-windows-msvc` target, Visual C++ Build Tools, and the Windows SDK. The larger tools are not in the repository: put `ffmpeg.exe` and `ffprobe.exe` in `tools\ffmpeg`, and `mkvmerge.exe`, `mkvextract.exe`, and `mkvpropedit.exe` in `tools\mkvtoolnix`, or have them on PATH.

## License

[MIT](LICENSE). Bundled fonts and icons keep their own licenses, listed in [`assets/licenses`](assets/licenses). So do the programs it downloads, each with its license beside it: [ab-av1](https://github.com/alexheretic/ab-av1) is under MIT, the [FFmpeg](https://ffmpeg.org) build from [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) under GPL v3, and [MKVToolNix](https://mkvtoolnix.download) ([source](https://mkvtoolnix.download/source.html)) under GPL v2. The vendored `windows-reactor` crate is under MIT or Apache 2.0.

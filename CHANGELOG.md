## v1.0.1 - 2026-12-30
- **Type:** patch
- **Description:** Updates also bring new versions of ab-av1 and FFmpeg: only what changed is downloaded, checked, and installed when no file is being encoded.
- **Notes:** Missing tools are downloaded too, so the app can also be used without the zip.

## v1.0.0 - 2026-12-30
- **Type:** major
- **Description:** First version in Rust with WinUI 3, with all features and encoding parameters of the Python app (v1.16.0).
- **Notes:** Takes over the settings of the Python app. New: work goes on in the tray, and the list of files survives a restart.

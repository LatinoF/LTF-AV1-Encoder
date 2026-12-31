## v1.0.11 - 2026-12-31
- **Type:** patch
- **Description:** There is no tray icon any more: closing the window ends the app, and asks first while files are processed.
- **Notes:** The tray options in Settings are gone; "Start with Windows" stays and opens the window. A run goes on in a new window if the window should ever crash.

## v1.0.10 - 2026-12-31
- **Type:** patch
- **Description:** The Logs page fills the window with even margins, as in the Python app: the lines scroll in their own box, with the newest at the bottom.
- **Notes:** The log follows new lines unless you scroll up. The progress bar no longer covers its border in the corners.

## v1.0.9 - 2026-12-31
- **Type:** patch
- **Description:** The elapsed time stays visible when a run has ended, as in the Python app.
- **Notes:** Files from different folders still get their outputs and a report of their own in each source folder; one folder written in different letters no longer gets two reports.

## v1.0.8 - 2026-12-31
- **Type:** patch
- **Description:** FFmpeg 9.1 with SVT-AV1 4.3.0 replaces FFmpeg 9.0.2 with SVT-AV1 4.2.0.
- **Notes:** The app downloads it by itself after the update. The encoding parameters have not changed.

## v1.0.7 - 2026-12-31
- **Type:** patch
- **Description:** FFmpeg encodes directly, with the same parameters as before, and ab-av1 is only used and downloaded for the automatic CRF.
- **Notes:** The app itself now stops at the first error, decodes each result to its end, and compares its length with the source. The log says why an encode failed.

## v1.0.6 - 2026-12-31
- **Type:** patch
- **Description:** The light of the progress bar goes through the whole bar at the start and then through the part that is not filled yet, as in the Python app, and the percentage is that of the whole run, as the bar.
- **Notes:** The filled part has one even color, and no longer goes back while a file is finalized or compared.

## v1.0.5 - 2026-12-30
- **Type:** patch
- **Description:** The light of the progress bar moves inside the filled part, and the rest of the bar stays empty.

## v1.0.4 - 2026-12-30
- **Type:** patch
- **Description:** The progress bar is filled with a gradient, with a light moving through the rest while files are processed, as in the Python app.
- **Notes:** General is the first tab in Settings, and the CRF and preset options stay in two columns in small windows.

## v1.0.3 - 2026-12-30
- **Type:** patch
- **Description:** The Encoder page has the layout of the Python app again: files with colored status, encoding settings in two columns, a large progress bar, and FPS, elapsed time, and ETA always in view.
- **Notes:** The window opens higher at the first start, so the whole page fits.

## v1.0.2 - 2026-12-30
- **Type:** patch
- **Description:** Nothing has to be installed any more: the app also downloads MKVToolNix and the Windows App Runtime by itself, and no longer needs the Visual C++ Redistributable.
- **Notes:** It always uses its own copies of the tools, also when others are on PATH.

## v1.0.1 - 2026-12-30
- **Type:** patch
- **Description:** Updates also bring new versions of ab-av1 and FFmpeg: only what changed is downloaded, checked, and installed when no file is being encoded.
- **Notes:** Missing tools are downloaded too, so the app can also be used without the zip.

## v1.0.0 - 2026-12-30
- **Type:** major
- **Description:** First version in Rust with WinUI 3, with all features and encoding parameters of the Python app (v1.16.0).
- **Notes:** Takes over the settings of the Python app. New: work goes on in the tray, and the list of files survives a restart.

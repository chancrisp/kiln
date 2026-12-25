# Changelog

All notable changes to Kiln are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed

- CI checks the release build size in parallel with the Windows tests.

## [0.2.3] - 2026-12-24

### Fixed

- Silent installs, repairs and uninstalls now give Windows Installer a
  valid parent window, including when a later update runs Setup in the background.
- Setup guides you through removing Kiln 0.2.1 in Windows Apps and checks
  again before installing. This prevents duplicate entries and keeps your
  settings and saved workflows. Standalone MSI installs update directly.
- Setup shows the most recent installed version when Windows reports
  multiple older versions. It distinguishes files in use from another
  installation in progress.
- Update cleanup leaves files with unrelated names in place.
- **Open release page** now identifies when an update will open GitHub
  in your browser.

## 0.2.2 (unpublished)

The draft was held after upgrade testing found duplicate entries in
Windows Settings. Its fixes are included above.

## [0.2.1] - 2026-12-24

### Added

- Kiln Setup follows the app's theme and detects earlier MSI installs.
  It shows elapsed time while Windows checks the installer and offers
  repair and removal for installations managed by Setup.
- In Settings > About, installed copies can download and verify a newer
  Setup from GitHub. Downloading and opening it each require confirmation.

## [0.2.0] - 2026-12-24

### Added

- Save conversion settings and chain tools into workflows shared by the app
  and command line. Choose workflows in Explorer or pin them to the drag-wheel.
- Rename, duplicate and delete saved workflows, restore previous versions
  and reorder steps. Kiln asks before discarding unsaved changes.
- Browse converted previews across the selection. Longer videos use a sample.
- See the current filename, file count and percentage during batch exports,
  retries and size fitting.
- Fit a selection under one combined size limit.
- Apply workflows to new files in watched folders. Pause, resume or remove
  each rule independently. Rules you choose to remember return paused.
- Keep folder structure, retry unfinished files, undo a saved batch and drag
  copies into another app. Saving local history for later recovery is optional.

### Changed

- Headings and file formats use Bahnschrift. File names, descriptions and
  controls keep Segoe. Workflow dialogs and their menus follow Kiln’s theme.
- File, folder and helper pickers follow the active theme. **Browse in Windows**
  opens the system picker for other locations.
- Tooltips, text selections, editing menus and startup notices follow the
  active theme. **Windows text options…** opens the full system text menu.

### Fixed

- Keep large Explorer workflow selections together under one size limit.
- Recheck queued folder arrivals and skip files that moved or changed.
  Keep saved results out of retries even if Windows cannot identify them.
- Preserve each file’s destination when retrying a workflow across folders.
- Allow changes to capitalization when renaming a saved workflow.
- Try another short temporary folder when LibreOffice cannot use the first.

## [0.1.0] - 2026-12-15

The first version.

### Added

- Conversion between 85 formats and 1,246 pairs: photos and camera RAW, sound,
  video and subtitles, documents, office files, spreadsheets and slides,
  e-books, and PDF. A pair no single engine can do runs in two steps through a
  shared format, such as JPEG XL to JPG through PNG.
- Kiln keeps AVIF transparency when converting to PNG. It reports an error
  for transparent tiled AVIFs and saves no file.
- Dropped, added, pasted and opened files are listed and selected. The side
  pane lists every format they can become and the tools in one scrolling
  list, one click each, with **Options** on the rows of formats that have
  settings. In a narrow window **Convert…** opens the same list. Formats
  that wait on a missing helper app are greyed with what they need; several
  files of one kind are offered what all of them can become, each file
  already in a format left alone; several kinds are picked one kind at a
  time.
- **Make smaller**, which saves a video, photo or PDF in the same format at or
  under a size you pick, with an estimate before it starts. Video presets
  are 10, 18 and 50 MB. You can also enter a custom size.
- Tools: Resize, Remove location data, Remove borders, Remove black bars,
  Remove silence at the ends, Remove black at the ends, Cut in half, Save each
  page as a PDF, and Merge.
- The side pane in a wide window: the selected file's picture, what it is, the
  formats it can become with an estimate, and what happened to it.
- Progress on each row, with **Cancel**, and a one-line reason with
  **Show details** and **Retry** when a conversion fails.
- New files saved next to the original by default, or in a folder you choose,
  with **Show in folder** on the row.
- Ways in: drop files, **Add files**, paste files copied in File Explorer, and
  Open with and Send to from File Explorer. The MSI also adds a Convert to
  submenu to the classic File Explorer menu for supported files.
- The drag-wheel, off by default: pick a format while dragging a file anywhere
  in Windows.
- The `kiln` command line, with `convert`, `tool` and `suggest`.
- One Settings page: theme, where new files go, quality, the drag-wheel, helper
  apps, and About with **Check for updates**.
- Light and dark themes, plus Dracula, Gruvbox, Monokai, Nord, Solarized Dark
  and Solarized Light. Kiln follows Windows' contrast themes, each monitor's
  scale, Text size and Animation effects, and works with the keyboard and
  Narrator.
- An MSI installer and a portable ZIP, both with an LGPL build of FFmpeg.
  Documents and spreadsheets convert with Kiln's own engine. Pandoc covers the
  other markup formats, LibreOffice DOC, PAGES, WPD, slides and writing XLS,
  and Calibre writing MOBI and AZW3; a file that needs one says which.
  Microsoft Office or LibreOffice lead for PDFs of office documents and
  spreadsheets, and LibreOffice for XLSX and ODS into each other, where
  installed.
- A log and crash reports in `%LOCALAPPDATA%\Kiln\logs`, and results a crash
  left behind saved at the next start.

The detailed log of how 0.1.0 was built is in
[docs/development-log-0.1.0.md](docs/development-log-0.1.0.md).

[0.2.3]: https://github.com/chancrisp/kiln/releases/tag/v0.2.3
[0.2.1]: https://github.com/chancrisp/kiln/releases/tag/v0.2.1
[0.2.0]: https://github.com/chancrisp/kiln/releases/tag/v0.2.0
[0.1.0]: https://github.com/chancrisp/kiln/releases/tag/v0.1.0

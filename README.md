<div align="center">

<img src="docs/readme/main-window-monokai.png" alt="Kiln's window in the Monokai theme: five files in the list, and the selected photo in the side pane with the formats it can become" width="820">

A file converter for Windows 10 and 11.

<a href="https://github.com/chancrisp/kiln/releases"><img src="https://img.shields.io/badge/DOWNLOAD-Windows_10_%26_11-1F7A5C?style=for-the-badge&logo=data:image%2Fsvg%2Bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0iI2ZmZiIgZD0iTTEgMWgxMC41djEwLjVIMXpNMTIuNSAxSDIzdjEwLjVIMTIuNXpNMSAxMi41aDEwLjVWMjNIMXpNMTIuNSAxMi41SDIzVjIzSDEyLjV6Ii8%2BPC9zdmc%2B&labelColor=202020" alt="Download for Windows 10 and 11"></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/LICENSE-GPL--3.0-6FCBA8?style=for-the-badge&labelColor=202020" alt="GPL-3.0 license"></a>
<a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/BUILT_WITH-Rust-6FCBA8?style=for-the-badge&logo=rust&logoColor=white&labelColor=202020" alt="Built with Rust"></a>

[Features](#features) · [Install](#install) · [Formats](#formats) · [Settings](#settings) · [Command line](#command-line) · [Build from source](CONTRIBUTING.md)

</div>

## What is Kiln?

Kiln turns one kind of file into another, and makes files smaller. Drop files
on its window and they are listed and selected, with the formats they can
become in the side pane. Pick one, and the new file is saved next to the
original, with **Show in folder** on its row.

## Features

<table>
  <tr>
    <td width="50%" valign="top"><img src="docs/readme/main-window-monokai.png" alt="Kiln's window: five files in the list, and the selected photo in the side pane with the formats it can become" width="400"><br><b>The side pane</b><br>In a wide window, the selected file's picture, what it is, the formats it can become with an estimate, and what happened to it.</td>
    <td width="50%" valign="top"><img src="docs/readme/format-list-monokai.png" alt="The side pane's list for a JPG scrolled to Other formats and Tools, a format's Options button at the right of its row" width="400"><br><b>Every format</b><br>The side pane's list scrolls through every format the files can become, then the tools. A format with settings has an <b>Options</b> button on its row.</td>
  </tr>
  <tr>
    <td width="50%" valign="top"><img src="docs/readme/make-smaller-monokai.png" alt="The Make smaller dialog for a 2.1 MB JPG: Max size 1 MB, About 990 KB, Keeps 3000 by 2000" width="400"><br><b>Make smaller</b><br>Video, photos and PDF in the same format, at or under a size you pick, with an estimate before it starts.</td>
    <td width="50%" valign="top"><img src="docs/readme/settings-monokai.png" alt="The Settings page: Appearance, Saving, Quality and the drag-wheel" width="400"><br><b>Settings</b><br>One page of cards: theme, where new files go, quality, the drag-wheel and helper apps. Every change is saved straight away.</td>
  </tr>
</table>

- **Ways in.** Drop files on the window, choose **Add files** (<kbd>Ctrl</kbd>+<kbd>O</kbd>), paste files copied in File Explorer (<kbd>Ctrl</kbd>+<kbd>V</kbd>), or right-click files in File Explorer and choose **Open with**, then Kiln. A folder adds the files in it.
- **Progress you can read.** A converting row has a progress bar, its percentage and **Cancel**. A finished one says what it saved and how much smaller it is. A failed one says what happened in one line, with **Show details**, and **Retry** where trying again can help.
- **Photo tools.** **Resize** brings a photo's long side down to a size, and **Remove location data** saves a copy without where it was taken and the camera details.
- **The drag-wheel**, if you turn it on: pick a format while dragging a file anywhere in Windows. See [The drag-wheel](#the-drag-wheel).
- **A command line.** `kiln convert photo.png jpg` does the same work from a terminal.
- **Light, dark and six more themes.** Kiln also follows Windows' contrast themes, each monitor's scale, Windows' Text size and Animation effects, and works with the keyboard and Narrator.

## Install

- **Kiln Setup.** Run `Kiln-<version>-x64-Setup.exe` to install or update Kiln. Setup follows your theme and shows elapsed time while Windows checks the installer.
- **Standalone MSI.** Use `Kiln-<version>-x64.msi` for managed installations. Both installers add Kiln to Program Files, Start, PATH and Open with, plus Send to for the installing account.
- **Portable.** Unzip `Kiln-<version>-x64-portable.zip` anywhere and run `kiln-app.exe`.

**Kiln 0.2.1 is unsigned.** Windows SmartScreen may show a warning. Download
Setup, the MSI or the portable ZIP from [Kiln releases](https://github.com/chancrisp/kiln/releases).
In PowerShell, open the download folder and run
`Get-FileHash .\Kiln-0.2.1-x64-Setup.exe -Algorithm SHA256`. For other
downloads, substitute the filename. Compare the hash with the matching
line in `SHA256SUMS.txt` on that release. If it differs, do not run the file.
See the [code signing policy](docs/code-signing-policy.md).

Both installers and the portable ZIP come with FFmpeg, an LGPL
build in the `ffmpeg` folder beside Kiln. On a PC with nothing else
installed, Kiln converts:

- photos and pictures: PNG, JPG, WEBP, BMP, GIF, TIFF, ICO, TGA, QOI, PPM, SVG, HEIC, AVIF and JPEG XL, and camera RAW (on older Windows builds, RAW needs Microsoft's Raw Image Extension);
- sound: WAV, MP3, FLAC, OGG, OPUS, M4A, AAC, AIFF, WMA, AC3 and WV;
- video: MP4, MOV, M4V, MKV, WEBM, AVI, WMV, FLV, MPG, TS, 3GP and OGV; animated GIF and APNG to video, and video to animated GIF, WEBP and APNG; and subtitles;
- documents: MD, HTML, DOCX, ODT, EPUB, RTF and TXT into each other, MOBI into those, and PDF from MD, HTML, EPUB, TXT, MOBI, DOCX, ODT and RTF;
- spreadsheets: XLSX, ODS and CSV into each other and HTML, and PDF from XLSX, ODS, XLS and CSV; XLS into XLSX, ODS, CSV and HTML (these keep the values and leave out formulas, charts and styles);
- PDF to text, DOCX, ODT and RTF, and PDF pages to pictures;

and Make smaller, Resize, Remove location data and the other tools work.

Documents and spreadsheets convert with Kiln's own engine. The other formats
need a free helper app, listed below. A file that needs one says which, with a
button such as **Get Pandoc** that opens the app's download page.

| Helper app | Needed for |
|---|---|
| FFmpeg (comes with Kiln) | video other than MP4, MOV, M4V and MKV, GIFs, subtitles, JPEG XL, writing AVIF, the video and audio tools other than Make smaller, and pictures Windows can't read. Also the fallback for MP4, M4V, MOV and MKV video Windows can't read (ProRes, for example) and on a PC without Media Foundation |
| [Pandoc](https://pandoc.org/installing.html) | the markup formats RST, TEX, ORG, ADOC, TYP, WIKI, TEXTILE, DBK, FB2 and IPYNB, and PPTX from documents |
| [LibreOffice](https://www.libreoffice.org/download/) | DOC, PAGES, WPD, VSDX, PUB, NUMBERS, KEY and slides, writing XLS, and DOC from documents. Where installed it also leads for DOCX, ODT, RTF and spreadsheet PDFs after Microsoft Office, and for XLSX and ODS into each other, which keeps formulas, charts and styles |
| [Calibre](https://calibre-ebook.com/download) | writing MOBI and AZW3, and reading AZW3 |

<details>
<summary><b>FFmpeg, helper apps and Windows' codecs</b></summary>

The included FFmpeg, in the `ffmpeg` folder beside `kiln-app.exe`, is an LGPL build
without x264 or x265, so H.264 and HEVC from it are Windows' own encoders.
Its licence, the licences of the libraries built into it, how it was built and
where to get its source are in that folder, and in **Settings > About >
Licences and third-party notices**. **Settings > Helper apps > Use another
copy…** points Kiln at a different FFmpeg; a full build chosen there writes
H.264 and HEVC with x264 and x265.

Kiln looks for helper apps on PATH, and for LibreOffice and Calibre in their
usual install folders too, and
finds one installed while it runs, without a restart. **Settings > Helper
apps** shows what it found, with **Get Pandoc**, **Get LibreOffice** or **Get Calibre** and **Choose…** for one it didn't,
and **Install with winget** for Pandoc, LibreOffice or Calibre where Windows
has winget.
Each LibreOffice job runs with a fresh profile in its own temporary folder,
with macros and self-updating links turned off, and an RTF's linked pictures
are cut out of a copy before LibreOffice opens it.

Windows' codecs write AAC, M4A, WMA and AC3, and read HEIC, AVIF, HEVC, AV1
and VP9 through Microsoft's extensions:

- **HEIC and AVIF** are read by Windows through the HEIF Image and HEVC Video Extensions and the AV1 Video Extension, and by the included FFmpeg where Windows can't. Kiln uses FFmpeg to keep AVIF transparency. If the image is tiled and transparent, Kiln reports an error and saves no file.
- **HEVC, AV1 and VP9 video** that Kiln's own engine reads need the extension for that codec when the picture is encoded again; a copy needs none. The included FFmpeg converts the file instead where the extension is missing. **Get HEVC extension** (or AV1, VP9) opens the extension's page in the Microsoft Store.
- **N editions** of Windows leave the codecs out until the Media Feature Pack is added. A file that needs them says `Needs Windows' Media Feature Pack, which isn't installed.`, and **Get Media Feature Pack** opens Windows' Optional features page.
- **MP3** is written by `lame_enc.dll`, beside `kiln-app.exe` and `kiln.exe`. If it is missing, the row says `Kiln's MP3 encoder is missing. Reinstall Kiln to fix it.`

</details>

<details>
<summary><b>Updates and uninstalling</b></summary>

**Moving from 0.1.0 or 0.2.0** requires a manual download. Finish your
conversions, quit Kiln from the tray if it's running there and run
`Kiln-0.2.1-x64-Setup.exe`. Choose **Update Kiln**. You can keep the
existing installation in place. Setup uses the same MSI and keeps your
settings and saved workflows. For later upgrades, stick with Setup if
you used it before. Managed installations can keep using the MSI.

**Starting in 0.2.1**, choose **Settings > About > Check for updates**.
If a newer release offers Setup, **Get the update** asks before downloading.
Kiln checks the size and SHA-256 against GitHub's release information.
**Install update** asks again before opening Setup. Finish any conversions
and quit Kiln before continuing. Portable copies and releases without a
verifiable installer use the release page. Microsoft Store copies update
through the Store. See [PRIVACY.md](PRIVACY.md) for network and storage details.

**Uninstalling** removes Kiln's programs, its Start menu entry, its start-up
entry and its Open with and Send to entries. It keeps your settings in
`%APPDATA%\Kiln` and the log, crash reports and any results waiting to be
saved in `%LOCALAPPDATA%\Kiln`, so a later install starts where you left off.

**Before cleaning up**, reconnect any drives you used and open Kiln again.
If you already uninstalled it, you can run the portable version. Check that
each expected file opens in its destination or in `Documents\Kiln results`.
Keep `%LOCALAPPDATA%\Kiln\held` and any hidden `.kiln-held` folders intact
while files are missing. A drive may hold results from other sessions.

</details>

## Using Kiln

### First run

The empty window has **Add files** and, until you dismiss it, a short
**How it works** card:

1. Drop files here, or choose **Add files**.
2. Pick a format. To keep the format and shrink the file, pick **Make smaller**.
3. The new file is saved next to the original. **Show in folder** takes you to it.

Help (<kbd>F1</kbd>) has **Show first-run help** to bring the card back.

### Choosing files and folders (development build)

**Add files** (Ctrl+O), folder selection and helper app selection use Kiln’s
theme. Use Ctrl+L to enter a path, Ctrl+F to filter the current folder and
Backspace in the list to go up. In **Add files**, Ctrl+A selects all visible
files once the folder has loaded. **New folder** creates a destination.
**Browse in Windows** opens the system picker. Cancel it to return to Kiln
with your selection intact.

### Picking a format

Files dropped on the window, added with **Add files**, pasted or opened with
Kiln are listed and selected, and nothing opens over them. For files of several
kinds, select one file or use the side pane to select one kind at a time.

- **The side pane** lists everything the selected files can become, in one list that fills the pane and scrolls: Kiln's suggestion first and outlined, the common formats for the kind, the rest under **Other formats**, then **Tools**. Each format has an estimate where Kiln has one for all of them. One click on a row converts. The file's own format is left out.
- **Options** on a format's row opens its options dialog first. Formats with nothing to set have no button.
- **In a narrow window** the side pane folds away, and **Convert…** in the footer (`Convert 5 files…` for several) opens the same list over the window, with a last row such as `Options for JPG…`.
- **Keys.** With files selected, <kbd>Enter</kbd> goes to the side pane's list (or opens the list when the pane is folded) and <kbd>Ctrl</kbd>+<kbd>Enter</kbd> goes to its tools; a row's **Convert to…** and **Tools…** in its right-click menu do the same. In the list, <kbd>Up</kbd>, <kbd>Down</kbd>, <kbd>Page Up</kbd>, <kbd>Page Down</kbd>, <kbd>Home</kbd> and <kbd>End</kbd> move, <kbd>Right</kbd> goes to a format's **Options** and <kbd>Left</kbd> back, <kbd>Enter</kbd> picks, and <kbd>Esc</kbd> goes back to the files.
- **Formats a file can't become** aren't listed. A format that waits on a helper app that isn't installed is greyed, says which (`Needs LibreOffice`) and takes no click; **Get LibreOffice** under the list opens its download page.
- **Several files** of one kind, such as a JPG, a PNG and a HEIC, are offered what every one of them can become. A file already in a format is left alone, and that format's row says so (`1 file is already PNG`). With nothing in common, the pane says so and offers to select the files of one format at a time.
- **Several kinds**, such as photos and a video, are converted one kind at a time: the pane offers **Select the 2 photos**, **Select the video**.

### Make smaller

**Make smaller** is in the side pane, the list of tools and the right-click menu
for MP4, MOV, M4V, MKV, JPG, PNG, WEBP and PDF. It opens a dialog:

- **Max size** as a few sizes for the kind of file (video 10, 18 and 50 MB; photos 500 KB, 1 and 2 MB; PDF 1, 5 and 10 MB) or **Custom**. A size the file is already under is greyed out and says `Already smaller than this`.
- **An estimate** of the result and what becomes of the picture. When a video estimate reaches the limit, Kiln shows the maximum, such as `Up to 10 MB`. The saved file can be smaller.
- **More options:** for video, the largest picture size and whether to keep the sound; for photos, a long side to resize to and **Remove location data**.

The copy keeps the format and is named `name (smaller).ext`. A size Kiln can't
reach saves nothing and says so, as in
`Can't get this under 1 MB. The smallest Kiln can make is about 2.3 MB.`

For video, **Max size** is an upper limit. The result can be much smaller
than the estimate. When the video's short side exceeds 720 pixels, the
desktop app initially selects **720p**. To preserve the original dimensions,
open **More options > Largest video size** and select **Keep**. The command
`kiln tool smaller` keeps the original dimensions, so the same video may
need a higher limit there.

- **Video** is encoded again on the graphics card, or the processor where there is none, with its sound copied where it fits.
- **Photos** keep their colour profile and their details, unless **Remove location data** is on. A PNG gets fewer pixels, never fewer colours.
- **PDF** is tidied, then its photos are saved as JPG at lower qualities and sizes until it fits. Its text, drawing and fonts are kept as they are, so a PDF of text and drawing shrinks little.

### Where new files go

Each result is saved as soon as it is ready, under a free name: Kiln never
replaces a file. A taken name becomes `name (1).jpg`. **Settings > Saving >
Where new files go** is **Next to the original** or **A folder I choose…**.

When Kiln can't save there, as on a camera card or when the chosen folder is
gone, the result goes to `Documents\Kiln results` and the row says so, as in
`Saved in Documents\Kiln results. Kiln can't save in DCIM.` When even that
fails, Kiln keeps the result and tries again the next time it starts.

### The drag-wheel

The drag-wheel is off until you turn it on in **Settings > Drag-wheel**
(**Pick a format while dragging anywhere in Windows**). While it is on:

- Drag files from File Explorer, the desktop or another app and tap <kbd>Shift</kbd>: a wheel of the formats they can become opens under the pointer. Drop on a format and Kiln converts the files with Settings' quality and saves each result where new files go, without bringing its window forward. Drop on **Make smaller** or **Resize** and Kiln comes forward with its dialog. Tap <kbd>Shift</kbd> again for the tools.
- Kiln starts with Windows, in the notification area with no window, so the drag-wheel works from the start of the session. Task Manager lists it under Startup apps. Turning the drag-wheel off removes that entry.
- Closing the window leaves Kiln in the notification area. Its icon's menu has **Open Kiln**, **Drag-wheel** and **Quit Kiln**.
- One notification for each drop says what was saved, with **Show in folder**.

A `settings.toml` from an earlier Kiln that had the drag-wheel on turns it off
once, and Kiln says so at the top of its window.

### Saved workflows (development build)

Right-click selected files and choose **Workflows**. Give the workflow a name,
choose a **Next step** and press **Add** for each conversion or tool. **Save
workflow** adds it to your library. Select a saved workflow to edit its
steps or pin. Select a step and use **Move up** or **Move down** to change
the order. Kiln asks before switching or closing with unsaved changes.
**Keep editing** leaves the draft in place.

You can also right-click the empty file list and open **Workflows** to
manage saved workflows and folder rules without selecting files.

Open **Manage...** and select a saved workflow. Enter a new name and choose
**Rename** or **Duplicate**. Confirming **Delete** moves the saved workflow
to **Previous versions**. Select a version and choose **Restore** to bring
it back. If that name is already in use, Kiln asks before replacing it
and keeps the current version. Backups stay in `workflows\versions`.

**Run** uses Kiln’s normal save location.
From conversion options, <kbd>Ctrl</kbd>+<kbd>S</kbd> starts a workflow with
those exact settings. **Last settings** is also available after starting a
conversion or tool on that file.

- Chain up to eight steps. Each file runs separately. Keep splits last and
  use Merge directly on the selection. Only the last step saves results.
- **Pin to wheel** puts up to two compatible pins on the Shift drag-wheel.
  Other compatible workflows appear in **More**. The wheel displays a size
  estimate when the file inspection supplies one.
- **Preview** converts one file privately at a time. Browse the selection
  with **Previous** and **Next**. The comparison slider keeps its position.
  If one preview fails, use **Retry** or move to another file. When
  converting a longer video to video or audio,
  Kiln uses a short sample to estimate the full size. Subtitle extraction
  uses the whole video. Video samples need FFmpeg and FFprobe.
- **Fit selection to size** uses one limit for all the selected files. It
  works separately from workflow steps. Choose an output folder and enter
  the total in decimal MB. Kiln checks the combined bytes before saving.
  If a file needs more space, Kiln can shrink an earlier result to make
  room. Files that fit their final share are copied unchanged. Fit saves
  to one folder and keeps history for this session. If saving stops
  partway through, **History and results** lists the saved files. **Retry
  unfinished** uses the remaining space under the same size limit.
- **Save to...** runs the workflow in a folder you choose. **Keep subfolders**
  preserves the layout beneath the common parent. The percentage and file
  count show progress through the batch, including failed attempts. Check
  **History and results** for the outcome of each file. There
  you can copy the resulting files or drag them into an app that accepts
  Windows file drops. Only the new files are offered for copying.
- **Watch folder** uses the first selected file’s extension. Choose separate
  input and output folders and confirm the rule. Only new, stable files
  directly inside the folder are processed. A different file arriving under
  a used name counts as new. If a file changes while queued, Kiln waits
  for it to settle again. Once accepted, each file stays open for reading
  only until its conversion finishes. Editing a processed file does not
  run the rule again. Results cannot feed another rule.
  A rule keeps a copy of the steps you chose. Editing or deleting the
  workflow later leaves that rule alone.
- Open **Folder rules...** to view the locations and steps for each rule.
  Choose **Pause**, **Resume**, **Remove** or **Pause all**. Removing a
  rule leaves converted files in place. If a folder becomes unavailable,
  the rule stops. Resume it once the folder is available again.
- Rules last until you quit Kiln unless you select **Remember on this PC**
  for a rule. Remembered rules return paused. Choose **Resume** and
  confirm the folders to start watching again. Files already present,
  including those added during a pause, are skipped.
- **Retry unfinished** retries unchanged failed or interrupted inputs.
  After **Run**, each retry uses that file’s original destination. A saved
  result Kiln cannot verify stays listed but cannot be retried, shared or
  undone from history.
  **Undo batch** asks before moving unchanged copies from this session to
  the Recycle Bin. History stays in memory by default. Select **Save batch
  history on this PC** before **Save to...** or **Watch folder** to keep
  paths, file IDs, sizes, timestamps, workflow and outcomes under
  `%LOCALAPPDATA%\Kiln\workflow-history`. Saved records allow recovery
  after restarting. Retries update the original batch and keep its folder
  structure. After a restart, only new results from the current session
  are available for copying, dragging or undo.
  Earlier results remain visible in history.

The MSI adds **Send to > Kiln Workflows** for the account that installs
Kiln. On Windows 11 the MSIX package adds
**Convert to > Workflows…**. The portable ZIP adds no Explorer entries.
The app and CLI share `%APPDATA%\Kiln\workflows`. Workflow definitions
contain settings only. They cannot set executable paths or destinations.

### Options and quality

Picking a format converts at once with the quality in **Settings > Quality**.
To change it for one conversion, choose **Options** on the format's row in
the side pane (the options row at the end of the list in a narrow window), or
**Options** on a finished drag-wheel row. The
options dialog shows the format and the file, what the conversion leaves out,
**Quality** (**Small**, **High** and **Best**, and for a video whose picture
can be copied **Original (copies the video as it is)**), the size it would come to, and
**More options** with the settings that fit the file: a **Quality** drop-down
with every step between the marks, the largest picture size, the sound,
**Max size** and the like. A pair with nothing
to set opens no dialog.

**Small** makes noticeably smaller files, fine for sharing. **High**, the
default, looks like the source for most material. **Best** stays as close to
the source as the format allows. Sizes are caps: Kiln never scales up.

**Settings > Quality** holds the defaults: Video and Photos as Small, High and
Best, Largest video size, Longest side, Sound and PDF pages as pictures.
From the command line: `--preset`, `--size`, `--fps`, `--audio-kbps`, `--dpi`
and `--quality` (JPG and WEBP, 1 to 100).

Between MP4, M4V, MOV and MKV, when the video and sound fit the new container
and nothing changes them, Kiln copies them without encoding again. Otherwise
it writes H.264, or HEVC if you choose, on the graphics card where there is
one. Phone video comes out upright; HDR video written as HEVC on the graphics
card stays HDR.

## Settings

Open Settings with the gear in the title bar or <kbd>Ctrl</kbd>+<kbd>,</kbd>.
It is one page: **Appearance** (theme), **Saving** (where new files go), **Quality** (the defaults), **Drag-wheel**,
**Helper apps** and **About**. **Back** or <kbd>Esc</kbd> closes it.
**Theme** offers System, Light and Dark, and Dracula, Gruvbox, Monokai, Nord,
Solarized Dark and Solarized Light. A Windows contrast theme, when one is on,
takes over from all of them. Every
change is saved straight away to `%APPDATA%\Kiln\settings.toml`, which you can
also edit by hand.

<details>
<summary><b>settings.toml</b></summary>

```toml
save_to = 'D:\Converted'         # where new files go; leave out for next to
                                 # the original
theme = "system"                 # system, light, dark, dracula, gruvbox, monokai,
                                 # nord, solarized-dark or solarized-light
drag_wheel = false               # true turns the drag-wheel on
drag_wheel_reset = true          # keep this line, or Kiln turns the
                                 # drag-wheel off once

[quality]                        # the defaults in Settings > Quality
video = "high"                   # small, high or best
resolution = "original"          # original, or a cap in lines: 1080
images = "high"                  # small, high or best
image_size = "original"          # original, or a cap on the long side: 2048
audio_kbps = 192                 # leave out to follow the preset
page_dpi = 150                   # 36 to 600

[engines]                        # leave out for the FFmpeg that comes with
                                 # Kiln, then PATH
ffmpeg = 'C:\Tools\ffmpeg\bin\ffmpeg.exe'
pandoc = 'C:\Program Files\Pandoc\pandoc.exe'
libreoffice = 'D:\LibreOffice\program\soffice.exe'
calibre = 'C:\Program Files\Calibre2\ebook-convert.exe'
```

An older `settings.toml` with a `save_next_to_original` line still loads; the
line goes the next time settings are saved. A file Kiln can't read is left
alone: the app starts with the defaults and says why.

</details>

<div align="center">

<img src="docs/readme/themes-gallery.png" alt="Kiln's window in Dracula, Gruvbox, Monokai, Nord, Solarized Dark and Solarized Light" width="820">

<sub>Dracula, Gruvbox, Monokai, Nord, Solarized Dark and Solarized Light, beside Light and Dark.</sub>

</div>

## Formats

Kiln knows 85 formats and converts between 1,246 pairs. When no single helper
app does a pair, Kiln chains two steps through a shared format, such as JPEG XL to
JPG through PNG, or MOBI to PDF through DOCX. The steps run in one temporary
folder, and only the finished file is kept, where new files go (see
[Where new files go](#where-new-files-go)).

<details>
<summary><b>Every format and pair</b></summary>

| Kind | Reads | Converts to | Helper app |
|---|---|---|---|
| Image | PNG, JPG, WEBP, BMP, GIF, TIFF, ICO, TGA, QOI, PPM | any other of those, plus AVIF, JXL and PDF | built in |
| | SVG, and camera RAW: DNG, CR2, CR3, NEF, ARW, ORF, RW2, RAF, PEF, SRW | the image formats above, and PDF | built in (resvg draws SVG, Windows decodes RAW) |
| | HEIC, AVIF | any image format above, and PDF | Windows, through Microsoft's HEIF Image, HEVC Video and AV1 Video Extensions, or FFmpeg (comes with Kiln) |
| | JXL | any image format above, and PDF | FFmpeg (comes with Kiln) |
| Animation | GIF, APNG | any video format | FFmpeg (comes with Kiln) |
| Audio | WAV, MP3, FLAC, OGG, OPUS, M4A, AAC, AIFF, WMA, AC3, WV | any other audio format | built in (AAC, M4A, WMA and AC3 use Windows' codecs, and MP3 uses LAME) |
| Video | MP4, M4V, MOV, MKV | each other | built in (Windows' codecs) |
| | MP4, M4V, MOV, MKV, WEBM, AVI, WMV, FLV, MPG, TS, 3GP, OGV | any other video format, or an animated GIF, WEBP or APNG | FFmpeg (comes with Kiln) |
| | MP4, M4V, MOV, MKV, WEBM | their sound, as any audio format | built in, as audio |
| | AVI, WMV, FLV, MPG, TS, 3GP, OGV | their sound, as any audio format | FFmpeg (comes with Kiln) |
| Subtitles | SRT, VTT, ASS | any other of those. MKV and MP4 give up their first subtitle track | FFmpeg (comes with Kiln) |
| Document | MD, HTML, DOCX, ODT, EPUB, RTF, TXT, and MOBI | MD, HTML, DOCX, ODT, EPUB, RTF and TXT | built in |
| | MD, HTML, EPUB, TXT, MOBI | PDF | built in |
| | DOCX, ODT, RTF | PDF | Microsoft Office, then LibreOffice, where installed; otherwise built in |
| | RST, TEX, ORG, ADOC, TYP, WIKI, TEXTILE, DBK, FB2, IPYNB | each other, MD, HTML, DOCX, ODT, EPUB, RTF, TXT and PPTX | Pandoc |
| | MD, HTML, DOCX, ODT, EPUB, and TXT | RST, TEX, ORG, ADOC, TYP, WIKI, TEXTILE, DBK, FB2, IPYNB and PPTX | Pandoc |
| | RST, TEX, ORG, ADOC, TYP, WIKI, TEXTILE, DBK, FB2, IPYNB | PDF | Pandoc, then the DOCX to PDF step above |
| | the Pandoc formats, MD, HTML, EPUB | DOC | Pandoc where needed, then LibreOffice |
| E-book | MOBI | EPUB, and the documents above | built in |
| | EPUB, MOBI, AZW3 | MOBI and AZW3. AZW3 also becomes EPUB, documents and PDF | Calibre |
| PDF | PDF | TXT, and PNG, JPG, WEBP, BMP or TIFF with one image per page | built in (Windows draws the pages) |
| | | DOCX, ODT and RTF, laid out like the PDF | built in |
| | | DOC, MD, HTML, EPUB, the Pandoc formats other than TEX, PPTX, MOBI and AZW3, from its text | built in, then Kiln's engine, with Pandoc, LibreOffice and Calibre for the types above that need them |
| Office document | DOC, RTF, TXT, and read only PAGES and WPD | DOC, DOCX, ODT, RTF and PDF; through DOCX, MD, HTML, EPUB and TXT (a TXT becomes every Pandoc format but TEX); through EPUB, MOBI and AZW3 | LibreOffice |
| | DOCX, ODT | DOC, PDF, and PNG or JPG with one image per page | LibreOffice |
| | read only VSDX and PUB | PDF, and PNG or JPG with one image per page | LibreOffice |
| Spreadsheet | XLSX, ODS, CSV | each other (CSV from a workbook writes one file per sheet), HTML and PDF | built in |
| | XLSX, ODS | each other | LibreOffice where installed, which keeps formulas, charts and styles; otherwise built in, with the values only |
| | XLS | XLSX, ODS, CSV and HTML | LibreOffice where installed; otherwise built in, with the values only |
| | XLSX, ODS, XLS, CSV | PDF | Microsoft Office, then LibreOffice, where installed; otherwise built in |
| | XLSX, ODS, CSV | XLS | LibreOffice |
| | read only NUMBERS | XLSX, XLS, ODS, CSV, HTML and PDF | LibreOffice |
| Presentation | PPTX, PPT, ODP, and read only KEY | PPTX, PPT, ODP, PDF, and PNG or JPG with one image per slide | LibreOffice |

Kiln reads WAV (RF64 files past 4 GB too), AIFF, FLAC, MP3, OGG, OPUS (in WEBM
too), M4A and AAC (ALAC too), WMA, AC3 and WV, and writes every audio format in
the table. MP3 is written by LAME. AAC, M4A, WMA and AC3 are written by the
codecs in Windows, except AC3 with 5.1 channels, which Kiln's own encoder
writes. A video with no sound says so on its row.

Between MP4, M4V, MOV and MKV, Kiln reads and writes the containers itself and
uses Windows to decode and encode. FFmpeg still does the other video formats,
GIFs and the video tools, and, as a fallback, a pair among the four when
Windows can't read the video (ProRes, for example), when the extension that
reads it isn't installed, when the file's sound is one Kiln can't read, and on
a PC without Media Foundation.

Aliases are accepted on input: JPEG, JFIF, TIF, PNM, PGM, PBM, PAM, NRW, SRF,
SR2, HEIF, HIF, OGA, AIF, MPEG, VOB, MTS, M2TS, SSA, MARKDOWN, HTM, TEXT,
ASCIIDOC, MEDIAWIKI, DOCBOOK, AZW and VSD. The full list lives in
[`crates/kiln-core/formats.toml`](crates/kiln-core/formats.toml), and
`kiln formats FILE` prints what a given file can become.

</details>

<details>
<summary><b>Tools</b></summary>

| Tool | Works on | What it does |
|---|---|---|
| Make smaller | MP4, MOV, M4V and MKV video, JPG, PNG and WEBP images, PDF | Saves a copy in the same format at or under a size (`--max-size`), and saves nothing if it can't get there or the copy wouldn't be smaller. A video is encoded again on the graphics card (or the processor when there is none), with its sound copied where it fits. A photo keeps its colour profile and its details unless Remove location data is on, and a PNG gets fewer pixels, never fewer colours. A PDF is tidied, then its photos are saved as JPG at lower qualities and sizes until it fits; its text, drawing and fonts are kept as they are |
| Resize | JPG, PNG, WEBP, GIF, TIFF, BMP, HEIC and AVIF images | Saves a copy with the long side brought down to a size (`--long-side`), named `name (1920 px).ext`. Never enlarges. HEIC and AVIF become JPG |
| Remove location data | JPG, PNG, WEBP, GIF, TIFF, BMP, HEIC and AVIF images | Saves a copy without where it was taken and the camera details, keeping the picture, its colour profile and its orientation. HEIC and AVIF become JPG |
| Remove borders, Remove black bars | images, video | Removes plain borders from images and black bars from video |
| Remove silence at the ends, Remove black at the ends | audio, video | Cuts silence from the start and end of audio, and stretches that are both black and silent from video |
| Cut in half | audio, video | Cuts audio and video into two halves |
| Save each page as a PDF | PDF | Writes one PDF per page |
| Merge | two or more audio, video, document or PDF files of one type, or images | Joins them in order. Images become one PDF, a page each |

</details>

<details>
<summary><b>What a conversion keeps and leaves out</b></summary>

Where a conversion drops something, the options dialog says so under the file's
line before **Convert**, the row says so while it converts and once it is done,
and the drag-wheel's notification adds it after its sentence. With several
files, a note is shown only when it holds for every one.

- **Sound tracks.** A video with several sound tracks keeps the first one when it becomes another video or a sound file: `Keeps the first of 2 sound tracks.` FFmpeg takes the first picture and the first sound track. Where Kiln's own engine reads the file, it takes the first track it can read, which is a later one when the first is AC-3, E-AC-3, DTS or TrueHD. Kiln leaves the note out there.
- **Subtitles.** A video becoming another video doesn't keep its subtitle tracks: `Subtitles aren't kept.`
- **Text and structure.** A PDF becomes a document other than DOCX, ODT or RTF, an e-book or slides from its text and structure: `Keeps the text and its structure: no pictures, tables or page layout.` The target then reads `EPUB (text and structure)` in the options dialog and to Narrator, when every selected file is such a PDF.
- **Spreadsheets.** A workbook with several sheets converts to CSV as one file for each sheet, named after the workbook and the sheet, such as `book-Sales.csv` and `book-Notes.csv`. A workbook with one sheet makes `book.csv`. For Numbers files, LibreOffice writes the values as displayed. If a cell shows only whole numbers, `0.5` can become `1` in CSV. Export to XLSX instead if you need the underlying decimals and check the values there.
- **Pictures in a document.** When Pandoc turns a document into DOCX, ODT, EPUB, PPTX, RTF, FB2 or IPYNB (a Markdown or HTML file, say), the pictures in the document's own folder and the folders inside it go in. A picture from a web address, or from outside that folder, becomes its alt text. Targets that only name their pictures, such as Markdown and HTML, keep the picture references as written.
- **Photos.** A photo's EXIF orientation is applied, so it comes out upright, and its colour profile goes into the JPG, PNG, TIFF or WEBP when it is 4 MB or smaller. A larger profile is left out, and the conversion goes on.
- **WEBP.** It is written lossy at the quality of the preset, or of `--quality`, with transparency kept. An animated GIF converted to WEBP stays animated: every frame, its timing and its loop count. A GIF with no loop count plays once.
- **Gaps in sound.** When sound is re-encoded and a gap of 100 ms or more is left in its timestamps, as when a stretch is cut from an MKV, Kiln puts silence there so the sound stays in step with the picture. FLAC is included, since its timestamps come from its frame headers. A gap gets at most 10 minutes of silence, and so does one file in all. A packet the decoder refuses is skipped, not filled.

</details>

## Command line

After installing the MSI, open a new terminal to use `kiln`. For the portable
ZIP, open PowerShell in the extracted folder and use `.\kiln.exe` in place of
`kiln`. Put paths with spaces in quotes.

<details>
<summary><b>Commands, options and exit codes</b></summary>

```text
kiln convert INPUT FORMAT [-o DIR] [-p small|high|best] [-q QUALITY] [--size N] [--fps N]
             [--audio-kbps N] [--dpi N] [--ffmpeg PATH] [--pandoc PATH] [--libreoffice PATH] [--calibre PATH]
kiln tool TOOL INPUTS... [-o DIR] [--max-size SIZE] [--long-side PX] [--remove-location]
             [--ffmpeg PATH] [--pandoc PATH] [--libreoffice PATH] [--calibre PATH]
kiln formats FILE
kiln suggest FILE... [--ffmpeg PATH] [--pandoc PATH] [--libreoffice PATH] [--calibre PATH]
```

`kiln convert` and `kiln tool` write next to the input, or into `-o DIR`,
as soon as they finish. A folder they can't write in fails the job at once, as
in `Kiln can't save in D:\Photos.`

`kiln tool` takes `smaller`, `resize`, `remove-location`, `remove-edges`,
`remove-quiet-ends`, `cut-in-half`, `save-each-page` and `merge`, and the
older `compress`, `crop`, `trim` and `split`. `--max-size` takes sizes such as
`10MB` or `500KB`.

`kiln` exits with 0 on success, 2 when the request can't be done (an unknown
format, or an unsupported pair or tool), and 1 when a conversion fails.

`kiln suggest` prints each file's suggestion and its reason. It adds an
`(all)` line for a tool when one applies, even to a single file, and, for
several files, one for a conversion they share, when there is one. Its
output is the same every time. It exits with 2
when a file doesn't exist.

```text
> kiln suggest photo.png sample.mov
photo.png    JPG  A photo. JPG keeps the look at about 4.2 KB.
sample.mov   MP4  Plays on any phone, PC or browser.
```

</details>

### Workflow commands (development build)

```powershell
kiln workflow save "For email" jpg resize=1600 remove-location --pin
kiln workflow list
kiln workflow run "For email" photo.png other.png --out-dir .\Ready
kiln tool smaller one.jpg two.jpg --total-size 20MB --out-dir .\Ready
```

Choose an existing output folder. The workflow commands also accept
`--library DIR` for a separate collection. Use a new name when saving a
variation. File tools use their normal command names, with `resize=1600`
for a pixel limit and `smaller=10MB` for a per-file size limit.

## More

<details>
<summary><b>Logs and recovery</b></summary>

- **Logs.** Kiln writes `kiln.log` in `%LOCALAPPDATA%\Kiln\logs`, a line for each failed conversion and for other things worth knowing later. At 1 MB it becomes `kiln.1.log`, replacing the one before, so the logs take 2 MB at most.
- **Crash files.** A crash writes `crash-<date>-<time>-<process id>.txt` beside the log, with the problem, where it happened, a backtrace, Kiln's version and commit, and the Windows version. The newest 10 are kept.
- **After a crash in the window.** Kiln shows `Kiln ran into a problem and has to close. Your converted files are kept, and Kiln saves them the next time it starts. A report was saved in` the logs folder, and closes. A crash in a conversion fails only that conversion, and leaves a crash file too.
- **Results on their way.** Kiln makes each result on the drive of the file it came from, and keeps it there until it is saved, in a hidden `<drive>\.kiln-held\<your account's id>\<run>` folder that only your account, SYSTEM and administrators can open (on NTFS), so saving next to the original on that drive is a rename. Since results wait on the file's own drive, a full drive fails the job, a FAT32 drive can't hold a result over 4 GB, and an unplugged drive takes its held results with it until it is plugged in again. A file on the system drive, on a network path, or on a drive Kiln can't write to is held in `%LOCALAPPDATA%\Kiln\held` instead. Each run has its own folder, with a note of the folder each original was in. Saving to another drive copies the result, with its progress on the row; cancelling it keeps the held result whole. On a quit Kiln removes the folders it made once they are empty.
- **At the next start.** Results left by a session that crashed, was killed, or ended with a sign-out or shutdown are saved without a question: next to their originals, or in the folder chosen in Settings when they were made, else in `Documents\Kiln results`, never over a file already there. An InfoBar says it once, as `Saved 3 converted files from last time next to their originals.` A result that can't be saved stays for the next start. Another Kiln that is running keeps its own results; this one never touches them.
- **Left-over job folders.** Working folders in `%TEMP%\Kiln` that a crash or a kill left are cleared at start, unless a job is still using them.

</details>

<details>
<summary><b>Known limitations</b></summary>

- Heavy grain or noise can make a video much larger than the estimate. At a similar file size, some H.264 and HEVC encoders lose more fine detail than FFmpeg's x264 and x265 encoders. Choose **Original** when the new format can copy the video without re-encoding. For a strict size limit, use **Make smaller**.

- An animated GIF converted to WebP keeps every frame, its timing and its loop count. Converted to another image format, it keeps only its first frame, as does an APNG converted to any image format. Convert it to video to keep the motion.
- A PDF that needs a password is refused. The PDF tools refuse one with only an owner password, which they would write out with its restrictions gone; its text still converts. A PDF or an SVG nested far deeper than any real one fails its conversion, and so does a PDF whose pages draw themselves, an SVG whose effects are too heavy and an SVG that takes more than a minute to draw. Each says why in one sentence, and Kiln goes on. An SVG that would draw at more than 50 megapixels is drawn smaller, in the same shape.
- HEIC, SVG, camera RAW, Pages, Numbers, Keynote, WordPerfect, Visio and Publisher files are read only.
- PDF to a document other than DOCX, ODT or RTF keeps the text and its paragraphs, not the layout. A scanned PDF has no text to take out, so as DOCX, ODT or RTF its pages come out as pictures.
- Kiln reads DRM-free MOBI files directly. Writing MOBI and reading or writing AZW3 require Calibre. Only DRM-free files convert.
- AAC, M4A, WMA and AC3 need the codecs in Windows. On an N edition without the Media Feature Pack they can't be written, and WMA and AC3 can't be read.
- Remove silence at the ends, Cut in half and Merge on audio still use FFmpeg, and so do Remove black bars, Remove black at the ends, Cut in half and Merge on video.
- When a video is copied, an MP4's first edit is the only one honoured. A file with a cut in the middle of its edit list keeps the cut-out frames. Phone and editor exports have one edit.
- DTS sound can't go into MP4 or MKV without FFmpeg. Kiln copies sound only where the new container holds it, and can't read DTS to re-encode it.
- AC-3 and E-AC-3 sound in an MKV can't go into MP4, MOV or M4V without FFmpeg, and E-AC-3 can't go into MKV either. Kiln can't read either one there to re-encode it. Without FFmpeg, the file's row says so before it is converted.
- A video file cut short says `This video is damaged and can't be read.` where its structure shows the cut. One cut exactly on a block boundary can't be told from a complete one.
- Max size on a video converted through FFmpeg makes a single pass, so it can refuse a size that two passes would fit.
- Camera RAW is decoded by Windows, so a RAW type needs the Raw Image Extension from the Microsoft Store on older Windows builds.
- Make smaller makes a PDF smaller only through its photos and a tidy, so a PDF of text and drawing shrinks little.
- Remove black at the ends cuts only stretches that are both black and silent, and the kept part is re-encoded.
- Office files and documents other than PDF have no tools other than Merge for documents.
- Previews come from Windows' own thumbnails, so a PDF or Office file shows a picture only where a thumbnail handler is installed. Without one, it shows the shell's icon for its type.
- The update check returns "No releases are published yet" until a release is published on [the releases page](https://github.com/chancrisp/kiln/releases).
- The drag-wheel doesn't open for a drag that starts in an app running as administrator, because Windows doesn't pass a normal app that app's input. Drags from File Explorer, the desktop and ordinary apps work.
- The drag-wheel opens for mouse drags only, not for pen or touch.

</details>

Building Kiln, making a release and adding a format are in
[CONTRIBUTING.md](CONTRIBUTING.md).

## Reporting problems

Bug reports and format requests are welcome in
[Issues](https://github.com/chancrisp/kiln/issues).
**Settings > About > Diagnostics > Copy diagnostics** copies Kiln's version,
Windows' version and the end of its log to paste into a report.
[SUPPORT.md](SUPPORT.md) answers the common questions, and
[SECURITY.md](SECURITY.md) says how to report a security problem privately.
Kiln is free; [DONATE.md](DONATE.md) says how to support it.
[DESIGN.md](DESIGN.md) explains how Kiln looks and sounds, and why.
[VISUAL_TESTING.md](VISUAL_TESTING.md) is the checklist to run before a
release.

<div align="center">

<br>

**[Download Kiln](https://github.com/chancrisp/kiln/releases)** · [Privacy](PRIVACY.md) · [Code signing policy](docs/code-signing-policy.md) · [Donate](DONATE.md)

<sub>Built with Rust, Win32, Direct2D and DirectWrite. Made by Chandler Crisp.<br>
Copyright (C) 2026 Chandler Crisp. Kiln is free software under the GNU General Public License, version 3 or later: see <a href="LICENSE">LICENSE</a>. Third-party components keep their own licences: see <a href="THIRD_PARTY_LICENSES">THIRD_PARTY_LICENSES</a> and <a href="THIRD_PARTY_NOTICES.md">THIRD_PARTY_NOTICES.md</a>, which covers the audio libraries, LAME and FFmpeg (LGPL).</sub>

</div>

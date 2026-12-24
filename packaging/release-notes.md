Kiln is a file converter for Windows 10 and 11. Drop files on its window, pick
a format in the side pane, and the new file is saved next to the original.

## What's new

- Setup can now run silently during installation, repair and removal.
- Setup shows the most recent installed version when Windows reports more
  than one. It tells you whether to quit Kiln or wait for another installer.
- **Open release page** makes it clear when Kiln will open GitHub in your
  browser. Cleanup only considers installers with Kiln's release filenames.

## Updating Kiln

If you installed 0.2.1 with **Kiln Setup**, its uninstaller cannot run in
the background. Finish conversions and quit Kiln. In the new Setup, select
**Open Windows Apps** and uninstall Kiln 0.2.1. Return to Setup, select
**Check again**, then **Install Kiln**. Your settings and saved workflows
stay in place.

Standalone MSI installations can update directly. Portable users can
download the new ZIP below.

Moving from 0.1.0 or 0.2.0? Download the installer below, finish your
conversions and quit Kiln. If Kiln is in the system tray, right-click
its icon and choose **Quit Kiln**. Run the installer over your existing
copy. Your settings and workflows stay in place. Setup shows elapsed time
while Windows checks the installer. This can take a few minutes.

## Downloads

SETUP_LINE
- **Kiln-VERSION-x64.msi** installs Kiln for everyone on the PC. It adds a
  Start menu entry, puts `kiln` on PATH and adds Kiln to Open with.
- **Kiln-VERSION-x64-portable.zip** runs from a folder without installing:
  unzip it anywhere and run `kiln-app.exe`.

SIGNED_LINE

- `SHA256SUMS.txt` lists the SHA-256 hashes of the downloads. In the
  download folder, run `Get-FileHash .\Kiln-VERSION-x64.msi -Algorithm SHA256`
  in PowerShell, substituting the file name if needed. If the hash differs
  from the matching line in `SHA256SUMS.txt`, do not run the download.
- `Kiln-VERSION-source.zip` is the source of this release, and
  `Kiln-VERSION-ffmpeg-source.zip` is the source of the FFmpeg build it
  includes.
- `Kiln-VERSION-symbols.zip` holds the programs' symbol files, for reading
  crash reports.

Code signing policy: https://github.com/chancrisp/kiln/blob/main/docs/code-signing-policy.md

## What Kiln does

- **Converts** between 85 formats: photos and camera RAW, sound, video and
  subtitles, documents, office files, spreadsheets and slides, e-books, and
  PDF. A pair no single engine can do runs in two steps through a shared
  format.
- **Make smaller** saves a video, photo or PDF in the same format at or under
  a size you pick, with an estimate before it starts.
- **Tools:** Resize, Remove location data, Remove borders and black bars,
  Remove silence or black at the ends, Cut in half, Save each page as a PDF,
  and Merge.
- **The side pane** shows the selected file's picture, what it is, the
  formats it can become with an estimate, and what happened to it.
- **The drag-wheel**, if you turn it on in Settings, lets you pick a format
  while dragging a file anywhere in Windows.
- **A command line:** `kiln convert photo.png jpg` does the same work from a
  new terminal after MSI installation. For the portable ZIP, open PowerShell
  in the extracted folder and run `.\kiln.exe --help` to get started.
- **Themes:** light, dark, Dracula, Gruvbox, Monokai, Nord, Solarized Dark and
  Solarized Light. Kiln also follows Windows' contrast themes, each monitor's
  scale and Windows' Text size, and works with the keyboard and Narrator.

## What needs a helper app

The MSI and portable ZIP include FFmpeg. Kiln converts photos, sound,
video, subtitles, PDFs, common documents and spreadsheets without extra
software. For example, you can save DOCX and XLSX files as PDFs on a
clean PC.

| Helper app | Needed for |
|---|---|
| [Pandoc](https://pandoc.org/installing.html) | Extra markup formats such as RST and AsciiDoc, and creating PPTX from documents |
| [LibreOffice](https://www.libreoffice.org/download/) | Slides, older Office formats such as DOC, writing XLS, and formats such as Pages and Visio |
| [Calibre](https://calibre-ebook.com/download) | Writing MOBI and reading or writing AZW3 |

A file that needs a helper app says which, with a button such as
**Get Pandoc** that opens its download page. N editions of Windows need the
Media Feature Pack for some sound and video formats.

## Numbers spreadsheets

When you convert a Numbers file to CSV, LibreOffice writes the values as
displayed. Whole-number formatting can round `0.5` to `1` in the CSV.
Choose XLSX if you need the underlying decimals and check them there.

## Video quality

Heavy grain or noise can make video size estimates too low. At similar sizes,
some H.264 and HEVC encodes can lose more detail than FFmpeg's x264 and x265.
Choose **Original** to keep the picture unchanged when the output format can
copy the video. Use **Make smaller** when the file must stay under a limit.

The [README](https://github.com/chancrisp/kiln#readme) lists every format,
the settings and the known limitations.

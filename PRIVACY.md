# Privacy

Kiln converts files on your PC. It has no account, no analytics and no ads.

## What Kiln sends

Kiln is offline unless you ask it to update. It never checks, downloads or installs an update by itself. In Settings > About:

1. **Check for updates** asks GitHub (`api.github.com`) for the latest release of `chancrisp/kiln`: its version, and its installer's name, size and SHA-256.
2. **Get the update**, in a Kiln installed by its installer or MSI, asks you first, then downloads the installer from GitHub (`github.com`, which passes the download to `release-assets.githubusercontent.com` or `objects.githubusercontent.com`). Kiln follows no other address. In a portable copy, or when Kiln can't get a verified installer, **Open release page** opens GitHub in your browser.
3. **Install update** asks you again, then opens the downloaded installer. Kiln sends nothing. Windows may check the file with Microsoft Defender and SmartScreen, as it does for any download, under Microsoft's own terms.

Each request carries what any HTTPS request does, such as your IP address, and the program name and version (`Kiln/0.2.3`). It carries nothing about your files or your PC. GitHub's privacy statement covers these requests: https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement

The Microsoft Store version has no update button; the Store updates it.

**Install with winget**, in Settings > Helper apps, asks you first, then opens a console that runs Windows' `winget`. Winget downloads the helper app from its package source, under winget's own terms; Kiln sends nothing itself.

Kiln itself never sends files, logs or crash reports anywhere. Windows' own error reporting may report a crash of any program to Microsoft, as Windows is set to. When you report a problem, you choose what to copy into it. **Copy diagnostics** puts text on the clipboard and sends nothing; its log lines can name files and folders, so read it before you paste it. It writes your user folder as `%USERPROFILE%`.

The helper apps Kiln can use (FFmpeg, Pandoc, LibreOffice and Calibre) run on your PC, with the files you convert.

## What Kiln keeps on your PC

| What | Where | Removed when Kiln is uninstalled? |
|---|---|---|
| Settings | `%APPDATA%\Kiln\settings.toml` | No |
| Saved workflows and previous versions, including deleted workflows | `%APPDATA%\Kiln\workflows` | No |
| Folder rules you choose to remember, including input and output paths, file type, workflow steps and history preference | `%LOCALAPPDATA%\Kiln\folder-rules.toml` | No |
| Batch history you choose to save, including file paths, file IDs, sizes, times, settings and results | `%LOCALAPPDATA%\Kiln\workflow-history` | No |
| Converted files on their way to their folder, and any Kiln couldn't save yet (it tries again at the next start) | `%LOCALAPPDATA%\Kiln\held`, or a hidden `.kiln-held` folder at the top of the drive the original is on | No |
| The log, `kiln.log` and `kiln.1.log`, 2 MB at most. A line can name a file or folder Kiln couldn't handle. | `%LOCALAPPDATA%\Kiln\logs` | No |
| A crash report, `crash-<date>-<time>-<process id>.txt`, with the error, a backtrace and Kiln's version; the newest 10 are kept | `%LOCALAPPDATA%\Kiln\logs` | No |
| Windows' crash dumps of Kiln, five at most (MSI installs only). A dump is a copy of part of Kiln's memory when it crashed, so it can hold names of files that were open. | `%LOCALAPPDATA%\Kiln\CrashDumps` | No |
| An update's installer you chose to download. The next update check removes unused installers. | `%LOCALAPPDATA%\Kiln\updates` | No |
| Work files during a conversion | `%TEMP%\Kiln` | Removed as each job ends |
| Kiln's start-up entry, its Send to shortcut and its Open with entries | Windows' registry and your Send to folder | Yes, by the MSI's uninstall, for the account that runs it. A portable Kiln's start-up entry goes when the drag-wheel is turned off. |

Uninstalling keeps your settings, logs and results waiting to be saved. Before clearing your data, reconnect any drives you used and open Kiln to retry pending saves. The portable version works after uninstalling. Verify each result in its destination or in `Documents\Kiln results`. Until then, keep `%LOCALAPPDATA%\Kiln\held` and hidden `.kiln-held` folders intact. Never clear a shared drive's entire holding folder.

Once your files are safe, close all copies of Kiln. You can remove your own settings, logs and crash reports from the locations above. Check work folders for files you still need before clearing them.

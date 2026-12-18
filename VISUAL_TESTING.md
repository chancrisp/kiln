# Visual testing

Run this checklist on real Windows before a release, and whenever a change
touches drawing, layout, the tokens or the glyphs. Automated tests pin the
tokens (`crates/kiln-app/tests/snapshots/fluent_tokens.snap`), the contrast of
every pair, the layout grid and the UI Automation tree, but only eyes can judge
the result. [DESIGN.md](DESIGN.md) is what the window should look like.

Check every item in **dark, light and a contrast theme**, at **100%, 125% and
200%** (Settings > System > Display > Scale). With two monitors at different
scales, drag the window between them as well. Set Text size (Settings >
Accessibility > Text size) to 150% once and look at every surface again.

A fresh settings file saves each result next to its original. Use copies of
test files. Run recovery checks with the test build and isolated folders as in
the recovery tests below.

## Window and title bar

- [ ] The window opens with no black, white or empty frame first. Start it ten times, five dark and five light, with and without files listed.
- [ ] On Windows 11 22H2 and later, Mica shows behind the title bar and around the content layer: over a strongly coloured wallpaper the window takes a faint tint of it. With Transparency effects off, on Windows 10 and under a contrast theme the base is solid (`#202020` dark, `#F3F3F3` light, the theme's window colour).
- [ ] The title bar is 48 DIPs: the K and "Kiln" at the left, Help and Settings, then Minimise, Maximise and Close in Segoe Fluent Icons. No second set of caption buttons shows under Kiln's at any scale.
- [ ] Close lights red under the pointer; Minimise and Maximise light softly. Hovering Maximise shows Snap Layouts.
- [ ] Dragging the empty title bar moves the window; a double click maximises and restores. The frame and the top edge resize it, and over the caption buttons only the top few pixels do.
- [ ] Maximised on a monitor whose taskbar hides itself, the taskbar still slides out at the screen's edge.
- [ ] "Kiln" turns secondary when another window is active.
- [ ] Alt+Space opens the window menu.
- [ ] Growing the window fast by a corner, and maximising and restoring, never shows the desktop or an empty edge.
- [ ] Minimised or hidden in the notification area with a file converting, Kiln uses no CPU in Task Manager; restored, the progress moves again at once.

## The empty window

- [ ] The content layer holds the K, "Drop files to convert", "Photos, videos, sound, documents and e-books." and **Add files** in the accent.
- [ ] With a fresh settings file, a "How it works" card sits under them with its three numbered steps and the right-click line, **Add files**, **Make smaller**, **Show in folder** and **Open with** in semibold.
- [ ] **Dismiss** takes the card away for good. Help's **Show first-run help** brings it back.
- [ ] Resize down to the minimum window. The K goes first, then gaps tighten. All three steps and the final right-click line fit, including with 150% text. Dismiss stays clear of step 1.
- [ ] Dragging files over the empty window shows a dashed accent outline inside the layer.
- [ ] **Add files** and Ctrl+O open the themed picker. Check Ctrl+L, Ctrl+F, Up, Back, multi-selection and keyboard focus. Ctrl+V in the main window still adds files copied in File Explorer.
- [ ] Compare the file, folder, New folder and helper program pickers in Light, Dark, Monokai and high contrast. Check that **Browse in Windows** opens the matching system dialog and canceling it preserves the folder and selection in Kiln.
- [ ] Select a long location and a short filter. Check both ends of the selection. Right-click and Shift+F10 should open the themed text menu. Try Delete, Undo, Select all and Esc. **Windows text options…** should open the system menu.
- [ ] In read-only preview details, check that only Copy, Select all and **Windows text options…** appear. In a Delete confirmation, start on Cancel. Tab to the message, Delete and back to Cancel. Reverse with Shift+Tab. From Cancel, verify Enter and Escape both dismiss without deleting.
- [ ] Switch themes with Kiln open. Check the next tooltip against the new theme and verify readable text and focus in high contrast.
- [ ] In **Workflows**, save a two-step pin and reopen Kiln. Check a compatible selection on the drag-wheel. Only final results should appear beside the originals.
- [ ] Move a step up and back. Change the name, then switch workflows or press Esc. Choose **Keep editing** and check the name, pin and steps. Check that moving a split step before another step fails without changing the order.
- [ ] Preview three files with a broken image in the middle. Move the slider, go forward and back, repair the middle file and retry it. Check the count, filename and slider position throughout.
- [ ] Export a batch with a slow file. Check the current name and file count. Cancel and confirm the status stays on stopping until the worker finishes.
- [ ] With test files, choose **Keep subfolders** and **Save batch history on this PC**. Retry a blocked subfolder twice, including after restarting. Check for one batch with the original paths. After a restart, **Undo batch** should count only new results. Cancel the confirmation.
- [ ] In a slow test batch, replace the first saved copy before the second finishes. Check **History and results**. Undo, Copy and Drag must exclude the replacement. Cancel the Undo prompt.
- [ ] Interrupt **Fit selection to size...** after one save. Check the saved count against the destination, then **Retry unfinished**. Verify there is only one copy of each file and the combined bytes fit.
- [ ] In **Manage...**, duplicate a saved workflow, rename the copy and try a name already in use. Cancel **Delete**, then confirm and restore the copy from **Previous versions**. Restore over an edited version with different capitalization and verify there is one saved workflow and the displaced version is recoverable.
- [ ] Open **Folder rules...** with no files selected. Check the empty state, tab order and focus in both dialogs. In a new rule, **Remember on this PC** starts unchecked.
- [ ] Watch two empty test folders. Pause one and add a file to each. Only the active rule should save a copy. Replace that input with a different file under the same name between scans. Expect one more copy. Resume, verify skipped files stay skipped and try **Pause all**. If a folder becomes unavailable, check the stopped message fits and the rule can resume once the folder returns.
- [ ] Remember just one rule and quit Kiln. Reopen **Folder rules...** and check only that rule returns, paused. Cancel **Resume**, then confirm it. Remove the rule, restart and check that it stays gone and its results remain.

## The list

- [ ] Each row has a 40-DIP thumbnail (or the shell's icon for the type), the name in Body and what the file is in Caption, such as `3000 × 2000 photo · 3.2 MB`. No rules between rows.
- [ ] Hover fills a row softly; a selected row has the accent's 10% fill and a 3 × 16 jade pill at its left, and its name in Body Strong. Under a contrast theme it is Highlight with HighlightText, and its words stay readable.
- [ ] A converting row reads `Converting to MP4` over a progress bar with its percentage and **Cancel** at the right. A bar with no percentage runs across and back to the start again; with Animation effects off it stands still in the middle.
- [ ] A finished row has a checkmark, `Saved as name.mp4 · 31 MB → 9.6 MB, 69% smaller` and **Show in folder**.
- [ ] A failed row says what happened in one line, has **Show details**, and **Retry** only where trying again can help. Hovering a line cut short shows it whole.
- [ ] The footer shows the working file count during conversion, **Add files** and **Clear list**. With the pane folded, **Convert…** opens the formats and tools without converting until a format is chosen. With the pane visible, Enter moves focus to its formats.
- [ ] The right-click menu, the Menu key and Shift+F10 open a Fluent menu in the window: **Convert to…**, **Tools…** or **Make smaller**, **Open**, **Cancel**, **Retry**, **Show in folder**, **Copy path**, **Remove from list**. Up, Down, Home, End, Enter and Esc work, and a click off it closes it.
- [ ] Select a photo and a video together. The side pane offers to select the photo or the video. Check both choices from the keyboard.
- [ ] A file in a format that is already the target reads `Already JPG`; one that can't become it reads `Can't become WEBP`.

## The side pane

- [ ] In a window 760 DIPs wide or more, the side pane is beside the list, 320 to 400 DIPs wide as the window widens; narrower, it folds away.
- [ ] One file: its picture, name in Subtitle, what it is, its size and folder, then **Convert to** and one list that fills the rest of the pane: the suggestion first and outlined, the common formats, **Other formats**, then **Tools** (Make smaller first there unless it is the suggestion), each format with what it is for and its estimate. It scrolls with the wheel and the keys, with a divider where it is cut; formats with settings have a gear **Options** button at the row's right edge. At 880×600 the picture goes first, then the facts, and at least three rows stay.
- [ ] Converting: the percentage in Title, a progress bar, `About 40 sec left` and **Cancel**.
- [ ] After a conversion succeeds, check the saved file name, **Show in folder**, **Open** and **Convert again**.
- [ ] Failed: the picture, the name, then a critical InfoBar with what happened, **Retry** where it can help and **Show details** (Remove from list is in the row menu and on Delete).
- [ ] A long file name takes a second line of the title. Facts are 20 DIPs apart with their values in one column. Format codes are in one style (14 DIPs, Semibold, tracked) with what each is for starting in one column. Two files' and three files' pictures stand in the same block, 12 DIPs in from each side.

## A drop and the list of formats

- [ ] A plain drop of files lists them and selects the new ones, with their formats in the side pane; nothing opens over them. A drop of a file already listed selects it. UI Automation says `Added 2 files`, and the footer shows `Added 2 files.` for three seconds before `2 selected`.
- [ ] Without LibreOffice, a PPTX shows PDF as unavailable with **Needs LibreOffice** and offers **Get LibreOffice**. Confirm the keyboard skips the disabled action and the screen reader identifies it as unavailable. DOCX and XLSX still convert to PDF. With LibreOffice installed, check that PPTX to PDF is enabled.
- [ ] A JPG, a PNG and a HEIC selected: only formats all three can become; the PNG row says `1 file is already PNG`, and converting to PNG leaves the PNG alone. A photo and a video selected: `Select one kind to convert` over `Select the photo` and `Select the video`, filling the pane.
- [ ] With the side pane showing, the footer has no Convert button. Narrower than 760 DIPs, with the pane folded, it has **Convert…**, whatever is suggested.
- [ ] With the pane showing, Enter, Ctrl+Enter and the row menu's **Convert to…** and **Tools…** put the keyboard on the pane's list (its first format, or its first tool). With the pane folded, the footer's **Convert…**, the row menu's **Convert to…** and **Tools…**, and Ctrl+Enter open one list, 360 DIPs wide, to the left of the pane, never over it, with each kind's formats under its heading (**Photos**, **Video**, **Sound**), each with what it is for over at most two lines, then the tools with their glyphs (**Remove location data** has a map pin). Its height is a whole number of rows with a scroll indicator showing at rest where it goes on, and **Options for JPG…** (the code of the lit format, else the suggested one, else the first with settings; the row is left out when no format has any) stays at the bottom under a rule and always opens that format's options. Up, Down, Enter, Esc and Left work in it, and the mouse wheel scrolls it. The code column and the words match the side pane's rows.
- [ ] Picking a format converts at once. A held Enter picks nothing until it is pressed again.
- [ ] No ring is ever drawn inside the window.

## The drag-wheel

- [ ] It is off in a fresh settings file. A `settings.toml` that had it on shows, once, `The drag-wheel is now off. You can turn it back on in Settings.` at the top of the window.
- [ ] Turned on in Settings > Drag-wheel, dragging a file anywhere in Windows and tapping Shift opens a ring of formats under the pointer. A drop on a format converts at once and saves next to the original (or in the folder chosen in Settings); a drop on Make smaller brings Kiln forward on its dialog.
- [ ] While it is on, closing the window leaves Kiln in the notification area, and Task Manager lists Kiln under Startup apps. Turned off, the Startup entry goes and closing the window quits.
- [ ] Signed out and in again with it on, Kiln starts in the notification area with no window shown, and the drag-wheel works.
- [ ] The notification area icon's menu reads **Open Kiln**, **Drag-wheel** (checked) and **Quit Kiln**.

## Dialogs

Every dialog fades in and settles over 250 ms (at once with Animation effects off), over a 30% shade, with its action band at the foot.

- [ ] Close a dialog with Esc. Check that Tab and Shift+Tab cycle inside the dialog and focus returns to the control that opened it.
- [ ] **Closing while files convert** asks `Stop converting and close?` with **Keep converting** and **Close**.
- [ ] **Make smaller**: `clip.mp4 · 31 MB. Keeps MP4.`, Max size as radio buttons with the presets for the kind (video 10, 18 and 50 MB; photos 500 KB, 1 and 2 MB; PDF 1, 5 and 10 MB) and **Custom**; a preset at or above the file's size is disabled and says `already smaller`. The estimate card reads `Working out the size…`, then `About 9.6 MB`, what becomes of the picture and where the file goes. A size it can't reach says `Can't get this under 5 MB.` and Make smaller waits. **More options** opens and closes with its chevron.
- [ ] **Resize**: `The long side of the picture.`, 3840, 2560, 1920 and 1280 px and Custom.
- [ ] **A conversion's options**: `Convert to MP4`, the format and the file, what the conversion leaves out, Quality as **Small**, **High** and **Best** radio buttons (video adds **Original (no re-encode)**), the size it would come to as one line (`About 1.1 MB`), and **More options**, whose **Quality** drop-down lists every step: the only place `q5`, `V2` or `kbps` show. The arrow keys move between the radios and pick as they go; Tab treats them as one stop; Narrator reads each as a selection item.
- [ ] **Details**: the helper's lines in Cascadia Mono in a card that scrolls, **Copy** and **Close**.
- [ ] **Help** (F1): `Convert files`, `Shortcuts`, **Show first-run help** and **Close**; in a short window its content scrolls and Tab brings the link into view.
- [ ] Buttons whose words don't fit side by side stand one under another.
- [ ] Under a contrast theme no dialog has a shadow or shade, and each has a full WindowText edge.

## Settings

- [ ] Settings (Ctrl+, or the title bar) is one page of cards under the title bar, with **Back** in the title bar; Esc or Back closes it.
- [ ] Sections in order: Appearance, Saving, Quality, Drag-wheel, Helper apps, About. The page scrolls; a card too narrow for its words puts its control under them.
- [ ] Under **Where new files go**, cancel the folder picker and confirm the previous choice remains. With a folder chosen, check a conversion saves there under a free name. If that folder is unavailable, verify the row identifies the fallback in Documents. If neither destination works, check recovery on restart.
- [ ] **Helper apps**: FFmpeg reads `Included` with **Use another copy…**; LibreOffice, Pandoc and Calibre read `Found` with where, or `Not found` with **Get it** and **Choose…**; a helper chosen by hand has **Reset**.
- [ ] **About**: the version with **Check for updates**, and **Licences and third-party notices** with **Open**, which opens them in Notepad.
- [ ] Tab goes through every control in order, with Back between the last and the first.

## Notifications

- [ ] Installed Kiln: a result saved while another window is in front gives a Windows notification `Saved photo.jpg` over its sizes and folder, with **Show in folder** and **Dismiss**. Several give `Saved 3 files`. Show in folder shows them in their folder.
- [ ] Portable Kiln: the same news comes as a balloon, and a click on it shows the saved results.

## Themes, contrast and motion

- [ ] Kiln follows the Windows app mode as it changes, and Settings > Appearance's Light and Dark override it.
- [ ] Under High Contrast Black and White (Settings > Accessibility > Contrast themes): no Mica, no alpha and no shadows; every control and card has a 1-DIP edge; selection and the drag-wheel's lit segment use the theme's highlight; links use its hyperlink colour. Turning a contrast theme on and off while Kiln runs redraws it at once.
- [ ] With Animation effects off (Settings > Accessibility > Visual effects) nothing moves, and nothing is lost: every state still shows.
- [ ] Text is never pure white on pure black or pure black on pure white outside a contrast theme.

## Keyboard and Narrator

- [ ] Tab reaches every control in the order it is drawn, and the two-tone focus visual shows only for the keyboard.
- [ ] Narrator reads each control's role and name, each Settings card's note on its control, a dialog's text as it opens, and InfoBars and estimates as they change.
- [ ] Accessibility Insights for Windows finds no control without a name and no dialog that isn't a Window.

## Clean PC

On a PC with nothing installed but Kiln (Windows Sandbox or a fresh VM, the portable ZIP):

- [ ] Convert HEIC to JPG with Windows image extensions and again without them, using bundled FFmpeg as the fallback.
- [ ] Video Make smaller, photo Make smaller and Resize, Remove location data, PDF Make smaller.
- [ ] Open a 1080p MP4 larger than 50 MB. In **Make smaller**, select **10 MB**. Check that the estimate shows 720p or the equivalent dimensions. If the estimate reaches the limit, the card and its accessible text should both say `Up to 10 MB`. For a successful conversion, verify that the saved video has at most 10,000,000 bytes and retains the duration and audio. Repeat with **More options > Largest video size > Keep**. If the encoder cannot reach the limit, verify that Kiln explains why and leaves no partial copy.
- [ ] WebM to MP4 with the FFmpeg that comes with Kiln.
- [ ] Convert a DOCX and an XLSX to PDF without LibreOffice. Open each PDF and check the text and page layout.
- [ ] A PPTX without LibreOffice names the missing helper and offers **Get LibreOffice**.

## Video extensions

Use a PC without the extension, with FFmpeg hidden from Kiln (Settings > Helper apps > Use another copy… pointed at a missing file). A debug build run with `KILN_HIDE_HEVC` set stands in for a PC without the HEVC extension.

- [ ] An HEVC MP4 reads `Needs Microsoft's HEVC Video Extensions to re-encode HEVC video.` and keeps its Convert; **Get HEVC extension** in the side pane opens the extension's page in the Microsoft Store.
- [ ] Converting it with nothing changed copies it; a change that re-encodes fails with `Needs Microsoft's HEVC Video Extensions to read HEVC video.` and **Get it**.
- [ ] After the extension is installed, switch back to Kiln: the row says what the file is, without a restart.
- [ ] With FFmpeg available, the same file shows no extension line and converts through FFmpeg.

## Windows' Media Feature Pack

Use an N edition of Windows without the pack, or a debug build run with `KILN_HIDE_MF` set.

- [ ] A WMA or AC3 file reads `Needs Windows' Media Feature Pack, which isn't installed.` with **Get Media Feature Pack**, which opens Settings on Optional features. Check that the full button label fits in the side pane at normal and enlarged text sizes, including in high contrast.
- [ ] After the pack is added, switch back to Kiln: the row lists every format again, without a restart.

## App icon

- [ ] Explorer, the taskbar and Alt+Tab show the K seal at 256 and 48 px and the flat K at 32 and 16 px. The title bar's K is the 16-DIP jade tile.

## Recovery across drives

Use the isolated local and mounted folders in the multi-drive case in
[recovery.rs](crates/kiln-app/tests/recovery.rs). Leave a result for each
drive with a recorded original folder. Put an existing file of the same name
in one destination before launching Kiln.

- [ ] Both results are saved automatically. The existing file is unchanged and the newly saved copy has a free name.
- [ ] One InfoBar announces the recovered count. Tab reaches Dismiss and the keyboard closes the bar.
- [ ] If both the destination and the fallback are unavailable, the result stays in Kiln for a later start. Check that interrupting recovery leaves all undelivered results available at the next start.

## Logs, crashes and recovery

`crates/kiln-app/tests/crash.rs` and `recovery.rs` drive these without looking at them. This is for how they read and look. Use scratch `APPDATA` and `LOCALAPPDATA` as above.

- [ ] **The log.** A failed conversion leaves a line in `%LOCALAPPDATA%\Kiln\logs\kiln.log` with the time, the input, the target and the message.
- [ ] **After a crash** the logs folder has `crash-<date>-<time>-<process>.txt`, and the next start tries to save the remaining results.

## Capture scripts

The maintainer's scripts that take a phase's screenshots and numbers are kept outside the repository. None of them sends mouse or keyboard input: they post messages to Kiln's own windows and capture with PrintWindow.

- `shots.ps1` takes every reachable surface for each theme and scale, with each shot's UI Automation tree.
- `metrics.ps1` measures start-up (the first frame on screen), memory, idle and minimised CPU, and frame pacing.
- `compare.ps1` pairs the shots of two captures by name and highlights what differs.

Test hooks, set in the environment before starting Kiln: `KILN_TEST_CONTRAST=1` (High Contrast Black without changing Windows), `KILN_TEST_TRANSPARENCY=0` (Transparency effects taken as off; debug builds), `KILN_FRAME_LOG=<path>` (a line for each frame), `KILN_TEST_DRIVES` (the drives recovery looks on; debug builds), `KILN_TEST_TYPE_PAGE=1` (every type step and glyph on one page; debug builds) and `KILN_TEST_CONTROLS_PAGE=1` to `6` (the controls kit, one page at a time; debug builds). A scratch `settings.toml` with `theme = 'light'` or `'dark'` sets the theme.

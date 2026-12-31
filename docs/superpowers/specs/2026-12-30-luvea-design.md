# Luvea: design

Date: 2026-12-30
Status: approved by the owner on 2026-12-30

Items marked **[call]** are the author's decisions, not something the owner asked for. They can be changed.

The app was called Zipline up to version 0.1.0.

## Intent

Luvea is a modern alternative to Internet Download Manager (IDM) for Windows. The owner and their friends will use it first, and it will then be shared online for anyone to use. It is a Windows app released only through GitHub. A Linux version may follow later.

The owner asked for:

- the way IDM works, studied and rebuilt
- Rust and GPUI
- a UI that looks like shadcn/ui, in both dark and light themes
- fast, performant and lightweight
- Lucide icons
- UI work that follows the design rules under "UI rules" below

## Goals for the first release (0.1)

1. Download files faster than a browser by using several connections, split dynamically.
2. Never lose progress: survive pauses, dropped networks, crashes and power loss.
3. Catch downloads from Chrome and Edge without copying links by hand, using an optional extension. The app is fully usable without it.
4. Organise downloads with categories, queues, schedules and speed limits.
5. Install in under a minute with no admin rights, and update safely.
6. Meet the performance targets below.

## Non-goals for 0.1

These come later, each with its own design, in this order: Firefox extension, video capture (HLS/DASH and web players), site grabber.

Also out of 0.1: FTP, torrents, download quotas (MB per hour), Kerberos/NTLM login, browser store listings, macOS and Linux, multiple UI languages, importing from IDM.

## Anti-goals

- No accounts, ads, telemetry or paid tier. Luvea only contacts servers the user downloads from, plus GitHub to check for updates.
- No DRM circumvention, ever.
- Never lose a download because Luvea was in the way. If a handoff fails, the browser keeps the download.
- No copying of IDM's name, icons, artwork or code.

## Constraints

- Windows 10 (1809 or later) and Windows 11, x64. **[call]**
- Free and open source under the MIT licence **[call on which licence]**, with releases on GitHub.
- Keep Windows-only code (tray, DPAPI, registry, named pipes, Mark of the Web, sleep and shutdown) in separate modules behind small interfaces, so Linux is possible later. Don't build or test for Linux now. **[call]**
- Built with stable Rust and the MSVC toolchain.
- `gpui-kit` 1.2.0, which brings in GPUI 0.3.0 and `gpui-component`. Pin exact versions because these libraries release often.

## Approaches considered

| | Trade-off |
|---|---|
| **A. One app with its own engine (picked)** | One thing to install and update, with direct calls between UI and engine. Idles heavier than a bare service. |
| B. Background service plus separate UI | Lowest idle memory, and UI crashes can't stop downloads. Two programs to keep in sync. |
| C. UI over aria2 | Quickest. Depends on a separate program and gives less control over dynamic splitting. |

The owner picked A. The engine is its own library with no UI dependency, so B stays possible if idle memory misses its target.

## Structure

One Cargo workspace:

| Part | Kind | Job |
|---|---|---|
| `luvea-engine` | library | Downloads, segments, queues, schedules, limits, storage. No UI code. |
| `luvea-ipc` | library | Message types and named-pipe transport shared by the app and helper. |
| `luvea` | program | GPUI window, tray icon, notifications, settings, updater. Hosts the engine. |
| `luvea-host` | program | Tiny native-messaging helper started by the browser. Passes messages to the app. |
| `extension/` | Manifest V3 extension | One codebase for Chrome and Edge. |

The engine runs on its own Tokio runtime, off the UI thread. The UI sends commands (add, pause, resume, remove, reorder, change settings) and receives events. Progress is sent as coalesced snapshots, at most 10 per second in total, so many fast downloads can't flood the UI. **[call]**

Only one copy of the app runs. A second launch passes its arguments to the first, then exits.

## Download engine

### Starting a download

1. Send a GET for the full range (`Range: bytes=0-`), following redirects. A 206 response with a valid total size means the server supports ranges. The same response becomes the first segment, so no request is wasted.
2. A 200 response means one connection and no resume. The UI says "Can't be resumed" before the user pauses it.
3. Pick the name from `Content-Disposition` (including `filename*`), then the browser's suggestion, then the final URL. Clean it for Windows: illegal characters, reserved names such as `CON`, trailing dots, path separators and over-long names.
4. If the name is taken, add ` (1)`, ` (2)` and so on.

Luvea requests `Accept-Encoding: identity`, since byte positions must refer to the real file.

### Dynamic segmentation

- Default 8 connections per download, adjustable from 1 to 32. **[call]**
- Connections are added gradually, not all at once.
- When a connection is free, find the segment with the most bytes left and split it at the midpoint of what remains. The free connection takes the second half. The original connection stops at the new boundary.
- Don't split below 1 MiB remaining. **[call]**
- Reuse open connections. Use HTTP/1.1 for segments, so each is a separate TCP connection; HTTP/2 would put them all on one.
- If the server refuses extra connections (403, 429, 503, resets), keep the ones that work, lower the limit for that download and honour `Retry-After`.
- Validate every range response: status 206, matching `Content-Range` start and matching total. A server that ignores the range must never corrupt the file.

### Writing to disk

- Segments write straight to their final position in one `name.ext.luvea` file next to the destination. There is no merge step, unlike IDM's final assembly.
- Check free space first, then create a sparse file at full length. Sparse files don't reserve space, so the disk can still fill up. That pauses the download with its progress kept, and it can resume once space is freed. **[call]**
- On drives without sparse files (FAT32, exFAT), write normally. Refuse files over 4 GB on FAT32 before starting. Skip the Mark of the Web where the drive can't store it.
- On completion: verify that every byte range is present, flush, rename, then set the Mark of the Web (`Zone.Identifier`) so SmartScreen and antivirus treat it like a browser download.

### Resume and recovery

- State lives in SQLite in `%LOCALAPPDATA%\Luvea`.
- Checkpoint once per second per active download, and on pause and exit. **[call]** Flush file data before recording it as saved, so a crash can only cause re-downloading, never a gap.
- Resume with `If-Range`, using a strong ETag, or `Last-Modified` when there is none. If the file changed on the server, stop and ask whether to restart. Never mix two versions.
- With neither validator, compare the total size, then re-download the last 64 KiB before each resume point and compare it with what is on disk. Any difference is treated as a changed file. This can't catch every same-size change, so the details panel says the server gives no way to confirm the file is unchanged. **[call]**
- Temporary failures (timeouts, resets, 5xx, DNS) retry with growing delays, up to 10 attempts without progress. **[call]** Losing the network pauses retries until it returns.
- Permanent failures (404, 410, access denied) stop at once with a plain explanation.
- On relaunch after a crash or reboot, downloads that were active resume by themselves.
- **Refresh link:** when a link has expired (403, 410), the user can paste a new URL, or open the original page and click the download again. If the size and any validator match, progress is kept.

### Limits, proxies and logins

- Speed limits: one global and one optional per download, shared fairly between connections.
- Proxy: Windows system proxy by default, or none, or manual HTTP/SOCKS5.
- HTTP Basic login is prompted for when needed. Passwords and captured cookies are encrypted with Windows DPAPI. Cookies are deleted when the download completes or is removed.
- TLS certificate errors fail the download. There is no "ignore" option.

## Queues and scheduler

- A download is either started now or added to a queue. There is one "Main" queue, and users can add more.
- Every queue has Start and Stop buttons. A queue without a start time runs only when the user presses Start, then keeps running until it is empty or stopped. A scheduled queue starts by itself. Items added to a running queue join it. **[call]**
- Stopping a queue, by button or stop time, pauses its active downloads and keeps their progress. The finish action runs only when a queue empties, not when it is stopped. **[call]**
- Each queue has: an order, a number of simultaneous downloads (default 3) **[call]**, an optional start time, stop time and days of the week, and an action when finished (nothing, sleep, shut down).
- "Start now" downloads run immediately and don't count towards queue limits.
- A failed item moves to the end of its queue. After three failed turns it is marked failed, so the queue can finish. Failures that waiting can't fix, such as an expired link or a full disk, count as failed at once. An item the user paused keeps the queue from finishing.
- "Pause all" stops running queues too, and "Resume all" starts those again.
- A start missed by more than an hour is skipped when the queue has no stop time.
- Before sleeping or shutting down, Luvea waits for every other download, then counts down 60 seconds in a dialog that can cancel it. Other programs are never forced to close.
- Sleep and shutdown show a 60-second cancellable countdown and never force other programs to close.
- Schedules run only while Luvea is running, including in the tray. "Start with Windows" is offered when the first schedule is created. If the PC was asleep at the start time, the queue starts on wake if still inside its window.

## Categories

Compressed, Documents, Music, Programs, Video and Other. Each has file extensions and a folder under `Downloads`. Users can edit, add and remove them, except Other. The category is chosen by extension and can be changed when adding. Changing it later does not move a finished file. **[call]**

## Browser integration

### Flow

1. The extension sees a new download through the `chrome.downloads` API.
2. It checks the rules: enabled, not an excluded site, meets the minimum size (default 1 MB, unknown sizes allowed) **[call]**, and not a `blob:` or `data:` URL.
3. It pauses the browser download and sends the final URL, referrer, suggested name, size, user agent and cookies for that URL to `luvea-host`.
4. The helper passes this to Luvea through a named pipe, starting Luvea if needed.
5. Luvea tests the link with those details, and replies in two stages:
   - **Link works:** the browser copy stays paused while the user decides in the Add dialog. This has no time limit.
   - **Accepted:** the user confirmed, or the dialog is turned off. The extension cancels and removes the browser copy.
   - **Returned:** the link test failed, or the user chose "Use browser instead". The extension resumes the browser download.
   - **Dropped:** the user pressed Cancel, meaning they don't want the file. The extension cancels the browser copy. **[call]**
6. If there is no "link works" reply in 15 seconds, which includes starting Luvea, the extension resumes the browser download and Luvea withdraws, so the file never downloads twice. The same happens if the connection to Luvea is lost before acceptance. **[call]**

If the browser finishes a small file before it can be paused, the extension leaves it alone.

The link test handles downloads that came from a form submission or a one-time link. Chrome's download API doesn't expose the form data, so Luvea can't repeat such a request. The test must show a file with the same size, or the same type when the size is unknown. A web page returned instead of the expected file counts as a failure.

### Other features

- Right-click a link: "Download with Luvea".
- Right-click a page: "Download all links", which opens a list in Luvea to filter and tick.
- Hold Alt while clicking to keep a download in the browser. **[call]**
- The popup shows connection status, an on/off switch and "Exclude this site". It uses the same colours, type and icons as the app.
- Incognito windows are off unless the user allows the extension there in the browser. Those downloads leave no history entry after they finish.

### Installing the extension

- The installer puts the extension in a folder beside the app. The user turns on developer mode in the browser and loads that folder once. Settings has a short illustrated guide with buttons to copy the folder path and the browser's extensions-page address.
- Updating Luvea updates that folder. When the versions differ, the extension reloads itself.
- Luvea shows whether the extension is connected.
- **Without the extension:** paste a link, drag one into the window, or turn on "Watch the clipboard for download links", which is off by default. It only reacts to links ending in a file type from the categories. **[call]**

### Security

- The helper only accepts Luvea's own extension IDs. A fixed key in the extension's manifest gives it the same ID in Chrome and Edge. The pipe is limited to the current Windows user.
- All incoming messages are untrusted: size limits, only `http` and `https`, and names cleaned again by the engine. The extension can't choose a folder or open a file.
- By default a captured download shows the Add dialog. The user can turn this off to start immediately.
- The extension needs access to all sites to read cookies for the download. The README and setup guide must explain this plainly.

## Interface

Based on `gpui-component` defaults, which follow shadcn: neutral greys, thin borders, small radius, restrained shadows and one accent colour. All icons are Lucide, bundled as SVG. Theme choices are Light, Dark and System (default).

```
+------------------------------------------------------------------------------+
| Luvea                 [ Search downloads       ]                   _  []  X |
+----------------+-------------------------------------------------------------+
| [+ Add]        |  [Resume] [Pause] [Remove]        Limit: Off v    [Settings] |
|                +-------------------------------------------------------------+
| All         24 |  Name              Size     Progress        Speed     Left   |
| Active       2 |  ubuntu.iso        5.8 GB   ######---- 62%  84 MB/s   26s    |
| Finished    19 |  course.zip        1.2 GB   ##-------- 18%  12 MB/s   1m 22s |
| Failed       1 |  report.pdf        4.1 MB   Finished                         |
|                |  setup.exe         96 MB    Link expired   [Refresh link]    |
| Categories     |                                                             |
| Compressed   6 |                                                             |
| Documents    9 +-------------------------------------------------------------+
| Music        2 |  ubuntu.iso                                     8 connections|
| Programs     4 |  [####-- | ###--- | #####- | ##---- | …   segment map]      |
| Video        3 |  Speed graph    Save to: Downloads\Programs    Resumable    |
|                |                                                             |
| Queues         |                                                             |
| Main         2 |                                                             |
+----------------+-------------------------------------------------------------+
| 2 active   96 MB/s total                                                     |
+------------------------------------------------------------------------------+
```

- **List:** virtualised, with sortable columns of fixed width and multi-select. The right-click menu has open, open folder, pause, resume, copy link, refresh link, move to queue, limit speed, remove from list and delete file.
- **Details panel:** opens on selection and can be closed. Shows the live segment map, speed graph, link, folder and errors.
- **Add dialog:** one or more links, name, category, folder, and "Start now" or "Add to queue". A valid link on the clipboard is filled in.
- **Remove from list:** takes the entry out at once and shows "Removed from list. Undo". The file stays. An unfinished download asks first, because its partial data is deleted.
- **Delete file:** a separate action that names the file or the count, asks first, and moves it to the Recycle Bin.
- **Duplicate link:** offers to show the existing one, download again or cancel.
- **Settings:** General, Downloads, Categories, Queues, Browser, Network and About.
- **First run:** two steps: choose the folder, then optionally set up the browser extension. Both can be skipped.
- **Tray:** closing the window keeps Luvea running, explained once by a notification. The menu has open, pause all, resume all, limit speed and quit. Quit saves progress first.
- **Notifications:** finished and failed, using Windows notifications, with open and open folder.
- **Keyboard and accessibility:** every action works by keyboard, focus is visible, status is never shown by colour alone, and both themes meet WCAG AA contrast.
- **Empty and error states:** each says what happened and offers the next step.

### UI rules

These rules are the standard for all UI work. They were drawn from web design guidance, so they are already translated for GPUI:

- **Layout:** group with space before lines, with the gap between groups at least twice the gap inside one. "Add" is the only filled button in the main view; Resume, Pause and Remove are outlined and appear only when they apply. Settings sits at the foot of the sidebar. The name column shrinks first and shortens with an ellipsis; the full name is in a tooltip and the details panel. Icons, sizes and speeds never shrink. Minimum window is 720 × 480, and below about 960 wide the sidebar collapses to icons with tooltips. **[call]**
- **Type:** Geist, bundled with the app (Open Font License). 14px for the interface, 13px for captions, never below 12px. Weights 400, 500 and 600 only. Tabular numbers for size, speed, percentage and time left, so columns don't jitter.
- **Colour:** one neutral ramp, one accent and only the status colours in use, always through named theme tokens. One colour has one meaning. Statuses are soft pills with a Lucide icon and text: green finished, red failed, amber needs attention, grey paused or queued.
- **Surfaces:** nested corners use inner radius plus padding. Borders mark structure and shadows mark floating layers.
- **Icons:** Lucide only, 16px beside text, coloured by the current text colour. Stroke is 1.5px rendered beside regular text and 2px beside medium or semibold.
- **Motion:** rows, tabs, hovers and the right-click menu change instantly. Dialogs enter in 350ms and leave in 150ms, both easing out. Progress moves without bounce. GPUI 0.3 can only scale SVGs, so buttons show a pressed colour. Follow the Windows "Animation effects" setting. Switching theme is instant.
- **Words:** sentence case, buttons start with a verb, and settings describe what happens when on. Errors say what happened and how to fix it. No "Are you sure?" and no bare "OK". An action keeps one name everywhere.
- **Access:** controls are at least 24 × 24px, aiming for 32px here because the list is dense. Tab moves between areas and arrows within them, Escape closes, and focus returns to where it started. Reordering a queue also works with buttons. Notifications inside the app with an action or error stay until dismissed.

**Theme fixes needed.** The stock `gpui-component` theme misses its contrast targets in these measured pairs. Luvea ships its own light and dark theme files that correct them and still look like shadcn:

| Pair | Light | Dark | Needs |
|---|---|---|---|
| Danger button text | 3.61 | 1.75 | 4.5 |
| Success text on its fill | 2.18 | 1.89 | 4.5 |
| Muted text on muted background | 4.35 | 6.00 | 4.5 |
| Focus ring on background | 2.52 | 4.18 | 3 |

Input borders stay as light as shadcn's, below the 3:1 target, because the owner prefers that look. The focus ring still meets it.

**Checking:** each finished screen is captured in both themes at minimum, default and wide sizes and at 100% and 200% Windows scaling, then checked against these rules. An automated test measures the text, progress and focus pairs in both themes.

Closing the window destroys it and frees its graphics memory. The app must keep running without a window (GPUI's explicit quit mode).

## Performance targets

Measured on a release build on the owner's PC (i5-12400, 16 GB). **[call on all numbers]**

| Measure | Target |
|---|---|
| Installer size | under 25 MB |
| Launch to usable window | under 1 second |
| Memory, window closed and idle | under 60 MB |
| Memory, window open with 1,000 entries | under 200 MB |
| CPU when idle | about 0% (no polling redraws) |
| Speed from a local test server | at least 2 Gbit/s, using under one CPU core |
| Scrolling 10,000 entries | 60 frames per second or better |

These are goals to test, not facts. Measure an empty GPUI window early. If a memory target can't be met, report the real number to the owner before changing the structure.

## Installing and updating

- Per-user installer that needs no admin rights. It adds shortcuts, the uninstaller and the browser helper's registry entries for Chrome and Edge.
- Uninstall removes all of those and asks whether to delete history and settings. It never deletes downloaded files.
- Luvea checks GitHub Releases once a day, which can be turned off. It shows what's new and installs only when the user agrees. Update files must carry a valid signature from the project's own key, checked against a public key built into the app.
  - The notice is one line, "Update available", at the foot of the sidebar. There is no popup and no Windows notification.
  - The signature covers `SHA256SUMS.txt`, which lists each installer by name and hash. Names hold the version, so an old signed list can't pass for a new release.
  - Luvea downloads the installer into memory, checks it, writes it and runs it silently. The installer closes Luvea, replaces it and opens it again.
  - A copy that wasn't installed by the installer only links to the download page.
  - Making releases and looking after the key: [releasing.md](../../releasing.md).
- The first builds have no Windows code-signing certificate, so SmartScreen may warn. The README says so. SignPath Foundation offers free signing to open-source projects at its discretion, but requires an existing release, so apply after 0.1. **[call]**
- There are no browser store listings. The extension ships with the app as described above.

## Privacy

Everything stays on the PC. Logs are local, rotated, and leave out cookies, passwords and the query part of URLs. There is no automatic crash reporting.

## Testing

- **Engine:** unit tests for splitting, naming and scheduling. Property tests check that random splits, failures and resumes always produce a complete file with no gaps.
- **Fault server:** a local test server that drops connections, ignores ranges, lies about size, changes the file midway, throttles, limits connections and expires links. Every completed test download is compared by SHA-256.
- **Crash test:** kill the process at random moments, relaunch, and compare the final file.
- **Extension:** automated tests for the rules and handoff, including app missing, slow reply and form downloads. A manual checklist covers real Chrome and Edge.
- **UI:** view-model tests, plus screenshots of each screen in both themes.
- **Performance:** a repeatable script for the targets above.

## Build order

Each step is usable or testable alone, with a commit for each meaningful change.

1. Engine with a small command-line test program.
2. App: list, add, details, tray, themes and settings.
3. Queues, scheduler, categories and limits.
4. Browser extension and helper.
5. Installer, updater, README and release 0.1.

## Left to the builder

HTTP library, SQLite library, tray library, installer tool, exact database layout, internal module boundaries, exact spacing, and the accent colour (start with shadcn's neutral default).

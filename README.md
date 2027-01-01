<p align="center"><img src="assets/icon.png" width="120" alt="Files logo"></p>

<h1 align="center">Files</h1>

<p align="center">Formerly Explorateur (anciennement Explorateur).</p>

<p align="center"><a href="https://github.com/Desarrh/files/releases/latest/download/Files.exe"><b>⬇ Télécharger Files.exe / Download</b></a></p>

<p align="center">Part of <a href="https://github.com/Desarrh/copper">Copper</a>, a set of small Windows apps · <a href="https://github.com/Desarrh/copper/blob/main/docs/explorateur.md">Files page with screenshots</a></p>

<p align="center"><img src="docs/capture.png" width="800" alt="Files"><br><sub>Wallpaper: David Revoy, CC BY 4.0, peppercarrot.com</sub></p>

<p align="center">A fast, lightweight file explorer for Windows, written in Rust.<br>
Built for working alongside AI coding agents: files that change on disk show up <b>live</b>, without reloading the view.</p>

> The interface is available in **English** and **French** (code comments are in French). See [Languages](#languages).

## Download

1. Grab `files-vX.Y.Z-windows-x64.zip` from the [latest release](https://github.com/Desarrh/files/releases/latest).
2. Unzip it anywhere and run `Files.exe`. No installer, no admin rights, no runtime to install.
3. Windows SmartScreen may warn you the first time (the exe is not code-signed): *More info → Run anyway*.

The app checks GitHub for new releases once a day and shows an **Install** button in the status bar
when one is available: it downloads the new version, swaps the exe and restarts. You can turn this off in the `⋯` menu.

## Why

Windows Explorer gets painfully slow when a tool rewrites files in a folder you are looking at
(an AI agent, a build, a sync client): it re-enumerates the whole folder, reloads icons and shell
extensions on every burst of changes. Files patches the list in place instead, and draws its UI
on the CPU so it stays light.

## Performance

All numbers measured on the author's machine (Windows 11, NVMe SSD, 5120×1440 display), release build.

| | |
|---|---|
| Executable | ~21 MB, single file |
| Memory, normal use | **~40–45 MB** (30 MB private in the headless 10,000-file benchmark) |
| Show a 10,000-file folder | ~40–60 ms to the first full frame, 2–4 ms per frame afterwards |
| Memory with the global search index (~2 M files) | ~160 MB right after the first scan (~80 MB of index) — can be turned off |
| Open `C:\Windows\System32` (5,944 entries) | ~8 ms |
| Global search over 1.97 M file names | **~5 ms per keystroke** |
| Full index build (all fixed drives, 1.97 M entries) | 27–37 s, in the background, saved to disk |

**Folder sizes** (warm disk cache on both sides, same totals):

| Folder | Naive scan (single thread, `read_dir` + `metadata`) | Files |
|---|---|---|
| User profile (319 GB) | 25.6 s | **4.0 s** |
| `C:\Program Files` | 249 ms | **71 ms** |
| `C:\Windows\System32` | 127 ms | **36 ms** |

### How it stays fast and small

- **CPU rendering, no GPU context.** Like lightweight Linux file managers (PCManFM, Thunar), the UI is
  rasterized on the CPU ([egui](https://github.com/emilk/egui) + a tiled software renderer) and presented
  through GDI with [softbuffer](https://github.com/rust-windowing/softbuffer). Creating an OpenGL/DirectX
  context alone costs ~150 MB of driver memory; dropping it took the app from ~160 MB to ~40 MB.
- **Virtualized lists**: only the visible rows are laid out and drawn, whatever the folder size.
- **Live updates without reloading**: [notify](https://github.com/notify-rs/notify) (ReadDirectoryChangesW)
  events are coalesced per frame and patched into the list. Atomic writes (temp file + rename, what agents
  and editors do) don't flicker. Changed files are highlighted for a few seconds.
- **Folder sizes, WizTree-style without admin**: parallel work-stealing traversal (rayon), directories read
  in large batches with `FindFirstFileExW(FIND_FIRST_EX_LARGE_FETCH, FindExInfoBasic)` so sizes come with the
  enumeration, and every sub-folder size is cached so entering an already scanned folder is instant.
  (WizTree is even faster by reading the NTFS MFT directly, which requires admin.)
- **Global search, Everything-style without a service**: all file names of fixed drives in one compact
  lowercase arena (~40 bytes per file), searched with a single `memmem` pass; the real file-name case is
  read back only for the handful of results shown. (Everything stays live by reading the NTFS USN journal
  from an admin service; here the index is rebuilt every 6 hours, or when you use it and it is over 10 minutes old, at background priority, and the *Recent* tab
  covers the gap live. Never indexed: `Windows`, `WinSxS`, `.git`, `$Recycle.Bin`, `System Volume Information`
  and build folders such as `target`, `node_modules`, `obj`; removable and network drives are skipped.)
- **Thumbnails** are decoded on 2–4 worker threads: almost every image format (PNG, JPEG, WebP, AVIF, TIFF,
  SVG, PSD, HEIC/RAW through WIC…) with an on-disk QOI cache so the second visit is instant; videos / PDF /
  Office / album art through the Windows thumbnail provider (`IShellItemImageFactory`), like Explorer.
- **Only the Segoe UI fonts that are needed** are loaded: vector icons instead of the 13 MB emoji font.
- **Everything slow runs off the UI thread**: directory listings, file contents, copies/moves, git, zip,
  thumbnails, search, drive free space. The UI thread only does the occasional single-file check
  (does this path exist, is it a folder) after a user action or a change event.

## Features

**Browsing**
- Tabs, back/forward/up, clickable breadcrumb (or type a path), quick access, pinned folders, drives with free space
- **Expand folders in place** in the detailed list: click the arrow, or <kbd>→</kbd> / <kbd>←</kbd>. Expanded folders stay live
- **Tabs, several windows, or both** (`⋯` menu → *Open in*): <kbd>Ctrl</kbd>+<kbd>N</kbd> opens a window, drag files from one to the other,
  right-click a tab (or drag it out) to give it its own window. Without tabs, each folder you open gets a window. All windows
  share one process, one index and the same settings
- <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> reopens a closed tab; <kbd>Ctrl</kbd>+wheel changes the thumbnail size
- Detailed list (natural sort, date, type, size) or thumbnail grid; a folder's date is that of the newest item inside it (computed in the background); sorting by date mixes files and folders, newest first in Downloads; each folder remembers its sort and its view (list or grid; can be turned off); preview pane (image, video frame, text/code)
- <kbd>Space</kbd>: quick look in Lecteur universel when it is installed (toggle in the `⋯` menu), otherwise the
  built-in full-screen preview, arrow keys to flip through files
- Dual pane (<kbd>F3</kbd>), <kbd>F6</kbd> / <kbd>Shift</kbd>+<kbd>F6</kbd> copy / move to the other pane
- Go to (<kbd>Ctrl</kbd>+<kbd>P</kbd>): fuzzy search over your frequent/recent folders **and every file on your drives**
- Fuzzy filter in the current folder (with history autocomplete), or recursive search that respects `.gitignore`
- **Search filters**, in the folder filter, the recursive search and <kbd>Ctrl</kbd>+<kbd>P</kbd>, mixed freely with text:
  `type:image` (also `folder`, `video`, `audio`, `document`, `archive`, `code`, `app`), `ext:png,jpg`, `size:>10mb`
  (`<500kb`, `1gb..5gb`), `dm:7d` (modified in the last 7 days; `24h`, `today`, `2026-12`, `<2026-01-01`, `>30d` for older),
  and wildcards on the whole name: `report*.pdf`, `img_????.png`. The matching part of each name is colored
- Address bar autocomplete (sub-folders and frequent folders); command palette <kbd>Ctrl</kbd>+<kbd>K</kbd> with every action
- **Recent files everywhere**: a *Recent* tab listing the 300 files modified last on all your fixed drives
  (exports, captures, downloads), live. Skips AppData, ProgramData, Program Files, Steam libraries, temp, hidden
  and build folders, and `.log` / `.tmp` / `.part` files. Only there while "Recherche dans tous les disques" is on.
- **Disk-space map** (<kbd>Ctrl</kbd>+<kbd>3</kbd>), WizTree-style: the folder as nested rectangles sized by what they take,
  colored by type; click to dive in, right-click to open, show or send to the recycle bin
- **Color labels**: right-click → *Color* to tint a file or folder (8 colors readable in both themes); the icon takes it too, Windows icons included; the color
  follows the item when it is renamed or moved from the app
- **Your own sidebar**: remove any quick-access entry (defaults included), add folders by right-click or by dragging
  them onto the section title, reorder by dragging, restore the defaults; pinned folders live in **named,
  collapsible groups** ("Dev", "Game design"…) and can be dragged from one group to another
- File icons: the app's vector icons, or the **Windows icons** (loaded in the background, cached per type)
- Type-ahead, hidden files toggle, cream light theme / navy dark theme
- **Appearance** (gear button or <kbd>Ctrl</kbd>+<kbd>K</kbd>): your Windows wallpaper, blurred, behind two glass panes
  (sidebar and main area) by default; or any image, a folder as a slideshow, Windows Spotlight or a plain color,
  with blur, dimming, glass and accent settings. The Dev view can have its own background. *Set as background* on
  any selected image (right-click, preview pane or <kbd>Ctrl</kbd>+<kbd>K</kbd>). The background is prepared on a
  thread, cached, and costs nothing at rest; scrolling a 5,000-item list stays at ~5 ms per frame

**File operations**
- Copy / cut / paste compatible with Windows Explorer's clipboard, drag & drop in, **out to the desktop, Discord, browsers…**
- Right-click menu with the actions you look for at a glance: rename in the accent color, delete in red
- Rename (<kbd>F2</kbd>, extension preserved), **batch rename** (pattern `{nom} {n:3} {ext} {date}`, find/replace, regex, conflict preview)
- **Paste an image or text** from the clipboard: it becomes a `.png` or `.txt` file in the folder (vault secrets are refused)
- Progress of a copy on the taskbar button, even when the window is minimized
- **Same name already there?** One question for the whole copy: keep both, replace (folders are merged, the old files go to the
  Recycle Bin) or skip
- Speed and time left of a copy, and *Eject* in the right-click menu of a USB drive
- **Undo** (<kbd>Ctrl</kbd>+<kbd>Z</kbd>, last 100 steps) and **redo** (<kbd>Ctrl</kbd>+<kbd>Y</kbd>) for copy, move, rename and batch rename, new folder or file,
  recycle bin, zip, unzip, conversions
- **File in use?** When something can't be copied, moved, renamed or deleted because another program has it open, Files
  names that program and offers to try again (only what is left). It never closes a program
- Background queue with progress and cancel; zip / unzip (safe paths only, size checked against free space, dates and the
  "downloaded from the internet" mark kept)
- **Nothing half-done**: a large file keeps a `.partiel` ending until its last byte, moving to another drive only deletes what
  was copied and has not changed since, one refused file does not stop the others, and closing the window during a copy asks first
- Drag and drop follows Windows' rule: moved on the same drive, copied to another drive;
  hold <kbd>Shift</kbd> to move, <kbd>Ctrl</kbd> to copy
- Full native Windows context menu (7-Zip, Git, "Send to"…) with <kbd>Shift</kbd>+right-click
- Open with, properties, terminal here, VS Code, **"Open Claude Code here"** (opens a new session in the Claude desktop app)

**Dev view** (switch with the Bureau / Dev toggle)
- Git changes with +/− line counts, checkboxes to pick what goes into the commit, diff of the selected file
- Commit (<kbd>Ctrl</kbd>+<kbd>Enter</kbd>), push, restore a file
- **Comment a diff and send it back to your agent**: click a line (or drag over several), type, then *Copy as request* or *Open
  Claude Code here*: file, lines and code are included, you only press send
- **Git worktrees** in the sidebar, with their branch and number of changes, updated live
- Live activity feed (last 300 changes): every file created / modified / deleted, files ignored by the root
  `.gitignore` hidden (nested `.gitignore` files are not read)
- **Agent passes**: changes made in a row (by an AI agent, a build…) are grouped into passes (20 s of silence
  closes one); see the combined diff of a pass, **undo the whole pass** (files back to the exact bytes they had
  before it) and redo it, even after Files was closed. Recorded only in a git repo, while the Dev view is open. Uses git snapshots through a
  temporary index: your index, branch and history are never touched, but `.git/objects` gets unreferenced objects
  (up to 5,000 files / 256 MB for the first snapshot; `git gc` removes them). Files over 64 MB are not restored.

**Folder sync between PCs** (`⋯` menu → *Turn on folder sync between PCs*)
- Keeps any folder in sync between your PCs, a teammate's PC and an always-on NAS, end-to-end encrypted, through
  direct connections or relays when the routers are in the way. Driven by [Syncthing](https://syncthing.net), which
  the app downloads once from its official GitHub releases (SHA-256 checked) and runs hidden, starts with Windows,
  restarts after a crash and updates itself: there is nothing to relaunch by hand.
- Right-click a folder → *Sync this folder*. Invite anyone with a code valid for 24 hours; you then accept
  or refuse their request, and can remove a device's access at any time. Add a NAS by its Syncthing device ID.
- **Previous versions are kept for a year** (staggered: every 30 s for the first hour, hourly for a day, daily for
  a month, weekly after that). **Rewind a folder**: a slider shows which files would go back to how they were at
  a given time, then restores them (the current version is kept too).
- **Conflicts are never overwritten**: both versions are kept and shown side by side; keep one (the other goes
  to the recycle bin) or both.
- **Git repositories**: on a folder that is a Git repo, the app lists what Git ignores (logs, test results, data)
  with sizes and lets you pick; only those are synced, never the code, `.git`, dependencies, build folders or
  secrets (`.env`, keys). GitHub keeps the code, the sync keeps the big files: no clash. Invites carry the same rules.
- *Move into sync*: move a folder (e.g. a project's results) into a synced folder and leave a junction
  in its place, so the programs writing there change nothing; merges with what the other PC already sent.
- A discreet message when big files arrive from another PC, and *Download first* on a file still on its way.
- Status badges on every synced file (up to date, syncing, conflict, excluded), the PC that last changed it in the
  preview pane, right-click → *Don't sync* for a sub-folder.
- Without Syncthing (not installed, stopped, crashed) the explorer works as usual. Usage reporting and crash
  reports are turned off. Details: [docs/SYNCHRO-FAISABILITE.md](docs/SYNCHRO-FAISABILITE.md) (French).

**Send via link** (SwissTransfer-style, right-click → *Send via link…*)
- Anyone gets the files with a plain browser while your PC is on, even with the explorer closed: a small built-in
  server (localhost only, no firewall prompt) behind a Cloudflare quick tunnel (no account, `cloudflared` downloaded
  once from its GitHub releases, SHA-256 checked). Links last 24 h by default (7 days, 30 days or no limit), optional
  password, resumable downloads, download counter, QR code, *My shared links* to copy or stop a link.
- The address changes if the PC restarts, and Cloudflare sees the files pass (like SwissTransfer): for confidential
  data, use folder sync. Details: [docs/PARTAGE-FAISABILITE.md](docs/PARTAGE-FAISABILITE.md) (French).
- Android phones join the folder sync by scanning a QR code with Syncthing-Fork (*Devices and access…* window).

**Phone transfer over Wi-Fi** (right-click → *Send to phone…*; right-click an empty spot → *Receive from phone…*)
- A QR code to scan with the phone's camera: the phone downloads the chosen files (a folder comes as a zip made on
  the fly), or sends photos and files to the open folder from a simple web page. No app, no account, no Internet,
  cloud or relay: a small server on this PC's local address only.
- The link holds a random 256-bit token, takes new downloads for 15 minutes (one already started is
  finished) and stops when the window closes. Only the chosen items
  are served (by number, never by path); received names are cleaned and never overwrite a file.
- The first time, Windows asks to allow Files on the network: allow it for private networks. Plain HTTP on the
  home network: avoid it on public Wi-Fi.

**Vault** (sidebar → *Vault*, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd>)
- Private notes (passwords, personal info) and a few files in one encrypted file (`Documents\Coffre.coffre`), easy
  to back up. XChaCha20-Poly1305 with a random master key, wrapped by your password (Argon2id) and, if you turn it
  on, by a Windows Hello key (fingerprint, face or PIN; the key never leaves Windows/TPM).
- Nothing is ever written unencrypted to disk; the vault file is kept out of search, *Recent*, thumbnails and preview.
- Locks itself after 5 minutes of inactivity (adjustable), when the PC locks, and on sleep.
- *Copy* a line or just its value: kept out of clipboard history and cleared after 30 s.
- Change password, export an encrypted copy (password only).

**Windows integration**
- Can become the default file explorer (`⋯` menu): <kbd>Win</kbd>+<kbd>E</kbd> and folders opened from the desktop
  or other apps open here, as a new tab of the running window. Only per-user registry keys, fully reversible.
  *Show in folder* from browsers and other apps (`SHOpenFolderAndSelectItems`) opens the folder here, selects
  the file, highlights it and scrolls to it: the window registers itself with the Windows shell (`IShellWindows`) like an Explorer window. The call
  returns in 20–30 ms when the folder is already shown, ~100 ms when another folder is, ~190 ms when the explorer
  isn't running (measured on Windows 11).
  Not redirected: an app that runs `explorer.exe <path>` (or `explorer /select,…`) itself still gets Windows Explorer.
- **For AI agents**: `Files.exe --api '{"cmd":"state"}'` returns the open folders and selected files as JSON; it can also
  search the index, open a folder or show a file. It can't write, move or delete, and never sees the vault:
  [docs/API.md](docs/API.md)
- Single window: launching it again opens a tab in the existing window (named pipe, < 1 ms, no polling)
- **Duplicate finder** (right-click a folder or a drive, or from the disk space map): same size, then start and end, then
  full SHA-256. Runs in the background at low priority, results appear as they come. Hard links, junctions, online-only
  OneDrive files, vaults and system folders are handled. Copies only ever go to the Recycle Bin, after a last byte-by-byte
  comparison, and one copy is always kept. 300,000 files (3.4 GB): 36–57 s, 81 MB of memory at most
- Web pages (`.html`, `.htm`, `.mht`…) always open in your default browser. Media, images, PDF, Word, Markdown and code open
  in Viewer when it is installed and enabled; everything else opens in its default Windows app
- Pairs with [Lecteur universel](https://github.com/Desarrh/lecteur-universel): double-click media and documents to open them
  there, right-click → *Convertir en…* to convert. The list of formats comes from the viewer itself
  (`--formats`), with a built-in list as fallback for older versions
- Crash log in `%APPDATA%\Files\crash.log`, reported on next launch
- Self-update is on trial: a new version that crashes, or starts twice without showing its window, is replaced by
  the previous one automatically, and is not offered again

Press <kbd>F1</kbd> in the app for all keyboard shortcuts.

## Languages

The whole interface is in **English** and **French**: menus, the command palette (<kbd>Ctrl</kbd>+<kbd>K</kbd>),
keyboard shortcuts help (<kbd>F1</kbd>), dialogs, notifications, file types, sizes and dates, and the download page
that *Send via link* serves to the recipient. By default it follows the Windows display language (French if Windows
is in French, English otherwise). To switch, use `⋯` menu → *Language*, or <kbd>Ctrl</kbd>+<kbd>K</kbd> →
*Language: English* / *Langue : Français*. The change applies right away, with no restart. Keyboard shortcuts are
the same in both languages.

The English was written by hand, using File Explorer's own terms (*Recycle Bin*, *Quick access*, *Properties*…).
Translations live in [`lang/en.txt`](lang/en.txt) (one line per text: `French = English`), compiled into the exe; a
test makes sure every text in the interface has its English version.

## Build from source

Requires Rust 1.95+ (edition 2024) with the MSVC toolchain, on Windows 10/11.

```powershell
git clone https://github.com/Desarrh/files
cd files
cargo build --release        # target\release\Files.exe
cargo test --release         # unit tests
```

`scripts\maj.ps1` builds at low priority and replaces `dist\Files.exe` (the running window keeps the old
version until it closes; `-Relancer` closes it and starts the new one, if it was running).
Benchmarks: `cargo test --release bench_affichage -- --ignored --nocapture`, `bench_taille` and `bench_index`.
Shared code (theme, icons, widgets, image decoders, settings, single instance, self-update) comes from
[socle](https://github.com/Desarrh/socle).

| File | Role |
|---|---|
| `src/main.rs` | winit window, event loop, CPU rendering, drag out, native menu |
| `src/app.rs` | State, tabs, selection, live watching, actions |
| `src/ui.rs` | Interface (virtualized list and grid, panes, menus) |
| `src/extras.rs` | Go-to palette, full-screen preview, batch rename |
| `src/commands.rs` | Command palette (<kbd>Ctrl</kbd>+<kbd>K</kbd>) and shortcut help |
| `src/sizes.rs` | Parallel folder sizes |
| `src/spacemap.rs` | Disk-space map (squarified treemap) |
| `src/index.rs` | Global file-name index (with modification dates and rounded sizes) |
| `src/filtre.rs` | Search filters (`type:` `ext:` `size:` `dm:`, wildcards) |
| `src/api.rs` | JSON interface for AI agents (`--api`) |
| `src/bloque.rs` | Which programs are using a file (Restart Manager) |
| `src/recents.rs` | Recent files on all drives |
| `src/bursts.rs` | Agent passes (grouping, snapshots) |
| `src/thumbs.rs` | Thumbnails (socle decoders + disk cache, Windows thumbnail provider) |
| `src/ops.rs` | File operation queue with undo |
| `src/copie.rs` | Copy, and move between drives (several threads, nothing half-done) |
| `src/corbeille.rs` | Recycle Bin (a temporary folder stands in for it during tests) |
| `src/commentaires.rs` | Comments on a diff, turned into a request for an agent |
| `src/git.rs` | Git worktrees, status, diff, commit, push, pass snapshots |
| `src/places.rs` | Sidebar: custom quick access, pinned groups, color labels |
| `src/sysicons.rs` | Windows icons (background loading, per-type cache) |
| `src/synchro.rs` | Folder sync: Syncthing download, start, local REST API, invites, versions, conflicts |
| `src/synchro_ui.rs` | Folder sync interface (sidebar, menus, windows, badges) |
| `src/partage.rs` | Send by link: links, minimal HTTP server, Cloudflare quick tunnel, background process |
| `src/partage_ui.rs` | Send-by-link windows, QR codes |
| `src/winx.rs` | Windows clipboard, drag out, shell menu, default explorer |
| `src/shellwin.rs` | Shell window registration (*Show in folder* from other apps) |
| `src/fsx.rs` | Directory reading, file types, the one list of noisy folders |
| `src/doublons.rs`, `src/doublons_ui.rs` | Duplicate finder (search, checks before the Recycle Bin, view) |
| `src/viewer.rs` | Lecteur universel link (open, quick look, `--formats`, `--convert`) |
| `src/tests.rs`, `src/tests_fichiers.rs` | Unit tests, benchmarks and headless screenshots |

## Known limitations

- Windows only.
- The global index is rebuilt every 6 hours, or when you use it and it is over 10 minutes old: a file created since may be missing from <kbd>Ctrl</kbd>+<kbd>P</kbd>
  (the *Recent* tab, on the other hand, is live).
- Recursive search stops at 20,000 results; <kbd>Enter</kbd> opens at most 16 selected items; diffs are cut at
  20,000 lines.
- No built-in video playback (the preview shows a frame; click to play in your player or in Lecteur universel).
- The desktop and taskbar stay Windows Explorer's.
- Folder sync keeps a full copy on every PC (no files on demand) and does not cover phones. The first time,
  Windows asks to allow `syncthing.exe` on the network.

## License

GPL-3.0-or-later — see [LICENSE](LICENSE).

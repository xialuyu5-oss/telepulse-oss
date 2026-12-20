# TelePulse OSS

**English** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **[Gallery](https://crazysop.github.io/projects/telepulse-oss/)**

<a href="https://crazysop.github.io/projects/telepulse-oss/"><img align="right" src=".github/rootseeker.png" width="80" alt="TelePulse OSS"></a>

`Source only` · Rust · Tauri 2 · React

**Browse local videos and stream Telegram media through a local HTTP bridge.**

Batch import and sort by duration or size. Online extraction is limited to two distinct videos a day and up to 1080p.

[Workbench](docs/screenshots/01-workbench.png)

## Interface preview

![TelePulse OSS — Workbench, 1080p Quality Selector & Multi-Thread Inspector](docs/screenshots/01-workbench.png)

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/02-downloads.png" alt="Downloads Queue & 512 KB Resume Bitmap" /><br />
      <sub><b>Download Manager</b> — multi-connection MTProto speed graph &amp; <code>.resume.json</code> chunk bitmap</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/03-quota-vault.png" alt="Encrypted 2-Video Daily Quota Vault" /><br />
      <sub><b>Daily Quota Vault</b> — hardcoded 2 distinct videos/day backed by AES-256-GCM + DPAPI</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/04-welcome.png" alt="Obsidian Studio Welcome & Quick Start" /><br />
      <sub><b>Quick Start</b> — auto link detection for Telegram MTProto, Bilibili, YouTube, X, TikTok &amp; 32+ sites</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/images/telepulse-map.jpg" alt="TelePulse OSS Architecture Map" /><br />
      <sub><b>Architecture Overview</b> — MTProto, 2-video vault, loopback HTTP 206 &amp; 1080p ceiling</sub>
    </td>
  </tr>
</table>

![Four limits: encrypted session, two videos a day, loopback HTTP 206, and a 1080p ceiling](docs/diagrams/pipeline.svg)

**TelePulse OSS** is a small open-source desktop client, written in Rust, for resolving, downloading, and streaming Telegram and other platform videos. The shell is Tauri v2 and the interface is React.

Compared with the commercial edition, this build removes paid membership, redeem codes, checkout, cloud resolve nodes, 4K and lossless audio, AI subtitle extraction, multi-segment export, and LAN transfer. What remains is the core path, plus a local encrypted quota of **at most 2 distinct videos a day** and a hard **1080p** ceiling.

## At a glance

| Stage | Owner | Hard limit |
| --- | --- | --- |
| Sign in and fetch | `core-telegram` | Session is encrypted on this machine |
| Count the day | `daily_quota` | 2 distinct videos, and tampering locks the day |
| Play while saving | `core-stream-bridge` | HTTP 206 on loopback only |
| Other platforms | `multi_platform` | 1080p ceiling, no 4K and no audio-only grab |

## What it does

- **Rust MTProto client (`core-telegram` / `grammers`)**
  - QR login, phone code, and 2FA.
  - `credentials.json` and `mtproto_session.json` are stored with DPAPI on Windows.
  - Resolves public channels, joined private groups (`t.me/c/...`), Saved Messages, and videos inside a group.
  - Concurrent segmented downloads through separate sender pools, with a `.resume.json` bitmap for resume.
- **Loopback HTTP 206 bridge (`core-stream-bridge` + `local_media`)**
  - Serves `206 Partial Content` from a bounded memory pool or from a downloaded `.part` file, so playback can start before the file is complete.
  - Works with the system `<video>` element and with external players (PotPlayer, VLC, MPV).
- **1080p extraction for other platforms (`multi_platform`)**
  - Direct links (`.mp4`, `.mov`, `.webm`, `.m3u8`) and a local `yt-dlp` call.
  - Output is capped at **1080p**. There is no 4K path and no audio-only grab.
- **Encrypted daily vault (`daily_quota`)**
  - `DAILY_VIDEO_LIMIT = 2` is compiled in. Environment variables, command-line flags, and the UI cannot raise it.
  - The counter is per distinct video. Resolving, previewing, or downloading the same video again on the same day still costs one slot. A playlist is cut off at the slots that remain. Importing a local file, or playing a file that already finished downloading, does not count.
  - One encrypted file, and nothing left in the Windows registry:
    - Windows: `%LOCALAPPDATA%\.tp_oss_vault\q02.bin` (directory and file are hidden)
    - Unix / macOS: `$XDG_DATA_HOME/.tp_oss_vault/q02.bin` (`0o700` / `0o600`)
    - Record HMAC-SHA256, then AES-256-GCM (`aws-lc-rs`), then DPAPI bound to the current user and machine, with an exclusive file lock.
  - The day rolls at **UTC+8 00:00**. A monotonic watermark detects a clock turned backwards. A truncated or edited vault fails closed and stays locked.
- **Interface languages.** 21 languages, including right-to-left layout.

## Recent updates

- **UI 3.0 Quiet Luxury, offline dual-track typography & one-click unfinished recall.** Bundles `Geist Variable` / `Geist Mono Variable` (`.woff2`) offline with a 5-tier optical type scale, balanced zero-orphan copy, a zero-scroll 3-column Bento empty stage with RTL-safe sliding `Lens Tabs`, and Portal-isolated true Liquid Glass spatial push-back drawers (`GlassDrawer` + `useDrawerPresence`, non-modal floating `Inspector`, 0ms Boss-hide teardown, and paused/failed queue prioritization). In `History Archive`, clicking the `N unfinished transfers` pill moves only those items directly into `This Session` without auto-starting downloads (plus a hover recall action on cards). Strictly preserves the 1080p ceiling and 2 distinct videos/day vault limit.
- **Cold-start zero-exposure session isolation, History Drawer & regional grouping.** Starts on a clean `This Session` view without exposing prior history titles, thumbnails, counts, or pending task details; adds a frosted-glass `HistoryDrawer` (pagination, preserved filters on expand, and one-click recall into the active session), splits Domestic (direct) vs Overseas (proxy) platforms with consistent Telegram grouping, hardens Boss-hide convergence across drawers/modals/onboarding, and blocks hover-unblur on `selfDestruct` thumbnails.
- **UI 2.5 Quiet Luxury & dual theme (`Silver Noir` / `Paper Zinc`).** Introduced dual-theme design tokens with the `Silver Noir` dark shell, `Paper Zinc` light shell, system theme tracking, `Nordic Fjord` & `Obsidian Pine` mineral accents, ink-inverted primary CTAs, floating Liquid Glass `TransferQueueDrawer`, pointer-tracked specular card rims (with reduced-motion / reduced-transparency guards and rAF throttling), and privacy mode + boss hotkey (`Alt+Q`).
- **Encrypted multi-account Telegram vault & per-platform cookie isolation.** Added DPAPI-protected multi-account session slots with one-click switching, epoch-isolated cache/cancel/progress guards, sanitized browser profile support (`--cookies-from-browser BROWSER:PROFILE`), fail-closed per-platform `cookies.txt` isolation, and expanded **32+** video/image site coverage (strictly capped at 1080p web format and 2 distinct videos/day).
- **Floating group sniffer & aspect-ratio PiP preview.** Redesigned the group video sniffer (`ChatBrowserModal`) and inline player (`StreamPlayer`) into non-blocking, freely draggable, resizable floating panels with focus layering, collapse/close controls, true video aspect-ratio viewport fitting, and an always-visible seek bar.
- **Telegram `?comment=` links, MTProto auto-recovery & resolver diagnostics.** Added `?comment=` / `?single` thread resolution, automatic `SenderPoolRunner` recovery, offline local slab playback, strict resume manifest/chunk validation, and bounded async redacted diagnostic logs (`diag_log`).
- **Batch Download All & complete media deletion UX.** Added one-click batch downloading for resolved video sets, right-click context menus, visible delete actions across cards/inspector/batch bar, and `Delete` shortcut cleanup that cancels linked background tasks.
- **Performance, security & build hardening.** Added Vite vendor code-splitting, lazy-loaded views/modals, virtualized media grid (`VirtualMediaGrid`), suspended Win32 Job Object attachment (`proc_guard`), CSPRNG daily quota keys, and persisted URL alias tracking.
- **Media library refresh & local deletion sync.** Added a manual Refresh action plus startup and throttled window-focus file checks (`check_local_files_meta_cmd`), removing deleted local imports and resetting deleted remote downloads back to unsaved state while restoring persisted `local:*` paths on startup.
- **Batch local import & multi-dimensional sorting.** Added multi-file local video selection (`pick_local_videos_cmd`), a `Local` filter tab, direct local playback/reveal actions on media cards, and sorting by Date Modified, File Size, Resolution, Duration, and Recent with ascending/descending toggle.
- **Native Windows Explorer file reveal.** Switched file selection to `ILCreateFromPathW` + `SHOpenFolderAndSelectItems` (with normalized `/select,"..."` fallback) so paths containing spaces, commas, Unicode characters, or `\\?\` prefixes highlight accurately.
- **Fast deep seeks, resource tuning & UI responsiveness.** Capped open-ended local HTTP `206` Range chunks at `8 MB`, added Chromium/WebView2 process and cache flags (`additionalBrowserArgs`), and fixed `Segmented`/`Modal`/`Row`/`ProxyPicker` overflow at narrow viewports (`1024×640`+).

## Layout

```text
telepulse-oss/
├── Cargo.toml                  # 7-crate Rust workspace
├── LICENSE                     # MIT
├── THIRD_PARTY_LICENSES.md     # third-party license notes
├── crates/
│   ├── core-ports/             # contracts, DPAPI and atomic writes, process watchdog
│   ├── core-memory/            # bounded slab pool and LRU eviction
│   ├── core-bus/               # bounded event bus and a dynamic semaphore
│   ├── core-telegram/          # MTProto session, resolve, segmented download
│   ├── core-stream-bridge/     # 127.0.0.1 HTTP 206 on a random port
│   ├── ffi-bridge/             # runtime facade
│   └── telepulse-tauri/        # Tauri v2: vault, 1080p resolve, download, cache cleanup
├── frontend/                   # React 19, TypeScript, Tailwind v4, Vite
└── scripts/
    └── verify-oss.ps1          # build, test, Clippy, and a check that commercial code stayed out
```

## Build and check

Requirements: Rust stable (edition 2021), Node.js 20 or newer, and Windows 10/11 with WebView2, or the Tauri 2 dependencies for your platform.

```powershell
cd frontend
npm ci
npm run build
cd ..
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1
```

With a China Cargo mirror and an offline cache:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify-oss.ps1 -CargoMirrorRsproxy -Offline
```

## License

Released under the [MIT License](LICENSE).

---

> **Joint participation.** ChatGPT, Grok Build, Devin, and Antigravity worked on this project together. The maintainer set the goals, reviewed the results, and decided what to keep. This is an independent project, not an official product of OpenAI, xAI, Cognition, or Google.

---

[← RootSeeker · All projects](https://github.com/xialuyu5-oss/xialuyu5-oss/blob/main/README.md)

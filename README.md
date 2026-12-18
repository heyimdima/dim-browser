# Dim

A fast, keyboard-first browser for developers: the Zed idea applied to the
web. A thin native shell written in Rust drives the Chromium engine through
the Chromium Embedded Framework (CEF). The interface stays out of the way. It
has a slim tab strip in the titlebar and a one-line, terminal-style status
bar. A command palette handles everything else.

## Run it (macOS)

```sh
cargo run --bin bundle -- --release          # builds target/bundle/Dim.app (optimized, signed ad-hoc)
cargo run --bin bundle -- --release --dmg    # + target/bundle/Dim.dmg to drag into /Applications
cargo run --bin bundle -- --release --dmg --notarize   # signed + notarized for distribution
open target/bundle/Dim.app

dim github.com localhost:3000         # opens tabs, or hands URLs to a running Dim
```

`cargo run --bin bundle` without `--release` gives a debug build. The first build downloads the Chromium binaries (~300 MB) into
`.cef/`. Prerequisites are Rust, CMake (`brew install cmake`) and Xcode
command-line tools.

## Keys

| Key | Action |
| --- | --- |
| ⌘K / ⇧⌘P | Command palette: tabs, commands, history, URL or search |
| ⌘L | Address (current tab) · ⌘↩ opens it in a new tab |
| ⌘T | URL or search in a new tab |
| `:3000` | Typed anywhere in the palette → `http://localhost:3000` |
| ⌘W / ⇧⌘T | Close tab / reopen closed tab |
| ⌘D | Bookmark this page (again to remove) |
| ⌘P | Print |
| ⇧⌘S | Show or hide the tab sidebar |
| ⌘, | Open the settings file |
| ⌥⌘L | Open the downloads folder |
| ⌘1–8, ⌘9 | Jump to tab / last tab |
| ⌃⇥ ⌃⇧⇥ · ⇧⌘] ⇧⌘[ · ⌥⌘→ ⌥⌘← | Next / previous tab |
| ⌃⇧PgUp / ⌃⇧PgDn | Move tab left / right |
| ⌘[ ⌘] (or swipe) | Back / forward |
| ⌘R / ⇧⌘R / ⌘. | Reload / hard reload / stop |
| ⌘F | Find in page, with a live "3 of 17" count (↩ next, ⇧↩ previous) |
| ⌘= ⌘- ⌘0 | Zoom |
| ⌥⌘I | DevTools, docked on the right (drag its left edge to resize) · right-click → Inspect Element |
| ⌥⌘U | View source |
| ⇧⌘C / ⌥⇧⌘C | Copy URL / copy as a Markdown link |
| ↩ / esc | Allow / deny a permission prompt (camera, mic, location, …) |

Palette-only commands include Duplicate Tab, Clear Site Data (cookies,
storage, cache), Toggle HTTP Cache for This Tab, Sleep Other Tabs, Close Other
Tabs, Close Tabs to the Right, Clear Browsing History, Check for Updates, and
Tabs: Switch Between Sidebar and Top Bar.

## Tabs on top or in a sidebar

By default tabs sit in a slim bar under the title bar. "Tabs: Switch Between
Sidebar and Top Bar" moves them into a left sidebar (like Arc), and ⇧⌘S
hides or shows it; ⌘1–9 keep working while it's hidden. The list scrolls
when there are more tabs than fit. The choice is saved in `config.json`.

## Bookmarks, downloads, history

- ⌘D bookmarks the page. Bookmarked pages show ★ in the status line, are
  starred in palette suggestions, and are listed on the start page.
- Downloads go to `~/Downloads` with progress in the status line. Finished
  downloads can be found from ⌘K (reveals the file in Finder).
- "Clear Browsing History" empties the history used for suggestions.

## Certificates

A page with an untrusted certificate (self-signed dev servers, expired
certificates) shows a bar instead of failing. Cancel is the default and Esc
cancels; continuing takes a deliberate click on "Proceed anyway".

## Settings

⌘, opens `config.json` in your text editor. Changes apply after restarting
Dim.

| Key | Default | Meaning |
| --- | --- | --- |
| `vertical_tabs` | `false` | Tabs in the sidebar instead of the top bar |
| `sidebar_visible` | `true` | Whether that sidebar is showing |
| `sidebar_width` | `220` | Sidebar width in points (140–480) |
| `search_url` | Google | Search URL; the query is appended |
| `sleep_after_minutes` | `15` | Idle time before a background tab sleeps (0 = never) |
| `check_for_updates` | `true` | Ask GitHub once a day for a newer release |

## Updates

Dim asks GitHub's public releases API which version is newest, at most once
a day, and sends nothing about you. A newer version shows as `↑ x.y.z` in the
status line; "Check for Updates" then opens the download page.

## Start page

New tabs show your most relevant recent sites (press 1–9 to open one) and the
key reference.

## Security indicators

Plain `http://` pages load as typed and show **⚠ not secure** in the status
line. Chromium's automatic http→https upgrade is turned off because its
fallback for http-only sites lives in Chrome's UI layer; without that layer,
those sites would fail outright. `localhost` and `127.0.0.1` are never
flagged.

## DevTools

DevTools open docked beside the page: Elements, Console, Sources, Network,
Performance and the rest of Chrome's DevTools. Each tab keeps its own
DevTools, which show and hide as you switch tabs. Right-click → Inspect Element
opens them with that element selected. Closing DevTools resumes a page paused
in the debugger and clears device emulation.

CEF itself only offers DevTools as a separate window. Dim instead loads
Chromium's DevTools frontend in a view and connects it to the tab through
CEF's in-process DevTools protocol. A WebSocket bridge on `127.0.0.1` uses a
random port and a random per-session token, and only reaches that one tab
(unlike `--remote-debugging-port`, which exposes every tab to any local
process).

## Menu bar

Every command is in the native menu bar (File, Edit, View, History, Tab,
Window) with its shortcut, so you can discover the shortcuts there.

## Mouse

- The window has two thin bars, like Ghostty. The top bar holds the traffic
  lights and the page title; drag it to move the window. The tab bar is its
  own row below it. Tabs share its width; each shows its favicon on the
  left, the title centered, and its ⌘1–⌘9 shortcut on the right. The
  shortcut turns into × in the same spot when you hover the tab or it's
  active. **+** is its own cell at the end of the row.
- The status line has ← → ↻ (↻ becomes ✕ while loading). Click the URL to edit
  it. Click ⌘K to open the palette. On the right it shows a block progress
  bar while a page loads (`██░░░░░░░░ 24%`) and the load time afterwards.
- Pages use overlay scrollbars: no permanent track, just a thin thumb while
  scrolling. This is a Dim-only preference; other apps are unaffected.
- Right-click a link for Open Link in New Tab and Copy Link Address.
  Right-click anywhere for Copy Page URL and Inspect Element.

## Speed

Measured on this machine with an earlier release build (not re-measured
since):

| | Dim | Chrome (fresh profile) |
| --- | --- | --- |
| Launch → UI ready | ~0.35 s | n/a |
| Memory, 1 tab | 231 MB | 263 MB |
| Memory, 6 tabs (5 real sites) | 362 MB | 637 MB |
| Palette open + state round trip | ~24 ms | n/a |

Memory is the physical footprint summed over all processes. Where the speed
comes from:

- **Native UI.** Tabs, palette and status bar are CEF Views widgets
  (Chromium's Skia/GPU toolkit) driven from Rust. None of the browser's own UI
  runs as a web page.
- **Lazy tabs.** Restored tabs start no Chromium process until you open them.
- **Tab sleeping.** Background tabs untouched for 15 minutes release their
  renderer and keep their title, favicon and URL. They reload when you return.
  A tab is left alone if it is playing media or holds unsent form input
  (checked in the top-level page only, not inside embedded frames). "Sleep
  Other Tabs" sleeps them immediately, without that check.
- **Views are only touched when something changed.** Tabs, the status line
  and the progress bar compare what should be shown with what is on screen,
  and many simultaneous layout requests collapse into one pass.
- **No animations.** State changes are instant.
- **One persistent palette overlay**, re-filled per keystroke by an in-process
  fuzzy matcher (about 1 ms per keystroke).
- **Release profile:** fat LTO, `codegen-units = 1`, `panic = abort`.

## Scripting: `dimctl`

Dim listens on a user-only Unix socket in its data folder:

```sh
dimctl state                   # JSON: tabs, palette, status, window
dimctl open docs.rs            # open-bg for background
dimctl cmd reload              # any command: new-tab, devtools, select-tab-3, sleep-other-tabs, …
dimctl console                 # recent console output of the active tab
dimctl wait                    # until the active tab stops loading
dimctl shot out.png            # screenshot of the window
# debug builds or DIM_ALLOW_CONTROL=1 only:
dimctl key enter | type hello | click 200 300 | move 200 300 | eval 'document.title'
```

## Tests

```sh
cargo test                      # unit tests: omnibox, fuzzy, palette, keymap, bridge
scripts/e2e.sh                  # 68 end-to-end checks against a real Dim (debug)
E2E_RELEASE=1 scripts/e2e.sh    # the same against the optimized, signed bundle
```

`e2e.sh` launches Dim in a throwaway profile (`DIM_DATA_DIR`, with downloads
going to `DIM_DOWNLOAD_DIR`) and drives it through `dimctl`. It covers the
palette, navigation, find, real link clicks, downloads, page fullscreen,
docked DevTools (resize, per-tab, debugger resume, Inspect Element), error pages, permission prompts, tab management and sleeping, real mouse clicks on tabs, ×, + and the status line, quit
and session restore. It sends input only to Dim's window, through CEF's test
API, never as OS-level keystrokes.

## Architecture

```
src/
  main.rs            entry: single-instance handoff, CEF init, run loop
  bin/dim_helper.rs  renderer/GPU/utility sub-process entry
  bin/bundle.rs      assembles Dim.app (always from scratch), signs it, optional .dmg
  devtools.rs        DevTools WebSocket ⇄ CEF protocol bridge
  bin/dimctl.rs      control client
  control.rs         control socket server
  handlers.rs        CEF callbacks → Actions
  ui/mod.rs          Action queue + dispatcher, Dim state, shutdown
  ui/window.rs       layout, status line, progress bar, fullscreen, session
  ui/tabs.rs         tabs, tab strip, favicons, sleeping
  ui/devtools_ui.rs  docked DevTools pane, resize, inspect
  ui/palette_ui.rs   palette overlay + find
  ui/prompt.rs       permission prompts
  ui/run.rs          commands, error pages, DevTools-protocol helpers
  ui/control.rs      control requests
  ui/views.rs        CEF Views delegates + widget helpers
  commands.rs  palette.rs  fuzzy.rs  omnibox.rs  store.rs  theme.rs  mac.rs
```

All UI state lives on the UI thread behind a single queue (`ui::dispatch`).
CEF often calls back synchronously in the middle of a mutation, so callbacks
only enqueue an `Action`, and actions are applied one at a time.

### Why CEF, and why Alloy style

Arc and Dia maintain their own Chromium fork, a 100 GB+ checkout with
hours-long builds. Dim embeds stock Chromium through CEF instead, which keeps
the build to minutes and makes updates a version bump. CEF has two runtime
styles:

- **Chrome style** allows only one browser view per window, so it can't host
  tabs side by side.
- **Alloy style** allows many browser views per window. Dim's tabs are Alloy
  views that it shows and hides.

The costs of Alloy, and what Dim does about them:

- CEF's DevTools must be Chrome style, so Dim docks Chromium's DevTools
  frontend through its own bridge (see above).
- There are no Chrome extensions.
- Chrome's own UI is missing, so Dim provides its own versions: permission
  prompts, downloads, Esc to leave fullscreen, error pages, and ⌘-click /
  middle-click opening tabs.
- Websites see a standard Chromium 158 user agent and client hints.

## Releasing

Release bundles are signed component by component with the hardened runtime
and the entitlements Chromium needs (`resources/mac/entitlements.plist`).

- With a **Developer ID Application** certificate in the keychain, that
  identity is used automatically (`--identity "<name>"` to pick one);
  otherwise the build is ad-hoc signed and only suitable for your own Mac.
- `--notarize` submits the DMG to Apple and staples the result. Store the
  credentials once with `xcrun notarytool store-credentials dim-notary`.
- The Developer ID and notarization steps have not been exercised yet; the
  hardened-runtime configuration itself passes the full test suite with an
  ad-hoc identity.
- `site/` is the static download page for dimbrowser.com. Its button links
  to the `Dim.dmg` asset of the latest GitHub release.

## Data

Cookies are encrypted with Chromium's built-in fixed key, as on Linux without
a keyring, rather than a macOS keychain secret. An unsigned app gets a new
code identity with every build, so a keychain approval wouldn't survive an
update: macOS would ask for your login password again, and page loads would
stall until you answered. Set `DIM_USE_KEYCHAIN=1` to use the real keychain,
which is sensible once Dim is signed with a Developer ID.

Stored in `~/Library/Application Support/Dim`, or wherever `DIM_DATA_DIR`
points: the Chromium profile, `history.json`, and `session.json` (tabs and
window bounds). The session is written every 20 seconds while tabs change,
and on quit, so a crash loses at most a few seconds of tab changes. Site
icons are cached in memory per site.

## Known gaps / next steps

- Google may refuse to sign you in from embedded Chromium ("This browser may
  not be secure"). Searching works normally.
- **Video:** the stock CEF engine build has no H.264, AAC or HEVC decoders
  and no Widevine DRM. YouTube (VP9/AV1) plays; X/Twitter, Reddit,
  Instagram, Twitch, most `.mp4` files and Netflix-style streaming do not.
  H.264/AAC needs a CEF build compiled with `proprietary_codecs=true
  ffmpeg_branding=Chrome`; Widevine needs a license from Google.
- Not done yet:
  - a password manager and form autofill
  - Safe Browsing (phishing and malware warnings)
  - multiple windows and private windows
  - drag-to-reorder tabs and middle-click to close a tab
  - split panes, a configurable keymap
  - extensions and an ad blocker
  - automatic in-place updates (today Dim only tells you a new version exists)
  - Intel Macs, Linux and Windows (builds are Apple silicon only)
- The sidebar's scrolling with many tabs, the real print dialog, and the
  Developer ID / notarization steps have not been tested end to end.

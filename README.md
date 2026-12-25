# Dim

A fast, minimal browser for the Mac. The shell is written in Rust and drawn
with AppKit; pages are rendered by WebKit, the engine built into macOS.

- **Command palette** (`⌘K`) for tabs, commands, history and addresses.
- **Spaces** in the top bar, each with its own tabs.
- **Split view**: two tabs side by side, sharing one row in the sidebar.
- **Moving bars on tabs that make sound**; click them to mute the tab. A ring around a tab's icon shows its page loading.
- **Folders** that keep tabs like bookmarks: closing a kept tab puts it to sleep at its saved address; closing it again removes it.
- **Tabs on top or in a sidebar** that docks, resizes, hides, and floats back at the left edge.
- **Ink themes**: drop dye into liquid and stir it with the pointer; it dries into the background of that space. Adjust flow, light, grain and opacity, and text keeps itself readable. Right-click a space for its panel, or find "Ink Theme for This Space" in the palette.
- **Light or dark pages, by space**: sites that have both are light on bright ink and dark on dark ink, whatever macOS is set to. A space's panel has Auto, Light and Dark.
- **Ad and tracker blocking** from EasyList and EasyPrivacy, compiled into WebKit's own blocker. Windows a page opens without a click are blocked too, and can be opened from the palette.
- **Web extensions**, including ones installed for Safari, with a consent prompt and a panel to open, switch off or remove them.
- **Windows and private windows**: each window has its own tabs and spaces; a private window keeps no history and forgets its site data. `⇧⌘T` also brings back a closed window with its spaces.
- **Start page** with a search box and your most-visited sites, and a short first-run tour you can skip (reopen it from the palette: "Welcome Tour").
- **History page** (`⌘Y`) with search and per-entry removal; site data can be cleared for one site or all.
- **Site permissions**: camera, microphone and location are asked per site and listed in Settings.
- **Subtle motion** when switching spaces and tabs, dragging a tab onto the page, moving tabs, opening the command bar, opening the sidebar and scrolling pages with a mouse wheel, with a light trackpad tap for spaces and tabs (one short duration throughout; off in Settings, and off when the system's Reduce Motion is on).
- **VoiceOver**: every control has a name, and the palette says what is selected.
- **Terminal-style status line**: address (marked "Not secure" when it is), load time, blocked count, download progress.
- **Downloads panel** from the button at the bottom right: speed, pause and resume, show in Finder.

Requires macOS 15.4 or later, on Apple silicon or Intel.

## Build and run

```
cargo build --release
scripts/bundle.sh          # target/Dim.app, ad-hoc signed
open target/Dim.app
```

## Keys

| Keys | Action |
|---|---|
| `⌘K` | command palette |
| `⌘L` · `⌘T` | go to address · open in a new tab |
| `⌘F` | find in page |
| `⌘N` · `⇧⌘N` | new window · new private window |
| `⌘W` · `⇧⌘T` | close tab · reopen closed tab |
| `⌘1`–`⌘9` · `⌃Tab` | switch tabs (within the current space) |
| `⇧⌘D` | split view: open something beside the page, or go back to one |
| `⌃⌘[` · `⌃⌘]` | previous · next space |
| `⇧⌘S` | show or hide the sidebar |
| `⌘Y` | history |
| `⌥⌘I` | Web Inspector |
| `⌘,` | settings |

Spaces are listed by name in the top bar: click one to switch, `+` to add
one, swipe horizontally on the bar (or hold `⌘` and swipe, or turn a
mouse wheel, anywhere in the window). Right-click one to
change its color, its ink and how much of that shows, whether its pages are
light or dark, rename it or delete it. Every space has ink: until you pick or paint one, it is that of its color.

Move a tab to another space or window by dragging it onto a space in the top
bar or onto another window, or from Move To in its right-click menu.

To see two tabs side by side, drag one onto the page (which makes room for it), or right-click it and
choose Open in Split View. Drag the gap between them to share out the width.
They stay together, in one row, until you end the split or close one.

New Folder and the folders sit at the top of the sidebar (or the left of the
tab bar); Spaces → New Folder and right-clicking a tab work too. Drag tabs onto a folder to keep them; drag them out to
release them.

## Data

Everything lives in `~/Library/Application Support/Dim`:

| File | Contents |
|---|---|
| `config.json` | settings; edit them in Settings (`⌘,`) or by hand |
| `session.json`, `spaces.json` | open tabs, spaces, folders (first window) |
| `windows/<n>/` | the same for each further window |
| `permissions.json` | per-site camera, microphone and location answers |
| `history.json` | history |
| `downloads.json` | finished and stopped downloads |
| `closed/` | closed windows that can be reopened |
| `ink/` | the ink of each space, as shown and as painted |
| `icons/` | cached site icons |
| `filters/` | downloaded filter lists |
| `extensions/extensions.json` | extensions you added |
| `panic.log` | written if Dim crashes |
| `dim.lock` | keeps two copies of Dim from using this folder at once |
| `blocklist.txt` | extra hosts to block, one per line (optional; read at launch) |

A file that cannot be read is kept next to the new one as `<name>.bad`, and
Dim says so when it starts.

Website data (logins, site storage) is kept by WebKit under
`~/Library/WebKit/com.dimbrowser.dim`.

## Network requests Dim makes on its own

- A daily update check against `dimbrowser.com/appcast.xml` (release builds
  only). Turn it off with `"check_for_updates": false` or `DIM_NO_UPDATE_CHECK=1`.
- EasyList and EasyPrivacy from `easylist.to`, refreshed every four days. With
  blocking off (View → Block Ads and Trackers, or Settings) they are not fetched.
- Site icons, from the sites themselves.
- If you added 1Password from Dim's extensions menu: a check for a newer version
  at `addons.mozilla.org`, every 12 hours.

## Testing

```
scripts/test.sh     # everything: lints, unit tests, end-to-end checks, random use
cargo test          # unit tests only
scripts/e2e.sh      # end-to-end checks only; E2E_ONLY="spaces folders" for some
scripts/stress.py   # random use with animations on, for as many seconds as you say
scripts/keep.py     # random downloads, or random restarts: is everything kept?
scripts/check-app.sh  # a finished release: signed, notarized, starts on both kinds of Mac
```

`scripts/e2e.sh` starts Dim in a throwaway profile against a local test
server and drives it through a control socket. It uses no network and no
keyboard or mouse input. The control socket is only opened when Dim is started
with `DIM_TEST` or `DIM_ALLOW_CONTROL` set; `target/<build>/dimctl` talks to it.
Both need a `DIM_DATA_DIR` of their own: in your everyday profile Dim ignores
them, so that no other program can steer it where you are signed in.

After a few random steps at a time, `scripts/stress.py` lets the window check
itself: one page as large as its card, every tab in its place, nothing left
over from an animation.

`scripts/keep.py downloads` pauses, resumes, quits and kills Dim at random,
with a server that cuts off, refuses or starts over, and compares every
finished file with the server's. `scripts/keep.py restarts` quits or kills Dim
after random use, and compares all windows before and after.

`scripts/bundle.sh --release` runs all of them on the program that ships, and
writes the update entry only if they pass.

## Finding your way around

Everything runs on the main thread. Callbacks become an `Event`; `App::handle`
in `src/app/mod.rs` takes them one at a time, with the right window swapped in.

| Where | What |
|---|---|
| `src/app/` | the app's state and everything that changes it, a file per subject: `tabs`, `spaces`, `folders`, `split`, `held` (the tab in your hand), `pour` (the drop), `marks` (ring and bars), `window`, `session`, `navigation`, `downloads`, `extensions`, `blocking`, `ink_ui`… |
| `src/app/layout.rs`, `motion.rs` | where things go in the window, and how they get there |
| `src/handler.rs`, `views.rs`, `dialogs.rs` | the Objective-C side: delegates, views, sheets |
| `src/store.rs` | files: saved in the background, replaced whole |
| `src/ink.rs`, `ink.metal`, `glide.rs` | the liquid, and smooth wheel scrolling |
| `src/blocker.rs`, `palette.rs`, `fuzzy.rs`, `omnibox.rs`, `pages.rs` | logic without windows |

Each file says at its top what it is for.

## Releasing

```
scripts/bundle.sh --release --notes notes.html
```

builds `target/dist/Dim.app` and `Dim.dmg` with the Sparkle updater bundled,
signs everything with the Developer ID certificate in your keychain (hardened
runtime), notarizes the DMG with the `dim-notary` keychain profile, staples
the ticket, and writes the signed update entry to `site/appcast.xml`.

Then publish in this order:

1. Create the GitHub release `v<version>` with `target/dist/Dim.dmg`.
2. Push `site/appcast.xml` to `main`. Installed copies read
   `https://dimbrowser.com/appcast.xml` and offer the update.

One-time setup: `xcrun notarytool store-credentials dim-notary`, and
`vendor/Sparkle/bin/generate_keys` for the update-signing key (kept in the
login keychain; its public half is in `scripts/bundle.sh`). Back that key up
with `generate_keys -x <file>`: without it, new updates cannot be signed.

## Known gaps

- Camera and microphone prompts are untested on a real device; location is tested.
- Extension options pages, context-menu items and shortcuts are not supported.
- `⌥⌘I`, the blocked-request counter, right-click → Download Image and the
  location prompt use WebKit calls that are not public API.
- macOS only.

## License

MIT; see [LICENSE](LICENSE). The name "Dim" and the app icon are not covered
by the license.

Dim bundles [Sparkle](https://sparkle-project.org) (MIT) in release builds and
uses Brave's [adblock](https://github.com/brave/adblock-rust) library
(MPL-2.0). Filter lists are downloaded at run time and are not part of Dim.

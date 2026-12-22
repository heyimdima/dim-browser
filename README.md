# Dim

A fast, minimal browser for the Mac. The shell is written in Rust and drawn
with AppKit; pages are rendered by WebKit, the engine built into macOS.

- **Command palette** (`⌘K`) for tabs, commands, history and addresses.
- **Spaces** in the top bar, each with its own tabs.
- **Folders** that keep tabs like bookmarks: closing a kept tab puts it to sleep at its saved address; closing it again removes it.
- **Tabs on top or in a sidebar** that docks, resizes, hides, and floats back at the left edge.
- **Ink themes**: drop dye into liquid and stir it with the pointer; it dries into the background of that space. Adjust flow, light, grain and opacity, and text keeps itself readable. Right-click a space, or find "Ink Theme for This Space" in the palette.
- **Ad and tracker blocking** from EasyList and EasyPrivacy, compiled into WebKit's own blocker.
- **Web extensions**, including ones installed for Safari, with a consent prompt and a panel to open, switch off or remove them.
- **Windows and private windows**: each window has its own tabs and spaces; a private window keeps no history and forgets its site data.
- **Start page** with a search box and your most-visited sites, and a short first-run tour you can skip (reopen it from the palette: "Welcome Tour").
- **History page** (`⌘Y`) with search and per-entry removal; site data can be cleared for one site or all.
- **Site permissions**: camera, microphone and location are asked per site and listed in Settings.
- **Subtle motion** when switching spaces, moving tabs, opening the sidebar and scrolling pages with a mouse wheel, with a light trackpad tap for spaces and tabs (one short duration throughout; off in Settings, and off when the system's Reduce Motion is on).
- **Terminal-style status line**: address, load time, blocked count, download progress.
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
| `⌃⌘[` · `⌃⌘]` | previous · next space |
| `⇧⌘S` | show or hide the sidebar |
| `⌘Y` | history |
| `⌥⌘I` | Web Inspector |
| `⌘,` | settings |

Spaces are listed by name in the top bar: click one to switch, `+` to add
one, swipe horizontally on the bar (or hold `⌘` and swipe, or turn a
mouse wheel, anywhere in the window), and right-click a space to rename, recolor or delete it.

Move a tab to another space or window by dragging it onto a space in the top
bar or onto another window, or from Move To in its right-click menu.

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
| `icons/` | cached site icons |
| `filters/` | downloaded filter lists |
| `extensions/extensions.json` | extensions you added |
| `blocklist.txt` | extra hosts to block, one per line (optional) |

Website data (logins, site storage) is kept by WebKit under
`~/Library/WebKit/com.dimbrowser.dim`.

## Network requests Dim makes on its own

- A daily update check against `dimbrowser.com/appcast.xml` (release builds
  only). Turn it off with `"check_for_updates": false` or `DIM_NO_UPDATE_CHECK=1`.
- EasyList and EasyPrivacy from `easylist.to`, refreshed every four days. Turn
  blocking off with View → Block Ads and Trackers.

## Testing

```
cargo test          # unit tests
scripts/e2e.sh      # end-to-end checks
```

`scripts/e2e.sh` starts Dim in a throwaway profile against a local test
server and drives it through a control socket. It uses no network and no
keyboard or mouse input. The control socket is only opened when Dim is started
with `DIM_TEST` or `DIM_ALLOW_CONTROL` set; `target/<build>/dimctl` talks to it.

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

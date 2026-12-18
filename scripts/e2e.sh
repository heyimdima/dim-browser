#!/usr/bin/env bash
# End-to-end test: drives a real Dim through dimctl in a throwaway profile.
#   scripts/e2e.sh                  (debug bundle)
#   E2E_RELEASE=1 scripts/e2e.sh    (the optimized, signed bundle you'd ship)
set -euo pipefail
cd "$(dirname "$0")/.."
if [ -n "${E2E_RELEASE:-}" ]; then
  cargo run -q --bin bundle -- --release >/dev/null
  cargo build -q --release --bin dimctl
  D=./target/release/dimctl
  export DIM_ALLOW_CONTROL=1   # input synthesis is off by default in release
else
  cargo run -q --bin bundle >/dev/null
  cargo build -q --bin dimctl
  D=./target/debug/dimctl
fi

export DIM_DATA_DIR="$(mktemp -d /tmp/dim-e2e.XXXX)"
export DIM_DOWNLOAD_DIR="$DIM_DATA_DIR/downloads"; mkdir -p "$DIM_DOWNLOAD_DIR"
export DIM_NO_UPDATE_CHECK=1
echo '{"tag_name":"v99.1.0"}' > "$DIM_DATA_DIR/latest.json"
export DIM_UPDATE_URL="file://$DIM_DATA_DIR/latest.json"
SHOTS="${SHOTS:-$DIM_DATA_DIR/shots}"; mkdir -p "$SHOTS"
PAGES="file://$PWD/tests/pages"
pass=0; fail=0

./target/bundle/Dim.app/Contents/MacOS/dim >"$DIM_DATA_DIR/dim.log" 2>&1 &
PID=$!
cleanup() { $D quit >/dev/null 2>&1 || true; sleep 1; kill $PID 2>/dev/null || true; }
trap cleanup EXIT
for _ in $(seq 1 40); do $D state >/dev/null 2>&1 && break; sleep 0.25; done

# q '<python expr over s>' -> prints the value from current state
q() { $D state | python3 -c "import json,sys; s=json.load(sys.stdin); print($1)"; }
check() { # name, python expr that must be True
  if [ "$(q "$2")" = "True" ]; then pass=$((pass+1)); echo "  ok   $1"
  else fail=$((fail+1)); echo "  FAIL $1"; $D state | head -c 1500; echo; fi
}
settle() { sleep "${1:-0.4}"; }

echo "startup"
check "one start tab" "len(s['tabs'])==1 and s['tabs'][0]['url']=='dim:start'"

echo "palette"
$D cmd palette >/dev/null; settle
check "palette opens focused" "s['palette']['open'] and s['window']['focused']=='Textfield'"
$D type rel >/dev/null; settle
check "fuzzy ranks Reload first" "'Reload' in s['palette']['items'][0]"
check "start page not matched" "not any('⇥' in i for i in s['palette']['items'])"
$D key down >/dev/null; settle
check "arrow moves selection" "s['palette']['selected']==1"
$D key esc >/dev/null; settle
check "esc closes" "not s['palette']['open']"

echo "navigate (reuses start tab)"
$D cmd open-location >/dev/null; settle
$D type ":9" >/dev/null; settle
check "port shortcut suggests localhost" "'localhost:9' in s['palette']['items'][0]"
$D key esc >/dev/null
$D open "$PAGES/links.html" >/dev/null; $D wait 10 >/dev/null; settle
check "test page loaded" "any(t['active'] and t['title']=='Dim test: links' for t in s['tabs'])"
check "status shows url" "'links.html' in s['status']['address']"

echo "find"
$D cmd find >/dev/null; settle
$D type needle >/dev/null; settle 0.8
check "find counts matches" "s['find'] is not None and s['find']['count']==3"
$D key enter >/dev/null; settle 0.5
check "enter advances" "s['find']['index']==2"
$D key esc >/dev/null; settle
check "esc closes find" "not s['palette']['open']"

echo "links (real clicks)"
# Script clicks are popup-blocked like in any browser, so click for real.
click_el() {
  $D eval "JSON.stringify(document.getElementById('$1').getBoundingClientRect())" >/dev/null; settle 0.3
  read -r x y < <($D console | python3 -c "
import json,sys; l=[x for x in json.load(sys.stdin)['console'] if x.startswith('[eval]')][-1]
r=json.loads(json.loads(l[7:])); print(int(r['x']+r['width']/2), int(r['y']+r['height']/2)+63)")
  $D click "$x" "$y" >/dev/null
}
click_el blank; settle 2
check "target=_blank opens a new active tab" "len(s['tabs'])==3 and s['tabs'][2]['active']"
$D cmd prev-tab >/dev/null; settle
check "prev-tab goes back to the links page" "s['tabs'][1]['active']"

echo "downloads + fullscreen"
click_el dl; settle 1.5
check "download saved" "'Downloaded dim-test.txt' in s['status']['notice']"
[ "$(cat "$DIM_DOWNLOAD_DIR/dim-test.txt" 2>/dev/null)" = "hello from dim" ] && { pass=$((pass+1)); echo "  ok   download content"; } || { fail=$((fail+1)); echo "  FAIL download content"; }
click_el fs; settle 2
check "page fullscreen hides chrome" "s['window']['fullscreen']"
$D key esc >/dev/null; settle 3
check "esc leaves fullscreen" "not s['window']['fullscreen']"

echo "devtools (docked)"
$D cmd devtools >/dev/null; settle 3
[ -n "${E2E_DEBUG:-}" ] && q "[(t['title'],t['active'],t['devtools'],t['devtools_connected'],t['sleeping']) for t in s['tabs']], s['window']"
check "devtools docked + connected" "any(t['active'] and t['devtools'] and t['devtools_connected'] for t in s['tabs']) and bool(s['window']['devtools_width'])"
w0=$(q "s['window']['devtools_width']")
$D eval-devtools "console.log('__dim_resize__:' + (window.screenX + 100))" >/dev/null; settle 0.5
check "divider drag resizes pane" "s['window']['devtools_width']!=$w0"
$D shot "$SHOTS/devtools.png" >/dev/null
$D cmd prev-tab >/dev/null; settle 0.5
check "pane hides on a tab without devtools" "s['window']['devtools_width'] is None"
$D cmd next-tab >/dev/null; settle 0.5
check "pane returns with its tab" "s['window']['devtools_width'] is not None"
w=$(q "s['window']['bounds']['width']")
$D click $((w-17)) 75 >/dev/null; settle 1.5
check "× in the devtools header closes it" "not any(t['devtools'] for t in s['tabs']) and s['window']['devtools_width'] is None"
$D cmd devtools >/dev/null; settle 3
# A breakpoint must not leave the page frozen after DevTools closes.
$D eval "setTimeout(()=>{debugger; console.log('resumed-after-debugger')},300) && 1" >/dev/null; settle 1.5
$D cmd devtools >/dev/null; settle 1.5
$D console | grep -q resumed-after-debugger && { pass=$((pass+1)); echo "  ok   paused page resumes on close"; } || { fail=$((fail+1)); echo "  FAIL paused page resumes on close"; }
check "devtools closed, main window alive" "not any(t['devtools'] for t in s['tabs']) and s['window']['devtools_width'] is None"
$D inspect 60 230 >/dev/null; settle 3
check "inspect element opens devtools" "any(t['active'] and t['devtools_connected'] for t in s['tabs'])"
$D shot "$SHOTS/inspect.png" >/dev/null
$D cmd devtools >/dev/null; settle 1

echo "errors"
$D open "https://does-not-exist.invalid/" >/dev/null; $D wait 10 >/dev/null; settle 1
check "load error recorded" "any(t['active'] and t['error'] for t in s['tabs'])"
$D shot "$SHOTS/error.png" >/dev/null

echo "permissions"
$D cmd select-tab-2 >/dev/null; settle 0.5
click_el perm; settle 1
check "prompt shown" "s['prompt'] is not None"
$D shot "$SHOTS/prompt.png" >/dev/null
$D key esc >/dev/null; settle 0.5
check "esc denies prompt" "s['prompt'] is None"

echo "tabs"
n=$(q "len(s['tabs'])")
$D cmd close-tab >/dev/null; settle 0.8
check "close-tab removes one" "len(s['tabs'])==$((n-1))"
$D cmd reopen-closed-tab >/dev/null; settle 0.8
check "reopen restores" "len(s['tabs'])==$n"
$D shot "$SHOTS/tabs.png" >/dev/null

echo "tab management"
before=$(q "[t['id'] for t in s['tabs']]")
$D cmd select-tab-1 >/dev/null; settle 0.3
$D cmd move-tab-right >/dev/null; settle 0.5
check "move-tab-right swaps order" "[t['id'] for t in s['tabs']][:2]==list(reversed($before[:2]))"
for i in $(seq 1 30); do $D open-bg "https://example.com/?n=$i" >/dev/null; done; settle 2
check "30 background tabs open" "len(s['tabs'])>=33"
$D shot "$SHOTS/many-tabs.png" >/dev/null
$D cmd select-tab-1 >/dev/null; settle 0.3
$D cmd close-tabs-to-right >/dev/null; settle 1.5
check "close-tabs-to-right leaves one" "len(s['tabs'])==1"

echo "polish regressions"
$D open "$PAGES/autofocus.html" >/dev/null; $D wait 10 >/dev/null; settle 0.5
$D cmd find >/dev/null; $D type the >/dev/null; settle 0.8
check "find keeps focus on focus-grabbing pages" "s['palette']['text']=='the' and s['find'] and s['find']['count']==2"
$D key esc >/dev/null; settle 0.3
$D open http://httpforever.com/ >/dev/null; $D wait 15 >/dev/null; settle 1
check "http-only sites load (no forced upgrade)" "any(t['active'] and t['url'].startswith('http://') and not t['error'] for t in s['tabs'])"
check "insecure http is flagged" "'not secure' in s['status']['address']"
$D cmd new-tab >/dev/null; $D key esc >/dev/null; $D cmd close-tab >/dev/null; settle 0.3
$D cmd close-other-tabs >/dev/null; settle 0.5; $D cmd close-tab >/dev/null; settle 1.5
$D eval "document.querySelectorAll('a[data-k]').length" >/dev/null; settle 0.4
$D console | grep -qE '\[eval\] [1-9]' && { pass=$((pass+1)); echo "  ok   start page lists recent sites"; } || { fail=$((fail+1)); echo "  FAIL start page lists recent sites"; }
$D cmd select-tab-1 >/dev/null; for u in "$PAGES/links.html" https://example.com/; do $D open "$u" >/dev/null; done; $D wait 10 >/dev/null; settle 0.5

echo "robustness"
# Automatic sleeping must spare a tab with unsent form input.
$D cmd close-other-tabs >/dev/null; settle 0.5
$D open "$PAGES/autofocus.html" >/dev/null; $D wait 10 >/dev/null; settle 0.3
$D eval "(document.getElementById('q').value='draft') && 1" >/dev/null
$D open https://example.com/?idle >/dev/null; $D wait 10 >/dev/null
$D open "$PAGES/links.html" >/dev/null; $D wait 10 >/dev/null; settle 0.5
$D sleep-idle 0 >/dev/null; settle 1.5
check "idle tab sleeps automatically" "any(t['sleeping'] and 'idle' in t['url'] for t in s['tabs'])"
check "tab with a draft in a form is spared" "any(not t['sleeping'] and 'autofocus' in t['url'] for t in s['tabs'])"
# A page that closes itself as the last tab must not leave an empty window.
$D cmd close-other-tabs >/dev/null; settle 0.8
$D eval "window.close()" >/dev/null; settle 1.5
check "window.close() on the last tab leaves a start tab" "len(s['tabs'])==1 and s['tabs'][0]['url']=='dim:start' and s['tabs'][0]['active']"
for u in "$PAGES/links.html" https://example.com/; do $D open "$u" >/dev/null; done; $D wait 10 >/dev/null; settle 0.5

echo "mouse (real clicks on Dim's own UI)"
$D open-bg https://example.com/?m=1 >/dev/null; $D open-bg https://example.com/?m=2 >/dev/null; settle 1.5
TABY=46   # tab bar row: below the 30px top bar + 1px rule
# x of a point inside tab N: panel x + offset (negative offset = from its right edge)
tabx() { q "(lambda b: b[0] + ($2 if $2 >= 0 else b[2] + $2))(s['tabs'][$1]['panel_bounds'])"; }
$D cmd select-tab-1 >/dev/null; settle 0.3
check "top bar drags the window, tab bar doesn't" "s['drag_regions']==[[0,0,s['window']['bounds']['width'],30,1]]"
check "tabs show ⌘N hints in order" "[t['hint'] for t in s['tabs']][:3]==['⌘1','⌘2','⌘3']"
check "active tab shows × in its right slot, others ⌘N" "s['tabs'][0]['slot']=='×' and s['tabs'][1]['slot']=='⌘2'"
$D click "$(tabx 1 80)" $TABY >/dev/null; settle 0.5
check "clicking 2nd tab activates it" "s['tabs'][1]['active']"
n=$(q "len(s['tabs'])")
last=$((n-1)); $D click "$(tabx $last 80)" $TABY >/dev/null; settle 0.5
$D click "$(tabx $last -19)" $TABY >/dev/null; settle 1
check "clicking a tab's × closes it (no crash)" "len(s['tabs'])==$((n-1))"
plus=$(q "(lambda b: b[0] + b[2])(s['tabs'][-1]['panel_bounds']) + 20")
$D click "$plus" $TABY >/dev/null; settle 0.5
check "+ button opens new-tab palette" "s['palette']['open'] and s['palette']['mode']=='NewTab'"
$D key esc >/dev/null; settle 0.3
w=$(q "s['window']['bounds']['width']"); h=$(q "s['window']['bounds']['height']")
$D click $((w-22)) $((h-14)) >/dev/null; settle 0.5
check "status ⌘K button opens palette" "s['palette']['open'] and s['palette']['mode']=='All'"
$D key esc >/dev/null; settle 0.3
$D click 140 $((h-14)) >/dev/null; settle 0.5
check "clicking the url opens the address palette" "s['palette']['open'] and s['palette']['mode']=='Navigate'"
$D key esc >/dev/null; settle 0.3

echo "updates"
$D cmd check-for-updates >/dev/null; settle 1.5
check "update check reports a newer version" "'↑ 99.1.0' in s['status']['info']"
n=$(q "len(s['tabs'])")
$D cmd check-for-updates >/dev/null; settle 1
check "running it again opens the download page" "len(s['tabs'])==$((n+1)) and any('releases/latest' in t['url'] or 'github.com' in t['url'] for t in s['tabs'] if t['active'])"
$D cmd close-tab >/dev/null; settle 0.5

echo "bookmarks + history"
$D open https://example.com/?mark >/dev/null; $D wait 10 >/dev/null; settle 0.5
$D cmd toggle-bookmark >/dev/null; settle 0.4
check "bookmarking shows a star in the status line" "'★' in s['status']['info']"
$D cmd palette >/dev/null; settle 0.3; $D type "mark" >/dev/null; settle 0.4
check "bookmark is a palette command" "any('Bookmark This Page' in i for i in s['palette']['items'])"
$D key esc >/dev/null; settle 0.2
$D cmd new-tab >/dev/null; settle 0.3; $D type "example" >/dev/null; settle 0.4
check "bookmarks are starred in suggestions" "any(i.startswith('★') for i in s['palette']['items'])"
$D key esc >/dev/null; settle 0.2
python3 -c "import json; b=json.load(open('$DIM_DATA_DIR/bookmarks.json')); assert b[0]['url']=='https://example.com/?mark', b" && { pass=$((pass+1)); echo "  ok   bookmark saved to disk"; } || { fail=$((fail+1)); echo "  FAIL bookmark saved to disk"; }
$D cmd toggle-bookmark >/dev/null; settle 0.4
check "toggling again removes it" "'★' not in s['status']['info']"
$D cmd clear-history >/dev/null; settle 0.3
$D cmd new-tab >/dev/null; settle 0.3; $D type "example" >/dev/null; settle 0.4
check "clear history empties suggestions" "len(s['palette']['items'])==1"
$D key esc >/dev/null; settle 0.2

echo "sidebar (vertical tabs)"
$D cmd toggle-vertical-tabs >/dev/null; settle 0.8
check "tabs move to a left sidebar" "s['layout']['vertical_tabs'] and s['layout']['sidebar_visible'] and not s['layout']['tabbar_visible'] and s['layout']['content'][0] > 200"
check "sidebar rows stack vertically" "s['tabs'][1]['panel_bounds'][1] == s['tabs'][0]['panel_bounds'][1] + 30"
$D click 60 80 >/dev/null; settle 0.5
check "clicking a sidebar row activates that tab" "s['tabs'][0]['active']"
$D cmd toggle-sidebar >/dev/null; settle 0.6
check "sidebar hides, page takes the full width" "not s['layout']['sidebar_visible'] and s['layout']['content'][0] == 0"
$D cmd select-tab-2 >/dev/null; settle 0.4
check "shortcuts still switch tabs with the sidebar hidden" "s['tabs'][1]['active']"
$D cmd toggle-sidebar >/dev/null; settle 0.4
$D cmd toggle-vertical-tabs >/dev/null; settle 0.8
check "back to the top tab bar" "s['layout']['tabbar_visible'] and not s['layout']['sidebar_visible'] and s['tabs'][1]['panel_bounds'][1] == 0"

echo "tab sleeping"
for u in https://example.com/?s=1 https://example.com/?s=2; do $D open-bg "$u" >/dev/null; done; settle 3
$D cmd sleep-other-tabs >/dev/null; settle 1
check "background tabs sleep" "all(t['sleeping'] for t in s['tabs'] if not t['active'])"
check "sleeping tabs keep their title" "all(t['title']=='Example Domain' for t in s['tabs'] if 'example.com/?s=' in t['url'])"
$D cmd last-tab >/dev/null; $D wait 10 >/dev/null; settle 0.5
check "waking a tab reloads it" "s['tabs'][-1]['active'] and not s['tabs'][-1]['sleeping'] and s['tabs'][-1]['title']=='Example Domain'"
$D cmd close-other-tabs >/dev/null; settle 1

echo "quit + session"
# The red traffic light closes the window -> quit.
$D click 20 15 >/dev/null; for _ in $(seq 1 40); do kill -0 $PID 2>/dev/null || break; sleep 0.25; done
check_exit() { if kill -0 $PID 2>/dev/null; then fail=$((fail+1)); echo "  FAIL quit hangs"; else pass=$((pass+1)); echo "  ok   quits cleanly"; fi; }
check_exit
python3 -c "import json; s=json.load(open('$DIM_DATA_DIR/session.json')); assert len(s['urls'])==1 and s['bounds'], s" && { pass=$((pass+1)); echo "  ok   session saved"; } || { fail=$((fail+1)); echo "  FAIL session"; }
trap - EXIT

echo; echo "passed $pass, failed $fail   (screenshots: $SHOTS)"
[ "$fail" -eq 0 ]

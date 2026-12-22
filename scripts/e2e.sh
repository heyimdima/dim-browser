#!/bin/bash
# End-to-end checks for Dim. Drives a real instance through its
# control socket in a throwaway profile; never touches the keyboard, the
# mouse, or your own Dim data. Needs no network.
#
#   scripts/e2e.sh              debug build
#   E2E_RELEASE=1 scripts/e2e.sh
#   E2E_ONLY="spaces folders" scripts/e2e.sh   run some sections (startup always runs)
#   E2E_KEEP=1 scripts/e2e.sh          keep the throwaway profile for inspection

cd "$(dirname "$0")/.." || exit 1
HERE=$(pwd)
BUILD=debug; [ -n "$E2E_RELEASE" ] && BUILD=release
if [ "$BUILD" = release ]; then cargo build --release -q || exit 1; else cargo build -q || exit 1; fi
DIMW="$HERE/target/$BUILD/dim"
CTL="$HERE/target/$BUILD/dimctl"

TMP=$(mktemp -d "${TMPDIR:-/tmp}/dim-e2e.XXXXXX")
export DIM_DATA_DIR="$TMP/profile" DIM_DOWNLOAD_DIR="$TMP/downloads"
export DIM_TEST=1 DIM_EPHEMERAL=1
export DIM_TEST_PROMPT=hello DIM_TEST_AUTH=dim:secret DIM_TEST_UPLOAD="$TMP/upload-me.txt"
# Sites asking for the camera or location are refused, so no system prompt appears.
export DIM_TEST_PERMISSION=deny
mkdir -p "$DIM_DATA_DIR" "$DIM_DOWNLOAD_DIR"
HOSTS="$TMP/hosts"; export DIM_TEST_HOSTS="$HOSTS"
# Stands in for Mozilla's add-ons site: `publish VERSION [broken|tampered]`.
export DIM_TEST_ADDONS="file://$TMP/addons"
publish() { python3 - "$TMP/addons" "$@" <<'P'
import hashlib,json,os,sys,zipfile
out,version,how=sys.argv[1],sys.argv[2],(sys.argv[3:] or [""])[0]; os.makedirs(out,exist_ok=True); file=f"{out}/{version}.xpi"
with zipfile.ZipFile(file,"w") as z:
    for d,_,names in os.walk("tests/ext/bridge"):
        for n in names:
            p=os.path.join(d,n); b=open(p,"rb").read()
            if n=="manifest.json": b=json.dumps({**json.loads(b),"version":version}).encode()
            if n=="background.js" and how=="broken": b=b'import "./gone.js";\n'+b
            z.writestr(os.path.relpath(p,"tests/ext/bridge"),b)
sha=hashlib.sha256(open(file,"rb").read()).hexdigest()
if how=="tampered": open(file,"ab").write(b"x")
json.dump({"guid":"{dim-bridge-test}","current_version":{"version":version,"file":{"url":f"file://{file}","hash":"sha256:"+sha}}},open(f"{out}/info.json","w"))
P
}
mkdir -p "$HOSTS"; cp tests/hosts/echo.py "$HOSTS/"
for h in echo:anjgddnidppllmjnjobpkdnamhaojfge stranger:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; do
  printf '{"name":"dim.%s","type":"stdio","path":"%s/echo.py","allowed_origins":["chrome-extension://%s/"],"allowed_extensions":["{dim-bridge-test}"]}' "${h%%:*}" "$HOSTS" "${h#*:}" > "$HOSTS/dim.${h%%:*}.json"
done
echo "upload" > "$DIM_TEST_UPLOAD"

PASS=0; FAIL=0; APP_PID=; SRV_PID=
cleanup() {
  [ -n "$APP_PID" ] && kill "$APP_PID" 2>/dev/null
  [ -n "$SRV_PID" ] && kill "$SRV_PID" 2>/dev/null
  if [ -n "$E2E_KEEP" ]; then echo "kept: $TMP"; else rm -rf "$TMP"; fi
}
trap cleanup EXIT

c() { "$CTL" "$@"; }
q() { "$CTL" "$@" >/dev/null 2>&1; }
# j '<python expression>'  with s = state, a = active tab, T = tabs
j() { "$CTL" state 2>/dev/null | python3 -c "
import json,sys
s=json.load(sys.stdin); T=s['tabs']; a=next((t for t in T if t['active']),{})
print($1)" 2>/dev/null; }
# ev '<js expression>' -> its JSON value
ev() { "$CTL" eval "$1" 2>/dev/null | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin).get("value")))' 2>/dev/null; }
check() { # name expected actual
  if [ "$2" = "$3" ]; then PASS=$((PASS+1)); printf '  ok    %s\n' "$1"
  else FAIL=$((FAIL+1)); printf '  FAIL  %s\n        expected: %s\n        actual:   %s\n' "$1" "$2" "$3"; fi
}
# until '<python expression>' '<expected>' [seconds]
until_is() { local n=$(( ${3:-8} * 10 )); while [ $n -gt 0 ]; do [ "$(j "$1")" = "$2" ] && return 0; sleep 0.1; n=$((n-1)); done; return 1; }
until_ev() { local n=$(( ${3:-8} * 10 )); while [ $n -gt 0 ]; do [ "$(ev "$1")" = "$2" ] && return 0; sleep 0.1; n=$((n-1)); done; return 1; }
loaded() { sleep 0.25; until_is "a.get('loading')" False "${1:-10}"; }
# E2E_ONLY may name several sections, space-separated.
section() { [ -z "$E2E_ONLY" ] || case " $E2E_ONLY " in *" $1 "*) true;; *) false;; esac; }
launch() {
  "$DIMW" "$@" > "$TMP/dim.log" 2>&1 &
  APP_PID=$!
  local n=80; while [ $n -gt 0 ]; do q state && return 0; sleep 0.1; n=$((n-1)); done
  echo "Dim did not start"; cat "$TMP/dim.log"; exit 1
}

# --- test server -----------------------------------------------------------
PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
TLS=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
CERT=; KEY=
if openssl req -x509 -newkey rsa:2048 -nodes -keyout "$TMP/key.pem" -out "$TMP/cert.pem" -days 2 -subj "/CN=127.0.0.1" >/dev/null 2>&1; then
  CERT="$TMP/cert.pem"; KEY="$TMP/key.pem"
fi
python3 "$HERE/tests/server.py" "$PORT" "$TLS" "$CERT" "$KEY" "$HERE/tests/pages" 2>/dev/null &
SRV_PID=$!
W="http://127.0.0.1:$PORT"
n=50; until curl -s -o /dev/null "$W/" || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done

# --- startup ---------------------------------------------------------------
echo "startup"
launch "$W/links.html"
loaded
check "engine is webkit" webkit "$(j "s['engine']")"
check "one tab" 1 "$(j "len(T)")"
check "page title" links "$(j "a['title']")"
check "downloads and extensions buttons are always in the bar" "True True" "$(j "str(s['dl']['button'])+' '+str('You don’t have any extensions yet' in s['ext_menu'])")"
q downloads toggle; sleep 0.3
check "an empty downloads panel says so" "You haven’t downloaded anything yet" "$(j "s['dl']['empty']")"
q downloads toggle; sleep 0.3
check "no updater outside a release build" False "$(j "s['updater']")"
check "address shown" "127.0.0.1:$PORT/links.html" "$(j "s['status']['address']")"

if section palette; then
echo "palette"
q cmd palette
check "palette opens" True "$(j "s['palette']['open']")"
q type relo
check "finds Reload" True "$(j "any(i['title']=='Reload' for i in s['palette']['items'])")"
q key down; q key up
check "arrow keys keep selection valid" 0 "$(j "s['palette']['selected']")"
q key esc
check "esc closes" False "$(j "s['palette']['open']")"
q cmd new-tab; q type "127.0.0.1:$PORT/"
check "typed URL is first suggestion" True "$(j "s['palette']['items'][0]['title'].startswith('Go to')")"
q key enter; loaded
check "enter opens it in a new tab" "2 home" "$(j "str(len(T))+' '+a['title']")"
q cmd open-location
check "open location shows current URL" "$W/" "$(j "s['palette']['text']")"
q settext "$W/two"; q key enter; loaded
check "navigates the same tab" "2 two" "$(j "str(len(T))+' '+a['title']")"
fi

if section navigation; then
echo "navigation"
q open "$W/"; loaded
q eval "location.href='$W/two', 1"; until_is "a['title']" two
q cmd back; until_is "a['title']" home
check "back" home "$(j "a['title']")"
q cmd forward; until_is "a['title']" two
check "forward" two "$(j "a['title']")"
q cmd zoom-in
check "zoom shows in status" True "$(j "'110%' in s['status']['info']")"
q cmd zoom-reset
q cmd close-tab
fi

if section links; then
echo "links, find, errors"
q cmd select-tab-1; N=$(j "len(T)")
q eval "document.getElementById('blank').click(), 1"; until_is "len(T)" $((N+1))
loaded
check "target=_blank opens a tab" "$((N+1)) two" "$(j "str(len(T))+' '+a['title']")"
q cmd close-tab
check "close tab" "$N" "$(j "len(T)")"
q cmd reopen-closed-tab; until_is "len(T)" $((N+1))
check "reopen closed tab" "$((N+1))" "$(j "len(T)")"
q cmd close-tab
q cmd select-tab-1; q cmd find; q type needle
check "find mode" Find "$(j "s['palette']['mode']")"
until_is "s['palette']['find']" "1 of 3" 4
check "find counts the matches" "1 of 3" "$(j "s['palette']['find']")"
q key enter
check "enter steps to the next match" "2 of 3" "$(j "s['palette']['find']")"
q key shift+enter; q key shift+enter
check "shift-enter steps back and wraps" "3 of 3" "$(j "s['palette']['find']")"
q settext zzzznotthere; until_is "s['palette']['find']" "no matches" 4
check "a missing term says so" "no matches" "$(j "s['palette']['find']")"
q key esc
check "find leaves the tab alive" links "$(j "a['title']")"
q open "http://127.0.0.1:1/nothing"; until_is "a['title']" "Can’t open page"
check "error page" "Can’t open page" "$(j "a['title']")"
check "error page keeps the address" "http://127.0.0.1:1/nothing" "$(j "a['url']")"
q cmd close-tab
fi

if section wheel; then
echo "mouse wheel"
q open "$W/two"; loaded
ev 'document.body.style.height="9000px",window.at=[],window.wheels=[],addEventListener("scroll",()=>at.push(scrollY)),addEventListener("wheel",e=>wheels.push([e.clientX/innerWidth,e.clientY/innerHeight]),{passive:true}),1' >/dev/null
q wheel -3; sleep 1
check "a wheel notch scrolls its full distance" 120 "$(ev 'scrollY')"
check "in many small steps, not one jump" true "$(ev 'at.length > 5 && at.every((y,i)=>y-(at[i-1]||0) < 60)')"
check "at the pointer" true "$(ev 'wheels.every(([x,y])=>Math.abs(x-.5)<.02 && Math.abs(y-.5)<.02)')"
q wheel 3; sleep 1
check "and back" 0 "$(ev 'scrollY')"
q cmd close-tab
fi

if section dialogs; then
echo "dialogs, uploads, sign-in, certificates"
q open "$W/prompt.html"; until_is "a['title']" "prompt:hello"
check "prompt() returns the typed value" "prompt:hello" "$(j "a['title']")"
q cmd close-tab
q open "$W/upload.html"; loaded
q eval "document.getElementById('f').click(), 1"; until_is "a['title']" "picked:upload-me.txt"
check "file upload picks a file" "picked:upload-me.txt" "$(j "a['title']")"
q cmd close-tab
q open "$W/auth"; until_is "a['title']" "secret page"
check "HTTP sign-in" "secret page" "$(j "a['title']")"
q cmd close-tab
if [ -n "$CERT" ]; then
  q open "https://127.0.0.1:$TLS/"; until_is "a['title']" "Can’t open page"
  check "untrusted certificate is refused" "Can’t open page" "$(j "a['title']")"
  check "error page offers to proceed" true "$(ev "!!document.querySelector('a[href^=\"dim://cert-proceed\"]')")"
  q eval "document.querySelector('a').click(), 1"; until_is "a['title']" home
  check "proceed anyway loads the page" home "$(j "a['title']")"
  q cmd close-tab
else
  echo "  skip  certificate checks (no openssl)"
fi
q open "$W/links.html"; loaded
q eval "location.href='dim://cert-proceed', 1"; sleep 0.4
check "a web page cannot trigger proceed" links "$(j "a['title']")"
q cmd close-tab
fi

if section downloads; then
echo "downloads"
q cmd select-tab-1
q eval "document.getElementById('dl').click(), 1"
n=40; until [ -f "$DIM_DOWNLOAD_DIR/dim-test.txt" ] || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "download link saves the file" "hello from dim" "$(cat "$DIM_DOWNLOAD_DIR/dim-test.txt" 2>/dev/null)"
q eval "document.getElementById('dl').click(), 1"
n=40; until [ -f "$DIM_DOWNLOAD_DIR/dim-test (2).txt" ] || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "second download does not overwrite" yes "$([ -f "$DIM_DOWNLOAD_DIR/dim-test (2).txt" ] && echo yes)"
q open "$W/attach"
n=40; until [ -f "$DIM_DOWNLOAD_DIR/attached.txt" ] || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "attachment response is saved" attached "$(cat "$DIM_DOWNLOAD_DIR/attached.txt" 2>/dev/null)"
check "downloads are listed" True "$(j "any(d[0]=='attached.txt' for d in s['downloads'])")"
q cmd close-tab
q open "$W/slow"; until_is "len(s['downloading'])" 1
until_is "s['downloading'][0][1] not in ('', '0%')" True 6
check "a running download shows its progress" True "$(j "'↓ slow.bin' in s['status']['info'] and s['downloading'][0][1].endswith('%')")"
q cmd palette
check "the palette offers to cancel it" True "$(j "s['palette']['items'][0]['title'].startswith('Cancel Download: slow.bin')")"
q key enter; sleep 0.4
check "cancelling pauses it and keeps what has arrived" "0 yes" "$(j "len(s['downloading'])") $([ -s "$DIM_DOWNLOAD_DIR/slow.bin" ] && echo yes || echo no)"
q cmd close-tab
for n in 1 2 3 4 5 6 7 8; do q open "$W/attach"; sleep 0.35; q cmd close-tab; done
until_is "len(s['downloads'])>=9" True 6
q downloads toggle; sleep 0.3
check "a long list scrolls instead of being cut off" True "$(j "len(s['dl']['rows'])>=10 and s['dl']['scroll'][0] > s['dl']['scroll'][1] > 0")"
check "the panel lists the paused download first" "True stopped slow.bin True" "$(j "str(s['dl']['open'])+' '+' '.join(s['dl']['rows'][0][:2])+' '+str(s['dl']['rows'][0][2].startswith('Paused at'))")"
check "and finished ones with their size" True "$(j "any(r[0]=='done' and r[1]=='attached.txt' and r[2]=='8 bytes' for r in s['dl']['rows'])")"
check "the extensions list offers to add one" True "$(j "'Add Unpacked Extension…' in s['ext_menu']")"
q downloads act 0; until_is "len(s['downloading'])" 1
until_is "'/s' in s['dl']['rows'][0][2] and not s['dl']['rows'][0][2].endswith(' 0 bytes/s')" True 6
check "resume continues it and shows the speed" "active slow.bin True" "$(j "s['dl']['rows'][0][0]+' '+s['dl']['rows'][0][1]+' '+str('/s' in s['dl']['rows'][0][2])")"
check "the paused entry is gone while it runs" 0 "$(j "sum(1 for r in s['dl']['rows'] if r[0]=='stopped')")"
until_is "len(s['downloading'])" 0 12
check "the resumed file is complete" 4000000 "$(stat -f %z "$DIM_DOWNLOAD_DIR/slow.bin" 2>/dev/null)"
check "and is not padded or damaged" 1 "$(python3 -c "print(len(set(open('$DIM_DOWNLOAD_DIR/slow.bin','rb').read())))")"
q open "$W/slow"; until_is "len(s['downloading'])" 1; q cmd close-tab
q downloads act 0; sleep 0.5
check "cancel from the panel" "stopped 0" "$(j "s['dl']['rows'][0][0]+' '+str(len(s['downloading']))")"
q downloads toggle; until_is "s['dl']['open']" False 3
check "the panel closes" False "$(j "s['dl']['open']")"
fi

if section tabs; then
echo "tabs"
while [ "$(j "len(T)")" -gt 1 ]; do q cmd select-tab-2; q cmd close-tab; done
q open "$W/"; loaded; q open "$W/two"; loaded
check "three tabs" 3 "$(j "len(T)")"
q cmd select-tab-1; check "select tab 1" links "$(j "a['title']")"
q cmd next-tab;     check "next tab" home "$(j "a['title']")"
q cmd prev-tab;     check "previous tab" links "$(j "a['title']")"
q cmd last-tab;     check "last tab" two "$(j "a['title']")"
q cmd move-tab-left
check "move tab left" "links two home" "$(j "' '.join(t['title'] for t in T)")"
q drag-hold 0 60 45
check "a dragged tab shows a preview under the pointer" True "$(j "s['dragging']")"
q drag-tab 0 600 45
check "and the preview goes away on release" False "$(j "s['dragging']")"
check "drag reorders in the top bar" "two home links" "$(j "' '.join(t['title'] for t in sorted(T,key=lambda t:t['x']))")"
q hover 0
check "hover shows the close button" True "$(j "T[0]['close_visible']")"
q unhover 0
q cmd duplicate-tab; loaded
check "duplicate tab" 4 "$(j "len(T)")"
q cmd close-tab
fi

if section extras; then
echo "palette commands, history, site data, moving tabs"
q cmd palette; q settext "new window"
check "the palette can open windows" "New Window" "$(j "s['palette']['items'][0]['title']")"
q settext "settings"
check "settings is labelled plainly" True "$(j "any(i['title']=='Settings…' for i in s['palette']['items'])")"
q settext "cache"
check "the dead cache command is gone" False "$(j "any('HTTP Cache' in i['title'] for i in s['palette']['items'])")"
q key esc
N=$(j "len(T)")
q cmd select-tab-1; q cmd view-source; until_is "len(T)" $((N+1)); sleep 0.4
check "view source opens the markup in a tab" True "$(j "a['title'].startswith('Source of')")"
check "and shows it as text" true "$(ev "document.querySelector('pre').textContent.includes('<title>')")"
q cmd close-tab
q cmd select-tab-1; q cmd sleep-other-tabs
check "sleep other tabs unloads the rest" True "$(j "all(t['sleeping'] for t in T if not t['active'] and t['url'])")"
q cmd select-tab-2; loaded
check "a sleeping tab wakes when shown" False "$(j "a['sleeping'] or a['title']==''")"
q cmd select-tab-1
# history page
q cmd history; until_is "a['title']" History
check "history opens as a page" "History dim://history" "$(j "a['title']+' '+a['url']")"
ROWS=$(ev "document.querySelectorAll('.row').length")
check "it lists visited pages" True "$([ "$ROWS" -ge 2 ] && echo True)"
q eval "document.querySelector('.x').click(), 1"; until_ev "document.querySelectorAll('.row').length" $((ROWS-1)) 4
check "× forgets one page" $((ROWS-1)) "$(ev "document.querySelectorAll('.row').length")"
q eval "(document.getElementById('q').value='zzzz-none', document.getElementById('q').dispatchEvent(new Event('input')), 1)"
check "the search box filters" '"Nothing matches."' "$(ev "document.querySelector('.empty').textContent")"
q cmd close-tab
q cmd select-tab-1; q eval "location.href='dim://history-clear', 1"; sleep 0.4
q cmd history; until_is "a['title']" History
check "a web page cannot clear history" True "$([ "$(ev "document.querySelectorAll('.row').length")" -ge 1 ] && echo True)"
q eval "document.getElementById('clear').click(), 1"; until_ev "document.querySelectorAll('.row').length" 0 4
check "Clear all empties it" '"No history yet."' "$(ev "document.querySelector('.empty').textContent")"
q cmd close-tab
# site data
q open "$W/"; loaded
q eval "(localStorage.setItem('k','v'), 1)"
check "a page can store data" '"v"' "$(ev "localStorage.getItem('k')")"
q cmd clear-site-data; until_is "'cleared data' in s['status']['info']" True 5; loaded
check "clearing this site's data removes it" null "$(ev "localStorage.getItem('k')")"
q cmd close-tab
# moving tabs
q space new Tmp; q space switch 0
I=$(j "next(i for i,t in enumerate(T) if t['title']=='home')")
q tab move-space "$I" 1
check "a tab can be moved to another space" "1 0" "$(j "str(next(t['space'] for t in T if t['title']=='home'))+' '+str(s['spaces']['active'])")"
q space switch 1
I=$(j "next(i for i,t in enumerate(T) if t['title']=='home')")
CX=$(j "int(s['spaces']['chips'][0][0])"); CY=$(j "int(s['spaces']['chips'][0][1])")
q drag-hold "$I" "$CX" "$CY"
check "a tab held over a space lights that space up" 0 "$(j "s['spaces']['drop']")"
q drag-tab "$I" "$CX" "$CY"
check "and the highlight clears on release" -1 "$(j "s['spaces']['drop']")"
check "dragging a tab onto a space moves it there" 0 "$(j "next(t['space'] for t in T if t['title']=='home')")"
q space switch 0; q space delete 1
while [ "$(j "sum(1 for t in T if t['url']=='')")" -gt 0 ]; do q click tab "$(j "next(i for i,t in enumerate(T) if t['url']=='')")"; q cmd close-tab; done
MAIN=$(j "s['window']['number']"); N=$(j "len(T)")
I=$(j "next(i for i,t in enumerate(T) if t['title']=='home')")
q tab move-window "$I" new; sleep 0.8
check "a tab can be moved to a new window" "2 1 home" "$(j "str(s['windows']['count'])+' '+str(len(T))+' '+a['title']")"
q tab move-window 0 "$MAIN"; sleep 0.8
check "moving it back closes the emptied window" "1 $N" "$(j "str(s['windows']['count'])+' '+str(len(T))")"
check "and the page was never reloaded" home "$(j "a['title']")"
fi

if section sidebar; then
echo "sidebar"
q cmd toggle-sidebar
check "sidebar docks and the page makes room" "True 280" "$(j "str(s['layout']['vertical'])+' '+str(int(s['layout']['content_x']))")"
q drag-sidebar 360
check "drag resizes it" 360 "$(j "int(s['layout']['content_x'])")"
q drag-sidebar 40
check "width is clamped" 160 "$(j "int(s['layout']['content_x'])")"
q drag-sidebar 280
q cmd toggle-sidebar
check "hidden sidebar gives the page the window, less its margin" "False 8" "$(j "str(s['layout']['sidebar'])+' '+str(int(s['layout']['content_x']))")"
q peek
check "edge hover floats it over the page" "True 8" "$(j "str(s['layout']['floating'])+' '+str(int(s['layout']['content_x']))")"
q unpeek
check "leaving hides it" False "$(j "s['layout']['floating']")"
q cmd toggle-vertical-tabs
check "back to the top bar" False "$(j "s['layout']['vertical']")"
fi

if section settings; then
echo "settings"
q settings open; sleep 0.3
check "Settings is in the Dim menu with its shortcut" True "$(j "'Settings… ⌘,' in s['app_menu']")"
check "settings window opens" True "$(j "s['settings']['open']")"
check "it has five panes, starting on General" "General Search Privacy Extensions Advanced 0" "$(j "' '.join(s['settings']['panes'])+' '+str(s['settings']['pane'])")"
q settings pane 2
check "panes switch" 2 "$(j "s['settings']['pane']")"
check "an empty extensions pane says so and offers to add one" True "$(j "'Add an Unpacked Extension' in s['settings']['extensions']")"
q settings set tabs sidebar
check "choosing Sidebar moves the tabs" "True 280" "$(j "str(s['layout']['vertical'])+' '+str(int(s['layout']['content_x']))")"
q settings set sidebar off
check "unticking keeps the sidebar closed" 8 "$(j "int(s['layout']['content_x'])")"
q settings set sidebar on; q settings set tabs top
check "back to the top bar" False "$(j "s['layout']['vertical']")"
q settings set motion off
check "animations can be switched off" False "$(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/config.json'))['motion'])")"
q settings set motion on
check "spaces always show their names" True "$(j "s['spaces']['names']")"
q settings set search 1
q cmd palette; q type "rust lang"
check "the search engine changes" True "$(j "s['palette']['items'][0]['title'].startswith('Search Duckduckgo')")"
q key esc; q settings set search 0
q settings set block off
check "blocking can be switched off" False "$(j "s['blocker']['on']")"
q settings set block on
check "settings are saved to config.json" "True https://www.google.com/search?q=" "$(python3 -c "import json; c=json.load(open('$DIM_DATA_DIR/config.json')); print(c['block_trackers'], c['search_url'])")"
# (The camera and microphone APIs only exist in the bundled app, which
# declares why it wants them, so this checks the location path.)
L="http://localhost:$PORT"
q open "$L/perm.html"; loaded
q eval "ask('location'), 1"; until_is "a['title'].startswith('location:')" True 8
check "a refused location request fails in the page" True "$(j "a['title'].startswith('location:') and a['title']!='location:granted'")"
check "and the answer is remembered for the site" "[['$L', 'location', False]]" "$(j "s['permissions']")"
q eval "document.title='again'; ask('location'), 1"; until_is "a['title'].startswith('location:')" True 8
check "a remembered answer is reused" 1 "$(j "len(s['permissions'])")"
q settings forget 0
check "removing it in Settings makes the site ask again" 0 "$(j "len(s['permissions'])")"
q cmd close-tab
q settings close
check "settings window closes" False "$(j "s['settings']['open']")"
fi

if section spaces; then
echo "spaces"
N=$(j "len(T)")
q space new Work
check "new space is active and has its own tab" "1 Work 1" "$(j "str(s['spaces']['active'])+' '+s['spaces']['list'][1]['name']+' '+str(sum(1 for t in T if t['space']==1))")"
check "other space's tabs are hidden" 0 "$(j "sum(1 for t in T if t['space']==0 and t['shown'])")"
q open "$W/two"; loaded
q space swipe 80
check "swipe right goes to the previous space" 0 "$(j "s['spaces']['active']")"
q space swipe -80
check "swipe left goes to the next space" 1 "$(j "s['spaces']['active']")"
sleep 0.3; q space wheel 0.1
check "one wheel notch up goes to the previous space" 0 "$(j "s['spaces']['active']")"
sleep 0.3; q space wheel -0.1
check "one wheel notch down goes to the next space" 1 "$(j "s['spaces']['active']")"
check "space remembers its tab" two "$(j "a['title']")"
q space rename 1 Office
check "rename" Office "$(j "s['spaces']['list'][1]['name']")"
SIZE=$(j "str(s['window']['bounds']['width'])+'x'+str(s['window']['bounds']['height'])")
q title-double-click; sleep 0.6
check "double-clicking the top bar fills the screen" True "$(j "s['window']['bounds']['width']>1280 or s['window']['bounds']['height']>820")"
q title-double-click; sleep 0.6
check "double-clicking again restores the size" "$SIZE" "$(j "str(s['window']['bounds']['width'])+'x'+str(s['window']['bounds']['height'])")"
q space delete 1
check "delete moves its tabs to the neighbour" "1 True" "$(j "str(len(s['spaces']['list']))+' '+str(all(t['space']==0 for t in T))")"
while [ "$(j "len(T)")" -gt "$N" ]; do q cmd last-tab; q cmd close-tab; done
fi

if section folders; then
echo "folders"
q cmd select-tab-1
q folder new Dev
check "new folder" "Dev True" "$(j "s['folders'][0]['name']+' '+str(s['folders'][0]['open'])")"
FID=$(j "s['folders'][0]['id']")
HOME_I=$(j "next(i for i,t in enumerate(T) if t['title']=='home')")
q drag-tab "$HOME_I" 60 45
check "dragging onto the folder chip keeps the tab there" "$FID" "$(j "next(t['folder'] for t in T if t['title']=='home')")"
HOME_I=$(j "next(i for i,t in enumerate(T) if t['title']=='home')")
q click tab "$HOME_I"; loaded
q eval "location.href='$W/two', 1"; until_is "a['title']" two
q cmd close-tab; sleep 0.3
check "closing a folder tab puts it to sleep at its kept address" "True $W/ home" "$(j "next(str(t['sleeping'])+' '+t['url']+' '+t['title'] for t in T if t['folder'])")"
FI=$(j "next(i for i,t in enumerate(T) if t['folder'])")
q click tab "$FI"; q cmd reload; until_is "a['title']" home
check "reload right after waking it loads its address" "home $W/" "$(j "a['title']+' '+a['url']")"
q cmd select-tab-2
q folder toggle "$FID"
check "collapsing hides its tabs" False "$(j "next(t['shown'] for t in T if t['folder'])")"
q folder toggle "$FID"
q cmd toggle-vertical-tabs
check "folder shows in the sidebar too" True "$(j "next(t['shown'] for t in T if t['folder'])")"
q cmd toggle-vertical-tabs
q folder rename "$FID" Tools
check "rename folder" Tools "$(j "s['folders'][0]['name']")"
q cmd new-folder
NEW=$(j "s['naming']['id']")
check "a new folder is named in its row" "New Folder True" "$(j "s['naming']['text']+' '+str(s['naming']['focused'])")"
q folder type Reading list; q folder end
check "the typed name is kept" "Reading list None" "$(j "s['folders'][-1]['name']+' '+str(s['naming'])")"
q folder name "$NEW"; q folder type Nope; q folder cancel
check "Escape keeps the old name" "Reading list" "$(j "s['folders'][-1]['name']")"
q folder name "$NEW"; q folder type Later; q cmd palette; sleep 0.3
check "typing elsewhere keeps it too" "Later None True" "$(j "s['folders'][-1]['name']+' '+str(s['naming'])+' '+str(s['palette']['open'])")"
q key esc; q folder delete "$NEW"
KEPT=$(j "sum(1 for t in T if t['folder'])")
q open "$W/two"; loaded
q drag-tab "$(j "next(i for i,t in enumerate(T) if t['active'])")" 60 45
two() { j "next((i for i,t in enumerate(T) if t['folder'] and t['title']=='two'),-1)"; }
q click close "$(two)"; sleep 0.3
check "closing a folder tab once only puts it to sleep" True "$(j "T[$(two)]['folder']==$FID and T[$(two)]['sleeping']")"
ACTIVE=$(j "a['id']")
q click close "$(two)"; sleep 0.3
check "closing it again takes it out of the folder" "-1 $KEPT" "$(two) $(j "sum(1 for t in T if t['folder'])")"
check "without leaving the page on show" "$ACTIVE" "$(j "a['id']")"
fi

if section blocker; then
echo "content blocker"
q cmd select-tab-1; q cmd reload; loaded
q eval "fetch('https://ad.doubleclick.net/x',{mode:'no-cors'}).catch(()=>0), 1"
until_is "a['blocked']>=1" True 5
check "tracker request is blocked and counted" True "$(j "a['blocked']>=1")"
check "status line shows the count" True "$(j "'blocked' in s['status']['info']")"
fi

if section extensions; then
echo "extensions"
q ext add "$HERE/tests/ext/hello"; until_is "len(s['extensions'])" 1
check "extension is added after consent" "Dim Test Extension" "$(j "s['extensions'][0]")"
check "and the list no longer says there are none" "True False" "$(j "str('Dim Test Extension' in s['ext_menu'])+' '+str('You don’t have any extensions yet' in s['ext_menu'])")"
q open "$W/"; loaded
until_ev "document.documentElement.dataset.dimExt" '"content-script-ran"' 5
check "content script runs" '"content-script-ran"' "$(ev "document.documentElement.dataset.dimExt")"
until_ev "(document.documentElement.dataset.dimBg||'').includes('background')" true 5
check "background script answers and sees tabs" true "$(ev "JSON.parse(document.documentElement.dataset.dimBg).tabCount >= 2")"
q click ext 0; sleep 0.5
check "popup click does not crash" True "$(j "len(T)>0")"
# An extension's own page opens in a tab; websites it leads to need another.
extpage() { q ext popup-eval 'chrome.tabs.create({url:chrome.runtime.getURL("page.html")}),1'; until_is "a['title']" "extension page" 5; }
extpage
ev "window.r={},['query-active-status','copy-to-clipboard','nonsense'].forEach(n=>chrome.runtime.sendNativeMessage('',{name:n,data:JSON.stringify({maximumIdleTimeInSeconds:1e9,value:'x',concealed:true})}).then(v=>r[n]=String(v),()=>r[n]='refused')),window.p=chrome.runtime.connectNative(''),p.onMessage.addListener(m=>r.lock=m.name),1" >/dev/null
for i in $(seq 30); do case "$(ev "Object.keys(r).length")" in *3*) break;; esac; sleep 0.1; done
answers=$(ev "r['query-active-status']+' '+r['copy-to-clipboard']+' '+r.nonsense")
# On a locked Mac the honest answer is "locked".
case "$answers" in *"locked true refused"*) answers=${answers/locked/active};; esac
case "$answers" in *"active true refused"*) answers=yes;; esac
check "messages to a companion app are answered" yes "$answers"
q ext lock; for i in $(seq 30); do case "$(ev "String(r.lock)")" in *lockMonitor*) break;; esac; sleep 0.1; done
case "$(ev "String(r.lock)")" in *lockMonitorNotification*) told=yes;; *) told=no;; esac
check "extensions are told when to lock" yes "$told"
# Desktop programs, as Chrome runs them; the second does not list this extension.
ev "window.h={},[['dim.echo','a'],['dim.stranger','b'],['dim.missing','c']].forEach(([n,k])=>{const p=chrome.runtime.connectNative(n);p.onMessage.addListener(m=>{h[k]=m.heard.n+' '+m.from;p.disconnect()});p.onDisconnect.addListener(()=>h[k]=h[k]||'refused');try{p.postMessage({n:7})}catch(e){h[k]='refused'}}),1" >/dev/null
for i in $(seq 50); do case "$(ev "Object.keys(h).length")" in *3*) break;; esac; sleep 0.1; done
case "$(ev "h.a+'|'+h.b+'|'+h.c")" in *"7 chrome-extension://anjgddnidppllmjnjobpkdnamhaojfge/|refused|refused"*) hosts=yes;; *) hosts=$(ev "JSON.stringify(h)");; esac
check "a desktop program answers only extensions it lists" yes "$hosts"
for i in $(seq 30); do pgrep -f "$HOSTS/echo.py" >/dev/null || break; sleep 0.1; done
check "and quits when the extension hangs up" 0 "$(pgrep -f "$HOSTS/echo.py" | wc -l | tr -d ' ')"
ev "location.href='$W/two',1" >/dev/null; until_is "a['title']" two 5
check "an extension's page can send you to a website" "two True" "$(j "a['title']+' '+str(any(t['title']=='extension page' for t in T))")"
q cmd close-tab; q click tab "$(j "next(i for i,t in enumerate(T) if t['title']=='extension page')")"
ev "window.open('$W/two'),1" >/dev/null; until_is "a['title']" two 5
check "or open one in a new window" two "$(j "a['title']")"
q cmd close-tab; q click tab "$(j "next(i for i,t in enumerate(T) if t['title']=='extension page')")"
q cmd open-location; q settext "$W/two"; q key enter; until_is "a['title']" two 5
check "an address typed on its page loads" "two True" "$(j "a['title']+' '+str(any(t['title']=='extension page' for t in T))")"
q cmd close-tab; q click tab "$(j "next(i for i,t in enumerate(T) if t['title']=='extension page')")"; q cmd close-tab
q settings open; q settings pane 3; sleep 0.3
check "the Extensions pane lists it" True "$(j "'Dim Test Extension' in s['settings']['extensions']")"
q settings ext-toggle 0
check "unticking it there switches it off" "0 False" "$(j "str(len(s['extensions']))+' '+str(s['ext_items'][0]['enabled'])")"
q settings ext-toggle 0; until_is "len(s['extensions'])" 1
check "ticking it switches it back on" 1 "$(j "len(s['extensions'])")"
q settings close
# Its page keeps a desktop program running until it is switched off.
q click ext 0; for i in $(seq 40); do c ext popup-eval 1 2>/dev/null | grep -q '"ok":true' && break; sleep 0.1; done
q ext popup-eval 'chrome.tabs.create({url:chrome.runtime.getURL("page.html")}),1'; until_is "a['title']" "extension page" 5
ev "window.k=chrome.runtime.connectNative('dim.echo'),k.postMessage({n:1}),1" >/dev/null
echoes() { pgrep -f "$HOSTS/echo.py" | wc -l | tr -d ' '; }
for i in $(seq 40); do [ "$(echoes)" = 1 ] && break; sleep 0.1; done; before=$(echoes)
ev "chrome.runtime.sendNativeMessage('',{name:'background-started'}),1" >/dev/null
for i in $(seq 40); do [ "$(echoes)" = 0 ] && break; sleep 0.1; done
check "a restarted extension hangs up its old programs" "1 0" "$before $(echoes)"
ev "window.k=chrome.runtime.connectNative('dim.echo'),k.postMessage({n:1}),1" >/dev/null
for i in $(seq 40); do [ "$(echoes)" = 1 ] && break; sleep 0.1; done; before=$(echoes)
q cmd close-tab
q ext toggle 0; for i in $(seq 40); do [ "$(echoes)" = 0 ] && break; sleep 0.1; done
check "switching it off hangs up too" "1 0" "$before $(echoes)"
check "disable unloads it" "0 False" "$(j "str(len(s['extensions']))+' '+str(s['ext_items'][0]['enabled'])")"
q ext panel
check "the extensions panel lists it, and ways to add more" "True Dim Test Extension: Off True" "$(j "str(s['ext_panel']['open'])+' '+s['ext_panel']['rows'][0]+' '+str('Add Unpacked Extension…' in s['ext_panel']['rows'])")"
q ext switch 0; until_is "len(s['extensions'])" 1
check "its switch turns it on, and the open panel says so" "Dim Test Extension: On" "$(j "s['ext_panel']['rows'][0]")"
q ext panel; until_is "s['ext_panel']['open']" False 3
check "the panel closes" False "$(j "s['ext_panel']['open']")"
check "enable loads it again" 1 "$(j "len(s['extensions'])")"
q ext panel; q ext open 0; for i in $(seq 40); do c ext popup-eval 1 2>/dev/null | grep -q '"ok":true' && break; sleep 0.1; done
check "clicking its row closes the panel and opens it" "True False" "$(c ext popup-eval 1 2>/dev/null | grep -q '"ok":true' && echo True || echo False) $(j "s['ext_panel']['open']")"
q ext panel; q ext cross 0; until_is "len(s['extensions'])" 0
check "its cross removes it from the open panel" "0 0 False" "$(j "str(len(s['extensions']))+' '+str(len(s['ext_items']))+' '+str(any('Dim Test' in r for r in s['ext_panel']['rows']))")"
q ext panel; until_is "s['ext_panel']['open']" False 3
q ext add "$HERE/tests/ext/hello"; until_is "len(s['extensions'])" 1
check "and it can be added again" 1 "$(j "len(s['ext_items'])")"
fi

if section windows; then
echo "windows"
MAIN=$(j "s['window']['number']"); MAIN_TABS=$(j "len(T)")
q window new; sleep 0.8
check "a new window opens with its own fresh tab" "2 1" "$(j "str(s['windows']['count'])+' '+str(len(T))")"
SECOND=$(j "s['window']['number']")
q open "$W/two?second"; loaded
q space new Scratch
check "its tabs and spaces are its own" "2 Scratch" "$(j "str(len(s['spaces']['list']))+' '+s['spaces']['list'][1]['name']")"
q window focus "$MAIN"
check "the first window is untouched" "$MAIN_TABS False" "$(j "str(len(T))+' '+str(any(x['name']=='Scratch' for x in s['spaces']['list']))")"
q cmd toggle-sidebar; q window focus "$SECOND"
check "a shared setting applies to every window" True "$(j "s['layout']['vertical']")"
q cmd toggle-vertical-tabs
q window private; sleep 0.8
check "a private window is marked private" "3 True" "$(j "str(s['windows']['count'])+' '+str(s['windows']['private'])")"
q open "$W/two?private-visit"; loaded
check "it loads pages" two "$(j "a['title']")"
q window close; sleep 0.6
check "closing it leaves the others" 2 "$(j "s['windows']['count']")"
q window focus "$MAIN"
fi

# --- start page and first-run tour ------------------------------------------
if section pages; then
echo "frame rate"
q open "$W/two"; until_is "a['title']" two
RATE=$("$CTL" display-rate | python3 -c 'import json,sys; print(json.load(sys.stdin)["value"])')
ev '(()=>{const d=[];let l=performance.now();const f=()=>{const n=performance.now();d.push(n-l);l=n;if(d.length<90)requestAnimationFrame(f);else window.fast=1000/d.sort((a,b)=>a-b)[45]};requestAnimationFrame(f);return 1})()' >/dev/null
until_ev 'window.fast>0' true 5
check "pages draw as often as the display ($RATE Hz)" true "$(ev "window.fast>$RATE*0.75")"

echo "start page and tour"
BEFORE=$(j "len(T)"); WAS=$(j "s['layout']['vertical']")
q cmd welcome; until_is "a['title']" "Welcome to Dim" 5
check "the tour opens in a tab" "Welcome to Dim" "$(j "a['title']")"
ev 'document.getElementById("side").click(),1' >/dev/null; sleep 0.3
check "choosing the sidebar applies at once" True "$(j "s['layout']['vertical']")"
ev 'document.getElementById("open").click(),1' >/dev/null; sleep 0.3
check "the tour can hide the sidebar" False "$(j "s['layout']['sidebar']")"
ev 'document.getElementById("open").click(),1' >/dev/null; sleep 0.3
check "and keep it open again" True "$(j "s['layout']['sidebar']")"
ev 'document.getElementById("top").click(),1' >/dev/null; sleep 0.3
check "and so does choosing the top bar" False "$(j "s['layout']['vertical']")"
[ "$WAS" = True ] && { ev 'document.getElementById("side").click(),1' >/dev/null; sleep 0.3; }
inkj() { $CTL ink "$@" | python3 -c "import json,sys;s=json.load(sys.stdin);print(s['shown'],s['tone'])"; }
ev 'document.getElementById("next").click(),1' >/dev/null
check "a tour opened later pours nothing by itself" "False plain" "$(inkj)"
ev 'document.querySelector("#inks [data-i=\"5\"]").click(),1' >/dev/null; sleep 0.8
check "picking an ink dresses the window" "True day" "$(inkj)"
check "and the page's text follows it" '"day"' "$(ev 'document.documentElement.className')"
HAD=$(find "$DIM_DATA_DIR" -path '*ink/*.jpg'); ev 'document.querySelector("main").dispatchEvent(new MouseEvent("click",{bubbles:true,clientX:500,clientY:300})),1' >/dev/null; sleep 0.8
check "a click on the page adds a drop" yes "$([ "$(find "$DIM_DATA_DIR" -path '*ink/*.jpg')" != "$HAD" ] && echo yes || echo no)"
ev 'document.querySelector("#inks [data-i=\"-1\"]").click(),1' >/dev/null; sleep 0.4
check "None goes back to plain" "False plain" "$(inkj)"
ev 'document.querySelector("#engines [data-i=\"1\"]").click(),1' >/dev/null; sleep 0.3
check "a search engine can be chosen" "https://duckduckgo.com/?q=" "$(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/config.json'))['search_url'])")"
ev 'document.querySelector("#engines [data-i=\"0\"]").click(),1' >/dev/null; sleep 0.3
ev 'document.getElementById("skip").click(),1' >/dev/null; until_is "a['title']" "New Tab" 5
check "skipping lands on the start page" true "$(ev 'document.getElementById("q") !== null')"
check "which lists the sites visited most" true "$(ev 'document.querySelectorAll(".site").length > 0')"
ev "location.href='dim://go?q='+encodeURIComponent('127.0.0.1:$PORT/two'),1" >/dev/null; until_is "a['title']" two 5
check "its search box goes to an address" "$W/two" "$(j "a['url']")"
q cmd close-tab
check "nothing is left behind" "$BEFORE" "$(j "len(T)")"
fi

# --- quit and restore ------------------------------------------------------
if section session; then
echo "quit and restore"
q open "$W/iconpage"; loaded; until_is "a['icon']" True 5
q space new Later; q open "$W/two"; loaded
BEFORE=$(j "str(len(s['spaces']['list']))+' '+str(len(s['folders']))+' '+str(len(s['ext_items']))")
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "quit removes the socket" no "$([ -S "$DIM_DATA_DIR/dim.sock" ] && echo yes || echo no)"
check "a private window leaves no history" 0 "$(grep -c "private-visit" "$DIM_DATA_DIR/history.json")"
launch
sleep 0.8
check "every window comes back" 2 "$(j "s['windows']['count']")"
# The checks below are about the first window: find it by its space.
for n in $(j "' '.join(map(str, s['windows']['numbers']))"); do q window focus "$n"; [ "$(j "any(x['name']=='Later' for x in s['spaces']['list'])")" = True ] && break; done
check "the second window kept its own space and page" True "$(q window focus "$(j "next(n for n in s['windows']['numbers'] if n != s['window']['number'])")"; R=$(j "any(x['name']=='Scratch' for x in s['spaces']['list']) and any('second' in t['url'] for t in T)"); for n in $(j "' '.join(map(str, s['windows']['numbers']))"); do q window focus "$n"; [ "$(j "any(x['name']=='Later' for x in s['spaces']['list'])")" = True ] && break; done; echo "$R")"
check "spaces, folders and extensions come back" "$BEFORE" "$(j "str(len(s['spaces']['list']))+' '+str(len(s['folders']))+' '+str(len(s['ext_items']))")"
check "the active space and tab come back" "Later two" "$(j "s['spaces']['list'][s['spaces']['active']]['name']+' '+a['title']")"
check "other tabs wait unloaded" True "$(j "all(t['sleeping'] for t in T if not t['active'])")"
check "folder tab keeps its folder" True "$(j "any(t['folder'] for t in T)")"
check "a sleeping tab keeps its site icon" "True True" "$(j "next(str(t['sleeping'])+' '+str(t['icon']) for t in T if t['title']=='iconpage')")"
check "finished downloads are remembered" True "$(j "any(d[0]=='attached.txt' for d in s['downloads'])")"
q downloads toggle; sleep 0.3
check "and so is the paused one, still resumable" True "$(j "any(r[0]=='stopped' and r[1].startswith('slow') and r[2].startswith('Paused at') for r in s['dl']['rows'])")"
q downloads toggle
fi

if section addons; then
echo "1Password's extension"
EXT="$DIM_DATA_DIR/extensions"
# Relaunch, as if it were time to look for updates.
again() { q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; rm -f "$EXT/1password-app.checked"; launch; }
# Wait for a file the background check leaves behind.
wait_for() { local n=100; until [ -e "$1" ] || [ $n = 0 ]; do sleep 0.1; n=$((n-1)); done; }
RAN="socket+idle+download+notify+0+false+program"
publish 1.0 tampered; q ext bridge; sleep 2
check "a download that fails its checksum is refused" "0 no" "$(j "len(s['extensions'])") $([ -e "$EXT/1password-app" ] && echo yes || echo no)"
publish 1.0; q ext bridge; until_is "a.get('url','').split('?')[-1]" "1.0+$RAN" 12
check "it is fetched and runs with what WebKit lacks" "1.0+$RAN" "$(j "a['url'].split('?')[-1]")"
check "its download is saved" from-extension "$(cat "$DIM_DOWNLOAD_DIR/ext-saved.txt" 2>/dev/null)"
# late.css is not there at first, as if loading it had failed.
q eval "(()=>{const f=document.createElement('iframe');f.id='box';f.src='/inline/box/box.html';document.body.append(f);return 1})()" >/dev/null; sleep 0.4
BOX="getComputedStyle(document.getElementById('box').contentDocument.body).display"
BEFORE=$(ev "$BOX")
echo 'body{display:flex}' > "$EXT/1password-app/inline/box/late.css"; sleep 3
check "a stylesheet that did not load is loaded again" '"block" "flex"' "$BEFORE $(ev "$BOX")"
publish 1.1; again; wait_for "$EXT/1password-app.next/dim-source"
check "an update waits for the next launch" "1.0 firefox" "$(cut -d' ' -f1,2 "$EXT/1password-app/dim-source")"
publish 1.2 broken; again; until_is "any('?1.1+$RAN' in t['url'] for t in T)" True 12
check "and is then in use" True "$(j "any('?1.1+$RAN' in t['url'] for t in T)")"
wait_for "$EXT/1password-app.next/dim-source"
TABS=$(j "len(T)"); again; wait_for "$EXT/1password-app.bad"; until_is "len(T)>$TABS" True 12
check "an update that does not start is undone" "1.1+$RAN 1.1 firefox" "$(j "a['url'].split('?')[-1]") $(cut -d' ' -f1,2 "$EXT/1password-app/dim-source")"
again; sleep 2
check "and not tried again" "no 1" "$([ -e "$EXT/1password-app.next" ] && echo yes || echo no) $(j "len(s['extensions'])")"
fi

if section lists; then
echo "filter lists"
# Lists on disk that are newer than the compiled ones, so the old go.
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/lists"; mkdir -p "$DIM_DATA_DIR/filters"
for f in easylist easyprivacy; do printf '[Adblock Plus 2.0]\n||ads-%s.example^\n' $f > "$DIM_DATA_DIR/filters/$f.txt"; done
echo "dim-full-old-0" > "$DIM_DATA_DIR/filters/active.txt"
DIM_FILTER_LISTS=1 launch; until_is "s['blocker']['full_lists']" 1 10; sleep 1
check "updated lists replace the old ones" "1 False" "$(j "str(s['blocker']['full_lists'])+' '+str(s['blocker']['building'])")"
check "and Dim is still running" yes "$(kill -0 "$APP_PID" 2>/dev/null && echo yes || echo no)"
fi

if section ink; then
echo "ink themes"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/painted"; mkdir -p "$DIM_DATA_DIR"; launch
inkj() { $CTL ink "$@" | python3 -c "import json,sys;s=json.load(sys.stdin);l=s['live'] or {};print($WHAT)"; }
files() { find "$DIM_DATA_DIR" -path '*ink/*' -type f | wc -l | tr -d ' '; }
WHAT="s['shown'],s['glass'],s['tone']"
check "a space starts with plain glass" "False True plain" "$(inkj)"
WHAT="s['page'],s['glass'],l['undo']"
check "painting puts the page aside" "0 False False" "$(inkj open)"
WHAT="s['opacity']"
check "new ink is faint in the bars" 0.2 "$(inkj)"
# Animations are off in tests, so each change settles at once.
WHAT="l['undo'],l['wet']"
check "a drop dries" "True 0.0" "$(inkj drop 400 300)"
check "and can be undone" "False 0.0" "$(inkj undo)"
q ink drop 400 300; WHAT="s['tone']"
check "turning the light up makes dark ink bright" "day night" "$(inkj knob 3 1) $(inkj knob 3 0)"
q ink knob 3 0.5
q ink dye 0; q ink knob 1 1; for at in "60 80" "60 400" "300 60" "700 60" "60 700" "1100 60" "200 250"; do q ink drop $at; done
WHAT="s['shown'],s['page'],s['tone']"
check "done keeps it, with dark text on bright ink" "True 1 day" "$(inkj close)"
q space new Other
check "a new space is plain" "False 1 plain" "$(inkj)"
q space switch 0
check "each space has its own" "True 1 day" "$(inkj)"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "it is on disk" 2 "$(files)"
launch
check "and there after a restart" "True 1 day" "$(inkj)"
q ink open; q ink knob 3 0; q ink close
check "the light can be changed on dry ink" "True 1 night" "$(inkj)"
WHAT="l['light'],l['undo']"
check "and is remembered" "0.0 False" "$(inkj open)"
WHAT="s['opacity'],s['tone'],s['page']"
q ink knob 4 0.3
check "the ink can be made fainter without painting it again" "0.3 night 1" "$(inkj close)"
check "that is saved with the space" 0.3 "$(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/spaces.json'))['spaces'][0]['ink']['opacity'])")"
q ink open
q ink drop 500 500; q ink close; q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "painting again replaces the old files" 2 "$(files)"
WHAT="s['shown'],s['page'],s['tone']"
launch; q cmd new-private-window; sleep 0.5; q ink open; q ink drop 400 300
check "a private window can have one" "True 1 night" "$(inkj close)"
check "which is never written down" 2 "$(files)"
q cmd close-tab; q window focus "$(j "s['windows']['numbers'][-1]")"
q ink remove
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
launch
WHAT="s['shown'],s['glass'],s['tone']"
check "removing it brings the glass back" "False True plain 0" "$(inkj) $(files)"
fi

if section keeper; then
echo "extension data"
# A profile that keeps website data, unlike the one above.
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/keeper"; unset DIM_EPHEMERAL; mkdir -p "$DIM_DATA_DIR"
# WebKit files an extension's data under its folder's name: use a new one.
KEEPER="$TMP/keeper-$$"; cp -R tests/ext/keeper "$KEEPER"; sed -i '' "s#SERVER#$W#" "$KEEPER/bg.js"
launch; q ext add "$KEEPER"
until_is "any('?1-kept' in t['url'] for t in T)" True 14
check "an extension's database is left alone" "?1-kept" "$(j "next(('?'+t['url'].split('?')[-1] for t in T if 'page.html' in t['url']),'')")"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
launch; until_is "any('?2-' in t['url'] for t in T)" True 14
check "and is still there after a restart" True "$(j "any('?2-kept' in t['url'] for t in T)")"
fi

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]

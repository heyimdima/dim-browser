#!/bin/bash
# End-to-end checks for Dim. Drives a real instance through its
# control socket in a throwaway profile; never touches the keyboard, the
# mouse, or your own Dim data. Needs no network.
#
#   scripts/e2e.sh              debug build
#   E2E_RELEASE=1 scripts/e2e.sh
#   E2E_DIR=target/universal scripts/e2e.sh   the dim and dimctl in there, as they are
#   E2E_ONLY="spaces folders" scripts/e2e.sh   run some sections (startup always runs)
#   E2E_KEEP=1 scripts/e2e.sh          keep the throwaway profile for inspection

cd "$(dirname "$0")/.." || exit 1
HERE=$(pwd)
BUILD=debug; [ -n "$E2E_RELEASE" ] && BUILD=release
if [ -n "$E2E_DIR" ]; then :; elif [ "$BUILD" = release ]; then cargo build --release -q || exit 1; else cargo build -q || exit 1; fi
BIN="$HERE/${E2E_DIR:-target/$BUILD}"
DIMW="$BIN/dim"
CTL="$BIN/dimctl"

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
# what Dim finds wrong with its window, once that had time to come to rest
at_rest() { local n=25 f; while f=$(c check | python3 -c 'import json,sys; print(json.load(sys.stdin)["faults"])'); [ "$f" != "[]" ] && [ $n -gt 0 ]; do sleep 0.1; n=$((n-1)); done; echo "$f"; }
loaded() { sleep 0.25; until_is "a.get('loading')" False "${1:-10}"; }
# press ID [cmd]: click the element with that id, as the user would.
press() { q press $(ev "(r=>(r.x+8)+' '+(r.y+r.height/2))(document.getElementById('$1').getBoundingClientRect())" | tr -d '"') $2; }
# inkj [ink command] -> $WHAT, with s = the ink's state, l = the painting's, h = $HAD
export HAD
inkj() { $CTL ink "$@" 2>/dev/null | python3 -c "import json,os,sys;s=json.load(sys.stdin);l=s['live'] or {};h=os.environ.get('HAD');print($WHAT)" 2>/dev/null; }
until_ink() { local WHAT="$1" n=$(( ${3:-8} * 10 )); while [ $n -gt 0 ]; do [ "$(inkj)" = "$2" ] && return 0; sleep 0.1; n=$((n-1)); done; return 1; }
files() { find "$DIM_DATA_DIR" -path '*ink/*' -type f | wc -l | tr -d ' '; }
# until_named ID: the saved session names this ink, and it is alone on disk
until_named() { local n=80; while [ $n -gt 0 ]; do grep -qs "\"id\": $1\b" "$DIM_DATA_DIR/spaces.json" && [ "$(files)" = 2 ] && return 0; sleep 0.1; n=$((n-1)); done; return 1; }
# E2E_ONLY may name several sections, space-separated.
section() { [ -z "$E2E_ONLY" ] || case " $E2E_ONLY " in *" $1 "*) true;; *) false;; esac; }
launch() {
  "$DIMW" "$@" >> "$TMP/dim.log" 2>&1 &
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

if section access; then
echo "VoiceOver"
# ax '<python expression>'  with A = [role, name, value] of every control
ax() { "$CTL" ax | python3 -c "import json,sys; A=json.load(sys.stdin); print($1)"; }
q open "$W/two"; loaded; q folder new Kept; sleep 0.3
check "every control has a name" "[]" "$(ax "[a for a in A if not a[1].strip()]")"
check "tabs say which one is selected" "['two']" "$(ax "[a[1] for a in A if a[0]=='AXRadioButton' and a[2]=='1' and a[1]!='Home']")"
check "a folder says it is open" "[['AXDisclosureTriangle', 'Kept', '1']]" "$(ax "[a for a in A if a[1]=='Kept']")"
q ax press Kept; sleep 0.3
check "and closes when pressed" "['0']" "$(ax "[a[2] for a in A if a[1]=='Kept']")"
q ax press links; until_is "a['title']" links
check "pressing a tab goes to it" links "$(j "a['title']")"
q cmd palette; q type "hard rel"
check "the palette's rows are read out" True "$(ax "any(a[1].startswith('Hard Reload') for a in A)")"
q key esc; q cmd last-tab; q cmd close-tab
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
# The address belongs to the page on screen.
q open "$W/two"; loaded; HOST="127.0.0.1:$PORT"
q eval "location.href='/hang', 1"; until_is "a['loading']" True 4
check "a page on its way elsewhere keeps its own address" "$HOST/two True" "$(j "s['status']['address']+' '+str(a['loading'])")"
q cmd stop; sleep 0.3
q cmd open-location; q settext "$W/hang"; q key enter; sleep 0.3
check "where the user goes shows at once" "$HOST/hang True" "$(j "s['status']['address']+' '+str(a['loading'])")"
q cmd stop; until_is "a['loading']" False 4
check "and stopping brings the page's own back" "$HOST/two two" "$(j "s['status']['address']+' '+a['title']")"
q eval "(window.q=window.open('/hang'),q.document.body.innerHTML='not the bank',1)"; sleep 0.4
check "a new tab a page can write in names no site" "opening… | \"not the bank\"" "$(j "s['status']['address']+' | '+a['url']")$(ev "document.body.innerText")"
q cmd close-tab
q eval "location.href='http://127.0.0.1:1/dead', 1"; until_is "a['title']" "Can’t open page" 5
check "a dead link shows where it led" "http://127.0.0.1:1/dead" "$(j "a['url']")"
q cmd back; until_is "a['title']" two 4
check "and Back returns to the page it was on" "two $W/two" "$(j "a['title']+' '+a['url']")"
q cmd close-tab
check "this Mac's own pages need no warning" False "$(j "s['status']['not_secure']")"
q open "http://[::ffff:127.0.0.1]:$PORT/two"; until_is "a['title']" two 5
check "a page without encryption says so" "Not secure  ·  [::ffff:7f00:1]:$PORT/two True" "$(j "s['status']['address']+' '+str(s['status']['not_secure'])")"
q cmd close-tab
# A page whose process goes away (killed here) comes back, but not for ever.
crash() { kill -9 "$(j "$1['process']")" 2>/dev/null; }
q open "$W/two?crash"; loaded; crash a; until_is "a['process']>0 and a['title']=='two' and not a['loading']" True 6; sleep 0.3
check "a crashed page loads again" two "$(j "a['title']")"
crash a; until_is "a['title']" "Page crashed" 6
check "one that keeps crashing stops" "Page crashed $W/two?crash" "$(j "a['title']+' '+a['url']")"
q eval "document.querySelector('a').click(), 1"; until_is "a['title']" two 5
check "its button loads it once more" two "$(j "a['title']")"
q cmd new-tab; q settext "$W/"; q key enter; until_is "a['title']" home 5
crash T[-2]; sleep 0.5
check "a page that crashes behind another sleeps" "True $W/two?crash home" "$(j "str(T[-2]['sleeping'])+' '+T[-2]['url']+' '+a['title']")"
q cmd close-tab; q cmd last-tab; until_is "a['title']+str(a['loading'])" twoFalse 5
check "and wakes when it is shown" "two False" "$(j "a['title']+' '+str(a['sleeping'])")"
q cmd close-tab
# Beside another page it is on screen too.
q open "$W/two?left"; loaded; q cmd split-view; q settext "$W/two?right"; q key enter; until_is "a['url']" "$W/two?right" 5; loaded
left() { j "next(($1) for t in T if t['url']=='$W/two?left')"; }
WAS=$(left "t['process']"); kill -9 "$WAS" 2>/dev/null; sleep 0.5; until_is "next((t['process'] not in (0,$WAS) and not t['loading']) for t in T if t['url']=='$W/two?left')" True 6
check "the other page of a split loads again when it crashes" "True two $W/two?right" "$(left "str(t['process'] not in (0,$WAS) and not t['sleeping'])+' '+t['title']") $(j "a['url']")"
q cmd close-tab; q cmd close-tab
# Sites that go from page to page without loading one.
q open "$W/two?app"; loaded; q eval "(history.pushState({},'','/inner?first'),document.title='inside',1)"; until_is "a['title']" inside 5
q eval "(history.replaceState({},'','/inner?second'),history.pushState({},'','/inner?second#part'),1)"
n=100; until grep -qs "inner?second#part" "$DIM_DATA_DIR/session.json" || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "where a site went by itself is saved" yes "$(grep -qs "inner?second#part" "$DIM_DATA_DIR/session.json" && echo yes || echo no)"
n=100; until grep -qs "inner?first" "$DIM_DATA_DIR/history.json" || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "and is in the history, but not each new address for it" "1 0" "$(grep -o "inner?first" "$DIM_DATA_DIR/history.json" | wc -l | tr -d ' ') $(grep -o "inner?second#part" "$DIM_DATA_DIR/history.json" | wc -l | tr -d ' ')"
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
q open "$W/links.html"; loaded; N=$(j "len(T)"); press same cmd; until_is "len(T)" $((N+1)) 5; sleep 0.4
check "⌘-click opens a link behind the page" "$((N+1)) links two" "$(j "str(len(T))+' '+a['title']+' '+T[-1]['title']")"
press blank; until_is "len(T)" $((N+2)) 5; loaded
check "a click may open a tab" "$((N+2)) $W/two?blank" "$(j "str(len(T))+' '+a['url']")"
q cmd close-tab; q cmd last-tab; q cmd close-tab; q cmd last-tab; q cmd close-tab
# Pop-ups: a click may open one, a page by itself none.
q open "$W/attacker.html"; loaded; N=$(j "len(T)")
q eval "later(()=>pop('$W/two')), 1"; until_is "a['title']" refused 6
check "a page cannot open tabs by itself" "refused $N" "$(j "a['title']+' '+str(len(T))")"
check "the status line says one was stopped" True "$(j "'pop-up blocked' in s['status']['info']")"
q cmd open-blocked-popup; until_is "a['title']" two 5
check "and it can be opened after all" "$((N+1)) $W/two" "$(j "str(len(T))+' '+a['url']")"
q cmd close-tab
q eval "(window.one=!!window.open('$W/two'),window.two=!!window.open('$W/two'),1)"; sleep 0.5
check "one click opens one tab, not many" "$((N+1))" "$(j "len(T)")"
q cmd close-tab
check "(the page tried both)" '"true false"' "$(ev "one+' '+two")"
# An address must not outlive its page.
q eval "pop('http://127.0.0.1:1/bank'), 1"; until_is "a['title']" "Can’t open page" 5
check "a pop-up that fails shows its address" "http://127.0.0.1:1/bank" "$(j "a['url']")"
q cmd prev-tab; check "the page that opened it cannot look inside" '"kept out"' "$(ev "peek()")"
q eval "send('$W/two'), 1"; q cmd last-tab; until_is "a['title']" two 5
check "what that page puts there comes with its own address" "$W/two 127.0.0.1:$PORT/two" "$(j "a['url']+' '+s['status']['address']")"
q cmd close-tab; q cmd close-tab
# Links for other apps. (In tests none is opened.)
opened() { grep -c "would open $1" "$TMP/dim.log"; }
q open "$W/links.html"; loaded; N=$(j "len(T)"); press mail; sleep 0.5
check "a mail address goes to the mail app, and the page stays" "1 $N $W/links.html None" "$(opened mailto:someone@mail.test) $(j "str(len(T))+' '+a['url']+' '+str(s['dialog'])")"
press app; until_is "bool(s['dialog'])" True 5
check "another app is asked about first" "Open “Other App”? Open Cancel 0" "$(j "s['dialog']['title']+' '+' '.join(s['dialog']['buttons'])") $(opened dimtest-x:join)"
q dialog 0; until_is "s['dialog']" None 5; until_is "len(T)" "$N" 5
check "then it opens, and leaves no empty tab" "1 $N $W/links.html" "$(opened dimtest-x:join) $(j "str(len(T))+' '+a['url']")"
q eval "setTimeout(()=>location.href='dimtest-x:itself',50), 1"; until_is "bool(s['dialog'])" True 5; q dialog 1; until_is "s['dialog']" None 5
check "a page that sends you there has to ask" "0 $W/links.html" "$(opened dimtest-x:itself) $(j "a['url']")"
press noapp; until_is "'no app here' in s['status']['info']" True 5
check "what the status line says is not cut off" False "$(j "s['status']['cut']")"
check "without such an app the page stays too" "no app here opens “dim-nobody” links $W/links.html" "$(j "s['status']['info']+' '+a['url']")"
q open "$W/attacker.html"; loaded
q eval "later(()=>{const f=document.createElement('iframe');document.body.append(f);f.src='mailto:nobody@mail.test'}), 1"; sleep 2
check "a frame cannot do it by itself" "0 None" "$(opened mailto:nobody@mail.test) $(j "s['dialog']")"
q eval "(w=>{w.document.write('<p>written');w.location='$W/attach?written';window.w=w})(window.open('')), 1"; sleep 1.2
check "a window with something written in it stays, whatever it downloads" '"written"' "$(ev "document.body.innerText.trim()")"
q cmd close-tab; q cmd close-tab; q cmd close-tab
fi

if section wheel; then
echo "mouse wheel"
# With animations, and through the function every real scroll event passes.
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
PROFILE=$DIM_DATA_DIR; export DIM_DATA_DIR="$TMP/wheel"; mkdir -p "$DIM_DATA_DIR"
DIM_MOTION=1 launch "$W/wheel.html"; until_ev 'typeof reset+document.readyState' '"functioncomplete"'
# turn DY [DX [KEY [X Y]]]: one notch, and wait for all that comes of it
turn() { ev 'reset()' >/dev/null; until_ev 'scrollY+box.scrollTop+strip.scrollLeft+snap.scrollTop' 0; ev 'last=0,seen=[],moves=[],1' >/dev/null; q wheel "$@"; until_ev 'quiet()' true; }
turn -3
check "a notch scrolls its full distance" 120 "$(ev 'scrollY')"
check "in many small steps, not one jump" true "$(ev 'moves.length > 5 && moves.every((y,i)=>y-(moves[i-1]||0) < 60)')"
check "at the pointer" true "$(ev 'seen.every(([,,,x,y])=>Math.abs(x-.5)<.02 && Math.abs(y-.5)<.02)')"
ev 'last=0' >/dev/null; q wheel 3; until_ev 'quiet()' true
check "and back" 0 "$(ev 'scrollY')"
turn -3 0 shift
check "with ⇧ it goes sideways, and the page is told of the key" "[120, 0, true]" "$(ev '[scrollX,scrollY,seen.every(e=>e[2])]')"
turn 0 -3
check "a wheel that tilts goes sideways too" "[120, 0]" "$(ev '[scrollX,scrollY]')"
turn -3 0 control
check "⌃ and the wheel reach the page in one piece" 1 "$(ev 'seen.length')"
turn -3 0 none 0.15 0.15
check "a map that takes the wheel hears of a notch once" "[1, 0]" "$(ev '[seen.length,scrollY]')"
turn -3 0 none 0.15 0.15
check "and from then on gets it whole" "[[0, 120]]" "$(ev 'seen.map(e=>e.slice(0,2))')"
turn -3
check "the page round it scrolls on" 120 "$(ev 'scrollY')"
turn -3
check "smoothly" true "$(ev 'moves.length > 5')"
turn -3 0 none 0.85 0.85
check "a frame that takes the wheel hears of it once" "[1, 0]" "$(ev '[seen.length,scrollY]')"
turn -3 0 none 0.85 0.15
check "a box scrolls by itself" "[120, 0]" "$(ev '[box.scrollTop,scrollY]')"
ev 'box.scrollTop=1e6,last=0,box.scrollTop-=60,1' >/dev/null; until_ev 'quiet()' true; ev 'last=0' >/dev/null
q wheel -3 0 none 0.85 0.15; until_ev 'quiet()' true
check "and at its end does not push the page along" "[true, 0]" "$(ev '[box.scrollHeight-box.clientHeight-box.scrollTop<20,scrollY]')"
turn -3 0 none 0.5 0.15; until_ev 'snap.scrollTop===snap.clientHeight' true
check "a box with stops goes to the next" true "$(ev 'snap.scrollTop===snap.clientHeight')"
WIDE=$(ev innerWidth); q cmd zoom-in; q cmd zoom-in; until_ev "innerWidth<$WIDE" true; turn -3
check "zoomed in, a notch is as far on the screen" true "$(ev "Math.abs(scrollY*$WIDE/innerWidth-120)<2")"
q cmd zoom-reset
q open "$W/wheel.html?deck"; until_ev 'typeof reset+document.readyState' '"functioncomplete"'
turn -3
check "a page that does not scroll hears of a notch once" 1 "$(ev 'seen.length')"
turn -3
check "and from then on gets it whole" "[[0, 120]]" "$(ev 'seen.map(e=>e.slice(0,2))')"
q space new Other; q space switch 0; until_is "s['spaces']['active']" 0
q wheel -3 0 command; until_is "s['spaces']['active']" 1 3
check "⌘ and the wheel switch spaces" 1 "$(j "s['spaces']['active']")"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR=$PROFILE; launch "$W/links.html"; loaded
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
q open "http://dim:secret@localhost:$PORT/auth?named"; until_is "a['title']" "secret page"; q open "$W/two?kept"; loaded
n=100; until grep -qs "two?kept" "$DIM_DATA_DIR/history.json" || [ $n -eq 0 ]; do sleep 0.1; n=$((n-1)); done
check "a password in an address signs in, and is not kept or shown" "secret page http://localhost:$PORT/auth?named 0" "$(j "next(t['title']+' '+t['url'] for t in T if 'named' in t['url'])") $(cat "$DIM_DATA_DIR"/*.json | grep -c "dim:secret")"
q cmd close-tab; q cmd close-tab
q open "$W/auth"; until_is "a['title']" "secret page"
check "HTTP sign-in" "secret page" "$(j "a['title']")"
q cmd close-tab
if [ -n "$CERT" ]; then
  q open "https://127.0.0.1:$TLS/"; until_is "a['title']" "Can’t open page"
  check "untrusted certificate is refused" "Can’t open page" "$(j "a['title']")"
  check "error page offers to proceed" true "$(ev "!!document.querySelector('a[href^=\"dim://cert-proceed\"]')")"
  q cmd close-tab
  # Only the user's own click may accept it. First the page that opened it:
  q open "$W/attacker.html"; loaded
  q eval "pop('https://localhost:$TLS/two'), 1"; until_is "a['title']" "Can’t open page"
  LINK=$(ev "document.querySelector('a').getAttribute('href')" | tr -d '"')
  check "the link on the error page is different each time" yes "$([ ${#LINK} -gt 40 ] && echo yes)"
  q cmd prev-tab
  for link in dim://cert-proceed "$LINK"; do q eval "send('$link'), 1"; sleep 0.4; done
  check "(the opener did try)" "sent dim://cert-proceed" "$(j "a['title']")"
  q cmd last-tab; sleep 0.3
  check "an opener cannot accept a bad certificate" "Can’t open page https://localhost:$TLS/two" "$(j "a['title']+' '+a['url']")"
  q cmd close-tab
  # Then a page the user comes back to from the error.
  q eval "location.href='https://localhost:$TLS/two', 1"; until_is "a['title']" "Can’t open page"
  q cmd back; until_is "a['title']" tried 5; sleep 0.6
  check "nor can the page before it" "tried $W/attacker.html" "$(j "a['title']+' '+a['url']")"
  q cmd close-tab
  q open "https://127.0.0.1:$TLS/"; until_is "a['title']" "Can’t open page"
  q eval "document.querySelector('a').click(), 1"; until_is "a['title']" home
  check "proceed anyway loads the page" home "$(j "a['title']")"
  check "which is marked as not secure" "Not secure  ·  127.0.0.1:$TLS True" "$(j "s['status']['address']+' '+str(s['status']['not_secure'])")"
  q open "https://localhost:$TLS/"; until_is "a['title']" "Can’t open page"
  check "no other site gets in with it" "Can’t open page" "$(j "a['title']")"
  q cmd close-tab
  q cmd close-tab
else
  echo "  skip  certificate checks (no openssl)"
fi
q open "$W/links.html"; loaded
q eval "location.href='dim://cert-proceed', 1"; sleep 0.4
check "a web page cannot trigger proceed" links "$(j "a['title']")"
q cmd close-tab
# alert() and confirm() open a sheet; `dialog N` presses its Nth button.
q open "$W/dialogs.html"; loaded
says() { until_is "bool(s['dialog'])" True 5; j "s['dialog'] and '$1'.join([s['dialog']['title'],s['dialog']['text'].replace(chr(10),'/'),' '.join(s['dialog']['buttons']),str(s['dialog']['mute'])])"; }
q eval "setTimeout(three,10), 1"
check "a dialog names the site that asks" "127.0.0.1:$PORT says|one/with a second line|OK|False" "$(says "|")"
q dialog 0; until_is "s['dialog'] and s['dialog']['text']" "two?" 4
check "the second in a row can be the last" "127.0.0.1:$PORT says|two?|OK Cancel|True" "$(says "|")"
q dialog 0 mute; until_is "a['title']" "confirm: true, done" 5
check "after that the page goes on without" "confirm: true, done None" "$(j "a['title']+' '+str(s['dialog'])")"
q cmd reload; until_is "a['title']" dialogs 5; q eval "setTimeout(three,10), 1"; until_is "bool(s['dialog'])" True 5
check "loading it anew gives it another chance" True "$(j "bool(s['dialog'])")"
q dialog 0; until_is "s['dialog'] and s['dialog']['text']" "two?" 4; q dialog 1; until_is "s['dialog'] and s['dialog']['text']" three 4
q dialog 0; until_is "a['title']" "confirm: false, done" 4
check "Cancel answers no" "confirm: false, done" "$(j "a['title']")"
q eval "(document.body.append(Object.assign(document.createElement('iframe'),{src:'http://localhost:$PORT/dialogs.html'})),1)"; sleep 0.6
q eval "frames[0].postMessage(1,'*'), 1"
check "one from a page inside says where it is" "localhost:$PORT, inside 127.0.0.1, says" "$(says "|" | cut -d'|' -f1)"
q dialog 0; until_is "s['dialog']" None 4
DLG=$(j "a['id']"); q eval "later=setTimeout(three,900), 1"; q cmd select-tab-1; until_is "bool(s['dialog'])" True 5
check "a tab behind comes to the front to ask" "True $DLG" "$(j "str(bool(s['dialog']))+' '+str(a['id'])")"
N=$(j "len(T)"); q cmd close-tab; sleep 0.4
check "closing the tab puts its dialog away" "None $((N-1))" "$(j "str(s['dialog'])+' '+str(len(T))")"
q open "$W/unsaved.html"; loaded
q eval "(document.getElementById('t').focus(),document.execCommand('insertText',false,'hi'),1)"
q cmd open-location; q settext "$W/two"; q key enter; until_is "bool(s['dialog'])" True 5
check "a page with unsaved changes asks before it is left" "Leave this page? Leave Stay" "$(j "s['dialog']['title']+' '+' '.join(s['dialog']['buttons'])")"
q dialog 1; sleep 0.4
check "Stay keeps it, and its address" "unsaved $W/unsaved.html False" "$(j "a['title']+' '+a['url']+' '+str(a['loading'])")"
q cmd open-location; q settext "$W/two"; q key enter; until_is "bool(s['dialog'])" True 5; q dialog 0; until_is "a['title']" two 5
check "Leave leaves" two "$(j "a['title']")"
q cmd close-tab
# Closing it asks as well.
typed() { q open "$W/unsaved.html"; loaded; q eval "(document.getElementById('t').focus(),document.execCommand('insertText',false,'hi'),1)"; sleep 0.3; }
q open "$W/unsaved.html"; loaded; N=$(j "len(T)"); q cmd close-tab; sleep 0.7
check "a page nothing was typed in closes at once" "$((N-1)) None" "$(j "str(len(T))+' '+str(s['dialog'])")"
typed; q cmd close-tab; until_is "bool(s['dialog'])" True 5
check "closing a tab with unsaved changes asks" "$N Leave this page? Leave Stay" "$(j "str(len(T))+' '+s['dialog']['title']+' '+' '.join(s['dialog']['buttons'])")"
q dialog 1; sleep 0.4
check "Stay keeps the tab and what was typed" "$N unsaved \"hi\"" "$(j "str(len(T))+' '+a['title']") $(ev "document.getElementById('t').value")"
q cmd new-tab; q settext "$W/two"; q key enter; until_is "a['title']" two 5; q cmd close-other-tabs; until_is "bool(s['dialog'])" True 5
check "a tab behind is shown when it asks" "unsaved" "$(j "a['title']")"
q dialog 1; sleep 0.3
q quit; until_is "bool(s['dialog'])" True 5
check "quitting asks" "Quit Dim? Quit Stay" "$(j "s['dialog']['title']+' '+' '.join(s['dialog']['buttons'])")"
q dialog 1; sleep 0.5
check "and Dim stays" unsaved "$(j "a['title']")"
q cmd close-tab; until_is "bool(s['dialog'])" True 5; N=$(j "len(T)"); q dialog 0; until_is "len(T)" $((N-1)) 5
check "Leave closes the tab" "$((N-1)) None" "$(j "str(len(T))+' '+str(s['dialog'])")"
FIRST=$(j "s['window']['number']"); q window new; sleep 0.6; typed; q window close; until_is "bool(s['dialog'])" True 5
check "closing a window asks" "2 Close this window?" "$(j "str(s['windows']['count'])+' '+s['dialog']['title']")"
q dialog 0; until_is "s['windows']['count']" 1 5
check "and closes it" 1 "$(j "s['windows']['count']")"
q window focus "$FIRST"
# Several are asked about one after another.
typed; typed; q cmd new-tab; q settext "$W/two"; q key enter; until_is "a['title']" two 5; N=$(j "len(T)"); q cmd close-other-tabs; until_is "bool(s['dialog'])" True 5; sleep 0.6
ONE=$(j "a['id']"); q dialog 0; until_is "a['id']!=$ONE and bool(s['dialog'])" True 5
check "each question comes over its own page" "unsaved Leave this page?" "$(j "a['title']+' '+s['dialog']['title']")"
q dialog 0; until_is "sum(t['title']=='unsaved' for t in T)" 0 5
check "and both are closed" "0 None" "$(j "str(sum(t['title']=='unsaved' for t in T))+' '+str(s['dialog'])")"
# A page that hangs cannot answer.
typed; N=$(j "len(T)"); q eval "setTimeout(()=>{const t=Date.now();while(Date.now()-t<4000);},50), 1"; sleep 0.3; q cmd close-tab; until_is "len(T)" $((N-1)) 2
check "a page that hangs closes all the same" $((N-1)) "$(j "len(T)")"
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
check "the tab does not stay at a download's address" "" "$(j "a['url']")"
check "attachment response is saved" attached "$(cat "$DIM_DOWNLOAD_DIR/attached.txt" 2>/dev/null)"
check "downloads are listed" True "$(j "any(d[0]=='attached.txt' for d in s['downloads'])")"
q cmd close-tab
q open "$W/links.html"; loaded; N=$(j "len(T)"); press dlblank; until_is "s['downloads'][0][0]" "attached (2).txt" 6; until_is "len(T)" "$N" 4
check "a download from a link for a new tab leaves none behind" "attached (2).txt $N $W/links.html attached" "$(j "s['downloads'][0][0]+' '+str(len(T))+' '+a['url']") $(cat "$DIM_DOWNLOAD_DIR/attached (2).txt")"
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
# (macOS has it go on from too far the second time.)
q downloads act 0; until_is "s['dl']['rows'][0][0]" stopped 3; q downloads act 0; until_is "len(s['downloading'])" 1
until_is "len(s['downloading'])" 0 12
check "the file is complete, though it was paused twice" 4000000 "$(stat -f %z "$DIM_DOWNLOAD_DIR/slow.bin" 2>/dev/null)"
check "and is not padded or damaged" 1 "$(python3 -c "print(len(set(open('$DIM_DOWNLOAD_DIR/slow.bin','rb').read())))")"
q open "$W/whole"; until_is "s['downloading'][0][1] not in ('', '0%') and int(s['downloading'][0][1][:-1])>=30" True 6; q cmd close-tab
q downloads act 0; until_is "s['dl']['rows'][0][0]" stopped 3; q downloads act 0; until_is "len(s['downloading'])" 1
PAST=no; while [ "$(j "len(s['downloading'])")" = 1 ]; do
  [ "$(j "(lambda n: len(n)>1 and n[0]>n[1])([float(p.split()[0])*(1024 if 'MB' in p else 1) for p in s['dl']['rows'][0][2].split(' · ')[0].split(' of ')])")" = True ] && PAST=yes; sleep 0.1
done
check "a server that sends all of it again does not take it past its size" "no done 4000000" "$PAST $(j "s['dl']['rows'][0][0]") $(stat -f %z "$DIM_DOWNLOAD_DIR/whole.bin" 2>/dev/null)"
q open "$W/busy"; until_is "s['downloading'][0][1] not in ('', '0%') and int(s['downloading'][0][1][:-1])>=30" True 6; q cmd close-tab
q downloads act 0; until_is "s['dl']['rows'][0][0]" stopped 3; PART=$(stat -f %z "$DIM_DOWNLOAD_DIR/busy.bin"); q downloads act 0; sleep 1; until_is "s['dl']['rows'][0][0]" stopped 5
check "a server's error does not take the place of the file" "stopped $PART" "$(j "s['dl']['rows'][0][0]") $(stat -f %z "$DIM_DOWNLOAD_DIR/busy.bin" 2>/dev/null)"
q downloads act 0; until_is "s['dl']['rows'][0][0]" done 12
q downloads act 0; sleep 0.3
check "a finished one is shown in the Finder (not under test)" 1 "$(grep -c "would show .*/busy.bin" "$TMP/dim.log")"
check "and it goes on from there" "done 4000000 1" "$(j "s['dl']['rows'][0][0]") $(python3 -c "b=open('$DIM_DOWNLOAD_DIR/busy.bin','rb').read(); print(len(b), len(set(b)))")"
q open "$W/sizeless"; until_is "'879 KB' in s['dl']['rows'][0][2]" True 5; q cmd close-tab
q downloads act 0; until_is "s['dl']['rows'][0][0]" stopped 3
for i in 1 2; do q downloads act 0; sleep 1; until_is "s['dl']['rows'][0][0]" stopped 5; [ $i = 1 ] && KEPT=$(stat -f %z "$DIM_DOWNLOAD_DIR/sizeless.bin"); done
q downloads act 0; until_is "s['dl']['rows'][0][0]" done 8
check "one paused at its very end is not stuck there" "900000 done 900000" "$KEPT $(j "s['dl']['rows'][0][0]") $(stat -f %z "$DIM_DOWNLOAD_DIR/sizeless.bin" 2>/dev/null)"
q open "$W/refused"; until_is "'refused.bin' in s['status']['info']" True 5
check "an error is not saved as the file, and Dim says so" "True no" "$(j "'503' in s['status']['info']") $([ -e "$DIM_DOWNLOAD_DIR/refused.bin" ] && echo yes || echo no)"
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
# a tab that makes sound
N=$(j "len(T)"); q open "$W/sound.html"; loaded
check "a quiet tab has no bars" None "$(j "a['sound']")"
press play; until_is "a['sound']" on 5
check "a tab that makes sound shows them" on "$(j "a['sound']")"
q cmd select-tab-1; q click sound $N; until_is "T[$N]['sound']" muted 3
check "a click on it mutes the tab, and stays where you are" "muted 0" "$(j "str(T[$N]['sound'])+' '+str([t['active'] for t in T].index(True))")"
q cmd last-tab; q cmd reload; loaded; press play; sleep 0.5
check "it stays muted on the next page" muted "$(j "a['sound']")"
q cmd toggle-mute; until_is "a['sound']" on 5
check "and can be heard again" on "$(j "a['sound']")"
press play; until_is "a['sound']" None 5
check "they go with the sound" None "$(j "a['sound']")"
q cmd close-tab
# two tabs side by side
while [ "$(j "len(T)")" -gt 1 ]; do q cmd last-tab; q cmd close-tab; done
q open "$W/links.html"; loaded; q cmd select-tab-1; q cmd close-tab; q open-bg "$W/two"; q open-bg "$W/"; sleep 0.6
L="s['layout']['split']"; ORDER="' '.join(t['title']+('*' if t['active'] else '') for t in T)"
q cmd split-view
check "split view asks what goes beside the page" "Split two home" "$(j "s['palette']['mode']+' '+' '.join(i['title'] for i in s['palette']['items'][:2])")"
q key down; q key enter; until_is "$L is not None" True 3
check "the chosen tab is beside it, and the active one" "links home* two" "$(j "$ORDER")"
check "both pages have the same width" "0 1 True" "$(j "'%d %d %s'%($L[0],$L[1],abs($L[2]-$L[3])<=1)")"
check "each is laid out for its own" True "$([ "$(ev innerWidth)" = "$(j "int($L[3])")" ] && echo True)"
q drag-split 400
check "the gap between them can be dragged" True "$(j "abs($L[2]-388)<=8")"
q drag-split 5
check "but neither gets too narrow" 240 "$(j "int($L[2])")"
q mouse left 100 300; until_is "a['title']" links 3
check "a click on the other page makes it the active one" links "$(j "a['title']")"
check "and both stay" "[0, 1]" "$(j "$L[:2]")"
q cmd move-tab-right
check "moving a tab first changes sides" "home links* two" "$(j "$ORDER")"
q cmd move-tab-right
check "and then moves both" "two home links*" "$(j "$ORDER")"
q cmd select-tab-1
check "another tab has the window to itself" None "$(j "$L")"
q cmd sleep-other-tabs; q cmd select-tab-3; loaded
check "going back to one of the two brings both, awake" "[1, 2] False" "$(j "str($L[:2])+' '+str(any(t['sleeping'] for t in T[1:]))")"
q context tab 0; check "a tab can be put beside the page from its menu" True "$("$CTL" context tab 0 | grep -q 'Open in Split View' && echo True)"
q pick "Open in Split View"
check "it takes the other's place" "home links two*" "$(j "$ORDER")"
q cmd split-view
check "the same command ends it, and closes nothing" "None 3" "$(j "str($L)+' '+str(len(T))")"
WHOLE="$(j "s['layout']['content_w']")"
q drag-hold 0 900 300
check "a tab held over the page is offered that half" right "$(j "s['layout']['drop_side']")"
check "and the page makes room for it" True "$(j "abs(s['layout']['content_w']*2+8-$WHOLE)<=1")"
q drag-tab 0 900 300
check "and dropped there, is beside it" "links two home*" "$(j "$ORDER")"
q cmd close-tab
check "closing one leaves the other" "links two*" "$(j "$ORDER")"
check "alone" None "$(j "$L")"
q cmd select-tab-1; q context tab 1; q pick "Open in Split View"
q space new Else; q space switch 0
check "a split waits in its space" "[0, 1]" "$(j "$L[:2]")"
q space switch 1; q open "$W/"; loaded
ev "(()=>{window.full=innerWidth;window.narrow=0;const r=document.documentElement;new ResizeObserver(()=>{if(r.clientWidth<full*.7)narrow++}).observe(r);return 1})()" >/dev/null
for i in 1 2 3; do q space switch 0; sleep 0.5; q space switch 1; sleep 0.5; done
check "a page back from beside a split has its whole width at once" "0 true" "$(ev "narrow+' '+(innerWidth==full)" | tr -d '"')"
q cmd close-tab; q space switch 0
q tab move-space 0 1; q space switch 1
check "and moves to another as one" "True 1" "$(j "str($L is not None)+' '+str(s['spaces']['active'])")"
q cmd toggle-sidebar; sleep 0.3; q cmd toggle-vertical-tabs; sleep 0.3; q ink open; sleep 0.3; q ink close; sleep 0.8
check "nothing is out of place" "[]" "$("$CTL" check | python3 -c 'import json,sys; print(json.load(sys.stdin)["faults"])')"
q drag-split 500; sleep 1.5; cp "$DIM_DATA_DIR/spaces.json" "$TMP/split.json"
check "it is saved" True "$(python3 -c "import json; b=json.load(open('$TMP/split.json'))['tab_beside']; print(any(b) and 0<max(filter(None,b))<1)")"
q space delete 1
# the same with the mouse: a press goes to the tab before the drag starts
while [ "$(j "len(T)")" -gt 1 ]; do q cmd last-tab; q cmd close-tab; done
q open "$W/two"; loaded; q cmd select-tab-1; q cmd close-tab; q open "$W/"; loaded; q open "$W/links.html"; loaded
q cmd select-tab-1; sleep 0.4
TAB1="$(j "T[1]['at']")"
q mouse hold $TAB1 900 300; until_is "s['layout']['drop_side']" right 3
check "a tab dragged over the page is offered a half of the page that was there" "right two* home links" "$(j "s['layout']['drop_side']+' '+$ORDER")"
q mouse move $TAB1; until_is "a['title']" home 3
check "taken back, it is the one on show again" "None home" "$(j "str(s['layout']['drop_side'])+' '+a['title']")"
q mouse move 900 300; until_is "s['layout']['drop_side']" right 3; q mouse drop 900 300; until_is "$L is not None" True 3
check "let go there, it is beside that page" "two home* links" "$(j "$ORDER")"
GAP="$(j "int(s['layout']['content_x']+$L[2]+4)")"
q mouse drag $GAP 300 $((GAP-120)) 300; sleep 0.5
check "the mouse drags the gap" True "$(j "abs($L[3]-$L[2]-240)<=4")"
q cmd split-view; sleep 0.4
q mouse drag $(j "T[1]['at']") $(j "int(s['layout']['content_x']+80)") 300; until_is "$L is not None" True 3
check "the tab on show can be dragged there too, beside the last one" "home* two links" "$(j "$ORDER")"
q cmd split-view; q cmd toggle-vertical-tabs; sleep 0.6; q cmd select-tab-3
q mouse drag $(j "T[0]['at']") 900 400; until_is "$L is not None" True 3
check "and from tabs at the side" "two links home*" "$(j "$ORDER")"
check "the active one has more of their row" True "$(j "T[2]['w']>T[1]['w']*1.3")"
q click tab 1; until_is "T[1]['w']>T[2]['w']*1.3" True 3
check "whichever that is" True "$(j "T[1]['w']>T[2]['w']*1.3")"
# A sidebar that floats over the page gets out of the way of a tab.
q cmd split-view; q cmd toggle-sidebar; sleep 0.4; q peek; sleep 0.3
SIDE="str(s['layout']['floating'])+' '+str(s['layout']['drop_side'])"; WAS="$(j "$ORDER")"; ROW="$(j "T[0]['at']")"
q mouse hold $ROW 200 300; sleep 0.3
check "a tab dragged in a floating sidebar keeps it open" "True None" "$(j "$SIDE")"
q mouse move 900 300; until_is "$SIDE" "False right" 3
check "past it, it closes" "False right" "$(j "$SIDE")"
q mouse move 100 300; until_is "$SIDE" "False left" 3
check "and the page is free where it was" "False left" "$(j "$SIDE")"
q mouse move 4 300; until_is "$SIDE" "True None" 3
check "the window's edge brings it back" "True None" "$(j "$SIDE")"
q mouse move $ROW; sleep 0.3; q mouse drop $ROW; sleep 0.3
check "to put the tab back in its place" "True $(echo $WAS | tr -d '*')" "$(j "str(s['layout']['floating'])+' '+$ORDER" | tr -d '*')"
q mouse hold $ROW 900 300; until_is "$SIDE" "False right" 3; q mouse move 100 300; until_is "$SIDE" "False left" 3; q mouse drop 100 300; until_is "$L is not None" True 3
check "let go on the page, it is beside the other, and the sidebar stays away" "False None True" "$(j "$SIDE+' '+str(T[$L[0]]['active'])")"
check "with nothing out of place" "[]" "$("$CTL" check | python3 -c 'import json,sys; print(json.load(sys.stdin)["faults"])')"
q cmd toggle-sidebar; sleep 0.4
q click tab 2
q cmd split-view; q cmd toggle-vertical-tabs; sleep 0.6
check "nothing is out of place after that" "[]" "$("$CTL" check | python3 -c 'import json,sys; print(json.load(sys.stdin)["faults"])')"
# (the sections after this one build on these tabs)
while [ "$(j "len(T)")" -gt 1 ]; do q cmd last-tab; q cmd close-tab; done
q open "$W/two"; loaded; q cmd select-tab-1; q cmd close-tab
q open "$W/"; loaded; q open "$W/links.html"; loaded
check "with one page again, as before" "two home links* None" "$(j "$ORDER+' '+str($L)")"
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
q open "$W/iconpage"; loaded; until_is "a['icon']" True 5
q cmd select-tab-1; q cmd sleep-other-tabs; sleep 0.5
check "a tab put to sleep keeps its icon" "True True" "$(j "str(T[-1]['sleeping'])+' '+str(T[-1]['icon'])")"
q cmd last-tab; loaded; q cmd close-tab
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
q open "$W/oddtitle.html"; loaded; q cmd close-tab; q cmd close-tab; q cmd history; until_is "a['title']" History
check "a page's title cannot break the list" true "$(ev "[...document.querySelectorAll('.t')].some(t => t.textContent === 'odd <!--<script> </script> title')")"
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
q eval "(localStorage.setItem('k','v'), 1)"; q window private; sleep 0.8
q cmd clear-all-site-data; until_is "'website data cleared' in s['status']['info']" True 6
q window close; sleep 0.6; q cmd reload; loaded
check "a private window's Clear all reaches the ordinary data" null "$(ev "localStorage.getItem('k')")"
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
P="s['space_panel']"
at() { j "' '.join(str(round(v)) for v in s['spaces']['chips'][$1])"; }
# (A left click on the title bar of an app that is not in front only brings it there.)
q space click 1
check "a click on the space on show leaves it alone" "1 None" "$(j "str(s['spaces']['active'])+' '+str($P)")"
q mouse right $(at 0); until_is "$P is not None" True 3
check "a right-click on another opens its panel, and stays here" "1 [Blue] [Match the color] [Pages: Auto]" "$(j "str(s['spaces']['active'])+' '+' '.join(x for x in $P if x[0]=='[')")"
q mouse left 700 600; until_is "$P" None 3
check "a click elsewhere closes it" None "$(j "$P")"
q space panel 0; q mouse escape; until_is "$P" None 3
check "and so does Escape" None "$(j "$P")"
q downloads toggle; q space click 0
check "a click on a space closes what is open and goes there" "0 False" "$(j "str(s['spaces']['active'])+' '+str(s['dl']['open'])")"
q space switch 1; q mouse right $(at 1); until_is "$P is not None" True 3
check "a right-click on the space on show opens its panel" "[Red] [Match the color] [Pages: Auto]" "$(j "' '.join(x for x in $P if x[0]=='[')")"
q pick Teal
check "which colors it" "6737100 [Teal]" "$(j "str(s['spaces']['list'][1]['color'])+' '+$P[5]")"
q pick Ember; until_is "'[Ember]' in $P" True 5
check "and pours an ink for it" "True True" "$(j "str('[Ember]' in $P)+' '+str(s['spaces']['list'][1].get('ink') is not None)")"
q pick "Match the color"
check "or goes back to the ink of its color" "True True" "$(j "str('[Match the color]' in $P)+' '+str(s['spaces']['list'][1].get('ink') is None)")"
show() { c ink | python3 -c "import json,sys; print(json.load(sys.stdin)['opacity'])"; }
DR=$(c drawer | python3 -c "import json,sys; x,y,w,h=json.load(sys.stdin)['frame']; print(x+90,y+156,x+160,y+156)")
q mouse drag $DR; n=30; until grep -qs '"opacity": *0.5' "$DIM_DATA_DIR/spaces.json" || [ $n = 0 ]; do sleep 0.1; n=$((n-1)); done
check "its slider sets how much of the ink shows, at once and for good" "0.5 0.5" "$(show) $(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/spaces.json'))['spaces'][1]['opacity'])")"
OFF=$(c drawer | python3 -c "import json,sys; x,y,w,h=json.load(sys.stdin)['frame']; print(x+90,y+156,x+97,y+400)")
q mouse drag $OFF; until_is "s['spaces']['list'][1].get('opacity')" 0.1 3
check "it follows the pointer off its line, until let go" 0.1 "$(show)"
q pick Dusk; q space opacity 0.7; q pick "Match the color"
check "another ink and back leave it there" "0.7 0.7 None" "$(show) $(j "str(s['spaces']['list'][1]['opacity'])+' '+str(s['spaces']['list'][1].get('ink'))")"
q space panel 1; q space panel 0; q space opacity 0.4
check "for another space, one goes there to see it" "0 0.4 0.7" "$(j "str(s['spaces']['active'])+' '+str(s['spaces']['list'][0]['opacity'])+' '+str(s['spaces']['list'][1]['opacity'])")"
q space opacity 0.2; q space switch 1; q space panel 1
q pick Red; q space panel 1
check "it closes again" None "$(j "$P")"
q space panel 0; q pick Rename
check "the panel of another space leaves this one on show" "1 0 None" "$(j "str(s['spaces']['active'])+' '+str(s['naming']['space'])+' '+str($P)")"
q folder cancel; q space panel 1; q pick Rename
check "a space is renamed in its chip, without a dialog" "1 Office True None" "$(j "str(s['naming']['space'])+' '+s['naming']['text']+' '+str(s['naming']['focused'])+' '+str(s['dialog'])")"
q folder type Studio; q folder end
check "the typed name is kept" "Studio None" "$(j "s['spaces']['list'][1]['name']+' '+str(s['naming'])")"
q space name 0; q folder type Nope; q folder cancel
check "Escape keeps the old name of a space" Home "$(j "s['spaces']['list'][0]['name']")"
q space name 1; q folder type "   "; q folder end
check "a space is never left without a name" Studio "$(j "s['spaces']['list'][1]['name']")"
q space name 1; q folder type Office; q cmd palette; sleep 0.3
check "typing elsewhere keeps a space's name too" "Office None" "$(j "s['spaces']['list'][1]['name']+' '+str(s['naming'])")"
q key esc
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
check "a sleeping tab keeps no page in memory" 0 "$(j "sum(t['process'] for t in T if t['sleeping'])")"
check "closing a folder tab once only puts it to sleep" True "$(j "T[$(two)]['folder']==$FID and T[$(two)]['sleeping']")"
ACTIVE=$(j "a['id']")
q click close "$(two)"; sleep 0.3
check "closing it again takes it out of the folder" "-1 $KEPT" "$(two) $(j "sum(1 for t in T if t['folder'])")"
check "without leaving the page on show" "$ACTIVE" "$(j "a['id']")"
# A tab that was in a folder has its own name again.
q open "$W/two?named"; loaded; q folder new Gone; q folder put "$(j "next(i for i,t in enumerate(T) if t['active'])")" "$(j "s['folders'][-1]['id']")"
q eval "location.href='/',1"; until_is "a['title']" home 5; loaded; q folder delete "$(j "s['folders'][-1]['id']")"
AT=$(j "a['id']"); q cmd new-tab; q settext "$W/two?after"; q key enter; until_is "a['title']" two 5; q cmd sleep-other-tabs; sleep 0.6
check "a tab asleep is called what it shows, not what its folder kept" "True home $W/" "$(j "next(str(t['sleeping'])+' '+t['title']+' '+t['url'] for t in T if t['id']==$AT)")"
q cmd close-tab; q click close "$(j "next(i for i,t in enumerate(T) if t['id']==$AT)")"; sleep 0.3
# Every tab of a space inside one closed folder: nothing to step through.
q space new Filed; BLANK=$(j "a['id']")
q open "$W/two?1"; loaded; q open "$W/two?2"; loaded
q click close "$(j "next(i for i,t in enumerate(T) if t['id']==$BLANK)")"
q folder new Shut; SHUT=$(j "s['folders'][-1]['id']")
here() { j "' '.join(str(i) for i,t in enumerate(T) if t['space']==s['spaces']['active'])"; }
for i in $(here); do q folder put "$i" "$SHUT"; done
q folder toggle "$SHUT"
q cmd next-tab
check "Next Tab works with every tab in a closed folder" "$W/two?1" "$(j "a['url']")"
q cmd prev-tab
check "and so does Previous Tab" "$W/two?2" "$(j "a['url']")"
q cmd select-tab-1; q cmd last-tab; q cmd move-tab-left; q cmd move-tab-right
check "and the others do no harm" "$W/two?2 2" "$(j "a['url']+' '+str(sum(1 for t in T if t['folder']==$SHUT))")"
q open "$W/two?3"; loaded; q open "$W/two?4"; loaded
q cmd next-tab; ONE=$(j "a['url']"); q cmd next-tab
check "closed folders are skipped when there is more" "$W/two?3 $W/two?4" "$ONE $(j "a['url']")"
q cmd move-tab-left
check "moving a tab keeps it on show" "$W/two?4 $W/two?4" "$(j "a['url']") $(ev 'location.href' | tr -d '"')"
check "and changes places with its neighbour" "$W/two?4 $W/two?3" "$(j "' '.join(t['url'] for t in T if t['space']==s['spaces']['active'] and not t['folder'])")"
q cmd move-tab-left
check "but not with a tab in the folder" "$W/two?4 $W/two?3" "$(j "' '.join(t['url'] for t in T if t['space']==s['spaces']['active'] and not t['folder'])")"
q space delete "$(j "s['spaces']['active']")"
check "deleting a space takes its folder and tabs next door" "2 True" "$(j "str(sum(1 for t in T if t['folder']==$SHUT))+' '+str(next(f['space'] for f in s['folders'] if f['id']==$SHUT)==next(t['space'] for t in T if t['folder']==$SHUT)==s['spaces']['active'])")"
q folder delete "$SHUT"
for i in 1 2 3 4; do q click close "$(j "next(i for i,t in enumerate(T) if t['url']=='$W/two?$i')")"; done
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
# Two folders of the same name, and one of them updated to ask for more.
for d in a b; do mkdir -p "$TMP/$d"; cp -R "$HERE/tests/ext/asker" "$TMP/$d/asker"; q ext add "$TMP/$d/asker"; done
until_is "len(s['extensions'])" 2
check "extensions from folders of one name have storage of their own" 2 "$(j "len({i['id'] for i in s['ext_items']})")"
q ext remove 1; until_is "len(s['extensions'])" 1
can() { q open "$W/two?$1"; loaded; until_ev "!!document.documentElement.dataset.can" true 5; ev "document.documentElement.dataset.can"; q cmd close-tab; }
check "it can do what was agreed to" '"tabs"' "$(can 1)"
sed -i '' 's/"tabs"/"tabs", "cookies"/' "$TMP/a/asker/manifest.json"
q ext toggle 0; q ext toggle 0; until_is "bool(s['dialog'])" True 6
check "an update that wants more asks" "“Dim Asker” asks for more than before Allow Not Now" "$(j "s['dialog']['title']+' '+' '.join(s['dialog']['buttons'])")"
check "and says what" True "$(j "'Use: cookies' in s['dialog']['text']")"
q dialog 1; until_is "s['dialog']" None 4
check "without a yes it goes on as before" '"tabs"' "$(can 2)"
q ext toggle 0; q ext toggle 0; until_is "bool(s['dialog'])" True 6; q dialog 0; until_is "s['dialog']" None 4
check "with a yes it gets it" '"cookies tabs"' "$(can 3)"
q ext toggle 0; q ext toggle 0; until_is "len(s['extensions'])" 1; sleep 0.5
check "and is not asked about again" None "$(j "s['dialog']")"
q ext remove 0; until_is "len(s['extensions'])" 0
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
KNOWN=$(j "len(s['downloads'])")
q window private; sleep 0.8; PRIVATE=$(j "s['window']['number']")
check "a private window is marked private" "3 True" "$(j "str(s['windows']['count'])+' '+str(s['windows']['private'])")"
PRIVATE=$(j "s['window']['number']"); q open "$W/two?private-visit"; loaded
check "it loads pages" two "$(j "a['title']")"
q open "$W/attach?private"; until_is "len(s['downloads'])" 1
check "its downloads are listed there" 1 "$(j "len(s['downloads'])")"
HIDDEN=$(j "s['downloads'][0][0]"); sleep 0.5
q window focus "$MAIN"
check "and nowhere else" "$KNOWN no" "$(j "len(s['downloads'])") $(grep -qF "$HIDDEN" "$DIM_DATA_DIR/downloads.json" && echo yes || echo no)"
q window focus "$PRIVATE"
# What one tab of it signs in to, its other tabs know; nobody else does.
ICONS() { ls "$DIM_DATA_DIR/icons" 2>/dev/null | wc -l | tr -d ' '; }
HAD=$(ICONS)
q open "$W/iconpage?private"; loaded; until_is "a['icon']" True 5
check "a private tab shows its icon" True "$(j "a['icon']")"
check "but leaves none on disk" "$HAD" "$(ICONS)"
q eval "(document.cookie='who=me;path=/',1)"
q open "$W/two?again"; loaded
check "private tabs share what they are signed in to" '"who=me"' "$(ev "document.cookie")"
q eval "(window.open('$W/two?popup'),1)"; until_is "a['url']" "$W/two?popup" 5; loaded
check "so do pop-ups" '"who=me"' "$(ev "document.cookie")"
q open "$W/links.html"; loaded; N=$(j "len(T)"); press same cmd; until_is "len(T)" $((N+1)) 5; q cmd last-tab; loaded
check "and links opened with ⌘-click" "$((N+1)) two \"who=me\"" "$(j "str(len(T))+' '+a['title']") $(ev "document.cookie")"
q window private; sleep 0.8; q open "$W/two?other"; loaded
check "another private window starts afresh" '""' "$(ev "document.cookie")"
q window close; sleep 0.6
q window focus "$SECOND"; q open "$W/two?normal"; loaded
check "and ordinary windows learn nothing" '""' "$(ev "document.cookie")"
q cmd close-tab
q window private; sleep 0.8; q open "$W/two?fresh"; loaded
q eval "(document.cookie='p=1;path=/',1)"
q cmd clear-all-site-data; until_is "'website data cleared' in s['status']['info']" True 6; loaded
check "clearing all data clears a private window too" '""' "$(ev "document.cookie")"
q window close; sleep 0.6
q window focus "$PRIVATE"; q window close; until_is "s['windows']['count']" 2 4
check "closing it leaves the others" 2 "$(j "s['windows']['count']")"
# A right-click menu is about the window it was opened in.
q window focus "$MAIN"; FOLDERS=$(j "len(s['folders'])")
q context tab 0; q window focus "$SECOND"; q pick "New Folder with This Tab"; sleep 0.3
check "a menu acts on its own window" "0 $((FOLDERS+1))" "$(j "len(s['folders'])") $(q window focus "$MAIN"; j "len(s['folders'])")"
q folder cancel; q folder delete "$(j "s['folders'][-1]['id']")"
q context tab 0; q window focus "$SECOND"
check "it offers the other window by its page" True "$(q window focus "$MAIN"; c context tab 0 | grep -q "Window with “New Tab”" && echo True)"
# Closing a window with a folder in it by mistake.
q window new; sleep 0.5; q open "$W/two?third"; loaded; q folder new Precious; q window close; sleep 0.6
check "a closed window is gone" 2 "$(j "s['windows']['count']")"
check "Dim says how to get it back" True "$(for n in "$MAIN" "$SECOND"; do q window focus "$n"; j "'⇧⌘T' in s['status']['info']"; done | sort | tail -1)"
q cmd reopen-closed-tab; sleep 0.8
check "reopening brings back its folder and page" "3 Precious True" "$(j "str(s['windows']['count'])+' '+s['folders'][0]['name']+' '+str(any('third' in t['url'] for t in T))")"
q folder delete "$(j "s['folders'][0]['id']")"; q window close; sleep 0.6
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

# (A scroll bar that is always there, as with a mouse, lies on that color.)
under() { q open "data:text/html,<title>$1</title><body style='background:$1;height:4000px'>"; until_is "a['title']" "$1"; sleep 0.5; "$CTL" under-page | python3 -c 'import json,sys; print(json.load(sys.stdin)["value"])'; q cmd close-tab; }
check "a light page lies on its own color" 1.0 "$(under white)"
check "and a dark one on its own" 0.0 "$(under black)"

echo "start page and tour"
SITE_ICONS() { find "$DIM_DATA_DIR/icons" -name 'site-*' 2>/dev/null | wc -l | tr -d ' '; }
q open "$W/iconpage"; loaded; until_is "a['icon']" True 5; q cmd close-tab
check "a site's icon is kept for the start page" 1 "$(SITE_ICONS)"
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
ev 'document.getElementById("next").click(),1' >/dev/null
WHAT="s['shown'],s['tone']"
check "a tour opened later pours nothing by itself" "True night" "$(inkj)"
ev 'document.querySelector("#inks [data-i=\"5\"]").click(),1' >/dev/null; until_ink "$WHAT" "True day"
check "picking an ink dresses the window" "True day" "$(inkj)"
until_ev 'document.documentElement.className' '"day"'
check "and the page's text follows it" '"day"' "$(ev 'document.documentElement.className')"
WHAT="s['id']"; HAD=$(inkj)
ev 'document.querySelector("main").dispatchEvent(new MouseEvent("click",{bubbles:true,clientX:500,clientY:300})),1' >/dev/null; until_ink "str(s['id'])!=h" True
WHAT="str(s['id'])!=h,s['shown']"; check "a click on the page adds a drop" "True True" "$(inkj)"
WHAT="s['id']"; until_named "$(inkj)"
check "and only the new ink stays on disk" 2 "$(files)"
check "there is no plain one to pick" 6 "$(ev 'document.querySelectorAll("#inks button").length')"
q ink remove; WHAT="s['stock']>0,s['tone']"; check "without it the space has the ink of its color" "True night" "$(inkj)"
ev 'document.querySelector("#engines [data-i=\"1\"]").click(),1' >/dev/null; sleep 0.3
check "a search engine can be chosen" "https://duckduckgo.com/?q=" "$(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/config.json'))['search_url'])")"
ev 'document.querySelector("#engines [data-i=\"0\"]").click(),1' >/dev/null; sleep 0.3
ev 'document.getElementById("skip").click(),1' >/dev/null; until_is "a['title']" "New Tab" 5
check "skipping lands on the start page" true "$(ev 'document.getElementById("q") !== null')"
CLEAR="s['layout']['clear']"
check "which lists the sites visited most" "\"127.0.0.1:$PORT\"" "$(ev 'document.querySelector(".site").title')"
until_ev 'document.querySelector(".site img")?.naturalWidth' 64
check "with their icons" 64 "$(ev 'document.querySelector(".site img")?.naturalWidth')"
check "the ink shows through it" "[True, False] night rgba(0, 0, 0, 0)" "$(j "$CLEAR") $(ev 'document.documentElement.className+" "+getComputedStyle(document.documentElement).backgroundColor' | tr -d '"')"
q open "$W/iconpage"; loaded; until_is "a['icon']" True 5; rm "$DIM_DATA_DIR"/icons/site-*
q cmd prev-tab; until_is "a['title']" "New Tab" 3; q cmd reload; sleep 0.5; until_ev 'document.querySelector(".site img")?.naturalWidth' 64
check "or that of an open tab" "0 64" "$(SITE_ICONS) $(ev 'document.querySelector(".site img")?.naturalWidth')"
q click close "$(j "max(i for i,t in enumerate(T) if t['title']=='iconpage')")"; until_is "a['title']" "New Tab" 3
q open "$W/two"; loaded
check "but not through a site" "[False, False]" "$(j "$CLEAR")"
q ink open; q ink drop 400 300; q ink knob 3 1; q ink close; q cmd prev-tab; until_ev 'document.documentElement.className' '"day"'
check "one behind another tab hears of new ink too" '"New Tab" "day"' "$(ev document.title) $(ev 'document.documentElement.className')"
q ink remove; until_ev 'document.documentElement.className' '"night"'
check "and one on screen at once" '"night"' "$(ev 'document.documentElement.className')"
q ink sight 1 0; until_ev 'document.documentElement.className' '"plain"'
check "with Reduce Transparency it has a plain background" '"rgb(13, 15, 18)"' "$(ev 'getComputedStyle(document.documentElement).backgroundColor')"
q ink sight 0 0; until_ev 'document.documentElement.className' '"night"'
I=$(j "next(i for i,t in enumerate(T) if t['active'])"); q cmd next-tab; q drag-tab "$I" 1100 300; until_is "$CLEAR" "[False, True]" 4
check "beside a site only its half is clear" "[False, True] New Tab" "$(j "$CLEAR") $(j "a['title']")"
q cmd split-view; until_is "s['layout']['split']" None 3
check "and alone again, the whole page" "[True, False] New Tab" "$(j "$CLEAR") $(j "a['title']")"
q click close "$(j "max(i for i,t in enumerate(T) if t['title']=='two')")"
until_is "a['title']" "New Tab" 3
ev "location.href='dim://go?q='+encodeURIComponent('127.0.0.1:$PORT/two'),1" >/dev/null; until_is "a['title']" two 5
check "its search box goes to an address" "$W/two" "$(j "a['url']")"
check "and leaves the ink behind" "[False, False]" "$(j "$CLEAR")"
q cmd clear-history; check "clearing the history forgets the sites' icons" 0 "$(SITE_ICONS)"
q cmd close-tab
check "nothing is left behind" "$BEFORE" "$(j "len(T)")"
fi

# --- quit and restore ------------------------------------------------------
if section session; then
echo "quit and restore"
# What is to come back: a tab in a folder, a finished download and a paused one.
q open "$W/two?filed"; loaded; q folder new Kept
q folder put "$(j "next(i for i,t in enumerate(T) if t['active'])")" "$(j "s['folders'][-1]['id']")"
q open "$W/attach"; until_is "any(d[0].startswith('attached') for d in s['downloads'])" True; q cmd close-tab
q open "$W/slow"; until_is "len(s['downloading'])" 1; until_is "s['downloading'][0][1] not in ('', '0%')" True 6; q cmd close-tab
q downloads toggle; q downloads act 0; until_is "len(s['downloading'])" 0; q downloads toggle
q open "$W/iconpage"; loaded; until_is "a['icon']" True 5
q space new Later; q open "$W/two"; loaded
q open "$W/two?asleep"; loaded; q cmd prev-tab; q cmd sleep-other-tabs; sleep 0.6; q click close "$(j "len(T)-1")"; sleep 0.3
BEFORE=$(j "str(len(s['spaces']['list']))+' '+str(len(s['folders']))+' '+str(len(s['ext_items']))")
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "quit removes the socket" no "$([ -S "$DIM_DATA_DIR/dim.sock" ] && echo yes || echo no)"
check "putting a tab to sleep is no visit" 1 "$(python3 -c "import json; print(next(v['visits'] for v in json.load(open('$DIM_DATA_DIR/history.json')) if v['url'].endswith('?asleep')))")"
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
check "finished downloads are remembered" True "$(j "any(d[0].startswith('attached') for d in s['downloads'])")"
q downloads toggle; sleep 0.3
check "and so is the paused one, still resumable" True "$(j "any(r[0]=='stopped' and r[1].startswith('slow') and r[2].startswith('Paused at') for r in s['dl']['rows'])")"
q downloads toggle

echo "windows that close, and crashes"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
WAS_DIR=$DIM_DATA_DIR; export DIM_DATA_DIR="$TMP/closing"; mkdir -p "$DIM_DATA_DIR"; launch
names() { j "' '.join(x['name'] for x in s['spaces']['list'])"; }
again() { q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; launch; sleep 0.5; }
q open "$W/two?first"; loaded; q space new Work; q open "$W/two?work"; loaded; q folder new Papers
FIRST=$(j "s['window']['number']")
q window private; sleep 0.5; q window focus "$FIRST"; q window close; sleep 0.6
check "only the private window is left" "1 True" "$(j "str(s['windows']['count'])+' '+str(s['windows']['private'])")"
q quit; wait "$APP_PID" 2>/dev/null; launch; sleep 0.5
check "spaces survive closing their window next to a private one" "1 Home Work Papers" "$(j "s['windows']['count']") $(names) $(j "s['folders'][0]['name']")"
FIRST=$(j "s['window']['number']"); q window new; sleep 0.5; q open "$W/two?other"; loaded
q window focus "$FIRST"; q window close; sleep 0.6; q window new; sleep 0.6
check "and next to an ordinary one: a new window has them" "2 Home Work" "$(j "s['windows']['count']") $(names)"
q window close; sleep 0.6; again
check "at the next launch both are there" 2 "$(j "s['windows']['count']")"
for n in $(j "' '.join(map(str, s['windows']['numbers']))"); do q window focus "$n"; [ "$(names)" = Home ] && q window close; done; sleep 0.6; again
check "a plain window closed on purpose stays closed" "1 Home Work" "$(j "s['windows']['count']") $(names)"
HAD=$DIM_DATA_DIR; q quit; wait "$APP_PID" 2>/dev/null; export DIM_DATA_DIR="$TMP/plain"; mkdir -p "$DIM_DATA_DIR"; launch
q open "$W/two?one"; loaded; q window new; sleep 0.5; q open "$W/two?two"; loaded; q window new; sleep 0.5; q open "$W/two?three"; loaded; again
check "windows with only tabs in them come back" "3 one three two" "$(j "s['windows']['count']") $(for n in $(j "' '.join(map(str, s['windows']['numbers']))"); do q window focus "$n"; j "a['url'].split('?')[1]"; done | sort | xargs)"
q quit; wait "$APP_PID" 2>/dev/null; export DIM_DATA_DIR=$HAD; launch
sleep 0.5; q open "$W/two?killed"; loaded; sleep 6
kill -9 "$APP_PID"; wait "$APP_PID" 2>/dev/null; rm -f "$DIM_DATA_DIR/dim.sock"; launch; sleep 0.5
check "tabs and history survive a crash" "True yes" "$(j "any('killed' in t['url'] for t in T)") $(grep -q "two?killed" "$DIM_DATA_DIR/history.json" && echo yes || echo no)"
# The blank tab comes first and is not saved.
q space new Third; q open "$W/two?a"; loaded; q open "$W/two?b"; loaded; q cmd prev-tab; again
check "the tab that was on show comes back" "$W/two?a" "$(j "a['url']")"
"$DIMW" > "$TMP/second.log" 2>&1; SECOND_EXIT=$?
check "a second copy leaves this profile alone" "1 True" "$SECOND_EXIT $(j "s['ok']")"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
echo '{"spaces":[{"na' > "$DIM_DATA_DIR/spaces.json"; launch; sleep 0.5
check "a damaged file is kept aside" '{"spaces":[{"na' "$(cat "$DIM_DATA_DIR/spaces.json.bad")"
check "and Dim says so" True "$(j "'spaces.json.bad' in s['status']['info']")"

echo "quitting while downloading"
rm -f "$DIM_DOWNLOAD_DIR"/slow*
q quit-answer keep; q open "$W/slow?quit"; until_is "len(s['downloading'])" 1; q quit; sleep 0.8
check "Keep Downloading keeps Dim open" 1 "$(j "len(s['downloading'])")"
q window close; sleep 0.8
check "also when closing the last window" "1 1" "$(j "str(len(s['downloading']))+' '+str(s['windows']['count'])")"
q quit-answer quit; q quit; n=60; while kill -0 "$APP_PID" 2>/dev/null && [ $n -gt 0 ]; do sleep 0.1; n=$((n-1)); done
check "Quit Anyway quits" no "$(kill -0 "$APP_PID" 2>/dev/null && echo yes || echo no)"
wait "$APP_PID" 2>/dev/null; APP_PID=; launch; q downloads toggle; sleep 0.4
check "the download is paused at the next launch" "stopped True" "$(j "s['dl']['rows'][0][0]+' '+str(s['dl']['rows'][0][2].startswith('Paused at'))")"
q downloads act 0; until_is "len(s['downloads'])" 1 12
check "and can be finished" "4000000 1" "$(stat -f %z "$DIM_DOWNLOAD_DIR/slow.bin" 2>/dev/null) $(j "len(s['dl']['rows'])")"
q downloads toggle
q open "$W/slow?crash"; until_is "len(s['downloading'])" 1; sleep 0.5
kill -9 "$APP_PID"; wait "$APP_PID" 2>/dev/null; rm -f "$DIM_DATA_DIR/dim.sock"; launch; q downloads toggle; sleep 0.4
check "after a crash it can be started again" "stopped slow (2).bin Failed" "$(j "' '.join(s['dl']['rows'][0])")"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR=$WAS_DIR; launch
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
loaded; q eval "(()=>{const f=document.createElement('iframe');f.id='box';f.src='/inline/box/box.html';document.body.append(f);return 1})()" >/dev/null
BOX="getComputedStyle(document.getElementById('box').contentDocument.body).display"
until_ev "$BOX" '"block"' 5; sleep 0.4; BEFORE=$(ev "$BOX")
echo 'body{display:flex}' > "$EXT/1password-app/inline/box/late.css"; until_ev "$BOX" '"flex"' 8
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
L="http://localhost:$PORT"; F="$TMP/lists-src"
# A site for the lists to come from: `lists WORD` puts up a pair that blocks
# /WORD-easylist and /WORD-easyprivacy anywhere. (Real ones are never short.)
lists() { mkdir -p "$F"; for f in easylist easyprivacy; do { printf '[Adblock Plus 2.0]\n/%s-%s^\n' "$1" $f; python3 -c "print('! padding\n'*1200)"; } > "$F/$f.txt"; done; }
# Ask for an address from a page of another site: reached or blocked?
reach() { ev "window.r='',fetch('$1',{mode:'no-cors'}).then(()=>r='reached',()=>r='blocked'),1" >/dev/null; until_ev "r!==''" true 5; ev "r" | tr -d '"'; }
relaunch() { [ -n "$APP_PID" ] && { q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; }; DIM_FILTER_LISTS="${1:-file://$F}" launch; q open "$L/two"; loaded; }
fresh() { q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; export DIM_DATA_DIR="$TMP/$1"; mkdir -p "$DIM_DATA_DIR/filters"; }
in_force() { until_is "str(s['blocker']['full_lists'])+' '+str(s['blocker']['building'])" "${1:-1} False" 15; }

# Lists on disk that are newer than the compiled ones, so the old go.
fresh lists
for f in easylist easyprivacy; do printf '[Adblock Plus 2.0]\n/old-%s^\n' $f > "$DIM_DATA_DIR/filters/$f.txt"; done
echo "dim-full2-old-0" > "$DIM_DATA_DIR/filters/active.txt"
echo "127.0.0.1/mine # my own" > "$DIM_DATA_DIR/blocklist.txt"
relaunch; in_force; loaded
check "updated lists replace the old ones" "1 False" "$(j "str(s['blocker']['full_lists'])+' '+str(s['blocker']['building'])")"
check "and Dim is still running" yes "$(kill -0 "$APP_PID" 2>/dev/null && echo yes || echo no)"
q cmd reload; loaded
check "what is on a list is blocked" "blocked blocked reached" "$(reach "$W/old-easylist") $(reach "$W/old-easyprivacy") $(reach "$W/two")"
check "but not what only starts the same" reached "$(reach "$W/old-easylists")"
check "and so are the hosts in blocklist.txt" blocked "$(reach "$W/mine")"
ev "window.ws={},['mine','other'].forEach(n=>{const s=new WebSocket('ws://127.0.0.1:$PORT/'+n);s.onopen=()=>ws[n]='open';s.onerror=()=>ws[n]=ws[n]||'blocked'}),1" >/dev/null; until_ev "Object.keys(ws).length" 2 5
check "web sockets too" '"blocked open"' "$(ev "ws.mine+' '+ws.other")"
IDS=$(cat "$DIM_DATA_DIR/filters/active.txt")
q settings open; q settings set block off; q cmd reload; loaded
check "with blocking off nothing is stopped" "reached reached 0" "$(reach "$W/old-easylist") $(reach "$W/mine") $(j "a['blocked']")"
q settings set block on; q settings close; q cmd reload; loaded
check "and with it on again it is" "blocked blocked" "$(reach "$W/old-easylist") $(reach "$W/mine")"

# Old lists, and a network that answers with its sign-in page.
lists new; for f in easylist easyprivacy; do echo "<html>Sign in" > "$F/$f.txt"; touch -t 202001010000 "$DIM_DATA_DIR/filters/$f.txt"; done
relaunch; in_force
check "a refresh that fails keeps the lists there are" "$IDS blocked" "$(cat "$DIM_DATA_DIR/filters/active.txt") $(reach "$W/old-easylist")"
lists new; q wake; until [ "$(cat "$DIM_DATA_DIR/filters/active.txt")" != "$IDS" ] || [ $((n=${n:-150}-1)) -le 0 ]; do sleep 0.1; done; in_force; q cmd reload; loaded
check "they are refreshed while Dim runs, after waking" "blocked reached" "$(reach "$W/new-easylist") $(reach "$W/old-easylist")"
# One damaged on disk, though not old.
echo "<html>" > "$DIM_DATA_DIR/filters/easylist.txt"; relaunch; in_force
until grep -q Adblock "$DIM_DATA_DIR/filters/easylist.txt" || [ $((m=${m:-100}-1)) -le 0 ]; do sleep 0.1; done
check "a damaged list is fetched again" yes "$(grep -q Adblock "$DIM_DATA_DIR/filters/easylist.txt" && echo yes || echo no)"

# The first launch, without a network.
fresh offline; rm -rf "$F"; relaunch; until_is "s['blocker']['building']" False 10
q eval "fetch('https://ad.doubleclick.net/x',{mode:'no-cors'}).catch(()=>0), 1"; until_is "a['blocked']" 1 5
check "offline at first, the built-in hosts are blocked" "0 1" "$(j "str(s['blocker']['full_lists'])+' '+str(a['blocked'])")"
lists late; q wake; in_force; q cmd reload; loaded
check "the lists follow once there is a network" "1 blocked" "$(j "s['blocker']['full_lists']") $(reach "$W/late-easylist")"

# Blocking switched off before the first launch.
fresh off; echo '{"block_trackers":false,"onboarded":true}' > "$DIM_DATA_DIR/config.json"; relaunch; q wake; sleep 1
check "with blocking off no list is fetched" "" "$(ls "$DIM_DATA_DIR/filters")"
q settings open; q settings set block on; q settings close; in_force
check "switching it on fetches them" 1 "$(j "s['blocker']['full_lists']")"
fi

if section ink; then
echo "ink themes"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/painted"; mkdir -p "$DIM_DATA_DIR"; launch
WHAT="s['stock'],s['glass'],s['tone']"
check "a space starts with the ink of its color" "1 False night" "$(inkj)"
q space color 0 4; check "which follows the color" "5 False night" "$(inkj)"; q space color 0 0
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
DAY='matchMedia("(prefers-color-scheme: light)").matches'
check "pages are light on bright ink, Dim's own too" "true day" "$(ev "$DAY+' '+document.documentElement.className" | tr -d '"')"
q space new Other
until_ev "document.title" '"New Tab"'; check "and dark on dark ink" "false night" "$(ev "$DAY+' '+document.documentElement.className" | tr -d '"')"
q space panel 1; q pick "Pages: Light"
check "a space can have light pages on dark ink" "true [Pages: Light]" "$(ev "$DAY") $(j "' '.join(x for x in s['space_panel'] if x[:3]=='[Pa')")"
q space switch 0; q space panel 0; q pick "Pages: Dark"
check "and another dark ones on bright ink" false "$(ev "$DAY")"
q pick "Pages: Auto"; q space panel 0
check "or go back to following the ink" "true None" "$(ev "$DAY") $(j "s['spaces']['list'][0].get('light')")"
q space switch 1
check "a new space has ink too" "True 1 night" "$(inkj)"
q space switch 0
check "each space has its own" "True 1 day" "$(inkj)"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "it is on disk" 2 "$(files)"
launch
check "and there after a restart" "True 1 day" "$(inkj)"
check "with its light pages" true "$(ev "$DAY")"
q space switch 1; check "and the choice made for the other space" "true True" "$(ev "$DAY") $(j "s['spaces']['list'][1].get('light')")"; q space switch 0
q ink open; q ink knob 3 0; q ink close
check "the light can be changed on dry ink" "True 1 night" "$(inkj)"
check "and pages go with it" false "$(ev "$DAY")"
WHAT="l['light'],l['undo']"
check "and is remembered" "0.0 False" "$(inkj open)"
WHAT="s['opacity'],s['tone'],s['page']"
q ink knob 4 0.3
check "the ink can be made fainter without painting it again" "0.3 night 1" "$(inkj close)"
sleep 1.3
check "that is saved with the space" 0.3 "$(python3 -c "import json; print(json.load(open('$DIM_DATA_DIR/spaces.json'))['spaces'][0]['ink']['opacity'])")"
q ink open
q ink drop 500 500; q ink close; q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
check "painting again replaces the old files" 2 "$(files)"
WHAT="s['shown'],s['page'],s['tone']"
launch; q cmd new-private-window; until_is "s['windows']['count']" 2; q ink open; q ink drop 400 300
check "a private window can have one" "True 1 night" "$(inkj close)"
q cmd close-tab; until_is "s['windows']['count']" 1; q window focus "$(j "s['windows']['numbers'][-1]")"
check "which is never written down" 2 "$(files)"

# Whatever goes wrong, the ink from before is still there.
WHAT="s['id']"; HAD=$(inkj)
q ink open; q ink drop 700 300; q ink fail
WHAT="str(s['id'])==h,s['shown'],s['page']"
check "if the graphics chip fails the ink stays as it was" "True True 1" "$(inkj close)"
check "and Dim says so" True "$(j "'graphics chip' in s['status']['info']")"
chmod a-w "$DIM_DATA_DIR/ink"; q ink open; q ink drop 700 300
WHAT="str(s['id'])!=h,s['shown']"
check "ink that cannot be written still shows" "True True" "$(inkj close)"
until_is "'could not be saved' in s['status']['info']" True
check "with a word about it" True "$(j "'could not be saved' in s['status']['info']")"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; chmod u+w "$DIM_DATA_DIR/ink"
check "and the one before is kept" 2 "$(files)"
launch; WHAT="str(s['id'])==h,s['shown']"
check "for the next start" "True True" "$(inkj)"
q ink open; q ink drop 100 700; q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
DIM_TEST_MANAGED=1 launch; WHAT="str(s['id'])!=h,s['shown']"
check "ink that is wet when Dim quits is kept" "True True 2" "$(inkj) $(files)"

# As on a Mac whose graphics chip has memory of its own.
q ink open; q ink knob 3 0.5; q ink dye 0; q ink knob 1 1; for at in "60 80" "60 400" "300 60" "700 60" "60 700" "1100 60" "200 250"; do q ink drop $at; done
WHAT="s['shown'],s['tone']"
check "ink works where memory is not shared" "True day" "$(inkj close)"

echo "ink and accessibility"
WHAT="s['shown'],s['glass'],s['tone']"
check "Reduce Transparency: plain bars" "False True plain" "$(inkj sight 1 0)"
check "and back, as soon as it is off" "True False day" "$(inkj sight 0 0)"
WHAT="s['text']"; HAD=$(inkj); WHAT="s['text']!=h"
check "Increase Contrast: stronger text" True "$(inkj sight 0 1)"
q ink sight 0 0; q ink open
WHAT="s['focus'].split('|')[0]"
check "Tab goes through the panel" "AXGroup AXSlider AXRadioButton AXSlider AXSlider AXSlider AXSlider AXButton" "$(echo $(inkj; for n in 1 2 3 4 5 6 7; do inkj tab; done))"
q ink close; q ink open; q ink tab; WHAT="s['focus']"; HAD=$(inkj); q ink less; until_ink "s['focus']!=h" True
WHAT="int(s['focus'].split('|')[2][:-1])-int(h.split('|')[2][:-1])"
check "the arrow keys turn a dial" -5 "$(inkj)"
q ink tab; WHAT="s['focus']"; HAD=$(inkj); q ink less; until_ink "s['focus']!=h" True
WHAT="s['focus'].startswith('AXRadioButton|'),s['focus']!=h"
check "and go through the inks" "True True" "$(inkj)"
q ink close
q ink remove
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
launch
WHAT="s['stock'],s['glass'],s['tone']"
check "removing it brings back the ink of its color" "1 False night 0" "$(inkj) $(files)"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=

echo "ink in motion"
export DIM_DATA_DIR="$TMP/moving"; mkdir -p "$DIM_DATA_DIR"; DIM_MOTION=1 launch
q ink open; until_ink "s['page']<0.1" True; q ink down 300 300
for x in 360 420 480 540 600 660; do q ink move $x 330; done; q ink up
until_ink "l['wet']>0" True; WHAT="l['running'],l['wet']>0"
check "a stir sets the ink moving" "True True" "$(inkj)"
until_ink "l['running'],l['wet']" "False 0.0" 30
WHAT="l['running'],l['wet']"
check "it dries, and then costs nothing" "False 0.0" "$(inkj)"
q ink drop 500 500; WHAT="l['running']"
check "a drop wets it again" True "$(inkj)"
WHAT="s['id']>0,s['shown']"; check "closed while wet it is kept" "True True" "$(inkj close)"
WHAT="s['id']"; until_named "$(inkj)"; check "on disk too" 2 "$(files)"
HAD=$(inkj); q ink open; q ink drop 600 500; q ink fail; until_ink "s['live'] is None" True
WHAT="s['live'],str(s['id'])==h,s['shown']"
check "a graphics chip that fails ends the painting, not the ink" "None True True" "$(inkj)"
WHAT="s['live'] is None"; check "and it can be tried again" False "$(inkj open)"; q ink close
q ink remove; q cmd welcome; until_is "a['title']" "Welcome to Dim" 5; ev 'document.getElementById("next").click(),1' >/dev/null
ev 'document.querySelector("#inks [data-i=\"5\"]").click(),1' >/dev/null
until_ink "l.get('running')" True; WHAT="l.get('running')"
check "the tour pours while one watches" True "$(inkj)"
until_ink "s['live'] is None and s['shown']" True 30
WHAT="s['live'],s['shown']"; check "and lets it dry" "None True" "$(inkj)"
WHAT="s['id']"; until_named "$(inkj)"
q space new A; q space new B; until_ink "s['stock'],s['ready']" "3 0"; q space switch 0; until_ink "s['stock'],s['ready']" "0 1"
WHAT="s['stock'],s['glass'],s['ready']"
check "jumping past a space brings its ink" "0 False 1" "$(inkj)"
q space new Back; q open "$W/two"; loaded; until_is "a['title']" two 5; sleep 0.4
q cmd prev-tab; q cmd next-tab; sleep 0.3
check "a page left for a start page and back at once can be seen" "two []" "$(j "a['title']") $(at_rest)"
q space delete "$(j "s['spaces']['active']")"; q space switch 0; sleep 0.4
# (At once: the next layout would put it back.)
q space switch 1; q space switch 0
check "straight back in a space its page is there" 0 "$(c check | grep -c "0 pages")"
sleep 0.3; check "and nothing is left of the ones that went" "[]" "$(at_rest)"
q space switch 2; until_ink "s['stock'],s['ready']" "3 0"; rm "$DIM_DATA_DIR"/ink/*.jpg; q space switch 0; sleep 0.5
WHAT="s['stock'],s['glass'],s['tone']"
check "ink whose picture is gone leaves that of the color" "1 False night" "$(inkj)"
fi

if section moves; then
echo "on the way"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/moves"; mkdir -p "$DIM_DATA_DIR"
echo '{"vertical_tabs":true,"sidebar_visible":true,"onboarded":true}' > "$DIM_DATA_DIR/config.json"; DIM_MOTION=1 launch "$W/two"; loaded; at_rest >/dev/null
# mv 'expr' -> python over m, what is on its way just now
mv_() { c moving | python3 -c "import json,sys; m=json.load(sys.stdin); print($1)"; }
q open "$W/hang"
check "a new tab with nothing in it yet leaves the page before on screen" "True True 0.0" "$(mv_ "m['waiting'],m['under'],m['page']" | tr -d '(),')"
sleep 0.7; check "but not for long" "False False 1.0 []" "$(mv_ "m['waiting'],m['under'],m['page']" | tr -d '(),') $(at_rest)"
q cmd close-tab; q open "$W/hang"; q click tab 0; sleep 0.4
check "back at once, the page is there" "two 1.0 []" "$(j "a['title']") $(mv_ "m['page']") $(at_rest)"
q open "$W/hang"; q cmd close-tab; sleep 0.4
check "and so it is when the empty one is closed" "[] 1.0" "$(at_rest) $(mv_ "m['page']")"
q open "$W/"; loaded; sleep 0.4
check "a page that comes takes its place" "home False 1.0 []" "$(j "a['title']") $(mv_ "m['waiting'],m['page']" | tr -d '(),') $(at_rest)"
q drag-tab 0 900 300; sleep 0.6; PAIR=$(j "s['layout']['split'][:2]")
check "two pages share the window" True "$(j "s['layout']['split'] is not None")"
q open "$W/hang"; sleep 0.2
check "over two pages too a new one is waited for" "True 0.0" "$(mv_ "m['waiting'],m['card']" | tr -d '(),')"
sleep 0.6; check "and then has the window to itself" "1.0 []" "$(mv_ "m['card']") $(at_rest)"
q cmd close-tab; sleep 0.4; q click tab "$(j "$PAIR[0]")"; sleep 0.5; q open "$W/hang"; q click tab "$(j "$PAIR[0]")"
check "back at once, the two never left" "1.0 1.0" "$(mv_ "m['card'],m['page']" | tr -d '(),')"
sleep 0.4; check "and are there to stay" "$PAIR []" "$(j "s['layout']['split'][:2]") $(at_rest)"
q cmd close-tab; q cmd close-tab; sleep 0.4
q cmd toggle-sidebar; GONE=$(mv_ "m['names']")
check "a sidebar that leaves takes its tabs' names along" True "$GONE"
check "and is gone then" "False []" "$(sleep 0.4; j "s['layout']['sidebar']") $(at_rest)"
q cmd toggle-sidebar; q cmd toggle-sidebar; q cmd toggle-sidebar; sleep 0.4
check "however often it turns back it ends in its place" "True 0.0 []" "$(j "s['layout']['sidebar']") $(mv_ "m['side']") $(at_rest)"
q space new Start; sleep 0.5; q cmd toggle-sidebar
check "the start page's ink goes along with its edge" True "$(mv_ "m['edge']")"
sleep 0.4; q space switch 0; sleep 0.4; q cmd toggle-sidebar; FILL=$(mv_ "m['fill']"); q cmd welcome
check "what a page leaves in its card is not in front of the ink" "True False" "$FILL $(mv_ "m['fill']")"
sleep 0.6; check "all of it comes to rest" "[]" "$(at_rest)"
q cmd next-space; q open "$W/hang"; sleep 0.8
check "a tab opened while a space still fades in is alone in its card" "1.0 1.0 []" "$(mv_ "m['card'],m['page']" | tr -d '(),') $(at_rest)"
# All that shows through a page that fades in stays there until it is covered.
q cmd close-tab; q open "$W/"; loaded; q open "$W/two"; loaded; q open "$W/links.html"; loaded; sleep 0.6; N=$(j "len(s['tabs'])")
q click tab $((N-2)); q click tab $((N-3)); DEEP=$(mv_ "m['deep']"); q click tab $((N-1))
check "the page before the last stays while both fade" "1 True" "$DEEP $(mv_ "m['deep']>0")"
sleep 0.5; check "and none of them after that" "0 1.0 []" "$(mv_ "m['deep'],m['page']" | tr -d '(),') $(at_rest)"
# (To and fro, and then to the one from before that: all goes on from there.)
q click tab $((N-2)); sleep 0.04; q click tab $((N-3)); sleep 0.04; q click tab $((N-2)); sleep 0.04; q click tab $((N-3)); sleep 0.04; q click tab $((N-1)); sleep 0.02
check "pages turned back halfway do not go at a blow" True "$(mv_ "m['under']")"
sleep 0.5; check "but they do go" "False 0 1.0 []" "$(mv_ "m['under'],m['deep'],m['page']" | tr -d '(),') $(at_rest)"
q click tab $((N-2)); q click tab $((N-1)); q click tab $((N-2)); q click tab $((N-1)); sleep 0.5
check "to and fro between two ends with the last" "links 1.0 []" "$(j "a['title']") $(mv_ "m['page']") $(at_rest)"
q cmd next-space; q cmd next-space; q cmd next-space; sleep 0.7
check "and so it does between spaces" "1.0 1.0 []" "$(mv_ "m['card'],m['page']" | tr -d '(),') $(at_rest)"
# Tabs change sides without flying there.
q cmd toggle-vertical-tabs
check "tabs that go to the top are there at once" "0.0 True" "$(mv_ "m['flies'],m['old']" | tr -d '(),')"
sleep 0.4; check "and the sidebar is gone" "False []" "$(mv_ "m['old']") $(at_rest)"
q cmd toggle-vertical-tabs; q cmd toggle-vertical-tabs; q cmd toggle-vertical-tabs
check "back at the side they do not fly either" "0.0 True" "$(mv_ "m['flies'],m['old']" | tr -d '(),')"
sleep 1.2; check "however often, all is in its place" "False 0.0 True False []" "$(mv_ "m['old'],m['side']" | tr -d '(),') $(j "s['layout']['sidebar']") $(mv_ "m['held']") $(at_rest)"
# A page that takes long.
q open "$W/late"; sleep 0.6
check "a page that takes long is not seen before it is there" True "$(mv_ "m['blank']")"
loaded; check "its tab's icon is in its place at once" 0.0 "$(mv_ "m['flies']")"
sleep 0.4; check "and then it is" "False 1.0 []" "$(mv_ "m['blank'],m['page']" | tr -d '(),') $(at_rest)"
# No sliver of the page beside a panel in a small window.
q resize 640 460; sleep 0.6; q downloads toggle; sleep 0.2
check "a panel nearly as wide as the page is as wide" True "$(c drawer | python3 -c "import json,sys; x,y,w,h=json.load(sys.stdin)['frame']; print(abs(x-$(j "s['layout']['content_x']"))<1 and w>300)")"
q downloads toggle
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
# extdata [forget]: what WebKit keeps on disk for it; `forget` drops the last crumb.
KID=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))[0]['id'])" "$DIM_DATA_DIR/extensions/extensions.json")
extdata() { python3 -I - "$KID" "$1" <<'P'
import glob,os,re,shutil,sys
if re.fullmatch(r"dim-[0-9a-f-]{36}",sys.argv[1]):
    for d in glob.glob(os.path.expanduser(f"~/Library/WebKit/dim/WebExtensions/*/{sys.argv[1]}")):
        print(*sorted(os.listdir(d)))
        if sys.argv[2:]==["forget"]: shutil.rmtree(d)
P
}
check "what it stores is on disk" True "$(extdata | grep -q LocalStorage && echo True)"
q ext remove 0; n=50; while extdata | grep -q LocalStorage && [ $n -gt 0 ]; do sleep 0.1; n=$((n-1)); done
check "removing it deletes that" "" "$(extdata | grep -o LocalStorage | head -1)"
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=; extdata forget >/dev/null; launch
# People clear what websites stored, not what their password manager did.
# In a profile that keeps nothing, so that nothing real can be cleared.
q quit; wait "$APP_PID" 2>/dev/null; APP_PID=
export DIM_DATA_DIR="$TMP/cleared" DIM_EPHEMERAL=1; mkdir -p "$DIM_DATA_DIR"
launch; q ext add "$KEEPER"; until_is "any('?1-kept' in t['url'] for t in T)" True 14
q open "$W/two"; loaded; q eval "(localStorage.setItem('k','v'), 1)"
q cmd clear-all-site-data; until_is "'website data cleared' in s['status']['info']" True 8; q cmd reload; loaded
check "clearing all website data clears sites" null "$(ev "localStorage.getItem('k')")"
q ext toggle 0; q ext toggle 0; until_is "any('?2-' in t['url'] for t in T)" True 14
check "but not what an extension keeps" True "$(j "any('?2-kept' in t['url'] for t in T)")"
fi

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" -eq 0 ]

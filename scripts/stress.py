#!/usr/bin/env python3
"""Use Dim at random, with its animations on, and let it check itself.

    scripts/stress.py [seconds] [seed]      (E2E_RELEASE=1: the release build;
                                            E2E_DIR=…: the one in there)

After every few steps the window must come to rest exactly as it should be:
one page, as large as its card, every tab in its place, nothing left over from
an animation (`faults` in src/app/testing.rs). First, a page must be laid out
just once when the sidebar comes or goes. The profile is a throwaway one, and
nothing touches the keyboard or the mouse. The same seed takes similar steps.
"""
import http.server, json, os, random, shutil, socket, subprocess, sys, tempfile, threading, time

SECONDS = float(sys.argv[1]) if len(sys.argv) > 1 else 30
SEED = int(sys.argv[2]) if len(sys.argv) > 2 else random.randrange(10000)
HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DIM = f"{HERE}/{os.environ.get('E2E_DIR') or 'target/' + ('release' if os.environ.get('E2E_RELEASE') else 'debug')}/dim"
pick = random.Random(SEED)
profile = tempfile.mkdtemp(prefix="dim-stress.")


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = f"<title>Page {self.path}</title><h1>{self.path}</h1><a href='/{pick.randrange(99)}'>go</a><div style='height:3000px'>".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def ask(request):
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(15)
        s.connect(f"{profile}/dim.sock")
        s.sendall((request + "\n").encode())
        reply = b""
        while not reply.endswith(b"\n"):
            part = s.recv(1 << 20)
            if not part:
                break
            reply += part
    return json.loads(reply)


def faults():
    """What is wrong once everything had time to come to rest."""
    until = time.time() + 2.5
    while True:
        time.sleep(0.25)
        found = ask("check")["faults"]
        if not found or time.time() > until:
            return found


def closed_at_once(since):
    """One of Dim's own pages, closed while it is still starting, must not have
    macOS look for an app that opens its address (which asks the user)."""
    for k in range(24):
        ask("cmd history")
        time.sleep(k * 0.001)
        ask("cmd close-tab")
        time.sleep(0.05)
    time.sleep(1)
    look = ["/usr/bin/log", "show", "--style", "compact", "--start", since, "--predicate", 'process == "CoreServicesUIAgent" AND eventMessage CONTAINS "dim://"']
    return subprocess.run(look, capture_output=True, text=True).stdout.count("LAUNCH")


def step(site):
    """Something a person could do now."""
    s = ask("state")
    tabs, spaces, windows = len(s["tabs"]), len(s["spaces"]["list"]), s["windows"]
    folders = [f["id"] for f in s["folders"]]
    tab, space, n = pick.randrange(max(tabs, 1)), pick.randrange(spaces), pick.randrange
    bounds = s["window"]["bounds"]
    x, y = n(int(bounds["width"])), n(int(bounds["height"]))
    can = [
        (10, "cmd toggle-sidebar"), (4, "cmd toggle-vertical-tabs"), (6, "peek"), (6, "unpeek"), (2, f"drag-sidebar {n(50, 900)}"), (4, f"resize {n(420, 1500)} {n(320, 900)}"),
        (8, f"click tab {tab}"), (5, "cmd next-tab"), (2, "cmd move-tab-left"), (2, "cmd move-tab-right"), (4, f"drag-tab {tab} {x} {y}"), (1, "cmd sleep-other-tabs"),
        (4, "cmd next-space"), (4, "cmd prev-space"), (4, f"space switch {space}"), (2, f"space delete {space}"), (2, f"space swipe {pick.choice([-300, 300, -60, 60])}"), (2, f"tab move-space {tab} {space}"),
        (3, "cmd new-tab"), (2, "cmd find"), (3, "key escape"), (2, "type " + pick.choice(["page", "127", "set"])), (2, "key down"), (1, "key enter"), (2, "downloads toggle"),
        (2, "cmd back"), (2, "cmd forward"), (2, "cmd reload"), (2, "cmd zoom-in"), (1, "cmd zoom-reset"), (2, f"wheel {n(-9, 9)}"),
        (3, "cmd split-view"), (4, f"context tab {tab}"), (4, "pick " + pick.choice(["Open in Split View", "Close Split View", "Mute Tab"])), (3, f"drag-split {x}"), (2, f"mouse left {x} {y}"),
        (2, "cmd history"), (1, "cmd welcome"),
        (1, "ink open"), (2, f"ink drop {x} {y}"), (1, "ink undo"), (2, "ink close"), (1, "ink remove"),
        (1, f"window focus {pick.choice(windows['numbers'])}"), (1, f"tab move-window {tab} {pick.choice(windows['numbers'] + ['new'])}"), (2, "folder end"), (1, "folder cancel"), (2, f"space name {space}"), (3, f"space panel {space}"), (3, f"space click {space}"), (3, f"space opacity {n(101) / 100}"), (3, "pick " + pick.choice(["Teal", "Gray", "Dusk", "Paper", "Match the color", "Pages: Auto", "Pages: Light", "Pages: Dark", "Rename", "Paint Your Own…"])), (2, f"folder type {pick.choice(['A', 'A longer name', ' '])}"),
    ]
    if tabs:
        # (With the mouse, which goes to the tab before it is dragged.)
        can += [(5, f"mouse drag {s['tabs'][tab]['at']} {x} {y}")]
        # (Or held for a while, with whatever comes next before it is let go.)
        if not s["dragging"]:
            can += [(3, f"mouse hold {s['tabs'][tab]['at']} {x} {y}")]
    if tabs < 40:
        can += [(6, f"open {site}/{n(999)}"), (2, f"open-bg {site}/{n(999)}"), (3, "cmd reopen-closed-tab"), (2, "cmd duplicate-tab")]
    if spaces < 7:
        can += [(3, f"space new S{n(99)}")]
    if windows["count"] < 4:
        can += [(1, "window new"), (1, "window private")]
    if len(folders) < 8:
        can += [(3, f"folder new F{n(99)}")]
    if folders:
        folder = pick.choice(folders)
        can += [(4, f"folder put {tab} {folder}"), (2, f"folder put {tab} none"), (5, f"folder toggle {folder}"), (2, f"folder name {folder}"), (1, f"folder delete {folder}")]
    # (Dim quits with its last window.)
    if tabs > 2 or windows["count"] > 1:
        can += [(6, "cmd close-tab"), (3, f"click close {tab}"), (1, "cmd close-other-tabs"), (1, "cmd close-tabs-to-right")]
    if windows["count"] > 1:
        can += [(2, "window close")]
    return pick.choices([what for _, what in can], [weight for weight, _ in can])[0]


def main(site):
    bad = 0
    ask(f"open {site}/first")
    time.sleep(1)
    ask("eval (window.sizes=0, addEventListener('resize', () => sizes++), 0)")
    for way in ("hides", "shows"):
        before = ask("eval sizes")["value"]
        ask("cmd toggle-sidebar")
        time.sleep(0.6)
        times = ask("eval sizes")["value"] - before
        if times != 1 or faults():
            bad += 1
            print(f"  FAIL  the page was laid out {times} times as the sidebar {way}: {faults()}")
    asked = closed_at_once(time.strftime("%Y-%m-%d %H:%M:%S"))
    if asked:
        bad += 1
        print(f"  FAIL  macOS was asked to open one of Dim's own pages {asked} times")
    steps, last, end = 0, [], time.time() + SECONDS
    while time.time() < end and bad < 3:
        held = False
        for _ in range(pick.randrange(1, 9)):
            what = step(site)
            held = held or what.startswith("mouse hold")
            last = last[-14:] + [what]
            ask(what)
            steps += 1
            time.sleep(pick.choice([0, 0, 0.02, 0.05, 0.1, 0.2]))
        # (A tab still held is let go: until then nothing has come to rest.)
        if held:
            time.sleep(0.05)
            last = last[-14:] + ["mouse drop 700 300"]
            ask("mouse drop 700 300")
        found = faults()
        if found:
            bad += 1
            print(f"  FAIL  after {steps} steps: {found[:4]}\n        the last ones: {last}")
    print(f"{steps} random steps passed, {bad} failed (seed {SEED})")
    return bad


def serve(site=Site):
    """Answer on a port of its own; where that is."""
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), site)
    server.daemon_threads = True
    # (Pages and downloads that are given up on are part of it.)
    server.handle_error = lambda *_: None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_port}"


def launch(**more):
    """Start Dim in the throwaway profile, and wait until it answers."""
    env = dict(os.environ, DIM_DATA_DIR=profile, DIM_TEST="1", DIM_EPHEMERAL="1", DIM_MOTION="1", **more)
    with open(f"{profile}/dim.log", "a") as log:
        dim = subprocess.Popen([DIM], env=env, stdout=log, stderr=log)
    for _ in range(200):
        try:
            ask("state")
            break
        except (OSError, ValueError):
            time.sleep(0.05)
    return dim


if __name__ == "__main__":
    with open(f"{profile}/config.json", "w") as f:
        json.dump({"vertical_tabs": True, "sidebar_visible": True}, f)
    dim, code = launch(), 1
    try:
        code = 1 if main(serve()) else 0
    except (OSError, ValueError, KeyError) as e:
        with open(f"{profile}/dim.log") as log:
            print(f"  FAIL  Dim stopped answering (seed {SEED}, exit {dim.poll()}): {e!r}\n{log.read()[-2000:]}")
    finally:
        dim.terminate()
        dim.wait()
        shutil.rmtree(profile, ignore_errors=True)
    sys.exit(code)

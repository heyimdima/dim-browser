#!/usr/bin/env python3
"""Does Dim keep what is given to it, whatever happens on the way?

    scripts/keep.py downloads [seconds] [seed]
    scripts/keep.py restarts [seconds] [seed]     (E2E_RELEASE, E2E_DIR: as for scripts/stress.py)

downloads: files are downloaded, paused, resumed, and Dim quits or is killed,
at random, from a server that is not always good. A file that Dim calls done
must be just what the server has, and in the end every one must get there.

restarts: after random use (the steps of scripts/stress.py) Dim quits or is
killed. What it opens with must be what it had: windows, spaces, folders, tabs,
splits and settings.
"""
import http.server, json, os, random, re, shutil, sys, time

WHAT = sys.argv.pop(1) if len(sys.argv) > 1 else ""
if WHAT not in ("downloads", "restarts"):
    sys.exit(__doc__)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True
import stress
from stress import SECONDS, SEED, ask, pick, profile

FOLDER = f"{profile}/dl"


def rest_until(true, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if true():
            return True
        time.sleep(0.1)
    return False


class Runs:
    """Dim, from one launch to the next."""

    dim = None

    def __init__(self):
        Runs.dim = stress.launch(DIM_DOWNLOAD_DIR=FOLDER)

    def again(self, kill):
        """Have it quit, or kill it, and start it again."""
        if kill:
            self.dim.kill()
        else:
            ask("quit-answer quit")
            ask("quit")
        self.dim.wait(20)
        if kill and os.path.exists(f"{profile}/dim.sock"):
            os.remove(f"{profile}/dim.sock")
        Runs.dim = stress.launch(DIM_DOWNLOAD_DIR=FOLDER)


# --- downloads ---------------------------------------------------------------

MOODS = {"good": 5, "all again": 3, "cut": 3, "chunked": 2, "chunked, cut": 1, "busy": 1, "late": 2, "no size": 1, "says nothing of versions": 1}
version, mood, asked, unsure, seen = {}, None, [], set(), {}
luck = random.Random(SEED + 1)


def content(name, v):
    """Different at every place, so that none can be missing or twice."""
    return random.Random(f"{name} {v}").randbytes(200_000 + 137 * (sum(name.encode()) * 971 % 30_000))


class Files(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def do_GET(self):
        name = self.path.strip("/")
        if not name.endswith(".bin"):
            self.send_response(200)
            self.send_header("Content-Length", "0")
            return self.end_headers()
        how = mood or luck.choices(list(MOODS), list(MOODS.values()))[0]
        wants = re.match(r"bytes=(\d+)-", self.headers.get("Range") or "")
        # Sometimes there is a newer file by the time one goes on.
        if wants and not mood and luck.random() < 0.15:
            version[name] = version.get(name, 0) + 1
        v = version.setdefault(name, 0)
        body, tag = content(name, v), f'"{name}-{v}"'
        asked.append((name, v, how, wants and int(wants[1])))
        if how == "busy":
            self.send_response(503)
            self.send_header("Content-Length", "0")
            return self.end_headers()
        if how == "late":
            time.sleep(0.7)
        start = 0
        if wants and how != "all again" and self.headers.get("If-Range", tag) == tag:
            start = int(wants[1])
            if start >= len(body):
                self.send_response(416)
                self.send_header("Content-Range", f"bytes */{len(body)}")
                self.send_header("Content-Length", "0")
                return self.end_headers()
        self.send_response(206 if start else 200)
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Disposition", f'attachment; filename="{name}"')
        if how != "says nothing of versions":
            self.send_header("ETag", tag)
            self.send_header("Accept-Ranges", "bytes")
        if start:
            self.send_header("Content-Range", f"bytes {start}-{len(body) - 1}/{len(body)}")
        chunked = how.startswith("chunked")
        if chunked:
            self.send_header("Transfer-Encoding", "chunked")
        elif how == "no size":
            self.send_header("Connection", "close")
            self.close_connection = True
        else:
            self.send_header("Content-Length", str(len(body) - start))
        self.end_headers()
        end = luck.randrange(start, len(body)) if "cut" in how else len(body)
        for at in range(start, end, 40_000):
            part = body[at : min(at + 40_000, end)]
            self.wfile.write(b"%x\r\n%s\r\n" % (len(part), part) if chunked else part)
            self.wfile.flush()
            time.sleep(0.02 if not mood else 0.004)
        if "cut" in how:
            self.close_connection = True
        elif chunked:
            self.wfile.write(b"0\r\n\r\n")


def rows():
    return ask("state")["dl"]["rows"]


def in_bytes(text):
    n, unit = text.split()
    return float(n) * {"bytes": 1, "KB": 1 << 10, "MB": 1 << 20, "GB": 1 << 30}[unit]


def wrong_files():
    """Of the files Dim calls done, those that are not what the server had."""
    out = []
    for name, path in done_files():
        whole = re.sub(r" \(\d+\)\.bin$", ".bin", name)
        have = open(path, "rb").read() if os.path.exists(path) else b""
        if not any(have == content(whole, v) for v in range(version.get(whole, 0) + 1)):
            out.append(f"{name}: {len(have)} bytes, the server's has {len(content(whole, version.get(whole, 0)))}; asked for {[a[1:] for a in asked if a[0] == whole]}")
    return out


def done_files():
    with open(f"{profile}/downloads.json") as f:
        return json.load(f)["done"]


def downloads(site):
    global mood
    runs, bad, steps, last, names, end = Runs(), [], 0, [], 0, time.time() + SECONDS
    ask("downloads toggle")
    while time.time() < end and not bad:
        now = rows()
        going, waiting = ([i for i, r in enumerate(now) if r[0] == kind] for kind in ("active", "stopped"))
        for r in now:
            name = re.sub(r" \(\d+\)\.bin$", ".bin", r[1])
            seen.setdefault(name, time.time())
            unsure.discard(name)
            m = re.match(r"([\d.]+ \w+) of ([\d.]+ \w+)", r[2])
            if m and in_bytes(m[1]) > in_bytes(m[2]) * 1.01:
                bad.append(f"{r[1]} is at {r[2]}")
        can = [(5, "wait"), (1, "quit"), (1, "kill")]
        # (Dim remembers 20 that stopped.)
        if len(going) < 4 and len(going) + len(waiting) < 18:
            can += [(4, "new")]
        if going:
            can += [(5, f"pause {pick.choice(going)}")]
        if waiting:
            can += [(6, f"resume {pick.choice(waiting)}")]
        what = pick.choices([w for _, w in can], [n for n, _ in can])[0]
        last, steps = last[-24:] + [what], steps + 1
        if what == "new":
            names += 1
            ask(f"open-bg {site}/file{names}.bin")
        elif what in ("quit", "kill"):
            # (Asked for, and not yet in any list or not yet on disk.)
            late = time.time() - 0.5
            unsure.update(n for n in (f"file{i + 1}.bin" for i in range(names)) if seen.get(n, time.time()) > late)
            runs.again(what == "kill")
            ask("downloads toggle")
        elif what != "wait":
            ask(f"downloads act {what.split()[1]}")
        time.sleep(pick.choice([0, 0.05, 0.2, 0.5]))
    # From now on the server is good: all of them must get there.
    mood = "good"
    for _ in range(4):
        rest_until(lambda: not any(r[0] == "active" for r in rows()), 20)
        left = [i for i, r in enumerate(rows()) if r[0] == "stopped"]
        for i in reversed(left):
            ask(f"downloads act {i}")
            time.sleep(0.3)
    time.sleep(0.5)
    bad += [f"{r[1]} never got there: {r[2]}" for r in rows() if r[0] != "done"]
    ask("quit")
    runs.dim.wait(20)
    bad += wrong_files()
    # None may be lost without a word. (One that the server refused from the
    # start is not listed; nor is one that Dim was killed before it knew of.)
    done = {re.sub(r" \(\d+\)\.bin$", ".bin", name) for name, _ in done_files()}
    lost = [n for n in (f"file{i + 1}.bin" for i in range(names)) if n not in done]
    first = {n: next((a[2] for a in asked if a[0] == n), None) for n in lost}
    refused = [n for n in lost if first[n] == "busy" or n in unsure]
    bad += [f"{n} is not listed any more; asked for {[a[1:] for a in asked if a[0] == n]}" for n in lost if n not in refused]
    print(f"{steps} steps with {names} downloads: {len(done)} done, {len(refused)} refused, {len(bad)} wrong (seed {SEED})")
    return runs, bad, last


# --- restarts ----------------------------------------------------------------

def settle():
    """End what is only half done, and let everything load."""
    for what in ("mouse drop 700 300", "key escape", "folder end", "ink close", "key escape"):
        ask(what)
        time.sleep(0.05)
    return rest_until(lambda: not any(t["loading"] for t in ask("state")["tabs"]), 5)


def one_window():
    s = ask("state")
    spaces, tabs = s["spaces"], [t for t in s["tabs"] if t["url"]]
    folders = {f["id"]: f for f in s["folders"]}
    shown = [t["url"] for t in s["tabs"] if t["shown"]]
    return {
        "spaces": [(x["name"], x["color"]) for x in spaces["list"]],
        "space": spaces["active"],
        "folders": [(f["name"], f["space"], f["open"]) for f in s["folders"]],
        "tabs": [(t["space"], folders[t["folder"]]["name"] if t["folder"] is not None else None, t["url"], t["title"]) for t in tabs],
        # (A start page is not kept, nor then what was beside it.)
        "shown": shown if all(shown) else "a start page",
        "settings": s["config"],
    }


def all_windows():
    """What there is in every window but the private ones."""
    out = []
    for n in ask("state")["windows"]["numbers"]:
        ask(f"window focus {n}")
        s = ask("state")
        if not s["windows"]["private"]:
            settle()
            w = one_window()
            # (One that has nothing in it is not kept.)
            if w["tabs"] or w["folders"] or len(w["spaces"]) > 1:
                out.append(w)
    return out


def differences(before, after):
    """Nothing of `before` may be missing. (Windows that were closed with spaces
    in them do come back, so there can be more.)"""
    out, left = [], list(after)
    for w in before:
        same = next((x for x in left if x == {**w, "shown": x["shown"] if w["shown"] == "a start page" else w["shown"]}), None)
        if same:
            left.remove(same)
            continue
        near = max(left, key=lambda x: sum(x[k] == w[k] for k in w), default=None)
        out.append("a window is gone: " + json.dumps(w)[:600] if near is None else "; ".join(f"{k} was {w[k]}, is {near[k]}" for k in w if w[k] != near[k])[:1500])
    return out


def restarts(site):
    runs, bad, steps, rounds, last, end = Runs(), [], 0, 0, [], time.time() + SECONDS
    ask(f"open {site}/first")
    while time.time() < end and not bad:
        last = []
        for _ in range(pick.randrange(4, 25)):
            what = stress.step(site)
            last.append(what)
            ask(what)
            steps += 1
            time.sleep(pick.choice([0, 0, 0.02, 0.05]))
        time.sleep(0.3)
        settle()
        before, kill = all_windows(), pick.random() < 0.4
        if kill:
            # (What changed is on disk within a second or so.)
            time.sleep(1.6)
        runs.again(kill)
        time.sleep(0.5)
        bad += [f"after {'being killed' if kill else 'quitting'}: {d}" for d in differences(before, all_windows())]
        rounds += 1
    print(f"{rounds} restarts after {steps} random steps, {len(bad)} wrong (seed {SEED})")
    return runs, bad, last


os.makedirs(FOLDER)
with open(f"{profile}/config.json", "w") as f:
    json.dump({"vertical_tabs": True, "sidebar_visible": True, "onboarded": True}, f)
code, runs = 1, None
try:
    runs, bad, last = downloads(stress.serve(Files)) if WHAT == "downloads" else restarts(stress.serve())
    code = 1 if bad else 0
    for b in bad[:6]:
        print(f"  FAIL  {b}")
    if bad:
        print(f"        the last steps: {last}")
except (OSError, ValueError, KeyError) as e:
    with open(f"{profile}/dim.log") as log:
        print(f"  FAIL  Dim stopped answering (seed {SEED}): {e!r}\n{log.read()[-1500:]}")
finally:
    # (Only the one started here.)
    if Runs.dim and Runs.dim.poll() is None:
        Runs.dim.kill()
        Runs.dim.wait()
    shutil.rmtree(profile, ignore_errors=True)
sys.exit(code)

"""Local test server for e2e.sh: plain HTTP on argv[1], and (if a cert is
given as argv[3] / key argv[4]) HTTPS with that self-signed cert on argv[2]."""
import base64, hashlib, http.server, ssl, sys, threading, time

BUSY = []
PAGES = sys.argv[5] if len(sys.argv) > 5 else "."

class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def send(self, code, body, ctype="text/html; charset=utf-8", extra=()):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in extra: self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)
    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/auth":
            want = "Basic " + base64.b64encode(b"dim:secret").decode()
            if self.headers.get("Authorization") != want:
                return self.send(401, b"no", extra=[("WWW-Authenticate", 'Basic realm="dim test"')])
            return self.send(200, b"<title>secret page</title>ok")
        if self.headers.get("Upgrade") == "websocket":
            key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
            accept = base64.b64encode(hashlib.sha1(key.encode()).digest()).decode()
            self.wfile.write(f"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n".encode())
            self.rfile.read(1)
            return
        if path == "/attach":
            return self.send(200, b"attached", "text/plain", [("Content-Disposition", 'attachment; filename="attached.txt"')])
        if path in ("/slow", "/whole", "/busy"):
            # A download that takes a few seconds, for progress and cancel.
            # Supports Range, so a cancelled download can be resumed.
            total, start = 200 * 20000, 0
            # (/whole says so too, but then sends all of it again.)
            rng = self.headers.get("Range") if path == "/slow" else None
            if rng and rng.startswith("bytes="):
                start = int(rng[6:].split("-")[0] or 0)
            # (/busy has an excuse to give, the first time it is to go on.)
            if path == "/busy":
                rng = self.headers.get("Range")
                if rng and not BUSY:
                    BUSY.append(True)
                    return self.send(503, b"busy, come back later", "text/plain")
                if rng:
                    start = int(rng[6:].split("-")[0] or 0)
            self.send_response(206 if rng else 200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", f'attachment; filename="{path[1:]}.bin"')
            self.send_header("Accept-Ranges", "bytes")
            self.send_header("ETag", '"slow-v1"')
            self.send_header("Last-Modified", "Mon, 01 Jan 2024 00:00:00 GMT")
            if rng:
                self.send_header("Content-Range", f"bytes {start}-{total - 1}/{total}")
            self.send_header("Content-Length", str(total - start))
            self.end_headers()
            try:
                sent = start
                while sent < total:
                    n = min(20000, total - sent)
                    self.wfile.write(b"x" * n); self.wfile.flush(); sent += n; time.sleep(0.02)
            except OSError:
                pass
            return
        if path == "/sizeless":
            # Its size is not known, it is long in saying that it is over, and
            # there is nothing after its end.
            if self.headers.get("Range"):
                return self.send(416, b"", extra=[("Content-Range", "bytes */900000")])
            self.protocol_version = "HTTP/1.1"
            self.send_response(200)
            for k, v in (("Content-Type", "application/octet-stream"), ("Content-Disposition", 'attachment; filename="sizeless.bin"'), ("Accept-Ranges", "bytes"), ("ETag", '"s"'), ("Transfer-Encoding", "chunked")):
                self.send_header(k, v)
            self.end_headers()
            try:
                self.wfile.write(b"dbba0\r\n" + b"x" * 900000 + b"\r\n"); self.wfile.flush(); time.sleep(2); self.wfile.write(b"0\r\n\r\n")
            except OSError:
                pass
            self.close_connection = True
            return
        if path == "/refused":
            return self.send(503, b"no", "application/octet-stream", [("Content-Disposition", 'attachment; filename="refused.bin"')])
        if path == "/hang":
            # A site that never answers.
            time.sleep(60)
            return
        if path == "/icon.png":
            png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
            return self.send(200, png, "image/png")
        if path == "/iconpage":
            return self.send(200, b"<title>iconpage</title><link rel=icon href='/icon.png'>icon")
        if path == "/":
            return self.send(200, b"<title>home</title><h1>home</h1><a id=next href='/two'>two</a>")
        if path == "/late":
            time.sleep(1.2)
            return self.send(200, b"<title>late</title><h1>late</h1>")
        if path == "/two":
            return self.send(200, b"<title>two</title><h1>two</h1>")
        try:
            with open(PAGES + path, "rb") as f: return self.send(200, f.read())
        except OSError:
            return self.send(404, b"<title>404</title>")

def serve(port, cert=None, key=None):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", port), H)
    if cert:
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(cert, key)
        srv.socket = ctx.wrap_socket(srv.socket, server_side=True)
    srv.serve_forever()

if len(sys.argv) > 4 and sys.argv[3]:
    threading.Thread(target=serve, args=(int(sys.argv[2]), sys.argv[3], sys.argv[4]), daemon=True).start()
serve(int(sys.argv[1]))

#!/usr/bin/env python3
"""A desktop program for e2e.sh: sends back what it hears, and who asked."""
import json, struct, sys
while len(head := sys.stdin.buffer.read(4)) == 4:
    body = json.loads(sys.stdin.buffer.read(struct.unpack("=I", head)[0]))
    out = json.dumps({"heard": body, "from": sys.argv[1]}).encode()
    sys.stdout.buffer.write(struct.pack("=I", len(out)) + out)
    sys.stdout.buffer.flush()

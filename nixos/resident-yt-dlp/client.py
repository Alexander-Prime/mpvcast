#!@python@ -IS
"""Stands in for yt-dlp by handing its command line to the resident server,
or to a fresh yt-dlp when the server isn't listening."""

import json
import os
import socket
import sys

SOCKET = "@socket@"
FALLBACK = "@fallback@"

arguments = sys.argv[1:]
connection = socket.socket(socket.AF_UNIX)
try:
    connection.connect(SOCKET)
except OSError:
    os.execv(FALLBACK, [FALLBACK, *arguments])

connection.sendall(json.dumps(arguments).encode() + b"\n")
reply = json.loads(connection.makefile("rb").readline())
sys.stdout.write(reply["stdout"])
sys.stderr.write(reply["stderr"])
sys.exit(reply["status"])

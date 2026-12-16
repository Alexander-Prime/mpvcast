"""Runs yt-dlp command lines sent over a Unix socket, each in a fork of a
process that has already paid for importing yt-dlp.

Each request is a JSON array of arguments on one line. Each reply is a JSON
object on one line with the run's exit status, stdout and stderr. A run stops
when its client hangs up.

Every run solves YouTube's JS challenges in the same deno, which lives as long
as the server.

Usage: server.py SOCKET DENO
"""

import contextlib
import io
import json
import os
import socket
import socketserver
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

import yt_dlp
import yt_dlp.extractor.youtube  # noqa: F401  The extractor index loads it lazily.
from yt_dlp.extractor.youtube.jsc._builtin.deno import DenoJCP
from yt_dlp.extractor.youtube.jsc.provider import JsChallengeProviderError


def start_resident_deno(deno, socket_path):
    process = subprocess.Popen([
        deno, "run", "--no-prompt", "--no-config", "--no-remote", "--no-npm", "--no-lock",
        f"--allow-net=unix:{socket_path}",
        f"--allow-read={socket_path}", f"--allow-write={socket_path}",
        Path(__file__).with_name("deno.js"), socket_path,
    ])
    threading.Thread(target=exit_after, args=(process,), daemon=True).start()
    while not os.path.exists(socket_path):
        time.sleep(0.05)


def exit_after(process):
    process.wait()
    os._exit(1)


def solve_in_resident_deno(provider, script):
    with socket.socket(socket.AF_UNIX) as connection:
        connection.connect(DENO_SOCKET)
        connection.sendall(script.encode())
        connection.shutdown(socket.SHUT_WR)
        reply = json.loads(connection.makefile("rb").read())
    if "error" in reply:
        raise JsChallengeProviderError(reply["error"])
    return reply["stdout"]


def run(arguments):
    stdout, stderr = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
        try:
            yt_dlp.main(arguments)
            status = 0
        except SystemExit as exit:
            status = exit_status(exit.code)
        except Exception:
            traceback.print_exc()
            status = 1
    return {"status": status, "stdout": stdout.getvalue(), "stderr": stderr.getvalue()}


def exit_status(code):
    if code is None:
        return 0
    if isinstance(code, int):
        return code
    # sys.exit prints a non-integer code to stderr and exits with 1.
    print(code, file=sys.stderr)
    return 1


def exit_when_client_hangs_up(connection):
    # The client sends nothing after its request, so this returns only at EOF.
    connection.recv(1)
    os._exit(0)


class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        arguments = json.loads(self.rfile.readline())
        threading.Thread(
            target=exit_when_client_hangs_up, args=(self.connection,), daemon=True
        ).start()
        self.wfile.write(json.dumps(run(arguments)).encode() + b"\n")


if __name__ == "__main__":
    SOCKET, DENO = sys.argv[1:]
    DENO_SOCKET = f"{SOCKET}.deno"
    start_resident_deno(DENO, DENO_SOCKET)
    DenoJCP._run_js_runtime = solve_in_resident_deno
    # Each run's fork inherits what the first YoutubeDL loads and caches.
    yt_dlp.YoutubeDL().close()
    with socketserver.ForkingUnixStreamServer(SOCKET, Handler) as server:
        server.serve_forever()

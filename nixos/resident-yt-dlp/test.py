import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).parent

# Stands in for yt-dlp inside the server. Each command line names what the
# run does.
FAKE_YT_DLP = """
import os, sys, time

class YoutubeDL:
    def __init__(self):
        with open(os.environ["FAKE_YT_DLP_SETUPS"], "a") as setups:
            setups.write(f"{os.getpid()}\\n")

    def close(self):
        pass

def main(argv):
    command, *rest = argv
    if command == "say":
        out, err, status = rest
        print(out, end="")
        print(err, end="", file=sys.stderr)
        sys.exit(int(status))
    if command == "exit":
        sys.exit(rest[0])
    if command == "hang":
        with open(rest[0], "w") as pid_file:
            pid_file.write(str(os.getpid()))
        time.sleep(60)
    if command == "solve":
        from yt_dlp.extractor.youtube.jsc._builtin.deno import DenoJCP
        print(DenoJCP()._run_js_runtime(rest[0]), end="")
"""

# yt-dlp's provider for solving YouTube's JS challenges, which runs each
# solver script in a fresh deno.
FAKE_DENO_PROVIDER = """
class DenoJCP:
    def _run_js_runtime(self, stdin):
        return "a fresh deno\\n"
"""

FAKE_PACKAGE = {
    "__init__.py": FAKE_YT_DLP,
    "extractor/__init__.py": "",
    "extractor/youtube/__init__.py": "",
    "extractor/youtube/jsc/__init__.py": "",
    "extractor/youtube/jsc/provider.py": "class JsChallengeProviderError(Exception): pass\n",
    "extractor/youtube/jsc/_builtin/__init__.py": "",
    "extractor/youtube/jsc/_builtin/deno.py": FAKE_DENO_PROVIDER,
}


def wait_until(condition, timeout=10):
    deadline = time.monotonic() + timeout
    while not condition():
        if time.monotonic() > deadline:
            raise AssertionError("timed out")
        time.sleep(0.05)


def is_running(pid):
    try:
        state = Path(f"/proc/{pid}/stat").read_text().split(")")[-1].split()[0]
    except FileNotFoundError:
        return False
    return state != "Z"


class ResidentYtDlp(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.directory = Path(directory.name)

        fake = self.directory / "fake" / "yt_dlp"
        for name, source in FAKE_PACKAGE.items():
            (fake / name).parent.mkdir(parents=True, exist_ok=True)
            (fake / name).write_text(source)

        self.socket = self.directory / "socket"
        self.setups = self.directory / "setups"
        self.server = subprocess.Popen(
            [sys.executable, HERE / "server.py", self.socket, shutil.which("deno")],
            env={
                **os.environ,
                "PYTHONPATH": str(fake.parent),
                "FAKE_YT_DLP_SETUPS": str(self.setups),
            },
            # Its own process group, so cleanup reaches the deno it starts.
            start_new_session=True,
        )
        self.addCleanup(self.server.wait)
        self.addCleanup(self.stop_server)
        wait_until(self.socket.exists)

        self.fallback = self.directory / "fallback"
        self.fallback.write_text(
            f"#!{sys.executable}\nimport sys\nprint('fallback', *sys.argv[1:])\n"
        )
        self.fallback.chmod(0o755)

    def stop_server(self):
        try:
            os.killpg(self.server.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    def client(self, *arguments, socket_path=None):
        source = (HERE / "client.py").read_text()
        client = self.directory / "client.py"
        client.write_text(
            source.replace("@python@", sys.executable)
            .replace("@socket@", str(socket_path or self.socket))
            .replace("@fallback@", str(self.fallback))
        )
        return [sys.executable, client, *arguments]

    def run_client(self, *arguments, **options):
        return subprocess.run(
            self.client(*arguments, **options), capture_output=True, text=True, timeout=10
        )

    def test_yt_dlp_is_set_up_before_any_run(self):
        self.assertEqual(self.setups.read_text().split(), [str(self.server.pid)])

    def test_a_run_relays_its_output_and_exit_status(self):
        result = self.run_client("say", "out", "err", "3")
        self.assertEqual(
            (result.stdout, result.stderr, result.returncode), ("out", "err", 3)
        )

    def test_an_exit_with_a_message_prints_it_and_fails(self):
        result = self.run_client("exit", "ERROR: no video")
        self.assertIn("ERROR: no video", result.stderr)
        self.assertEqual(result.returncode, 1)

    def test_a_slow_run_does_not_hold_up_another(self):
        pid_file = self.directory / "pid"
        slow = subprocess.Popen(self.client("hang", pid_file))
        self.addCleanup(slow.wait)
        self.addCleanup(slow.kill)
        wait_until(pid_file.exists)

        result = self.run_client("say", "quick", "", "0")
        self.assertEqual(result.stdout, "quick")

    def test_a_run_stops_when_its_client_hangs_up(self):
        pid_file = self.directory / "pid"
        client = subprocess.Popen(self.client("hang", pid_file))
        wait_until(lambda: pid_file.exists() and pid_file.read_text())
        run = int(pid_file.read_text())

        client.kill()
        client.wait()
        wait_until(lambda: not is_running(run))

    def test_challenge_scripts_run_in_the_resident_deno(self):
        self.assertEqual(self.run_client("solve", "console.log(6 * 7)").stdout, "42\n")

    def test_successive_challenge_scripts_share_one_deno(self):
        script = "globalThis.runs = (globalThis.runs ?? 0) + 1; console.log(globalThis.runs)"
        self.run_client("solve", script)
        self.assertEqual(self.run_client("solve", script).stdout, "2\n")

    def test_a_failing_challenge_script_fails_its_run(self):
        result = self.run_client("solve", "throw new Error('no solution')")
        self.assertIn("no solution", result.stderr)
        self.assertEqual(result.returncode, 1)

    def test_a_run_that_stops_mid_solve_leaves_the_deno_serving(self):
        busy = "const end = Date.now() + 1000; while (Date.now() < end); console.log('late')"
        client = subprocess.Popen(self.client("solve", busy))
        time.sleep(0.5)
        client.kill()
        client.wait()

        self.assertEqual(
            self.run_client("solve", "console.log('still here')").stdout, "still here\n"
        )

    def test_the_server_exits_when_its_deno_does(self):
        children = Path(f"/proc/{self.server.pid}/task/{self.server.pid}/children")
        (deno,) = children.read_text().split()
        os.kill(int(deno), signal.SIGKILL)
        self.server.wait(timeout=10)

    def test_without_a_server_the_fallback_runs(self):
        result = self.run_client(
            "--version", socket_path=self.directory / "missing"
        )
        self.assertEqual(result.stdout, "fallback --version\n")


if __name__ == "__main__":
    unittest.main()

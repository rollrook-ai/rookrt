from __future__ import annotations
import contextlib
import io
import json
import os
import shutil
import stat
import subprocess
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock
from host.tests.test_rook_client import HOST_ROOT, RookHomeTest, rook_client

MACHINE_TOKEN = "rrk_m_c2VjcmV0LW1hY2hpbmUtdG9rZW4tZm9yLXRlc3Rz"
DEVICE_CODE = "device-code-for-tests"
USER_CODE = "BCDF-GHJK"
ORG_ID = "o-abcdefghijklmnop"
INTERVAL_SECONDS = 7


class FakeRoost(ThreadingHTTPServer):
    """roost's device flow and the routes rook uploads to, answering the token polls from a script and keeping
    every request it was sent, with its headers."""

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), FakeRoostHandler)
        self.list_statuses: list[dict[str, object]] = []
        self.list_requests: list[dict[str, object]] = []
        self.verify_url = "https://rollrook.com/link"

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.server_address[1]}"

    def requests_to(self, path: str) -> list[dict[str, object]]:
        return [map_request for map_request in self.list_requests if str(map_request["path"]).startswith(path)]


class FakeRoostHandler(BaseHTTPRequestHandler):
    server: FakeRoost

    def do_GET(self) -> None:
        self._record(b"")
        if self.path.startswith("/v1/cookbooks"):
            self._answer(200, {"cookbooks": []})
            return
        self._answer(200, {"ok": True})

    def do_PUT(self) -> None:
        self._record(self._body())
        self._answer(200, {"cursor": 0})

    def do_POST(self) -> None:
        body = self._body()
        self._record(body)
        map_body = json.loads(body or b"{}")
        if self.path == "/v1/device":
            self._answer(200, {
                "device_code": DEVICE_CODE,
                "user_code": USER_CODE,
                "verify_url": self.server.verify_url,
                "interval": INTERVAL_SECONDS,
                "expires_in": 600,
            })
        elif self.path == "/v1/device/token":
            if map_body.get("device_code") != DEVICE_CODE:
                self._answer(400, {"error": "bad_request", "message": "unknown device code"})
            else:
                self._answer(200, self.server.list_statuses.pop(0) if self.server.list_statuses else {"status": "pending"})
        else:
            self._answer(200, {"cursor": 0})

    def _body(self) -> bytes:
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def _record(self, body: bytes) -> None:
        self.server.list_requests.append({
            "method": self.command,
            "path": self.path,
            "headers": {name.lower(): value for name, value in self.headers.items()},
            "body": body,
        })

    def _answer(self, code: int, map_answer: dict[str, object]) -> None:
        raw = json.dumps(map_answer).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, format: str, *args: object) -> None:
        pass


class FakeRoostTest(RookHomeTest):
    """A fake home and a fake roost."""

    def setUp(self) -> None:
        super().setUp()
        self.roost = FakeRoost()
        thread = threading.Thread(target=self.roost.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(self.roost.server_close)
        self.addCleanup(self.roost.shutdown)
        self.connect_file = self.home / "config" / "rook" / "connect.json"

    def login(self, *list_args: str) -> tuple[int, str, str, list[float]]:
        """Run `rook login` against the fake roost with sleeping recorded rather than done."""
        stdout = io.StringIO()
        stderr = io.StringIO()
        list_sleeps: list[float] = []
        login_thread = threading.current_thread()
        real_sleep = rook_client.time.sleep

        def record_sleep(seconds: float) -> None:
            if threading.current_thread() is login_thread:
                list_sleeps.append(seconds)
            else:
                real_sleep(seconds)

        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch.object(rook_client.time, "sleep", side_effect=record_sleep))
            stack.enter_context(contextlib.redirect_stdout(stdout))
            stack.enter_context(contextlib.redirect_stderr(stderr))
            status = rook_client.main(["login", "--roost", self.roost.url, *list_args])
        return status, stdout.getvalue(), stderr.getvalue(), list_sleeps


class LoginTest(FakeRoostTest):
    def test_an_approved_sign_in_writes_the_token_for_this_user_alone_and_never_shows_it(self) -> None:
        self.roost.list_statuses = [{"status": "approved", "token": MACHINE_TOKEN, "org": ORG_ID}]
        status, stdout, stderr, _ = self.login()
        self.assertEqual(status, 0, stderr)
        self.assertNotIn(MACHINE_TOKEN, stdout + stderr)
        self.assertIn(f"{self.roost.verify_url}?code={USER_CODE}", stdout)
        self.assertIn(USER_CODE, stdout)
        self.assertEqual(stat.S_IMODE(self.connect_file.stat().st_mode), 0o600)
        map_connect = json.loads(self.connect_file.read_text())
        self.assertEqual(map_connect["base_url"], self.roost.url)
        self.assertEqual(map_connect["token"], MACHINE_TOKEN)
        self.assertEqual(map_connect["org"], ORG_ID)
        [device] = self.roost.requests_to("/v1/device")[:1]
        self.assertEqual(json.loads(device["body"]), {"rook": "studio"})
        self.assertNotIn("authorization", device["headers"])

    def test_signing_in_keeps_the_connection_files_other_settings(self) -> None:
        self.connect_file.write_text(json.dumps({"base_url": "http://old:1", "token": "old", "send_email": False}))
        self.roost.list_statuses = [{"status": "approved", "token": MACHINE_TOKEN, "org": ORG_ID}]
        status, _, stderr, _ = self.login()
        self.assertEqual(status, 0, stderr)
        map_connect = json.loads(self.connect_file.read_text())
        self.assertIs(map_connect["send_email"], False)
        self.assertEqual(map_connect["token"], MACHINE_TOKEN)

    def test_pending_polls_wait_the_interval_roost_asks_for(self) -> None:
        self.roost.list_statuses = [
            {"status": "pending"},
            {"status": "pending"},
            {"status": "approved", "token": MACHINE_TOKEN, "org": ORG_ID},
        ]
        status, _, stderr, list_sleeps = self.login()
        self.assertEqual(status, 0, stderr)
        self.assertEqual(list_sleeps, [INTERVAL_SECONDS] * 3)
        list_polls = self.roost.requests_to("/v1/device/token")
        self.assertEqual(len(list_polls), 3)
        self.assertEqual([json.loads(poll["body"]) for poll in list_polls], [{"device_code": DEVICE_CODE}] * 3)

    def test_asked_to_slow_down_the_poller_waits_longer_and_goes_on(self) -> None:
        self.roost.list_statuses = [
            {"status": "slow_down", "interval": INTERVAL_SECONDS * 4},
            {"status": "approved", "token": MACHINE_TOKEN, "org": ORG_ID},
        ]
        status, _, stderr, list_sleeps = self.login()
        self.assertEqual(status, 0, stderr)
        self.assertEqual(list_sleeps, [INTERVAL_SECONDS, INTERVAL_SECONDS * 4])

    def test_an_expired_code_fails_and_changes_nothing(self) -> None:
        self.roost.list_statuses = [{"status": "pending"}, {"status": "expired"}]
        status, _, stderr, _ = self.login()
        self.assertEqual(status, 1)
        self.assertIn("expired", stderr)
        self.assertIn("rook login again", stderr)
        self.assertFalse(self.connect_file.exists())

    def test_a_denied_sign_in_fails_and_changes_nothing(self) -> None:
        self.roost.list_statuses = [{"status": "denied"}]
        status, _, stderr, _ = self.login()
        self.assertEqual(status, 1)
        self.assertIn("denied", stderr)
        self.assertFalse(self.connect_file.exists())

    def test_ctrl_c_cancels_without_changing_anything(self) -> None:
        stderr = io.StringIO()
        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch.object(rook_client.time, "sleep", side_effect=KeyboardInterrupt))
            stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
            stack.enter_context(contextlib.redirect_stderr(stderr))
            status = rook_client.main(["login", "--roost", self.roost.url])
        self.assertEqual(status, 130)
        self.assertIn("cancelled", stderr.getvalue())
        self.assertFalse(self.connect_file.exists())

    def test_a_name_signs_in_that_rook_and_becomes_this_machines_name(self) -> None:
        self.roost.list_statuses = [{"status": "approved", "token": MACHINE_TOKEN, "org": ORG_ID}]
        status, _, stderr, _ = self.login("--name", "workstation")
        self.assertEqual(status, 0, stderr)
        [device] = self.roost.requests_to("/v1/device")[:1]
        self.assertEqual(json.loads(device["body"]), {"rook": "workstation"})
        self.assertEqual(rook_client.RookConfig.name(), "workstation")

    def test_an_unusable_name_or_roost_is_refused_before_asking_roost(self) -> None:
        status, _, stderr, _ = self.login("--name", "no spaces")
        self.assertEqual(status, 1)
        self.assertIn("not a usable rook name", stderr)
        stderr_capture = io.StringIO()
        with contextlib.redirect_stderr(stderr_capture):
            status = rook_client.main(["login", "--roost", "roost.example.com"])
        self.assertEqual(status, 1)
        self.assertIn("http or https URL", stderr_capture.getvalue())
        self.assertEqual(self.roost.list_requests, [])

    def test_the_roost_defaults_to_rollrooks(self) -> None:
        with mock.patch.object(rook_client.LoginCommands, "sign_in", side_effect=rook_client.RookClientError("offline")) as sign_in:
            with contextlib.redirect_stderr(io.StringIO()):
                status = rook_client.main(["login"])
        self.assertEqual(status, 1)
        self.assertEqual(sign_in.call_args.args[0].base_url, "https://roost.rollrook.com")

    def test_a_verify_url_with_a_query_takes_the_code_as_another_parameter(self) -> None:
        self.assertEqual(
            rook_client.LoginCommands.link_of("https://rollrook.com/link?from=rook", USER_CODE),
            f"https://rollrook.com/link?from=rook&code={USER_CODE}",
        )


class OrganizationHeaderTest(FakeRoostTest):
    def connect(self, org: str | None) -> None:
        map_connect: dict[str, object] = {"base_url": self.roost.url, "token": MACHINE_TOKEN}
        if org is not None:
            map_connect["org"] = org
        self.connect_file.write_text(json.dumps(map_connect))

    def test_rook_client_names_the_connection_files_organization(self) -> None:
        self.connect(ORG_ID)
        connection = rook_client.Connection.load()
        connection.request("GET", "/v1/kinds")
        [request] = self.roost.list_requests
        self.assertEqual(request["headers"]["x-roost-org"], ORG_ID)
        self.assertEqual(request["headers"]["authorization"], f"Bearer {MACHINE_TOKEN}")
        self.assertEqual(connection.headers()["X-Roost-Org"], ORG_ID)

    def test_with_no_organization_or_an_empty_one_no_header_is_sent(self) -> None:
        for org in (None, ""):
            self.roost.list_requests.clear()
            self.connect(org)
            rook_client.Connection.load().request("GET", "/v1/kinds")
            [request] = self.roost.list_requests
            self.assertNotIn("x-roost-org", request["headers"])

    def test_uploads_and_cookbook_reads_name_the_organization(self) -> None:
        if shutil.which("curl") is None:
            self.skipTest("needs curl")
        self.connect(ORG_ID)
        transcript = self.home / "claude" / "projects" / "-work" / "a07f54b5-e80e-467c-a551-073b8b330911.jsonl"
        transcript.parent.mkdir(parents=True)
        transcript.write_text(json.dumps({"type": "user", "cwd": str(self.home)}) + "\n")
        environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        with tempfile.TemporaryDirectory() as work:
            environment["TMPDIR"] = work
            subprocess.run(
                [str(HOST_ROOT / "bin" / "rook-session"), "adopt", "--all", "--quiet"],
                env=environment,
                capture_output=True,
                check=True,
                timeout=60,
            )
            subprocess.run(
                [str(HOST_ROOT / "bin" / "rook-cookbook"), "list"],
                env=environment,
                capture_output=True,
                check=True,
                timeout=60,
            )
        list_uploads = self.roost.requests_to("/v1/sessions/")
        self.assertTrue(list_uploads)
        self.assertTrue(self.roost.requests_to("/v1/cookbooks"))
        for map_request in list_uploads + self.roost.requests_to("/v1/cookbooks"):
            self.assertEqual(map_request["headers"].get("x-roost-org"), ORG_ID, map_request["path"])


class SetupLoginTest(unittest.TestCase):
    """setup.sh, run against a fake home with no terminal, as an update or RollRook's install runs it."""

    def test_with_no_terminal_and_no_roost_setup_says_to_run_rook_login_and_asks_nothing(self) -> None:
        if shutil.which("tmux") is None:
            self.skipTest("needs tmux")
        with tempfile.TemporaryDirectory() as work:
            home = Path(work)
            stub = home / "stub"
            stub.write_text("#!/bin/sh\necho stub 0.0.0\n")
            stub.chmod(0o755)
            venv_python = home / ".local" / "share" / "rook" / "venv" / "bin" / "python"
            venv_python.parent.mkdir(parents=True)
            venv_python.write_text("#!/bin/sh\nexit 0\n")
            venv_python.chmod(0o755)
            (home / "tmux").mkdir()
            environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE", "GITHUB_TOKEN")}
            environment.update({
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "config"),
                "XDG_STATE_HOME": str(home / "state"),
                "CLAUDE_CONFIG_DIR": str(home / "claude"),
                "CODEX_HOME": str(home / "codex"),
                "TMUX_TMPDIR": str(home / "tmux"),
                "RUNA_RT_BIN": str(stub),
                "RUNA_GDB_BIN": str(stub),
                "RUNA_CC_BIN": str(stub),
            })
            list_runs = [
                subprocess.run(
                    ["bash", str(HOST_ROOT / "setup.sh"), "--no-service", "--name", "studio"],
                    env=environment,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    start_new_session=True,
                    timeout=300,
                )
                for _ in range(2)
            ]
            for run in list_runs:
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual(run.stdout.count("run rook login to sign this machine in"), 1, run.stdout)
                self.assertNotIn("Sign this machine in to roost now?", run.stdout + run.stderr)
            self.assertFalse((home / "config" / "rook" / "connect.json").exists())

            (home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": "http://127.0.0.1:9", "token": "t"}))
            connected = subprocess.run(
                ["bash", str(HOST_ROOT / "setup.sh"), "--no-service", "--name", "studio"],
                env=environment,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                start_new_session=True,
                timeout=300,
            )
            self.assertEqual(connected.returncode, 0, connected.stderr)
            self.assertNotIn("rook login to sign", connected.stdout)


if __name__ == "__main__":
    unittest.main()

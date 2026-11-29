from __future__ import annotations
import contextlib
import hashlib
import io
import json
import os
import tarfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock
from host.tests.test_rook_client import RookHomeTest, rook_client

RECORD_SETUP = """import json
import os
import sys
from pathlib import Path
home = Path(os.environ["HOME"])
stdin_stat = os.fstat(0)
null_stat = os.stat(os.devnull)
(home / "setup-ran.json").write_text(json.dumps({
    "args": sys.argv[1:],
    "sid": os.getsid(0),
    "stdin_is_null": (stdin_stat.st_dev, stdin_stat.st_ino) == (null_stat.st_dev, null_stat.st_ino),
    "bundle": str(Path(sys.argv[0]).resolve().parent),
}))
version_file = home / ".local" / "lib" / "runa-rt" / "VERSION"
version_file.parent.mkdir(parents=True, exist_ok=True)
version_file.write_text(Path(sys.argv[0]).resolve().parent.joinpath("VERSION").read_text())
print("fake setup ran")
sys.exit(int(os.environ.get("FAKE_SETUP_EXIT", "0")))
"""


class FakeSite(ThreadingHTTPServer):
    """rollrook.com as the updater sees it: the latest release's JSON and the bundles it names, each request
    it was asked kept."""

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", 0), FakeSiteHandler)
        self.map_files: dict[str, bytes] = {}
        self.list_requests: list[str] = []

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.server_address[1]}"


class FakeSiteHandler(BaseHTTPRequestHandler):
    server: FakeSite

    def do_GET(self) -> None:
        self.server.list_requests.append(self.path)
        body = self.server.map_files.get(self.path)
        if body is None:
            self.send_response(404)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, format: str, *args: object) -> None:
        pass


class RookVersionTest(unittest.TestCase):
    def test_versions_compare_by_semantic_precedence(self) -> None:
        list_ordered = [
            "0.1.9",
            "0.2.0",
            "0.2.1-alpha",
            "0.2.1-alpha.1",
            "0.2.1-alpha.beta",
            "0.2.1-beta.2",
            "0.2.1-beta.11",
            "0.2.1-rc.1",
            "0.2.1",
            "0.10.0",
            "1.0.0",
        ]
        for older_index, older in enumerate(list_ordered):
            for newer in list_ordered[older_index + 1:]:
                newer_version = rook_client.RookVersion.parse(newer)
                older_version = rook_client.RookVersion.parse(older)
                self.assertTrue(newer_version.is_newer_than(older_version), f"{newer} > {older}")
                self.assertFalse(older_version.is_newer_than(newer_version), f"{older} < {newer}")

    def test_a_version_is_not_newer_than_itself_whatever_its_build(self) -> None:
        version = rook_client.RookVersion.parse("0.2.1+build.5")
        self.assertFalse(version.is_newer_than(rook_client.RookVersion.parse("0.2.1")))
        self.assertFalse(rook_client.RookVersion.parse("0.2.1").is_newer_than(version))

    def test_a_commit_or_a_partial_version_is_no_version(self) -> None:
        for text in ("commit 8f355c8", "", "0.2", "01.2.3", "0.2.x", "latest"):
            self.assertIsNone(rook_client.RookVersion.parse(text), text)
        self.assertEqual(rook_client.RookVersion.parse("v0.2.1").patch, 1)


class RookUpdaterTest(RookHomeTest):
    """The updater against a fake rollrook.com serving a bundle whose setup only records how it ran."""

    INSTALLED = "0.2.0"
    LATEST = "0.3.0"

    def setUp(self) -> None:
        super().setUp()
        self.platform = rook_client.RookUpdater.platform()
        if self.platform is None:
            self.skipTest("rook is not built for this platform")
        self.site = FakeSite()
        thread = threading.Thread(target=self.site.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(self.site.server_close)
        self.addCleanup(self.site.shutdown)
        patcher = mock.patch.dict(os.environ, {"ROOK_SITE": self.site.url, "TMPDIR": str(self.home / "tmp")})
        patcher.start()
        self.addCleanup(patcher.stop)
        (self.home / "tmp").mkdir()
        self.install_version(self.INSTALLED)
        self.publish(self.LATEST)

    def install_version(self, version: str) -> None:
        version_file = self.home / ".local" / "lib" / "runa-rt" / "VERSION"
        version_file.parent.mkdir(parents=True, exist_ok=True)
        version_file.write_text(version + "\n")

    def publish(self, version: str, sha256: str | None = None) -> None:
        name = f"rook-{version}-{self.platform}.tar.gz"
        archive = io.BytesIO()
        with tarfile.open(fileobj=archive, mode="w:gz") as tar:
            for member_name, text, mode in (
                ("setup.sh", 'exec python3 "$(dirname "$0")/record.py" "$@"\n', 0o755),
                ("record.py", RECORD_SETUP, 0o644),
                ("VERSION", version + "\n", 0o644),
            ):
                data = text.encode("utf-8")
                info = tarfile.TarInfo(f"rook-{version}/{member_name}")
                info.size = len(data)
                info.mode = mode
                tar.addfile(info, io.BytesIO(data))
        body = archive.getvalue()
        self.site.map_files[f"/download/{name}"] = body
        self.site.map_files["/api/v1/releases/latest"] = json.dumps({
            "toolchain": {
                "version": version,
                "files": [
                    {
                        "name": "install.sh",
                        "platform": "any",
                        "kind": "installer",
                        "size": 1,
                        "sha256": "0" * 64,
                        "url": "/download/install.sh",
                    },
                    {
                        "name": name,
                        "platform": self.platform,
                        "kind": "bundle",
                        "size": len(body),
                        "sha256": sha256 or hashlib.sha256(body).hexdigest(),
                        "url": f"/download/{name}",
                    },
                ],
            },
        }).encode("utf-8")

    def update_log(self) -> str:
        path = self.home / "state" / "rook" / "update.log"
        return path.read_text() if path.exists() else ""

    def setup_record(self) -> dict[str, object] | None:
        path = self.home / "setup-ran.json"
        return json.loads(path.read_text()) if path.exists() else None

    def update_automatically(self) -> None:
        process = rook_client.RookUpdater().update(is_automatic=True)
        if process is not None:
            self.assertEqual(process.wait(timeout=30), 0)

    def bundle_requests(self) -> list[str]:
        return [path for path in self.site.list_requests if path.startswith("/download/")]

    def test_a_newer_release_is_downloaded_checked_and_set_up_apart_from_the_caller(self) -> None:
        self.update_automatically()
        map_record = self.setup_record()
        self.assertIsNotNone(map_record)
        self.assertEqual(map_record["args"], ["--name", "studio"])
        self.assertNotEqual(map_record["sid"], os.getsid(0))
        self.assertTrue(map_record["stdin_is_null"])
        self.assertFalse(Path(str(map_record["bundle"])).exists())
        self.assertEqual(rook_client.RookUpdater.installed_version(), self.LATEST)
        self.assertFalse(rook_client.RookUpdater.is_under_way())
        self.assertIn("fake setup ran", self.update_log())
        self.assertIn(f"installed rook {self.LATEST}", self.update_log())
        self.assertEqual(json.loads((self.home / "state" / "rook" / "update.json").read_text())["outcome"], "installed")

    def test_a_machine_set_up_without_a_service_is_updated_without_one(self) -> None:
        rook_client.RookConfig.update({"service": False})
        self.update_automatically()
        self.assertEqual(self.setup_record()["args"], ["--name", "studio", "--no-service"])

    def test_a_bundle_that_does_not_match_its_checksum_is_refused_and_not_fetched_again_soon(self) -> None:
        self.publish(self.LATEST, sha256="f" * 64)
        with self.assertRaises(rook_client.RookClientError) as caught:
            self.update_automatically()
        self.assertIn("does not match its checksum", caught.exception.message)
        self.assertIsNone(self.setup_record())
        self.assertIn("does not match its checksum", self.update_log())
        self.assertEqual(rook_client.RookUpdater.installed_version(), self.INSTALLED)
        self.assertEqual(len(self.bundle_requests()), 1)
        self.update_automatically()
        self.assertEqual(len(self.bundle_requests()), 1)
        self.assertIn("trying it again later", self.update_log())

    def test_a_failing_setup_is_logged_and_not_tried_again_soon(self) -> None:
        with mock.patch.dict(os.environ, {"FAKE_SETUP_EXIT": "3"}):
            process = rook_client.RookUpdater().update(is_automatic=True)
            self.assertEqual(process.wait(timeout=30), 1)
        self.assertIn("setup exited 3", self.update_log())
        self.update_automatically()
        self.assertEqual(len(self.bundle_requests()), 1)

    def test_a_release_that_is_not_newer_is_left_alone(self) -> None:
        for installed in (self.LATEST, "0.3.1", "1.0.0"):
            self.install_version(installed)
            self.update_automatically()
        self.assertIsNone(self.setup_record())
        self.assertEqual(self.bundle_requests(), [])
        self.assertIn(f"rook {self.LATEST} is up to date", self.update_log())

    def test_nothing_is_asked_when_automatic_updates_are_off(self) -> None:
        rook_client.RookConfig.update({"auto_update": False})
        self.update_automatically()
        self.assertEqual(self.site.list_requests, [])
        self.assertIn("automatic updates are off", self.update_log())

    def test_a_checkouts_install_is_not_updated_on_its_own(self) -> None:
        for installed in ("commit 8f355c8", None):
            if installed is None:
                (self.home / ".local" / "lib" / "runa-rt" / "VERSION").unlink()
            else:
                self.install_version(installed)
            self.update_automatically()
        self.assertEqual(self.site.list_requests, [])
        self.assertIsNone(self.setup_record())
        self.assertIn("checkout's install", self.update_log())

    def test_one_update_at_a_time(self) -> None:
        lock_handle = rook_client.RookUpdater.lock()
        self.addCleanup(lock_handle.close)
        self.update_automatically()
        self.assertIsNone(self.setup_record())
        self.assertIn("another update of rook is under way", self.update_log())

    def test_rook_update_installs_in_the_foreground_and_says_what_it_did(self) -> None:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(rook_client.main(["update", "--name", "desk"]), 0)
        self.assertEqual(self.setup_record()["args"], ["--name", "desk"])
        self.assertIn(f"updating rook {self.INSTALLED} to {self.LATEST}", output.getvalue())
        self.assertIn(f"installed rook {self.LATEST}", output.getvalue())

    def test_rook_update_check_reports_installed_and_latest_only(self) -> None:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(rook_client.main(["update", "--check"]), 0)
        self.assertEqual(output.getvalue().splitlines(), [
            f"installed: {self.INSTALLED}",
            f"latest:    {self.LATEST} ({self.platform}, from {self.site.url})",
            "automatic updates: on",
            "a newer rook is out; rook update installs it",
        ])
        self.assertEqual(self.bundle_requests(), [])
        self.install_version("commit 8f355c8")
        rook_client.RookConfig.update({"auto_update": False})
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(rook_client.main(["update", "--check"]), 0)
        self.assertIn("automatic updates: off", output.getvalue())
        self.assertIn("installed from a checkout", output.getvalue())

    def test_the_toolset_tells_its_version_and_whether_it_updates_itself(self) -> None:
        self.assertEqual(rook_client.RookUpdater.toolset_facts(), {"version": self.INSTALLED, "auto_update": True})

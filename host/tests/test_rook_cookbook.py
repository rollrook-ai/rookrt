from __future__ import annotations
import hashlib
import http.server
import io
import json
import os
import shutil
import subprocess
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path
from host.tests.test_rook_client import HOST_ROOT, RookHomeTest

COOKBOOK_TOOL = HOST_ROOT / "bin" / "rook-cookbook"
REAL_TMUX = shutil.which("tmux")
SHIM = """#!/bin/sh
case "$1" in
  set-option|show-options)
    if [ "$ROOK_TEST_OLD_TMUX" = 1 ]; then
      for argument in "$@"; do
        if [ "$argument" = -p ]; then
          echo "unknown option -- p" >&2
          exit 1
        fi
      done
    fi
    ;;
  list-commands)
    if [ "$ROOK_TEST_OLD_TMUX" = 1 ]; then
      "$ROOK_TEST_REAL_TMUX" -S "$ROOK_TEST_SOCKET" list-commands | grep -v '^display-popup'
      exit 0
    fi
    ;;
esac
exec "$ROOK_TEST_REAL_TMUX" -S "$ROOK_TEST_SOCKET" "$@"
"""

FAKE_CLIENT = """#!/bin/sh
if [ "$1 $2" = "event args" ]; then
  printf '    version: ' >&2
  read -r version || exit 1
  printf '{"version": "%s"}\\n' "$version"
fi
exit 0
"""


def write_bundle(
    path: Path,
    map_cookbook: dict[str, object],
    map_files: dict[str, str] | None = None,
    list_extra: list[tarfile.TarInfo] | None = None,
) -> None:
    """Write a bundle as RollRook packs one: cookbook.json, then each file by its path in the bundle, then any
    further members as given."""
    with tarfile.open(path, "w:gz") as bundle:
        map_members = {"cookbook.json": json.dumps({"format": 1, **map_cookbook}), **(map_files or {})}
        for name, text in map_members.items():
            data = text.encode()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            bundle.addfile(info, io.BytesIO(data))
        for info in list_extra or []:
            bundle.addfile(info, io.BytesIO(b"x" * info.size) if info.isfile() else None)


@unittest.skipIf(REAL_TMUX is None, "needs tmux")
class CookbookPaneTest(RookHomeTest):
    """A cookbook bound to a pane and told to its agent, on a tmux with pane options and on one without,
    as tmux before 3.0 is: an isolated tmux server, its old self played by a shim that refuses them."""

    def setUp(self) -> None:
        super().setUp()
        self.socket_dir = Path(tempfile.mkdtemp(dir="/tmp", prefix="rk"))
        self.addCleanup(shutil.rmtree, self.socket_dir, True)
        socket = self.socket_dir / "t.sock"
        shim_dir = self.socket_dir / "bin"
        shim_dir.mkdir()
        (shim_dir / "tmux").write_text(SHIM)
        (shim_dir / "tmux").chmod(0o755)
        self.project = self.home / "project"
        self.project.mkdir()
        self.map_environment = {
            key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")
        }
        self.map_environment.update({
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.home / "config"),
            "XDG_STATE_HOME": str(self.home / "state"),
            "XDG_DATA_HOME": str(self.home / "data"),
            "TMUX_TMPDIR": str(self.socket_dir),
            "PATH": f"{shim_dir}:{os.environ['PATH']}",
            "ROOK_TEST_REAL_TMUX": str(REAL_TMUX),
            "ROOK_TEST_SOCKET": str(socket),
        })
        self.tmux(["-f", "/dev/null", "new-session", "-d", "-s", "t", "-x", "80", "-y", "24", "sleep 600"])
        self.addCleanup(self.tmux, ["kill-server"])
        self.pane = self.tmux(["display-message", "-p", "-t", "t", "#{pane_id}"]).strip()
        bundle = self.home / "review.tar.gz"
        write_bundle(bundle, {"id": "review", "name": "Review", "prompt": "Check every diff twice.", "skills": []})
        sent = self.cookbook(["install", "review", "--bundle", str(bundle), "--agent", "claude", "--project", str(self.home / "elsewhere"), "--quiet"])
        self.assertEqual(sent.returncode, 0, sent.stderr)

    def tmux(self, list_arguments: list[str]) -> str:
        return subprocess.run(
            ["tmux", *list_arguments],
            env=self.map_environment,
            capture_output=True,
            text=True,
            check=False,
        ).stdout

    def cookbook(self, list_arguments: list[str], stdin: str = "", pane: str | None = None) -> subprocess.CompletedProcess[str]:
        map_environment = dict(self.map_environment)
        if pane:
            map_environment["TMUX_PANE"] = pane
        return subprocess.run(
            ["sh", str(COOKBOOK_TOOL), *list_arguments],
            input=stdin,
            env=map_environment,
            capture_output=True,
            text=True,
            check=False,
            cwd=self.socket_dir,
        )

    def install_and_tell(self) -> None:
        result = self.home / "result.json"
        installed = self.cookbook(["install", "review", "--agent", "claude", "--project", str(self.project), "--pane", self.pane, "--quiet", "--result", str(result)])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual(json.loads(result.read_text())["status"], "installed")
        self.assertEqual(self.cookbook(["current", "--pane", self.pane]).stdout.strip(), "review")
        payload = json.dumps({"session_id": "s-1", "cwd": str(self.project)})
        told = self.cookbook(["context", "claude"], stdin=payload, pane=self.pane)
        map_context = json.loads(told.stdout)["hookSpecificOutput"]
        self.assertIn("Check every diff twice.", map_context["additionalContext"])
        self.assertEqual(self.cookbook(["context", "claude"], stdin=payload, pane=self.pane).stdout, "")

    def test_a_tmux_with_pane_options_keeps_the_cookbook_on_the_pane(self) -> None:
        self.install_and_tell()
        self.assertIn("review", self.tmux(["show-options", "-p", "-t", self.pane]))
        self.assertFalse((self.home / "state" / "rook" / "pane-options").exists())

    def test_a_tmux_without_pane_options_keeps_it_in_a_file_and_still_tells_the_agent(self) -> None:
        self.map_environment["ROOK_TEST_OLD_TMUX"] = "1"
        self.install_and_tell()
        list_files = sorted(path.name for path in (self.home / "state" / "rook" / "pane-options").iterdir())
        server_pid = self.tmux(["display-message", "-p", "-t", self.pane, "#{pid}"]).strip()
        pane_number = self.pane.lstrip("%")
        self.assertEqual(list_files, [
            f"{server_pid}-{pane_number}.rook-cookbook-injected",
            f"{server_pid}-{pane_number}.rook-cookbook-pane",
        ])
        self.cookbook(["uninstall", "--agent", "claude", "--project", str(self.project), "--pane", self.pane])
        self.assertEqual(self.cookbook(["current", "--pane", self.pane]).stdout.strip(), "")

    def test_the_picker_offers_the_cookbooks_this_rook_was_sent_and_keeps_the_values_it_asked_for(self) -> None:
        client = self.home / ".local" / "bin" / "rook-client"
        client.parent.mkdir(parents=True, exist_ok=True)
        client.write_text(FAKE_CLIENT)
        client.chmod(0o755)
        picked = self.cookbook(["pick", "--pane", self.pane, "--agent", "claude", "--project", str(self.project)], stdin="1\n2.4\n")
        self.assertEqual(picked.returncode, 0, picked.stderr)
        self.assertIn("1) Review", picked.stdout)
        self.assertEqual(self.cookbook(["current", "--pane", self.pane]).stdout.strip(), "review")
        list_options = self.tmux(["show-options", "-p", "-v", "-t", self.pane, "@rook-cookbook-args"]).strip()
        self.assertEqual(json.loads(list_options), {"version": "2.4"})
        installed = self.cookbook(["install", "review", "--project", str(self.project), "--pane", self.pane, "--quiet"])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual(self.tmux(["show-options", "-p", "-v", "-t", self.pane, "@rook-cookbook-args"]).strip(), "")

    def test_the_picker_with_nothing_sent_says_where_cookbooks_come_from(self) -> None:
        shutil.rmtree(self.home / "state" / "rook" / "cookbooks")
        picked = self.cookbook(["pick", "--pane", self.pane, "--agent", "claude", "--project", str(self.project)], stdin="\n")
        self.assertIn("No cookbooks have been sent to this rook yet; start one from RollRook.", picked.stdout)

    def test_agy_is_told_the_cookbook_as_a_system_message_once(self) -> None:
        installed = self.cookbook(["install", "review", "--agent", "agy", "--project", str(self.project), "--pane", self.pane, "--quiet"])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        payload = json.dumps({"conversationId": "s-1", "hookEventName": "PreInvocation", "invocationNum": 0, "cwd": str(self.project)})
        told = self.cookbook(["context", "agy"], stdin=payload, pane=self.pane)
        [step] = json.loads(told.stdout)["injectSteps"]
        text = step["systemMessage"]["systemMessage"]
        self.assertIn("Check every diff twice.", text)
        self.assertEqual(self.cookbook(["context", "agy"], stdin=payload, pane=self.pane).stdout, "")

    def test_an_install_the_pane_cannot_keep_fails_rather_than_pass_for_loaded(self) -> None:
        self.map_environment["ROOK_TEST_OLD_TMUX"] = "1"
        (self.home / "state" / "rook").mkdir(parents=True, exist_ok=True)
        (self.home / "state" / "rook" / "pane-options").write_text("not a directory")
        installed = self.cookbook(["install", "review", "--agent", "claude", "--project", str(self.project), "--pane", self.pane, "--quiet"])
        self.assertNotEqual(installed.returncode, 0)
        self.assertIn("cannot record cookbook", installed.stderr)


class BundleTarget(http.server.BaseHTTPRequestHandler):
    """roost's `GET /v1/messages/<id>/bundle`, serving one delivery's bundle to the rook's own token."""

    TOKEN = "rook-token"
    bundle = b""
    list_requests: list[str] = []

    def do_GET(self) -> None:
        type(self).list_requests.append(self.path)
        if self.path != "/v1/messages/d-1/bundle" or self.headers.get("Authorization") != f"Bearer {self.TOKEN}":
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "application/gzip")
        self.send_header("Content-Length", str(len(self.bundle)))
        self.end_headers()
        self.wfile.write(self.bundle)

    def log_message(self, format: str, *args: object) -> None:
        return


class BundleInstallTest(RookHomeTest):
    """A cookbook RollRook sent, installed into a project against a fake home: from a bundle on disk, from the
    one roost relays for a delivery, and again from the copy this rook keeps."""

    COOKBOOK = {
        "id": "review",
        "name": "Review",
        "description": "check before shipping",
        "prompt": "Check every diff twice.",
        "entry": "main.runa",
        "source": "task start():\n    pass\n",
        "runa_bin": None,
        "skills": [
            {"name": "lint", "description": "lint it", "folder": "skills/lint"},
            {"name": "lint", "description": "another lint", "folder": "skills/lint-b"},
            {"name": "Security Review", "description": "", "folder": "skills/security"},
        ],
    }
    FILES = {
        "cookbook/main.runa": "task start():\n    pass\n",
        "cookbook/cookbook.toml": "[cookbook]\nname = \"review\"\n",
        "skills/lint/SKILL.md": "---\nname: lint\n---\nLint.\n",
        "skills/lint/scripts/run.sh": "echo lint\n",
        "skills/lint-b/SKILL.md": "---\nname: lint\n---\nOther lint.\n",
        "skills/security/SKILL.md": "---\nname: Security Review\n---\nReview.\n",
    }

    def setUp(self) -> None:
        super().setUp()
        self.project = self.home / "project"
        self.project.mkdir()
        self.result = self.home / "result.json"
        self.bundle = self.home / "review.tar.gz"
        write_bundle(self.bundle, self.COOKBOOK, self.FILES)
        self.map_environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        self.state = self.home / "state" / "rook"

    def cookbook(self, list_arguments: list[str]) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["sh", str(COOKBOOK_TOOL), *list_arguments],
            env=self.map_environment,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )

    def install(self, list_flags: list[str], cookbook_id: str = "review") -> subprocess.CompletedProcess[str]:
        return self.cookbook([
            "install", cookbook_id, *list_flags, "--agent", "claude codex",
            "--project", str(self.project), "--result", str(self.result),
        ])

    def install_fails(self, list_flags: list[str], reason: str) -> None:
        installed = self.cookbook([
            "install", "review", *list_flags, "--project", str(self.project), "--quiet", "--result", str(self.result),
        ])
        self.assertEqual(installed.returncode, 1, installed.stderr)
        self.assertIn(reason, installed.stderr)
        self.assertEqual(json.loads(self.result.read_text())["status"], "failed")
        self.assertIn(reason, json.loads(self.result.read_text())["reason"])
        self.assertEqual(list(self.project.iterdir()), [])

    def assert_installed(self) -> None:
        for skills in (self.project / ".claude" / "skills", self.project / ".agents" / "skills"):
            self.assertEqual(sorted(path.name for path in skills.iterdir()), ["lint", "lint-2", "security-review"])
            self.assertEqual((skills / "lint" / "scripts" / "run.sh").read_text(), "echo lint\n")
            self.assertIn("Other lint.", (skills / "lint-2" / "SKILL.md").read_text())
        self.assertEqual(json.loads(self.result.read_text())["status"], "installed")
        self.assertEqual(len(list((self.state / "installed").glob("*.list"))), 2)

    def test_a_sent_bundle_installs_its_skills_and_is_kept_on_this_rook(self) -> None:
        installed = self.install(["--bundle", str(self.bundle)])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertIn("Loaded cookbook review: 3 skill(s) into", installed.stdout)
        self.assert_installed()
        kept = self.state / "cookbooks" / "review.json"
        self.assertEqual(json.loads(kept.read_text())["prompt"], "Check every diff twice.")
        self.assertEqual(kept.stat().st_mode & 0o777, 0o600)
        self.assertEqual((self.state / "cookbooks" / "review" / "cookbook" / "main.runa").read_text(), self.FILES["cookbook/main.runa"])

    def test_a_cookbook_kept_from_before_installs_with_nothing_sent(self) -> None:
        self.assertEqual(self.install(["--bundle", str(self.bundle)]).returncode, 0)
        shutil.rmtree(self.project / ".claude")
        shutil.rmtree(self.project / ".agents")
        again = self.install([])
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assert_installed()

    def test_a_cookbook_never_sent_fails_saying_so(self) -> None:
        self.install_fails([], "cookbook review has not been sent to this rook; load it from RollRook")

    def serve(self) -> str:
        BundleTarget.bundle = self.bundle.read_bytes()
        BundleTarget.list_requests = []
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), BundleTarget)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        base_url = f"http://127.0.0.1:{server.server_address[1]}"
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": base_url, "token": BundleTarget.TOKEN}))
        return hashlib.sha256(BundleTarget.bundle).hexdigest()

    def test_the_bundle_roost_relays_for_a_delivery_is_checked_and_installed(self) -> None:
        sha256 = self.serve()
        installed = self.install(["--delivery", "d-1", "--sha256", sha256.upper()])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual(BundleTarget.list_requests, ["/v1/messages/d-1/bundle"])
        self.assert_installed()

    def test_a_bundle_other_than_the_one_sent_changes_nothing(self) -> None:
        self.serve()
        self.install_fails(
            ["--delivery", "d-1", "--sha256", "0" * 64],
            "could not install cookbook review: the bundle roost handed over is not the one RollRook sent",
        )
        self.assertFalse((self.state / "cookbooks" / "review.json").exists())

    def test_a_bundle_roost_no_longer_holds_fails(self) -> None:
        self.serve()
        self.install_fails(["--delivery", "d-2"], "could not install cookbook review: roost would not hand over what RollRook sent (http 404)")

    def test_a_bundle_reaching_outside_itself_is_refused(self) -> None:
        escape = tarfile.TarInfo("skills/lint/../../../escaped")
        escape.size = 1
        write_bundle(self.bundle, self.COOKBOOK, self.FILES, [escape])
        self.install_fails(["--bundle", str(self.bundle)], "could not install cookbook review: the bundle names a path outside itself")
        self.assertFalse((self.home / "escaped").exists())

    def test_a_bundle_holding_a_link_is_refused(self) -> None:
        link = tarfile.TarInfo("skills/lint/passwd")
        link.type = tarfile.SYMTYPE
        link.linkname = "/etc/passwd"
        write_bundle(self.bundle, self.COOKBOOK, self.FILES, [link])
        self.install_fails(["--bundle", str(self.bundle)], "could not install cookbook review: the bundle holds something other than files and folders")

    def test_a_skill_missing_from_the_bundle_fails_before_the_project_changes(self) -> None:
        map_files = {path: text for path, text in self.FILES.items() if not path.startswith("skills/security/")}
        write_bundle(self.bundle, self.COOKBOOK, map_files)
        self.install_fails(["--bundle", str(self.bundle)], "could not install cookbook review: skill Security Review is missing from what was sent")

    def test_uninstall_removes_only_what_was_installed(self) -> None:
        own = self.project / ".claude" / "skills" / "mine"
        own.mkdir(parents=True)
        self.assertEqual(self.install(["--bundle", str(self.bundle)]).returncode, 0)
        removed = self.cookbook(["uninstall", "--project", str(self.project)])
        self.assertEqual(removed.returncode, 0, removed.stderr)
        self.assertEqual([path.name for path in (self.project / ".claude" / "skills").iterdir()], ["mine"])
        self.assertEqual(list((self.project / ".agents" / "skills").iterdir()), [])

    def test_the_cookbooks_this_rook_was_sent_are_listed_by_name(self) -> None:
        self.assertEqual(self.cookbook(["list"]).stdout, "")
        self.assertEqual(self.install(["--bundle", str(self.bundle)]).returncode, 0)
        other = self.home / "alpha.tar.gz"
        write_bundle(other, {"id": "alpha", "name": "Alpha", "description": "first", "skills": []})
        self.assertEqual(self.install(["--bundle", str(other)], cookbook_id="alpha").returncode, 0)
        launch = self.home / "launch.tar.gz"
        write_bundle(launch, {"id": "", "name": "Skills chosen at launch", "skills": []})
        self.assertEqual(self.install(["--bundle", str(launch)], cookbook_id="l-1").returncode, 0)
        self.assertEqual(self.cookbook(["list"]).stdout, "alpha\tAlpha\tfirst\nreview\tReview\tcheck before shipping\n")
        self.assertEqual(json.loads(self.cookbook(["resolve", "alpha"]).stdout)["name"], "Alpha")


if __name__ == "__main__":
    unittest.main()

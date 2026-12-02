from __future__ import annotations
import base64
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from host.tests import test_rook_client
from host.tests.test_rook_client import HOST_ROOT, NEEDS_ROOST, RookHomeTest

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


@unittest.skipIf(REAL_TMUX is None, "needs tmux")
@NEEDS_ROOST
class CookbookPaneTest(RookHomeTest):
    """A cookbook bound to a pane and told to its agent, on a tmux with pane options and on one without,
    as tmux before 3.0 is: an isolated tmux server, its old self played by a shim that refuses them."""

    TEST_TOKEN = test_rook_client.QueueAndSendTest.TEST_TOKEN

    def setUp(self) -> None:
        super().setUp()
        server = test_rook_client.QueueAndSendTest.start_server(self)
        server.default_space().catalog.create("cookbook", {"id": "review", "name": "Review", "prompt": "Check every diff twice.", "skills": []})
        test_rook_client.QueueAndSendTest.connect(self, server.server_address[1])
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

    def test_the_picker_keeps_the_values_it_asked_for_on_the_pane_until_another_cookbook(self) -> None:
        client = self.home / ".local" / "bin" / "rook-client"
        client.parent.mkdir(parents=True, exist_ok=True)
        client.write_text(FAKE_CLIENT)
        client.chmod(0o755)
        picked = self.cookbook(["pick", "--pane", self.pane, "--agent", "claude", "--project", str(self.project)], stdin="1\n2.4\n")
        self.assertEqual(picked.returncode, 0, picked.stderr)
        self.assertEqual(self.cookbook(["current", "--pane", self.pane]).stdout.strip(), "review")
        list_options = self.tmux(["show-options", "-p", "-v", "-t", self.pane, "@rook-cookbook-args"]).strip()
        self.assertEqual(json.loads(list_options), {"version": "2.4"})
        installed = self.cookbook(["install", "review", "--project", str(self.project), "--pane", self.pane, "--quiet"])
        self.assertEqual(installed.returncode, 0, installed.stderr)
        self.assertEqual(self.tmux(["show-options", "-p", "-v", "-t", self.pane, "@rook-cookbook-args"]).strip(), "")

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


if __name__ == "__main__":
    unittest.main()


GIT_SHIM = """#!/bin/sh
printf '%s\\n' "$*" >> "$ROOK_TEST_GIT_ARGV"
exec "$ROOK_TEST_REAL_GIT" "$@"
"""


class CookbookFetchTest(RookHomeTest):
    """A cookbook whose skill lives in a private repository, which asks for credentials and refuses any it is
    given: the token of the GitHub account the rook's user chose for the skill is asked of roost and reaches
    git through its environment, never its command line; a private skill with no account fails the install
    at once, naming it, before anything is fetched; a public one is fetched without asking. Every failure
    says which skill or repository and why, on standard error and in the result file, and leaves the project
    as it was."""

    REAL_GIT = shutil.which("git")
    TOKEN = "ghp_chosen_account_token"

    def setUp(self) -> None:
        super().setUp()
        self.git_host = test_rook_client.FakeGitHost()
        self.addCleanup(self.git_host.close)
        self.git_host.connect(self.home)
        bin_dir = self.home / ".local" / "bin"
        bin_dir.mkdir(parents=True)
        (bin_dir / "rook-client").symlink_to(HOST_ROOT / "bin" / "rook-client")
        shim_dir = self.home / "shim"
        shim_dir.mkdir()
        (shim_dir / "git").write_text(GIT_SHIM)
        (shim_dir / "git").chmod(0o755)
        self.git_argv = self.home / "git-argv.txt"
        self.map_environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        self.map_environment.update({
            "XDG_DATA_HOME": str(self.home / "data"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": os.devnull,
            "PATH": f"{shim_dir}:{os.environ['PATH']}",
            "ROOK_TEST_REAL_GIT": str(self.REAL_GIT),
            "ROOK_TEST_GIT_ARGV": str(self.git_argv),
        })
        self.project = self.home / "project"
        self.project.mkdir()
        self.result = self.home / "result.json"

    def install_fails(self, reason: str) -> subprocess.CompletedProcess[str]:
        installed = subprocess.run(
            ["sh", str(COOKBOOK_TOOL), "install", "private", "--agent", "claude", "--project", str(self.project), "--quiet", "--result", str(self.result)],
            env=self.map_environment,
            capture_output=True,
            text=True,
            timeout=60,
            check=False,
        )
        self.assertEqual(installed.returncode, 1, installed.stderr)
        self.assertIn(reason, installed.stderr)
        self.assertEqual(json.loads(self.result.read_text()), {"status": "failed", "reason": reason})
        self.assertFalse((self.project / ".claude").exists())
        return installed

    def git_fetched(self) -> bool:
        """Whether git fetched anything, from what it was run with."""
        return self.git_argv.exists() and " fetch " in self.git_argv.read_text()

    def test_a_skill_of_unknown_privacy_with_no_token_is_fetched_anonymously(self) -> None:
        self.install_fails("could not install cookbook private: needs 127.0.0.1 access to owner/secret: no credentials on this machine")
        self.assertIn(f"/v1/credentials/for-skill?skill={self.git_host.SKILL_ID}", self.git_host.list_requests)
        self.assertEqual(set(self.git_host.list_git_authorizations), {""})

    def test_a_private_skill_is_fetched_with_the_token_of_the_account_chosen_for_it(self) -> None:
        self.git_host.private = True
        self.git_host.github_account = "octo"
        self.git_host.token = self.TOKEN
        self.install_fails("could not install cookbook private: needs 127.0.0.1 access to owner/secret: the token of the GitHub account chosen for it was refused")
        self.assertIn(f"/v1/credentials/for-skill?skill={self.git_host.SKILL_ID}", self.git_host.list_requests)
        basic = "Basic " + base64.b64encode(f"x-access-token:{self.TOKEN}".encode()).decode()
        self.assertIn(basic, self.git_host.list_git_authorizations)
        self.assertTrue(self.git_fetched())
        self.assertNotIn(self.TOKEN, self.git_argv.read_text())

    def test_a_private_skill_with_no_account_chosen_fails_at_once_naming_it(self) -> None:
        self.git_host.private = True
        self.install_fails(f"could not install cookbook private: {self.git_host.missing_message}")
        self.assertEqual(self.git_host.list_git_authorizations, [])
        self.assertFalse(self.git_fetched())

    def test_a_private_skill_whose_account_gives_no_token_fails_without_fetching(self) -> None:
        self.git_host.private = True
        self.git_host.github_account = "octo"
        self.install_fails(f"could not install cookbook private: {self.git_host.missing_message}")
        self.assertEqual(self.git_host.list_git_authorizations, [])
        self.assertFalse(self.git_fetched())

    def test_a_private_skill_read_with_a_token_from_before_accounts_is_still_fetched(self) -> None:
        self.git_host.private = True
        self.git_host.token = self.TOKEN
        self.install_fails("could not install cookbook private: needs 127.0.0.1 access to owner/secret: the token of the GitHub account chosen for it was refused")
        basic = "Basic " + base64.b64encode(f"x-access-token:{self.TOKEN}".encode()).decode()
        self.assertIn(basic, self.git_host.list_git_authorizations)

    def test_a_skill_unresolved_for_want_of_an_account_fails_the_install_at_once(self) -> None:
        self.git_host.private = False
        reason = (
            "skill b is in a private repository (https://github.com/o/b) and you have no GitHub account chosen"
            " for it: in RollRook, choose the GitHub account that reads it"
        )
        self.git_host.list_unresolved = [{"skill_id": "s-b", "pin": "latest", "reason": reason, "error": "GitHubAccountMissingError"}]
        self.install_fails(f"could not install cookbook private: {reason}")
        self.assertEqual(self.git_host.list_git_authorizations, [])
        self.assertFalse(self.git_fetched())

    def test_a_public_skill_is_fetched_without_asking_for_a_token(self) -> None:
        self.git_host.private = False
        self.git_host.token = self.TOKEN
        self.install_fails("could not install cookbook private: needs 127.0.0.1 access to owner/secret: no credentials on this machine")
        self.assertFalse(self.git_host.asked_for_token())
        self.assertEqual(set(self.git_host.list_git_authorizations), {""})

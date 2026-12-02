from __future__ import annotations
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock
from host.tests.test_rook_client import FAKE_AGY, HOST_ROOT, RookHomeTest, rook_client

HOOKS_TOOL = HOST_ROOT / "bin" / "rook-hooks"
AGENT_HOOK = '$HOME/.local/bin/rook-agent set "$TMUX_PANE" idle'
USER_HOOK = "$HOME/bin/notify-me"

# The user's settings as an older rook left them: rook's, vibebox's and runa-rt's hooks beside the user's own.
LEGACY_SETTINGS = {
    "model": "opus",
    "hooks": {
        "SessionStart": [
            {"hooks": [{"type": "command", "command": '$HOME/.local/bin/vbox-agent set "$TMUX_PANE" idle'}]},
            {"hooks": [{"type": "command", "command": "$HOME/.local/bin/rook-playbook session-start claude"}]},
            {"hooks": [{"type": "command", "command": AGENT_HOOK}]},
            {"hooks": [{"type": "command", "command": USER_HOOK}]},
        ],
        "Stop": [
            {"hooks": [
                {"type": "command", "command": "$HOME/.local/bin/rook-session upload claude"},
                {"type": "command", "command": USER_HOOK, "timeout": 5},
            ]},
            {"hooks": [{"type": "command", "command": '"/Users/me/.local/lib/runa-rt/runa-rt" hook claude'}]},
        ],
        "PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": "$HOME/.local/bin/rook-client event hook claude", "async": True}]},
        ],
        "Notification": [],
    },
    "theme": "dark",
}

# The same settings with the user's own hooks left and nothing else changed.
CLEANED_SETTINGS = {
    "model": "opus",
    "hooks": {
        "SessionStart": [{"hooks": [{"type": "command", "command": USER_HOOK}]}],
        "Stop": [{"hooks": [{"type": "command", "command": USER_HOOK, "timeout": 5}]}],
        "Notification": [],
    },
    "theme": "dark",
}


class RookHooksToolTest(RookHomeTest):
    """rook-hooks against a fake home: rook's own hook files, and the agents' config cleaned of rook's hooks."""

    def run_tool(self, command: str) -> list[str]:
        environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        completed = subprocess.run([str(HOOKS_TOOL), command], env=environment, capture_output=True, text=True, check=True)
        return completed.stdout.splitlines()

    def write(self, path: Path, map_doc: dict[str, object]) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(map_doc, indent=2) + "\n")

    def backups(self, folder: Path) -> list[Path]:
        return sorted(folder.glob("*.rook-backup-*"))

    def connect(self) -> None:
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": "http://127.0.0.1:9", "token": "t"}))

    def test_install_strips_rooks_hooks_from_every_account_keeping_the_users_own(self) -> None:
        list_settings = [
            self.home / "claude" / "settings.json",
            self.home / ".claude" / "settings.json",
            self.home / ".claude-work" / "settings.json",
        ]
        for path in list_settings:
            self.write(path, LEGACY_SETTINGS)
        own = self.home / ".claude-gwatch" / "settings.json"
        self.write(own, {"theme": "light"})
        list_lines = self.run_tool("install")
        for path in list_settings:
            self.assertEqual(json.loads(path.read_text()), CLEANED_SETTINGS, path)
            [backup] = self.backups(path.parent)
            self.assertEqual(json.loads(backup.read_text()), LEGACY_SETTINGS)
            self.assertIn(f"cleaned {path} {backup}", list_lines)
        self.assertEqual(json.loads(own.read_text()), {"theme": "light"})
        self.assertEqual(self.backups(own.parent), [])
        list_again = self.run_tool("install")
        self.assertFalse([line for line in list_again if line.startswith("cleaned")], list_again)
        for path in list_settings:
            self.assertEqual(json.loads(path.read_text()), CLEANED_SETTINGS)
            self.assertEqual(len(self.backups(path.parent)), 1)

    def test_settings_holding_only_rooks_hooks_lose_the_hooks_key_alone(self) -> None:
        path = self.home / "claude" / "settings.json"
        self.write(path, {"model": "opus", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": AGENT_HOOK}]}]}, "theme": "dark"})
        path.chmod(0o644)
        self.run_tool("install")
        self.assertEqual(path.read_text(), json.dumps({"model": "opus", "theme": "dark"}, indent=2) + "\n")
        self.assertEqual(path.stat().st_mode & 0o777, 0o644)

    def test_codex_hooks_rook_wrote_are_removed_and_the_users_kept(self) -> None:
        only_rook = self.home / "codex" / "hooks.json"
        self.write(only_rook, {"hooks": {"Stop": [{"hooks": [{"type": "command", "command": AGENT_HOOK}]}]}})
        mixed = self.home / ".codex-team" / "hooks.json"
        self.write(mixed, LEGACY_SETTINGS)
        self.run_tool("install")
        self.assertFalse(only_rook.exists())
        self.assertEqual(len(self.backups(only_rook.parent)), 1)
        self.assertEqual(json.loads(mixed.read_text()), CLEANED_SETTINGS)

    def test_a_file_that_is_not_json_is_left_as_it_is(self) -> None:
        path = self.home / "claude" / "settings.json"
        path.parent.mkdir(parents=True)
        path.write_text("{ not json")
        list_lines = self.run_tool("install")
        self.assertIn(f"failed {path}", list_lines)
        self.assertEqual(path.read_text(), "{ not json")

    def test_the_hook_files_hold_every_hook_rook_needs(self) -> None:
        self.run_tool("install")
        claude_file = self.home / "config" / "rook" / "claude-settings.json"
        codex_file = self.home / "config" / "rook" / "codex-hooks.json"
        self.assertEqual(claude_file.stat().st_mode & 0o777, 0o600)
        map_claude = json.loads(claude_file.read_text())
        self.assertEqual(list(map_claude), ["hooks"])
        self.assertEqual(
            set(map_claude["hooks"]),
            {"SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Notification", "Stop", "StopFailure", "SessionEnd"},
        )
        self.assertEqual(self.commands(map_claude), {"rook-agent"})
        self.connect()
        self.run_tool("install")
        map_claude = json.loads(claude_file.read_text())
        self.assertEqual(self.commands(map_claude), {"rook-agent", "rook-session", "rook-cookbook", "rook-client"})
        self.assertIn("$HOME/.local/bin/rook-cookbook session-start claude", self.event_commands(map_claude, "SessionStart"))
        self.assertIn("$HOME/.local/bin/rook-client event hook claude", self.event_commands(map_claude, "SubagentStop"))
        self.assertEqual(self.event_commands(map_claude, "PreCompact"), [
            "$HOME/.local/bin/rook-session upload claude",
            "$HOME/.local/bin/rook-client event hook claude",
        ])
        map_codex = json.loads(codex_file.read_text())
        self.assertEqual(self.commands(map_codex), {"rook-agent", "rook-session", "rook-cookbook", "rook-client"})
        self.assertIn('$HOME/.local/bin/rook-agent set "$TMUX_PANE" wait', self.event_commands(map_codex, "PermissionRequest"))
        self.assertNotIn("StopFailure", map_codex["hooks"])
        for event in ("SubagentStart", "SubagentStop"):
            self.assertIn("$HOME/.local/bin/rook-client event hook codex", self.event_commands(map_codex, event))

    def test_agy_gets_rooks_hooks_as_a_plugin_installed_once_until_they_change(self) -> None:
        plugin = self.home / "config" / "rook" / "agy-plugin"
        installed = self.home / ".gemini" / "config" / "plugins" / "rook"
        list_lines = self.run_tool("install")
        self.assertIn(f"written {plugin}", list_lines)
        self.assertIn(f"installed {installed}", list_lines)
        self.assertEqual(json.loads((plugin / "plugin.json").read_text())["name"], "rook")
        map_hooks = json.loads((installed / "hooks.json").read_text())
        self.assertEqual(list(map_hooks), ["rook"])
        self.assertEqual(set(map_hooks["rook"]), {"SessionStart", "PreInvocation", "Stop"})
        self.assertEqual(self.agy_calls(), [f"plugin install {plugin}"])
        self.assertNotIn("installed", " ".join(self.run_tool("install")))
        self.assertEqual(len(self.agy_calls()), 1)
        self.connect()
        self.run_tool("install")
        self.assertEqual(len(self.agy_calls()), 2)
        map_events = json.loads((installed / "hooks.json").read_text())["rook"]
        self.assertNotIn("PreToolUse", map_events)
        self.assertEqual(set(map_events), {"SessionStart", "PreInvocation", "PostToolUse", "Stop"})
        [group] = map_events["PostToolUse"]
        self.assertEqual(group["matcher"], "*")
        self.assertEqual([handler["command"].split("/.local/bin/")[1] for handler in group["hooks"]], ["rook-client event hook agy"])
        self.assertEqual([handler["command"].split("/.local/bin/")[1] for handler in map_events["Stop"]], [
            'rook-agent set "$TMUX_PANE" idle',
            "rook-session upload agy",
            "rook-client event hook agy",
        ])
        self.assertTrue(rook_client.RookHooks.is_hooked("agy", ["agy"]))

    def test_agys_hook_commands_end_at_once_outside_rooks_sessions(self) -> None:
        self.connect()
        self.run_tool("install")
        map_events = json.loads((self.home / "config" / "rook" / "agy-plugin" / "hooks.json").read_text())["rook"]
        tools = self.home / ".local" / "bin"
        tools.mkdir(parents=True)
        ran = self.home / "ran"
        for name in ("rook-agent", "rook-session", "rook-cookbook", "rook-client"):
            (tools / name).write_text(f"#!/bin/sh\necho {name} >> {ran}\n")
            (tools / name).chmod(0o755)
        environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE", "ROOK_SESSION")}
        for handler in map_events["Stop"]:
            completed = subprocess.run(["sh", "-c", handler["command"]], env=environment, input="{}", capture_output=True, text=True)
            self.assertEqual((completed.returncode, completed.stdout), (0, ""))
        self.assertFalse(ran.exists())
        environment["ROOK_SESSION"] = "1"
        for handler in map_events["Stop"]:
            subprocess.run(["sh", "-c", handler["command"]], env=environment, input="{}", text=True, check=True)
        self.assertEqual(ran.read_text().split(), ["rook-agent", "rook-session", "rook-client"])

    def test_remove_cleans_the_agents_config_and_deletes_rooks_files(self) -> None:
        self.run_tool("install")
        path = self.home / "claude" / "settings.json"
        self.write(path, LEGACY_SETTINGS)
        self.run_tool("remove")
        self.assertEqual(json.loads(path.read_text()), CLEANED_SETTINGS)
        self.assertFalse((self.home / "config" / "rook" / "claude-settings.json").exists())
        self.assertFalse((self.home / "config" / "rook" / "codex-hooks.json").exists())
        self.assertFalse((self.home / "config" / "rook" / "agy-plugin").exists())
        self.assertFalse((self.home / ".gemini" / "config" / "plugins" / "rook").exists())
        self.assertEqual(self.agy_calls()[-1], "plugin uninstall rook")

    def agy_calls(self) -> list[str]:
        calls = self.home / "agy-calls"
        return calls.read_text().splitlines() if calls.exists() else []

    @staticmethod
    def commands(map_file: dict[str, object]) -> set[str]:
        return {
            handler["command"].split("/.local/bin/")[1].split()[0]
            for list_groups in map_file["hooks"].values()
            for group in list_groups
            for handler in group["hooks"]
        }

    @staticmethod
    def event_commands(map_file: dict[str, object], event: str) -> list[str]:
        return [handler["command"] for group in map_file["hooks"][event] for handler in group["hooks"]]


class RookHooksTest(RookHomeTest):
    """The options that hand rook's hooks to a harness rook starts."""

    def setUp(self) -> None:
        super().setUp()
        tool = self.home / ".local" / "bin" / "rook-hooks"
        tool.parent.mkdir(parents=True)
        shutil.copy(HOOKS_TOOL, tool)
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": "http://127.0.0.1:9", "token": "t"}))

    def test_claude_code_takes_rooks_settings_file_written_when_missing(self) -> None:
        settings = self.home / "config" / "rook" / "claude-settings.json"
        self.assertFalse(settings.exists())
        self.assertEqual(rook_client.RookHooks.arguments("claude"), ["--settings", str(settings)])
        self.assertTrue(settings.is_file())
        self.assertEqual(rook_client.RookHooks.arguments("gemini"), [])

    def test_agy_has_rooks_hooks_while_rooks_plugin_is_installed_and_on(self) -> None:
        config = self.home / ".gemini" / "config"
        self.assertFalse(rook_client.RookHooks.is_hooked("agy", ["agy"]))
        self.assertEqual(rook_client.RookHooks.arguments("agy"), [])
        self.assertTrue((config / "plugins" / "rook" / "hooks.json").is_file())
        self.assertTrue(rook_client.RookHooks.is_hooked("agy", ["agy"]))
        (config / "config.json").write_text(json.dumps({"plugins": {"rook": {"enabled": False}, "other": {"enabled": True}}}))
        self.assertFalse(rook_client.RookHooks.is_hooked("agy", ["agy"]))
        (config / "config.json").write_text(json.dumps({"plugins": {"rook": {"enabled": True}}}))
        self.assertTrue(rook_client.RookHooks.is_hooked("agy", ["agy"]))

    def test_codex_hashes_a_hook_as_codex_does(self) -> None:
        self.assertEqual(
            rook_client.RookHooks.codex_hash("SessionStart", None, {"type": "command", "command": "echo hi"}),
            "sha256:a245b9b8493f2be82aea06c373ef42709b417c1b701a54e5ab76ab728777f4ad",
        )

    def test_codex_trust_is_written_once_and_kept_up_to_date(self) -> None:
        config = self.home / ".codex-team" / "config.toml"
        config.parent.mkdir()
        config.write_text('model = "gpt-5"\n\n[projects."/src"]\ntrust_level = "trusted"\n')
        list_arguments = rook_client.RookHooks.arguments("codex", {"CODEX_HOME": str(config.parent)})
        text = config.read_text()
        self.assertTrue(text.startswith('model = "gpt-5"\n\n[projects."/src"]\ntrust_level = "trusted"\n\n[hooks.state.'))
        self.assertEqual(rook_client.RookHooks.arguments("codex", {"CODEX_HOME": str(config.parent)}), list_arguments)
        self.assertEqual(config.read_text(), text)
        key = "/<session-flags>/config.toml:stop:0:0"
        rook_client.RookHooks.trust_codex(config, {key: "sha256:new"})
        self.assertIn(f'[hooks.state."{key}"]\ntrusted_hash = "sha256:new"\n', config.read_text())
        self.assertEqual(config.read_text().count(f'[hooks.state."{key}"]'), 1)

    @unittest.skipUnless(shutil.which("codex"), "needs codex")
    def test_codex_reads_rooks_hooks_as_trusted(self) -> None:
        codex_home = self.home / "codex"
        list_arguments = rook_client.RookHooks.arguments("codex")
        project = self.home / "project"
        project.mkdir()
        list_hooks = self.codex_hooks(list_arguments, project)
        map_codex = json.loads(rook_client.RookHooks.codex_file().read_text())["hooks"]
        self.assertEqual(len(list_hooks), sum(len(group["hooks"]) for groups in map_codex.values() for group in groups))
        self.assertEqual({hook["trustStatus"] for hook in list_hooks}, {"trusted"}, list_hooks)
        self.assertEqual({hook["source"] for hook in list_hooks}, {"sessionFlags"})
        self.assertTrue((codex_home / "config.toml").is_file())

    def codex_hooks(self, list_arguments: list[str], project: Path) -> list[dict[str, object]]:
        """The hooks Codex would run in a project, as its app server lists them."""
        environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE")}
        process = subprocess.Popen(
            ["codex", *list_arguments, "app-server"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            env=environment,
        )
        self.addCleanup(process.wait)
        self.addCleanup(process.kill)
        list_requests = [
            {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": "rook-test", "version": "0"}}},
            {"jsonrpc": "2.0", "method": "initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "hooks/list", "params": {"cwds": [str(project)]}},
        ]
        process.stdin.write("".join(json.dumps(map_request) + "\n" for map_request in list_requests))
        process.stdin.flush()
        for line in process.stdout:
            map_message = json.loads(line)
            if map_message.get("id") == 2:
                return map_message["result"]["data"][0]["hooks"]
        self.fail("codex listed no hooks")

    def test_launch_starts_the_harness_with_rooks_hooks_as_an_agent_of_rooks(self) -> None:
        with mock.patch.object(shutil, "which", return_value="/opt/bin/claude"), mock.patch.object(os, "execv") as execv:
            os.environ.pop("ROOK_SESSION", None)
            rook_client.main(["launch", "claude", "--resume", "abc"])
        settings = self.home / "config" / "rook" / "claude-settings.json"
        execv.assert_called_once_with("/opt/bin/claude", ["/opt/bin/claude", "--settings", str(settings), "--resume", "abc"])
        self.assertEqual(os.environ.get("ROOK_SESSION"), "1")


class SetupHooksTest(unittest.TestCase):
    """setup.sh against a fake home: the hooks an older rook merged into the user's settings are taken back out."""

    def test_setup_cleans_the_users_settings_once_and_writes_rooks_own(self) -> None:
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
            settings = home / ".claude" / "settings.json"
            account = home / ".claude-work" / "settings.json"
            for path in (settings, account):
                path.parent.mkdir(parents=True)
                path.write_text(json.dumps(LEGACY_SETTINGS, indent=2) + "\n")
            stubs = home / "stubs"
            stubs.mkdir()
            (stubs / "agy").write_text(FAKE_AGY)
            (stubs / "agy").chmod(0o755)
            environment = {key: value for key, value in os.environ.items() if key not in ("TMUX", "TMUX_PANE", "GITHUB_TOKEN", "CLAUDE_CONFIG_DIR", "CODEX_HOME")}
            environment.update({
                "PATH": f"{stubs}{os.pathsep}{os.environ.get('PATH', '')}",
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / "config"),
                "XDG_STATE_HOME": str(home / "state"),
                "TMUX_TMPDIR": str(home / "tmux"),
                "RUNA_RT_BIN": str(stub),
                "RUNA_GDB_BIN": str(stub),
                "RUNA_CC_BIN": str(stub),
            })
            for _ in range(2):
                completed = subprocess.run(
                    ["bash", str(HOST_ROOT / "setup.sh"), "--no-service", "--name", "studio"],
                    env=environment,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    start_new_session=True,
                    timeout=300,
                )
                self.assertEqual(completed.returncode, 0, completed.stderr)
                for path in (settings, account):
                    self.assertEqual(json.loads(path.read_text()), CLEANED_SETTINGS)
                    self.assertEqual(len(list(path.parent.glob("settings.json.rook-backup-*"))), 1)
            self.assertNotIn("Removed rook's hooks", completed.stdout)
            self.assertTrue((home / "config" / "rook" / "claude-settings.json").is_file())
            self.assertTrue((home / "config" / "rook" / "codex-hooks.json").is_file())
            self.assertTrue((home / ".gemini" / "config" / "plugins" / "rook" / "hooks.json").is_file())


if __name__ == "__main__":
    unittest.main()

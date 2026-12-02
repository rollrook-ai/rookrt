from __future__ import annotations
import base64
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

HOST_ROOT = Path(__file__).resolve().parents[1]
"""roost lives in rollrook-ai/rollrook; the tests that run against a roost of their own need its `server/`."""
ROOST_DIR_ENV = "ROOST_DIR"
if os.environ.get(ROOST_DIR_ENV):
    sys.path.insert(0, os.environ[ROOST_DIR_ENV])
try:
    from roost.config import ServerConfig
    from roost.http import RoostServer
    from roost.resources import ResourceRef
    from roost.store import SessionMeta, SessionStore
    HAS_ROOST = True
except ImportError:
    HAS_ROOST = False
NEEDS_ROOST = unittest.skipUnless(HAS_ROOST, f"set {ROOST_DIR_ENV} to the server/ of a rollrook-ai/rollrook checkout")

LOADER = importlib.machinery.SourceFileLoader("rook_client", str(HOST_ROOT / "bin" / "rook-client"))
SPEC = importlib.util.spec_from_loader("rook_client", LOADER)
rook_client = importlib.util.module_from_spec(SPEC)
sys.modules["rook_client"] = rook_client
LOADER.exec_module(rook_client)

SESSION = "a07f54b5-e80e-467c-a551-073b8b330911"

"""A stand-in for Antigravity's `agy`, first on PATH in every test, so no test runs the real one: it logs how it
was called, and installs and uninstalls a plugin as agy does, under the fake home."""
FAKE_AGY = r"""#!/bin/sh
printf '%s\n' "$*" >> "$HOME/agy-calls"
case "$1 $2" in
  "plugin install") mkdir -p "$HOME/.gemini/config/plugins/rook" && cp "$3"/*.json "$HOME/.gemini/config/plugins/rook/" ;;
  "plugin uninstall") rm -rf "$HOME/.gemini/config/plugins/$3" ;;
esac
"""


class RookHomeTest(unittest.TestCase):
    """A fake home for rook's configuration and state, outside tmux."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.home = Path(self._tmp.name)
        patcher = mock.patch.dict(os.environ, {
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.home / "config"),
            "XDG_STATE_HOME": str(self.home / "state"),
            "CLAUDE_CONFIG_DIR": str(self.home / "claude"),
            "CODEX_HOME": str(self.home / "codex"),
            "ROOK_SESSION": "1",
        })
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop("TMUX_PANE", None)
        stubs = self.home / "stubs"
        stubs.mkdir()
        (stubs / "agy").write_text(FAKE_AGY)
        (stubs / "agy").chmod(0o755)
        os.environ["PATH"] = f"{stubs}{os.pathsep}{os.environ.get('PATH', '')}"
        (self.home / "config" / "rook").mkdir(parents=True)
        (self.home / "config" / "rook" / "config.json").write_text(json.dumps({"name": "studio"}))

    def payload(self, hook: str, **map_fields: object) -> dict[str, object]:
        return {"session_id": SESSION, "hook_event_name": hook, **map_fields}

    def events(self, hook: str, harness: str = "claude", **map_fields: object) -> list[dict[str, object]]:
        return rook_client.HookEventMapper(harness, self.payload(hook, **map_fields)).events()


class AgentPaneTest(RookHomeTest):
    def test_outside_tmux_the_agent_is_the_one_the_caller_names(self) -> None:
        with mock.patch.dict(os.environ, {"ROOK_AGENT_ID": "raven"}):
            os.environ.pop("TMUX", None)
            self.assertEqual(rook_client.AgentPane.session_here(), "raven")
        os.environ.pop("ROOK_AGENT_ID", None)
        self.assertIsNone(rook_client.AgentPane.session_here())


class HookEventMapperTest(RookHomeTest):
    def test_a_session_start_names_the_agent_after_the_rook(self) -> None:
        [event] = self.events("SessionStart", cwd=str(self.home))
        self.assertEqual(event["verb"], "started")
        self.assertEqual(event["actor"], {"kind": "agent", "id": SESSION})
        self.assertEqual(event["detail"]["name"], "studio")
        self.assertEqual(event["detail"]["harness"], "claude")

    def test_a_state_carries_the_sessions_title(self) -> None:
        transcript = self.home / "session.jsonl"
        transcript.write_text("\n".join(json.dumps(line) for line in [
            {"type": "ai-title", "aiTitle": "Repo overview"},
            {"type": "user", "message": {"content": "hi"}},
            {"type": "custom-title", "customTitle": "G-Watch development"},
            {"type": "ai-title", "aiTitle": "Later guess"},
        ]) + "\n")
        [event] = self.events("Stop", transcript_path=str(transcript))
        self.assertEqual(event["detail"]["title"], "G-Watch development")

    def test_using_a_skill_is_working_and_uses_it(self) -> None:
        list_events = self.events("PreToolUse", tool_name="Skill", tool_input={"skill": "review"})
        self.assertEqual([event["verb"] for event in list_events], ["state", "uses"])
        self.assertEqual(list_events[1]["object"], {"kind": "skill", "name": "review"})

    def test_writing_memory_reports_its_text_and_name(self) -> None:
        path = self.home / ".claude" / "projects" / "-srv-api" / "memory" / "pagination.md"
        path.parent.mkdir(parents=True)
        path.write_text("---\nname: pagination quirks\n---\nuse cursors\n")
        list_events = self.events("PostToolUse", tool_name="Write", tool_input={"file_path": str(path)})
        memory = list_events[1]
        self.assertEqual(memory["verb"], "wrote")
        self.assertEqual(memory["object"]["name"], "pagination quirks")
        self.assertIn("use cursors", memory["detail"]["text"])
        self.assertEqual(memory["detail"]["project"], "-srv-api")

    def test_editing_a_skill_updates_it(self) -> None:
        list_events = self.events(
            "PostToolUse",
            tool_name="Edit",
            tool_input={"file_path": "/srv/api/.claude/skills/release-notes/SKILL.md"},
        )
        self.assertEqual(list_events[1]["verb"], "updated")
        self.assertEqual(list_events[1]["object"], {"kind": "skill", "name": "release-notes"})

    def test_states_from_notifications_and_failures(self) -> None:
        cases = [
            ("Notification", {"notification_type": "permission_prompt"}, "needs_approval"),
            ("Notification", {"notification_type": "elicitation_dialog"}, "needs_input"),
            ("StopFailure", {"error": "Claude usage limit reached"}, "rate_limited"),
            ("StopFailure", {"error": "overloaded"}, "error"),
            ("PreCompact", {}, "compacting"),
            ("Stop", {}, "done"),
        ]
        for hook, map_fields, state in cases:
            with self.subTest(hook=hook, state=state):
                [event] = self.events(hook, **map_fields)
                self.assertEqual(event["detail"]["state"], state)

    def test_codex_asks_for_approval_with_its_own_event(self) -> None:
        [event] = self.events("PermissionRequest", harness="codex")
        self.assertEqual(event["detail"]["state"], "needs_approval")

    def test_a_subagent_that_stops_is_started_under_its_parent_and_ended(self) -> None:
        list_events = self.events("SubagentStop", agent_id="explore-1", agent_type="Explore")
        self.assertEqual([event["verb"] for event in list_events], ["started", "ended"])
        self.assertEqual(list_events[0]["actor"]["id"], f"{SESSION}~explore-1")
        self.assertEqual(list_events[0]["detail"]["parent"], SESSION)

    def test_a_harness_helper_without_an_agent_type_is_not_a_subagent(self) -> None:
        self.assertEqual(self.events("SubagentStop", agent_id="a3c52ad0"), [])

    def test_a_payload_without_a_session_says_nothing(self) -> None:
        self.assertEqual(rook_client.HookEventMapper("claude", {"hook_event_name": "Stop"}).events(), [])


class CodexResourceTest(RookHomeTest):
    """What a Codex session does to skills and memory, from its hooks as Codex 0.163 sends them: shell commands
    and patches as `Bash` and `apply_patch`, each with its `command`."""

    def codex_events(self, hook: str, **map_fields: object) -> list[dict[str, object]]:
        list_events = self.events(hook, harness="codex", cwd=str(self.home / "repo"), **map_fields)
        return [event for event in list_events if event["verb"] != "state"]

    def test_reading_a_skills_instructions_uses_it(self) -> None:
        command = "sed -n '1,200p' .agents/skills/release/SKILL.md"
        [event] = self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": command})
        self.assertEqual(event["verb"], "uses")
        self.assertEqual(event["object"], {"kind": "skill", "name": "release"})

    def test_reading_an_accounts_and_a_system_skill_uses_them(self) -> None:
        command = f"cat {self.home}/codex/skills/lint/SKILL.md ~/.codex/skills/.system/imagegen/SKILL.md"
        list_events = self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": command})
        self.assertEqual([event["object"]["name"] for event in list_events], ["lint", "imagegen"])

    def test_a_command_given_as_words_is_read_too(self) -> None:
        list_command = ["bash", "-lc", "head -50 ~/.agents/skills/deploy/SKILL.md"]
        [event] = self.codex_events("PostToolUse", tool_name="exec_command", tool_input={"cmd": list_command})
        self.assertEqual(event["object"], {"kind": "skill", "name": "deploy"})

    def test_a_skill_called_for_in_the_prompt_is_used_when_it_exists(self) -> None:
        skill = self.home / "repo" / ".agents" / "skills" / "release" / "SKILL.md"
        skill.parent.mkdir(parents=True)
        skill.write_text("---\nname: release\n---\n")
        list_events = self.codex_events("UserPromptSubmit", prompt="use $release, then echo $HOME")
        self.assertEqual([event["object"]["name"] for event in list_events], ["release"])

    def test_patching_a_skill_updates_it(self) -> None:
        patch = "*** Begin Patch\n*** Update File: .agents/skills/release/SKILL.md\n@@\n-a\n+b\n*** End Patch\n"
        [event] = self.codex_events("PostToolUse", tool_name="apply_patch", tool_input={"command": patch})
        self.assertEqual(event["verb"], "updated")
        self.assertEqual(event["object"], {"kind": "skill", "name": "release"})
        self.assertEqual(event["detail"]["path"], f"{self.home}/repo/.agents/skills/release/SKILL.md")

    def test_patching_agents_md_writes_the_projects_memory(self) -> None:
        agents = self.home / "repo" / "AGENTS.md"
        agents.parent.mkdir(parents=True)
        agents.write_text("Run the tests with make test.\n")
        patch = "*** Begin Patch\n*** Update File: AGENTS.md\n@@\n+Run the tests with make test.\n*** End Patch\n"
        [event] = self.codex_events("PostToolUse", tool_name="apply_patch", tool_input={"command": patch})
        self.assertEqual(event["verb"], "wrote")
        self.assertEqual(event["object"]["kind"], "memory")
        self.assertEqual(event["object"]["name"], "repo/AGENTS.md")
        self.assertEqual(event["detail"]["text"], "Run the tests with make test.\n")
        self.assertEqual(event["detail"]["path"], str(agents))
        self.assertEqual(event["detail"]["project"], re.sub(r"[^A-Za-z0-9]", "-", str(agents.parent)))

    def test_the_accounts_agents_md_is_memory_of_no_one_project(self) -> None:
        (self.home / "codex").mkdir()
        command = f"cat >> {self.home}/codex/AGENTS.md <<'EOF'\nPrefer rg.\nEOF"
        [event] = self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": command})
        self.assertEqual(event["verb"], "wrote")
        self.assertEqual(event["detail"]["project"], "")

    def test_a_patch_applied_through_the_shell_is_an_edit_not_a_read(self) -> None:
        patch = "*** Begin Patch\n*** Add File: .agents/skills/new/SKILL.md\n+hi\n*** End Patch\n"
        [event] = self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": f"apply_patch <<'EOF'\n{patch}EOF\n"})
        self.assertEqual((event["verb"], event["object"]["name"]), ("updated", "new"))

    def test_deleting_agents_md_writes_no_memory(self) -> None:
        patch = "*** Begin Patch\n*** Delete File: AGENTS.md\n*** End Patch\n"
        self.assertEqual(self.codex_events("PostToolUse", tool_name="apply_patch", tool_input={"command": patch}), [])

    def test_other_commands_and_files_say_nothing(self) -> None:
        self.assertEqual(self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": "ls > out.txt 2>&1"}), [])
        self.assertEqual(self.codex_events("PostToolUse", tool_name="Bash", tool_input={"command": "cat README.md"}), [])

    def test_claude_code_keeps_agents_md_out_of_memory(self) -> None:
        list_events = self.events("PostToolUse", tool_name="Write", tool_input={"file_path": "/srv/api/AGENTS.md"})
        self.assertEqual([event["verb"] for event in list_events], ["state"])


class AgyHookTest(RookHomeTest):
    """Antigravity's hooks read as Claude Code's: its names, its prompt as the first model call of a turn, and
    a failed turn by how it stopped."""

    def agy_events(self, event: str, **map_fields: object) -> list[dict[str, object]]:
        map_payload = rook_client.AgyHook.claude_shaped({"conversationId": SESSION, "hookEventName": event, **map_fields})
        return rook_client.HookEventMapper("agy", map_payload).events()

    def states(self, event: str, **map_fields: object) -> list[object]:
        return [item["detail"]["state"] for item in self.agy_events(event, **map_fields) if item["verb"] == "state"]

    def test_a_session_start_names_its_conversation_harness_and_transcript(self) -> None:
        transcript = "/home/u/.gemini/antigravity-cli/brain/x/.system_generated/logs/transcript_full.jsonl"
        [event] = self.agy_events("SessionStart", cwd=str(self.home), transcriptPath=transcript, modelName="gemini-4")
        self.assertEqual(event["verb"], "started")
        self.assertEqual(event["actor"], {"kind": "agent", "id": SESSION})
        self.assertEqual(event["detail"]["harness"], "agy")
        self.assertEqual(event["detail"]["transcript_path"], transcript)
        self.assertEqual(event["detail"]["model"], "gemini-4")

    def test_the_first_model_call_of_a_turn_is_the_prompt_and_the_later_ones_work(self) -> None:
        self.assertEqual(self.states("PreInvocation", invocationNum=0, lastUserInput="go"), ["thinking"])
        self.assertEqual(self.states("PreInvocation", invocationNum=3), ["working"])
        self.assertEqual(self.states("PostToolUse", toolCall={"name": "run_command", "args": {}}), ["working"])
        self.assertEqual(self.states("PostInvocation", invocationNum=3), [])

    def test_a_turn_ends_done_or_on_a_failure_by_how_it_stopped(self) -> None:
        self.assertEqual(self.states("Stop", terminationReason="NO_TOOL_CALL", error=""), ["done"])
        self.assertEqual(self.states("Stop", terminationReason="USER_CANCELED", error=""), ["done"])
        self.assertEqual(self.states("Stop", terminationReason="ERROR", error="model unreachable"), ["error"])
        self.assertEqual(self.states("Stop", terminationReason="ERROR", error="quota exhausted"), ["rate_limited"])

    def test_writing_a_skill_updates_it_whatever_the_tool_calls_the_file(self) -> None:
        path = f"{self.home}/repo/.agents/skills/release/SKILL.md"
        list_events = self.agy_events("PostToolUse", toolCall={"name": "write_to_file", "args": {"TargetFile": path}})
        [event] = [item for item in list_events if item["verb"] == "updated"]
        self.assertEqual(event["object"], {"kind": "skill", "name": "release"})
        self.assertEqual(event["detail"]["path"], path)

    def resource_events(self, event: str, **map_fields: object) -> list[dict[str, object]]:
        return [item for item in self.agy_events(event, **map_fields) if item["verb"] != "state"]

    def test_viewing_a_skills_instructions_uses_it(self) -> None:
        cases = [
            ("view_file", {"AbsolutePath": f"{self.home}/repo/.agents/skills/release/SKILL.md"}, "release"),
            ("read_file", {"Path": f"{self.home}/.gemini/config/skills/lint/SKILL.md"}, "lint"),
            ("run_command", {"CommandLine": f"cat {self.home}/repo/.agents/skills/deploy/SKILL.md"}, "deploy"),
        ]
        for tool, map_args, name in cases:
            with self.subTest(tool=tool):
                [event] = self.resource_events("PostToolUse", toolCall={"name": tool, "args": map_args})
                self.assertEqual(event["verb"], "uses")
                self.assertEqual(event["object"], {"kind": "skill", "name": name})

    def test_viewing_a_skills_other_files_says_nothing(self) -> None:
        path = f"{self.home}/repo/.agents/skills/release/notes.md"
        self.assertEqual(self.resource_events("PostToolUse", toolCall={"name": "view_file", "args": {"AbsolutePath": path}}), [])

    def test_a_skill_called_for_as_a_slash_command_is_used(self) -> None:
        skill = self.home / ".gemini" / "config" / "skills" / "release" / "SKILL.md"
        skill.parent.mkdir(parents=True)
        skill.write_text("---\nname: release\n---\n")
        [event] = self.resource_events("PreInvocation", invocationNum=0, lastUserInput="/release now", cwd=str(self.home))
        self.assertEqual(event["object"], {"kind": "skill", "name": "release"})
        self.assertEqual(self.resource_events("PreInvocation", invocationNum=0, lastUserInput="/model", cwd=str(self.home)), [])

    def test_writing_gemini_md_or_agents_md_writes_memory(self) -> None:
        for file_name in ("GEMINI.md", "AGENTS.md"):
            with self.subTest(file_name=file_name):
                path = self.home / "repo" / file_name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("Use pnpm.\n")
                [event] = self.resource_events(
                    "PostToolUse",
                    toolCall={"name": "edit_file", "args": {"Path": str(path), "Target": "a", "Replacement": "b"}},
                )
                self.assertEqual(event["verb"], "wrote")
                self.assertEqual(event["object"]["name"], f"repo/{file_name}")
                self.assertEqual(event["detail"]["text"], "Use pnpm.\n")

    def test_the_global_gemini_md_is_memory_of_no_one_project(self) -> None:
        path = f"{self.home}/.gemini/GEMINI.md"
        [event] = self.resource_events("PostToolUse", toolCall={"name": "write_to_file", "args": {"TargetFile": path}})
        self.assertEqual((event["verb"], event["detail"]["project"]), ("wrote", ""))

    def test_the_payload_keeps_antigravitys_fields_beside(self) -> None:
        map_shaped = rook_client.AgyHook.claude_shaped(
            {"conversationId": SESSION, "hookEventName": "PreInvocation", "invocationNum": 0, "lastUserInput": "go"}
        )
        self.assertEqual(map_shaped["hook_event_name"], "UserPromptSubmit")
        self.assertEqual(map_shaped["prompt"], "go")
        self.assertEqual(map_shaped["invocationNum"], 0)

    def run_hook(self, map_payload: dict[str, object]) -> str:
        stdout = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps({"conversationId": SESSION, **map_payload}))), \
                mock.patch.object(sys, "stdout", stdout), \
                mock.patch.object(rook_client.RookClient, "start_sender"):
            self.assertEqual(rook_client.RookClient.hook("agy"), 0)
        return stdout.getvalue()

    def test_the_messages_held_for_a_session_keep_it_going_as_its_turn_ends(self) -> None:
        self.assertEqual(self.run_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}), "")
        rook_client.Mailbox.put(SESSION, "d-1", "the api is up")
        rook_client.Mailbox.put(SESSION, "d-2", "ship it")
        output = json.loads(self.run_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}))
        self.assertEqual(output, {"decision": "continue", "reason": "the api is up\n\n---\n\nship it"})
        self.assertEqual(self.run_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}), "")

    def test_a_session_rook_did_not_start_is_answered_with_nothing(self) -> None:
        rook_client.Mailbox.put(SESSION, "d-1", "the api is up")
        with mock.patch.dict(os.environ, {"ROOK_SESSION": ""}):
            os.environ.pop("TMUX", None)
            self.assertEqual(self.run_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}), "")
        self.assertFalse(rook_client.RookPaths.queue_file().exists())


class EntrypointTest(RookHomeTest):
    """Which Claude Code sessions rook reports, by how they were started."""

    def test_a_session_another_program_started_is_left_out(self) -> None:
        payload = json.dumps({"session_id": SESSION, "hook_event_name": "SessionStart"})
        with mock.patch.dict(os.environ, {"CLAUDE_CODE_ENTRYPOINT": "raft"}), \
                mock.patch.object(sys, "stdin", io.StringIO(payload)):
            self.assertEqual(rook_client.RookClient.hook("claude"), 0)
        path = rook_client.RookPaths.queue_file()
        self.assertFalse(path.exists() and path.read_text().strip())

    def test_a_copy_made_to_answer_a_debugger_is_left_out(self) -> None:
        payload = json.dumps({"session_id": SESSION, "hook_event_name": "SessionStart", "cwd": str(self.home)})
        with mock.patch.dict(os.environ, {"ROOK_AGENT_COPY": "1", "CLAUDE_CODE_ENTRYPOINT": "cli"}), \
                mock.patch.object(sys, "stdin", io.StringIO(payload)):
            self.assertEqual(rook_client.RookClient.hook("claude"), 0)
        path = rook_client.RookPaths.queue_file()
        self.assertFalse(path.exists() and path.read_text().strip())
        self.assertIsNone(rook_client.AgentPane.of(SESSION))

    def test_a_terminal_session_and_an_unknown_one_are_reported(self) -> None:
        with mock.patch.dict(os.environ, {"CLAUDE_CODE_ENTRYPOINT": "cli"}):
            self.assertTrue(rook_client.RookClient.reports_session("claude"))
        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("CLAUDE_CODE_ENTRYPOINT", None)
            self.assertTrue(rook_client.RookClient.reports_session("claude"))

    def note_pane(self) -> None:
        with mock.patch.dict(os.environ, {"TMUX": "/tmp/t.sock,1,0", "TMUX_PANE": "%3"}):
            rook_client.AgentPane.record(SESSION, "claude")

    def test_a_transcript_says_how_its_session_was_started(self) -> None:
        self.note_pane()
        transcript = self.home / f"{SESSION}.jsonl"
        transcript.write_text(json.dumps({"type": "user", "entrypoint": "raft"}) + "\n")
        self.assertFalse(rook_client.RookClient.reports_session("claude", str(transcript)))
        rook_client.RookConfig.update({"entrypoints": ["cli", "raft"]})
        self.assertTrue(rook_client.RookClient.reports_session("claude", str(transcript)))

    def test_an_antigravity_transcript_is_of_the_conversation_its_folder_names(self) -> None:
        transcript = self.home / ".gemini" / "antigravity-cli" / "brain" / SESSION / ".system_generated" / "logs" / "transcript_full.jsonl"
        self.assertEqual(rook_client.RookClient.session_id_of_transcript(transcript), SESSION)

    def test_a_transcript_of_a_session_rook_never_noted_is_left_out(self) -> None:
        transcript = self.home / f"rollout-2026-11-17T10-00-00-{SESSION}.jsonl"
        transcript.write_text(json.dumps({"type": "session_meta"}) + "\n")
        self.assertFalse(rook_client.RookClient.reports_session("codex", str(transcript)))
        self.note_pane()
        self.assertTrue(rook_client.RookClient.reports_session("codex", str(transcript)))


class RookSessionTest(RookHomeTest):
    """Only agents that run where rook started them are reported."""

    def test_an_agent_outside_tmux_without_the_mark_is_not_reported(self) -> None:
        with mock.patch.dict(os.environ, {"ROOK_SESSION": ""}):
            os.environ.pop("TMUX", None)
            self.assertFalse(rook_client.RookConfig.is_rook_session())
            self.assertFalse(rook_client.RookClient.reports_session("codex"))

    def test_an_agent_in_a_tmux_pane_is_reported_only_when_rook_marked_it(self) -> None:
        with mock.patch.dict(os.environ, {"ROOK_SESSION": "", "TMUX": "/tmp/t.sock,1,0", "TMUX_PANE": "%3"}):
            with mock.patch.object(rook_client.subprocess, "run") as run:
                run.return_value = subprocess.CompletedProcess(args=[], returncode=0, stdout="\n")
                self.assertFalse(rook_client.RookConfig.is_rook_session())
                run.return_value = subprocess.CompletedProcess(args=[], returncode=0, stdout="1\n")
                self.assertTrue(rook_client.RookConfig.is_rook_session())
                self.assertEqual(run.call_args.args[0][-1], "#{@rook-session}")


class TranscriptLinesTest(unittest.TestCase):
    def test_a_transcript_reads_as_turns_and_tool_calls(self) -> None:
        raw = "\n".join(json.dumps(line) for line in [
            {"type": "user", "message": {"content": "fix the login test"}},
            {"type": "assistant", "message": {"content": [
                {"type": "thinking", "thinking": "hmm"},
                {"type": "text", "text": "Looking."},
                {"type": "tool_use", "name": "Bash", "input": {"command": "npm test"}},
            ]}},
            {"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\": [\"rg\", \"x\"]}"}},
        ]).encode()
        self.assertEqual(
            rook_client.TranscriptLines.readable(raw),
            ["[user] fix the login test", "[assistant] Looking.", "[tool Bash] npm test", "[tool shell] rg x"],
        )

    def test_antigravitys_steps_read_as_turns_and_tool_calls(self) -> None:
        raw = "\n".join(json.dumps(line) for line in [
            {"step_index": 0, "type": "USER_INPUT", "content": "<USER_REQUEST>\nfix the login test\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"},
            {"step_index": 1, "type": "PLANNER_RESPONSE", "thinking": "hmm", "tool_calls": [
                {"name": "run_command", "args": {"CommandLine": "npm test", "WaitMsBeforeAsync": 5000}},
            ]},
            {"step_index": 2, "type": "GENERIC", "content": "Created At: now"},
            {"step_index": 3, "type": "SYSTEM_MESSAGE", "content": "The following is a <SYSTEM_MESSAGE>"},
            {"step_index": 4, "type": "PLANNER_RESPONSE", "content": "Fixed."},
        ]).encode()
        self.assertEqual(
            rook_client.TranscriptLines.readable(raw),
            ["[user] fix the login test", "[tool run_command] npm test", "[assistant] Fixed."],
        )


class TranscriptMessageLinesTest(unittest.TestCase):
    def test_a_message_sent_through_rook_reads_whole_while_other_commands_are_cut(self) -> None:
        message = "rook team send t-1 --thread x '" + "关回暂停，" * 80 + "再去掉这句并打开 dispatch。'"
        other = "echo " + "x" * 500
        raw = "\n".join(json.dumps({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "name": "Bash", "input": {"command": command}},
        ]}}) for command in (message, other)).encode()
        list_lines = rook_client.TranscriptLines.readable(raw)
        self.assertEqual(list_lines[0], f"[tool Bash] {message}")
        self.assertEqual(len(list_lines[1]), len("[tool Bash] ") + rook_client.TranscriptLines.TRANSCRIPT_TOOL_MAX_CHARS)


class CookbookEventsTest(unittest.TestCase):
    def test_a_loaded_cookbook_is_followed_and_its_skills_mounted(self) -> None:
        map_resolved = {"id": "backend-review", "skills": [{"skill_id": "review"}, {"skill_id": "lint"}]}
        list_events = rook_client.CookbookEvents.of(SESSION, map_resolved)
        self.assertEqual(
            [(event["verb"], event["object"]["id"]) for event in list_events],
            [("follows", "backend-review"), ("mounts", "review"), ("mounts", "lint")],
        )

    def test_a_skill_sent_with_the_cookbook_is_mounted_by_its_name(self) -> None:
        map_sent = {"id": "backend-review", "skills": [{"name": "lint", "folder": "skills/lint"}, {"name": " "}]}
        list_events = rook_client.CookbookEvents.of(SESSION, map_sent)
        self.assertEqual(
            [(event["verb"], event["object"]) for event in list_events],
            [("follows", {"kind": "cookbook", "id": "backend-review"}), ("mounts", {"kind": "skill", "name": "lint"})],
        )


@NEEDS_ROOST
class QueueAndSendTest(RookHomeTest):
    TEST_TOKEN = "test-token"

    def start_server(self) -> "RoostServer":
        root = self.home / "roost"
        config = ServerConfig(
            data_root=root,
            host="127.0.0.1",
            port=0,
            token=self.TEST_TOKEN,
            max_body_bytes=1024 * 1024,
            tls_cert=None,
            tls_key=None,
        )
        server = RoostServer(config=config, store=SessionStore(root))
        self.addCleanup(server.database.close)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(server.shutdown)
        self.addCleanup(server.server_close)
        return server

    def connect(self, port: int) -> None:
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({
            "base_url": f"http://127.0.0.1:{port}",
            "token": self.TEST_TOKEN,
        }))

    def hook(self, payload: dict[str, object]) -> None:
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                mock.patch.object(rook_client.RookClient, "start_sender") as start_sender:
            self.assertEqual(rook_client.RookClient.hook("claude"), 0)
        self.spawned = start_sender.called

    def queued(self) -> list[str]:
        path = rook_client.RookPaths.queue_file()
        return path.read_text().splitlines() if path.exists() else []

    def test_a_state_repeated_by_every_tool_call_is_queued_once(self) -> None:
        self.hook(self.payload("SessionStart", cwd=str(self.home)))
        self.hook(self.payload("PreToolUse", tool_name="Bash", tool_input={}))
        self.hook(self.payload("PostToolUse", tool_name="Bash", tool_input={}))
        self.hook(self.payload("PreToolUse", tool_name="Bash", tool_input={}))
        self.assertEqual([json.loads(line)["verb"] for line in self.queued()], ["started", "state"])

    def test_a_subagent_ending_leaves_its_parents_state_on_record(self) -> None:
        self.hook(self.payload("SessionStart", cwd=str(self.home)))
        self.hook(self.payload("PreToolUse", tool_name="Task", tool_input={}))
        self.hook(self.payload("SubagentStop", agent_id="explore-1", agent_type="Explore"))
        self.assertEqual(rook_client.AgentStateMemo.current(SESSION), "working")
        self.hook(self.payload("SessionEnd"))
        self.assertIsNone(rook_client.AgentStateMemo.current(SESSION))

    def test_a_session_first_seen_partway_is_started_with_its_name(self) -> None:
        self.hook(self.payload("UserPromptSubmit"))
        list_events = [json.loads(line) for line in self.queued()]
        self.assertEqual([event["verb"] for event in list_events], ["started", "state"])
        self.assertEqual(list_events[0]["detail"]["name"], "studio")
        self.hook(self.payload("Stop"))
        self.assertEqual([json.loads(line)["verb"] for line in self.queued()][2:], ["state"])

    def test_queued_events_reach_roost(self) -> None:
        server = self.start_server()
        self.connect(server.bound_port())
        self.hook(self.payload("SessionStart", cwd=str(self.home)))
        self.assertTrue(self.spawned)
        self.assertEqual(rook_client.RookClient.flush(), 0)
        agent = server.default_space().resources.get(ResourceRef("agent", SESSION))
        self.assertEqual(agent.name, "studio")
        self.assertEqual(self.queued(), [])

    def test_events_wait_while_roost_is_away_and_go_once_it_is_back(self) -> None:
        self.connect(1)
        self.hook(self.payload("SessionStart", cwd=str(self.home)))
        self.hook(self.payload("UserPromptSubmit"))
        self.assertEqual(rook_client.RookClient.flush(), 1)
        server = self.start_server()
        self.connect(server.bound_port())
        self.assertEqual(rook_client.RookClient.flush(), 0)
        agent = server.default_space().resources.get(ResourceRef("agent", SESSION))
        self.assertEqual(agent.map_attributes["state"], "thinking")



class SessionUploadTest(QueueAndSendTest):
    """`rook-session` sending a transcript to a roost whose body limit it outgrows."""

    TEST_CHUNK_BYTES = 256 * 1024
    TEST_TRANSCRIPT_LINES = 12000

    def upload(self, path_transcript: Path) -> None:
        path_payload = self.home / "payload.json"
        path_payload.write_text(json.dumps({
            "session_id": SESSION,
            "hook_event_name": "Stop",
            "cwd": str(self.home),
            "transcript_path": str(path_transcript),
        }))
        map_env = {
            **os.environ,
            "HOME": str(self.home),
            "ROOK_CHUNK_BYTES": str(self.TEST_CHUNK_BYTES),
        }
        subprocess.run(
            ["sh", str(HOST_ROOT / "bin" / "rook-session"), "run-upload", "claude", str(path_payload)],
            env=map_env,
            check=True,
            timeout=60,
        )

    def test_a_transcript_past_the_body_limit_goes_up_in_chunks(self) -> None:
        server = self.start_server()
        self.connect(server.bound_port())
        path_transcript = self.home / f"{SESSION}.jsonl"
        list_lines = [json.dumps({"type": "user", "n": index, "text": "x" * 200}) for index in range(self.TEST_TRANSCRIPT_LINES)]
        path_transcript.write_text("\n".join(list_lines) + "\n")
        self.assertGreater(path_transcript.stat().st_size, 2 * 1024 * 1024)
        self.upload(path_transcript)
        chunk = server.default_space().store.read_transcript(session_id=SESSION, offset=0, limit=None)
        self.assertEqual(chunk.data, path_transcript.read_bytes())
        with path_transcript.open("a") as handle:
            handle.write(json.dumps({"type": "assistant", "text": "more"}) + "\n")
        self.upload(path_transcript)
        chunk = server.default_space().store.read_transcript(session_id=SESSION, offset=0, limit=None)
        self.assertEqual(chunk.data, path_transcript.read_bytes())


"""A stand-in for curl that logs each request rook-session makes, with its body, and answers it as a roost
holding nothing yet."""
FAKE_CURL = r"""#!/usr/bin/env python3
import json, os, sys
list_args = sys.argv[1:]
body = None
if "--data-binary" in list_args:
    with open(list_args[list_args.index("--data-binary") + 1][1:], encoding="utf-8") as handle:
        body = handle.read()
with open(os.environ["FAKE_CURL_LOG"], "a", encoding="utf-8") as log:
    log.write(json.dumps({"method": list_args[list_args.index("-X") + 1], "url": list_args[-1], "body": body}) + "\n")
with open(list_args[list_args.index("-o") + 1], "w", encoding="utf-8") as response:
    response.write(json.dumps({"cursor": 0}))
sys.stdout.write("200")
"""


class AgySessionUploadTest(RookHomeTest):
    """`rook-session` sending an Antigravity conversation's transcript, found where Antigravity keeps it."""

    def setUp(self) -> None:
        super().setUp()
        (self.home / "stubs" / "curl").write_text(FAKE_CURL)
        (self.home / "stubs" / "curl").chmod(0o755)
        self.requests = self.home / "curl-requests.jsonl"
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": "http://roost", "token": "t"}))
        self.transcript = self.home / ".gemini" / "antigravity-cli" / "brain" / SESSION / ".system_generated" / "logs" / "transcript_full.jsonl"
        self.transcript.parent.mkdir(parents=True)
        self.transcript.write_text(json.dumps({"step_index": 0, "type": "USER_INPUT", "content": "<USER_REQUEST>hi</USER_REQUEST>"}) + "\n")

    def rook_session(self, *list_args: str) -> None:
        map_env = {**os.environ, "FAKE_CURL_LOG": str(self.requests)}
        subprocess.run(["sh", str(HOST_ROOT / "bin" / "rook-session"), *list_args], env=map_env, check=True, timeout=60)

    def sent(self) -> list[dict[str, object]]:
        return [json.loads(line) for line in self.requests.read_text().splitlines()]

    def test_a_stop_sends_the_conversations_transcript_as_agys(self) -> None:
        payload = self.home / "payload.json"
        payload.write_text(json.dumps({
            "conversationId": SESSION,
            "hookEventName": "Stop",
            "cwd": str(self.home),
            "transcriptPath": str(self.transcript),
        }))
        self.rook_session("run-upload", "agy", str(payload))
        [begin, data] = self.sent()
        self.assertEqual(begin["url"], f"http://roost/v1/sessions/{SESSION}/begin")
        map_begin = json.loads(begin["body"])
        self.assertEqual(map_begin["agent"], "agy")
        self.assertEqual(map_begin["transcript_path"], str(self.transcript))
        self.assertEqual(map_begin["account"], {"uuid": None, "email": None, "label": None})
        self.assertEqual(data["url"], f"http://roost/v1/sessions/{SESSION}/data?offset=0")
        self.assertEqual(data["body"], self.transcript.read_text())

    def test_a_payload_without_its_transcript_finds_it_by_the_conversation(self) -> None:
        payload = self.home / "payload.json"
        payload.write_text(json.dumps({"conversationId": SESSION, "hookEventName": "SessionStart"}))
        self.rook_session("run-upload", "agy", str(payload))
        self.assertEqual(json.loads(self.sent()[0]["body"])["transcript_path"], str(self.transcript))

    def test_adopting_pushes_conversations_under_way(self) -> None:
        self.rook_session("adopt", "--quiet")
        self.assertEqual([request["url"] for request in self.sent()][:1], [f"http://roost/v1/sessions/{SESSION}/begin"])
        self.assertEqual(json.loads(self.sent()[0]["body"])["agent"], "agy")


class AgentCommandsTest(QueueAndSendTest):
    """`rook agent` against a roost of the test's own."""

    def setUp(self) -> None:
        super().setUp()
        self.server = self.start_server()
        self.connect(self.server.bound_port())

    def report(self, list_events: list[dict[str, object]]) -> None:
        self.server.default_space().events.record(list_events)

    def run_client(self, list_argv: list[str]) -> str:
        stdout = io.StringIO()
        with mock.patch.object(sys, "stdout", stdout):
            self.assertEqual(rook_client.main(list_argv), 0)
        return stdout.getvalue()

    def start_agent(self, agent_id: str, state: str, at: str, detail: dict[str, object] | None = None) -> None:
        actor = {"kind": "agent", "id": agent_id}
        self.report([
            {"actor": actor, "verb": "started", "at": at, "detail": {"name": f"studio/{agent_id}", "rook_name": "studio", **(detail or {})}},
            {"actor": actor, "verb": "state", "at": at, "detail": {"state": state}},
        ])

    def test_status_lists_those_needing_a_person_first_and_leaves_ended_ones_out(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected"}])
        self.start_agent("busy", "working", "2026-11-16T10:00:00.000+00:00", {"cwd": "/src/payments", "git_branch": "main"})
        self.start_agent("asking", "needs_approval", "2026-11-16T09:00:00.000+00:00")
        self.start_agent("gone", "ended", "2026-11-16T11:00:00.000+00:00")
        self.start_agent("busy~helper", "working", "2026-11-16T10:30:00.000+00:00", {"parent": "busy"})
        list_rows = json.loads(self.run_client(["agent", "status", "--json"]))
        self.assertEqual([row["id"] for row in list_rows], ["asking", "busy"])
        self.assertTrue(list_rows[0]["needs_person"])
        self.assertEqual(list_rows[1]["project"], "payments")
        self.assertEqual(list_rows[1]["subagents"], 1)
        self.assertTrue(list_rows[1]["rook_online"])
        list_all = json.loads(self.run_client(["agent", "status", "--all", "--json"]))
        self.assertIn("gone", [row["id"] for row in list_all])
        self.server.default_space().roster.dismiss("busy", True)
        self.assertEqual([row["id"] for row in json.loads(self.run_client(["agent", "status", "--json"]))], ["asking"])
        map_all = {row["id"]: row for row in json.loads(self.run_client(["agent", "status", "--all", "--json"]))}
        self.assertEqual(map_all["busy"]["state"], "dismissed")

    def test_runa_gdb_carries_a_command_to_the_rook_and_shows_what_it_answers(self) -> None:
        self.start_agent("debugged", "idle", "2026-11-23T01:00:00.000+00:00")
        self.report([{"actor": {"kind": "agent", "id": "debugged"}, "verb": "caw", "detail": {"cookbook": "pb", "mode": "debug", "kind": "paused", "line": 3}}])

        def answer_as_the_rook() -> None:
            for _ in range(100):
                list_open = self.server.default_space().deliveries.open_for_rook("studio")
                if list_open:
                    self.server.default_space().deliveries.report("studio", list_open[0].id, "delivered", "ran inspect", None, {"state": {
                        "cookbook": "pb",
                        "mode": "debug",
                        "status": "paused",
                        "frames": [{"kind": "call", "label": "task t", "line": 3, "scope": {"n": "1"}}],
                        "pending": None,
                        "breakpoints": [3],
                        "trace": [{"seq": 4, "line": 2, "kind": "answered", "question": "Ready?", "answer": True, "why": "tests pass"}],
                    }})
                    return
                time.sleep(0.05)

        thread = threading.Thread(target=answer_as_the_rook)
        thread.start()
        with mock.patch.object(rook_client.GdbCommands, "GDB_POLL_SECONDS", 0.05):
            output = self.run_client(["gdb", "inspect", "debugged", "--as-agent", "raven"])
        thread.join(5)
        self.assertIn("paused", output)
        self.assertIn("n = \"1\"", output)
        self.assertIn("breakpoints: 3", output)
        self.assertIn("answered: Ready? -> true because tests pass", output)

    def test_tail_reads_only_the_end_of_a_long_transcript(self) -> None:
        self.server.default_space().store.begin(SessionMeta.from_request(session_id="agent-helper", map_body={"agent": "claude"}))
        list_lines = [
            json.dumps({"type": "user", "message": {"role": "user", "content": f"step {index}"}})
            for index in range(5000)
        ]
        self.server.default_space().store.append("agent-helper", 0, ("\n".join(list_lines) + "\n").encode(), do_reset=False)
        with mock.patch.object(rook_client.AgentCommands, "AGENT_TAIL_BYTES", 2000):
            output = self.run_client(["agent", "tail", "busy~helper", "--steps", "3"])
        self.assertEqual(output.splitlines(), ["[user] step 4997", "[user] step 4998", "[user] step 4999"])


    def test_a_proposal_names_the_agent_and_sends_nothing(self) -> None:
        self.start_agent("busy", "working", "2026-11-16T10:00:00.000+00:00", {"title": "Payments"})
        output = self.run_client(["propose", "message", "busy", "run", "the", "tests"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual(proposal["agent_title"], "Payments")
        self.assertEqual(proposal["text"], "run the tests")
        self.assertTrue(proposal["id"].startswith("p-"))
        self.assertEqual(self.server.default_space().deliveries.list_recent(agent_id="busy", limit=10), [])

    def test_an_approval_is_proposed_only_while_the_agent_waits_on_one(self) -> None:
        self.start_agent("busy", "working", "2026-11-16T10:00:00.000+00:00")
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "approve", "busy", "--choice", "once"]), 1)
        self.assertIn("not waiting for an approval", stderr.getvalue())
        self.start_agent("asking", "needs_approval", "2026-11-16T10:00:00.000+00:00")
        proposal = json.loads(self.run_client(["propose", "approve", "asking", "--choice", "deny"]).splitlines()[0])["proposal"]
        self.assertEqual((proposal["action"], proposal["choice"]), ("approve", "deny"))

    def test_a_new_session_is_proposed_on_an_online_rook(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected"}])
        output = self.run_client(["propose", "spawn", "studio", "--cwd", "/src/api", "fix", "the", "flaky", "test"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual(proposal["rook"], "studio")
        self.assertEqual(proposal["cwd"], "/src/api")
        self.assertEqual(proposal["text"], "fix the flaky test")
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "disconnected"}])
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "studio", "--cwd", "/src/api"]), 1)
        self.assertIn("offline", stderr.getvalue())

    def test_a_new_session_is_proposed_with_values_for_its_cookbooks_start_task(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected"}])
        output = self.run_client(["propose", "spawn", "studio", "--cwd", "/src", "--cookbook", "release", "--skill", "lint", "--arg", "version=2.4"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual((proposal["cookbook"], proposal["skills"], proposal["args"]), ("release", ["lint"], {"version": "2.4"}))
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "studio", "--cwd", "/src", "--arg", "version=2.4"]), 1)
        self.assertIn("--cookbook", stderr.getvalue())

    def test_a_new_session_is_proposed_as_an_account_the_rook_reports(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected", "detail": {"accounts": [
            {"harness": "claude", "account": "~/.claude-work", "email": "", "installed": True, "logged_in": True},
        ]}}])
        output = self.run_client(["propose", "spawn", "studio", "--cwd", "/src", "--account", "~/.claude-work", "--model", "opus"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual((proposal["account"], proposal["model"]), ("~/.claude-work", "opus"))
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "studio", "--cwd", "/src", "--account", "~/.claude-home"]), 1)
        self.assertIn("no claude account", stderr.getvalue())
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "studio", "--cwd", "/src", "--debug"]), 1)
        self.assertIn("--cookbook", stderr.getvalue())

    def test_a_cookbook_is_proposed_for_a_running_agent_and_sent_directly_by_a_person(self) -> None:
        self.start_agent("busy", "working", "2026-11-16T10:00:00.000+00:00", {"title": "Payments"})
        output = self.run_client(["propose", "cookbook", "busy", "review", "review", "the", "diff"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual((proposal["action"], proposal["cookbook"], proposal["text"]), ("cookbook", "review", "review the diff"))
        self.assertEqual(self.server.default_space().deliveries.list_recent(agent_id="busy", limit=10), [])
        self.run_client(["cookbook", "busy", "review", "--as-person"])
        list_sent = self.server.default_space().deliveries.list_recent(agent_id="busy", limit=10)
        self.assertEqual([(delivery.kind, delivery.map_options) for delivery in list_sent], [("cookbook", {"cookbook": "review"})])

    def test_an_edit_to_a_cookbook_is_proposed_only_when_the_program_still_parses(self) -> None:
        source = 'from runa import Do, Rule, Start\n\nRule("be brief")\n\ndef go():\n    Do("Go.")\n\nStart(go)\n'
        self.server.default_space().catalog.create("cookbook", {"id": "review", "name": "Review", "source": source})
        output = self.run_client([
            "propose", "edit-cookbook", "review", "--lines", "6",
            "--text", '    Do("Read the diff.")\n    Do("Go.")', "--summary", "read first",
        ])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual((proposal["action"], proposal["cookbook"], proposal["agent_title"], proposal["text"]), ("edit_cookbook", "review", "Review", "read first"))
        self.assertEqual(proposal["payload"], {
            "start_line": 6,
            "end_line": 6,
            "original": '    Do("Go.")\n',
            "replacement": '    Do("Read the diff.")\n    Do("Go.")\n',
        })
        self.assertEqual(self.server.default_space().cookbooks.get("review").source, source)
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "edit-cookbook", "review", "--lines", "6", "--text", "    Do(dance"]), 1)
            self.assertEqual(rook_client.main(["propose", "edit-cookbook", "review", "--lines", "8-12", "--text", "x"]), 1)
        self.assertIn("would not parse", stderr.getvalue())
        self.assertIn("lines 1 to 8", stderr.getvalue())

    def test_a_proposal_is_kept_for_rollrook_however_its_output_is_passed_on(self) -> None:
        self.start_agent("busy", "working", "2026-11-16T10:00:00.000+00:00", {"title": "Payments"})
        kept = self.home / "proposals.jsonl"
        with mock.patch.dict(os.environ, {"ROOK_PROPOSALS_FILE": str(kept)}):
            self.run_client(["propose", "message", "busy", "run", "the", "tests", "--as-agent", "raven-1"])
        list_kept = [json.loads(line)["proposal"] for line in kept.read_text().splitlines()]
        self.assertEqual([(proposal["action"], proposal["text"]) for proposal in list_kept], [("message", "run the tests")])

    def test_a_new_session_on_a_machine_named_by_its_host_name_goes_to_its_rook(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "alibaba-b300-0"}, "verb": "connected", "detail": {"machine": {"hostname": "netpreme-0"}}}])
        output = self.run_client(["propose", "spawn", "netpreme-0", "--cwd", "/src/api", "go"])
        self.assertEqual(json.loads(output.splitlines()[0])["proposal"]["rook"], "alibaba-b300-0")
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "nowhere", "--cwd", "/src/api"]), 1)
        self.assertIn("no rook nowhere", stderr.getvalue())

    def test_rook_is_proposed_for_a_host_without_one_online(self) -> None:
        (self.home / "config" / "rook" / "hosts.json").write_text(json.dumps({
            "hosts": [
                {"alias": "hacc", "address": "xacchead", "rook": None, "online": False, "workdirs": []},
                {"alias": "b300", "address": "47.0.0.1", "rook": "alibaba-b300-0", "online": True, "workdirs": []},
            ],
        }))
        proposal = json.loads(self.run_client(["propose", "install-rook", "hacc"]).splitlines()[0])["proposal"]
        self.assertEqual((proposal["action"], proposal["host"], proposal["rook"]), ("install_rook", "hacc", "hacc"))
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "install-rook", "b300"]), 1)
            self.assertEqual(rook_client.main(["propose", "install-rook", "hacc", "--name", "bad name"]), 1)
        self.assertIn("already", stderr.getvalue())

    def test_a_parent_workdir_is_proposed_for_a_host_rollrook_knows(self) -> None:
        (self.home / "config" / "rook" / "hosts.json").write_text(json.dumps({
            "hosts": [{"alias": "b300", "address": "47.0.0.1", "rook": "alibaba-b300-0", "online": True, "workdirs": []}],
        }))
        output = self.run_client(["propose", "workdir", "alibaba-b300-0", "/mnt/projects/", "--parent"])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual(
            (proposal["action"], proposal["host"], proposal["cwd"], proposal["is_parent"]),
            ("add_workdir", "b300", "/mnt/projects/", True),
        )
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "workdir", "elsewhere", "/x"]), 1)
        self.assertIn("no host elsewhere", stderr.getvalue())

    def test_an_ended_agent_takes_no_proposal(self) -> None:
        self.start_agent("gone", "ended", "2026-11-16T10:00:00.000+00:00")
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "message", "gone", "hello"]), 1)
        self.assertIn("has ended", stderr.getvalue())



FAKE_RUNA_RT = r"""#!/usr/bin/env python3
import json, os, sys
with open(os.environ["FAKE_RUNA_RT_LOG"], "a") as log:
    log.write(json.dumps({"argv": sys.argv[1:], "stdin": sys.stdin.read(), "prompt_env": os.environ.get("RUNA_RT_PROMPT")}) + "\n")
if sys.argv[1:3] == ["run", "start"] and os.environ.get("FAKE_RUNA_RT_REFUSE"):
    sys.stderr.write("runa-rt: " + os.environ["FAKE_RUNA_RT_REFUSE"] + "\n")
    sys.exit(1)
elif sys.argv[1:3] == ["run", "start"]:
    print(json.dumps({"run": "r1", "session": sys.argv[sys.argv.index("--session") + 1]}))
elif sys.argv[1:3] == ["run", "params"]:
    print(json.dumps({"task": "release", "params": ["version", "notes", "count"], "parameters": [
        {"name": "version", "type": "str", "default": None}, {"name": "notes", "type": None, "default": None},
        {"name": "count", "type": "int", "default": "1"}]}))
elif sys.argv[1:4] == ["hook", "agy", "Stop"]:
    print(json.dumps({"decision": "continue", "reason": "[cookbook pb, line 2] Step one."}))
elif sys.argv[1:4] == ["hook", "agy", "UserPromptSubmit"]:
    print(json.dumps({"injectSteps": [{"systemMessage": {"systemMessage": "Standing rules of cookbook pb:\n- be brief"}}]}))
elif sys.argv[1] == "hook" and sys.argv[3] == "Stop":
    print(json.dumps({"decision": "block", "reason": "[cookbook pb, line 2] Step one.", "systemMessage": "cookbook warning: w"}))
elif sys.argv[1] == "hook" and sys.argv[3] == "SubagentStop":
    print(json.dumps({"decision": "block", "reason": "[cookbook pb, line 5] Job step."}))
elif sys.argv[1] == "hook" and sys.argv[3] == "UserPromptSubmit":
    print(json.dumps({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": "Standing rules of cookbook pb:\n- be brief"}}))
elif sys.argv[1] == "debug-request":
    request = json.loads(sys.argv[sys.argv.index("--json") + 1])
    if request["command"] == "bogus":
        sys.stderr.write("runa-rt: no such request: bogus\n")
        sys.exit(1)
    if request["command"] == "agentAsk":
        import time
        while not os.path.exists(os.environ["FAKE_RUNA_RT_ASK_RELEASE"]):
            time.sleep(0.01)
        if request["arguments"].get("question") == "crash":
            sys.stderr.write("runa-rt: the store failed\n")
            sys.exit(1)
        print(json.dumps({"response": {"seq": 1, "type": "response", "request_seq": request["seq"], "success": True,
            "command": "agentAsk", "body": {"answer": "I was never told.", "fork": "fork-1", "harness": "claude"}},
            "events": []}))
        sys.exit(0)
    thread = request.get("arguments", {}).get("threadId", 1)
    print(json.dumps({"response": {"seq": 1, "type": "response", "request_seq": request["seq"], "success": True,
        "command": request["command"], "body": {"instruction": {"text": f"Step for {thread}.", "threadId": thread, "job": None}}},
        "events": [{"type": "event", "event": "continued", "body": {"threadId": thread}}]}))
elif sys.argv[1] == "debug":
    print(json.dumps({"state": {"cookbook": "pb", "threads": []}, "instruction": "Go on."}))
elif sys.argv[1] == "due":
    due_file = os.environ.get("FAKE_RUNA_RT_DUE", "")
    print(open(due_file).read() if due_file and os.path.exists(due_file) else "[]")
elif sys.argv[1] == "wake-missed":
    print(json.dumps({"run": sys.argv[sys.argv.index("--run") + 1]}))
"""


class FakeRunaRtTest(RookHomeTest):
    """rook-client against a stand-in runa-rt that logs how it was called and answers as runa-rt does."""

    def setUp(self) -> None:
        super().setUp()
        binary = self.home / "runa-rt"
        binary.write_text(FAKE_RUNA_RT)
        binary.chmod(0o755)
        self.calls = self.home / "runa-rt-calls.jsonl"
        patcher = mock.patch.dict(os.environ, {"RUNA_RT_BIN": str(binary), "FAKE_RUNA_RT_LOG": str(self.calls)})
        patcher.start()
        self.addCleanup(patcher.stop)
        for name in ("RUNA_RT_MODE", "ROOK_CAW_MODE"):
            os.environ.pop(name, None)

    def list_calls(self) -> list[dict[str, object]]:
        if not self.calls.exists():
            return []
        return [json.loads(line) for line in self.calls.read_text().splitlines()]


class CookbookRunTest(FakeRunaRtTest):
    """The session's hooks going to the runa-rt run its pane's cookbook drives."""

    def setUp(self) -> None:
        super().setUp()
        with mock.patch.dict(os.environ, {"TMUX": "/tmp/t.sock,1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", str(self.home))
        rook_client.AgentStateMemo.is_new(SESSION, "idle")
        self.write_cookbook("pb")
        self.pane_cookbook = "pb"
        patcher = mock.patch.object(
            rook_client.CookbookRun,
            "cookbook_of_pane",
            side_effect=lambda socket, pane: self.pane_cookbook,
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        self.pane_args = ""
        patcher = mock.patch.object(
            rook_client.CookbookRun,
            "args_of_pane",
            side_effect=lambda socket, pane: self.pane_args,
        )
        patcher.start()
        self.addCleanup(patcher.stop)

    def write_cookbook(self, cookbook_id: str) -> None:
        resolved = rook_client.CookbookRun.cookbooks_dir() / f"{cookbook_id}.json"
        resolved.parent.mkdir(parents=True, exist_ok=True)
        resolved.write_text(json.dumps({"id": cookbook_id, "source": "...", "runa_bin": {"format": "runa-bin", "id": cookbook_id}}))

    def hook(self, map_payload: dict[str, object]) -> str:
        stdout = io.StringIO()
        payload = {"session_id": SESSION, "cwd": str(self.home), **map_payload}
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                mock.patch.object(sys, "stdout", stdout), \
                mock.patch.object(rook_client.RookClient, "start_sender"):
            self.assertEqual(rook_client.RookClient.hook("claude"), 0)
        return stdout.getvalue()

    def test_a_run_starts_once_and_takes_every_hook(self) -> None:
        output = json.loads(self.hook({"hook_event_name": "UserPromptSubmit", "prompt": "go"}))
        self.assertIn("- be brief", output["hookSpecificOutput"]["additionalContext"])
        output = json.loads(self.hook({"hook_event_name": "Stop"}))
        self.assertEqual(output["decision"], "block")
        self.assertIn("Step one.", output["reason"])
        self.assertEqual(output["systemMessage"], "cookbook warning: w")
        list_calls = self.list_calls()
        self.assertEqual([call["argv"][:2] for call in list_calls], [["run", "start"], ["hook", "claude"], ["hook", "claude"]])
        start = list_calls[0]["argv"]
        self.assertEqual(start[start.index("--mode") + 1], "use")
        self.assertEqual(start[start.index("--cookbook") + 1], "pb")
        program = Path(start[start.index("--program") + 1])
        self.assertEqual(json.loads(program.read_text()), {"format": "runa-bin", "id": "pb"})
        self.assertEqual(json.loads(list_calls[2]["stdin"])["hook_event_name"], "Stop")

    def test_an_agy_session_takes_the_runs_rules_and_steps_as_antigravity_does(self) -> None:
        def agy_hook(map_payload: dict[str, object]) -> str:
            stdout = io.StringIO()
            payload = {"conversationId": SESSION, "cwd": str(self.home), **map_payload}
            with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                    mock.patch.object(sys, "stdout", stdout), \
                    mock.patch.object(rook_client.RookClient, "start_sender"):
                self.assertEqual(rook_client.RookClient.hook("agy"), 0)
            return stdout.getvalue()
        output = json.loads(agy_hook({"hookEventName": "PreInvocation", "invocationNum": 0, "lastUserInput": "go"}))
        self.assertIn("- be brief", output["injectSteps"][0]["systemMessage"]["systemMessage"])
        rook_client.Mailbox.put(SESSION, "d-1", "the api is up")
        output = json.loads(agy_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}))
        self.assertEqual(output["decision"], "continue")
        self.assertIn("the api is up", output["reason"])
        self.assertIn("Step one.", output["reason"])
        list_calls = self.list_calls()
        self.assertEqual([call["argv"][:3] for call in list_calls], [["run", "start", "--program"], ["hook", "agy", "UserPromptSubmit"], ["hook", "agy", "Stop"]])
        start = list_calls[0]["argv"]
        self.assertEqual(start[start.index("--harness") + 1], "agy")
        self.assertEqual(json.loads(list_calls[1]["stdin"])["prompt"], "go")

    def test_an_agy_subagent_goes_to_its_parents_run_and_starts_none_of_its_own(self) -> None:
        subagent = "67537f5e-2e4e-4468-b150-f1035a115d36"
        transcript = self.home / "sub" / "transcript_full.jsonl"

        def sub_hook(map_payload: dict[str, object]) -> str:
            stdout = io.StringIO()
            payload = {"conversationId": subagent, "cwd": str(self.home), "lastUserInput": "",
                       "transcriptPath": str(transcript), **map_payload}
            with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                    mock.patch.object(sys, "stdout", stdout), \
                    mock.patch.object(rook_client.RookClient, "start_sender"):
                self.assertEqual(rook_client.RookClient.hook("agy"), 0)
            return stdout.getvalue()
        self.assertEqual(sub_hook({"hookEventName": "SessionStart"}), "")
        self.assertEqual(sub_hook({"hookEventName": "PreInvocation", "invocationNum": 0}), "")
        self.assertEqual(self.list_calls(), [])
        transcript.parent.mkdir(parents=True)
        message = (
            "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-02T05:48:56Z sender=" + SESSION
            + " priority=MESSAGE_PRIORITY_HIGH content=[rook job j1 of cookbook pb] You carry out task ship.check\n"
        )
        transcript.write_text(json.dumps({"step_index": 0, "type": "SYSTEM_MESSAGE", "content": message}) + "\n")
        self.assertEqual(rook_client.AgyHook.subagent_parent(rook_client.AgyHook.claude_shaped(
            {"transcriptPath": str(transcript)})), SESSION)
        self.assertEqual(sub_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}), "")
        self.hook({"hook_event_name": "Stop"})
        output = json.loads(sub_hook({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL"}))
        self.assertEqual(output["decision"], "continue")
        self.assertIn("Step one.", output["reason"])
        list_calls = self.list_calls()
        self.assertEqual([call["argv"][:3] for call in list_calls], [["run", "start", "--program"], ["hook", "claude", "Stop"], ["hook", "agy", "Stop"]])
        self.assertEqual(json.loads(list_calls[2]["stdin"])["session_id"], subagent)

    def test_a_codex_subagent_turn_end_goes_to_the_run_and_its_step_keeps_it_going(self) -> None:
        stdout = io.StringIO()
        payload = {"session_id": SESSION, "cwd": str(self.home), "hook_event_name": "SubagentStop",
                   "agent_id": "01a2354a", "agent_type": "default", "last_assistant_message": "ready"}
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                mock.patch.object(sys, "stdout", stdout), \
                mock.patch.object(rook_client.RookClient, "start_sender"):
            self.assertEqual(rook_client.RookClient.hook("codex"), 0)
        output = json.loads(stdout.getvalue())
        self.assertEqual(output, {"decision": "block", "reason": "[cookbook pb, line 5] Job step."})
        self.assertEqual([call["argv"][:3] for call in self.list_calls()][-1], ["hook", "codex", "SubagentStop"])

    def test_the_held_messages_and_the_step_go_in_one_reason(self) -> None:
        rook_client.Mailbox.put(SESSION, "d-1", "the api is up")
        output = json.loads(self.hook({"hook_event_name": "Stop"}))
        self.assertIn("the api is up", output["reason"])
        self.assertIn("Step one.", output["reason"])

    def test_a_new_cookbook_in_the_pane_starts_a_new_run_in_the_same_mode(self) -> None:
        with mock.patch.dict(os.environ, {"RUNA_RT_MODE": "debug"}):
            self.hook({"hook_event_name": "Stop"})
        self.write_cookbook("other")
        self.pane_cookbook = "other"
        self.hook({"hook_event_name": "Stop"})
        list_starts = [call["argv"] for call in self.list_calls() if call["argv"][:2] == ["run", "start"]]
        self.assertEqual(len(list_starts), 2)
        self.assertEqual([start[start.index("--mode") + 1] for start in list_starts], ["debug", "debug"])
        self.assertEqual(list_starts[1][list_starts[1].index("--cookbook") + 1], "other")

    def test_the_launch_s_prompt_goes_to_the_session_s_first_run_alone(self) -> None:
        with mock.patch.dict(os.environ, {"RUNA_RT_PROMPT": "fix issue 42"}):
            self.hook({"hook_event_name": "SessionStart", "source": "startup"})
            self.write_cookbook("other")
            self.pane_cookbook = "other"
            self.hook({"hook_event_name": "UserPromptSubmit", "prompt": "now the docs"})
        list_starts = [call for call in self.list_calls() if call["argv"][:2] == ["run", "start"]]
        self.assertEqual([start["prompt_env"] for start in list_starts], ["fix issue 42", None])
        self.assertEqual(os.environ.get("RUNA_RT_PROMPT"), None)

    def test_a_pane_without_a_cookbook_or_a_program_drives_no_run(self) -> None:
        self.pane_cookbook = ""
        self.assertEqual(self.hook({"hook_event_name": "Stop"}), "")
        self.pane_cookbook = "missing"
        self.assertEqual(self.hook({"hook_event_name": "Stop"}), "")
        self.assertEqual(self.list_calls(), [])

    def test_a_run_starts_with_the_values_the_picker_kept_on_the_pane(self) -> None:
        self.hook({"hook_event_name": "Stop"})
        [start] = [call["argv"] for call in self.list_calls() if call["argv"][:2] == ["run", "start"]]
        self.assertNotIn("--args", start)
        self.write_cookbook("other")
        self.pane_cookbook = "other"
        self.pane_args = json.dumps({"version": "2.4"})
        self.hook({"hook_event_name": "Stop"})
        start = [call["argv"] for call in self.list_calls() if call["argv"][:2] == ["run", "start"]][-1]
        self.assertEqual(json.loads(start[start.index("--args") + 1]), {"version": "2.4"})

    def test_a_run_that_will_not_start_is_shown_to_the_user_as_a_turn_starts(self) -> None:
        with mock.patch.dict(os.environ, {"FAKE_RUNA_RT_REFUSE": "task release takes version; give it a value"}):
            self.assertEqual(self.hook({"hook_event_name": "Stop"}), "")
            output = json.loads(self.hook({"hook_event_name": "UserPromptSubmit", "prompt": "go"}))
        self.assertIn("task release takes version; give it a value", output["systemMessage"])
        self.assertIn("Pick the cookbook again", output["systemMessage"])
        self.assertIsNone(rook_client.CookbookRun.noted(SESSION))

    def test_the_picker_asks_a_line_for_each_start_parameter(self) -> None:
        stderr = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO("2.4\nit's done\n\n")), mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.CookbookRun.ask_arguments("pb"), {"version": "2.4", "notes": "it's done"})
        self.assertIn("version (str): ", stderr.getvalue())
        self.assertIn("notes: ", stderr.getvalue())
        self.assertIn("count (int, empty for 1): ", stderr.getvalue())
        with mock.patch.object(sys, "stdin", io.StringIO("2.4\n\n3\n")), mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.CookbookRun.ask_arguments("pb"), {"version": "2.4", "notes": "", "count": "3"})
        with mock.patch.object(sys, "stdin", io.StringIO("2.4\n")), mock.patch.object(sys, "stderr", stderr):
            with self.assertRaises(rook_client.RookClientError):
                rook_client.CookbookRun.ask_arguments("pb")
        self.assertEqual(rook_client.CookbookRun.ask_arguments("missing"), {})

    def test_arg_specs_give_text_values_by_name(self) -> None:
        self.assertEqual(
            rook_client.RookRuntime.arguments_of(["version=2.4", "notes=a=b", "empty="]),
            {"version": "2.4", "notes": "a=b", "empty": ""},
        )
        for spec in ("version", "=2.4"):
            with self.assertRaises(rook_client.RookClientError):
                rook_client.RookRuntime.arguments_of([spec])

    def test_gdb_start_carries_the_start_values_in_the_spawn(self) -> None:
        connection = mock.Mock()
        connection.request.return_value = {"id": "d-1"}
        with mock.patch.object(rook_client.Connection, "load", return_value=connection), \
                mock.patch.object(sys, "stdout", io.StringIO()):
            self.assertEqual(rook_client.main([
                "gdb", "start", "release", "--rook", "studio", "--cwd", "/src", "--arg", "version=2.4", "--arg", "notes=x",
            ]), 0)
        _, _, map_body = connection.request.call_args.args
        self.assertEqual(map_body["options"]["args"], {"version": "2.4", "notes": "x"})
        self.assertTrue(map_body["options"]["debug"])

    def test_the_old_debug_variable_still_starts_a_run_under_the_debugger(self) -> None:
        with mock.patch.dict(os.environ, {"ROOK_CAW_MODE": "debug"}):
            self.assertEqual(rook_client.RookRuntime.mode_here(), "debug")
        self.assertEqual(rook_client.RookRuntime.mode_here(), "use")

if __name__ == "__main__":
    unittest.main()


class TeamCommandsTest(QueueAndSendTest):
    """Teams as an agent sees them through rook: told at its start, told of changes, and messaging them."""

    report = AgentCommandsTest.report
    run_client = AgentCommandsTest.run_client
    start_agent = AgentCommandsTest.start_agent

    def setUp(self) -> None:
        super().setUp()
        self.server = self.start_server()
        self.connect(self.server.bound_port())
        for agent_id in ("a", "b", "c"):
            self.start_agent(agent_id, "idle", "2026-11-17T10:00:00.000+00:00", {"title": f"agent {agent_id}"})
        self.server.default_space().catalog.create("team", {"id": "api", "name": "API", "attributes": {"goal": "ship v2"}})
        self.server.default_space().roster.join("api", "a", "server", None)
        self.server.default_space().roster.join("api", "b", "tests", None)
        patcher = mock.patch.object(rook_client.AgentPane, "session_here", return_value="a")
        patcher.start()
        self.addCleanup(patcher.stop)

    def hook_output(self, payload: dict[str, object], harness: str = "claude") -> dict[str, object] | None:
        stdout = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps(payload))), \
                mock.patch.object(sys, "stdout", stdout), \
                mock.patch.object(rook_client.RookClient, "start_sender"):
            self.assertEqual(rook_client.RookClient.hook(harness), 0)
        return json.loads(stdout.getvalue()) if stdout.getvalue() else None

    def test_a_starting_agy_session_is_told_its_teams_as_a_system_message(self) -> None:
        output = self.hook_output({"conversationId": "a", "hookEventName": "SessionStart"}, harness="agy")
        [step] = output["injectSteps"]
        self.assertIn("Team API (id api), goal: ship v2", step["systemMessage"]["systemMessage"])
        self.assertIsNone(self.hook_output({"conversationId": "a", "hookEventName": "PreInvocation", "invocationNum": 0}, harness="agy"))

    def test_a_starting_codex_session_is_told_its_teams_too(self) -> None:
        output = self.hook_output({"session_id": "a", "hook_event_name": "SessionStart"}, harness="codex")
        self.assertIn("Team API (id api), goal: ship v2", output["hookSpecificOutput"]["additionalContext"])

    def test_a_starting_session_is_told_its_teams_and_teammates(self) -> None:
        output = self.hook_output({"session_id": "a", "hook_event_name": "SessionStart"})
        context = output["hookSpecificOutput"]["additionalContext"]
        self.assertIn("Team API (id api), goal: ship v2", context)
        self.assertIn("- you, agent a", context)
        self.assertIn("duty here: tests", context)
        self.assertIn("rook team send", context)

    def test_a_teammate_is_placed_by_its_rook_with_its_machine_beside(self) -> None:
        self.start_agent("b", "idle", "2026-11-17T10:00:00.000+00:00", {"title": "agent b", "machine": {"hostname": "netpreme-0"}})
        output = self.run_client(["team", "roster", "api"])
        self.assertIn("on rook studio (host netpreme-0)", output)

    def test_a_session_in_no_team_is_told_nothing(self) -> None:
        self.assertIsNone(self.hook_output({"session_id": "c", "hook_event_name": "SessionStart"}))

    def test_a_launched_session_joins_its_teams_before_it_is_told_them(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected"}])
        self.server.default_space().link.spawn_on_rook(
            ResourceRef("person", "user"),
            "studio",
            "",
            {"cwd": "/src", "launch": "l-new", "teams": [{"team": "api", "duty": "docs"}]},
        )
        with mock.patch.dict(os.environ, {"ROOK_LAUNCH": "l-new"}):
            output = self.hook_output({"session_id": "d", "hook_event_name": "SessionStart"})
        self.assertIn("- you, agent d", output["hookSpecificOutput"]["additionalContext"])
        self.assertEqual(self.server.default_space().roster.members_of(self.server.default_space().roster.teams()[0])["d"]["duty"], "docs")

    def test_a_prompt_is_told_what_changed_in_its_teams(self) -> None:
        self.hook_output({"session_id": "a", "hook_event_name": "SessionStart"})
        self.server.default_space().roster.join("api", "c", "docs", None)
        self.server.default_space().roster.leave("api", "b", None)
        with mock.patch.object(rook_client.TeamBriefing, "BRIEFING_CHECK_SECONDS", 0):
            output = self.hook_output({"session_id": "a", "hook_event_name": "UserPromptSubmit"})
            context = output["hookSpecificOutput"]["additionalContext"]
            self.assertIn("agent c joined as: docs", context)
            self.assertIn("agent b left", context)
            self.assertIsNone(self.hook_output({"session_id": "a", "hook_event_name": "UserPromptSubmit"}))

    def test_a_prompt_is_told_of_a_team_it_joined_after_it_started(self) -> None:
        self.assertIsNone(self.hook_output({"session_id": "c", "hook_event_name": "SessionStart"}))
        self.server.default_space().roster.join("api", "c", "docs", None)
        with mock.patch.object(rook_client.TeamBriefing, "BRIEFING_CHECK_SECONDS", 0):
            output = self.hook_output({"session_id": "c", "hook_event_name": "UserPromptSubmit"})
        self.assertIn("You joined team API (api) as: docs.", output["hookSpecificOutput"]["additionalContext"])

    def test_an_answer_and_a_team_message_carry_their_thread(self) -> None:
        first = self.run_client(["message", "b", "does", "the", "schema", "hold?"]).split()
        thread = first[first.index("thread") + 1]
        self.run_client(["message", "b", "--thread", thread, "--no-reply", "never", "mind"])
        list_sent = self.server.default_space().deliveries.list_recent(agent_id="b", limit=10)
        self.assertEqual({delivery.map_options["thread"] for delivery in list_sent}, {thread})
        self.assertTrue(list_sent[0].map_options["no_reply"])
        self.run_client(["team", "send", "api", "v2", "is", "tagged"])
        self.assertEqual(self.server.default_space().deliveries.list_recent(agent_id="b", limit=10)[0].map_options["team"], "api")
        inbox = self.run_client(["inbox"])
        self.assertIn("to b", inbox)
        self.assertIn("v2 is tagged", inbox)

    def test_raven_in_a_team_is_named_for_what_it_is(self) -> None:
        self.start_agent("raven", "idle", "2026-11-17T10:00:00.000+00:00", {"title": "Release check", "rook_name": "rollrook"})
        self.server.default_space().roster.join("api", "raven", "directs the release", None)
        output = self.hook_output({"session_id": "a", "hook_event_name": "SessionStart"})
        context = output["hookSpecificOutput"]["additionalContext"]
        self.assertIn('agent raven "Release check" is Raven, the user\'s assistant in RollRook', context)
        self.assertIn("duty here: directs the release", context)

    def test_raven_messages_its_teammates_as_itself(self) -> None:
        self.start_agent("raven", "idle", "2026-11-17T10:00:00.000+00:00", {"title": "Release check", "rook_name": "rollrook"})
        self.server.default_space().roster.join("api", "raven", "directs the release", None)
        with mock.patch.object(rook_client.AgentPane, "session_here", return_value="raven"):
            self.run_client(["message", "a", "is", "v2", "tagged?"])
        [delivery] = self.server.default_space().deliveries.list_recent(agent_id="a", limit=1)
        self.assertEqual(delivery.sender, ResourceRef("agent", "raven"))
        self.assertEqual(delivery.map_options["sender_rook"], "rollrook")

    def test_raven_interrupts_a_teammate_with_a_message_and_an_agent_cannot(self) -> None:
        self.start_agent("raven", "idle", "2026-11-17T10:00:00.000+00:00", {"title": "Release check", "rook_name": "rollrook"})
        self.server.default_space().roster.join("api", "raven", "directs the release", None)
        with mock.patch.object(rook_client.AgentPane, "session_here", return_value="raven"):
            self.run_client(["message", "a", "--interrupt", "stop,", "the", "schema", "changed"])
            self.run_client(["team", "send", "api", "--interrupt", "hold", "the", "release"])
        self.assertTrue(all(
            delivery.map_options["interrupt"]
            for delivery in self.server.default_space().deliveries.list_recent(agent_id="a", limit=2)
        ))
        with mock.patch.object(sys, "stderr", io.StringIO()):
            self.assertEqual(rook_client.main(["message", "b", "--as-agent", "a", "--interrupt", "stop"]), 1)

    def test_role_and_focus_go_on_the_agents_card(self) -> None:
        self.run_client(["me", "role", "API", "owner"])
        self.run_client(["me", "focus", "auth", "tokens"])
        map_attributes = self.server.default_space().resources.get(ResourceRef("agent", "a")).map_attributes
        self.assertEqual((map_attributes["role"], map_attributes["focus"]), ("API owner", "auth tokens"))
        self.assertEqual((map_attributes["role_source"], map_attributes["focus_source"]), ("agent", "agent"))
        self.assertIn("role: API owner", self.run_client(["me"]))
        self.assertIn("now: auth tokens", self.run_client(["team", "roster", "api"]))

    def test_a_new_session_is_proposed_with_its_teams_and_role(self) -> None:
        self.report([{"actor": {"kind": "rook", "id": "studio"}, "verb": "connected"}])
        output = self.run_client([
            "propose", "spawn", "studio", "--cwd", "/src/api", "--role", "load tester", "--team", "api:benchmarks",
        ])
        proposal = json.loads(output.splitlines()[0])["proposal"]
        self.assertEqual(proposal["teams"], [{"team": "api", "duty": "benchmarks"}])
        self.assertEqual(proposal["role"], "load tester")
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "spawn", "studio", "--cwd", "/src", "--team", "nope"]), 1)
        self.assertIn("no such team", stderr.getvalue())

    def test_team_changes_are_proposed_and_checked(self) -> None:
        join = json.loads(self.run_client(["propose", "join", "api", "c", "--duty", "docs"]).splitlines()[0])["proposal"]
        self.assertEqual((join["action"], join["team_title"], join["duty"]), ("join", "API", "docs"))
        made = json.loads(self.run_client(["propose", "create-team", "web", "--name", "Web"]).splitlines()[0])["proposal"]
        self.assertEqual((made["action"], made["team"]), ("create_team", "web"))
        stderr = io.StringIO()
        with mock.patch.object(sys, "stderr", stderr):
            self.assertEqual(rook_client.main(["propose", "leave", "api", "c"]), 1)
            self.assertEqual(rook_client.main(["propose", "create-team", "api", "--name", "API"]), 1)
        self.assertEqual(self.server.default_space().roster.members_of(self.server.default_space().roster.teams()[0]).keys(), {"a", "b"})

    def test_hosts_are_read_as_rollrook_wrote_them(self) -> None:
        (self.home / "config" / "rook" / "hosts.json").write_text(json.dumps({
            "hosts": [{
                "alias": "b300",
                "address": "zobin@b300",
                "rook": "alibaba-b300-0",
                "online": True,
                "workdirs": [{"name": "G-Watch", "path": "/home/zobin/G-Watch", "harness": "claude", "teams": [{"team": "api", "duty": "kernels"}]}],
            }],
            "rooks_without_host": [{"rook": "laptop", "online": False}],
        }))
        output = self.run_client(["host", "list"])
        self.assertIn("b300 (zobin@b300): rook alibaba-b300-0, online", output)
        self.assertIn("workdir G-Watch: /home/zobin/G-Watch, claude, team api:kernels", output)
        self.assertIn("rook laptop (no ssh host here): offline", output)


class FakeGitHost:
    """A git host and a roost in one local HTTP server: `/v1/cookbooks/private/resolve` resolves a cookbook to
    a skill in `/owner/secret.git`, which asks for credentials and refuses any it is given, as a private
    repository does, keeping the Authorization each git request brought; `/owner/missing.git` is not there.
    The skill's `private` and `github_account`, and the cookbook's `unresolved`, are whatever the test sets;
    `/v1/credentials/for-skill` holds a token only once one is set. Every path asked is kept, query and all."""

    SKILL_ID = "s-a"
    SKILL_NAME = "a"
    TOKEN_USERNAME = "x-access-token"

    def __init__(self) -> None:
        import http.server
        host = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                host.list_requests.append(self.path)
                path = self.path.split("?")[0]
                if path == "/v1/cookbooks/private/resolve":
                    self._json(200, {"id": "private", "unresolved": host.list_unresolved, "skills": [{
                        "repo_url": f"{host.base_url}/owner/secret.git",
                        "skill_path": "skills/a",
                        "commit": "0" * 40,
                        "ref": "main",
                        "name": FakeGitHost.SKILL_NAME,
                        "skill_id": FakeGitHost.SKILL_ID,
                        "private": host.private,
                        "github_account": host.github_account,
                    }]})
                elif path == "/v1/healthz":
                    self._json(200, {"ok": True})
                elif path == "/v1/credentials/for-skill":
                    if host.token:
                        self._json(200, {
                            "skill_id": FakeGitHost.SKILL_ID,
                            "repo_url": f"{host.base_url}/owner/secret.git",
                            "login": host.github_account,
                            "username": FakeGitHost.TOKEN_USERNAME,
                            "token": host.token,
                        })
                    else:
                        self._json(404, {"error": "NotFoundError", "message": host.missing_message})
                elif path.startswith("/owner/secret.git/"):
                    authorization = self.headers.get("Authorization")
                    host.list_git_authorizations.append(authorization or "")
                    if authorization:
                        self._json(403, {"error": "denied"})
                    else:
                        self.send_response(401)
                        self.send_header("WWW-Authenticate", 'Basic realm="git"')
                        self.send_header("Content-Length", "0")
                        self.end_headers()
                else:
                    self._json(404, {"error": "not found"})

            def _json(self, status: int, map_body: dict[str, object]) -> None:
                body = json.dumps(map_body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                return

        self.token = ""
        self.private: bool | None = None
        self.github_account = ""
        self.missing_message = (
            f"you have no GitHub account chosen for skill {FakeGitHost.SKILL_NAME}: in RollRook, choose the GitHub"
            " account that reads it"
        )
        self.list_unresolved: list[dict[str, object]] = []
        self.list_requests: list[str] = []
        self.list_git_authorizations: list[str] = []
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.base_url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def asked_for_token(self) -> bool:
        """Whether anyone asked this roost for the skill's token."""
        return any(path.startswith("/v1/credentials/for-skill") for path in self.list_requests)

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()

    def connect(self, home: Path) -> None:
        """Write the connection file a `rook login` to this host would."""
        (home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": self.base_url, "token": "t"}))


class GitAccessTest(RookHomeTest):
    def setUp(self) -> None:
        super().setUp()
        self.git_host = FakeGitHost()
        self.addCleanup(self.git_host.close)
        patcher = mock.patch.dict(os.environ, {"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull})
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_a_repository_is_named_as_the_user_knows_it(self) -> None:
        access = rook_client.GitAccess
        self.assertEqual(access.url_of("mars-compute-ai/MarsRover"), "https://github.com/mars-compute-ai/MarsRover.git")
        self.assertEqual(access.url_of("github.com/o/r.git"), "https://github.com/o/r.git")
        self.assertEqual(access.url_of("git@github.com:o/r.git"), "git@github.com:o/r.git")
        for url in ("https://github.com/o/r.git", "git@github.com:o/r.git", "ssh://git@github.com/o/r"):
            self.assertEqual((access.host_of(url), access.path_of(url)), ("GitHub", "o/r"))
        self.assertEqual(access.host_of("https://git.example.com:8443/team/tools.git"), "git.example.com")

    def test_what_git_says_is_read_as_why_it_failed(self) -> None:
        access = rook_client.GitAccess
        self.assertEqual(access.status_of("fatal: could not read Username for 'https://github.com': terminal prompts disabled"), "no-credentials")
        self.assertEqual(access.status_of("git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository."), "no-credentials")
        self.assertEqual(access.status_of("ERROR: Repository not found.\nfatal: Could not read from remote repository."), "not-found")
        self.assertEqual(access.status_of("remote: Invalid username or password.\nfatal: Authentication failed for 'https://x/'"), "denied")
        self.assertEqual(access.status_of("fatal: unable to access 'https://x/': Could not resolve host: x"), "unreachable")
        self.assertEqual(access.status_of("fatal: something else"), "error")

    def test_git_never_waits_on_anyone(self) -> None:
        map_environment = rook_client.GitAccess.environment({"GIT_SSH_COMMAND": "ssh -i ~/.ssh/deploy"})
        self.assertEqual(map_environment["GIT_TERMINAL_PROMPT"], "0")
        self.assertEqual(map_environment["GIT_ASKPASS"], "")
        self.assertEqual(map_environment["SSH_ASKPASS"], "")
        self.assertEqual(map_environment["GCM_INTERACTIVE"], "never")
        self.assertTrue(map_environment["GIT_SSH_COMMAND"].startswith("ssh -i ~/.ssh/deploy -o BatchMode=yes -o ConnectTimeout=15"))

    def test_a_private_repository_without_credentials_says_so_at_once(self) -> None:
        started_at = time.monotonic()
        result = rook_client.GitAccess.check(f"{self.git_host.base_url}/owner/secret.git")
        self.assertLess(time.monotonic() - started_at, 10)
        self.assertEqual(result.status, "no-credentials")
        self.assertEqual(result.reason, "needs 127.0.0.1 access to owner/secret: no credentials on this machine")
        missing = rook_client.GitAccess.check(f"{self.git_host.base_url}/owner/missing.git")
        self.assertEqual(missing.status, "not-found")

    def test_a_github_repository_without_credentials_points_to_choosing_an_account_in_rollrook(self) -> None:
        result = rook_client.GitAccess._result(
            "o/r",
            "https://github.com/o/r.git",
            "no-credentials",
            "terminal prompts disabled",
        )
        self.assertEqual(result.reason, "needs GitHub access to o/r: choose a GitHub account for it in RollRook")

    def test_the_users_server_is_never_asked_for_a_token(self) -> None:
        self.git_host.connect(self.home)
        self.git_host.token = "ghp_unused"
        result = rook_client.GitAccess.check(f"{self.git_host.base_url}/owner/secret.git")
        self.assertEqual(result.status, "no-credentials")
        self.assertTrue(self.git_host.list_git_authorizations)
        self.assertFalse(any(path.startswith("/v1/") for path in self.git_host.list_requests))

    def test_the_token_rook_cookbook_hands_over_is_tried_and_named_when_refused(self) -> None:
        with mock.patch.dict(os.environ, {"ROOK_GIT_USERNAME": "x-access-token", "ROOK_GIT_PASSWORD": "ghp_refused"}):
            result = rook_client.GitAccess.check(f"{self.git_host.base_url}/owner/secret.git")
        self.assertEqual(result.status, "denied")
        self.assertIn("the token of the GitHub account chosen for it was refused", result.reason)
        self.assertIn("Basic " + base64.b64encode(b"x-access-token:ghp_refused").decode(), self.git_host.list_git_authorizations)

    def test_the_command_prints_each_repositorys_status_as_json(self) -> None:
        url = f"{self.git_host.base_url}/owner/secret.git"
        output = io.StringIO()
        errors = io.StringIO()
        with mock.patch.object(sys, "stdout", output), mock.patch.object(sys, "stderr", errors):
            self.assertEqual(rook_client.main(["github-access", url]), 1)
        self.assertEqual(json.loads(output.getvalue()), {url: "no-credentials"})
        self.assertIn(f"{url}: needs 127.0.0.1 access to owner/secret", errors.getvalue())
        output = io.StringIO()
        with mock.patch.object(sys, "stdout", output):
            rook_client.main(["github-access", "--explain", url])
        self.assertEqual(output.getvalue().strip(), "needs 127.0.0.1 access to owner/secret: no credentials on this machine")


class HarnessSetupTest(RookHomeTest):
    """rook set up on a machine with no Antigravity, which is then installed: rook-link's look sets it up
    without rook being installed again."""

    def setUp(self) -> None:
        super().setUp()
        bin_dir = self.home / ".local" / "bin"
        bin_dir.mkdir(parents=True)
        (bin_dir / "rook-hooks").symlink_to(HOST_ROOT / "bin" / "rook-hooks")
        source = rook_client.HarnessSetup.skill_source(self.home)
        source.parent.mkdir(parents=True)
        source.write_text((HOST_ROOT / "skills" / "rook-team" / "SKILL.md").read_text())
        patcher = mock.patch.dict(os.environ, {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin"})
        patcher.start()
        self.addCleanup(patcher.stop)
        patcher = mock.patch.object(rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=True)
        patcher.start()
        self.addCleanup(patcher.stop)
        patcher = mock.patch.object(rook_client.shutil, "which", return_value=None)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_an_agent_installed_after_rook_is_set_up_once_it_appears(self) -> None:
        list_lines = rook_client.HarnessSetup.ensure(self.home)
        self.assertIn(f"written {self.home / 'config' / 'rook' / 'claude-settings.json'}", list_lines)
        self.assertIn(f"skill {self.home / 'claude' / 'skills' / 'rook-team'}", list_lines)
        self.assertIn(f"skill {self.home / '.agents' / 'skills' / 'rook-team'}", list_lines)
        self.assertFalse((self.home / ".gemini").exists())
        self.assertEqual(rook_client.HarnessSetup.ensure(self.home), [])
        agy = self.home / ".local" / "bin" / "agy"
        agy.write_text(FAKE_AGY)
        agy.chmod(0o755)
        list_lines = rook_client.HarnessSetup.ensure(self.home)
        self.assertIn(f"installed {self.home / '.gemini' / 'config' / 'plugins' / 'rook'}", list_lines)
        self.assertIn(f"skill {self.home / '.gemini' / 'config' / 'skills' / 'rook-team'}", list_lines)
        self.assertTrue((self.home / ".gemini" / "config" / "plugins" / "rook" / "hooks.json").is_file())
        self.assertEqual(rook_client.HarnessSetup.ensure(self.home), [])
        self.assertIn("agy - installed signed-in", rook_client.RookPaths.log_file().read_text())

    def test_a_new_claude_account_gets_the_skill_and_a_forced_setup_rewrites_nothing_new(self) -> None:
        rook_client.HarnessSetup.ensure(self.home)
        account = self.home / ".claude-work"
        account.mkdir()
        (account / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": "w@example.com"}}))
        list_lines = rook_client.HarnessSetup.ensure(self.home)
        self.assertEqual([line for line in list_lines if line.startswith("skill")], [f"skill {account / 'skills' / 'rook-team'}"])
        self.assertEqual(
            (account / "skills" / "rook-team" / "SKILL.md").read_text(),
            (HOST_ROOT / "skills" / "rook-team" / "SKILL.md").read_text(),
        )
        list_forced = rook_client.HarnessSetup.ensure(self.home, is_forced=True)
        self.assertFalse(any(line.startswith("skill") for line in list_forced))


class MachineDoctorTest(RookHomeTest):
    def test_a_machine_with_an_agent_signed_in_and_the_link_up_is_ready(self) -> None:
        with mock.patch.object(rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=False):
            map_report = rook_client.MachineDoctor.report(self.home)
        self.assertFalse(map_report["ready"])
        self.assertIn("agy is installed but not signed in", map_report["problems"])
        self.assertIn("not connected to your server: run rook login", map_report["problems"])
        self.assertEqual(set(map_report["harnesses"]), {"claude", "codex", "agy"})
        self.assertEqual(set(map_report["tools"]), {"tmux", "git", "curl", "python3", "runa-rt"})
        git_host = FakeGitHost()
        self.addCleanup(git_host.close)
        git_host.connect(self.home)
        rook_client.RookPaths.link_pid_file().parent.mkdir(parents=True, exist_ok=True)
        rook_client.RookPaths.link_pid_file().write_text(str(os.getppid()))
        rook_client.RookPaths.link_status_file().write_text(json.dumps({"up": True, "detail": git_host.base_url}))
        runtime = self.home / ".local" / "lib" / "runa-rt" / "runa-rt"
        runtime.parent.mkdir(parents=True)
        runtime.write_text("")
        (self.home / ".local" / "bin").mkdir(parents=True)
        (self.home / ".local" / "bin" / "claude").write_text("")
        (self.home / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": "me@example.com"}}))
        rook_client.RookHooks.claude_file().write_text("{}")
        with mock.patch.object(rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=True), \
                mock.patch.object(rook_client.MachineDoctor, "_tool", return_value={"present": True, "version": "1"}):
            map_report = rook_client.MachineDoctor.report(self.home)
        self.assertEqual(map_report["roost"], {
            "connected": True,
            "base_url": git_host.base_url,
            "reachable": True,
            "link": {"running": True, "up": True, "detail": git_host.base_url},
        })
        self.assertTrue(map_report["harnesses"]["claude"]["signed_in"])
        self.assertEqual(map_report["harnesses"]["claude"]["accounts"][0]["email"], "me@example.com")
        self.assertTrue(map_report["ready"], map_report["problems"])

    def test_the_command_prints_the_report_as_json(self) -> None:
        output = io.StringIO()
        with mock.patch.object(sys, "stdout", output), \
                mock.patch.object(rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=True):
            self.assertEqual(rook_client.main(["doctor", "--json"]), 1)
        self.assertEqual(set(json.loads(output.getvalue())), {"ready", "problems", "rook", "tools", "harnesses", "roost"})

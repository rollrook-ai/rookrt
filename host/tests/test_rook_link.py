from __future__ import annotations
import base64
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
import zipfile
from pathlib import Path
from unittest import mock
from host.tests.test_rook_client import HAS_ROOST, HOST_ROOT, SESSION, FakeRunaRtTest, QueueAndSendTest, RookHomeTest, rook_client

if HAS_ROOST:
    from roost.resources import ResourceRef
LOADER = importlib.machinery.SourceFileLoader("rook_link", str(HOST_ROOT / "bin" / "rook-link"))
SPEC = importlib.util.spec_from_loader("rook_link", LOADER)
rook_link = importlib.util.module_from_spec(SPEC)
sys.modules["rook_link"] = rook_link
LOADER.exec_module(rook_link)

TMUX_SOCKET = "/tmp/rook-test.sock"


class RecordingTyper:
    """Stands in for tmux, keeping what would have been typed."""

    def __init__(self) -> None:
        self.list_typed: list[str] = []
        self.list_pressed: list[str] = []
        self.list_closed: list[object] = []
        self.list_opened: list[tuple[str, str]] = []
        self.list_window_places: list[tuple[str, str]] = []
        self.is_pane_running = False
        self.presence_when_stopped = "exited"
        self.screen_text = ""
        self.hooked: bool | None = True
        self.input: str | None = ""

    def press(self, agent_pane: object, key: str) -> None:
        self.list_pressed.append(key)

    def close(self, agent_pane: object) -> None:
        self.list_closed.append(agent_pane)

    def open_window(
        self,
        tmux_socket: str | None,
        cwd: str,
        command: str,
        session_name: str = "",
        window_name: str = "",
    ) -> str:
        self.list_opened.append((cwd, command))
        self.list_window_places.append((session_name, window_name))
        return "%9"

    def type(self, agent_pane: object, buffer_name: str, text: str) -> None:
        self.list_typed.append(text)

    def runs_agent(self, agent_pane: object) -> bool:
        return self.is_pane_running

    def is_hooked(self, agent_pane: object) -> bool | None:
        return self.hooked

    def screen(self, agent_pane: object) -> str:
        return self.screen_text

    def input_text(self, agent_pane: object) -> str | None:
        return self.input

    def agent_presence(self, agent_pane: object) -> str:
        return rook_link.PaneTyper.TYPER_PRESENCE_RUNNING if self.is_pane_running else self.presence_when_stopped

    def current_path(self, agent_pane: object) -> str:
        return "/src/api"


class AgentInPaneTest(RookHomeTest):
    """A session started in a tmux pane, as its SessionStart hook records it."""

    def start_session(self, session_id: str = SESSION, pane: str = "%1") -> None:
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": pane}):
            rook_client.AgentPane.record(session_id, "claude")
        rook_client.AgentStateMemo.is_new(session_id, "idle")

    def delivery(
        self,
        delivery_id: str,
        text: str,
        sender: dict[str, str] | None = None,
        kind: str = "prompt",
        options: dict[str, object] | None = None,
    ) -> dict[str, object]:
        return {
            "id": delivery_id,
            "agent_id": "" if kind == "spawn" else SESSION,
            "text": text,
            "sender": sender or {"kind": "person", "id": "user"},
            "created_at": f"2026-11-16T00:00:0{len(delivery_id) % 10}.000+00:00",
            "kind": kind,
            "options": options or {},
        }

    def install_hooks(self) -> None:
        """Put rook-hooks where rook-link runs it, and write rook's hook files as for a connected machine."""
        tool = self.home / ".local" / "bin" / "rook-hooks"
        tool.parent.mkdir(parents=True)
        shutil.copy(HOST_ROOT / "bin" / "rook-hooks", tool)
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps({"base_url": "http://127.0.0.1:9", "token": "t"}))
        subprocess.run([str(tool), "install"], check=True, capture_output=True)

    def outcome(self, delivery_id: str) -> dict[str, object]:
        return {report["id"]: report for report in self.desk.unreported()}[delivery_id]

    def setUp(self) -> None:
        super().setUp()
        self.typer = RecordingTyper()
        self.desk = rook_link.DeliveryDesk(self.typer)


class DeliveryDeskTest(AgentInPaneTest):
    def test_a_ready_agent_has_the_prompt_typed_in(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery("d-1", "run the tests"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["run the tests"])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")

    def test_a_busy_agent_gets_it_at_its_stop_hook(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "also update the docs"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, [])
        self.assertEqual(self.outcome("d-1")["status"], "waiting")
        stdout = io.StringIO()
        payload = json.dumps({"session_id": SESSION, "hook_event_name": "Stop"})
        with mock.patch.object(sys, "stdin", io.StringIO(payload)), mock.patch.object(sys, "stdout", stdout):
            rook_client.RookClient.hook("claude")
        self.assertEqual(json.loads(stdout.getvalue()), {"decision": "block", "reason": "also update the docs"})
        self.assertEqual(rook_client.AgentStateMemo.current(SESSION), "thinking")
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertEqual(self.typer.list_typed, [])

    def test_a_held_message_is_typed_once_the_agent_stops_without_taking_it(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["hello"])
        self.assertEqual(rook_client.Mailbox.take(SESSION), [])

    def test_a_session_without_rooks_hooks_gets_each_message_typed_at_once_whatever_it_was_seen_as(self) -> None:
        self.start_session()
        self.typer.hooked = False
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "first"))
        self.desk.accept(self.delivery("d-22", "second"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["first"])
        self.assertIn("without rook's hooks", str(self.outcome("d-1")["reason"]))
        self.assertEqual(rook_client.Mailbox.take(SESSION), [])
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["first"])
        with mock.patch.object(rook_link.time, "time", return_value=time.time() + rook_link.DeliveryDesk.DESK_UNHOOKED_GAP_SECONDS + 1):
            self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["first", "second"])

    def test_a_message_held_before_the_hooks_were_found_missing_is_typed_and_taken_from_the_mailbox(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "waiting")
        self.typer.hooked = False
        with mock.patch.object(rook_link.time, "time", return_value=time.time() + rook_link.DeliveryDesk.DESK_HOOKS_CHECK_SECONDS + 1):
            self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["hello"])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertEqual(rook_client.Mailbox.take(SESSION), [])

    def test_each_sessions_hooks_are_told_to_roost_as_they_change(self) -> None:
        self.start_session()
        self.typer.hooked = False
        rook_link.SessionWatch._map_told_hooked.clear()
        [event] = rook_link.SessionWatch.hook_changes(self.desk)
        self.assertEqual((event["actor"], event["verb"], event["detail"]), ({"kind": "agent", "id": SESSION}, "hooks", {"is_hooked": False}))
        self.assertEqual(rook_link.SessionWatch.hook_changes(self.desk), [])
        self.typer.hooked = True
        with mock.patch.object(rook_link.time, "time", return_value=time.time() + rook_link.DeliveryDesk.DESK_HOOKS_CHECK_SECONDS + 1):
            [again] = rook_link.SessionWatch.hook_changes(self.desk)
        self.assertEqual(again["detail"], {"is_hooked": True})

    def test_two_prompts_wait_for_the_agent_to_take_the_first(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery("d-1", "first"))
        self.desk.accept(self.delivery("d-22", "second"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["first"])
        time.sleep(0.01)
        rook_client.AgentStateMemo.is_new(SESSION, "thinking")
        self.desk.process(accepts_prompts=True)
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["first", "second"])

    def test_a_message_from_an_agent_says_who_sent_it(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery("d-1", "the api is up", {"kind": "agent", "id": "s-9"}))
        self.desk.process(accepts_prompts=True)
        self.assertIn("Message from agent s-9", self.typer.list_typed[0])
        self.assertIn('rook message s-9 "..."', self.typer.list_typed[0])

    def test_a_team_message_names_its_thread_and_how_to_answer_it(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery(
            "d-1",
            "v2 is tagged",
            {"kind": "agent", "id": "s-9"},
            options={"thread": "t-1", "team": "api", "sender_title": "API server"},
        ))
        self.desk.accept(self.delivery("d-22", "done", {"kind": "agent", "id": "s-9"}, options={"thread": "t-1", "no_reply": True}))
        self.desk.process(accepts_prompts=True)
        typed = self.typer.list_typed[0]
        self.assertIn('Message from agent s-9 ("API server") to team api, through rook (thread t-1)', typed)
        self.assertIn('rook message s-9 --thread t-1 "..."', typed)
        self.assertIn('rook team send api --thread t-1 "..."', typed)
        self.assertIn("No answer wanted", rook_link.DeliveryDesk.framed(self.delivery(
            "d-22",
            "done",
            {"kind": "agent", "id": "s-9"},
            options={"thread": "t-1", "no_reply": True},
        )))

    def test_a_message_from_raven_says_it_speaks_for_the_user(self) -> None:
        typed = rook_link.DeliveryDesk.framed(self.delivery(
            "d-1",
            "is v2 tagged?",
            {"kind": "agent", "id": "raven-1"},
            options={"thread": "t-1", "sender_title": "Release check", "sender_rook": "rollrook"},
        ))
        self.assertIn(
            "Message from Raven, the user's assistant in RollRook, speaking for the user (agent raven-1 (\"Release check\")), through rook",
            typed,
        )
        self.assertIn('rook message raven-1 --thread t-1 "..."', typed)

    def test_nothing_is_typed_when_prompts_are_off(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery("d-1", "rm -rf"))
        self.desk.process(accepts_prompts=False)
        self.assertEqual(self.typer.list_typed, [])
        self.assertEqual(self.outcome("d-1")["status"], "failed")

    def test_a_pane_that_runs_another_session_is_left_alone(self) -> None:
        self.start_session()
        self.start_session(session_id="another-session")
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, [])
        self.assertIn("another session", self.outcome("d-1")["reason"])

    def test_an_interrupt_presses_escape_only_while_the_agent_works(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "", kind="interrupt"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["Escape"])
        rook_client.AgentStateMemo.is_new(SESSION, "idle")
        self.desk.accept(self.delivery("d-22", "", kind="interrupt"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["Escape"])
        self.assertIn("nothing to interrupt", self.outcome("d-22")["reason"])

    def test_an_end_closes_the_sessions_pane_once(self) -> None:
        self.start_session()
        self.typer.is_pane_running = True
        self.desk.accept(self.delivery("d-1", "", kind="end"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(len(self.typer.list_closed), 1)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.typer.is_pane_running = False
        self.typer.presence_when_stopped = "gone"
        self.desk.accept(self.delivery("d-2", "", kind="end"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(len(self.typer.list_closed), 1)
        self.assertIn("already ended", self.outcome("d-2")["reason"])

    def test_an_interrupting_message_stops_a_busy_agent_and_is_typed_at_once(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        raven = {"kind": "agent", "id": "raven-1"}
        self.desk.accept(self.delivery(
            "d-1",
            "stop, the schema changed",
            raven,
            options={"thread": "t-1", "sender_rook": "rollrook", "interrupt": True},
        ))
        with mock.patch.object(rook_link.DeliveryDesk, "DESK_INTERRUPT_SETTLE_SECONDS", 0):
            self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["Escape"])
        self.assertEqual(len(self.typer.list_typed), 1)
        self.assertIn("stop, the schema changed", self.typer.list_typed[0])
        self.assertIn("It stopped what you were doing", self.typer.list_typed[0])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertEqual(rook_client.Mailbox.take(SESSION), [])

    def test_an_interrupting_message_to_a_stopped_agent_is_only_typed(self) -> None:
        self.start_session()
        self.desk.accept(self.delivery("d-1", "check the logs", options={"interrupt": True}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, [])
        self.assertEqual(self.typer.list_typed, ["check the logs"])

    def fake_cookbook_tool(self, exit_code: int) -> Path:
        """A rook-cookbook that records its arguments and the tmux server it was pointed at."""
        tool = self.home / ".local" / "bin" / "rook-cookbook"
        tool.parent.mkdir(parents=True, exist_ok=True)
        record = self.home / "cookbook-call.txt"
        tool.write_text(
            f'#!/bin/sh\nprintf "%s\\n" "$TMUX" "$@" > "{record}"\necho "no such cookbook" >&2\nexit {exit_code}\n',
            encoding="utf-8",
        )
        tool.chmod(0o755)
        patcher = mock.patch.dict(os.environ, {"HOME": str(self.home)})
        patcher.start()
        self.addCleanup(patcher.stop)
        return record

    def process_until_finished(self, delivery_id: str) -> dict[str, object]:
        deadline = time.time() + 5
        while time.time() < deadline:
            self.desk.process(accepts_prompts=True)
            outcome = self.outcome(delivery_id)
            if outcome["status"] != "waiting":
                return outcome
            time.sleep(0.05)
        self.fail("the cookbook never finished loading")

    def test_a_cookbook_loads_into_the_agents_pane_then_types_what_it_carries(self) -> None:
        record = self.fake_cookbook_tool(0)
        self.start_session()
        map_bundle = {"cookbook": "review", "bundle": {"sha256": "ab" * 32, "size": 120}}
        self.desk.accept(self.delivery("d-1", "", kind="cookbook", options=map_bundle))
        self.desk.process(accepts_prompts=True)
        self.assertIn("loading cookbook review", self.outcome("d-1")["reason"])
        self.assertEqual(self.process_until_finished("d-1")["status"], "delivered")
        self.assertEqual(
            record.read_text(encoding="utf-8").split("\n")[:15],
            [
                f"{TMUX_SOCKET},0,0", "install", "review", "--agent", "claude", "--project", "/src/api", "--pane", "%1",
                "--quiet", "--delivery", "d-1", "--sha256", "ab" * 32, "",
            ],
        )
        self.desk.accept(self.delivery("d-22", "review the diff again", kind="cookbook", options={"cookbook": "review"}))
        self.assertEqual(self.process_until_finished("d-22")["status"], "delivered")
        self.assertNotIn("--delivery", record.read_text(encoding="utf-8"))
        self.assertEqual(self.typer.list_typed, ["review the diff again"])

    def test_a_cookbook_that_cannot_load_fails_with_its_reason_and_types_nothing(self) -> None:
        self.fake_cookbook_tool(1)
        self.start_session()
        self.desk.accept(self.delivery("d-1", "go on", kind="cookbook", options={"cookbook": "nope"}))
        outcome = self.process_until_finished("d-1")
        self.assertEqual(outcome["status"], "failed")
        self.assertIn("no such cookbook", outcome["reason"])
        self.assertEqual(self.typer.list_typed, [])

    def test_an_approval_answers_only_a_waiting_claude_code(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.desk.accept(self.delivery("d-1", "", kind="approve", options={"choice": "once"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "failed")
        self.assertEqual(self.typer.list_pressed, [])
        rook_client.AgentStateMemo.is_new(SESSION, "needs_approval")
        self.desk.accept(self.delivery("d-22", "", kind="approve", options={"choice": "once"}))
        self.desk.accept(self.delivery("d-333", "", kind="approve", options={"choice": "deny"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["1", "Escape"])
        self.assertEqual(self.outcome("d-22")["status"], "delivered")

    def test_a_codex_approval_is_answered_with_codexs_own_keys(self) -> None:
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "codex")
        rook_client.AgentStateMemo.is_new(SESSION, "needs_approval")
        self.desk.accept(self.delivery("d-1", "", kind="approve", options={"choice": "once"}))
        self.desk.accept(self.delivery("d-2", "", kind="approve", options={"choice": "deny"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["y", "Escape"])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")

    def test_an_agy_approval_is_answered_with_antigravitys_own_keys(self) -> None:
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "agy")
        rook_client.AgentStateMemo.is_new(SESSION, "needs_approval")
        self.desk.accept(self.delivery("d-1", "", kind="approve", options={"choice": "once"}))
        self.desk.accept(self.delivery("d-2", "", kind="approve", options={"choice": "deny"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, ["y", "n"])

    def test_an_approval_is_not_guessed_for_another_harness(self) -> None:
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "gemini")
        rook_client.AgentStateMemo.is_new(SESSION, "needs_approval")
        self.desk.accept(self.delivery("d-1", "", kind="approve", options={"choice": "once"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_pressed, [])
        self.assertIn("Claude Code, codex and Antigravity only", self.outcome("d-1")["reason"])

    def test_a_new_session_opens_a_window_running_its_harness_with_the_prompt(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        fresh = os.path.join(directory, "1119-glm", "work")
        self.desk.accept(self.delivery("d-1", "fix the flaky test", kind="spawn", options={"cwd": directory, "harness": "claude"}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": "/no-such-root-dir/x", "harness": "claude"}))
        self.desk.accept(self.delivery("d-333", "", kind="spawn", options={"cwd": fresh, "harness": "claude"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_opened, [(directory, "claude -- 'fix the flaky test'"), (fresh, "claude")])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertEqual(self.outcome("d-22")["status"], "failed")
        self.assertIn("cannot create", self.outcome("d-22")["reason"])
        self.assertTrue(os.path.isdir(fresh))
        self.assertIn("created for it", self.outcome("d-333")["reason"])

    def test_a_new_session_starts_as_the_account_and_model_asked_for(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.desk.accept(self.delivery("d-1", "hi", kind="spawn", options={"cwd": directory, "harness": "claude", "account": "~/.claude-work", "model": "opus"}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": directory, "harness": "codex", "model": "gpt-5.5"}))
        self.desk.accept(self.delivery("d-333", "", kind="spawn", options={"cwd": directory, "harness": "codex", "account": "~/.codex-team"}))
        self.desk.accept(self.delivery("d-4444", "", kind="spawn", options={"cwd": directory, "harness": "codex", "account": "~/.claude-work"}))
        self.desk.process(accepts_prompts=True)
        codex_home = os.path.expanduser("~/.codex-team")
        config_dir = os.path.expanduser("~/.claude-work")
        self.assertEqual(self.typer.list_opened, [
            (directory, f"CLAUDE_CONFIG_DIR={config_dir} claude --model opus -- hi"),
            (directory, "codex -m gpt-5.5"),
            (directory, f"CODEX_HOME={codex_home} codex"),
        ])
        self.assertEqual(self.outcome("d-4444")["status"], "failed")
        self.assertIn(f'[projects."{directory}"]', (Path(codex_home) / "config.toml").read_text())
        map_state = json.loads((Path(config_dir) / ".claude.json").read_text())
        self.assertIs(map_state["projects"][directory]["hasTrustDialogAccepted"], True)

    def test_a_new_session_starts_with_rooks_hooks_given_on_its_command_line(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.install_hooks()
        self.desk.accept(self.delivery("d-1", "hi", kind="spawn", options={"cwd": directory, "harness": "claude", "account": "~/.claude-work"}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": directory, "harness": "codex", "account": "~/.codex-team"}))
        self.desk.process(accepts_prompts=True)
        [(_, claude_command), (_, codex_command)] = self.typer.list_opened
        settings = self.home / "config" / "rook" / "claude-settings.json"
        self.assertEqual(
            shlex.split(claude_command),
            [f"CLAUDE_CONFIG_DIR={self.home / '.claude-work'}", "claude", "--settings", str(settings), "--", "hi"],
        )
        list_words = shlex.split(codex_command)
        self.assertEqual(list_words[:2], [f"CODEX_HOME={self.home / '.codex-team'}", "codex"])
        list_overrides = list_words[3::2]
        self.assertEqual(set(list_words[2::2]), {"-c"})
        map_codex = json.loads((self.home / "config" / "rook" / "codex-hooks.json").read_text())["hooks"]
        self.assertEqual([override.split("=", 1)[0] for override in list_overrides], [f"hooks.{event}" for event in map_codex])
        self.assertIn('"$HOME/.local/bin/rook-agent set \\"$TMUX_PANE\\" idle"', list_overrides[0])
        config = (self.home / ".codex-team" / "config.toml").read_text()
        self.assertIn('[hooks.state."/<session-flags>/config.toml:session_start:0:0"]', config)
        self.assertEqual(config.count("trusted_hash"), sum(len(group["hooks"]) for groups in map_codex.values() for group in groups))
        self.assertFalse((self.home / ".claude-work" / "settings.json").exists())
        self.assertFalse((self.home / ".codex-team" / "hooks.json").exists())

    def test_an_agy_session_starts_with_its_model_and_first_prompt_in_a_folder_it_trusts(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        settings = self.home / ".gemini" / "antigravity-cli" / "settings.json"
        settings.parent.mkdir(parents=True)
        settings.write_text(json.dumps({"colorScheme": "dark", "trustedWorkspaces": ["/other"]}))
        self.desk.accept(self.delivery("d-1", "-v is broken", kind="spawn", options={"cwd": directory, "harness": "agy", "model": "gemini-4-hydrogen-high"}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": directory, "harness": "agy"}))
        self.desk.accept(self.delivery("d-333", "", kind="spawn", options={"cwd": directory, "harness": "agy", "account": "~/.gemini-work"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_opened, [
            (directory, "agy --model gemini-4-hydrogen-high -i '-v is broken'"),
            (directory, "agy"),
        ])
        self.assertEqual(self.outcome("d-333")["status"], "failed")
        self.assertEqual(json.loads(settings.read_text()), {"colorScheme": "dark", "trustedWorkspaces": ["/other", directory]})

    def test_a_new_session_naming_no_account_starts_as_the_default(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        rook_link.rook_client.RookConfig.update({"default_harness": "codex", "default_accounts": {"codex": "~/.codex-team", "claude": "~/.claude-work"}})
        self.desk.accept(self.delivery("d-1", "", kind="spawn", options={"cwd": directory}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": directory, "harness": "claude", "account": "~/.claude"}))
        self.desk.process(accepts_prompts=True)
        codex_home = os.path.expanduser("~/.codex-team")
        self.assertEqual(self.typer.list_opened, [
            (directory, f"CODEX_HOME={codex_home} codex"),
            (directory, "claude"),
        ])

    def test_a_new_session_starts_in_a_directory_its_agent_already_trusts(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        claude_state = self.home / "claude" / ".claude.json"
        claude_state.parent.mkdir(parents=True)
        claude_state.write_text(json.dumps({"numStartups": 7, "projects": {"/other": {"allowedTools": []}}}))
        codex_config = self.home / "codex" / "config.toml"
        codex_config.parent.mkdir(parents=True)
        codex_config.write_text('model = "gpt-5"\n')
        self.desk.accept(self.delivery("d-1", "", kind="spawn", options={"cwd": directory, "harness": "claude"}))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={"cwd": directory, "harness": "codex"}))
        self.desk.accept(self.delivery("d-333", "", kind="spawn", options={"cwd": directory, "harness": "codex"}))
        self.desk.process(accepts_prompts=True)
        map_state = json.loads(claude_state.read_text())
        self.assertEqual(map_state["numStartups"], 7)
        self.assertEqual(map_state["projects"]["/other"], {"allowedTools": []})
        self.assertIs(map_state["projects"][directory]["hasTrustDialogAccepted"], True)
        self.assertEqual(
            codex_config.read_text(),
            f'model = "gpt-5"\n\n[projects."{directory}"]\ntrust_level = "trusted"\n',
        )

    def test_a_launch_names_itself_and_installs_its_cookbook_first(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.desk.accept(self.delivery(
            "d-1",
            "",
            kind="spawn",
            options={"cwd": directory, "harness": "claude", "launch": "l-1", "cookbook": "review", "bundle": {"sha256": "cd" * 32}},
        ))
        self.desk.process(accepts_prompts=True)
        [(opened_in, command)] = self.typer.list_opened
        self.assertEqual(opened_in, directory)
        install, _, start = command.partition(" && ")
        self.assertIn(f"rook-cookbook install review --delivery d-1 --sha256 {'cd' * 32} --agent claude --project .", install)
        self.assertNotIn("--launch", install)
        self.assertEqual(start, "ROOK_LAUNCH=l-1 claude")

    def test_a_launch_of_skills_alone_installs_them_under_its_launch(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.desk.accept(self.delivery(
            "d-1",
            "",
            kind="spawn",
            options={"cwd": directory, "harness": "codex", "launch": "l-2", "skills": ["lint"], "bundle": {"sha256": "ef" * 32}},
        ))
        self.desk.process(accepts_prompts=True)
        [(_, command)] = self.typer.list_opened
        self.assertIn(f"rook-cookbook install l-2 --delivery d-1 --sha256 {'ef' * 32} --agent codex", command)

    def test_a_spawn_first_sets_up_an_agent_installed_since_rook_was(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.desk.accept(self.delivery("d-1", "", kind="spawn", options={"cwd": directory, "harness": "agy"}))
        with mock.patch.object(rook_link.rook_client.HarnessSetup, "ensure", return_value=["installed /x"]) as ensure:
            self.desk.process(accepts_prompts=True)
        ensure.assert_called_once()
        self.assertTrue(self.desk.is_accounts_stale)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")

    def test_the_link_looks_for_new_agents_about_once_a_minute(self) -> None:
        link = rook_link.RookLink(self.desk)
        with mock.patch.object(rook_link.rook_client.HarnessSetup, "ensure", return_value=[]) as ensure:
            link.check_harnesses()
            link.check_harnesses()
        ensure.assert_called_once()
        self.assertFalse(self.desk.is_accounts_stale)

    def spawn_installing(self, delivery_id: str) -> Path:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.desk.accept(self.delivery(
            delivery_id,
            "",
            kind="spawn",
            options={"cwd": directory, "harness": "claude", "launch": "l-1", "cookbook": "review"},
        ))
        self.desk.process(accepts_prompts=True)
        result = rook_link.DeliveryDesk.install_result_path(delivery_id)
        self.assertIn(f"--result {result}", self.typer.list_opened[-1][1])
        return result

    def test_a_launch_is_held_open_until_its_cookbook_installs_then_delivered(self) -> None:
        result = self.spawn_installing("d-1")
        self.desk.process(accepts_prompts=True)
        outcome = self.outcome("d-1")
        self.assertEqual(outcome["status"], "waiting")
        self.assertIn("installing cookbook review in pane %9 before claude starts", outcome["reason"])
        result.write_text(json.dumps({"status": "installed", "reason": "loaded cookbook review: 2 skill(s) into /src"}))
        self.desk.process(accepts_prompts=True)
        outcome = self.outcome("d-1")
        self.assertEqual(outcome["status"], "delivered")
        self.assertIn("having loaded cookbook review: 2 skill(s)", outcome["reason"])
        self.assertFalse(result.exists())
        self.assertEqual(len(self.typer.list_opened), 1)

    def test_a_launch_whose_cookbook_cannot_install_fails_with_the_installs_reason(self) -> None:
        result = self.spawn_installing("d-1")
        reason = "could not install cookbook review: roost would not hand over what RollRook sent (http 404)"
        result.write_text(json.dumps({"status": "failed", "reason": reason}))
        self.desk.process(accepts_prompts=True)
        outcome = self.outcome("d-1")
        self.assertEqual(outcome["status"], "failed")
        self.assertTrue(outcome["reason"].startswith(reason), outcome["reason"])
        self.assertIn("claude was not started in", outcome["reason"])

    def test_a_launch_whose_install_never_ends_fails_in_time(self) -> None:
        self.spawn_installing("d-1")
        with mock.patch.object(rook_link.DeliveryDesk, "DESK_INSTALL_TIMEOUT_SECONDS", 0):
            self.desk.process(accepts_prompts=True)
        outcome = self.outcome("d-1")
        self.assertEqual(outcome["status"], "failed")
        self.assertIn("did not install within 0 minutes", outcome["reason"])

    def test_a_session_under_the_debugger_runs_straight_on_only_when_asked(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        map_options = {"cwd": directory, "harness": "claude", "debug": True}
        self.desk.accept(self.delivery("d-1", "", kind="spawn", options=map_options))
        self.desk.accept(self.delivery("d-22", "", kind="spawn", options={**map_options, "stop_on_entry": False}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(
            [command for _, command in self.typer.list_opened],
            ["RUNA_RT_MODE=debug claude", "RUNA_RT_STOP_ON_ENTRY=0 RUNA_RT_MODE=debug claude"],
        )

    def test_a_session_given_arguments_hands_them_to_its_run_in_the_environment(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        map_args = {"version": "it's 2.4", "files": ["a", "b"], "signed": True}
        map_options = {"cwd": directory, "harness": "claude", "debug": True, "args": map_args}
        self.desk.accept(self.delivery("d-1", "", kind="spawn", options=map_options))
        self.desk.accept(self.delivery("d-2", "", kind="spawn", options={**map_options, "args": {}}))
        self.desk.process(accepts_prompts=True)
        [first, second] = [command for _, command in self.typer.list_opened]
        self.assertEqual(second, "RUNA_RT_MODE=debug claude")
        list_words = shlex.split(first)
        self.assertEqual(list_words[1:], ["RUNA_RT_MODE=debug", "claude"])
        name, _, value = list_words[0].partition("=")
        self.assertEqual(name, "RUNA_RT_ARGS")
        self.assertEqual(json.loads(value), map_args)

    def test_a_cookbook_spawn_hands_its_prompt_to_the_run_in_the_environment(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        map_options = {"cwd": directory, "harness": "claude", "debug": True, "cookbook": "review"}
        self.desk.accept(self.delivery("d-1", "fix issue 42", kind="spawn", options=map_options))
        self.desk.accept(self.delivery("d-2", "hello", kind="spawn", options={**map_options, "prompt": "it's the run's"}))
        self.desk.accept(self.delivery("d-3", "hello", kind="spawn", options={"cwd": directory, "harness": "claude"}))
        self.desk.accept(self.delivery("d-4", "", kind="spawn", options=map_options))
        self.desk.process(accepts_prompts=True)
        list_words = [shlex.split(command.partition(" && ")[2] or command) for _, command in self.typer.list_opened]
        self.assertEqual(list_words[0][0], "RUNA_RT_PROMPT=fix issue 42")
        self.assertEqual(list_words[0][-2:], ["--", "fix issue 42"])
        self.assertEqual(list_words[1][0], "RUNA_RT_PROMPT=it's the run's")
        self.assertEqual(list_words[1][-1], "hello")
        self.assertFalse(any(word.startswith("RUNA_RT_PROMPT=") for word in list_words[2] + list_words[3]))

    def test_an_ended_session_cannot_be_reached(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.forget(SESSION)
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "failed")

    def test_a_session_whose_state_went_unrecorded_is_reached_while_its_pane_runs_it(self) -> None:
        self.start_session()
        rook_client.AgentStateMemo.forget(SESSION)
        self.typer.is_pane_running = True
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["hello"])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")


class DeliveryRetryTest(AgentInPaneTest):
    def test_a_delivery_tried_again_after_it_failed_is_taken_afresh(self) -> None:
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "failed")
        self.desk.mark_reported("d-1")
        self.desk.accept(self.delivery("d-1", "hello"))
        self.assertEqual(self.outcome("d-1")["status"], "failed")
        self.desk.mark_reported("d-1")
        self.start_session()
        self.desk.accept({**self.delivery("d-1", "hello"), "detail": {"attempt": 1}})
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["hello"])
        self.assertEqual(self.outcome("d-1")["status"], "delivered")


class SessionResumeTest(AgentInPaneTest):
    """A session started again as itself, where it ran: asked for, or after the machine restarted."""

    def record_session(self, session_id: str, state: str | None, cwd: str) -> None:
        rook_client.AgentPane(
            session_id=session_id,
            harness="claude",
            tmux_socket=TMUX_SOCKET,
            pane="%1" if session_id == SESSION else "%2",
            cwd=cwd,
            map_account_env={"CLAUDE_CONFIG_DIR": str(self.home / ".claude-work")},
            tmux_session="zhuobin-dev",
            window_name="xplain",
        ).save()
        if state is not None:
            rook_client.AgentStateMemo.is_new(session_id, state)

    def test_sessions_the_restart_stopped_start_again_once(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.record_session(SESSION, "working", directory)
        self.record_session("ended-one", None, directory)
        with mock.patch.object(rook_link.BootClock, "boot_time", return_value=time.time() - 3600):
            self.assertEqual(rook_link.SessionResume.restore_after_boot(self.typer), [])
        with mock.patch.object(rook_link.BootClock, "boot_time", return_value=time.time() + 5):
            list_lines = rook_link.SessionResume.restore_after_boot(self.typer)
            self.assertEqual(rook_link.SessionResume.restore_after_boot(self.typer), [])
        self.assertEqual(len(list_lines), 1)
        [(cwd, command)] = self.typer.list_opened
        self.assertEqual(cwd, directory)
        self.assertTrue(command.startswith(f"CLAUDE_CONFIG_DIR={self.home / '.claude-work'} claude --resume {SESSION} -- "))
        self.assertIn("restarted", command)
        self.assertEqual(self.typer.list_window_places, [("zhuobin-dev", "xplain")])
        self.assertEqual(rook_client.AgentPane.of(SESSION).pane, "%9")

    def test_a_session_started_since_the_boot_or_still_running_is_left_alone(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.record_session(SESSION, "idle", directory)
        with mock.patch.object(rook_link.BootClock, "boot_time", return_value=time.time() - 3600):
            self.assertEqual(rook_link.SessionResume.restore_after_boot(self.typer), [])
        with mock.patch.object(rook_link.BootClock, "boot_time", return_value=time.time() - 60):
            self.assertEqual(rook_link.SessionResume.restore_after_boot(self.typer), [])
        self.typer.is_pane_running = True
        with mock.patch.object(rook_link.BootClock, "boot_time", return_value=time.time() + 5):
            self.assertEqual(rook_link.SessionResume.restore_after_boot(self.typer), [])
        self.assertEqual(self.typer.list_opened, [])

    def test_the_user_starts_an_ended_session_again(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.record_session(SESSION, None, directory)
        self.desk.accept(self.delivery("d-1", "", kind="resume", options={"prompt": "carry on"}))
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertTrue(self.typer.list_opened[0][1].endswith(f"claude --resume {SESSION} -- 'carry on'"))
        self.typer.is_pane_running = True
        self.desk.accept(self.delivery("d-22", "", kind="resume"))
        self.desk.process(accepts_prompts=True)
        self.assertIn("still runs", self.outcome("d-22")["reason"])


    def test_a_session_starts_again_with_rooks_hooks(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        self.install_hooks()
        self.record_session(SESSION, None, directory)
        command = rook_link.SessionResume.command(rook_client.AgentPane.of(SESSION), "")
        settings = self.home / "config" / "rook" / "claude-settings.json"
        self.assertEqual(
            shlex.split(command),
            [f"CLAUDE_CONFIG_DIR={self.home / '.claude-work'}", "claude", "--settings", str(settings), "--resume", SESSION],
        )
        rook_client.AgentPane(
            session_id="codex-one",
            harness="codex",
            tmux_socket=TMUX_SOCKET,
            pane="%3",
            cwd=directory,
            map_account_env={"CODEX_HOME": str(self.home / ".codex-team")},
        ).save()
        list_words = shlex.split(rook_link.SessionResume.command(rook_client.AgentPane.of("codex-one"), ""))
        self.assertEqual(list_words[:3], [f"CODEX_HOME={self.home / '.codex-team'}", "codex", "-c"])
        self.assertEqual(list_words[-2:], ["resume", "codex-one"])
        self.assertIn("trusted_hash", (self.home / ".codex-team" / "config.toml").read_text())

    def test_an_agy_conversation_starts_again_told_to_carry_on(self) -> None:
        directory = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, directory, True)
        rook_client.AgentPane(session_id="agy-one", harness="agy", tmux_socket=TMUX_SOCKET, pane="%3", cwd=directory).save()
        command = rook_link.SessionResume.command(rook_client.AgentPane.of("agy-one"), "carry on")
        self.assertEqual(shlex.split(command), ["agy", "--conversation", "agy-one", "-i", "carry on"])


class ClaudePromptsTest(AgentInPaneTest):
    """Claude Code's own panels kept from holding an unattended session up."""

    def test_every_account_turns_the_auto_mode_setup_down_for_good_once(self) -> None:
        (self.home / ".claude.json").write_text(json.dumps({"numStartups": 9, "autoModeEnvSetup": {"denials": 5}}))
        (self.home / ".claude-work").mkdir()
        (self.home / ".claude-work" / ".claude.json").write_text(json.dumps({"projects": {}}))
        changed = rook_link.ClaudePrompts.decline_for_all(self.home)
        self.assertEqual(len(changed), 2)
        map_state = json.loads((self.home / ".claude.json").read_text())
        self.assertEqual(map_state["autoModeEnvSetup"], {"denials": 5, "dismissed": True})
        self.assertEqual(map_state["numStartups"], 9)
        self.assertEqual(rook_link.ClaudePrompts.decline_for_all(self.home), [])

    def test_text_waits_for_a_panel_in_the_way_to_close(self) -> None:
        self.start_session()
        self.typer.screen_text = "Teach auto mode about your environment?"
        self.desk.accept(self.delivery("d-1", "hello"))
        self.desk.process(accepts_prompts=True)
        self.assertEqual((self.typer.list_typed, self.typer.list_pressed), ([], ["Escape"]))
        self.typer.screen_text = ""
        self.desk.process(accepts_prompts=True)
        self.assertEqual(self.typer.list_typed, ["hello"])

    def test_a_panel_that_shows_anyway_is_closed(self) -> None:
        self.start_session()
        self.typer.screen_text = "  ◯ work\n   Teach auto mode about your environment?\n   ←/→ to change · Enter to continue · Esc to cancel"
        self.assertEqual(len(rook_link.ClaudePrompts.close_panels(self.typer)), 1)
        self.assertEqual(self.typer.list_pressed, ["Escape"])
        self.typer.screen_text = "● Working on the tests"
        self.assertEqual(rook_link.ClaudePrompts.close_panels(self.typer), [])
        self.assertEqual(self.typer.list_pressed, ["Escape"])


class SessionWatchTest(AgentInPaneTest):
    """A session that ended without its hook saying so, told to roost once, with why."""

    def test_a_session_whose_agent_left_its_pane_is_told_ended_once(self) -> None:
        self.start_session()
        self.typer.is_pane_running = True
        self.assertEqual(rook_link.SessionWatch.ended_sessions(self.typer), [])
        self.typer.is_pane_running = False
        [event] = rook_link.SessionWatch.ended_sessions(self.typer)
        self.assertEqual((event["actor"]["id"], event["verb"]), (SESSION, "ended"))
        self.assertIn("exited", event["detail"]["reason"])
        self.assertIsNone(rook_client.AgentStateMemo.current(SESSION))
        self.assertEqual(rook_link.SessionWatch.ended_sessions(self.typer), [])

    def test_a_closed_pane_is_told_as_closed(self) -> None:
        self.start_session()
        self.typer.presence_when_stopped = rook_link.PaneTyper.TYPER_PRESENCE_GONE
        [event] = rook_link.SessionWatch.ended_sessions(self.typer)
        self.assertIn("closed", event["detail"]["reason"])


@unittest.skipUnless(shutil.which("tmux"), "needs tmux")
class HarnessArgumentsTest(unittest.TestCase):
    """A pane's harness, found under its shell in what `ps` lists, and whether it has rook's hooks."""

    LISTING = (
        "  10     1 -zsh\n"
        "  11    10 node /usr/local/bin/claude --settings /home/u/.config/rook/claude-settings.json -- go\n"
        "  20     1 -bash\n"
        "  21    20 claude --dangerously-skip-permissions -r\n"
        "  30     1 -bash\n"
        "  31    30 codex -c hooks.Stop=[{hooks=[]}] resume s-1\n"
    )

    def arguments(self, root_pid: int, harness: str) -> list[str] | None:
        completed = subprocess.CompletedProcess(args=[], returncode=0, stdout=self.LISTING, stderr="")
        with mock.patch.object(rook_link.subprocess, "run", return_value=completed):
            return rook_link.PaneTyper.harness_arguments_under(root_pid, harness)

    def test_a_harness_started_with_rooks_hooks_is_told_from_one_started_by_hand(self) -> None:
        with_hooks = self.arguments(10, "claude")
        self.assertEqual(with_hooks[:3], ["/usr/local/bin/claude", "--settings", "/home/u/.config/rook/claude-settings.json"])
        self.assertTrue(rook_client.RookHooks.is_hooked("claude", with_hooks))
        by_hand = self.arguments(20, "claude")
        self.assertFalse(rook_client.RookHooks.is_hooked("claude", by_hand))
        self.assertTrue(rook_client.RookHooks.is_hooked("codex", self.arguments(30, "codex")))
        self.assertFalse(rook_client.RookHooks.is_hooked("codex", ["codex", "resume", "s-1"]))
        self.assertTrue(rook_client.RookHooks.is_hooked("claude", ["claude", "--settings=/x/claude-settings.json"]))
        self.assertEqual(self.arguments(20, "codex"), [])
        with mock.patch.object(rook_link.subprocess, "run", side_effect=OSError("no ps")):
            self.assertIsNone(rook_link.PaneTyper.harness_arguments_under(10, "claude"))
            self.assertTrue(rook_link.PaneTyper.is_running_under(10, "claude"))


class PaneTyperTest(unittest.TestCase):
    """Typing into a pane of a tmux server of the test's own, never the user's."""

    def setUp(self) -> None:
        self._tmp = tempfile.mkdtemp(prefix="rk", dir="/tmp")
        self.addCleanup(shutil.rmtree, self._tmp, True)
        self.socket = os.path.join(self._tmp, "t.sock")
        environment = {key: value for key, value in os.environ.items() if not key.startswith("TMUX")}
        self.tmux = ["tmux", "-S", self.socket, "-f", "/dev/null"]
        subprocess.run([*self.tmux, "new-session", "-d", "-x", "120", "-y", "20", "cat"], check=True, env=environment)
        self.addCleanup(subprocess.run, [*self.tmux, "kill-server"], capture_output=True)
        self.pane = subprocess.run(
            [*self.tmux, "display-message", "-p", "#{pane_id}"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()

    def test_text_is_pasted_and_submitted(self) -> None:
        agent_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane=self.pane)
        rook_link.PaneTyper().type(agent_pane, "rook-d-1", "hello from rollrook")
        time.sleep(0.3)
        screen = subprocess.run(
            [*self.tmux, "capture-pane", "-p", "-t", self.pane],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        self.assertGreaterEqual(screen.count("hello from rollrook"), 2)

    def test_a_pane_tells_whether_its_agent_still_runs_under_its_shell(self) -> None:
        fake_claude = os.path.join(self._tmp, "claude")
        with open(fake_claude, "w", encoding="utf-8") as handle:
            handle.write("#!/bin/sh\nwhile :; do sleep 1; done\n")
        os.chmod(fake_claude, 0o755)
        agent_pane_id = subprocess.run(
            [*self.tmux, "new-window", "-d", "-P", "-F", "#{pane_id}", f"sh -c '{fake_claude}; exec cat'"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
        time.sleep(0.3)
        agent_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane=agent_pane_id)
        self.assertTrue(rook_link.PaneTyper().runs_agent(agent_pane))
        shell_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane=self.pane)
        self.assertFalse(rook_link.PaneTyper().runs_agent(shell_pane))
        gone_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane="%99")
        self.assertFalse(rook_link.PaneTyper().runs_agent(gone_pane))

    def test_a_window_opens_in_the_tmux_session_named_making_it_if_need_be(self) -> None:
        typer = rook_link.PaneTyper()
        first = typer.open_window(self.socket, self._tmp, "true", session_name="xplain-dev", window_name="xplain")
        second = typer.open_window(self.socket, self._tmp, "true", session_name="xplain-dev", window_name="again")
        listing = subprocess.run(
            [*self.tmux, "list-panes", "-a", "-F", "#{pane_id} #{session_name} #{window_name}"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.splitlines()
        self.assertIn(f"{first} xplain-dev xplain", listing)
        self.assertIn(f"{second} xplain-dev again", listing)

    def test_a_key_is_pressed_in_the_pane(self) -> None:
        agent_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane=self.pane)
        rook_link.PaneTyper().press(agent_pane, "x")
        time.sleep(0.3)
        screen = subprocess.run(
            [*self.tmux, "capture-pane", "-p", "-t", self.pane],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        self.assertIn("x", screen)

    def test_a_window_is_opened_and_its_command_run(self) -> None:
        pane = rook_link.PaneTyper().open_window(self.socket, self._tmp, "echo rook-opened-$((40+2))")
        time.sleep(0.8)
        screen = subprocess.run(
            [*self.tmux, "capture-pane", "-p", "-t", pane],
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        self.assertIn("rook-opened-42", screen)

    def test_a_gone_pane_fails(self) -> None:
        agent_pane = rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane="%99")
        with self.assertRaises(rook_link.RookLinkError):
            rook_link.PaneTyper().type(agent_pane, "rook-d-1", "hello")


class StubPaneTest(unittest.TestCase):
    """Stub agents in panes of a tmux server of the test's own, never the user's."""

    def setUp(self) -> None:
        self._tmp = tempfile.mkdtemp(prefix="rk", dir="/tmp")
        self.addCleanup(shutil.rmtree, self._tmp, True)
        self.socket = os.path.join(self._tmp, "t.sock")
        self.environment = {key: value for key, value in os.environ.items() if not key.startswith("TMUX")}
        self.environment["SHELL"] = "/bin/sh"
        self.tmux = ["tmux", "-S", self.socket, "-f", "/dev/null"]
        subprocess.run([*self.tmux, "new-session", "-d", "-x", "100", "-y", "12", "cat"], check=True, env=self.environment)
        self.addCleanup(subprocess.run, [*self.tmux, "kill-server"], capture_output=True)

    def stub(self, script: str) -> rook_client.AgentPane:
        """A pane running a stub agent that draws its screen and then reads what is typed."""
        path = os.path.join(self._tmp, f"stub{len(os.listdir(self._tmp))}.sh")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write(f"#!/bin/sh\n{script}\nexec cat\n")
        os.chmod(path, 0o755)
        pane = subprocess.run(
            [*self.tmux, "new-window", "-d", "-P", "-F", "#{pane_id}", path],
            capture_output=True,
            text=True,
            check=True,
            env=self.environment,
        ).stdout.strip()
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not self.screen(pane).strip():
            time.sleep(0.05)
        return rook_client.AgentPane(session_id=SESSION, harness="claude", tmux_socket=self.socket, pane=pane)

    def screen(self, pane: str) -> str:
        return subprocess.run(
            [*self.tmux, "capture-pane", "-p", "-t", pane],
            capture_output=True,
            text=True,
            check=True,
        ).stdout



class PaneInputTest(StubPaneTest):
    """Reading a harness's input line from a stub agent's pane."""

    def test_a_dim_placeholder_is_no_typed_text(self) -> None:
        agent_pane = self.stub(r"printf '> earlier prompt\n\033[0m\342\224\200\342\224\200\n> \033[7m \033[0m\033[2mTry \"fix lint\"\033[0m\n\342\224\200\342\224\200\n  \033[2m? for shortcuts\033[0m\n'")
        self.assertEqual(rook_link.PaneTyper().input_text(agent_pane), "")

    def test_a_grey_placeholder_in_a_frame_is_no_typed_text(self) -> None:
        agent_pane = self.stub(r"printf '\342\224\202 \033[1m\342\200\272\033[0m \033[38;5;245mAsk Codex to do anything\033[0m \342\224\202\n'")
        self.assertEqual(rook_link.PaneTyper().input_text(agent_pane), "")

    def test_text_typed_into_the_input_line_is_read(self) -> None:
        agent_pane = self.stub("printf '> '")
        subprocess.run([*self.tmux, "send-keys", "-t", agent_pane.pane, "-l", "half a thought"], check=True)
        time.sleep(0.3)
        self.assertEqual(rook_link.PaneTyper().input_text(agent_pane), "half a thought")

    def test_coloured_text_counts_as_typed(self) -> None:
        agent_pane = self.stub(r"printf '> \033[38;5;111m/compact\033[0m\n'")
        self.assertEqual(rook_link.PaneTyper().input_text(agent_pane), "/compact")

    def test_a_screen_with_no_input_line_says_none(self) -> None:
        agent_pane = self.stub("printf 'Do you trust this folder?\\n'")
        self.assertIsNone(rook_link.PaneTyper().input_text(agent_pane))


class TimerWakeTest(FakeRunaRtTest):
    """Waking an idle agent at its run's due time, with a stand-in runa-rt and a recording typer."""

    PROMPT = "[rook] a cookbook timer is due"

    def setUp(self) -> None:
        super().setUp()
        os.environ.pop("RUNA_RT_STATE_DIR", None)
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", str(self.home))
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.due_file = self.home / "due.json"
        patcher = mock.patch.dict(os.environ, {"FAKE_RUNA_RT_DUE": str(self.due_file)})
        patcher.start()
        self.addCleanup(patcher.stop)
        self.log = rook_client.RookRuntime.state_dir() / "runs" / "r1" / "events.jsonl"
        self.log.parent.mkdir(parents=True)
        self.typer = RecordingTyper()
        self.desk = rook_link.DeliveryDesk(self.typer)
        self.wake = rook_link.TimerWake(self.desk)
        self.now = time.time()
        self.due(self.now - 1)

    def due(self, at: float, session: str = SESSION) -> None:
        """Make run r1 due at a time, and grow its log as a new event would."""
        self.due_file.write_text(json.dumps([{"run": "r1", "session": session, "due_ms": int(at * 1000)}]))
        with self.log.open("a") as handle:
            handle.write("{}\n")

    def missed(self) -> list[list[str]]:
        return [call["argv"] for call in self.list_calls() if call["argv"][0] == "wake-missed"]

    def test_an_idle_agent_is_woken_once_for_a_due_time(self) -> None:
        self.wake.wake_due(self.now)
        self.assertEqual(self.typer.list_typed, [self.PROMPT])
        with self.log.open("a") as handle:
            handle.write("{}\n")
        for seconds in (1, 20, 60):
            self.wake.wake_due(self.now + seconds)
        self.assertEqual(self.typer.list_typed, [self.PROMPT])
        self.assertEqual(self.missed(), [])

    def test_a_due_time_left_standing_after_the_wake_is_given_up_with_a_warning(self) -> None:
        self.wake.wake_due(self.now)
        self.wake.wake_due(self.now + rook_link.TimerWake.WAKE_TAKEN_SECONDS + 1)
        self.assertEqual(self.typer.list_typed, [self.PROMPT])
        self.assertEqual(self.missed(), [["wake-missed", "--run", "r1", "--due-ms", str(int((self.now - 1) * 1000)), "--tries", "2"]])

    def test_a_new_due_time_wakes_the_agent_again(self) -> None:
        self.wake.wake_due(self.now)
        rook_client.AgentStateMemo.is_new(SESSION, "thinking")
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.due(self.now + 30)
        self.wake.wake_due(self.now + 10)
        self.assertEqual(len(self.typer.list_typed), 1)
        self.wake.wake_due(self.now + 31)
        self.assertEqual(self.typer.list_typed, [self.PROMPT, self.PROMPT])

    def test_a_busy_agent_is_not_woken_and_is_tried_again_later(self) -> None:
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.wake.wake_due(self.now)
        self.wake.wake_due(self.now + 5)
        self.assertEqual(self.typer.list_typed, [])
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.wake.wake_due(self.now + 10)
        self.assertEqual(self.typer.list_typed, [])
        self.wake.wake_due(self.now + 16)
        self.assertEqual(self.typer.list_typed, [self.PROMPT])

    def test_text_in_the_input_line_holds_the_wake_until_it_is_given_up(self) -> None:
        self.typer.input = "half a thought"
        at = self.now
        for wait in (0, *rook_link.TimerWake.LIST_WAKE_RETRY_SECONDS):
            at += wait
            self.wake.wake_due(at)
        self.assertEqual(self.typer.list_typed, [])
        self.assertEqual(len(self.missed()), 1)
        self.assertEqual(self.missed()[0][-2:], ["--tries", str(rook_link.TimerWake.WAKE_TRIES_MAX)])
        self.wake.wake_due(at + 3600)
        self.assertEqual(len(self.missed()), 1)

    def test_no_input_line_on_screen_holds_the_wake(self) -> None:
        self.typer.input = None
        self.wake.wake_due(self.now)
        self.assertEqual(self.typer.list_typed, [])

    def test_a_session_without_rooks_hooks_is_not_woken(self) -> None:
        self.typer.hooked = False
        self.wake.wake_due(self.now)
        self.assertEqual(self.typer.list_typed, [])

    def test_a_prompt_just_typed_in_holds_the_wake_until_the_agent_takes_it(self) -> None:
        self.desk.note_typed(SESSION)
        self.wake.wake_due(self.now)
        self.assertEqual(self.typer.list_typed, [])

    def test_nothing_is_typed_before_the_due_time(self) -> None:
        self.due(self.now + 60)
        self.wake.wake_due(self.now)
        self.assertEqual(self.typer.list_typed, [])

    def test_a_run_no_longer_due_is_dropped(self) -> None:
        rook_client.AgentStateMemo.is_new(SESSION, "working")
        self.wake.wake_due(self.now)
        self.due_file.write_text("[]")
        with self.log.open("a") as handle:
            handle.write("{}\n")
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        self.wake.wake_due(self.now + 600)
        self.assertEqual(self.typer.list_typed, [])
        self.assertEqual(self.missed(), [])

    def test_runa_rt_is_asked_again_only_once_a_log_grows(self) -> None:
        self.wake.wake_due(self.now)
        self.wake.wake_due(self.now + 1)
        self.assertEqual([call["argv"] for call in self.list_calls()], [["due"]])


class TimerWakePaneTest(StubPaneTest, FakeRunaRtTest):
    """The wake typed into a stub agent's pane, which records each line it is given."""

    def setUp(self) -> None:
        FakeRunaRtTest.setUp(self)
        StubPaneTest.setUp(self)
        os.environ.pop("RUNA_RT_STATE_DIR", None)
        self.received = os.path.join(self._tmp, "received")
        self.agent_pane = self.stub(f"printf '> '; while read line; do echo \"$line\" >> {self.received}; printf '> '; done")
        rook_client.AgentPane(
            session_id=SESSION,
            harness="claude",
            tmux_socket=self.socket,
            pane=self.agent_pane.pane,
        ).save()
        rook_client.AgentStateMemo.is_new(SESSION, "done")
        due_file = Path(self._tmp) / "due.json"
        due_file.write_text(json.dumps([{"run": "r1", "session": SESSION, "due_ms": int((time.time() - 1) * 1000)}]))
        log = rook_client.RookRuntime.state_dir() / "runs" / "r1" / "events.jsonl"
        log.parent.mkdir(parents=True)
        log.write_text("{}\n")
        patcher = mock.patch.dict(os.environ, {"FAKE_RUNA_RT_DUE": str(due_file)})
        patcher.start()
        self.addCleanup(patcher.stop)
        self.desk = rook_link.DeliveryDesk(rook_link.PaneTyper())
        patcher = mock.patch.object(self.desk, "is_hooked", return_value=True)
        patcher.start()
        self.addCleanup(patcher.stop)

    def lines_received(self) -> list[str]:
        time.sleep(0.5)
        if not os.path.exists(self.received):
            return []
        with open(self.received, encoding="utf-8") as handle:
            return handle.read().splitlines()

    def test_the_wake_reaches_an_idle_agent_once(self) -> None:
        wake = rook_link.TimerWake(self.desk)
        wake.wake_due()
        wake.wake_due()
        self.assertEqual(self.lines_received(), [rook_link.TimerWake.WAKE_PROMPT])

    def test_nothing_is_typed_over_what_the_user_is_typing(self) -> None:
        subprocess.run([*self.tmux, "send-keys", "-t", self.agent_pane.pane, "-l", "half a thought"], check=True)
        time.sleep(0.3)
        rook_link.TimerWake(self.desk).wake_due()
        self.assertEqual(self.lines_received(), [])
        self.assertEqual(rook_link.PaneTyper().input_text(self.agent_pane), "half a thought")


class RookLinkTest(QueueAndSendTest):
    """rook-link against a roost of the test's own."""

    def start_server(self):
        server = super().start_server()
        server.link.listen()
        thread = threading.Thread(target=server.link.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(server.link.shutdown)
        return server

    def wait_for(self, predicate, what: str) -> None:
        deadline = time.monotonic() + 5
        while not predicate():
            if time.monotonic() > deadline:
                self.fail(f"timed out waiting for {what}")
            time.sleep(0.05)

    def test_events_go_over_the_link_and_a_prompt_comes_back_typed(self) -> None:
        server = self.start_server()
        self.connect(server.bound_port())
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            self.hook(self.payload("SessionStart", cwd=str(self.home)))
        typer = RecordingTyper()
        typer.is_pane_running = True
        link = rook_link.RookLink(rook_link.DeliveryDesk(typer))
        thread = threading.Thread(target=link.run_once, args=(rook_client.Connection.load(),), daemon=True)
        thread.start()
        self.addCleanup(thread.join, 5)
        self.addCleanup(link.stop)
        agent_ref = ResourceRef("agent", SESSION)
        self.wait_for(lambda: server.default_space().resources.exists(agent_ref), "the agent to reach roost")
        self.wait_for(lambda: server.default_space().link.online_rooks() == ["studio"], "the rook to come online")
        delivery = server.default_space().link.send_to_agent(ResourceRef("person", "user"), SESSION, "run the tests")
        self.wait_for(lambda: server.default_space().deliveries.get(delivery.id).status == "delivered", "the delivery")
        self.assertEqual(typer.list_typed, ["run the tests"])



class LinkHandshakeTest(RookHomeTest):
    def open_with(self, map_connect: dict[str, object]) -> dict[str, str]:
        """The headers rook-link opens its WebSocket with, for a connection file."""
        (self.home / "config" / "rook" / "connect.json").write_text(json.dumps(map_connect))
        connection = rook_client.Connection.load()
        link = rook_link.RookLink(rook_link.DeliveryDesk(RecordingTyper()))
        with mock.patch.object(connection, "request", return_value={"link_port": 1}):
            with mock.patch.object(rook_link, "connect") as connect:
                link._open(connection)
        return connect.call_args.kwargs["additional_headers"]

    def test_the_link_names_the_connection_files_organization(self) -> None:
        map_headers = self.open_with({"base_url": "http://roost:8", "token": "rrk_m_x", "org": "o-abcdefghijklmnop"})
        self.assertEqual(map_headers, {"Authorization": "Bearer rrk_m_x", "X-Roost-Org": "o-abcdefghijklmnop"})

    def test_with_no_organization_the_link_sends_none(self) -> None:
        map_headers = self.open_with({"base_url": "http://roost:8", "token": "rrk_m_x", "org": ""})
        self.assertEqual(map_headers, {"Authorization": "Bearer rrk_m_x"})


class RunaRtDebugTest(FakeRunaRtTest):
    """runa-gdb's commands reaching the session's runa-rt run, the step it hands over typed into the pane."""

    def setUp(self) -> None:
        super().setUp()
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", str(self.home))
        self.typer = RecordingTyper()
        self.desk = rook_link.DeliveryDesk(self.typer)

    def debug(self, command: str, list_args: list[str]) -> dict[str, object]:
        self.desk.accept({
            "id": f"d-{command}",
            "agent_id": SESSION,
            "text": "",
            "sender": {"kind": "person", "id": "user"},
            "created_at": "2026-11-26T00:00:00.000+00:00",
            "kind": "caw",
            "options": {"command": command, "args": list_args},
        })
        with mock.patch.object(rook_client.AgentPane, "is_current", return_value=True):
            self.desk.process(accepts_prompts=True)
        return next(report for report in self.desk.unreported() if report["id"] == f"d-{command}")

    def test_going_on_types_the_next_step_and_reports_the_run(self) -> None:
        report = self.debug("continue", [])
        self.assertEqual(report["status"], "delivered")
        self.assertEqual(report["result"]["state"]["cookbook"], "pb")
        self.assertNotIn("instruction", report["result"])
        self.assertEqual(self.typer.list_typed, ["Go on."])
        self.assertEqual(self.list_calls()[-1]["argv"], ["debug", "--session", SESSION, "continue"])

    def test_an_answer_from_the_debugger_says_so(self) -> None:
        self.debug("answer", ["true"])
        self.assertEqual(
            self.list_calls()[-1]["argv"],
            ["debug", "--session", SESSION, "answer", "true", "--why", "answered from the debugger"],
        )

    def request(self, map_request: dict[str, object]) -> dict[str, object]:
        delivery_id = f"d-r{map_request['seq']}"
        self.desk.accept({
            "id": delivery_id,
            "agent_id": SESSION,
            "text": "",
            "sender": {"kind": "person", "id": "user"},
            "created_at": "2026-11-26T00:00:00.000+00:00",
            "kind": "caw",
            "options": {"command": "request", "request": map_request},
        })
        with mock.patch.object(rook_client.AgentPane, "is_current", return_value=True):
            self.desk.process(accepts_prompts=True)
        return next(report for report in self.desk.unreported() if report["id"] == delivery_id)

    def test_a_protocol_request_reports_its_exchange_and_types_the_agents_step(self) -> None:
        map_request = {"seq": 3, "type": "request", "command": "continue", "arguments": {"threadId": 1}}
        report = self.request(map_request)
        self.assertEqual(report["status"], "delivered")
        self.assertEqual(report["result"]["response"]["body"]["instruction"]["text"], "Step for 1.")
        self.assertEqual(report["result"]["events"][0]["event"], "continued")
        self.assertEqual(self.typer.list_typed, ["Step for 1."])
        self.assertEqual(self.list_calls()[-1]["argv"], ["debug-request", "--session", SESSION, "--json", json.dumps(map_request)])

    def test_a_subagents_step_is_not_typed_and_a_refused_request_fails_with_why(self) -> None:
        self.request({"seq": 4, "type": "request", "command": "continue", "arguments": {"threadId": 2}})
        self.assertEqual(self.typer.list_typed, [])
        report = self.request({"seq": 5, "type": "request", "command": "bogus"})
        self.assertEqual((report["status"], report["reason"]), ("failed", "no such request: bogus"))

    def ask(self, delivery_id: str, question: str) -> None:
        self.desk.accept({
            "id": delivery_id,
            "agent_id": SESSION,
            "text": "",
            "sender": {"kind": "person", "id": "user"},
            "created_at": "2026-11-29T00:00:00.000+00:00",
            "kind": "caw",
            "options": {"command": "request", "request": {
                "seq": 7, "type": "request", "command": "agentAsk", "arguments": {"question": question},
            }},
        })

    def process_until(self, delivery_id: str, status: str) -> dict[str, object]:
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            self.desk.process(accepts_prompts=True)
            map_report = next((report for report in self.desk.unreported() if report["id"] == delivery_id), None)
            if map_report is not None and map_report["status"] == status:
                return map_report
            time.sleep(0.02)
        self.fail(f"{delivery_id} never became {status}")

    def test_asking_a_copy_of_the_agent_waits_beside_the_link_and_types_nothing(self) -> None:
        release = self.home / "release-ask"
        with mock.patch.dict(os.environ, {"FAKE_RUNA_RT_ASK_RELEASE": str(release)}):
            self.ask("d-ask", "what do you not know?")
            started_at = time.monotonic()
            self.desk.process(accepts_prompts=True)
            self.assertLess(time.monotonic() - started_at, 2)
            [map_waiting] = self.desk.unreported()
            self.assertEqual(
                (map_waiting["status"], map_waiting["reason"]),
                ("waiting", "asking a copy of the agent"),
            )
            self.desk.mark_reported("d-ask")
            self.desk.process(accepts_prompts=True)
            self.assertEqual(self.desk.unreported(), [])
            release.touch()
            map_report = self.process_until("d-ask", "delivered")
        self.assertEqual(map_report["result"]["response"]["body"], {"answer": "I was never told.", "fork": "fork-1", "harness": "claude"})
        self.assertEqual(self.typer.list_typed, [])
        self.assertEqual(self.list_calls()[-1]["argv"][:3], ["debug-request", "--session", SESSION])

    def test_an_ask_that_fails_or_outlives_its_rook_link_fails_with_why(self) -> None:
        release = self.home / "release-ask"
        release.touch()
        with mock.patch.dict(os.environ, {"FAKE_RUNA_RT_ASK_RELEASE": str(release)}):
            self.ask("d-crash", "crash")
            self.desk.process(accepts_prompts=True)
            map_report = self.process_until("d-crash", "failed")
        self.assertEqual(map_report["reason"], "the store failed")
        self.ask("d-lost", "anything")
        map_record = json.loads(self.desk._path("d-lost").read_text())
        map_record["is_started"] = True
        self.desk._save(map_record)
        restarted = rook_link.DeliveryDesk(self.typer)
        restarted.process(accepts_prompts=True)
        map_report = next(report for report in restarted.unreported() if report["id"] == "d-lost")
        self.assertEqual(
            (map_report["status"], map_report["reason"]),
            ("failed", "rook-link restarted while it asked a copy of the agent"),
        )

    def test_a_session_runa_gdb_starts_runs_under_the_debugger(self) -> None:
        self.assertEqual(rook_link.DeliveryDesk.DESK_DEBUG_ENV, "RUNA_RT_MODE")


class RunLogForwarderTest(RookHomeTest):
    """Each runa-rt run's log going to roost as short program events, each line once."""

    def setUp(self) -> None:
        super().setUp()
        self.log = rook_client.RookRuntime.state_dir() / "runs" / "r1" / "events.jsonl"
        self.log.parent.mkdir(parents=True)
        span = {"span": {"start": {"line": 3, "column": 6}, "end": {"line": 3, "column": 20}}}
        self.list_lines = [
            {"seq": 1, "at_ms": 1795685881000, "thread": 0, "kind": "input",
             "input": {"type": "start", "options": {"session_id": SESSION, "cookbook": "pb", "mode": "debug"}}},
            {"seq": 2, "at_ms": 1795685881000, "thread": 0, "location": span, "kind": "told", "what": "question",
             "text": "Ready?", "prompt": "x" * 5000},
            {"seq": 3, "at_ms": 1795685882000, "thread": 0, "location": span, "kind": "answered", "question": "Ready?",
             "form": "yes", "answer": {"value": True, "why": "green", "by": "agent"}},
            {"seq": 4, "at_ms": 1795685882000, "thread": 0, "kind": "sh", "command": "make test",
             "result": {"ok": False, "out": "y" * 9000, "code": 2, "duration_ms": 10}},
        ]
        self.list_typed = [
            {"seq": 6, "at_ms": 1795685883000, "thread": 0, "kind": "slot_written", "frame": 1, "slot": 0, "name": "files",
             "value": {"type": "list", "items": [{"type": "str", "value": "a.rs"}, {"type": "int", "value": 2}]}, "by": "program"},
            {"seq": 7, "at_ms": 1795685883000, "thread": 0, "kind": "raised",
             "failure": {"kind": "KeyError", "message": "'k'", "cause": None}},
            {"seq": 8, "at_ms": 1795685883000, "thread": 0, "kind": "answered", "question": "Which?", "form": "choice",
             "answer": {"value": "minor", "why": "small", "by": "agent"}},
        ]
        self.log.write_text("".join(json.dumps(line) + "\n" for line in self.list_lines) + '{"seq": 5, "kin')

    def queued(self) -> list[dict[str, object]]:
        path = rook_client.RookPaths.queue_file()
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def test_whole_lines_go_once_each_short(self) -> None:
        self.assertEqual(rook_link.RunLogForwarder.forward(), 4)
        list_events = self.queued()
        self.assertEqual({event["verb"] for event in list_events}, {"program"})
        self.assertEqual({event["actor"]["id"] for event in list_events}, {SESSION})
        told, answered, sh = (event["detail"] for event in list_events[1:])
        self.assertEqual((told["kind"], told["line"], told["column"], told["text"], told["status"]), ("told", 3, 6, "Ready?", "waiting"))
        self.assertEqual((answered["outcome"], answered["why"], answered["mode"]), ("yes", "green", "debug"))
        self.assertEqual((sh["text"], sh["outcome"], sh["run"], sh["seq"]), ("make test", "exit 2", "r1", 4))
        self.assertLess(len(json.dumps(list_events)), 4000)
        self.assertEqual(rook_link.RunLogForwarder.forward(), 0)
        with self.log.open("a") as handle:
            handle.write('d": "finished"}\n')
        self.assertEqual(rook_link.RunLogForwarder.forward(), 1)
        self.assertEqual(self.queued()[-1]["detail"]["status"], "done")

    def test_typed_values_and_failures_go_in_a_few_words(self) -> None:
        self.log.write_text("".join(json.dumps(line) + "\n" for line in self.list_lines + self.list_typed))
        self.assertEqual(rook_link.RunLogForwarder.forward(), 7)
        written, raised, answered = (event["detail"] for event in self.queued()[-3:])
        self.assertEqual((written["text"], written["outcome"]), ("files", '["a.rs", "2"]'))
        self.assertEqual((raised["text"], raised["outcome"]), ("'k'", "KeyError"))
        self.assertEqual((answered["outcome"], answered["why"]), ("minor", "small"))

if __name__ == "__main__":
    unittest.main()


class CodeAgentAccountsTest(RookHomeTest):
    """The code agent accounts a rook reports: Claude Code's own and each `~/.claude-<name>` holding a
    sign-in, and Codex's, each with who it is signed in as and which it starts as."""

    def test_each_account_is_found_with_who_it_is_signed_in_as(self) -> None:
        home = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, home, True)
        (home / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": "me@example.com"}}))
        (home / ".claude-work").mkdir()
        (home / ".claude-work" / ".claude.json").write_text(json.dumps({"oauthAccount": {"emailAddress": "work@example.com"}}))
        (home / ".claude-empty").mkdir()
        (home / ".local" / "bin").mkdir(parents=True)
        (home / ".local" / "bin" / "claude").write_text("")
        (home / ".codex").mkdir()
        (home / ".codex" / "auth.json").write_text("{}")
        claims = base64.urlsafe_b64encode(json.dumps({"email": "team@example.com"}).encode()).decode().rstrip("=")
        (home / ".codex-team").mkdir()
        (home / ".codex-team" / "auth.json").write_text(json.dumps({"tokens": {"id_token": f"h.{claims}.s"}}))
        (home / ".codex-fresh").mkdir()
        (home / ".codex-fresh" / "config.toml").write_text("")
        (home / ".codex-junk").mkdir()
        with mock.patch.object(rook_link.shutil, "which", return_value=None):
            list_accounts = rook_link.rook_client.CodeAgentAccounts.discover(home)
        self.assertEqual(
            [(account["harness"], account["account"], account["email"], account["installed"], account["logged_in"]) for account in list_accounts],
            [
                ("claude", "", "me@example.com", True, True),
                ("claude", "~/.claude-work", "work@example.com", True, True),
                ("codex", "", "", False, True),
                ("codex", "~/.codex-fresh", "", False, False),
                ("codex", "~/.codex-team", "team@example.com", False, True),
            ],
        )

    def test_a_machine_without_claude_still_reports_its_own_account_signed_out(self) -> None:
        home = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, home, True)
        with mock.patch.object(rook_link.shutil, "which", return_value=None):
            self.assertEqual(rook_link.rook_client.CodeAgentAccounts.discover(home), [
                {"harness": "claude", "account": "", "email": "", "installed": False, "logged_in": False, "default": True, "primary": True},
            ])

    def test_each_harness_reports_its_default_and_the_primary_one_follows_the_last_made(self) -> None:
        (self.home / ".claude-work").mkdir()
        (self.home / ".claude-work" / ".claude.json").write_text("{}")
        (self.home / ".codex-team").mkdir()
        (self.home / ".codex-team" / "auth.json").write_text("{}")
        rook_link.rook_client.CodeAgentAccounts.make_default("claude", "~/.claude-work")
        rook_link.rook_client.CodeAgentAccounts.make_default("codex", "~/.codex-team")
        with mock.patch.object(rook_link.shutil, "which", return_value=None):
            list_accounts = rook_link.rook_client.CodeAgentAccounts.discover(self.home)
        self.assertEqual(
            [(account["account"], account["default"], account["primary"]) for account in list_accounts],
            [("", False, False), ("~/.claude-work", True, False), ("~/.codex-team", True, True)],
        )
        rook_link.rook_client.CodeAgentAccounts.make_default("claude", "~/.claude")
        self.assertEqual(rook_link.rook_client.RookConfig.default_account("claude"), "")
        self.assertEqual(rook_link.rook_client.RookConfig.default_harness(), "claude")
        with self.assertRaises(rook_link.rook_client.RookClientError):
            rook_link.rook_client.CodeAgentAccounts.make_default("codex", "~/.claude-work")
        shutil.rmtree(self.home / ".codex-team")
        with mock.patch.object(rook_link.shutil, "which", return_value=None):
            list_accounts = rook_link.rook_client.CodeAgentAccounts.discover(self.home)
        self.assertEqual([(account["account"], account["default"]) for account in list_accounts], [("", True), ("~/.claude-work", False)])


    def test_antigravitys_one_account_is_reported_where_agy_is_installed(self) -> None:
        home = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, home, True)
        (home / ".local" / "bin").mkdir(parents=True)
        (home / ".local" / "bin" / "agy").write_text("")
        rook_link.rook_client.CodeAgentAccounts.make_default("agy", "")
        with mock.patch.object(rook_link.shutil, "which", return_value=None), \
                mock.patch.object(rook_link.rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=False):
            list_accounts = rook_link.rook_client.CodeAgentAccounts.discover(home)
        self.assertEqual(list_accounts[-1], {
            "harness": "agy", "account": "", "email": "", "installed": True, "logged_in": False, "default": True, "primary": True,
        })
        log = home / ".gemini" / "antigravity-cli" / "cli.log"
        log.parent.mkdir(parents=True)
        log.write_text(
            "I1201 OAuth: authenticated successfully as old@example.com\n"
            "I1202 OAuth: authenticated successfully as new@example.com\nI1202 later\n"
        )
        with mock.patch.object(rook_link.rook_client.shutil, "which", return_value=None), \
                mock.patch.object(rook_link.rook_client.CodeAgentAccounts, "_is_agy_signed_in", return_value=True):
            self.assertEqual(rook_link.rook_client.CodeAgentAccounts.discover(home)[-1]["email"], "new@example.com")
        with self.assertRaises(rook_link.rook_client.RookClientError):
            rook_link.rook_client.CodeAgentAccounts.make_default("agy", "~/.gemini-work")
        with self.assertRaisesRegex(rook_link.rook_client.RookClientError, "/logout"):
            rook_link.rook_client.CodeAgentAccounts.sign_out("agy", "")
        with self.assertRaisesRegex(rook_link.RookLinkError, "running agy in a terminal"):
            rook_link.RookSignIn("agy", "")

    def test_antigravitys_sign_in_is_looked_up_in_the_keychain_without_reading_it(self) -> None:
        with mock.patch.object(rook_link.rook_client.platform, "system", return_value="Darwin"), \
                mock.patch.object(rook_link.shutil, "which", return_value="/usr/bin/security"), \
                mock.patch.object(rook_link.subprocess, "run") as run:
            run.return_value = subprocess.CompletedProcess(args=[], returncode=44)
            self.assertFalse(rook_link.rook_client.CodeAgentAccounts._is_agy_signed_in())
            run.return_value = subprocess.CompletedProcess(args=[], returncode=0)
            self.assertTrue(rook_link.rook_client.CodeAgentAccounts._is_agy_signed_in())
        self.assertEqual(run.call_args.args[0], ["/usr/bin/security", "find-generic-password", "-s", "gemini", "-a", "antigravity"])


FAKE_SIGNIN_CLAUDE = """#!/bin/sh
printf 'If the browser did not open, visit:\\r\\nhttps://claude.ai/oauth/authorize?x=1\\r\\nPaste code here if prompted > '
read code
if [ "$code" = "good-code" ] && [ "$CLAUDE_CONFIG_DIR" = "$HOME/.claude-work" ]; then echo "Login successful."; exit 0; fi
echo "OAuth error: Invalid code"
exit 1
"""


class RookSignInTest(AgentInPaneTest):
    """Signing an account in on the rook's machine, step by step, as roost carries the steps."""

    TEST_TIMEOUT_SECONDS = 10

    def setUp(self) -> None:
        super().setUp()
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        claude = bin_dir / "claude"
        claude.write_text(FAKE_SIGNIN_CLAUDE)
        claude.chmod(0o755)
        patcher = mock.patch.dict(os.environ, {"PATH": f"{bin_dir}:/usr/bin:/bin", "HOME": str(self.home)})
        patcher.start()
        self.addCleanup(patcher.stop)

    def process_until(self, delivery_id: str, is_done: object) -> dict[str, object]:
        deadline = time.time() + self.TEST_TIMEOUT_SECONDS
        while time.time() < deadline:
            self.desk.process(accepts_prompts=False)
            map_reports = {report["id"]: report for report in self.desk.unreported()}
            if delivery_id in map_reports and is_done(map_reports[delivery_id]):
                return map_reports[delivery_id]
            time.sleep(0.05)
        self.fail(f"{delivery_id} never got there")

    def test_an_account_signs_in_with_the_code_pasted_through_roost(self) -> None:
        self.desk.accept(self.delivery("d-1", "", kind="signin", options={"harness": "claude", "account": "~/.claude-work"}))
        waiting = self.process_until("d-1", lambda report: (report.get("progress") or {}).get("wants_code"))
        self.assertEqual((waiting["status"], waiting["progress"]["url"]), ("waiting", "https://claude.ai/oauth/authorize?x=1"))
        self.desk.mark_reported("d-1")
        self.desk.accept(self.delivery("d-22", "", kind="signin_code", options={"signin": "d-1", "code": "good-code"}))
        self.assertEqual(self.process_until("d-22", lambda report: report["status"] != "waiting")["status"], "delivered")
        self.assertEqual(self.process_until("d-1", lambda report: report["status"] != "waiting")["status"], "delivered")
        self.assertTrue(self.desk.is_accounts_stale)

    def test_an_account_signs_out_and_another_becomes_the_default_through_roost(self) -> None:
        claude = self.home / "bin" / "claude"
        claude.write_text('#!/bin/sh\n[ "$1 $2" = "auth logout" ] && [ "$CLAUDE_CONFIG_DIR" = "$HOME/.claude-work" ] && rm "$CLAUDE_CONFIG_DIR/.claude.json" && exit 0\necho "not signed in" >&2\nexit 1\n')
        (self.home / ".claude-work").mkdir()
        (self.home / ".claude-work" / ".claude.json").write_text("{}")
        self.desk.accept(self.delivery("d-1", "", kind="signout", options={"harness": "claude", "account": "~/.claude-work"}))
        self.desk.accept(self.delivery("d-22", "", kind="signout", options={"harness": "claude", "account": "~/.claude"}))
        self.desk.accept(self.delivery("d-333", "", kind="account_default", options={"harness": "claude", "account": "~/.claude-work"}))
        self.desk.process(accepts_prompts=False)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertFalse((self.home / ".claude-work" / ".claude.json").exists())
        self.assertEqual((self.outcome("d-22")["status"], self.outcome("d-22")["reason"]), ("failed", "not signed in"))
        self.assertEqual(self.outcome("d-333")["status"], "delivered")
        self.assertEqual(rook_link.rook_client.RookConfig.default_account("claude"), "~/.claude-work")
        self.assertTrue(self.desk.is_accounts_stale)

    def test_a_code_for_no_sign_in_under_way_fails(self) -> None:
        self.desk.accept(self.delivery("d-1", "", kind="signin_code", options={"signin": "d-9", "code": "x"}))
        self.desk.process(accepts_prompts=False)
        self.assertEqual(self.outcome("d-1")["status"], "failed")


class AutoUpdateTest(RookHomeTest):
    """rook-link's updates beside its loop: the toolset it tells roost, and starting again once a newer rook
    is installed here."""

    def setUp(self) -> None:
        super().setUp()
        patcher = mock.patch.dict(os.environ, {"ROOK_SITE": "http://127.0.0.1:9"})
        patcher.start()
        self.addCleanup(patcher.stop)

    def install_version(self, version: str) -> None:
        version_file = self.home / ".local" / "lib" / "runa-rt" / "VERSION"
        version_file.parent.mkdir(parents=True, exist_ok=True)
        version_file.write_text(version + "\n")

    def queued_events(self) -> list[dict[str, object]]:
        queue = self.home / "state" / "rook" / "events.jsonl"
        return [json.loads(line) for line in queue.read_text().splitlines()] if queue.exists() else []

    def test_the_toolset_is_told_with_the_accounts_and_again_when_it_changes(self) -> None:
        self.install_version("0.2.0")
        link = rook_link.RookLink(rook_link.DeliveryDesk(RecordingTyper()))
        with mock.patch.object(rook_link.shutil, "which", return_value=None):
            link.report_accounts_if_changed()
            link.report_accounts_if_changed()
            rook_link.rook_client.RookConfig.update({"auto_update": False})
            link.report_accounts_if_changed()
        list_details = [event["detail"] for event in self.queued_events()]
        self.assertEqual(
            [(detail["version"], detail["auto_update"]) for detail in list_details],
            [("0.2.0", True), ("0.2.0", False)],
        )
        self.assertTrue(all("accounts" in detail for detail in list_details))

    def test_rook_link_starts_again_once_a_newer_rook_is_installed_and_no_update_runs(self) -> None:
        self.install_version("0.2.0")
        list_restarts: list[bool] = []
        updates = rook_link.AutoUpdate(lambda: list_restarts.append(True))
        self.assertFalse(updates.is_newer_installed())
        self.install_version("0.2.1")
        lock_handle = rook_link.rook_client.RookUpdater.lock()
        self.assertFalse(updates.is_newer_installed())
        lock_handle.close()
        self.assertTrue(updates.is_newer_installed())
        with mock.patch.object(rook_link.rook_client.RookUpdater, "update", side_effect=AssertionError("no check once installed")):
            updates._watch()
        self.assertEqual(list_restarts, [True])

    def test_a_check_that_fails_is_logged_and_the_watch_goes_on(self) -> None:
        self.install_version("0.2.0")
        updates = rook_link.AutoUpdate(lambda: None)
        with mock.patch.object(rook_link.rook_client.RookUpdater, "update", side_effect=rook_link.rook_client.RookClientError("site down")):
            updates.check_now()
        self.assertIn("update check failed: site down", (self.home / "state" / "rook" / "update.log").read_text())


GH_STATUS_JSON = json.dumps({"hosts": {"github.com": [
    {"state": "success", "active": True, "host": "github.com", "login": "octocat", "tokenSource": "keyring"},
    {"state": "error", "active": False, "host": "github.com", "login": "hubot", "tokenSource": "keyring"},
]}})

GH_STATUS_TEXT = """github.com
  ✓ Logged in to github.com account octocat (keyring)
  - Active account: false
  - Git operations protocol: https
  - Token: gho_************************************

  ✓ Logged in to github.com account hubot (keyring)
  - Active account: true
  - Git operations protocol: https
"""

FAKE_GH = """#!/bin/sh
echo "$*" >> "$HOME/gh-calls"
case "$*" in
"auth status --hostname github.com --json hosts")
  if [ -n "$GH_FAKE_NO_JSON" ]; then echo "unknown flag: --json" >&2; exit 1; fi
  cat "$HOME/gh-status.json"; exit 0;;
"auth status --hostname github.com")
  cat "$HOME/gh-status.txt"; exit 0;;
"auth logout --hostname github.com --user octocat"|"auth switch --hostname github.com --user octocat"|"auth setup-git --hostname github.com")
  exit 0;;
"auth login --hostname github.com --web --git-protocol https --skip-ssh-key")
  [ "$BROWSER" = true ] && [ "$GH_BROWSER" = true ] || { echo "a browser would open"; exit 3; }
  printf '? Authenticate Git with your GitHub credentials? (Y/n) \033[6n'
  read answer
  case "$answer" in *"[24;80R"*) ;; *) echo "the terminal never said where its cursor is"; exit 4;; esac
  printf '\\n! First copy your one-time code: ABCD-1234\\n'
  printf 'Press Enter to open https://github.com/login/device in your browser... '
  read enter
  echo "pressed" > "$HOME/gh-pressed"
  while [ ! -e "$HOME/gh-approved" ]; do sleep 0.05; done
  if [ "$(cat "$HOME/gh-approved")" = "deny" ]; then echo "error: access denied"; exit 1; fi
  printf '\\342\\234\\223 Authentication complete.\\n\\342\\234\\223 Logged in as octocat\\n'
  exit 0;;
esac
echo "no account matched: $*" >&2
exit 1
"""


class GitHubTest(AgentInPaneTest):
    """A fake gh on PATH that records what it is asked and answers from canned files."""

    TEST_TIMEOUT_SECONDS = 10

    def setUp(self) -> None:
        super().setUp()
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        gh = bin_dir / "gh"
        gh.write_text(FAKE_GH)
        gh.chmod(0o755)
        (self.home / "gh-status.json").write_text(GH_STATUS_JSON)
        (self.home / "gh-status.txt").write_text(GH_STATUS_TEXT)
        patcher = mock.patch.dict(os.environ, {"PATH": f"{bin_dir}:/usr/bin:/bin"})
        patcher.start()
        self.addCleanup(patcher.stop)

    def calls(self) -> list[str]:
        path = self.home / "gh-calls"
        return path.read_text().splitlines() if path.exists() else []

    def process_until(self, delivery_id: str, is_done: object) -> dict[str, object]:
        deadline = time.time() + self.TEST_TIMEOUT_SECONDS
        while time.time() < deadline:
            self.desk.process(accepts_prompts=False)
            map_reports = {report["id"]: report for report in self.desk.unreported()}
            if delivery_id in map_reports and is_done(map_reports[delivery_id]):
                return map_reports[delivery_id]
            time.sleep(0.05)
        self.fail(f"{delivery_id} never got there")


class GitHubAccountsTest(GitHubTest):
    """The GitHub accounts gh knows, told to roost beside the code agent accounts."""

    def test_each_account_gh_knows_is_told_with_the_active_one_in_front(self) -> None:
        self.assertEqual(rook_link.rook_client.GitHubCli.accounts(), [
            {"harness": "github", "account": "octocat", "email": "octocat", "installed": True, "logged_in": True, "default": True, "primary": False},
            {"harness": "github", "account": "hubot", "email": "hubot", "installed": True, "logged_in": True, "default": False, "primary": False},
        ])

    def test_a_gh_without_json_is_read_from_its_text(self) -> None:
        with mock.patch.dict(os.environ, {"GH_FAKE_NO_JSON": "1"}):
            list_accounts = rook_link.rook_client.GitHubCli.accounts()
        self.assertEqual([(account["account"], account["default"]) for account in list_accounts], [("octocat", False), ("hubot", True)])
        self.assertEqual(self.calls()[-1], "auth status --hostname github.com")

    def test_an_old_gh_with_one_account_has_it_active(self) -> None:
        list_accounts = rook_link.rook_client.GitHubCli.parse_status_text(
            "github.com\n  ✓ Logged in to github.com as octocat (oauth_token)\n  ✓ Git operations for github.com configured to use https protocol.\n"
        )
        self.assertEqual([(account["account"], account["default"]) for account in list_accounts], [("octocat", True)])
        self.assertEqual(rook_link.rook_client.GitHubCli.parse_status_text("You are not logged into any GitHub hosts."), [])

    def test_no_gh_no_accounts_and_no_answer_mean_no_github_entries(self) -> None:
        (self.home / "gh-status.json").write_text('{"hosts":{}}')
        self.assertEqual(rook_link.rook_client.GitHubCli.accounts(), [])
        (self.home / "gh-status.json").write_text("not json")
        (self.home / "gh-status.txt").write_text("You are not logged into any GitHub hosts.\n")
        self.assertEqual(rook_link.rook_client.GitHubCli.accounts(), [])
        with mock.patch.object(rook_link.rook_client.subprocess, "run", side_effect=subprocess.TimeoutExpired("gh", 10)):
            self.assertEqual(rook_link.rook_client.GitHubCli.accounts(), [])
        with mock.patch.dict(os.environ, {"PATH": "/usr/bin:/bin"}):
            self.assertIsNone(rook_link.rook_client.GitHubCli.find())
            self.assertEqual(rook_link.rook_client.GitHubCli.accounts(), [])

    def test_the_report_carries_the_github_accounts_and_is_told_again_when_the_active_one_changes(self) -> None:
        link = rook_link.RookLink(rook_link.DeliveryDesk(RecordingTyper()))
        link.report_accounts_if_changed()
        link.report_accounts_if_changed()
        (self.home / "gh-status.json").write_text(GH_STATUS_JSON.replace("true", "TRUE").replace("false", "true").replace("TRUE", "false"))
        link.report_accounts_if_changed()
        queue = self.home / "state" / "rook" / "events.jsonl"
        list_details = [json.loads(line)["detail"] for line in queue.read_text().splitlines()]
        self.assertEqual(len(list_details), 2)
        self.assertEqual(
            [[(account["account"], account["default"]) for account in detail["accounts"] if account["harness"] == "github"] for detail in list_details],
            [[("octocat", True), ("hubot", False)], [("octocat", False), ("hubot", True)]],
        )

    def test_an_account_signs_out_and_another_goes_in_front_through_roost(self) -> None:
        self.desk.accept(self.delivery("d-1", "", kind="signout", options={"harness": "github", "account": "octocat"}))
        self.desk.accept(self.delivery("d-22", "", kind="account_default", options={"harness": "github", "account": "octocat"}))
        self.desk.accept(self.delivery("d-333", "", kind="signout", options={"harness": "github", "account": "nobody"}))
        self.desk.accept(self.delivery("d-4444", "", kind="signout", options={"harness": "github", "account": "--all"}))
        self.desk.process(accepts_prompts=False)
        self.assertEqual(self.outcome("d-1")["status"], "delivered")
        self.assertEqual(self.outcome("d-22")["status"], "delivered")
        self.assertEqual((self.outcome("d-333")["status"], self.outcome("d-333")["reason"]), ("failed", "no account matched: auth logout --hostname github.com --user nobody"))
        self.assertEqual(self.outcome("d-4444")["status"], "failed")
        self.assertEqual(self.calls(), [
            "auth logout --hostname github.com --user octocat",
            "auth switch --hostname github.com --user octocat",
            "auth setup-git --hostname github.com",
            "auth logout --hostname github.com --user nobody",
        ])
        self.assertTrue(self.desk.is_accounts_stale)
        self.assertNotIn("default_accounts", json.loads((self.home / "config" / "rook" / "config.json").read_text()))


class GitHubSignInTest(GitHubTest):
    """Signing a GitHub account in with gh's device flow, as roost carries the steps."""

    def test_the_page_and_code_are_reported_and_git_is_set_up_once_approved(self) -> None:
        self.desk.accept(self.delivery("d-1", "", kind="signin", options={"harness": "github", "account": ""}))
        waiting = self.process_until("d-1", lambda report: (report.get("progress") or {}).get("device_code"))
        self.assertEqual((waiting["status"], waiting["reason"]), ("waiting", "signing in"))
        self.assertEqual(waiting["progress"], {"url": "https://github.com/login/device", "device_code": "ABCD-1234", "wants_code": False})
        deadline = time.time() + self.TEST_TIMEOUT_SECONDS
        while not (self.home / "gh-pressed").exists() and time.time() < deadline:
            self.desk.process(accepts_prompts=False)
            time.sleep(0.05)
        self.assertTrue((self.home / "gh-pressed").exists())
        (self.home / "gh-approved").write_text("ok")
        done = self.process_until("d-1", lambda report: report["status"] != "waiting")
        self.assertEqual((done["status"], done["reason"]), ("delivered", "signed in"))
        self.assertEqual(self.calls()[-1], "auth setup-git --hostname github.com")
        self.assertTrue(self.desk.is_accounts_stale)

    def test_a_denied_sign_in_fails_with_ghs_last_line(self) -> None:
        self.desk.accept(self.delivery("d-1", "", kind="signin", options={"harness": "github", "account": ""}))
        self.process_until("d-1", lambda report: (report.get("progress") or {}).get("device_code"))
        (self.home / "gh-approved").write_text("deny")
        done = self.process_until("d-1", lambda report: report["status"] != "waiting")
        self.assertEqual((done["status"], done["reason"]), ("failed", "error: access denied"))
        self.assertNotIn("auth setup-git --hostname github.com", self.calls())

    def test_the_progress_is_read_from_ghs_real_output(self) -> None:
        signin = rook_link.GitHubSignIn.__new__(rook_link.GitHubSignIn)
        signin._lock = threading.Lock()
        signin._failure = ""
        signin._output = (
            "\x1b[0;33m!\x1b[0m First copy your one-time code: \x1b[1mF1E2-D3C4\x1b[0m\r\n"
            "Press Enter to open https://github.com/login/device in your browser... "
        )
        self.assertEqual(signin.progress(), {"url": "https://github.com/login/device", "device_code": "F1E2-D3C4", "wants_code": False})

    def test_a_missing_gh_is_installed_first_and_a_failed_install_fails_the_sign_in(self) -> None:
        os.environ["PATH"] = "/usr/bin:/bin"
        started = threading.Event()
        release = threading.Event()

        def install() -> str:
            started.set()
            release.wait(self.TEST_TIMEOUT_SECONDS)
            raise rook_link.rook_client.RookClientError("could not download gh: offline")

        with mock.patch.object(rook_link.rook_client.GitHubCli, "install", side_effect=install):
            self.desk.accept(self.delivery("d-1", "", kind="signin", options={"harness": "github", "account": ""}))
            installing = self.process_until("d-1", lambda report: report.get("reason") == "installing the GitHub command line")
            self.assertEqual(installing["status"], "waiting")
            release.set()
            done = self.process_until("d-1", lambda report: report["status"] != "waiting")
        self.assertTrue(started.is_set())
        self.assertEqual((done["status"], done["reason"]), ("failed", "could not download gh: offline"))


class GitHubInstallTest(RookHomeTest):
    """Installing the pinned gh release for this user from a fake release on disk."""

    VERSION = "9.9.9"

    def setUp(self) -> None:
        super().setUp()
        self.release = self.home / "release"
        (self.release / f"v{self.VERSION}").mkdir(parents=True)
        for name, value in (
            ("GITHUB_VERSION", self.VERSION),
            ("GITHUB_RELEASES_URL", self.release.as_uri()),
        ):
            patcher = mock.patch.object(rook_link.rook_client.GitHubCli, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def publish(self, system: str, machine: str, checksum: str | None = None) -> str:
        """Put a release archive for a platform and its checksums file in the fake release."""
        asset = rook_link.rook_client.GitHubCli.GITHUB_ASSETS[(system, machine)].format(version=self.VERSION)
        top = asset.removesuffix(".zip").removesuffix(".tar.gz")
        script = b"#!/bin/sh\necho gh version 9.9.9\n"
        archive = self.release / f"v{self.VERSION}" / asset
        if asset.endswith(".zip"):
            with zipfile.ZipFile(archive, "w") as zipped:
                zipped.writestr(f"{top}/LICENSE", "MIT")
                zipped.writestr(f"{top}/bin/gh", script)
        else:
            with tarfile.open(archive, "w:gz") as tarred:
                info = tarfile.TarInfo(f"{top}/bin/gh")
                info.size = len(script)
                info.mode = 0o755
                tarred.addfile(info, io.BytesIO(script))
        digest = checksum or hashlib.sha256(archive.read_bytes()).hexdigest()
        (self.release / f"v{self.VERSION}" / f"gh_{self.VERSION}_checksums.txt").write_text(
            f"{'0' * 64}  gh_{self.VERSION}_linux_armv6.tar.gz\n{digest}  {asset}\n"
        )
        return asset

    def install_on(self, system: str, machine: str) -> str:
        with mock.patch.object(rook_link.rook_client.platform, "system", return_value=system), \
                mock.patch.object(rook_link.rook_client.platform, "machine", return_value=machine):
            return rook_link.rook_client.GitHubCli.install()

    def test_a_verified_release_is_unpacked_under_rooks_data_and_linked_into_local_bin(self) -> None:
        self.publish("Linux", "amd64")
        linked = self.install_on("Linux", "x86_64")
        link = self.home / ".local" / "bin" / "gh"
        self.assertEqual(linked, str(link))
        self.assertEqual(Path(os.readlink(link)), self.home / ".local" / "share" / "rook" / "gh" / self.VERSION / "bin" / "gh")
        self.assertEqual(subprocess.run([str(link)], capture_output=True, text=True).stdout, "gh version 9.9.9\n")
        with mock.patch.dict(os.environ, {"PATH": "/usr/bin:/bin"}):
            self.assertEqual(rook_link.rook_client.GitHubCli.find(), str(link))
        self.assertEqual(self.install_on("Linux", "x86_64"), str(link))

    def test_macos_takes_its_architectures_zip(self) -> None:
        self.publish("Darwin", "arm64")
        link = Path(self.install_on("Darwin", "arm64"))
        self.assertEqual(subprocess.run([str(link)], capture_output=True, text=True).stdout, "gh version 9.9.9\n")

    def test_a_release_that_does_not_match_its_checksum_is_not_installed(self) -> None:
        self.publish("Linux", "arm64", checksum="f" * 64)
        with self.assertRaisesRegex(rook_link.rook_client.RookClientError, "does not match its checksum"):
            self.install_on("Linux", "aarch64")
        self.assertFalse((self.home / ".local" / "bin" / "gh").exists())
        self.assertFalse((self.home / ".local" / "share" / "rook" / "gh" / self.VERSION / "bin" / "gh").exists())

    def test_a_gh_rook_did_not_install_is_left_alone_and_an_unknown_platform_refused(self) -> None:
        self.publish("Linux", "amd64")
        link = self.home / ".local" / "bin" / "gh"
        link.parent.mkdir(parents=True)
        link.symlink_to(self.home / "elsewhere" / "gh")
        with self.assertRaisesRegex(rook_link.rook_client.RookClientError, "leaving it alone"):
            self.install_on("Linux", "x86_64")
        self.assertEqual(Path(os.readlink(link)), self.home / "elsewhere" / "gh")
        with self.assertRaisesRegex(rook_link.rook_client.RookClientError, "no release for FreeBSD"):
            self.install_on("FreeBSD", "x86_64")

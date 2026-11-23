import importlib.machinery
import importlib.util
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock
from rook.tests.test_rook_client import SESSION, RookHomeTest, rook_client
from rook.tests.test_rook_link import TMUX_SOCKET
from roost.cawlang import CawProgram  # noqa: E402


def load_rook_caw() -> object:
    sys.modules["rook_client"] = rook_client
    path = Path(__file__).resolve().parents[1] / "bin" / "rook-caw"
    loader = importlib.machinery.SourceFileLoader("rook_caw", str(path))
    spec = importlib.util.spec_from_loader("rook_caw", loader)
    module = importlib.util.module_from_spec(spec)
    sys.modules["rook_caw"] = module
    loader.exec_module(module)
    return module


rook_caw = load_rook_caw()

ISSUES = '''
rule "be brief, and leave \\\\cite\\{\\} empty"
task fix
  let issues = ask list "Which issues are open?"
  for issue in issues
    do "Reproduce {issue}."
    if ask "Did {issue} reproduce?"
      do "Fix {issue}."
    else
      do "Note the versions for {issue}."
start fix
'''


class CawRunTest(RookHomeTest):
    """A program run step by step, as the agent finishes each turn and answers each question."""

    def setUp(self) -> None:
        super().setUp()
        self.project = tempfile.mkdtemp()

    def run_of(self, source: str) -> object:
        return rook_caw.CawRun.start(SESSION, "pb", CawProgram.parse(source), self.project, "use")

    def trace_kinds(self) -> list[str]:
        path = rook_caw.CawRun.trace_path_of(SESSION)
        return [json.loads(line)["kind"] for line in path.read_text().splitlines()]

    def test_a_task_loops_branches_and_asks_as_it_goes(self) -> None:
        run = self.run_of(ISSUES)
        self.assertIn("Which issues are open?", run.next_step())
        self.assertIn("rook-caw answer --item", run.next_step())
        run.answer({"value": ["#1", "#2"], "why": "gh issue list"})
        self.assertIn("Reproduce #1.", run.next_step())
        self.assertIn("Did #1 reproduce?", run.next_step())
        run.answer({"value": True, "why": "same crash"})
        self.assertIn("Fix #1.", run.next_step())
        self.assertIn("Reproduce #2.", run.next_step())
        self.assertIn("Did #2 reproduce?", run.next_step())
        with self.assertRaises(rook_caw.CawError):
            run.answer({"value": ["wrong"], "why": "x"})
        run.answer({"value": False, "why": "works here"})
        self.assertIn("Note the versions for #2.", run.next_step())
        self.assertIsNone(run.next_step())
        self.assertEqual(run.map_state["status"], "done")
        self.assertEqual(self.trace_kinds()[:4], ["started", "asked", "answered", "set"])
        self.assertIn("finished", self.trace_kinds())
        self.assertEqual(run.rules, ["be brief, and leave \\cite{} empty"])

    def test_a_question_left_unanswered_is_asked_again_then_given_up(self) -> None:
        run = self.run_of('task t\n  if ask "Ready?"\n    do "Go."\nstart t\n')
        self.assertIn("Ready?", run.next_step())
        for _ in range(rook_caw.CawRun.RUN_REMINDERS_MAX):
            self.assertIn("You have not answered yet", run.next_step())
        self.assertIsNone(run.next_step())
        self.assertEqual(run.map_state["status"], "error")

    def test_commands_decide_and_an_edit_sets_a_handler_off(self) -> None:
        source = '''
on edit "src/**" if sh "test -f marker"
  let check = sh "echo checked; exit 3"
  if not check.ok
    do "The check said {check.out} with {check.code}."
task t
  while sh "test ! -f done" max 2
    do "Work."
    break
  run other
  do "Back from the run."
task other
  stop
start t
'''
        run = self.run_of(source)
        self.assertIn("Work.", run.next_step())
        self.assertIn("Back from the run.", run.next_step())
        self.assertIsNone(run.next_step())
        run.note_tool("Edit", {"file_path": os.path.join(self.project, "src", "a", "b.py")})
        self.assertIsNone(run.next_step())
        Path(self.project, "marker").write_text("")
        run.note_tool("Write", {"file_path": os.path.join(self.project, "docs", "x.md")})
        self.assertIsNone(run.next_step())
        run.note_tool("Edit", {"file_path": os.path.join(self.project, "src", "a", "b.py")})
        instruction = run.next_step()
        self.assertIn("The check said checked\n with 3.", instruction)
        self.assertIsNone(run.next_step())

    def test_globs_match_within_and_across_directories(self) -> None:
        self.assertTrue(rook_caw.CawRun.matches("src/**", "src/a/b.py", is_path=True))
        self.assertTrue(rook_caw.CawRun.matches("src/*.py", "src/a.py", is_path=True))
        self.assertFalse(rook_caw.CawRun.matches("src/*.py", "src/a/b.py", is_path=True))
        self.assertTrue(rook_caw.CawRun.matches("python3 *", "python3 scripts/x.py", is_path=False))

    def test_a_breakpoint_pauses_a_debug_run(self) -> None:
        run = rook_caw.CawRun.start(SESSION, "pb", CawProgram.parse('task t\n  do "One."\n  do "Two."\nstart t\n'), self.project, "debug")
        run.map_state["breakpoints"] = [3]
        self.assertIn("One.", run.next_step())
        self.assertIsNone(run.next_step())
        self.assertEqual(run.map_state["status"], "paused")


class CawDebuggerTest(RookHomeTest):
    """rook-gdb's commands on a run, and rook-link carrying them out from roost."""

    def setUp(self) -> None:
        super().setUp()
        self.project = tempfile.mkdtemp()
        program = CawProgram.parse('task t\n  let n = "1"\n  do "One {n}."\n  do "Two."\nstart t\n')
        self.run = rook_caw.CawRun.start(SESSION, "pb", program, self.project, "debug")

    def command(self, name: str, *list_args: str) -> dict[str, object]:
        result = rook_caw.CawDebugger.run_command(self.run, name, list(list_args))
        self.run.save()
        return result

    def test_breakpoints_stop_the_run_and_step_and_continue_move_it_on(self) -> None:
        self.command("break", "3")
        self.assertIsNone(self.run.next_step())
        state = self.command("inspect")["state"]
        self.assertEqual((state["status"], state["frames"][0]["line"], state["frames"][0]["scope"]), ("paused", 3, {"n": "1"}))
        self.command("set", "n", '"9"')
        result = self.command("step")
        self.assertIn("One 9.", result["instruction"])
        self.assertIsNone(self.run.next_step())
        self.assertEqual(self.run.map_state["status"], "paused")
        self.command("clear", "3")
        self.assertIn("Two.", self.command("continue")["instruction"])
        self.assertIsNone(self.run.next_step())
        self.assertEqual(self.run.map_state["status"], "done")

    def test_a_statement_that_asks_stops_at_its_breakpoint_once(self) -> None:
        program = CawProgram.parse('task t\n  if ask "Ready?"\n    do "Go."\nstart t\n')
        self.run = rook_caw.CawRun.start(SESSION, "pb", program, self.project, "debug")
        self.command("break", "2")
        self.assertIsNone(self.run.next_step())
        self.assertIn("Ready?", self.command("continue")["instruction"])
        self.run.answer({"value": True, "why": "yes"})
        self.assertIn("Go.", self.run.next_step())

    def test_a_run_in_use_mode_refuses_the_debugger_but_shows_itself(self) -> None:
        self.run.map_state["mode"] = "use"
        self.assertEqual(self.command("inspect")["state"]["mode"], "use")
        with self.assertRaises(rook_caw.CawError):
            self.command("break", "3")

    def test_rook_link_carries_a_command_out_and_types_the_next_step(self) -> None:
        from rook.tests.test_rook_link import RecordingTyper, rook_link
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", self.project)
        self.command("break", "3")
        self.assertIsNone(self.run.next_step())
        self.run.save()
        typer = RecordingTyper()
        desk = rook_link.DeliveryDesk(typer)
        desk.accept({
            "id": "d-1",
            "agent_id": SESSION,
            "text": "",
            "sender": {"kind": "person", "id": "user"},
            "created_at": "2026-11-23T00:00:00.000+00:00",
            "kind": "caw",
            "options": {"command": "continue", "args": []},
        })
        desk.process(accepts_prompts=True)
        [report] = desk.unreported()
        self.assertEqual(report["status"], "delivered")
        self.assertEqual(report["result"]["state"]["status"], "running")
        self.assertEqual(len(typer.list_typed), 1)
        self.assertIn("One 1.", typer.list_typed[0])


class CawHookTest(RookHomeTest):
    """The session's hooks moving its program on, and the agent answering from its pane."""

    def setUp(self) -> None:
        super().setUp()
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", str(self.home))
        rook_client.AgentStateMemo.is_new(SESSION, "idle")
        resolved = rook_client.RookPaths.state_dir() / "playbooks" / "pb.json"
        resolved.parent.mkdir(parents=True, exist_ok=True)
        resolved.write_text(json.dumps({"id": "pb", "program": CawProgram.parse(ISSUES)}))
        patcher = mock.patch.object(rook_caw.CawSession, "playbook_of_pane", return_value="pb")
        patcher.start()
        self.addCleanup(patcher.stop)

    def hook(self, map_payload: dict[str, object]) -> str:
        stdout = io.StringIO()
        with mock.patch.object(sys, "stdin", io.StringIO(json.dumps({"session_id": SESSION, "cwd": str(self.home), **map_payload}))), \
                mock.patch.object(sys, "stdout", stdout), \
                mock.patch.object(rook_client.RookClient, "start_sender"):
            self.assertEqual(rook_client.RookClient.hook("claude"), 0)
        return stdout.getvalue()

    def test_the_rules_come_with_a_prompt_and_the_steps_with_each_stop(self) -> None:
        output = json.loads(self.hook({"hook_event_name": "UserPromptSubmit", "prompt": "go"}))
        self.assertIn("- be brief, and leave \\cite{} empty", output["hookSpecificOutput"]["additionalContext"])
        self.assertEqual(self.hook({"hook_event_name": "UserPromptSubmit", "prompt": "again"}), "")
        output = json.loads(self.hook({"hook_event_name": "SessionStart", "source": "compact"}))
        self.assertIn("- be brief", output["hookSpecificOutput"]["additionalContext"])
        output = json.loads(self.hook({"hook_event_name": "Stop"}))
        self.assertEqual(output["decision"], "block")
        self.assertIn("Which issues are open?", output["reason"])
        stdout = io.StringIO()
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}), mock.patch.object(sys, "stdout", stdout):
            self.assertEqual(rook_caw.main(["answer", "--item", "#7", "--why", "listed"]), 0)
        output = json.loads(self.hook({"hook_event_name": "Stop"}))
        self.assertIn("Reproduce #7.", output["reason"])


if __name__ == "__main__":
    unittest.main()

from __future__ import annotations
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
from host.tests.test_rook_client import HAS_ROOST, SESSION, RookHomeTest, rook_client
from host.tests.test_rook_link import TMUX_SOCKET


class CawFixture:
    """CawLang programs as roost's cawlang.py parsed them, kept beside the tests so they run without roost;
    with roost there, its parser is used, and `CAW_FIXTURE_RECORD=1` writes what it parsed back."""

    FIXTURE_PATH = Path(__file__).resolve().parent / "fixtures" / "caw_programs.json"
    map_recorded: dict[str, object] = {}

    @classmethod
    def parse(cls, source: str) -> dict[str, object]:
        if HAS_ROOST:
            from roost.cawlang import CawProgram as RoostCawProgram
            program = RoostCawProgram.parse(source)
            if os.environ.get("CAW_FIXTURE_RECORD"):
                cls.map_recorded[source] = program
                cls.FIXTURE_PATH.parent.mkdir(exist_ok=True)
                map_kept = json.loads(cls.FIXTURE_PATH.read_text()) if cls.FIXTURE_PATH.exists() else {}
                cls.FIXTURE_PATH.write_text(json.dumps({**map_kept, **cls.map_recorded}, indent=1, sort_keys=True) + "\n")
            return program
        return json.loads(cls.FIXTURE_PATH.read_text())[source]


CawProgram = CawFixture


def load_rook_caw() -> object:
    sys.modules["rook_client"] = rook_client
    path = Path(__file__).resolve().parents[1] / "bin" / "rook-caw-legacy"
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
        self.assertEqual(run.map_state["status"], "done")
        self.assertIn("unanswered", self.trace_kinds())

    def test_a_task_brings_its_rules_and_its_inner_tasks_for_as_long_as_it_runs(self) -> None:
        run = self.run_of(
            'rule "top"\n'
            'task release\n'
            '  rule "no dirty tags"\n'
            '  task check\n'
            '    rule "slow tests too"\n'
            '    do "Run the tests."\n'
            '  run check\n'
            '  do "Tag it."\n'
            'start release\n'
        )
        step = run.next_step()
        self.assertIn("Task release begins; until it ends, also keep to:\n- no dirty tags", step)
        self.assertIn("Task release.check begins; until it ends, also keep to:\n- slow tests too", step)
        self.assertIn("Run the tests.", step)
        in_force = run.rules_in_force()
        self.assertIn("- top", in_force)
        self.assertIn("While task release runs:\n- no dirty tags", in_force)
        self.assertIn("While task release.check runs:\n- slow tests too", in_force)
        step = run.next_step()
        self.assertIn("Task release.check has ended; these rules no longer apply:\n- slow tests too", step)
        self.assertIn("Tag it.", step)
        self.assertNotIn("slow tests too", run.rules_in_force())
        self.assertIsNone(run.next_step())
        self.assertIn("Task release has ended", run.take_notices())
        self.assertEqual(run.rules_in_force(), "- top")

    def test_defers_run_last_first_as_a_task_ends_and_its_caller_reads_the_error(self) -> None:
        source = (
            'let stage = "rc1"\n'
            'task release\n'
            '  defer do "Delete tmp."\n'
            '  defer\n'
            '    if error\n'
            '      do "Report: {error}"\n'
            '  if not ask "Do the tests pass?"\n'
            '    fail "the tests failed on {stage}"\n'
            '  do "Tag it."\n'
            'task main\n'
            '  run release\n'
            '  if error\n'
            '    do "The release failed: {error}"\n'
            '  do "Done."\n'
            'start main\n'
        )
        run = self.run_of(source)
        self.assertIn("Do the tests pass?", run.next_step())
        run.answer({"value": False, "why": "two fail"})
        self.assertIn("Report: the tests failed on rc1", run.next_step())
        self.assertIn("Delete tmp.", run.next_step())
        self.assertIn("The release failed: the tests failed on rc1", run.next_step())
        self.assertIn("Done.", run.next_step())
        self.assertIsNone(run.next_step())
        self.assertIn("failed", self.trace_kinds())
        rook_caw.CawRun.trace_path_of(SESSION).unlink()
        run = self.run_of(source)
        run.next_step()
        run.answer({"value": True, "why": "all pass"})
        self.assertIn("Tag it.", run.next_step())
        self.assertIn("Delete tmp.", run.next_step())
        self.assertIn("Done.", run.next_step())
        self.assertIsNone(run.next_step())

    def test_an_error_or_a_stop_ends_its_task_through_its_defers(self) -> None:
        run = self.run_of(
            'task broken\n'
            '  defer do "Clean up after {error}."\n'
            '  for item in "not a list"\n'
            '    do "{item}"\n'
            '  do "Never."\n'
            'task stopping\n'
            '  defer do "Clean up the stop."\n'
            '  if true\n'
            '    stop\n'
            '  do "Never either."\n'
            'task main\n'
            '  run broken\n'
            '  run stopping\n'
            '  do "Error now: [{error}]"\n'
            'start main\n'
        )
        self.assertIn("Clean up after for walks a list", run.next_step())
        self.assertIn("Clean up the stop.", run.next_step())
        self.assertIn("Error now: []", run.next_step())
        self.assertIsNone(run.next_step())

    SHIP = (
        'rule "be brief"\n'
        'task ship\n'
        '  task check\n'
        '    rule "run the slow tests too"\n'
        '    if ask "Is the build clean?"\n'
        '      do "Run the tests."\n'
        '    return "all pass"\n'
        '  let job = async run check\n'
        '  do "Write the changelog."\n'
        '  wait job\n'
        '  do "Check said: {job.result} [{job.error}]"\n'
        'start ship\n'
    )

    def subagent_transcript(self, step: str) -> str:
        job = step.split("[rook job ", 1)[1].split("]", 1)[0]
        path = Path(self.project) / "agent.jsonl"
        path.write_text(json.dumps({"type": "user", "message": {"content": f"[rook job {job}]"}}) + "\n")
        return str(path)

    def test_an_async_task_runs_in_a_subagent_rook_drives_and_wait_takes_its_return(self) -> None:
        run = self.run_of(self.SHIP)
        run.map_state["harness"] = "claude"
        step = run.next_step()
        self.assertIn("Start a subagent in the background", step)
        self.assertIn("[rook job j1 of cookbook pb]", step)
        transcript = self.subagent_transcript(step)
        self.assertIn("Write the changelog.", run.next_step())
        self.assertIn("Wait for the subagents running ship.check to finish", run.next_step())
        self.assertIsNone(run.next_step())
        job = run.job_of_agent("agent-7", transcript)
        first = job.next_step()
        self.assertIn("Standing rules of the cookbook:\n- be brief", first)
        self.assertIn("- run the slow tests too", first)
        self.assertIn("rook-caw answer --job j1 yes", first)
        job.answer({"value": True, "why": "it built"})
        self.assertIn("Run the tests.", job.next_step())
        self.assertIsNone(job.next_step())
        self.assertEqual((run.map_state["jobs"]["j1"]["status"], run.map_state["jobs"]["j1"]["result"]), ("done", "all pass"))
        self.assertEqual(run.job_of_agent("agent-7", transcript).job_id, "j1")
        self.assertIn("Check said: all pass []", run.next_step())
        self.assertIsNone(run.next_step())

    def test_without_subagents_an_async_task_runs_in_turn(self) -> None:
        run = self.run_of(self.SHIP)
        run.map_state["harness"] = "codex"
        self.assertIn("Is the build clean?", run.next_step())
        run.answer({"value": False, "why": "warnings"})
        self.assertIn("Write the changelog.", run.next_step())
        self.assertIn("Check said: all pass []", run.next_step())

    def test_a_task_waits_for_its_subagents_before_its_defers(self) -> None:
        run = self.run_of(
            'task ship\n'
            '  defer do "Clean up."\n'
            '  async run lint\n'
            '  do "Write the changelog."\n'
            'task lint\n'
            '  do "Lint."\n'
            'start ship\n'
        )
        run.map_state["harness"] = "claude"
        transcript = self.subagent_transcript(run.next_step())
        self.assertIn("Write the changelog.", run.next_step())
        self.assertIn("Wait for the subagents running lint", run.next_step())
        self.assertIsNone(run.next_step())
        job = run.job_of_agent("agent-8", transcript)
        self.assertIn("Lint.", job.next_step())
        self.assertIsNone(job.next_step())
        self.assertIn("Clean up.", run.next_step())

    def test_a_subagent_that_stops_early_fails_its_job(self) -> None:
        run = self.run_of(self.SHIP)
        transcript = self.subagent_transcript(run.next_step())
        with mock.patch.object(rook_caw.CawSession, "run_for_hook", return_value=run):
            rook_caw.CawHook.note_harness(run, "claude")
            self.assertIn("Is the build clean?", rook_caw.CawHook.subagent_stop(SESSION, self.project, "agent-9", transcript, ""))
            run.job("j1").map_state["status"] = "running"
            run.job("j1").map_state["pending"] = None
            run.job("j1").map_state["stack"][-1]["index"] = 0
            with mock.patch.object(rook_caw.CawRun, "next_step", return_value=None):
                self.assertEqual(rook_caw.CawHook.subagent_stop(SESSION, self.project, "agent-9", transcript, "gave up"), "")
        self.assertEqual(run.map_state["jobs"]["j1"]["error"], "the subagent stopped before its task ended")
        self.assertEqual(run.map_state["jobs"]["j1"]["result"], "gave up")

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
    """runa-gdb's commands on a run, and rook-link carrying them out from roost."""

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
        from host.tests.test_rook_link import RecordingTyper, rook_link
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
    """The session's hooks moving on a program rook-caw started before rook moved to runa-rt, and the agent
    answering from its pane."""

    def setUp(self) -> None:
        super().setUp()
        with mock.patch.dict(os.environ, {"TMUX": f"{TMUX_SOCKET},1,0", "TMUX_PANE": "%1"}):
            rook_client.AgentPane.record(SESSION, "claude", str(self.home))
        rook_client.AgentStateMemo.is_new(SESSION, "idle")
        resolved = rook_client.RookPaths.state_dir() / "cookbooks" / "pb.json"
        resolved.parent.mkdir(parents=True, exist_ok=True)
        resolved.write_text(json.dumps({"id": "pb", "program": CawProgram.parse(ISSUES)}))
        for owner in (rook_caw.CawSession, rook_client.CookbookRun):
            patcher = mock.patch.object(owner, "cookbook_of_pane", return_value="pb")
            patcher.start()
            self.addCleanup(patcher.stop)
        self.start_legacy(ISSUES)

    def start_legacy(self, source: str) -> None:
        rook_caw.CawRun.start(SESSION, "pb", CawProgram.parse(source), str(self.home), "use").save()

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

    def test_a_subagent_running_a_job_is_kept_going_with_its_steps(self) -> None:
        self.start_legacy(CawRunTest.SHIP)
        output = json.loads(self.hook({"hook_event_name": "Stop"}))
        self.assertIn("[rook job j1 of cookbook pb]", output["reason"])
        transcript = self.home / "agent-j1.jsonl"
        transcript.write_text(json.dumps({"type": "user", "message": {"content": "[rook job j1 of cookbook pb] ..."}}) + "\n")
        output = json.loads(self.hook({
            "hook_event_name": "SubagentStop",
            "agent_id": "agent-1",
            "agent_type": "general-purpose",
            "agent_transcript_path": str(transcript),
            "last_assistant_message": "ready",
        }))
        self.assertEqual(output["decision"], "block")
        self.assertIn("Is the build clean?", output["reason"])
        self.assertIn("rook-caw answer --job j1", output["reason"])


if __name__ == "__main__":
    unittest.main()


class CawLegacyHandOverTest(RookHomeTest):
    """A run rook-caw finished, or one of a cookbook the pane no longer follows, is rook-caw's no more."""

    def test_only_a_running_run_of_the_panes_cookbook_stays_with_rook_caw(self) -> None:
        run = rook_caw.CawRun.start(SESSION, "pb", CawProgram.parse('task t\n  do "One."\nstart t\n'), str(self.home), "use")
        run.save()
        self.assertTrue(rook_client.LegacyCawRun.is_active(SESSION, "pb"))
        self.assertFalse(rook_client.LegacyCawRun.is_active(SESSION, "other"))
        run.map_state["status"] = "done"
        run.save()
        self.assertFalse(rook_client.LegacyCawRun.is_active(SESSION))

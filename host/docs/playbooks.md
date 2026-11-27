# Playbooks

A playbook is a named set of skills plus the standing instructions that go with
them. The server holds the index; the skill files are fetched from their own git
repositories, pinned to a commit, and installed into the project you are working
in.

```bash
# the server holds the index — see server/API.md for the full CRUD surface
curl -sH "Authorization: Bearer $TOKEN" "$BASE/v1/skills" \
  -d '{"source": "owner/repo@review/security", "name": "security-review",
       "description": "what to check before shipping"}'
curl -sH "Authorization: Bearer $TOKEN" "$BASE/v1/playbooks" \
  -d '{"name": "Backend review", "prompt": "Follow the loaded conventions.",
       "skills": ["github-com-owner-repo-review-security"]}'

# on a client
rook-playbook list
rook-playbook install backend-review
rook-playbook uninstall
```

Starting an agent in a rook pane offers you a playbook in a popup; `Ctrl+t` `p`
raises the same picker, so you can change a pane's playbook with an agent already
running in it. The agent is told on its next turn. When the playbook's program
starts a task that takes parameters, the picker then asks for a value for each,
one line of text apiece, and keeps them on the pane (`@rook-playbook-args`, as
JSON) for the run to start with; taking another playbook clears them. A run that
cannot start, as one missing a value, is shown to the user as the next turn starts.

The same works from anywhere roost reaches: `rook playbook <agent> <playbook> [text]`
asks the agent's rook to load the playbook into the agent's project in place of the
one its pane follows, then types the text, if any, as a prompt; inside an agent's
pane it goes as that agent, which may do it only to a teammate. Raven proposes it
(`rook-client propose playbook`) for the user to approve in RollRook. The load runs on
the rook in the background, so fetching skills never holds up other deliveries.

`rook-client propose edit-playbook <playbook> --lines N-M` proposes replacing lines of a
playbook's RookLang program with the text on its standard input (or `--text`). It checks
the lines against the program roost holds and has roost compile the edited program
(`POST /v1/playbooks/check`), refusing one that does not parse, so the user is only
offered a program that runs; RollRook saves it once they take it.

## Where skills are installed

Per project, never globally, because the agents disagree about where to look and
there is no one directory all of them scan.

| Agent | Directory | |
|---|---|---|
| Claude Code | `<project>/.claude/skills/` | |
| codex | `<project>/.agents/skills/` | scanned from the working directory up to the repository root; `.codex/skills` is its old path and is no longer read |
| gemini-cli | `<project>/.agents/skills/` | its documented alias for the same standard, so it shares codex's copy |

`<project>` is the git repository root when there is one, so a skill installed
from a subdirectory is visible from anywhere in the project. Switching playbooks
removes the previous set; a skill you put there by hand is never touched.

Which playbook a pane follows, and whether its agent has been told, is kept in
tmux pane options where tmux has them (3.0 and later). Older tmux has none, so
there `rook-playbook` keeps them in a file per pane under
`~/.local/state/rook/pane-options/`, named for the tmux server and the pane, and
sweeps the files of servers no longer running; and the picker, a popup from tmux
3.2, opens in a pane split off below instead. An install whose pane cannot keep
the playbook fails rather than reporting it loaded.

## How the agent is told

Claude Code and codex both inject a hook's `additionalContext` into the model at
`SessionStart` and `UserPromptSubmit`, and that is what carries the playbook's
prompt and the roster of what was loaded. **gemini-cli has no hook system**, so it
gets the skill files and nothing else — it will discover them, but it is not told
the playbook's instructions.

The roster names each skill's on-disk directory rather than relying on the agent
noticing a directory that changed after it started.

## Versions

Each skill entry records the commits its ref has pointed at. A playbook pins each
skill one of three ways, and the difference matters:

| Pin | |
|---|---|
| `latest` (the default) | re-resolved every time the playbook is loaded, so you get what upstream has now |
| a branch or tag | re-resolved every time, because a ref is a pointer that moves |
| a commit | never moves |

Upstream is consulted when a playbook is loaded — when an agent session starts, or
when you pick one with `Ctrl+t` `p`. Nothing polls in the background.

Fetched trees are cached by commit under `~/.local/share/rook/skills/`, so
switching back to a playbook you have used before costs no network at all.

## Private repositories

A skill in a private repository installs like any other once the user registers a token for the repository's host in RollRook (Settings, Roost, Git Credentials), which keeps it on roost (../../server/API.md#git-credentials). Before fetching a skill from a repository reached over `https`, `rook-playbook` asks roost for the token of its host and hands it to git through its environment and a helper on git's command line, for those fetches alone: it is never written to disk here and never shows in a process listing. A repository reached over ssh uses the machine's own keys.

# Cookbooks

A cookbook is a named set of skills plus the standing instructions that go with
them, often with a Runa program ([runa.md](runa.md)). Cookbooks and skills live in
RollRook on the user's Mac, each user managing their own. Whenever a cookbook is
needed on a rook (a cookbook loaded into an agent, a session started on one, a
skill given to a new agent), RollRook packs it with its skills into a bundle and
sends it with that load or start; roost relays the bundle to the rook and drops it
once the delivery is delivered or has failed for good. A rook never fetches a skill
itself and needs no GitHub access. It keeps the last copy of each cookbook it was
sent, so a cookbook can be loaded again, from the picker as well, without RollRook.

```bash
rook-cookbook list                       # the cookbooks this rook has been sent
rook-cookbook install backend-review     # from the copy this rook keeps
rook-cookbook install backend-review --bundle backend-review.tar.gz
rook-cookbook uninstall
```

Starting an agent in a rook pane offers you a cookbook in a popup, from those this
rook has been sent; `Ctrl+t` `p` raises the same picker, so you can change a pane's
cookbook with an agent already running in it. The agent is told on its next turn. When the cookbook's program
starts a task that takes parameters, the picker then asks for a value for each,
one line of text apiece, showing each one's type and default; an empty line
leaves a parameter with a default at its default. It keeps them on the pane (`@rook-cookbook-args`, as
JSON) for the run to start with, which reads each by its parameter's annotation;
taking another cookbook clears them. A run that cannot start, as one missing a
value or given one its type does not read, is shown to the user as the next turn starts.

The same works from anywhere roost reaches: `rook cookbook <agent> <cookbook> [text]`
asks the agent's rook to load the cookbook into the agent's project in place of the
one its pane follows, then types the text, if any, as a prompt, which the cookbook's
run takes as its own prompt ([runa.md](runa.md#running-a-program)); inside an agent's
pane it goes as that agent, which may do it only to a teammate. Sent this way, with
no bundle, it loads the copy the rook kept, and fails on a rook never sent that
cookbook. Raven proposes it (`rook-client propose cookbook`) for the user to approve
in RollRook, which sends the cookbook as it is on the Mac. The load runs on the rook
in the background, so it never holds up other deliveries.

`rook-client propose edit-cookbook <cookbook> --lines N-M` proposes replacing lines of a
cookbook's Runa program with the text on its standard input (or `--text`). It checks
the lines against the program roost holds and has roost compile the edited program
(`POST /v1/cookbooks/check`), refusing one that does not parse, so the user is only
offered a program that runs; RollRook saves it once they take it. It works only for a
cookbook roost still holds from before cookbooks moved to RollRook.

## The bundle

A gzip tar of:

| Path | |
|---|---|
| `cookbook.json` | `format` (1), `id`, `name`, `description`, `prompt`, `entry`, `source` (the entry module's text), `runa_bin` (the compiled program, or null), and `skills`, each a `name`, `description` and `folder` |
| `cookbook/` | the cookbook's own files; absent for a session started with skills alone, whose `cookbook.json` has an empty `id` |
| `skills/<folder>/` | each skill's files, its `SKILL.md` among them |

Only plain files and folders are taken: a bundle holding a link, an absolute path
or a path that climbs out of it with `..` is refused. `rook-cookbook install <id>
--delivery <delivery> --sha256 <hex>` fetches a delivery's bundle from roost
(`GET /v1/messages/<delivery>/bundle`, with the rook's own token) and checks it is
the one RollRook sent; `--bundle <file>` takes one on disk. Either replaces the
rook's copy of the cookbook, kept under `~/.local/state/rook/cookbooks/<id>/`, with
`cookbook.json` beside it as `<id>.json`, which the hooks read to tell the agent and
rook-client reads the compiled program from. With neither, the install takes that
copy, and fails with `cookbook <id> has not been sent to this rook; load it from
RollRook` when there is none. Every skill must be in what was sent before anything
in the project changes; an install that cannot finish leaves the project and the
pane as they were. With `--result <file>` it also writes what it came to as
`{"status": "installed" | "failed", "reason": "..."}`, which rook-link reads for a
spawn that installs before its agent starts ([link.md](link.md)).

## Where skills are installed

Per project, never globally, because the agents disagree about where to look and
there is no one directory all of them scan.

| Agent | Directory | |
|---|---|---|
| Claude Code | `<project>/.claude/skills/` | |
| codex | `<project>/.agents/skills/` | scanned from the working directory up to the repository root; `.codex/skills` is its old path and is no longer read |
| Antigravity (`agy`) | `<project>/.agents/skills/` | the workspace's skills, so it shares codex's copy |

`<project>` is the git repository root when there is one, so a skill installed
from a subdirectory is visible from anywhere in the project. Switching cookbooks
removes the previous set; a skill you put there by hand is never touched.

Which cookbook a pane follows, and whether its agent has been told, is kept in
tmux pane options where tmux has them (3.0 and later). Older tmux has none, so
there `rook-cookbook` keeps them in a file per pane under
`~/.local/state/rook/pane-options/`, named for the tmux server and the pane, and
sweeps the files of servers no longer running; and the picker, a popup from tmux
3.2, opens in a pane split off below instead. An install whose pane cannot keep
the cookbook fails rather than reporting it loaded.

## How the agent is told

Claude Code and codex both inject a hook's `additionalContext` into the model at
`SessionStart` and `UserPromptSubmit`, and that is what carries the cookbook's
prompt and the roster of what was loaded. Antigravity takes the same text as a
system message its `SessionStart` and `PreInvocation` hooks add to the
conversation (`injectSteps`); it has no event for a prompt, so its context hook
runs before each model call and says the cookbook once, as the others do.

The roster names each skill's on-disk directory rather than relying on the agent
noticing a directory that changed after it started.

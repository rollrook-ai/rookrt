# Cookbooks

A cookbook is a named set of skills plus the standing instructions that go with
them. The server holds the index; the skill files are fetched from their own git
repositories, pinned to a commit, and installed into the project you are working
in.

```bash
# the server holds the index — see server/API.md for the full CRUD surface
curl -sH "Authorization: Bearer $TOKEN" "$BASE/v1/skills" \
  -d '{"source": "owner/repo@review/security", "name": "security-review",
       "description": "what to check before shipping"}'
curl -sH "Authorization: Bearer $TOKEN" "$BASE/v1/cookbooks" \
  -d '{"name": "Backend review", "prompt": "Follow the loaded conventions.",
       "skills": ["github-com-owner-repo-review-security"]}'

# on a client
rook-cookbook list
rook-cookbook install backend-review
rook-cookbook uninstall
```

Starting an agent in a rook pane offers you a cookbook in a popup; `Ctrl+t` `p`
raises the same picker, so you can change a pane's cookbook with an agent already
running in it. The agent is told on its next turn. When the cookbook's program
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
pane it goes as that agent, which may do it only to a teammate. Raven proposes it
(`rook-client propose cookbook`) for the user to approve in RollRook. The load runs on
the rook in the background, so fetching skills never holds up other deliveries.

`rook-client propose edit-cookbook <cookbook> --lines N-M` proposes replacing lines of a
cookbook's Runa program with the text on its standard input (or `--text`). It checks
the lines against the program roost holds and has roost compile the edited program
(`POST /v1/cookbooks/check`), refusing one that does not parse, so the user is only
offered a program that runs; RollRook saves it once they take it.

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

## Versions

Each skill entry records the commits its ref has pointed at. A cookbook pins each
skill one of three ways, and the difference matters:

| Pin | |
|---|---|
| `latest` (the default) | re-resolved every time the cookbook is loaded, so you get what upstream has now |
| a branch or tag | re-resolved every time, because a ref is a pointer that moves |
| a commit | never moves |

Upstream is consulted when a cookbook is loaded — when an agent session starts, or
when you pick one with `Ctrl+t` `p`. Nothing polls in the background.

Fetched trees are cached by commit under `~/.local/share/rook/skills/`, so
switching back to a cookbook you have used before costs no network at all.

## Private repositories

A skill in a private repository installs like any other once the user registers a token for the repository's host in RollRook (Settings, Roost, Git Credentials), which keeps it on roost (../../server/API.md#git-credentials). Before fetching a skill from a repository reached over `https`, `rook-cookbook` asks roost for the token of its host and hands it to git through its environment and a helper on git's command line, for those fetches alone: it is never written to disk here and never shows in a process listing. A repository reached over ssh uses the machine's own keys.

## Fetching without anyone at the keyboard

A cookbook is often installed where no one can answer a prompt: by rook-link before a new session's agent starts, or into a running agent's project. Every git command `rook-cookbook` runs to fetch a skill therefore asks nothing of anyone: `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS` and `SSH_ASKPASS` empty, `GCM_INTERACTIVE=never` for Git Credential Manager, ssh in batch mode with a 15-second connect timeout (`-o BatchMode=yes -o ConnectTimeout=15 -o StrictHostKeyChecking=accept-new`, added to any `GIT_SSH_COMMAND` already set, so a host never seen before is trusted as typing yes would, and a changed host key fails), standard input from `/dev/null`, and each fetch bounded to two minutes (`timeout`, else `perl`'s alarm). The whole install gives up after ten minutes. A machine with no credentials for a private repository fails at once instead of waiting for a username that never comes.

Every skill is fetched before anything in the project changes. When one cannot be, the install fails, leaving the project and the pane as they were, and says which repository could not be read and why, from `rook-client github-access --explain` (below): `could not install cookbook marsrover-optimization: needs GitHub access to mars-compute-ai/MarsRover: no credentials on this machine`. With `--result <file>` it also writes what it came to as `{"status": "installed" | "failed", "reason": "..."}`. A spawn that installs a cookbook first runs the install in the new window before its agent, with `--result`, and rook-link holds the delivery `waiting` (`installing cookbook <id> in pane %N before <harness> starts`) until the file says how it went: `delivered` as the agent starts, or `failed` with the install's reason and the agent never started, the window left at a shell showing the error ([link.md](link.md)). A cookbook loaded into a running agent fails its delivery with the same reason.

## Checking access to repositories

`rook-client github-access <repo>...` reads each repository's head with `git ls-remote` exactly as an install would fetch it (the same environment, the token roost holds for an `https` repository's host, else this machine's own git credentials and ssh keys), and prints one JSON object of each repository's status by the name it was given, its reasons on standard error, one line each. It exits 0 when every repository can be read, 1 otherwise. RollRook runs it over ssh to test a machine before installing a cookbook on it; it needs only `python3` and `git`, not a running rook-link or a roost.

```bash
$ rook-client github-access mars-compute-ai/MarsRover octocat/Hello-World
{"mars-compute-ai/MarsRover": "no-credentials", "octocat/Hello-World": "ok"}
mars-compute-ai/MarsRover: needs GitHub access to mars-compute-ai/MarsRover: no credentials on this machine (gh is not signed in: run gh auth login, then gh auth setup-git)
```

A repository is `owner/repo` on GitHub (read over `https`), `github.com/owner/repo`, or any git URL. Each status is one of:

| Status | |
|---|---|
| `ok` | it can be read |
| `no-credentials` | the host asked for credentials and this machine has none, or none its ssh server accepts (`Permission denied (publickey)`); GitHub answers a private repository and one that does not exist alike, so a missing repository read without credentials shows here too |
| `denied` | the credentials given were refused, or a host key changed |
| `not-found` | the host says there is no such repository, or the credentials given cannot see it |
| `unreachable` | the host could not be reached, or gave no answer in 30 seconds |
| `error` | anything else; the reason carries git's last line |

`--explain <repo>` prints the one repository's reason alone, or `ok`; `rook-cookbook` uses it to say why a fetch failed. When `gh` is installed and a GitHub repository needs credentials, the reason says whether `gh` is signed in and how to have git use it. Before rook is installed at all, the same answer comes from `GIT_TERMINAL_PROMPT=0 GIT_SSH_COMMAND="ssh -o BatchMode=yes" git ls-remote <url> HEAD </dev/null`, read by its exit status and its last line.

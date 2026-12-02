# rook

<img src="./docs/screenshot.png" />

> A simple tool to keep your coding agents running

Its command is `runa-rt`, which also runs cookbooks' [Runa](docs/runa.md) programs; `rook` is another name for it, kept for a while.

## Install

```bash
curl -fsSL https://rollrook.com/install.sh | bash

# or name this machine's agents up front (they go by <name>/<tab>)
curl -fsSL https://rollrook.com/install.sh | bash -s -- --name studio
```

This installs the latest rook for macOS on Apple silicon or Linux (x86_64, aarch64): the `runa-rt` command and
its host scripts, the Runa runtime, runa-gdb and runa-cc, and on a machine not yet connected offers to sign it
in to roost with `runa-rt login` ([signing in](docs/link.md#signing-in)). From then on it keeps itself up to date: rook-link
checks rollrook.com every hour and installs a newer release, keeping the machine's name and its roost
connection ([updates](docs/link.md#updates); `"auto_update": false` in `~/.config/rook/config.json` turns
this off). `runa-rt update` installs a newer one now, `runa-rt update --check` only says whether there is
one, and `runa-rt version` says which one is here.

From a checkout, `bash host/setup.sh` builds the binaries with cargo instead, and is not updated on its own (runa-gdb and runa-cc from their
checkouts beside this one); `RUNA_RT_BIN`, `RUNA_GDB_BIN` and `RUNA_CC_BIN` install ones you built. A release's
bundles come from `scripts/bundle.sh`, and are published with rollrook-site's `deploy/publish.sh`.

## Usage

```bash
# create a session and attach to it
runa-rt new <name>

# attach to an existing session
runa-rt attach <name>

# list sessions
runa-rt ls

# kill a session by name
runa-rt kill <name>

# kill the session you're in
runa-rt exit

# start Claude Code, Codex or Antigravity in a tab as one of rook's agents, with rook's hooks
runa-rt claude
runa-rt codex
runa-rt agy

# sign this machine in to roost, approving it in the browser (--roost <url> for another roost)
runa-rt login

# or connect with a token already in hand (--tls for HTTPS)
runa-rt connect <host> <port> --token <token> --tls

# stop uploading
runa-rt disconnect

# read and change the server's agents, skills, cookbooks and memories
runa-rt resource ls --kind agent
runa-rt resource get cookbook backend-review
runa-rt resource update memory <id> --attr text="use cursors, not offsets"

# see every agent's state, those waiting on you first, and what one did lately
runa-rt agent status
runa-rt agent tail <agent>

# send another agent a message, and check the live link
runa-rt message <agent> "the api is up"
runa-rt link

# whether this machine is ready to run agents, and can read the repositories its cookbooks need
rook-client doctor
rook-client github-access mars-compute-ai/MarsRover
```

Only agents rook starts run its hooks: those `runa-rt claude`, `runa-rt codex` and `runa-rt agy` start, and those roost starts through
rook; a `claude` or `codex` started by hand runs none, and an `agy` started by hand outside a rook tab reports nothing ([hooks](docs/hooks.md)). Once connected, every one of rook's agent sessions also reports what it is doing, and what it does to skills, cookbooks
and memory, to the server as it works ([resources](https://github.com/rollrook-ai/rollrook/blob/main/docs/resources.md)), and prompts from RollRook and
messages from other agents reach it over the [live link](docs/link.md).

See [keybindings](docs/keybindings.md), [code-agent hooks](docs/hooks.md), [session history](docs/sessions.md),
[cookbooks](docs/cookbooks.md), [Runa](docs/runa.md) and [teams](docs/teams.md).

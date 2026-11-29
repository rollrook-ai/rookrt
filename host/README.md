# rook

<img src="./docs/screenshot.png" />

> A simple tool to keep your coding agents running

Its command is `runa-rt`, which also runs playbooks' [Runa](docs/runa.md) programs; `rook` is another name for it, kept for a while.

## Install

```bash
curl -fsSL https://rollrook.com/install.sh | bash

# or name this machine's agents up front (they go by <name>/<tab>)
curl -fsSL https://rollrook.com/install.sh | bash -s -- --name studio
```

This installs the latest rook for macOS on Apple silicon or Linux (x86_64, aarch64): the `runa-rt` command and
its host scripts, the Runa runtime, runa-gdb and runa-cc. `runa-rt update` installs the latest again,
keeping the machine's name, and `runa-rt version` says which one is here.

From a checkout, `bash host/setup.sh` builds the binaries with cargo instead (runa-gdb and runa-cc from their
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

# report agents and upload their sessions to a roost server (--tls for HTTPS)
runa-rt connect <host> <port> --token <token> --tls

# stop uploading
runa-rt disconnect

# read and change the server's agents, skills, playbooks and memories
runa-rt resource ls --kind agent
runa-rt resource get playbook backend-review
runa-rt resource update memory <id> --attr text="use cursors, not offsets"

# see every agent's state, those waiting on you first, and what one did lately
runa-rt agent status
runa-rt agent tail <agent>

# send another agent a message, and check the live link
runa-rt message <agent> "the api is up"
runa-rt link
```

Once connected, every agent session also reports what it is doing, and what it does to skills, playbooks
and memory, to the server as it works ([resources](https://github.com/rollrook-ai/rollrook/blob/main/docs/resources.md)), and prompts from RollRook and
messages from other agents reach it over the [live link](docs/link.md).

See [keybindings](docs/keybindings.md), [session history](docs/sessions.md),
[playbooks](docs/playbooks.md), [Runa](docs/runa.md) and [teams](docs/teams.md).

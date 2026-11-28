# rook

<img src="./docs/screenshot.png" />

> A simple tool to keep your coding agents running

Its command is `rookrt`, which also runs playbooks' [RookLang](docs/rooklang.md) programs; `rook` is another name for it, kept for a while.

## Install

```bash
curl -fsSL https://rollrook.com/install.sh | bash

# or name this machine's agents up front (they go by <name>/<tab>)
curl -fsSL https://rollrook.com/install.sh | bash -s -- --name studio
```

This installs the latest rook for macOS on Apple silicon or Linux (x86_64, aarch64): the `rookrt` command and
its host scripts, the RookLang runtime, rook-gdb and rookcc. `rookrt update` installs the latest again,
keeping the machine's name, and `rookrt version` says which one is here.

From a checkout, `bash host/setup.sh` builds the binaries with cargo instead (rook-gdb and rookcc from their
checkouts beside this one); `ROOKRT_BIN`, `ROOK_GDB_BIN` and `ROOKCC_BIN` install ones you built. A release's
bundles come from `scripts/bundle.sh`, and are published with rollrook-site's `deploy/publish.sh`.

## Usage

```bash
# create a session and attach to it
rookrt new <name>

# attach to an existing session
rookrt attach <name>

# list sessions
rookrt ls

# kill a session by name
rookrt kill <name>

# kill the session you're in
rookrt exit

# report agents and upload their sessions to a roost server (--tls for HTTPS)
rookrt connect <host> <port> --token <token> --tls

# stop uploading
rookrt disconnect

# read and change the server's agents, skills, playbooks and memories
rookrt resource ls --kind agent
rookrt resource get playbook backend-review
rookrt resource update memory <id> --attr text="use cursors, not offsets"

# see every agent's state, those waiting on you first, and what one did lately
rookrt agent status
rookrt agent tail <agent>

# send another agent a message, and check the live link
rookrt message <agent> "the api is up"
rookrt link
```

Once connected, every agent session also reports what it is doing, and what it does to skills, playbooks
and memory, to the server as it works ([resources](https://github.com/rollrook-ai/rollrook/blob/main/docs/resources.md)), and prompts from RollRook and
messages from other agents reach it over the [live link](docs/link.md).

See [keybindings](docs/keybindings.md), [session history](docs/sessions.md),
[playbooks](docs/playbooks.md), [RookLang](docs/rooklang.md) and [teams](docs/teams.md).

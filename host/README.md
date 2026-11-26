# rook

<img src="./docs/screenshot.png" />

> A simple tool to keep your coding agents running

Its command is `rookrt`, which also runs playbooks' [RookLang](docs/rooklang.md) programs; `rook` is another name for it, kept for a while.

## Install

```bash
git clone https://github.com/rollrook-ai/rookrt.git ~/rookrt
bash ~/rookrt/host/setup.sh

# or name this machine's agents up front (they go by <name>/<tab>)
bash ~/rookrt/host/setup.sh --name studio
```

Setup installs the `rookrt` command and its host scripts, rook-gdb (from a rook-gdb checkout beside this one, else as below), and the RookLang runtime: built from the checkout
when cargo is there, else the latest release's binary, else `cargo install --git`; `ROOKRT_BIN=/path/to/rookrt`
installs one you built. To upgrade, `git pull` and run it again. rollrook-ai/rookrt is private for now, so
cloning, fetching a release and `curl | bash` (which fetches setup's files from GitHub's API) all need your
GitHub access: `gh auth login`, or `GITHUB_TOKEN`. Once it is public they need nothing.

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

# rook

<img src="./docs/screenshot.png" />

> A simple tool to keep your coding agents running

## Install

```bash
git clone https://github.com/rollrook-ai/rollrook.git ~/RollRook
bash ~/RollRook/rook/setup.sh

# or name this machine's agents up front (they go by <name>/<tab>)
bash ~/RollRook/rook/setup.sh --name studio
```

To upgrade, `git pull` and run it again.

## Usage

```bash
# create a session and attach to it
rook new <name>

# attach to an existing session
rook attach <name>

# list sessions
rook ls

# kill a session by name
rook kill <name>

# kill the session you're in
rook exit

# report agents and upload their sessions to a roost server (--tls for HTTPS)
rook connect <host> <port> --token <token> --tls

# stop uploading
rook disconnect

# read and change the server's agents, skills, playbooks and memories
rook resource ls --kind agent
rook resource get playbook backend-review
rook resource update memory <id> --attr text="use cursors, not offsets"

# see every agent's state, those waiting on you first, and what one did lately
rook agent status
rook agent tail <agent>

# send another agent a message, and check the live link
rook message <agent> "the api is up"
rook link
```

Once connected, every agent session also reports what it is doing, and what it does to skills, playbooks
and memory, to the server as it works ([resources](../docs/resources.md)), and prompts from RollRook and
messages from other agents reach it over the [live link](docs/link.md).

See [keybindings](docs/keybindings.md), [session history](docs/sessions.md),
[playbooks](docs/playbooks.md) and [teams](docs/teams.md).

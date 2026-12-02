# Session history

Connecting a machine to roost, with `rook login` or `rook connect`, makes every Claude Code, codex and Antigravity session in your panes upload its
own JSON transcript to a [roost](https://github.com/rollrook-ai/rollrook/blob/main/server/) server as you work.

Only agents rook started count, and only they run rook's hooks ([hooks](hooks.md)): those started with `rook claude` or `rook codex`, which sets `ROOK_SESSION=1` in the agent's environment, and those roost starts in a window rook opens to launch an agent, which rook marks with the `@rook-session` option, as it marks the tmux sessions `rook new` opens (a launch sets `ROOK_SESSION=1` too, which counts anywhere). A plain `claude` or `codex`, even in a rook tab, runs no hook of rook's. Claude Code or codex run anywhere else, in another tmux session, a plain terminal or VS Code, is neither uploaded nor reported, and its pane's status is left alone. Upgrading marks the sessions and windows an older rook opened, by their names (`<user>-<name>` and `rook`), so agents running in them keep reporting; catching up on sessions under way (`rook-session adopt`) takes only those rook noted the pane of when they started. Of rook's agents, only the sessions you run count: Claude Code started in a terminal (`cli`) or in VS Code (`claude-vscode`), and codex. A session another program starts for itself, as an agent framework such as Raft (`raft`) or a script's `claude -p` (`sdk-cli`), is neither uploaded nor reported, and no cookbook is put into it; Claude Code names how a session was started in `CLAUDE_CODE_ENTRYPOINT` and in its transcript. To count others too, list every start to count in `~/.config/rook/config.json`, as `"entrypoints": ["cli", "claude-vscode", "sdk-cli"]`.

```bash
# on the server
curl -fsSL -H 'Accept: application/vnd.github.v3.raw' https://api.github.com/repos/rollrook-ai/rollrook/contents/server/setup.sh | bash

# on each client, signing in through rollrook.com (or --roost <url> for your own roost)
rook login

# or with a token already in hand, as the one the server printed
rook connect <host> <port> --token <token>

# don't send the login email address along with the account id
rook connect <host> <port> --token <token> --no-email

# serve over HTTPS with a self-signed certificate
rook connect <host> <port> --token <token> --insecure

# check the connection and the backlog
rook sessions

# stop uploading
rook disconnect
```

Connecting and disconnecting rewrite rook's hook files ([hooks](hooks.md)), which agents rook starts from then
on read; an agent started before keeps the hooks it started with.

## Switching uploads on under a running rook

Connecting, or re-running the installer, works on a box with agents already
running in its panes. Those sessions have nothing on the server yet, and their
hooks alone would not push anything until you next typed — so `rook connect` and
the installer both push whatever is already under way, transcript and all.

```bash
# push the sessions already under way; connect and the installer do this for you
rook-session adopt

# widen or narrow which transcripts count as under way (default: last 4 hours)
rook-session adopt --since-minutes 60

# upload every transcript still on this machine, however old
rook-session adopt --all
```

A session is judged to be under way by how recently its transcript was written,
because neither agent offers anything better: there is no reliable way back from
a running process to its session id. A session you have had open and idle since
this morning still counts, and one that just ended is picked up too.

Without a `rook login` or `rook connect`, none of this does anything at all — no files, no upload hooks,
no requests.

## What is uploaded

| Agent | Transcript | Account identity |
|---|---|---|
| Claude Code | `~/.claude/projects/<project>/<session-id>.jsonl` | `oauthAccount.accountUuid` from `~/.claude.json` — the transcript carries none |
| codex | `~/.codex/sessions/<y>/<m>/<d>/rollout-*-<session-id>.jsonl` | `creator_account_id` from the transcript's `session_meta` line |
| Antigravity (`agy`) | `~/.gemini/antigravity-cli/brain/<conversation-id>/.system_generated/logs/transcript_full.jsonl`, one step a line | none: its one account is in the system keyring, and its files say nothing of it |

Uploads happen at turn boundaries — `SessionStart`, `Stop`, `StopFailure`,
`PreCompact`, `SessionEnd` — never on tool calls. Antigravity has only the first
two, and no event for a session's end, so its sessions are never marked finished.
Its sessions go up as the agent `agy`, the conversation's id as the session's. Alongside the transcript the
client sends the working directory, the git branch, the account, and the machine
the session ran on: short hostname, FQDN, OS, OS release, architecture and unix
user. The same agent account is usually logged in on several boxes, so that is
what tells their sessions apart.

To read sessions back off a server, see the [roost API](https://github.com/rollrook-ai/rollrook/blob/main/server/API.md). The
same server also indexes [cookbooks](cookbooks.md).

## Storage layout

```
<data-root>/<agent>/<account-uuid>/<project>-<cwd-digest>/<session-id>/
    transcript.jsonl
    meta.json
```

A transcript that was rewritten rather than appended to is moved aside as
`transcript.jsonl.<timestamp>` and uploaded again from the start. Nothing is ever
deleted or expired.

## Protocol

| | |
|---|---|
| `GET /v1/healthz` | liveness; the only route that needs no token |
| `POST /v1/sessions/<id>/begin` | register or refresh a session, and report its stored length |
| `PUT /v1/sessions/<id>/data?offset=N[&reset=1]` | append the bytes that follow `N` |
| `POST /v1/sessions/<id>/close` | mark the session finished |
| `GET /v1/sessions` | list what is stored |

Every request but the health check carries `Authorization: Bearer <token>`.

The server, not the client, is the authority on how much of a transcript has been
stored: each upload asks for the stored length and the digest of its leading bytes,
then sends only what follows. A stale offset is answered with `409` and the real
cursor. That is what makes a corrupt local cursor, two machines uploading one
session, a flush killed halfway, and a server that was down for a day all heal on
the next turn — the local transcript is the whole truth, and `SessionStart` pushes
whatever is still behind.

## Privacy

A transcript holds everything the agent saw: your source, your paths, command
output, and whatever you typed. Treat the server as holding the same secrets your
working copy does. It stores files `0600` under `0700` directories, and `roost`
over plain HTTP sends them in the clear — give it `--tls-cert`/`--tls-key`, or keep
it on a trusted network.

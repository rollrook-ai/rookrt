# The live link

Once `rook login` or `rook connect` names a server, `rook-link` holds a WebSocket open to it. Setup installs it as a user service (a launchd agent on macOS, a systemd user unit on Linux) that idles until the machine is connected, and follows `rook login`, `rook connect` and `rook disconnect` on its own, reconnecting whenever `~/.config/rook/connect.json` changes. Over the link it sends the agents' events, and it takes the prompts and messages meant for this machine's agents.

```bash
rook link                    # is the link up, and to where
rook link prompts off        # stop prompts reaching agents here; `on` again to allow them
rook message <agent> <text>  # send another agent a message, as the agent in this pane
```

## Signing in

`rook login` signs a machine in to roost with the device flow ([accounts](https://github.com/rollrook-ai/rollrook/blob/main/docs/accounts.md)). It asks roost for a code for this machine's rook (`POST /v1/device`), prints the page to approve it on with the code filled in, and the page and code apart, then asks roost every `interval` seconds whether it was approved (`POST /v1/device/token`). Once someone signed in to rollrook.com approves the code for one of their organizations, roost hands over a machine token for that rook, which acts in that organization alone. rook writes it, with the roost and the organization, into `connect.json`, readable by the user alone, keeping the file's other settings; then it puts in the upload hooks and pushes the sessions already under way, as `rook connect` does, and rook-link reconnects with the new token. A code that expires (after ten minutes) or is denied ends it with an error and changes nothing, as Ctrl-C does. The token is never printed.

```bash
rook login                                   # sign in to roost.rollrook.com as this machine's rook
rook login --name studio                     # as another rook name, which becomes this machine's
rook login --roost https://roost.example.com # to another roost
```

Setup, and so the installer, runs `rook login` at its end, after asking, when the machine has no connection yet and someone is at a terminal. With no terminal, as an update or RollRook's install runs it, it only says in one line to run `rook login`; RollRook hands its own token on standard input and connects with `rook connect` once setup is done. `rook connect <host> <port> --token <token>` still connects with a token already in hand, a machine token or a self-hosted roost's server token.

Every request rook makes to roost, the uploads and the live link's handshake among them, names the organization in `connect.json`'s `org` with `X-Roost-Org`, and sends no such header when it has none.

## Accounts

`rook-link` tells roost the code agent accounts on its machine as it connects, and again whenever they change, looking every two minutes (`CodeAgentAccounts`): Claude Code's own, with its state in `~/.claude.json`, and each folder `~/.claude-<name>` holding a `.claude.json` of its own, the configuration folder a session takes with `CLAUDE_CONFIG_DIR`; and Codex's own and each folder `~/.codex-<name>` holding an `auth.json` or a `config.toml`, the folder a session takes with `CODEX_HOME`, each signed in once its `auth.json` exists, as the email its id token names. Each is told with who it is signed in as, from its own files, and whether its harness is installed. Antigravity has one account a machine, as nothing moves its configuration: told where `agy` is installed, with no email, as its files say nothing of whom, and signed in when the macOS keychain holds its sign-in (`security find-generic-password -s gemini -a antigravity`, which reads nothing of it), taken as signed in elsewhere. It signs in and out only inside `agy` itself, so a `signin` or `signout` delivery for it fails, saying so. RollRook shows them on the host's page. RollRook signs an account in through the rook: a `signin` delivery starts `claude auth login` or `codex login --device-auth`, with the account's folder, made first when it is new, as `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, in a terminal of its own (`RookSignIn`), and the rook reports the delivery `waiting` with how it stands as it goes, the page to open, the one-time code to enter there, or that it waits for the code the page gives, read from what the agent prints; a `signin_code` delivery pastes that code in, `signin_cancel` stops it, and once it ends the rook reports it delivered or failed with the agent's last line and tells its accounts again. A sign-in lost to rook-link restarting fails rather than starting over. A `signout` delivery signs an account out with its harness's own command (`claude auth logout`, `codex logout`) and the account's folder; `account_default` makes an account the one its harness starts as, and that harness the one a spawn naming none starts, kept in rook's `config.json` as `default_accounts` (by harness, empty for the harness's own) and `default_harness`. Each account is told with whether it is its harness's default (`default`) and whether that harness is the machine's (`primary`); a default whose folder is gone falls back to the harness's own. Either delivery tells the accounts again at once. A delivery names the harness's own account explicitly as `~/.claude` or `~/.codex`.

The same `accounts` list carries the GitHub accounts signed in with the GitHub command line (`GitHubCli`), so RollRook can show, add, sign out and switch them on each host. Each login `gh` knows for github.com is told as `{"harness": "github", "account": <login>, "email": <login>, "installed": true, "logged_in": true, "default": <the active account>, "primary": false}`, read from `gh auth status --hostname github.com --json hosts`, or from its text (`✓ Logged in to github.com account X`, `- Active account: true`) where the installed `gh` has no `--json`. The read is given ten seconds in all; a `gh` that is missing, knows no account, fails or runs out of time adds no `github` entries. `gh` is found on PATH, else as `~/.local/bin/gh`, and keeps its configuration where it always does, or in `GH_CONFIG_DIR` when the environment names one. Deliveries take the same kinds with `{"harness": "github", "account": <login, or empty for a sign-in>}`. A `signin` installs `gh` first where it is missing (reported `waiting` as "installing the GitHub command line"), then runs `gh auth login --hostname github.com --web --git-protocol https --skip-ssh-key` in a terminal of its own (`GitHubSignIn`), with `BROWSER` and `GH_BROWSER` set to `true` so nothing opens a browser. It answers the terminal's cursor queries `gh`'s prompts make, presses Enter at each question `gh` asks (letting git sign in through `gh`, and opening the page), and reports the page (`https://github.com/login/device`) and the one-time code as a code agent's sign-in does, `wants_code` false. Once `gh` exits signed in, it runs `gh auth setup-git --hostname github.com`, so git uses `gh`'s active account, which the new one becomes. A `signout` runs `gh auth logout --hostname github.com --user <login>`; `account_default` runs `gh auth switch --hostname github.com --user <login>` and then `gh auth setup-git`. None of them touches rook's `config.json`. A failure fails the delivery with `gh`'s last line, or the step that failed, and every one of them has the accounts told again.

Where `gh` is missing, a sign-in installs a pinned release (`GitHubCli.GITHUB_VERSION`, 2.106.0) for this user alone, never system-wide and never with sudo. It downloads the platform's archive from `https://github.com/cli/cli/releases/download/v<version>/` (`gh_<v>_linux_amd64.tar.gz` or `_linux_arm64.tar.gz`, `gh_<v>_macOS_arm64.zip` or `_macOS_amd64.zip`, as the release ships no universal zip) along with `gh_<v>_checksums.txt`, checks the archive's sha256 against it, and takes `bin/gh` alone out of it into `~/.local/share/rook/gh/<version>/bin/gh`, linked as `~/.local/bin/gh`. A `~/.local/bin/gh` that is not rook's own link is left alone, and the install fails.

## Code agents installed after rook

Some of what setup does depends on which code agents are on the machine: rook's Antigravity plugin is installed only where `agy` is, the rook-team skill goes into Antigravity's skills only there, and into Claude Code's for each account folder that exists. An agent installed, signed in or given a new account after rook needs none of rook installed again: about once a minute, whether or not it is connected, and before each spawn, rook-link looks at the code agent accounts here (`HarnessSetup`, from the same discovery as the accounts above), and when any harness was installed or removed, or any account appeared or signed in or out since it last set them up, it runs `rook-hooks install` again (which installs the plugin where `agy` now is) and copies the rook-team skill, which setup keeps in `~/.local/share/rook/skills/rook-team`, into every place a harness reads skills from that lacks it: Claude Code's own (`$CLAUDE_CONFIG_DIR` or `~/.claude`) and each `~/.claude-<name>`, the shared `~/.agents/skills` Codex reads, and `~/.gemini/config/skills` where `agy` is installed. It then tells roost the accounts again at once, and logs what it did in `events.log`. What it last set up for is kept in `~/.local/state/rook/harnesses.json`, one line per account (`agy - installed signed-in`), so a look that finds nothing changed writes nothing. Everything it runs is idempotent: Codex's hooks are trusted in each account's `config.toml` as each Codex starts, and a directory is trusted for a harness as each spawn starts it, so neither waits on a look. `rook-client setup-agents` does the same by hand, printing a line per thing done; setup runs it with `--force`.

## Readiness

`rook-client doctor --json` tells RollRook's setup, run over ssh once rook is installed, how ready the machine is to run agents. It only reads: nothing is installed or changed, nothing asks anything, and it returns within seconds (each tool's version is read with a 5-second bound, roost's `/v1/healthz` with another). It needs `python3` alone, not rook-link nor its virtual environment, and exits 0 when the machine is `ready`, 1 otherwise; without `--json` it prints the same as lines.

```json
{
  "ready": false,
  "problems": ["agy is installed but not signed in", "not connected to your server: run rook login"],
  "rook": {"version": "0.7.0", "name": "studio"},
  "tools": {
    "tmux": {"present": true, "version": "tmux 3.4"},
    "git": {"present": true, "version": "git version 2.43.0"},
    "curl": {"present": true, "version": "curl 8.5.0 ..."},
    "python3": {"present": true, "version": "Python 3.12.3"},
    "runa-rt": {"present": true, "version": ""}
  },
  "harnesses": {
    "claude": {"installed": true, "signed_in": true, "hooks": true,
               "accounts": [{"account": "", "email": "me@example.com", "logged_in": true, "default": true}]},
    "codex": {"installed": false, "signed_in": false, "hooks": true, "accounts": []},
    "agy": {"installed": true, "signed_in": false, "hooks": true,
            "accounts": [{"account": "", "email": "", "logged_in": false, "default": true}]}
  },
  "roost": {"connected": true, "base_url": "https://roost.rollrook.com", "reachable": true,
            "link": {"running": true, "up": false, "detail": "cannot reach roost at ..."}}
}
```

`ready` holds when every tool is present (`runa-rt` is the Runa runtime, which runs cookbooks' programs), at least one harness is installed, signed in on any of its accounts and has rook's hooks, and rook-link runs with its link up. Each harness's `accounts` come from the same discovery as the accounts roost is told (above), `account` empty for the harness's own; `hooks` is whether rook's hook file is written (Claude Code, Codex) or rook's plugin is installed and on (Antigravity). Under `roost`, `connected` is whether `rook login` recorded one, `reachable` whether it answered just now, and `link` how rook-link last found its link (`detail` its URL when up, else why not). `problems` says what is missing in words, including what keeps the machine from ready and harnesses installed but not signed in or without hooks; RollRook builds its own wording from the facts. Repositories a cookbook needs are checked apart, with `rook-client github-access` ([cookbooks.md](cookbooks.md#checking-access-to-repositories)).

## How text reaches an agent

An agent is a session, and rook notes the tmux pane each session starts in. A delivery for an agent:

| The agent is | What rook-link does |
|---|---|
| idle, done, stopped on an error or a usage limit | pastes the text into its pane and presses Enter |
| thinking, working, compacting, or waiting on an approval or a question | holds it in the agent's mailbox; the agent's Stop hook hands it over and keeps the agent going, or, if the agent stops without taking it, rook-link types it then |
| ended, or its pane now runs another session | gives up, and says why; roost keeps it and hands it over again once the agent is heard from |
| running without rook's hooks, whatever its state was last seen as | pastes the text into its pane at once, three seconds after the last (`DeliveryDesk.DESK_UNHOOKED_GAP_SECONDS`), taking it out of the mailbox first if it was held there; the harness queues what is typed while it works. Such a session, one started by hand or one started before rook kept its hooks out of `settings.json` ([hooks](hooks.md)), reports no state and runs no Stop hook, so holding the text would hold it for good. The delivery's reason says so, and says to resume the session from RollRook to give it rook's hooks |

Whether a session still runs is read from its pane's process tree: the harness running anywhere under the pane's shell (`PaneTyper.agent_presence`), not tmux's `pane_current_command`, which for a session rook started names the shell, as the harness runs in the shell's process group. A session whose state went unrecorded counts as idle while its harness runs. Whether a session has rook's hooks is read from its harness's command line under the pane (`PaneTyper.is_hooked`, `RookHooks.is_hooked`: `--settings` naming rook's `claude-settings.json` for Claude Code, a `-c hooks.<event>=` for Codex; for Antigravity, whose hooks are a plugin, whether rook's plugin is installed and on), looked at again at most every 30 seconds (`DESK_HOOKS_CHECK_SECONDS`); a pane or a process list that cannot be read leaves it as it was. The same 30-second look tells roost, as a `hooks` event, each live session's having rook's hooks whenever that changes (`SessionWatch.hook_changes`), which RollRook shows on the agent. Every 30 seconds rook-link looks at each session still on record as live (`SessionWatch`) and, when its harness has left the pane, the pane died or was closed, or the pane runs another session, tells roost it `ended` with that reason; a session that ends through its own SessionEnd hook is not watched after. A subagent's end leaves its parent's recorded state alone. A delivery roost hands over again after it failed carries a higher `detail.attempt`, and rook-link takes it afresh rather than repeat the failure.

Claude Code's own panels never hold an unattended session up (`ClaudePrompts`). One is the environment setup auto mode offers once it has blocked five actions in an account started five times: while it is open, the session takes nothing, its subagents' reports included, and no hook fires, so the session reads as working. rook-link marks every Claude Code account on its machine as having answered it "Don't show again" (`autoModeEnvSetup.dismissed` in the account's `.claude.json`) before each session it starts and every two minutes, as Claude Code may write the file back from what it holds. A panel that shows anyway is closed with Escape: every 30 seconds rook-link reads the screen of each live Claude Code session for one, logging each it closes, and it looks again before typing text into a pane, closing the panel first rather than typing into it.

Two deliveries never land in one prompt: after typing one, rook-link waits for the agent to change state before typing the next. A message from another agent arrives with the sender's id and title, its team and thread, and the `rook message` line that answers it in that thread, or a note that no answer is wanted; a person's prompt arrives as written. Agents message only teammates; see [teams](teams.md).

## Waking an agent for its cookbook

A cookbook's timers and sleeps run in the session's own agent between its turns, and a hook moves them on only while the agent is in a turn ([runa-rt's hooks](../../docs/hooks.md#sleep-and-timers)). When the agent sits idle at its prompt as a time comes due, rook-link wakes it (`TimerWake`): it types `[rook] a cookbook timer is due` into the agent's pane with Enter, as it types a delivery, and the agent's prompt hook takes that as rook's, moves the run on and hands the agent its next step, or tells it nothing is for it and to end its turn ([waking an idle agent](../../docs/hooks.md#waking-an-idle-agent)).

rook-link keeps each run's next due time from `runa-rt due`, which it asks again whenever a run's event log has grown, and looks every second while linked and every five seconds while not, so long as the rook takes prompts (`rook link prompts on`). A run no longer waiting on the clock, being stopped, failed or done, drops out, and one due at another time starts over. At the time, it wakes the agent only when all of these hold, else it tries again 15, 30, 60 and 120 seconds later:

- the session's pane still runs that session, which still drives the run;
- the agent is idle at its prompt (its recorded state `idle` or `done`) and runs with rook's hooks, which a session started by hand does not;
- nothing rook-link typed into it is still waiting to start a turn;
- its input line holds nothing typed (`PaneTyper.input_text`): the text after the prompt mark (`>`, `❯`, `›`) on the lowest line of the screen that opens with one, leaving out what the harness draws dim or grey, its placeholder and hints, and the cursor drawn inverted. Anything else counts as typed, coloured text included, and a screen showing no input line, as when a panel or an approval is open, is not woken.

A due time is woken for once at most. After the fifth try, or when the due time still stands two minutes after the wake, rook-link gives it up and writes a warning into the run's log (`runa-rt wake-missed`); the run then goes on when the agent's turn next ends. Each wake and each give-up goes to `events.log`. Only the session's own agent is woken; a job's subagent is not.

## Interrupts, approvals and new sessions

A delivery carries a kind; the table above is a `prompt`'s. `rook link prompts off` turns all of these away too.

| Kind | What rook-link does |
|---|---|
| `interrupt` | presses Escape in the agent's pane while it thinks, works or compacts; an agent already stopped is left alone |
| `end` | from the user only: closes the agent's pane, ending its session, which rook then reports ended as it does any closed pane; one already gone is left as it is |
| `prompt` with `interrupt` | from the user or Raven only: presses Escape in a busy agent's pane and types the prompt at once rather than holding it for the Stop hook; an agent already stopped just has it typed |
| `approve` | answers Claude Code's, codex's or Antigravity's approval prompt, only while the agent waits on one: `once` allows that one call, pressing 1, Claude Code's first choice, or `y`, codex's "Yes, proceed" and Antigravity's allow; `deny` presses Escape on the first two and `n` on Antigravity. No other key is pressed, as the prompts' other choices vary; other harnesses are turned away. Antigravity's hooks say nothing of an approval it waits on, so its sessions never read as waiting on one, and their approvals are turned away as for an agent not waiting |
| `cookbook` | runs `rook-cookbook install <cookbook> --pane <pane> --project <its directory>`, with `--delivery <id> --sha256 <hex>` when RollRook sent the cookbook along ([cookbooks.md](cookbooks.md#the-bundle)), for the agent's pane in the background, as `Ctrl+t` `p` does, so the agent is told on its next turn; once loaded, a delivery with text goes on as a `prompt`, and one without is delivered. A failed load fails the delivery with rook-cookbook's error, and one still running after fifteen minutes is stopped and fails it |
| `spawn` | opens a window named `rook` in the tmux server the latest session started under (starting one if none runs), in the directory asked for, which it creates first, with any missing parents, when it does not exist yet (as a parent workdir's `<MMDD-name>` for a new agent); a directory it cannot create fails the delivery, running the harness with the first prompt in the user's login shell, which stays once the harness exits. The directory is marked trusted for the harness first, as the user would at its first screen (`hasTrustDialogAccepted` on the project in Claude Code's `.claude.json`, `trust_level = "trusted"` under the project in Codex's `config.toml`, the directory in `trustedWorkspaces` in Antigravity's `~/.gemini/antigravity-cli/settings.json`), so the session starts working without waiting on someone to answer whether they trust the folder. The new session reports itself through its hooks like any other. A launch's session gets `ROOK_LAUNCH` set to the launch id, which it reports as it starts, and has the cookbook and skills RollRook sent with it installed into the directory and bound to its pane by `rook-cookbook install <cookbook, else the launch id> --delivery <id> --sha256 <hex> --result <file>` before the harness starts, the harness starting only once the install succeeded: the delivery stays `waiting` while it installs, then is `delivered`, or `failed` with the install's reason, such as a bundle roost no longer holds, and the harness never started; an install that has not finished in fifteen minutes fails it too ([cookbooks.md](cookbooks.md#the-bundle)). A spawn naming no `harness` starts the machine's default harness, and one naming no `account` starts its harness's default account; a spawn naming an `account` starts the harness with that folder as `CLAUDE_CONFIG_DIR` (`~/.claude-<name>`) or `CODEX_HOME` (`~/.codex-<name>`), after trusting the directory in its `.claude.json` or `config.toml`. Every spawn starts the harness with rook's hooks on its command line (`claude --settings ~/.config/rook/claude-settings.json`, `codex -c hooks.<Event>=...`, trusted in the account's `config.toml`; Antigravity runs rook's plugin; [hooks](hooks.md)), so the session reports itself like the others; one naming a `model` passes it as `--model` (Claude Code, Antigravity) or `-m` (Codex). The first prompt follows `--`, or `-i` for Antigravity, which keeps the session going after it. Antigravity takes no `account`: it has one |
| `resume` | starts a session that ended again, as the same session, in a new window of the tmux session it ran in (made if the server has none by that name), named as its window was, in its directory and as the account it started with and with rook's hooks (`claude --settings <file> --resume <id>`, `codex -c ... resume <id>`, `agy --conversation <id>`), telling it the delivery's `prompt` if any; the new pane is kept as the session's at once. It fails while the session still runs in its pane, or when its directory is gone. |
| `caw` | carries out a runa-gdb command or protocol request on the run the session drives, with `runa-rt debug` or `runa-rt debug-request`, and types a step it hands the session's own agent into its pane ([runa-gdb](runa.md#runa-gdb)); an `agentAsk` request runs in the background instead, reported `waiting` ("asking a copy of the agent") until `runa-rt debug-request` prints its exchange, types nothing, and fails if rook-link restarts before it ends |

What became of each delivery goes back to roost, which logs it (`delivered` or `undelivered`) and shows it in RollRook.

## After the machine restarts

A session's hook notes, as it starts, what it takes to start it again: its directory, the account folder its harness started with (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), and the tmux session and window it runs in (`AgentPane`). When rook-link starts after the machine did, it starts again, once per boot other than the first it sees, which it only notes, (`SessionResume.restore_after_boot`, the boot time from `/proc/stat` or `kern.boottime`, noted in `restored-boot`), every session still on record as live that started before the boot, was heard from in the week before it, and no longer runs, each as a `resume` would; one that was busy is told that the machine restarted, that what it had running stopped, and to check and carry on. The tmux server it starts is told to speak UTF-8 (`tmux -u`), as a service's environment may name no locale. rook-link itself starts with the machine: a user service with lingering on Linux, a launchd agent at login on macOS. Where lingering cannot be turned on, as on a cluster's login node, or there is no service manager, setup turns the user service off, since it would stop at logout, and keeps rook-link up from the user's crontab instead, at boot and every two minutes, starting it when none runs (`rook-link run` leaves at once when one does); the crontab's other lines are kept.

## Updates

rook-link keeps rook current from rollrook.com, as a code agent keeps itself (`AutoUpdate`, `RookUpdater` in rook-client). As it starts, and then every hour and up to five minutes more, so that many machines do not ask at once, a thread beside the link's loop reads the latest release (`GET /api/v1/releases/latest`, its `toolchain`) and compares its version with the one setup recorded in `~/.local/lib/runa-rt/VERSION` by semantic versioning, pre-releases before their release. Only a strictly newer release is installed. An install from a checkout records its commit there (`commit 8f355c8`) and is never updated on its own; nor is one with no version recorded.

Before that, a connected machine asks roost for its organization's toolchain pin (`GET /v1/toolchain/pin`, with the machine's own token), the version the organization's RollRook app needs. When roost names one, rook-link goes to exactly that release instead of the latest, and only while the one installed is older: a rook newer than the pin is left alone (RollRook updates itself to match it), and one at the pin stays. The release is read by its version (`/download/toolchain/<version>/<platform>`, and its `.sha256`). With no pin (`{"version": null}`), no connection, or a roost from before pins (`404`), rook-link updates to the latest as above; when roost cannot be reached or refuses, it does not update that hour, so it never goes past a pin it could not read.

For a newer release it downloads this platform's bundle (`kind` `bundle`) into a temporary directory and checks its sha256 against the release's, refusing a bundle that does not match. It then runs the bundle's `setup.sh` in a process of its own: a new session, so neither launchd taking down rook-link's job nor anything else aimed at rook-link's process group stops it, with stdin from `/dev/null`, its output in `~/.local/state/rook/update.log`, and the options that set the machine up as it is: `--name` from `~/.config/rook/config.json`, and `--no-service` when setup last ran with it (`service: false`). The roost connection, `connect.json`, is not touched, and setup writes rook's hook files and rewrites its blocks of the dotfiles as it always does, so running it again changes nothing else. Setup restarts the service, whose systemd unit stops only rook-link itself (`KillMode=process`), so a tmux server rook-link started, and the update, carry on. Where no service manager restarts it, as with `--no-service` or the crontab keeper, rook-link starts itself again as the new rook once the update is done.

One update runs at a time, under `~/.local/state/rook/update.lock`. A release that was tried, whether its download, its checksum or its setup failed, is not tried again on its own for four hours (`update.json`). Each check and its outcome go to `update.log`.

```bash
rook update --check    # the version installed here, the latest, and whether updates are automatic
rook update            # install the latest now when it is newer, in the foreground
rook update --force    # install it even when it is not newer, or over a checkout's install
rook update --version 0.7.6          # install exactly 0.7.6; nothing to do when it is installed, refused when older
rook update --check --version 0.7.6  # whether an update to 0.7.6 is needed, and whether the site has it
```

`--version` never goes back: asking for a release older than the one installed fails, even with `--force`. The installer takes it too, `curl -fsSL https://rollrook.com/install.sh | bash -s -- --version 0.7.6`, and checks the bundle against that release's own checksum.

| Setting | |
|---|---|
| `"auto_update": false` in `~/.config/rook/config.json` | rook-link does not check or update on its own; `rook update` still does |
| `ROOK_SITE` | the site releases come from, `https://rollrook.com` by default, as for install.sh |

rook-link tells roost the toolset's `version` and whether it updates itself (`auto_update`) in the link's hello, and again with the accounts whenever either changes.

## Files

| | |
|---|---|
| `~/.local/share/rook/venv` | rook-link's Python, with the websockets package |
| `~/.local/state/rook/link.log` | what the service printed |
| `~/.local/state/rook/events.log` | what was sent, and when the link went up or down |
| `~/.local/state/rook/agent-panes/` | the pane each session started in |
| `~/.local/state/rook/mailbox/` | messages held for busy agents |
| `~/.local/state/rook/deliveries/` | the deliveries rook-link holds, until roost has heard what became of them |
| `~/.local/state/rook/update.log` | each check for a newer rook, and what the setup of an update printed |
| `~/.local/state/rook/update.json` | the release last tried, when, and how it went |
| `~/.local/lib/runa-rt/VERSION` | the version installed here: a release's, or the commit of the checkout it came from |

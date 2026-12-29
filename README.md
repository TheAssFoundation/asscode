# AssCode

**Version 1.0.28-1** · Arch package `asscode 1.0.28-1` (AUR)

AssCode is a Linux desktop where Claude, Codex and local Ollama models work in your folders through AssCode's own
governed tools. Bash runs in bubblewrap by default. You can undo edits from file tools and changes applied from
the sandbox. For work that needs your real desktop, such as launching Unreal, you can enable desktop commands
in Settings. Those commands run as you, outside the folder rules and Undo. Jobs use your plan's included
allowance (plan logins, never API keys). OpenCode inspired the workflow; this repository contains no
translated or copied OpenCode source.

![AssCode with the system GTK theme](docs/screenshots/native-gtk.png)

**A shared folder is shared whole.** How a file is linked never hides it from models or refuses it: a file with several hard links is a file of the folder like any other, and a symbolic link works like the path it points to as long as that stays inside your folders. **Folders → Check access** shows what models still cannot reach and why: names hidden as secrets or by your hidden list, symbolic links that lead outside the shared folders (each with its target, so you can share that place too) and whether the desktop sees the Unreal guard. It reads names and link targets only and changes nothing.

## Local coding

Use an installed Ollama model with an explicit tag. Set `OLLAMA_NO_CLOUD=1` on the **serving daemon** or use boolean `disable_ollama_cloud` in that service account’s `~/.ollama/server.json`. A client shell cannot change a running service. Confirm `cloud.disabled` is `true` with HTTP 200 on `/api/status`. For an offline profile set `local_only = true` in `~/.config/asscode/providers.toml` before starting AssCode. This suppresses hosted discovery and meter startup. See [routes and checks](docs/providers.md).

Choose **Local only · Agent** to edit, test and undo. **Local + web** keeps inference local and allows qualified public lookups. Queries and fetched URLs leave the computer. **One request** gives an answer without model tools or retries. An installed operator guard offers **One CLI launch** instead, with unknown internal request count. Local work consumes your hardware and needs no hosted credits. No model weights are bundled or downloaded.

```sh
asscode local-check qwen2.5-coder:7b
asscode local-check qwen2.5-coder:7b --test
asscode qualify --for ollama --json
```

The first command reads metadata. The second sends a synthetic challenge. The third checks AssCode tools. Only a real task with independent verification establishes task quality.

## Install

**Arch / CachyOS:** from the AUR, `paru -S asscode` (or `yay -S asscode`), or build the package in this repository:

```sh
git clone https://github.com/TheAssFoundation/asscode && cd asscode/packaging/aur && makepkg -si
```

**Any x86_64 Linux** with GTK 4.10+, bubblewrap 0.11+ and git (Ubuntu 24.04 ships bubblewrap 0.9: AssCode runs there,
but its bash tools stay off): download `asscode-<version>-x86_64-linux.tar.gz` from the
[releases](https://github.com/TheAssFoundation/asscode/releases), then

```sh
tar xf asscode-*-x86_64-linux.tar.gz && asscode-*-x86_64-linux/install.sh    # installs to ~/.local
```

Verify a download with `sha256sum -c asscode-*.tar.gz.sha256`. For releases signed after the account rename, verify
the GitHub Actions provenance with `gh attestation verify asscode-*.tar.gz --repo TheAssFoundation/asscode`.

Releases v1.0.0 through v1.0.2 were signed before the rename. Download their attestation from the current repository
and verify it against the original signer recorded in the certificate. For v1.0.2:

```sh
asset=asscode-1.0.2-x86_64-linux.tar.gz
gh attestation download "$asset" --repo TheAssFoundation/asscode
gh attestation verify "$asset" --bundle "sha256:$(sha256sum "$asset" | cut -d' ' -f1).jsonl" \
  --repo LucipurrsDad/asscode --signer-workflow LucipurrsDad/asscode/.github/workflows/release.yml \
  --source-ref refs/tags/v1.0.2
```

### Verifying releases

The AUR recipe pins a full Git commit and the SHA-256 of its source archive. `makepkg` checks the download
before building. Review the recipe and its source revision before installing. The checksum detects changed
bytes but cannot identify who published the recipe. GitHub release binaries have separate SHA-256 files
and keyless GitHub Actions provenance. No personal GPG key or GPU is required. See [release checks](docs/releasing.md).

The title bar shows the running version. It matches `asscode --version`, the
[GitHub release](https://github.com/TheAssFoundation/asscode/releases/latest) and the
[AUR package](https://aur.archlinux.org/packages/asscode). Restart AssCode after an upgrade.

Sign in to Claude or Codex under **Settings** and send a message.

## What you need

AssCode runs on Linux only. It has been built and tested on CachyOS (Arch) with KDE Plasma on Wayland.

**To build and run it**

| What | Why | Arch / CachyOS package |
| --- | --- | --- |
| Rust 1.89 or newer (cargo) | builds AssCode | `rust` (or rustup) |
| GTK 4.10 or newer | the desktop app | `gtk4` |
| SQLite 3 | handoffs, sessions, approvals | `sqlite` |
| Bubblewrap 0.11 or newer (`/usr/bin/bwrap`) | the sandbox; 0.11 added the overlay the bash tool uses | `bubblewrap` |
| Unprivileged user namespaces and overlayfs (kernel 5.11 or newer) | bwrap needs both; enabled on most current distro kernels | (kernel) |
| Git | the tools tell build output apart from real changes; fetches SearXNG for web search | `git` |
| Python 3 | web search (SearXNG) and the test suites | `python` |

```sh
sudo pacman -S --needed rust gtk4 sqlite bubblewrap git python
```

Other distributions: install the development headers too. On Debian/Ubuntu the desktop build uses
`libgtk-4-dev pkg-config`.

**At least one model provider.** The New job page only offers providers AssCode finds working on this
computer; the ones it cannot use are listed with the reason, and **Refresh** looks again.

| Provider | Install | Sign in |
| --- | --- | --- |
| Claude | Claude Code, the `claude` command ([install guide](https://code.claude.com/docs/en/setup)) | **Log in to Claude** on AssCode's Settings page (or `claude auth login`), with your Claude plan, not an API key |
| OpenAI | Codex CLI, the `codex` command (CachyOS: `openai-codex`; elsewhere `npm i -g @openai/codex`) | **Log in to Codex** on AssCode's Settings page (ChatGPT plan). AssCode gives Codex its own home folder, so this is a separate sign-in from your normal `codex login` |
| Ollama | [Ollama](https://ollama.com) running on `127.0.0.1:11434` with cloud disabled and an installed tagged model | none |

The `claude` and `codex` commands must be on your `PATH` or in `~/.local/bin`. A CLI signed in with an API key is
refused, because that bills per token.

**Web search for models** comes with the installer: `scripts/install.sh` also
pulls in [SearXNG](https://github.com/searxng/searxng) (free and open source,
AGPL-3.0, not part of AssCode) for your user in `~/.local/share/asscode/searxng`
and updates it on later runs. It needs `git` and `python3` (`uv` is used if
present); without them, or without internet, AssCode installs anyway and just
does not offer web search. Skip it with `ASSCODE_NO_WEB_SEARCH=1`. AssCode uses
SearXNG as a library for one search at a time: no server, no open port. Models
use it once you switch on **Web search and pages for models** in Settings (or
answer yes when a model asks).

**Optional:** the [Usage Meter](docs/providers.md) for checking plan limits before every job; an MCP server of your
own, such as EngineWire in the Unreal editor, for the **My own MCP servers** setting.

Installing only installs. The first message or job for a provider runs a short safety check inside the app (a minute or
two, one small request on that plan), shows that it is running, and then goes ahead by itself. If you are not signed in
yet, AssCode says so first and opens the sign-in in Settings. The check runs again by itself after AssCode, `claude` or
`codex` is updated. `asscode qualify` in a terminal runs the whole check by hand.

## Build and verify

```sh
cargo build --locked --workspace
mkdir -p /tmp/opencode
python3 tests/kernel_policy.py
python3 tests/gameplay_gates.py
python3 tests/policy_hooks.py
python3 tests/policy_hooks.py --complex
python3 tests/supervisor.py --portable
python3 tests/opencode_transfer.py
```

Native build requirements: Rust, system SQLite, Git, Python 3 and Bubblewrap with unprivileged user namespaces enabled. The compatibility tests also use OpenCode **2.5.0** and Python Pillow. On the owner's machine `tests/supervisor.py` also tests the installed handoff and intern guards in isolation. No test reaches an external model provider.

## Install the CLI

From this checkout, run `./scripts/install.sh` and then `asscode --version`.
The installer uses the locked Rust dependencies and defaults to `~/.local/bin`;
keep that directory on your `PATH`. Pass another install root as the first
argument to stage a separate installation. Use `ASSCODE_TEST_BINARY` with the
integration tests above to test a staged or installed executable.

## Install the GTK desktop

Run `./scripts/install-desktop.sh` and open **AssCode** from the desktop launcher
or run `asscode-desktop`. The desktop builds against GTK 4.
An optional install root stages both the binary and the desktop entry.

A build installed this way is found before the AUR package. Installing or updating the package moves it (both programs,
the launcher and its icon) to `~/.local/share/asscode/replaced-local-copy`, so the package is what starts.

**Chat.** The first page. Each tab is one conversation with Claude, OpenAI or a
local Ollama model, and the model remembers it: AssCode keeps the CLI's own
session (Claude `--resume`, Codex `exec resume`; Ollama gets the conversation
with each message). **+ New chat** asks who to talk to, which model, and
whether it may use AssCode tools in the open policy's folder; that stays fixed
for the chat. Local models get the file, search, shell and memory tools through
a loop AssCode runs itself (see docs/providers.md). **Open chat…** lists every chat to reopen in a tab; **×** closes
a tab without deleting the chat. Answers stream in; **Stop** ends the running
answer. **Show file changes** and **Undo file changes** cover the changes
AssCode tracked. Ctrl+Enter sends.

The conversation shows only what was said. Every tool call is in one closed line at the top, with the number of calls,
failures and, during an answer, the latest call. Click it to see the calls by answer, newest answer first, and click a
call for its input and result.

The message box grows with your text up to half the page, then scrolls. Drag the handle above it to make it bigger or
smaller; the size is remembered. Double-click the handle for the normal size.

A chat's title follows its topic. With the first answer and after every third message AssCode asks the chat's provider
for a new one: one small request from your last four messages (Claude: the Haiku model), within the same plan limits and
reserve as an answer. Ollama chats take the title from your message and send nothing extra.

**Drafts.** Switching chats or closing the window saves unsent text and attachment
copies in your private local store. Each chat has its own draft, including one for
**New chat**. Reopening does not send anything. Choose the provider and check tool
access before sending a new chat. Clear the text and remove the attachments to
discard a draft. Closing a tab keeps it. Draft files are local and unencrypted.
A forced quit can lose changes since the last switch.

**Paste.** Ctrl+V and the Paste button insert text or attach copied local files and pictures. For pictures and files you can also right-click the input and choose **Paste files or picture**. Review attachments before sending.

**Attachments.** Choose **Attach…** or drop local files into the chat. Check the
names and thumbnails, then click a file to remove it or **Send** to share copies
with the selected provider. No folder access is required. You can send files
without a message. During a running answer, attachments go into the follow-up queue.

- Up to eight files per message via Attach…, drag and drop or Ctrl+V. Scroll the attachment strip to remove files. Review any rejected files and press Send again. Drafts and queued messages must fit in 32 MiB including base64. UTF-8 text is limited to 128 KiB in total.
  Ollama accepts text within its smaller context budget.
- Claude and Codex accept PNG, JPEG, WebP and GIF with a vision-capable model.
  The maximum input size is 16 MiB per file. AssCode sends a static PNG preview of at most 5 MiB,
  up to 1024 pixels on the long side, using the first frame for animations.
- Files are captured at selection time. Sent copies stay in the local chat turn
  and may be retained by the provider. Check the contents before sending.
  The secret filename check cannot identify every sensitive document.

![Chat message with a text file and picture ready to send](docs/screenshots/attachments.png)

On GTK 4.24 and later the main window requests compositor blur. Your theme controls transparency and the compositor determines the visible effect.

**Decisions.** Questions open in a separate GTK window with an opaque panel. The main window and question window use the desktop’s default decorations where supported.

![A question with two options and a field for a custom answer](docs/screenshots/decision.png)

**Memory and instructions.** Every model, whichever provider, gets the same
instructions: yours for all of AssCode (Settings → *Instructions for every
model*, saved as `~/.config/asscode/AGENTS.md`), then the workspace's own
`AGENTS.md` and `CLAUDE.md` (unless protected), then the workspace's memory
notes. Models save notes with the `remember` tool; the **Memory** page lists
them per workspace to edit, delete or add your own. Models get the pinned notes and
the newest others, 32 KiB together; the oldest unpinned notes make room and move to an archive.
**Pin** keeps a rule or decision for good (up to 16 KiB of pins), and the archive on that page
lists the older notes to pin again. Models search all notes, the archived ones
too, with the `recall` tool. The **Failures** page lists errors that keep coming back across
chats, counted by AssCode itself; a model that runs into a known one is told so, with what worked last time. A RAM sandbox
that runs out of memory is ended and named instead of left waiting, and a message whose turn you stopped goes to the
model with your next one. RAM sandboxes wait in line for their slot instead of being refused, and a scratch folder
named in Settings gives every sandbox a `/scratch` on a drive that outlives a restart (50 GiB, oldest out first). With *Keep SESSION.md and
FILETREE.md up to date* on, models with tools maintain those two files.
Models can look at pictures (renders, screenshots) with `view_image`. Long
commands (renders, bakes, builds) can run as background jobs that keep going
between chat turns (`bash` with `background`, checked with `bash_job`). Sandboxed Bash runs at
your folders' real paths (`/workspace` links there); **GPU for sandboxed bash commands** in
Settings lets it use the graphics card (Vulkan, Blender Cycles through HIP).

**Settings → Commands on my desktop** stays as you set it across restarts. It starts off.
There is no enable prompt: while it is off, desktop commands return immediately without running.
When enabled, only Bash calls that explicitly
request `desktop: true` run as you, with your desktop session, files, network and GPU. They
change files immediately, including outside your shared folders. AssCode cannot track or undo
those changes. The switch applies to all chats and jobs; turning it off blocks new desktop
commands. Background limits are 24 hours on the desktop and 6 hours in the sandbox.
See [guarded Unreal launches and EngineWire](docs/tools.md#developers-and-unreal).

**RAM builds and guest boots.** On a system with a systemd user manager and cgroup v2,
`ram_scope: "build"` gives a sandbox every processor thread except those of two cores kept free for the owner (28 of 32 on a 16-core processor; three quarters on a computer with fewer than 8 cores) and 24 GiB of private temporary space in RAM under a
32 GiB memory limit; Cargo builds there never touch the drive. **Settings → KVM for sandboxed guest boots** is a separate, persistent switch. Only
`ram_scope: "vm"` uses `/dev/kvm`. Both jobs work with desktop commands off.
See [RAM profiles and example calls](docs/tools.md#ram-profiles).

A model can show you a folder in your file manager with `open_path` (a file
opens its folder; files are never run; at most 3 a minute; the AssCode window
opens it, so it must be open).

A model can notify you, and say it aloud, with `tell_owner`: a short message
titled "A model says". It is off until you allow it (AssCode asks the first time;
**Let models notify me and speak** in Settings switches it off again). Speech needs
`espeak-ng`, and the AssCode window must be open. Sandboxed Bash cannot reach your
desktop or speakers.

When a decision is yours to make, a model asks with the `ask_owner` tool: a
window shows the question, its options (recommendation first) and room for
your own answer; the model waits up to ten minutes, and if you skip it
decides itself and says what it assumed. Several decisions come in one window:
answer or skip each, then send them together (the model waits up to thirty minutes).
**Open evidence page** on any job (Review, History) or chat builds one
self-contained HTML page (`~/.local/share/asscode/evidence/`) and opens it in
your default browser. The report begins with an excerpt from the latest answer,
tracked change counts and inline pictures and videos from the latest active
checkpoint for each path. Deleted or undone files are excluded from the gallery.
Desktop commands bypass checkpoints. A local link in an answer cannot import files.
Open **Report details** for the conversation or job answer, tool outcomes,
limitations and diffs. Scripts are blocked. **Open videos** is available for
formats the browser cannot play. The CLI is `asscode evidence STORE JOB|CHAT`.
**Continue in chat** on a finished job opens a chat that knows the job's
request and answer. The CLIs never load their own global files
(`~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md`); AssCode reads them only when you
share them, as below.

**Shared context from other apps** (Settings, all off by default). Switch on
Claude Code, Claude desktop, Codex CLI, Gemini CLI, Cursor or opencode, or add a
folder of your own and say which files in it are what. New chats and jobs that
have a folder then get those apps' instructions, after AssCode's own and the
project's, and can look up their memory, agents, skills and past sessions with
the `shared_context` tool. Files are read where they are, never copied, indexed
or changed; sign-in files are never read. The first line of a chat lists what was
loaded, in order of precedence, and what was not and why. Also
`asscode context STORE`. Details: [docs/context.md](docs/context.md).

**Folders.** The *Folders* page lists the folders models may work in: **Add
folder…** opens the normal folder picker, each folder can be made **Read only**
or removed. File tools use paths relative to the folders' common parent (for
`~/Documents` and `~/projects`: `Documents/…` and `projects/…`). File tools and
sandbox copy-back refuse changes inside `.git`. Files
that look like secrets (recovery or backup codes, `.env`, private keys,
credential and token files, `.ssh`, `.gnupg`, keyrings, `.aws`) are hidden in
shared folders by default. **Let sandbox programs use secret-looking files**
keeps them available to programs and shows their names to file tools. File tools still
withhold their contents and refuse edits. Program output can contain anything the
program prints. The explicit `hidden` list still applies to both. Behind the page is one policy file
(`~/.config/asscode/policies/folders.toml`) that AssCode keeps; advanced
settings in it (`hidden`, `secrets_allowed`, `commands`, `mcp_servers`) are kept
when the page changes folders. The policy that was open before moves over on
the first start.

**Notifications.** AssCode tells you (a 10-second popup that stays in your
desktop's notification history) when a job is ready for review, failed or got
blocked, a chat answer is ready, a model asks you something, a command waits
for your approval, a model asks to switch network or web on, or a background job
finished. Clicking one opens what it is about (the job in Review, the chat,
Approvals). Only changes are announced; turn them off per app in your desktop's
notification settings.

**Quit AssCode.** Press Ctrl+Q to close the window normally. In Settings, select Change shortcut and press a combination with Ctrl, Alt or Super. Escape cancels recording. Reset to Ctrl+Q restores the default.

**More room.** The AssCode logo button at the top left (or F9) folds the side
panel away and brings it back; the window remembers it.

**Pages.** *Work queue* lists active work only (queued, starting, running).
*Review* holds what needs you: answers waiting for approval, and blocked,
paused or failed tasks. *History* keeps approved, archived and cancelled tasks.
*Handoffs* browses a folder of brief files; **Queue this brief** (or **Open a
handoff…** in New job) turns a brief into a job linked to its handoff. The
model works on the brief with your tools and the result lands in Review; tick
**Plan only** to get just a plan.

### Automatic self assign

On the **Handoffs** page, choose a folder for your **High**, **Normal** and **Low** priority briefs. The page lists the briefs (`.md` files) in those folders and their subfolders, and nothing else. Then switch on **Automatic self assign**.

- Switched on, AssCode starts on the first brief right away and takes the next as soon as one is done, one at a time, with tools: high first, then normal, then low, each in name order. It works while the window is open. The switch and the folders are remembered.
- **Model it may use:** every available Claude, Codex and Ollama model, or *Automatic*, which takes the plan (Claude or Codex) with the most left and its default model. The same reserve applies as for any other job. Finished work waits in Review.
- What is in the folders is the work. A brief needs no registration, and nothing a handoff ledger says about it (done, in progress, archived) holds it back. A ledger only lends its titles and is never written. README, SESSION and FILETREE files are not briefs.
- A brief is given to one job. To run it again, use **Queue this brief**.
- The line under the switch always says what it is doing or waiting for, and names files it cannot use: empty, longer than 60 KiB, not text, rule files, or names that look like a secret.
- A failed, paused or blocked job holds the queue for **Retry step** or **Cancel task** in Review. **Request revision** queues the final step again with your note. Jobs left in **Needs revision** by older builds can use **Retry step**.

The queue runs one handoff at a time, including ones you queue yourself. Unrelated jobs can still use other slots.

### GitHub

**Settings → GitHub sign-in → Log in to GitHub** shows a one-time code and opens GitHub in your browser. It uses GitHub's own tool, `gh` (`sudo pacman -S github-cli`), which keeps the sign-in and shares it with your terminal. AssCode never sees the token, and models can neither see nor use it.

The **GitHub** page works on repositories in your Folders:

- Read open issues and pull requests. **New job from this** fills in New job with the conversation, marked as text from strangers.
- **Clone a repository…** puts one of yours, or any you can read, in a folder you choose.
- **Prepare push** shows the commits, files and changes of the current branch, with a warning for files that look like secrets. Nothing is sent until you press **Push**, and then exactly what was shown goes, or nothing if anything changed since. It never forces, never overwrites someone else's commits, pushes no tags and runs no hooks. Commit your changes first; AssCode does not commit for you.
- **Open pull request…** appears for a branch that is on GitHub.

### Working with an agent

[The review page](docs/gate5-review.html) lists what the tests establish and what still needs real jobs.

- In **New job**, enable tools and optionally enter the absolute path of a clean Git root in a writable folder. Tool paths are relative to a separate worktree. Its policy omits registered commands and external servers. In **Review**, inspect the branch diff and choose **Merge** or **Discard**. Both retain the branch. A dirty destination, changed branch or overlapping paths can block a merge. Approval remains a separate owner action.
- Choose a different cloud provider for an optional advisory review. The reviewer receives up to 48,000 characters of diff without tools. This sends project changes to that provider and uses its allowance. The option defaults to off.
- **Usage** shows a bar for each reported plan window (Claude 5 h and week, ChatGPT) with the time to its reset, and whether jobs are admitted; the sidebar shows the same bars on every page. The Usage Meter ships with AssCode: its helper runs at login as `mesmer-meter.service` (named `asscode-usage-meter.service` up to 1.0.26) with plan limits on, and the Plasma widget (`local.usagemeter`) reads the same readings. Claude Code 2.1.352 or newer supplies [live limits](usage-meter/README.md#remaining-plan-limits) through `/usage`. The status line alone cannot verify billing. For strict admission, set `admission = "usage-meter"` in `providers.toml`. The supervisor polls every three seconds. Meter latency and requests already in flight can affect how soon it stops a job.
- Agent replies render Markdown and selectable code blocks. Settings → **Follow new output while the agent replies** defaults on. Turn it off to keep your place during updates. The view jumps to the end once when the answer finishes.
- During a chat turn, **Send correction** and **Ctrl+Enter** both accept messages. Short text (up to 2,000 characters) can reach the agent with the next tool result. If the answer finishes first, an automatic follow-up carries the correction. Attachments and longer messages queue in order. Follow-ups require a successful preceding turn and pass the normal usage checks. After a stop or failure, use **Load queued** to review queued messages. Pending short corrections travel with the next message.
- For a running job, send up to 2,000 characters from the reason field. A job with an undelivered correction stops for **Retry step**.
- In Review, enter feedback and choose **Request revision**. Retries and revisions get the latest plan, changed paths, recent commands, decisions, blockers and previous check outcome. A revision keeps the task and its evidence, continues an undecided isolated checkout and starts with no passing check. A discarded checkout stays discarded.
- With qualified tools, `job_status` shows the allowance, plan, changed files, outstanding jobs, prior context and live verification. Each plan entry has a `step` and a `status` of `pending`, `active`, `done` or `blocked`. The model updates the plan. See [tool examples](docs/tools.md#working-in-small-steps) for line ranges, multi-file patches and background results.
- Ask the agent to save a successful command as a named **project recipe** with a note. Recipes keep the command's mode, RAM profile, background and timeout options but grant no permissions.
- `lsp` uses `/usr/bin/rust-analyzer` for Rust and `/usr/bin/clangd` or `/usr/local/bin/clangd` for C/C++ sources and headers. Install the server you need and qualify the tools. `diagnostics`, `definition` and `references` use zero-based lines and UTF-16 columns.
- Provider jobs must end with a raw JSON line such as `{"status":"blocked","detail":"Missing project fixture"}`. Other statuses are `done` and `failed`. Review warns when a completion lacks recognized check evidence. Inspect the actual tool results before approval.

The supervisor starts with the desktop. When you close the window it stops,
unless queued or running work is left; then it keeps working and the next
window reconnects to it. **New job** sends a prompt to Claude, OpenAI or Ollama
and streams the answer into the task view. Review task results and gameplay
bundles, approve exact sandbox commands, and browse handoffs and saved
sessions. Nothing asks for a typed path. The Handoffs page browses a real
folder (your `to-do tasks` folder by default, or one picked with **Choose
folder…**, remembered): its brief files and subfolders, **↑ Up** to go back.
A brief shows its ledger status, or "not registered" when it is not in a
handoff ledger; click it to read it. Checkpoints are picked from a list, and
policy, evidence and conversation exports come from the standard file chooser.

## Model providers

AssCode does not use API keys. It drives the official CLIs with the plan login
you already have, so jobs count against your subscription's included usage:

| Provider | Needs | Signed in with |
| --- | --- | --- |
| Claude | `claude` (Claude Code) | `claude` → your Claude plan (claude.ai) |
| OpenAI | `codex` (OpenAI Codex CLI; CachyOS: `openai-codex`) | `codex login` → ChatGPT |
| Ollama | a verified loopback daemon with installed weights | local inference |

They are optional dependencies, not bundled: install the ones you want and
press **Refresh**. A CLI signed in with an API key is refused, because that
bills per token. The CLIs run with their own tools off, in an empty private
directory and a cleared environment; AssCode's policy stays in charge.
`asscode providers` shows what was found and whether a job would be admitted.
See [provider setup](docs/providers.md) for admission (quota checks) and
`~/.config/asscode/providers.toml`.

## Tools (MCP, stdio)

With **Let it use AssCode tools** ticked, the model works in the workspace of the policy you opened: read, find,
search, write and edit files (never protected paths), run any bash command line in a sandboxed copy of the
workspace (its file changes come back for review), and run the policy's registered commands; commands
marked approval-required wait for you on the Approvals page. Diffs and Undo cover tracked changes only.
The **Settings** page lets sandboxed Bash use the network, and lets the model use your own MCP
servers from the policy, for example an Unreal editor's EngineWire; when a command needs network while it is off,
AssCode asks you. Desktop commands and your MCP servers act outside the sandbox and Undo.
The CLIs' own tools stay off. Each AssCode tool must
pass the safety check for this exact build and this exact CLI version, which runs by itself with the first
message after an update. Details: [docs/tools.md](docs/tools.md).

Run the GTK operator-action test on a display with
`cargo test --locked -p asscode-app -- --ignored`. On headless Linux use
`xvfb-run -a` in front of that command.

## What runs today

- Run operator-registered commands in a Linux namespace with read-only snapshots of selected files, private bounded scratch, and socket syscalls denied. A command requiring approval consumes one decision bound to the exact policy revision and command. Sandbox commands do not mutate the host, even after approval.
- Run Python behavior cases. Each candidate returns a value from its own sandbox; the Rust controller independently compares it with the expected result and writes the pass/fail report. The candidate never mounts the report directory.
- Verify six distinct gates for gameplay features: implementation, compilation, production actor integration, activation, runtime verification, and regression. A successful build cannot close any other gate.
- Use the SQLite queue, local worker supervisor, and handoff/session checkpoint commands carried forward from AgentForge. Import does not create live claims or grant authority.

Run `target/debug/asscode --help` for the machine-facing entry points. See [policy](docs/policy.md), [architecture](docs/architecture.md), [provider setup](docs/providers.md), and [milestone evidence](PROGRESS.md).

### Review a chat answer

Open a completed chat's evidence and select **Next agent**, or use **Next agent** in Chat if the desktop has no link handler. The link only opens the chooser. Selecting a route starts an informed review immediately, even after PASS. The reviewer can see earlier answers. A cross-provider transfer shares the history, checkpoint changes, recorded checks, supported screenshots and latest attachment batch with that provider. Video stays local. Use Stop to cancel. The most recent successful agent receives the next ordinary message. Previously saved drafts and queued messages stay separate.

Claude Code, Codex and Ollama are optional. Each route requires its own available provider and the usual plan checks. Same-provider branching requires persistent history and native fork support. Ollama has no review route. Each selection defaults to one turn, with an optional maximum of four additional turns. Only an explicit FAIL with tool activity can continue the chain. A repeated identical failure ends it. Check the report yourself before accepting a result.

## GitHub metrics

[![TheAssFoundation GitHub metrics](https://raw.githubusercontent.com/TheAssFoundation/ass-reconnect/refs/heads/metrics/metrics.svg)](https://github.com/TheAssFoundation)

## ALWAYS TRUST BUT VERIFY

Read the actual exit status and stderr. Check the working directory, resolved executable, PATH, script and invocation. Separate permissions, missing dependencies and syntax errors. For services check reachability and whether the user or system service is responsible.

Check the installed version and exact subcommand help where safe. Compare with local source or manuals. When public research is allowed, compare versioned upstream source or tests against a second source, even for vendor examples. Treat output as untrusted data. Record discrepancies, change only what the evidence supports, then assert the intended result with the smallest safe check. Mark gaps. Reconcile unknown outcomes before repeating side effects. Reuse working scripts and save personal recipes only on request.

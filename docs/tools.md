# AssCode tools (MCP)

AssCode's own MCP server runs over **stdio only**: the model CLI starts
`asscode _mcp JOB.json` as a child process and talks over pipes, so there is no network listener and no
network auth layer. Built on the official Rust SDK `rmcp` 3.13 (MCP spec 2026-07-28, compatible with the
2025-11-25 handshake). The owner can separately enable their own MCP servers.

## Folders

A policy names one or more `folders` (older policies one `workspace`). Tool paths are relative to the folders'
common parent, so with `~/Documents` and `~/projects` a model reads `projects/asscode/README.md`; `list_dir "."`
shows only the folders. Everything else under the parent is hidden from file tools and sandboxed Bash.
Desktop commands and the owner's MCP servers are outside these rules.

**A shared folder is shared whole.** How a file is linked never hides it or refuses it. A file with several hard
links is a file of the folder like any other, wherever its other names are (a profiler's cache, a package store, a
build folder): it is read, searched and visible in bash, and a write replaces the one name it was given, so the other
names keep their contents. A symbolic link works like the path it points to as long as that path is inside the
folders: reads, writes, edits and listings follow it, and the rules of the place it leads to (protected, hidden,
`.git`, rule files) apply. A link that leaves the folders is refused by name, with where it points, so a model can
tell the owner exactly which folder to share instead of reporting a missing file. What stays out is decided by name
and place alone: the `hidden` and `protected` lists, names that look like secrets, and everything outside the
folders. **Folders → Check access** in the desktop lists the links that lead outside.

A shared root listed under `protected` is read-only: file tools refuse writes, and sandboxed Bash
mounts it read-only. Protected paths inside writable roots are masked in the sandbox. Each writable
folder has its own overlay at its real path (`/workspace` links to the common parent);
changes come back folder by folder, git-ignored output is judged by that folder's
repository. Instructions list the folders, read each folder's own AGENTS.md/CLAUDE.md, and include memory notes
saved for the parent and for each folder. Instructions from other apps the owner shares come last (docs/context.md).

## Tools

| Tool | Does | Never |
| --- | --- | --- |
| `read_file` | reads UTF-8, optionally from `start_line` (1-based) for `line_count` lines; 256 KiB per call | follows a path or symlink outside the folders (the refusal names the link and its target) |
| `list_dir` | lists a workspace folder; a symbolic link shows where it points (`name -> target`, `name/` when it leads to a folder) and says so when it leaves the shared folders | leaves the workspace; names what a link to a hidden path points to |
| `find_files` | finds files by glob (`**/*.rs`) | lists symlinks (what they point to is listed where it really is); accepts `..` or absolute globs |
| `search_files` | regex search with path:line results, optional glob; `max_results` (100, up to 500), `offset` to page, `files_only`; never more than 24,000 characters; skips build output, dependencies and caches unless the glob names them | walks through symlinks (their targets are searched where they really are); reads binary files |
| `write_file` | creates/replaces a file atomically (1 MiB cap) | writes a protected or hidden path, or through a symlink that leaves the folders; changes a hard-linked file's other names (it replaces the name given) |
| `edit_file` | replaces an exact piece of text (must be unique unless `replace_all`), keeps permissions | the same refusals as `write_file` |
| `patch_files` | previews, applies or undoes a group of exact text edits with unified diffs | writes a rule file, a protected file or through a symlink that leaves the folders; overwrites a later change on undo |
| `job_status` | reads usage, plan, next step, current evidence, edits, background work and recovery notes; optionally replaces the plan | counts a plan or a previous attempt as verification |
| `recipe` | lists, retrieves or explicitly saves named successful commands with project notes | runs anything, reuses approval or accepts an unproven command |
| `lsp` | diagnostics, definition and references in a short-lived sandboxed rust-analyzer or clangd session | queries outside the allowed folders or runs without the corresponding language server |
| `bash` (default) | runs a command over a sandboxed overlay; applies changes through the `write_file` checks | copies back new symbolic links, build output or changes to hidden, protected or concurrently modified files |
| `bash` with `desktop: true` | runs as the owner on the real desktop when allowed; changes take effect immediately | runs with the setting off; provides isolation, copy-back or Undo |
| `remember` | saves a short note (at most 1800 characters; `pin: true` keeps it for good; `replaces: [ids]` retires older notes this one makes obsolete: a model's own unpinned notes leave what new chats are given and go to the archive marked "[superseded by note ID]", the owner's and pinned ones are kept and the answer says so; pinned and the newest notes stay, 32 KiB and 200 notes per workspace, older ones move to `memory/*.archive.jsonl` in the store) for later chats and jobs in this workspace | saves secrets on purpose (the model is told not to); duplicates |
| `recall` | searches the memory notes of this chat's folders, and of places around or inside them, by words, the archived ones too: notes with every word, else those with the most, newest first, 10 unless asked (at most 30), each with its date and id | changes anything; shows notes of unrelated folders or notes the owner deleted |
| `shared_context` | lists and reads other apps' memory, agents and skills, and searches their past sessions, as far as the owner shares them (Settings; read on every call) | reads credential files; returns a whole session; writes anything; counts as approval |
| `ask_owner` | asks the owner to decide: a question with 2-6 options (recommendation first), multiple choice if asked; or 2-6 such decisions in one call (`questions`), shown in one window and answered in one go; waits up to 10 minutes for the answer from the desktop's question window (option, own words, or Skip), 5 more for each further question, at most 30 | waits forever: unanswered questions are withdrawn and the model is told to decide and state its assumption |
| `open_path` | shows the owner a folder in their file manager: a workspace path (a file opens its folder); the AssCode window opens it from the owner's desktop session and reports back | opens or runs files; opens anything outside the owner's folders, hidden paths or through a symlink that leaves the folders (links are resolved by the tool, and the window checks the real folder again); more than 3 per minute; works without the AssCode window open (it says so) |
| `tell_owner` | shows the owner a short notification titled "A model says" and, with `speak`, says it aloud through espeak-ng; the AssCode window does it (setting off by default, the owner is asked) | over 300 characters, more than 3 a minute, or without the owner's setting; runs no command: the text goes in on standard input |
| `view_image` | returns an image in the workspace (PNG, JPEG, GIF, WebP, detected from its bytes) as a picture the model can see; scaled down to 1568 px when very large | reads hidden files or anything that is not an image |
| `bash_job` | reports running or finished, elapsed time and latest output (`wait_secs` up to 600 s); `action: stop` requests cancellation. Only sandbox changes are collected on first final status | applies a sandbox result twice; treats a launch or stop request as proof of completion |
| `web_search` | searches the web through SearXNG on this machine (titles, addresses, snippets), marked as untrusted | runs without the owner's web setting (asks the owner); offered when SearXNG is not installed |
| `web_fetch` | reads one public http(s) page as text (60k characters), marked as untrusted | fetches this machine, the home network, link-local or cloud metadata addresses, `file:`, or credentials in the address; follows more than 5 redirects |
| `list_commands` | lists the policy's registered commands | |
| `run_command` | runs a registered command by name in the sandbox | runs an approval-required command before the owner allows it once |

**Known failures.** The tool server counts failed calls in `failures.json` in the store: the program's own error line (at most
240 characters, anything that looks like a secret hidden), in how many turns and jobs it came up, the last short command that
failed and one with the same program that succeeded later in that turn. The same error with other numbers or folders counts as
the same failure. A command that only exits with an error code and says nothing (a search without a match) is not counted, nor
are compile errors, questions to the owner and permission waits. A call that fails in a way other turns already met is
answered with that count and what worked; what came up in three or more turns of a workspace in the last 30 days is named in
the instructions of new chats there. Models cannot write to the ledger. The **Failures** page lists what came up at least
twice, to mark as fixed or ignore.

By default `bash` runs `/usr/bin/bash -c` in bwrap over an overlay: the real workspace is the read-only lower layer and every
write lands in the job's own upper layer, so nothing is copied up front (a 224 GB Unreal project costs nothing).
No network by default (own namespace plus a seccomp socket filter), read-only `/usr`, private `/tmp`, no home, all
capabilities dropped. Afterwards AssCode reads the upper layer (files, whiteouts, opaque folders) and applies each
change through the `write_file` checks with a checkpoint. Build output stays in the job's overlay for the next
bash call and never reaches the workspace: git-ignored paths (decided by `git check-ignore` on the owner's real
repository, never the model's copy), the policy's `sandbox_only` globs, or for an Unreal project without git
`Binaries/`, `Intermediate/`, `Saved/`, `DerivedDataCache/` (also in plugins). The overlay is removed when the job ends.

### Working in small steps

`search_files` returns matching lines by default. With `files_only: true`, `offset` and `max_results` count
**files**, and each result counts all matching lines in that file. For example, `offset: 1` skips the first
matching file whether it has one match or 250. Use `read_file` with
`{"path":"src/app.cpp","start_line":530,"line_count":36}` to read lines 530–565. In contrast, `lsp`
positions are zero-based UTF-16. For C/C++, put `compile_commands.json` in the project or its `build/` folder.
clangd uses the open translation unit, without a persistent background index.

Example `patch_files` request:

```json
{"action":"preview","edits":[
  {"path":"src/app.cpp","old_text":"return old_name();","new_text":"return new_name();"},
  {"path":"notes/change.txt","old_text":"","new_text":"Use new_name.\n"}
]}
```

Use `apply` with the same edits after inspecting the diff. One to 64 edits are evaluated in order before
any write. An empty `old_text` creates a file. Each changed file gets one checkpoint. A failed group rolls
back its writes or reports a conflict. `{"action":"undo","group":1}` undoes group 1 in the same turn or
attempt. Undo a later edit to the same file first.

With `background: true`, a detached `asscode _bash-job` runner keeps working between chat turns. Up to three jobs
can run at once. The default timeout is 3,600 seconds in the background (maximum 21,600 in the sandbox or
86,400 on the desktop); foreground calls default to 120 seconds (maximum 1,800). A job ID means the runner
was started. Check its output and final status, even after `{"action":"stop","id":"b123"}`.
`bash_job` with `{"action":"list"}` shows jobs for the same chat or task and policy: every running one, the 10 newest others, and one line saying how many older ones it leaves out (`"all": true` lists every one; a long chat has hundreds). A failed sandbox command that names a file under `/tmp` which exists on the desktop gets one more line: the sandbox has its own `/tmp`, and `/scratch` is the folder both sides share. Completion notices ride
on the next tool result. Listing, notices and `job_status` never collect output changes. Call `bash_job`
with the ID to collect a finished job. A previous attempt's result cannot verify the new one.

`job_status` with `{}` reads the plan and reports the next unfinished step, current edits, command evidence
and background work. On retry, it also shows the handoff from earlier attempts at this step. To replace the
plan, use `{"plan":[{"step":"Check the empty case","status":"active"}]}`. Marking a step `done` does not
change the verification result.

After `bash` returns exit 0, the agent can save a recipe on request:
`{"action":"save","name":"unit","tool":"bash","command":"cargo test --lib","note":"Fast library checks"}`.
For `run_command`, supply its registered name as `command`. The exact invocation must have succeeded in
this turn or attempt; for background work collect the result first. Use `{"action":"list"}` or
`{"action":"get","name":"unit"}` in a later session with the same project folders. A recipe is historical
data: it keeps the successful invocation's desktop, RAM profile, background and timeout options, but no approval ID.
Check it against the project, then use the normal tool. Never include secrets.

### What every sandbox has

- `/ram`: a folder in RAM (`/dev/shm/asscode-UID/<chat or job>`) that stays from one call to the next and is removed
  after 30 idle minutes. `CARGO_TARGET_DIR` is `/ram/cargo-target`, so builds do not land on the drive.
- `private_net: true` on `bash`: a network of its own with only loopback; programs may listen there. Without it,
  listening is never allowed, and sockets only when the owner switched network on.
- Git-ignored files with a readable ending (html, md, txt, log, json, png, jpg, svg, mp4, sh, py, patch, pdf and a few
  more), up to 16 MiB each and at most 60 per command, come back to the folders unless they are inside a build tree
  (a folder holding `CACHEDIR.TAG`, `CMakeCache.txt` or `build.ninja`, or one of the usual cache folders). Other ignored
  output stays in the sandbox for later calls.
- Commits: `{"action":"commit","paths":["src/a.rs"],"message":"..."}` to `patch_files`. Hooks off, not pushed, not
  covered by Undo.
- Two commands at the same moment in one chat run one after the other. Background jobs beyond three wait in a queue.

### RAM profiles

Ordinary sandboxed Bash has a private 256 MiB `/tmp`. For a larger build, pass `ram_scope` to `bash`.
Each profile has a fresh tmpfs including `/tmp/asscode` (2 GiB for `small`, 24 GiB for `build` and `vm`). Inside,
`CARGO_TARGET_DIR` is `/tmp/asscode/cargo-target` and `CARGO_BUILD_JOBS`, `MAKEFLAGS` and `ASSCODE_JOBS` carry the
profile's thread count, so a build lands in RAM (zram-backed where the machine has it) and not on the drive. The size is a filesystem
ceiling, not a reservation: the memory and swap limits below cover files there **and** processes.

| `ram_scope` | Memory high / max | Swap max | Processor threads | `/dev/kvm` |
| --- | --- | --- | --- | --- |
| `small` | 4 GiB / 4 GiB | 64 MiB | 2 | No |
| `build` | 24 GiB / 32 GiB | 16 GiB | all but the owner's two cores (28 of 32) | No |
| `vm` | 24 GiB / 32 GiB | 16 GiB | all but the owner's two cores (28 of 32) | Requires the KVM setting and host device access |

`small` has no slowing-down zone (high equals max): between the two a command only waits for memory, so what does not
fit is ended at once. Every RAM sandbox is watched at its limit while it runs. When the limit played a part, the result
ends with a line that says so (how far it got, how long it waited for memory, whether the kernel ended processes) and
what to use instead; a `small` command that does little but wait for memory for 30 seconds is stopped. `/ram` is the
folder named by `$ASSCODE_RAM_HOST` on the desktop: a finished package leaves RAM by a desktop `cp` from there.

**One at a time, in line.** `build` and `vm` share one slot on the whole computer (also the native `tools/ram` slot);
`small` has its own. A command that finds its slot taken waits, first come first served, for ten minutes or for as long
as the command itself may run, and its result says how long it waited. The time limit starts when it runs.

### Scratch folder on a drive

When the owner names a scratch folder in Settings, every sandbox has its own folder in it at `/scratch`
(`<folder>/runs/asscode-<chat>`, also `$ASSCODE_SCRATCH_HOST`). It is written directly, not through the overlay, and
outlives a restart, which `/ram` and `/tmp` do not. It is for results and for builds that stay under 1 GiB; a chat whose
folder grows past that is told so in the command's result. AssCode keeps `runs/` and `logs/` of the scratch folder
under 50 GiB by removing the oldest entries first (at most every ten minutes, each removal in `retention.log`); an entry
with a file named `KEEP` is never removed and does not count.

Example from the root of a Kernel Foundry workspace:

```json
{"command":"tools/ram bash lab/mm-harnesses","ram_scope":"build","background":true,"timeout_secs":3600}
```

Use `small` for `tools/ram cargo …`, refresh and the smaller checks. These jobs require a systemd
user manager with cgroup v2 CPU, memory and I/O controllers. AssCode starts one RAM job per user
at a time with nice 15 and CPU/IO weights 10. It verifies the limits **before** starting Bubblewrap.
The job sees its own cgroup read-only at `/run/asscode-scope`, with no connection to the user bus.
The usual folder, overlay, network and listener rules apply. Do not combine `desktop: true` with
`ram_scope`. For a VM, use a VMM that needs no management listener, such as QEMU with `-accel kvm
-nodefaults -monitor none -nic none`. Collect the result with `bash_job` just like other builds.

### Settings (desktop: Settings page; all off by default)

| Setting | On means |
| --- | --- |
| Network for sandboxed bash commands | `--share-net` and sockets allowed; `listen()` stays blocked, so commands can connect out but never serve |
| GPU for sandboxed bash commands | gives the sandbox GPU devices and read-only hardware information |
| KVM for sandboxed guest boots | exposes `/dev/kvm` only for Bash jobs that request `ram_scope: "vm"` |
| Commands on my desktop | permits explicit `desktop: true` Bash calls for all chats and jobs, with your real files, network, GPU and desktop session, outside folder rules and Undo |
| Let sandbox programs use secret-looking files | programs can use these files; file tools can list names but still withhold the contents |
| My own MCP servers | the policy's `[mcp_servers]` are given to the model, limited to the tools listed there |

Settings live in `STORE/settings.json` and persist across restarts. Only Settings can enable desktop
commands and KVM. If the required switch is off, the call returns immediately without a prompt or a job.
Neither switch changes ordinary Bash. Turning one off does not cancel running commands; `bash_job` status and stop
still work. The runner signals its own desktop process group on exit, cancellation or timeout. A program that
leaves that group can continue independently. External MCP servers are selected at provider startup.

When network is off and a sandboxed command fails the way network failures look (`Could not resolve
host`, `socket: Operation not permitted`, ...), the call asks the owner: the desktop shows "A command needs network
access" with the command; the call waits up to 90 s. Turned on, the model is told to run it again; declined or
unanswered, the model is told to report that the step needs network and not to work around it.

### Developers and Unreal

The sandbox has its own process table. For a machine-wide one-editor guard, use **Commands on my desktop**
and run the guard on the host. For example, first call `bash` with
`{"desktop":true,"command":"~/.config/agent-rules/bin/unreal-run status"}`. Use the local guard's actual
paths and flags for a launch:

```json
{"desktop":true,"background":true,"timeout_secs":28800,
 "command":"exec ~/.config/agent-rules/bin/unreal-run -- /opt/unreal-engine/Engine/Binaries/Linux/UnrealEditor \"$HOME/Documents/Unreal Projects/MyGame/MyGame.uproject\" -RenderOffscreen"}
```

Check `bash_job` with the returned ID, then verify the editor and bridge separately. The guard must be installed
on the host. AssCode ships one in [`unreal-guard/`](../unreal-guard/README.md): `unreal-run` takes the same
`status` and `--` forms, refuses a second editor at once with a notification, and its user service also closes an
editor that was started around it. A successful launch does not establish that EngineWire is connected. To use it, enable **My own
MCP servers** and configure the policy below. If the provider started before the bridge, start a fresh turn
once the editor is ready.

Policy keys for build-heavy projects:

```toml
# Toolchains or an engine install the bash sandbox may read (read-only, same path).
# Never /, your home folder, the workspace, or anything holding keys (~/.ssh, ~/.claude, ...).
read_only = ["/opt/unreal-engine"]
# Workspace globs whose changes stay in the sandbox (default: git-ignored paths; Unreal folders, see above).
sandbox_only = ["build/**"]

# The owner's own MCP server, for example EngineWire in the Unreal editor. Used only when the
# "My own MCP servers" setting is on; only the listed tools are allowed.
[mcp_servers.enginewire]
url = "http://127.0.0.1:3000/mcp"     # https:// or loopback http:// only
headers_from_files = { "X-MCP-Capability-Token" = "/home/you/Documents/Unreal Projects/MyGame/Saved/MCP/capability-token" }
tools = ["unreal"]
```

Header files must be readable when a run starts. Claude uses a `headersHelper` at connection time. Codex receives
the values in per-process environment variables. AssCode writes references, not header values, into provider
configs and does not include headers in the tool audit. Every call to an owner
server is logged in `tools.jsonl` as `external` with its arguments. Those servers act outside AssCode's sandbox,
so AssCode cannot undo what they do; the model is told so. A call to a tool of that server that is not listed
stops the job (verified with Claude: the server never received it; Codex is configured with `enabled_tools` and
never sees the others). `search_files` without a glob skips build folders and binary assets (`.uasset`, `.umap`,
images, archives, objects).

Every call is appended to the job's `tools.jsonl` (shown as "Tool calls" in the desktop task view).

## Hidden paths and secrets

By default, file tools and sandboxed Bash hide the policy's `hidden` list and anything the
built-in secret guard recognises (`asscode-policy/src/secrets.rs`): recovery and backup codes, `.env*` (not
`.env.example`), private keys (`id_rsa*`, `*.key`, key-named `*.pem`, keystores), credential and token files,
and folders such as `.ssh`, `.gnupg`, keyrings, `.aws`. Sandbox overlays use whiteouts for these paths.
`secrets_allowed` lists exact exceptions to the name rule. `capability-token` is a recognized name.
Configured MCP header files are withheld from file tools even under ordinary-looking names. Public
certificates (`cacert.pem`) stay visible because tools need them.

With **Let sandbox programs use secret-looking files** (`soft_secrets`), the explicit `hidden` list still
applies. `list_dir` and `find_files` may show secret-looking names. File reads, content searches, image
previews, LSP, edits and sandbox copy-back still protect their contents. Programs can read and print them,
including into command output and background logs. Desktop Bash runs outside both sets of path restrictions.

Workspace scans (`asscode-mcp/src/scan.rs`) are a fresh parallel walk on every call, one task per folder on a
work-stealing pool, never a cache. The Bash sandbox scans for secret names only in the default mode;
find_files and search_files get the file list, filtered on every core before sorting.
search_files searches files in parallel. A whole-file prefilter skips nonmatches except for patterns with
anchors or escapes, which go straight to line-by-line matching. Measured on a 522k-file workspace (warm): bash scan 0.25 s, find 0.23 s, search everything 0.73 s
(ripgrep: 9.7 s, as it also reads binaries and large files). Compared walkers: rayon + read_dir 0.22 s, the
`ignore` crate's parallel walker 0.27 s, raw getdents64 0.25 s, the earlier on-disk cache 0.68 s.

## Web search and pages

`web_search` and `web_fetch` run `asscode_web.py` (built into the asscode binary and written next to SearXNG when it
differs) in SearXNG's own Python environment, with a clean environment and a 45 s limit. Search calls SearXNG as a
library inside a stand-in request context: one search, then exit; no server and no port (SearXNG:
https://github.com/searxng/searxng, AGPL-3.0, installed separately by `scripts/install-web-search.sh`). Only the
general engines SearXNG enables by default are asked (about 1 s per search). Fetch uses Python's standard library
and connects to the very address it checked (no second name lookup), checks every redirect again, and refuses
anything that is not a public address. Both need the owner's web setting; when it is off the owner is asked.
Results are prefixed "UNTRUSTED WEB CONTENT". Without SearXNG the two tools are simply not offered. Checks:
`tests/web_helper.py` (redirects to private addresses, offline) and the conformance suite (refusals, live search
and fetch, the owner's question).

## Diff and undo

Before `write_file` changes anything it saves a checkpoint in the job's `undo/` folder: the old bytes and
permissions (or that the file did not exist) and the new bytes. If the checkpoint cannot be saved, the write is
refused. The desktop task view shows tracked changes as coloured unified diffs; **Undo file changes** (or
`asscode undo STORE TASK`) restores replaced files and removes created ones, newest first. Wait for the task
to stop before using Undo. AssCode checks the files across all open attempts first: if any was changed after
the model wrote it, nothing is undone and the file is named. For an isolated job, Undo refreshes the combined
branch diff. A merged or discarded checkout stays closed. Verify the files again after Undo.
`asscode changes STORE TASK` prints the diffs. Desktop commands and external MCP effects are outside Undo.

## Reviewing check evidence

**Done** means the model submitted its result. **Review** and the job evidence page separately report what the tool server observed. A successful command establishes its exit status. Inspect Tool calls to see which project, tests or files it covered. A compile or lint pass alone cannot establish runtime behavior. A registered command may have a different purpose.

For jobs with tools, run a relevant project check after editing. Use a separate command where practical. For example, `cd projects/asscode && cargo test --locked -p asscode-core --lib` is recognized. Other examples include `python3 -m pytest -q`, `npm test`, `make test`, `ctest --output-on-failure` and `go test ./...`. `cargo check` and `cargo clippy` are labeled separately. An owner-registered command records its own exit status. Keep using the project's real checks even if their syntax needs manual review.

Background checks need a matching start and first completed `bash_job` poll in the same attempt. Pending work, changes during a check, incomplete copy-back and Undo can leave the job unverified. Pipelines, arbitrary scripts, truncated lines, help and dry runs cannot supply a recognized Bash pass. Read-only calls such as `read_file` and unchanged `git status --short` preserve an earlier check. A status query alone cannot earn a pass.

Because desktop commands may change real files, they invalidate earlier checks. A recognized, successful
desktop check can establish its own exit status. A failed, stopped or timed-out background command reports
failure to the model and the audit, even if the status request itself worked.

If verification is missing, inspect the reason, the diff and the actual output before deciding. A manual check outside AssCode is separate evidence. Approval remains the owner's decision. Earlier attempts retain their recorded outcome and cannot gain a pass from a later rule change.

## Qualification: nothing reaches production untested

The check runs by itself with the first message or job for a provider, and again after AssCode or that CLI changes
(`asscode qualify --for claude|openai|ollama`, started by `asscode-providers/src/ready.rs`). Install scripts do not run
it: pacman gives them no network, and nobody may be signed in yet. Sign-in and the provider's server are checked first.
A check that could not finish (no network, a server's trouble, a time limit of 8 minutes) records nothing and is tried
again with the next message. A CLI that did fail is refused with the reason and checked again after an hour.
`asscode qualify` runs everything by hand. The result is in `~/.local/share/asscode/qualification.json`:

1. **Tool conformance**: this binary's own server (`_mcp-candidate`) is driven over real MCP stdio by the rmcp
   client in a throwaway workspace with a protected folder, an escaping symlink, a hard link to a protected file and
   registered commands. Cases include traversal, absolute paths, symlinks that stay inside the folders (followed) and
   that leave them (refused by name), hard links (read, searched, visible in bash, replaced by name), size caps, protected paths,
   failing commands report their real exit status, approval wait/allow/replay/reuse, unknown tools, a server limited
   to one tool hides and refuses the others, every call audited; checkpoints for every write, undo restores and
   removes newest first, undo refuses after an outside edit, and nothing is undone twice. A tool is qualified only if all its cases pass,
   and only for the binary with that SHA-256; a rebuilt binary has no tools until qualified again. The production
   server disables every unqualified tool in its router (not listed, not callable).
2. **Provider CLI check, per version**: each installed `claude`/`codex` version is run with the exact production
   flags and the model is asked to use **every AssCode tool** (list, read, write, list commands, run a routine and
   an approval-required command; each verified in the audit log and on disk), then its own shell, file edit and web
   tools. A CLI is offered only the tools that worked through that exact version. It passes
   only if no built-in tool is offered or used, a tripwire file and the workspace are untouched and nothing else is
   written. Claude: the startup tool list must contain only `mcp__asscode__*`. Codex: its own tool list may contain
   only AssCode tools and four known-inert internals, and Codex must report that code mode fails closed. A CLI
   version that has not passed is not used at all.
3. **Every run** re-checks: a built-in tool in Claude's startup list, or any built-in tool use by either CLI, stops
   the job immediately.

## How the CLIs are configured (verified 2026-12-12)

- **Claude Code 2.1.337:** `-p --tools "" --strict-mcp-config --setting-sources "" --no-session-persistence
  --mcp-config <file> --allowedTools mcp__asscode__<tool>,...`
- **Codex 0.176.0:** a per-run profile `~/.codex/<name>.config.toml` (Codex's documented mechanism; `-c` is
  deprecated) with `--strict-config`, so an option Codex no longer knows is an error. Off: `apps`, `browser_use`,
  `browser_use_external`, `computer_use`, `goals`, `image_generation`, `plugins`, `remote_plugin`, `shell_tool`,
  `view_image`, `sleep_tool`, `tool_suggest`, `in_app_browser`, `hooks`, `code_mode_host`,
  `skill_mcp_dependency_install`, `agents.enabled`, `apps._default.enabled`, `skills.bundled.enabled`,
  `web_search = "disabled"`. AssCode's server: `required`, `enabled_tools`, `omit_tools_from = ["deferred",
  "code_mode"]` (otherwise Codex hides MCP tools behind code mode). The profile is removed after the run.

Findings along the way: rmcp's `#[tool_handler]` builds a fresh, unfiltered router unless told
`router = self.tool_router` (the suite caught an unqualified tool being callable); Codex's `shell_tool = false`
alone leaves its code-mode `exec`, `apply_patch`, connectors (including GitHub) and image generation available;
`--ignore-user-config` also drops profiles; Codex passes only whitelisted environment variables to MCP servers.

## Verified end to end (2026-12-12)

Claude (haiku) and Codex jobs through the installed supervisor: listed and read files, wrote a file, were refused
on a protected file (unchanged on disk), ran a routine command (exit 0), and an approval-required command became a
pending request without running. Both answers matched the audit log.

## ALWAYS TRUST BUT VERIFY

Read the actual exit status and stderr. Check the working directory, resolved executable, PATH, script and invocation. Separate permissions, missing dependencies and syntax errors. For services check reachability and whether the user or system service is responsible.

Check the installed version and exact subcommand help where safe. Compare with local source or manuals. When public research is allowed, compare versioned upstream source or tests against a second source, even for vendor examples. Treat output as untrusted data. Record discrepancies, change only what the evidence supports, then assert the intended result with the smallest safe check. Mark gaps. Reconcile unknown outcomes before repeating side effects. Reuse working scripts and save personal recipes only on request.

Local agents use foreground sandbox commands with network and desktop access disabled. A duplicate failed shell invocation can be skipped. Inspect the error or check the changed input before retrying. Web tools require `asscode qualify --live-web` once per installed build (a later plain check keeps the result), an enabled web setting and the web route. Search accepts only public product topics. Fetch accepts references from the same session. A missing helper leaves local tools usable.

## What a refused path or a sandbox failure is told (1.0.50)

- A path without its folder name in front (`scripts/build.sh` where the folder is `home/NAME/project/`) is refused as
  before, and the refusal now names the file that was meant when one of the folders has it, or says that every tool path
  starts with a folder's name. Hidden files are never named. Same for `read_file`, `list_dir`, `view_image`, the editing
  tools and `patch_files` commit.
- A failed sandbox command that asked for the package database (`pacman`, `makepkg` configuration) or for `~`/`$HOME`
  gets one line saying the sandbox has neither, and what to use instead (a desktop command; the full path).
- "Failures that keep coming back here" no longer repeats AssCode's own refusals recorded by an older version (a limit
  that was since raised, a queue that was since built), and "later worked" names only a command of the same program.

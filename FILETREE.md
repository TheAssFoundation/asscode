```text
asscode/
├── BACKLOG.md                 # Every owner request with its status and evidence
├── CONTRIBUTING.md            # Contributor verification practices
├── tests/local_broker.py      # Stub public search and revocation tests
├── packaging/release-notes/v1.0.24-1.md # Local coding release notes
├── crates/asscode-providers/src/local.rs # Local routing, identity, model diagnostics and dispatch receipts
├── crates/asscode-providers/src/dispatch.rs # Durable one-send reservation across worker attempts
├── tests/democtl.py           # Isolated CLI with a stale flag and preview trap
├── tests/local_command.py     # Opt-in installed model command correction test
├── tests/local_dispatch.py    # Loopback request counter, races and incomplete replies
├── AGENTS.md                  # Proposed architecture and troubleshooting map, pending owner approval
├── .github/workflows/release.yml # On a v* tag: tarball, SHA256, Sigstore build provenance, GitHub release
├── rustfmt.toml               # max_width 120
├── .gitignore                 # Build/state exclusions
├── Cargo.{toml,lock}           # Rust workspace and locked dependencies
├── {README,SECURITY,DECISIONS,PROGRESS,SESSION,FILETREE}.md
├── LICENSE                    # GPL v3 text; workspace selects GPL-3.0-or-later
├── crates/
│   ├── asscode-app/           # GTK desktop: Chat (chat_ui.rs), Memory (memory_ui.rs), Folders (folders_ui.rs + folders.rs, the managed policy), shared context settings (context_ui.rs), the GitHub page and sign-in (github_ui.rs), messages models show or speak (announce.rs), notifications (notify.rs), questions (questions_ui.rs), supervisor autostart, jobs, dialogs; assets/ (logo SVG + built-in 128 px PNG for the toolbar button)
│   │   ├── src/ui.rs           # Main window, running build in the title bar, navigation and settings
│   │   ├── src/ui/            # One file per page and per part of the window: rail, tasks, handoffs, compose, settings, sign_ins; show.rs draws a new state, worker.rs runs actions
│   │   ├── src/widgets.rs      # Small widgets every page uses: labels, dates, rows, editors, notices
│   │   ├── src/chat_ui/       # The chat page by part: tabs, setup, conversation, reading, sending, actions, and the files below
│   │   ├── src/backend/automatic.rs # The high, normal and low priority folders, and Automatic self assign
│   │   ├── src/chat_ui/tool_tree.rs # All tool calls of a chat in one closed tree at the top
│   │   ├── src/chat_ui/composer.rs # The message box: grows with its text, resized with a handle
│   │   ├── src/chat_ui/markdown.rs # Native selectable agent Markdown and code spans
│   │   ├── src/chat_ui/attachments.rs # GTK picker, drops, preview and removal for each chat
│   │   ├── src/chat_ui/reviewer.rs # Native Evidence review chooser
│   │   ├── src/layout.rs       # Sidebar visibility, quit shortcut, text size, message box height, missing icon fallbacks and theme repairs
│   │   ├── src/text_size.rs    # Window-wide text size (scales this process's GTK font setting)
│   │   ├── src/fit.rs          # wrapping rows, scrolling pages, panes that turn: the window takes any size
│   │   ├── src/ring.rs         # round plan gauges
│   │   └── src/ui_test.rs      # GTK interaction and window checks; the long operator test by subject in src/ui_test/
│   ├── asscode-cli/           # JSON CLI for policy, sandbox, approval, queue and sessions; progress.rs (qualify rows)
│   ├── asscode-context/       # Shared context from other apps: built-in rules (lib.rs), deny list (guard.rs), finding and reading files (read.rs), history search (history.rs)
│   ├── asscode-core/          # Lifecycle, scheduling, worker supervision, chats (chat.rs), evidence pages (evidence.rs), finish check against BACKLOG.md (finish.rs)
│   │   ├── src/chat/attachment.rs # Validate and snapshot owner-selected text and images
│   │   ├── src/chat/title.rs  # Renews a chat's title as its topic changes
│   │   ├── src/chat/review.rs # Private evidence references, branch records and review dispatch
│   │   ├── src/resume.rs      # Build retry context from earlier attempts, plan, decisions and corrections
│   │   ├── src/supervisor.rs  # Worker lifecycle, activity sampling, idle pause and hard deadlines
│   │   ├── src/queue.rs       # Durable states, receipts, owner feedback, resume and revision requeue
│   │   ├── src/isolation.rs   # Supervisor-managed Git worktrees, checkpoint diffs and owner decisions
│   │   ├── src/github.rs      # GitHub for the owner through gh: read, clone, reviewed push, pull requests
│   │   └── src/job.rs         # Plan restoration, usage readings, result contracts and advisory review
│   ├── asscode-mcp/           # stdio MCP tool server, checkpoints/diff/undo, parallel workspace scan (scan.rs), shared visibility rules, symbolic-link resolution and the owner's access report (access.rs), web helper (web/asscode_web.py), qualification suite, client of its own server for local models (client.rs)
│   │   ├── src/{files,search,shell,overlay,owner,notes,web}.rs # The tools by family; lib.rs joins them and serves
│   │   ├── src/qualify.rs     # Runs the tool checks; the checks by subject in src/qualify/
│   │   ├── src/background.rs  # Detached sandbox and desktop jobs, cancellation requests, log tails and exit receipts
│   │   ├── src/checks.rs      # Shared live and final check interpretation and display of command outcomes
│   │   ├── src/patch.rs       # Preflight, preview, grouped write and undo for multi-file edits
│   │   ├── src/recipes.rs     # Project-specific commands saved by request against successful audit receipts
│   │   ├── src/scratch.rs     # /scratch: a chat's folder on the owner's scratch drive, the 50 GiB first-in-first-out sweep, the 1 GiB notice
│   │   ├── src/updates.rs     # Owner correction delivery, scoped background discovery and completion notices
│   │   └── src/lsp.py         # Embedded JSON-RPC client for sandboxed rust-analyzer and clangd queries
│   ├── asscode-policy/        # Protected edits, TOML profiles and evidence gates
│   ├── asscode-providers/     # Claude/OpenAI CLIs (plan logins), Ollama with its tool loop (local_tools.rs), admission, live transcripts
│   │   └── src/lib.rs         # Provider calls and content-free model.progress markers for Claude job attempts
│   ├── asscode-sandbox/       # Read-only snapshots, Linux process isolation and explicit desktop execution; spawn.rs refuses arguments Linux would refuse, by name
│   │   ├── src/ram.rs         # Resource limits and verified user scope for sandboxed RAM builds and guest boots
│   │   ├── src/memory.rs      # Watches a RAM sandbox at its memory limit: stops a stuck small one, says in the result what the limit did
│   │   └── src/desktop.rs     # Opt-in host Bash, session environment, process-group supervision and output capture
│   └── asscode-store/         # SQLite handoffs, sessions, command approvals, owner settings (settings.rs), memory notes (memory.rs), owner questions (questions.rs), folders to open for open_path (opens.rs), messages for tell_owner (announcements.rs)
├── docs/                      # Purpose, architecture, policy, providers, tools (MCP); screenshots/ for the README
│   ├── gate5-review.html      # Self-contained Gate 5 development evidence and remaining host checks
│   ├── screenshots/attachments.png # Chat file selection and picture thumbnail
│   ├── screenshots/decision.png # Opaque decision panel
│   └── screenshots/native-gtk.png # GTK desktop preview
├── packaging/                 # aur/ (PKGBUILD, meter setup), launcher .desktop, mesmer-meter.service, tarball install.sh
│   ├── release-notes/v1.0.8-1.md # GitHub release notes for the unified version number
│   ├── release-notes/v1.0.9-1.md # Settings-only desktop access, RAM builds and opt-in KVM
│   ├── release-notes/v1.0.10-1.md # Claude usage reporting and job restrictions
│   ├── release-notes/v1.0.11-1.md # Structured Claude Code plan readings
│   ├── release-notes/v1.0.12-1.md # Chat attachments and native window decorations
│   ├── release-notes/v1.0.13-1.md # Workspace compositor blur
│   ├── release-notes/v1.0.14-1.md # Unsent chat drafts and visible shortcut
│   ├── release-notes/v1.0.15-1.md # Clipboard support for chat
│   ├── release-notes/v1.0.16-1.md # Busy chat delivery and automatic follow-ups
│   ├── release-notes/v1.0.17-1.md # Inline visual evidence and Markdown chat
│   ├── release-notes/v1.0.22-1.md # Plasma opener and configurable Ctrl+Q
│   ├── release-notes/v1.0.21-1.md # Evidence reviews and optional providers
│   ├── release-notes/v1.0.23-1.md # Quiet background shell completions
│   └── release-notes/v1.0.20-1.md # Multi-file chat and Copy cursor
├── usage-meter/               # Plasma widget and plan, system and GPU helper
│   ├── tests/test_read_limits.py # Status-line fallback checks
│   └── tests/test_claude_usage.py # Structured /usage and billing checks
├── unreal-guard/              # unreal-run: one Unreal Editor at a time for the whole user session
│   ├── unreal_run.py          # Launch gate (refuses a second editor, exit 75), status, and the guard loop
│   ├── unreal-run-guard.service # User service that closes a second editor started around the gate
│   ├── install.sh             # Per-user install, update and uninstall
│   └── tests/test_unreal_run.py # Made-up process table plus real processes under a test-only program name
├── prototype/                 # Isolated OpenCode compatibility regression adapter
├── scripts/                   # Per-user CLI, GTK launcher and web search (SearXNG) installers; e2e-job.sh (a real job end to end, claude|openai|ollama); package-tarball.sh (release tarball); aur-publish.sh (push packaging/aur to the AUR)
│   ├── verify-gpu/            # Optional independent SHA-256 cross-check, outside the app and package dependencies
│   │   ├── check.py           # Verify the archive, batch files and test vectors, compare Vulkan against hashlib
│   │   ├── batch.cpp          # Dispatch the compute shader on a hardware Vulkan device and return digest words
│   │   └── sha256.comp        # SHA-256 compression, one padded message per invocation
│   ├── finish-release.sh      # Verify the reviewed release, tag it, check GitHub provenance and publish the AUR recipe
│   └── check-shared-context.sh # Owner-side check of the shared context rules and CLIs, apart from the installed AssCode
└── tests/                     # Kernel, gameplay contracts, red team, recovery, sessions, web helper, fake_ollama.py (CI only)
    ├── gate5_budget.py        # Synthetic depleted meter and two queued provider steps, no model requests
    └── gate5_providers.py     # Opt-in installed desktop test with both plan providers and reciprocal reviews
```
- tests/auto_continue.py: real supervisors on a private store: jobs cut off by SIGTERM or a kill continue, the owner's Stop does not (python3 -I tests/auto_continue.py target/debug/asscode)
- packaging/release-notes/v1.0.31-1.md: release notes, work that was cut off continues by itself
- dist/auto-continue/: evidence of 1.0.31-1 (review.html, test logs, continued.png, jobs.log, live.log, install.sh); local, not in git
- crates/asscode-mcp/src/journal.rs: record of every tool call (start, done), repeatable or not, and the look-up of a call that was in flight when the session ended
- tests/resume_kill.py: scripted task (build, edit, commit, one outside request) on the real tool server, killed at random points and resumed; end state must equal an uninterrupted run
- packaging/release-notes/v1.0.32-1.md: release notes, continuing after a cut never does a step twice
- dist/resume-safety/: evidence of 1.0.32-1 (review.html, kill.log, test logs, continued.png, install.sh); local, not in git
- scripts/ram-cargo.sh: runs a build or test command line with all build output in RAM (/dev/shm) inside a capped systemd scope, 8 jobs; the folder is removed afterwards
- dist/ram-scope/: evidence for the larger RAM sandbox (run.log, test logs, bench.log, old-limits.log); local, not in git
- packaging/release-notes/v1.0.35-1.md: release notes, less friction in the sandbox
- packaging/release-notes/v1.0.36-1.md  # 1.0.36: sandbox commands never collide
- packaging/release-notes/v1.0.37-1.md  # 1.0.37: web search setup works again
- packaging/release-notes/v1.0.38-1.md  # 1.0.38: no more refused Claude jobs after a weekly reset; Refresh rechecks
- packaging/release-notes/v1.0.39-1.md  # 1.0.39: long chats are fast again, Skip to end
- packaging/release-notes/v1.0.40-1.md  # 1.0.40: several decisions in one window
- packaging/release-notes/v1.0.41-1.md  # 1.0.41: models search all memory notes
- packaging/release-notes/v1.0.42-1.md  # 1.0.42: known failures, recall across folders
- crates/asscode-store/src/failures.rs  # the failure ledger
- crates/asscode-app/src/failures_ui.rs  # the Failures page
- packaging/release-notes/v1.0.44-1.md  # 1.0.44: RAM sandboxes wait in line, small has its own slot, /scratch on a drive
- packaging/release-notes/v1.0.45-1.md  # 1.0.45: a finished chat is checked against BACKLOG.md
- packaging/release-notes/v1.0.46-1.md  # 1.0.46: the status words in a moving bar; cut-off background jobs are told
- packaging/release-notes/v1.0.47-1.md  # 1.0.47: a note may have 1,800 characters; a refusal says the length
- packaging/release-notes/v1.0.48-1.md  # 1.0.48: RAM sandboxes leave two cores to the owner; build and vm use every other thread
- packaging/release-notes/v1.0.43-1.md  # 1.0.43: sandbox memory limit named, stopped turns not forgotten, rule check at every way in
- dist/failures/: logs and picture of 1.0.42-1; local, not in git
- dist/note-limit/: build.sh, install.sh, test log of 1.0.47-1; local, not in git
- dist/v1050/: build.sh, install.sh, logs of 1.0.50-1 (AC-57, the recurring failures); local, not in git
- packaging/release-notes/v1.0.50-1.md: release notes of 1.0.50-1
- dist/nav-fix/: test.sh, build.sh, logs of 1.0.50-2 (AC-59, the icon rail); local, not in git
- dist/tiles/: fast.sh (window tests in parallel), sheet.sh, pictures of every page at every tile size (AC-60); local
- dist/chat-polish/: fast.sh, unit.sh, build.sh, before and after pictures, review page (AC-62); local
- packaging/release-notes/v1.0.51-1.md: release notes of 1.0.51-1
- packaging/release-notes/v1.0.50-2.md: release notes of 1.0.50-2
- dist/v1049-6/: build.sh, install.sh, logs of 1.0.49-6 (AC-55, AC-56); local, not in git
- packaging/release-notes/v1.0.49-6.md: release notes of 1.0.49-6
- dist/v1049/: build.sh, install.sh, logs of 1.0.49-1 (AC-52, the label wrap); local, not in git
- dist/cpu-cores/: build.sh, install.sh, test logs of 1.0.48-1 (AC-51); local, not in git
- dist/status-bar/: test.sh (window tests on an invisible display; ALSO= runs one more command in the same build), build.sh, install.sh, logs, pictures, clip and review page of 1.0.46-1; local, not in git
- dist/scratch-queue/: build.sh, install.sh, test.sh, logs, picture and review page of 1.0.44-1; local, not in git
- dist/ingress/: build.sh, install.sh, logs and review page of 1.0.43-1; local, not in git
- dist/memory-search/: logs of 1.0.41-1; local, not in git
- dist/bundled-decisions/: window pictures, logs and test script of 1.0.40-1; local, not in git
- dist/long-chat/: evidence of 1.0.39-1 (review.html, test.sh for window tests on an invisible display, build.sh, install.sh, undo.sh, logs, pictures, clip); local, not in git
- dist/root-folders/: logs and install script of 1.0.35-1; local, not in git
- packaging/release-notes/v1.0.54-1.md  # 1.0.54: the first refactor, nothing changes in use

# Session

## 2027-01-01 EST: AC-66, old build folders (1.0.57-1)

`asscode build-tidy` finds build folders by cargo's own marks and says for each why it stays. The daily timer is off in the
package and on for the owner. The home drive is mounted noatime, so age means the last write. Going back: asscode-1.0.56-1 in dist/.

## 2027-01-01 EST: AC-65, tidying, the crab, no GitHub page (1.0.56-1)

`ship.sh` ends with `scripts/tidy.py` (`--dry` lists). A folder in dist/ stays while an open BACKLOG row or an unfinished
handoff names it, or for a day after its last change. On this desktop nothing trims the trash (the limits in `ktrashrc`
are KDE's), so the trash only grows until the owner decides. Live tests: put the built `asscode` first on PATH, give a
private XDG_DATA_HOME, run `qualify --tools-only` and `qualify --for claude`, then each test in a process of its own.
Going back: asscode-1.0.55-1 in dist/.

## 2027-01-01 EST: AC-64, test, commit, push, install (1.0.55-1)

Standing rule: every finished change goes through `scripts/ship.sh "message" [NEW FILE...]`; the AUR only when the owner asks
(`--owner-asked`). Its own test is `tests/ship.py`. `dist/headless` links to the invisible display the window tests need.
Next: the owner's other requests of 1 January (cleanup after a push, GitHub page out of the app, the crab, a calendar
reminder to test continuing by itself). Going back: asscode-1.0.54-1 in dist/.

## 2027-01-01 EST: AC-63, the first refactor (1.0.54-1)

Moves only. Where things are now: one file per page under `crates/asscode-app/src/ui/`, the chat page by part under
`chat_ui/`, one module per tool family in `crates/asscode-mcp/src/` (files, search, shell, overlay, owner, notes, web),
the tool checks by subject under `qualify/`, the long window test by subject under `ui_test/`. Near-copies left apart on
purpose are named in commit e9aad15. Checks: `dist/refactor/verify.sh NAME` (everything), `tools.sh NAME` (241 tool
checks by name), `copy.sh` (opens a copy of the real store with old and new code and compares all that is shown).
Next: the owner picks from the "what could go" list in `dist/refactor/review.html`; nothing is deleted before that.
Going back: asscode-1.0.53-1 in dist/.

## 2027-01-01 EST: AC-62, chat polish (1.0.53-1)

The tint is a text tag (`owner`) with the desktop's accent at 18 %, read once when the window opens, so a changed accent
shows after a restart. GTK draws it from the text's left edge to its right edge, not into the 8 px margins.
Window tests and pictures: `dist/chat-polish/fast.sh` (`ASSCODE_TEXT=150` for another text size, `THEME=folder` for
another theme). Next: the owner's look on the real desktop. Going back: asscode-1.0.52-1 in dist/.

## 2027-01-01 EST: AC-61, plan ring tips open above (1.0.52-1)

GTK cannot be told to put a tooltip above, so the rail's rings use `ring::tip_above` (a popover with the theme's tooltip
look). Window test `ring_tips_open_above`; its enter event is sent by the test, the invisible display has no pointer.
Next: install and look on the real desktop. The AUR pin (`_commit`, .SRCINFO) still names 1.0.51-1's commit: set it on
release. Going back: asscode-1.0.51-1 in dist/.

## 2027-01-01 EST: AC-60, AssCode fits its tile (1.0.51-1)

Rule from the owner: tiling is always on and decides the size; no rigid sizes. Use `fit::row` for a row of widgets,
`fit::page` for a page, `fit::Split` for two panes; never a width or height request for layout. Cause of the cut-off
bottom: the tallest page and the rail set the window's smallest height. Window tests, all at once in under a minute:
`dist/tiles/fast.sh NAME TEST... tile:SIZE...`. The owner now has AssCode edited from Claude Code.
Next: the owner's look on the real desktop. Going back: asscode-1.0.50-2 in dist/.

## 2027-01-01 EST: AC-59, the icon rail opened no page (1.0.50-2)

Cause: the nav handler read the page name from the button's text; icon buttons have none, so every click was dropped.
Fixed in ui.rs; the Send tooltip's stale lines removed in chat_ui.rs. Window tests: `dist/nav-fix/test.sh` (red.log
before, green.log and big.log after). Lesson: do not call a failing window test "the same as before" without reading the
line it stops at, and do not switch pages behind the rail in a test without one test that presses the rail.
Package: `dist/nav-fix/build.sh`. Next: the owner tries the installed program. Going back: asscode-1.0.50-1 in dist/.

## 2026-12-31 17:38 EST: AC-58, fixed failures leave the list

The owner's standing rule: clear a recurring failure from the failures list when its fix is installed; a real one comes
back. Done for what 1.0.50 fixed: 20 entries cleared, copy in AgentScratch/asscode-dev/failures-cleared-20261231.json.
Left on purpose (not fixed): tail -5 with two files, recipe save without a successful command, two script errors.
Next: watch whether any cleared one returns after AssCode is reopened on 1.0.50; a returning one is real.

## 2026-12-31 16:47 EST: AC-57, the failures that keep coming back (1.0.50-1)

Stage: built and tested in the worktree AgentScratch/asscode-dev/ac55, branch ac-57-failures.
Done: every recurring failure named (BACKLOG AC-57). Four fixes: a path without its folder name is told which file was
meant (lib.rs folder_hint); a failed sandbox command that needed pacman or the home folder is told so
(updates.rs sandbox_note); the failures list no longer teaches AssCode's own refusals of older versions and pairs
"later worked" only with the same program (failures.rs); remember takes replaces and recall shows ids (memory.rs
supersede). Lesson: never run git stash or checkout in a sandbox command: the file changes come back, the .git part
does not (cost one restore from the turn's undo folder).
Installed 16:56 EST (pkexec pacman -U dist/asscode-1.0.50-1-x86_64.pkg.tar.zst; back: the 1.0.49-6 package beside it).
Tool check of the packaged program on the desktop: 241 of 241 (dist/v1050/qualify-desktop.log). Notes: 32 stale ones
retired to the archive (marked "[superseded by note ID]"), 4 current ones written, 3 facts corrected; copies of the note
files before: AgentScratch/asscode-dev/notes-before-ac57. opencode's instructions are no longer shared.
Next: after AssCode is closed and reopened, see live: the folder hint on a path without its folder, the sandbox line
on a failed pacman, the shorter failures list, remember with replaces. Owner rules section 13 still names
/tmp/opencode (the owner's to change; text proposed). Branch ac-54-session-tabs is not pushed (another chat's work).

## 2026-12-31 · 1.0.49-6: short job list (AC-55), a word about the desktop's /tmp (AC-56), `/tmp/opencode` gone

**Stage:** branch `ac-55-friction` (from `ac-54-session-tabs` d643ff8), made in an isolated worktree (`AgentScratch/asscode-dev/ac55`) from the kernel-foundry chat on the owner's word ("fix the friction full permission"; ask_owner: "Say so at once", "I install it", and "opencode dont exist on the pc anymore so erase whatever is causing that").

**Done:** `crates/asscode-mcp/src/updates.rs`: `short_list` and `desktop_tmp_note`; `lib.rs`: `bash_job` list uses the short list unless `all: true`, a failed sandbox `bash` that says "No such file" gets the note. `/tmp/opencode` replaced: sandbox `--dir /tmp/asscode`, `CARGO_TARGET_DIR=/tmp/asscode/cargo-target`; Rust and Python tests use the ordinary temporary folder. Docs `docs/tools.md`, release notes `packaging/release-notes/v1.0.49-6.md`.

**Checked:** three new unit tests; workspace tests on the desktop through `scripts/ram-cargo.sh`: all pass except AC-48 (known). **Clippy is not clean, not from this change:** `asscode-core/src/chat.rs:883` (range pattern), `asscode-app/src/layout.rs:103` and `ui_test.rs:2773` (collapsible if), from the window work before it; left for that chat.

**Installed** 31 Dec 16:33 EST by pkexec from the kernel-foundry chat (owner: "I install it"); all 240 tool checks pass before and after (`dist/v1049-6/qualify-desktop.log`, `qualify-installed.log`). The open AssCode still runs the old tool server: the two changes show after it is closed and opened again. **Next:** after the reopen, `bash_job` action list in a long chat (short), and a sandbox `cat` of a file that is only in the desktop's /tmp (the note). Going back: `pkexec pacman -U ~/Documents/asscode/dist/asscode-1.0.49-5-x86_64.pkg.tar.zst`.

## 2026-12-29 · 1.0.48-1: two cores stay the owner's, build and vm scopes use the other threads (AC-51); built, not installed

**Stage:** committed on `bundled-decisions`. The owner's computer is now a Ryzen 9 9950X3D (16 cores, 32 threads; thread N and N+16 share a core). Owner: "save me 2 rest is for work that leaves you guys 14 cores with threads too so only 28 threads".

**Done:** `crates/asscode-sandbox/src/ram.rs`: `work_processors()` reads the cores from `/sys/devices/system/cpu` and leaves out the two lowest-numbered cores with all their threads (only on a computer with 8 cores or more); every RAM scope gets `AllowedCPUs=` with that list and the entry script refuses to start when `cpuset.cpus.effective` differs; `threads_of`: build and vm = the work threads (28 of 32 here; before 24 and 32), small stays 2. Texts: tool description (`asscode-mcp`), provider instructions, `docs/tools.md`, `README.md`, `scripts/ram-cargo.sh` (same rule, `CPUS=`). Release notes `packaging/release-notes/v1.0.48-1.md`.

**Checked:** unit tests `two_whole_cores_stay_the_owners`, `guests_get_every_thread_and_builds_leave_some` (sandbox crate 16 of 16 with the ignored one, on the desktop through `scripts/ram-cargo.sh`); the real-scope test `ram_profiles_enforce_limits_inside_the_overlay` on the desktop: passes, and now also checks the processors of the scope and that a program cannot move itself to processor 0; `ram-cargo.sh` itself: `nproc` 28, processors 2-15,18-31. Clippy and fmt clean. Workspace tests in the RAM sandbox: all pass but the four that cannot run there (two start a sandbox inside the sandbox, two listen on loopback), as before.

**Not verified:** a live RAM sandbox of the installed 1.0.48-1 (`$ASSCODE_JOBS` = 28, `nproc` = 28 inside `ram_scope: build`); a guest boot with 28 threads. The memory limits (24 / 32 GiB) were not changed: 28 compile jobs share them.

**Next:** the owner runs `bash ~/Documents/asscode/dist/cpu-cores/install.sh` and reopens AssCode; then the live check above. 1.0.48-1 contains 1.0.47-1 (note limit).

## 2026-12-29 · 1.0.47-1: a note may have 1,800 characters and a refusal says the length (AC-49); built, not installed

**Stage:** committed on `bundled-decisions`, not pushed. 1.0.46-1 was installed by the owner on 29 Dec (AC-47 seen live the same day: after the computer's restart of 09:44 the kernel-foundry chat was told of its two cut-off jobs with the first tool result). **Next:** the owner runs `bash ~/Documents/asscode/dist/note-limit/install.sh`.

## 2026-12-29 · 1.0.46-1: the status words in a moving bar (AC-46), cut-off background jobs are told (AC-47); built, not installed

**Stage:** committed on `bundled-decisions`, package built in the RAM sandbox (`dist/asscode-1.0.46-1-x86_64.pkg.tar.zst`), not installed, not pushed. Done from the kernel-foundry chat on the owner's word there; the handoff rows AC-43 to AC-45 of the other chat are untouched.

**Done:** `chat_ui.rs`: the hint beside Send lies in an overlay under a drawn bar that moves while the chat on show is working. `updates.rs`: a background job without result and without runner is told once to its chat. Release notes `packaging/release-notes/v1.0.46-1.md`.

**Checked:** window tests `status_bar`, `long_chat_stays_cheap`, `skip_to_end` on an invisible display (`dist/status-bar/test.sh`), Clippy, fmt, workspace tests with `--no-fail-fast`: all pass except AC-48 (a test that needs `target/debug` in the source tree). **Not checked:** the real window on the owner's screen; AC-47 in a real chat after a restart.

**Next:** the owner runs `bash ~/Documents/asscode/dist/status-bar/install.sh`, reopens AssCode, looks at the bar. Evidence: `dist/status-bar/review.html`.

## 2026-12-28 · Handoff part 1: finish check (AC-42), committed dced71c, not pushed, not installed

**Stage:** installed as 1.0.45-1 (release bump 3bcc580, package in `dist/`, sha256 84d56481…b520); desktop tool check passed (`dist/finish-check/qualify-installed.log`). Not yet seen working in a real chat. The owner tries it next and says "go" before handoff part 2 (helpers, AC-43) starts.

**Done:** `crates/asscode-core/src/finish.rs`: when a chat with nothing queued says it is finished, the project's BACKLOG.md (found in the chat's policy folders) is read. Open rows (Pending, In Progress, Blocked, Implemented but Unverified) whose id the chat's own messages name send the model back, up to 3 times in a row; then a question to the owner. Hook in `chat.rs` `work`; the count resets when the owner writes. Tests: 4 in `finish::tests`, incl. a real chat in a real store.

**Not verified:** a live chat on the installed program; Stop on a real worker; the asscode-mcp bwrap tests and asscode-providers loopback-bind tests (they fail in this sandbox: nested namespaces and bind EPERM). The owner's answer to the question is not acted on.

**Next:** owner installs and tries it (AC-42 evidence in BACKLOG.md); then AC-43 (helpers) on the owner's "go".

## 2026-12-28 · 1.0.44-1: RAM sandboxes wait in line, /scratch on a drive (AC-40, AC-41)

**Stage:** committed locally on `bundled-decisions`, not pushed; installed only if `pacman -Q asscode` says 1.0.44-1. 1.0.43-1 is installed (the owner installed it before 13:40).

**Done:** `ram.rs` `take_slot` (tickets beside the lock, first come first served, ten minutes or the command's own limit; `small` has its own lock file); the result says how long a command waited. `asscode-mcp/src/scratch.rs`: `/scratch` = `<scratch folder>/runs/asscode-<chat>`, sweep to 50 GiB (KEEP stays, does not count), notice past 1 GiB; `settings.scratch` and its box on the Settings page; instructions text. Owner's decisions (asked 28 Dec): results plus builds under 1 GiB; say so and let first-in-first-out clean; delete the 23 GB kernel tree, KEEP stays and may grow.

**On the owner's drive:** `AgentScratch/runs/frl-stock-7.4-20261228/work` removed (23 GB, noted in `retention.log`); `fifo.py` and `README.md` there now say 50 GiB with KEEP not counted. 43 GB kept, 0.38 GiB rewritable.

**Checked:** Clippy, workspace tests, live on real sandboxes (`two_ram_commands_at_once_both_finish_and_scratch_outlives_them`: second waited 3 s, both finished, both files on the drive), the Settings window test with a picture (`dist/scratch-queue/`). **Not checked:** in a real chat on the installed program; a build held up by another chat's build for minutes; the sweep on the real scratch folder (nothing is over 50 GiB).

**Next:** owner installs (`bash ~/Documents/asscode/dist/scratch-queue/install.sh`), names the scratch folder in Settings, then the live checks of AC-36 to AC-41; finish check (AC-11).

## 2026-12-28 · 1.0.43-1: sandbox memory limit, stopped turns, rule check at every way in (AC-36 to AC-39)

**Stage:** committed locally on `bundled-decisions`, not pushed; installed only if `pacman -Q asscode` says 1.0.43-1.

**Why:** on 28 Dec another project (Anvil) sat at one worker for half an hour. A render ran in `ram_scope: small`, waited at its memory limit for 15 minutes and raised the machine-wide stall figure. The same morning a chat's first turn was stopped and the next message was answered without the request, and a continued turn built a kernel on the drive through desktop commands, twice, because nothing said how a RAM build's result reaches the drive.

**Done:** `asscode-sandbox/src/memory.rs` (watch, note, stop), small scope 4 GiB with no waiting zone and a 2 GiB /tmp, `note` in the bash and bash_job results; `chat.rs` `unanswered` (what was asked goes with the next message); `updates::RULES_FIRST` in the continuation, after a stop, in a job tried again and with a mid-turn correction (not for local models: no room in their prompt); `looks_like_build` names a build on the desktop; `$ASSCODE_RAM_HOST`.

**Checked:** Clippy, workspace tests, and live on scopes of its own (`memory::live_a_scope_at_its_limit_is_seen_from_outside`, run with `-- --ignored`): 5 GiB wanted in 4 = ended by the kernel after 0.7 s and named; a job that only waits = stopped after 30 s and named. Logs in `dist/ingress/`. **Not checked:** in a real chat on the installed program; the ignored test `ram_profiles_enforce_limits_inside_the_overlay` (the RAM slot was held by another chat's render all morning).

**Learned:** never write `open(f,'w').write(g(open(f).read()))` in a helper script: the file is emptied before it is read. The one RAM slot for the whole computer is the next thing in the way: a six-hour render in one chat refuses every other chat's RAM sandbox.

**Next:** owner installs (`bash ~/Documents/asscode/dist/ingress/install.sh`), then the live checks named in BACKLOG AC-36 to AC-39; then the queue for the RAM slot (proposal in `dist/ingress/review.html`), finish check (AC-11).

## 2026-12-28 · 1.0.42-1: failure ledger (AC-10), recall across folders (AC-35)

**Stage:** committed locally on `bundled-decisions`, not pushed; installed only if `pacman -Q asscode` says 1.0.42-1.

**Done:** `failures.rs` (store), counted in `call_tool` of asscode-mcp, warning in the failed result, repeat offenders in the instructions, Failures page. `memory::places`: the owner's chat on a list of folders found no meter notes, as they are filed under `/home/gamer`.

**Checked:** Clippy, workspace tests, 234 tool checks, window test with picture, live with Claude Haiku (`dist/failures/`). The error finder was tried on 374 real failed results from past sessions; that showed AssCode's own desktop note being counted as an error (fixed). **Not checked:** local models.

**Learned:** `asscode qualify` from `target/debug` replaces the installed program's record; set a private XDG_DATA_HOME.

**Next:** finish check (AC-11), read-only helpers, hidden browser.

## 2026-12-28 · 1.0.41-1: models search all memory notes (AC-35)

**Stage:** committed locally on `bundled-decisions`, not pushed; installed only if `pacman -Q asscode` says 1.0.41-1.

**Done:** `recall` tool (`memory::search` in asscode-store, tool in asscode-mcp, also offered to local models); the instructions name the number of older notes; deleting a note removes its archived copy.

**Checked:** Clippy, workspace tests, `qualify --tools-only`, and live with Claude Haiku on this build: asked about an old crash, it used `recall` by itself and answered from an archived note (`dist/memory-search/live.log`). The live pizza test of 1.0.40-1 also passed: three decisions in one window. **Not checked:** `recall` with a local model.

**Learned:** live tests use the `asscode` on PATH, so a new tool is not offered until `target/debug` comes first (see the top of `chat_live.rs`).

**Next:** failure ledger (AC-10), finish check (AC-11), read-only helpers, hidden browser.

## 2026-12-28 · 1.0.40-1: several decisions in one window (AC-34)

**Stage:** committed locally on `bundled-decisions` (on top of 1.0.39-1), not pushed; installed only if `pacman -Q asscode` says 1.0.40-1.

**Done:** `ask_owner` takes `questions` (2 to 6); records share a `group` (`asscode-store/src/questions.rs`), one window and one notification, answers handed over together. Release notes v1.0.40-1.

**Checked:** Clippy, workspace tests, `qualify --tools-only`, window test `decisions_together` on an invisible display (`dist/bundled-decisions/`). **Not checked:** a real model choosing to bundle its questions by itself.

**Next (owner's order, 28 Dec):** search of archived memory notes; failure ledger that warns chats and shows the owner (AC-10); finish check, sent back at most 3 times, then ask (AC-11); up to 3 read-only helpers; AssCode's own hidden browser with an empty profile.

## 2026-12-28 · 1.0.39-1: long chats are fast again, Skip to end (AC-31, AC-32, AC-33)

**Stage:** committed locally on `recheck-on-open-and-refresh` (on top of 1.0.38-1), not pushed; installed only if `pacman -Q asscode` says 1.0.39-1.

**Cause of the slowness:** the chat page counted undoable changes by reading every saved copy and making every diff each 350 ms (1.3 GB in the owner's long chat), read the whole conversation again each time, and had one per-frame callback per code box. **Done:** see BACKLOG and `packaging/release-notes/v1.0.39-1.md`.

**Checked:** Clippy, 204 workspace tests, window tests on an invisible display with `dist/long-chat/test.sh` (before/after numbers in before.log, after.log), including `desktop_commits_real_operator_actions`, which only needs a display taller than 720 px (the script makes it 1280x1000). Evidence: `dist/long-chat/review.html`.

**Next:** owner runs `dist/long-chat/install.sh` and restarts AssCode; look at a long chat; `ram_scope: build` should show `$ASSCODE_JOBS` 12.

## 2026-12-28 · 1.0.38-1: Claude jobs refused after the weekly reset

**Stage:** committed locally on `recheck-on-open-and-refresh`, package built; installed only if `pacman -Q asscode` says 1.0.38-1. Not pushed.

**Done:** the meter accepts an unused window without a reset time; opening and Refresh ask it for a new reading (`admission::recheck`). **Checked:** Clippy, workspace tests, 45 meter tests, new app and meter together in a private headless session. **Not checked:** the original failing report was never captured (cause inferred from the timing and a synthetic report with the same error). `desktop_commits_real_operator_actions` stops at the chat box height check in the headless host, on 1.0.37 too.

**Next:** merge to main after the owner accepts it; confirm at the next weekly reset (4 Jan 2027, 02:00).

## 2026-12-26 · 1.0.37-1: web search setup works again (AC-30)

**Stage:** installed and pushed (main; no AUR).

**Done:** the Settings button and `--live-web` do the whole check; plain checks keep passed web tools. **Checked:** Clippy, workspace tests, tool check of the packaged program (`dist/web-check/`).

**Next:** press the web search button in Settings once.

## 2026-12-26 · 1.0.36-1: sandbox commands never collide (AC-24)

**Stage:** committed locally, package built; installed only if `pacman -Q asscode` says 1.0.36-1. Not pushed.

**Done:** the sandbox waits out the kernel's late release of an overlay; the turn's lock carries a note about its holder. See BACKLOG AC-24. **Checked:** Clippy, all workspace tests, `qualify --tools-only` on the build.

**Trap:** `asscode qualify` writes `~/.local/share/asscode/qualification.json` for whatever binary runs it. For a test build set `XDG_DATA_HOME` to a scratch folder, or the installed AssCode has to be checked again (happened once, repaired).

**Next:** owner installs with `dist/never-collide/install.sh`, restarts AssCode; then two parallel calls in a chat.

## 2026-12-26 · 1.0.35-1: sandbox friction round (AC-21 to AC-29), folders anywhere

**Stage:** source committed locally, package built; installed only if `pacman -Q asscode` says 1.0.35-1. Not pushed.

**Done:** see BACKLOG AC-21..AC-29 and `packaging/release-notes/v1.0.35-1.md`: root `/` as the folders' place, ignored evidence comes back, execute bit, `patch_files` action commit, `private_net`, `/ram` kept between calls, one sandbox call at a time per turn, background queue, recent package changes in the instructions.

**Checked:** Clippy clean, 195 workspace tests, `asscode qualify --tools-only` on the build (all tools pass, new cases included), `tests/resume_kill.py`, `tests/auto_continue.py`. Rule from AC-20: run the tool check on every build before packaging.

**Not checked:** AC-24 (parallel calls) and AC-28 (queue) have no automated test.

**Trap:** `asscode qualify --tools-only --rows > file` prints the failing checks with their output; without `--rows` a file only gets the JSON summary. In heredoc Python, never write a backslash-escaped quote inside a quoted string (it failed twice): use the other quote character.

**Next:** owner installs, restarts AssCode; then try parallel calls, four background jobs, a second cargo build in /ram. Mesmerize PK26 (password window after polkitd restart) is a patch to cosmic-osd, separate.

## 2026-12-26 · UNFINISHED: any folder the owner adds is shared (AC-19); bash tool missing on 1.0.33-1 (AC-20)

**Stage:** source edited, **not compiled, not tested, not committed**. The chat lost its `bash` tool after the owner installed 1.0.33-1, so nothing could be built.

**Edited:** `crates/asscode-app/src/folders.rs` (`check()` no longer refuses `.config`, `.local/share`, `.claude`, `.codex`, `.mozilla`, key folders or the home folder; test `any_folder_the_owner_adds_is_shared`), `crates/asscode-policy/src/profile.rs` (loader refuses no folder; AssCode's own policy, config and store inside a shared folder go on the hidden list instead).

**First step for the next session:** `asscode qualify --tools-only` on the installed 1.0.33-1 and read which bash check fails (AC-20); then `scripts/ram-cargo.sh 'cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace'` for AC-19, fix, window test with `~/.config/agents`, commit, package 1.0.34-1.

**Owner rule:** a folder the owner adds is shared. Never add a refusal list for folders again; protect AssCode's own files by hiding them, not by refusing the folder.

## 2026-12-26 · 1.0.33-1: RAM sandbox with 8 threads and room for a build (AC-18)

**Stage:** source committed locally, package built, not installed (password window). Not pushed.

**Done:** `asscode-sandbox/src/ram.rs`: build/vm = 8 threads, 24G/32G/16G memory, 24 GiB /tmp; small = 2 threads. The sandbox sets `CARGO_TARGET_DIR=/tmp/opencode/cargo-target`, `CARGO_BUILD_JOBS`, `MAKEFLAGS`, `CMAKE_BUILD_PARALLEL_LEVEL`, `ASSCODE_JOBS` in a RAM scope. `scripts/ram-cargo.sh 'COMMANDS'` = the owner's RAM build method for this repo (fresh /dev/shm folder, capped systemd scope, removed on exit).

**Owner rule:** builds go to RAM (zram-backed tmpfs), never to the drive. For AssCode use `scripts/ram-cargo.sh`, not a plain `cargo` in the repo. The old `target/` folder (35 GB on the drive) is no longer written to; it is still there.

**Found:** the slowness came from memory, not the processor: the build tree (4.5 GB) did not fit under the old 4 GiB cap that also counts /tmp. And CPUQuota is not enforced on this machine (sched_ext scx_lavd), old or new.

**Trap:** do not point TMPDIR at /dev/shm for the tests: the attachment tests refuse files there ("Choose a regular document").

**Next:** owner installs `bash dist/ram-scope/install.sh`, restarts AssCode. Open: AC-10, AC-11.

## 2026-12-26 · 1.0.32-1: resume safety check (AC-17, the owner's handoff)

**Stage:** source committed locally, package built; see `dist/resume-safety/review.html` for whether it is installed. Not pushed, no release.

**Found already fine:** tool file writes (temp file + rename, checkpoint first), `remember`, chat.json, questions, memory, settings, the queue (sqlite), a tool request is only run when the provider CLI sent it whole.

**Found missing, now done:** no record that a tool call had started (`asscode-mcp/src/journal.rs`: `calls.jsonl`, start before, done after, classes Repeatable / Check / Once, landing checks for edits, commits, owner questions, background jobs, `$ASSCODE_ACTION_ID` for shell commands); the partial answer was dropped (now a `cut` message and part of the continuation prompt, `chat::continue_interrupted`; jobs get `journal::cut_report` in `resume.rs`); a torn last line in the jsonl logs swallowed the next line (`journal::append_line`); eight state files were written in place (`storage::write_atomic`). `asscode journal RUN_FOLDER` prints the findings.

**Checked:** fmt, Clippy clean; workspace tests 192 passed, 0 failed; `tests/auto_continue.py` 6 of 6; `tests/resume_kill.py` 60 runs, 57 real kills, 0 wrong end states; window test offscreen with the cut-off answer on screen. Logs in `dist/resume-safety/`.

**Not covered:** the owner's own MCP servers are not journaled; run_command, tell_owner, open_path are "outcome unknown"; the kill test uses a scripted stand-in for the model; not yet seen on a real logout.

**Trap:** two sandboxed bash calls sent in the same moment can fail with "bwrap: Can't make overlay mount ... Device or resource busy"; send them one after the other.

**Next:** owner installs (`bash dist/resume-safety/install.sh`), restarts AssCode, logs out with a chat working. Open: AC-10, AC-11.

## 2026-12-26 · 1.0.31-1: chats and jobs cut off by a logout continue by themselves (AC-15, AC-16)

**Stage:** source committed locally, package built; see `dist/auto-continue/review.html` for whether it is installed. Not pushed, no release.

**Done:** `chat::running` compares pid and process start time; `chat::interrupted`, `continue_interrupted` (note in the chat, a
prepared turn that tells the model what happened, at most 3 in a row), `chat::stopped` for the Stop button; a first Claude
turn writes its session id to `turns/N/session-begun` so the continuation can resume it; the window continues cut-off chats
8 s after it opens (`chat_ui.rs`, `continue_cut_off`). Jobs: `queue::SESSION_ENDED` for steps stopped by SIGTERM,
`supervisor::continue_cut_off` after `recover()`, count in `STORE/continued.json`.

**Checked:** fmt, Clippy clean; workspace tests; a killed worker process; the window test offscreen (Mesmerize's headless host:
`XDG_RUNTIME_DIR=DIR ~/Documents/Mesmerize/dist-local/tools/headless/run.sh SOCKFILE`, then `WAYLAND_DISPLAY=$(cat SOCKFILE)`;
there is no Xvfb on this machine); live Claude Haiku cut and continued; `tests/auto_continue.py` 6 of 6.

**Notes for the next session:** the RAM sandbox (`ram_scope: build`) has under one CPU core: the app's test build does not
finish in 10 minutes there, and tests that listen on a socket fail in any sandbox. Run cargo tests with `desktop: true`.
Git commits also need `desktop: true` (the sandbox never writes `.git`).

**Next:** the owner logs out and in with a chat working, to see it for real. Open: AC-10, AC-11.

## 2026-12-26 · 1.0.30-1 released on GitHub and AUR on the owner's word

**Done:** source dc6269c, pin 83ff749, package built from the public archive with its tests, main CI and release workflow passed, provenance checked, AUR 1.0.30-1 uploaded.

**Found:** `finish-release.sh` ended with exit 141 before creating anything: `gh api … | head -n1` broke the pipe once there were several releases. The first match is now picked inside jq; the release ran to the end with that line (AC-9 is thereby exercised).

**Rule (owner):** tested work is committed at once; AUR uploads only on the owner's decision, asked for each release.

**Next:** AC-15 and AC-16 (cut-off answers and jobs continue by themselves) are being written in the working tree, uncommitted.

## 2026-12-25 · 1.0.30-1 installed: readable chats, a message box with room, pinned notes, safe program starts

**Stage:** 1.0.30-1 is installed on this machine. Local commits only; nothing pushed, no release, AUR pin not set.

**Done:** all tool calls in one tree at the top of the chat (`chat_ui/tool_tree.rs`), growing and draggable message box
(`chat_ui/composer.rs`), titles that follow the topic (`core/chat/title.rs`), meters for signed-in providers only, pinned notes
and an archive on the Memory page, every program start measured (`sandbox/spawn.rs`). Details and evidence: `BACKLOG.md`.

**Root cause of "Argument list too long":** rules and memory notes together in one `--append-system-prompt` argument, over
Linux's 131,072 bytes. A file by path since 1.0.28-1; now also a measurement before every start.

**Found on the way, fixed in 1.0.30-1:**
- 1.0.29-1 could pull a reader to the end while an answer arrived. GTK reports `page-size` with every layout and also moves the
  view itself while it lays out text, so neither may be read as the owner's doing. Wheel and scrollbar are counted instead.
- After an update `/proc/self/exe` ends in " (deleted)": open chats could not start background jobs or messages.
  `spawn::this_program()` uses the updated file. Chats that were opened with 1.0.29 or older still need one restart of AssCode.
- `finish-release.sh` compared AUR with the source commit's own recipe; now with the last published release.

**Results:** fmt and Clippy clean, 182 workspace tests, 0 failed; each window test passes in its own process (GTK starts in one
thread per process); the main window test 61 of 61; package build and its tests; `pacman -Qkk` 0 altered; meter service untouched.

**Next:** the owner's verdict. Then, on the owner's word, push and release. Open: AC-10 and AC-11 in `BACKLOG.md`.

## 2026-12-24 · 1.0.28-1 prepared: Claude launch failed with "Argument list too long" (os error 7)

**Stage:** 1.0.28-1, released on the owner's request (GitHub and AUR; see the release commits).

**Cause:** all rules went to Claude in one `--append-system-prompt` argument. Linux takes at most 131,071 bytes in one. On this
machine the memory notes (96,786 bytes of text) and the global AGENTS.md (28,752) alone came to 125,538.

**Done:** `claude()` writes the rules to a private file per run (`claude-rules.txt`, 0600, removed afterwards) and passes
`--append-system-prompt-file`. Codex already gets its rules on stdin.

**Checked:** the new regression test failed with os error 7 before the fix and passes after. fmt, Clippy and the workspace suite
pass (`/tmp/opencode` had to be created first). A live Haiku test with rules over 128 KiB passed on a first turn and a resume.

**Timeline:** the global AGENTS.md grew from 20,508 to 28,752 bytes between 12-23 23:43 and 12-24 02:42 and still worked. Notes added
between 09:57 and 11:13 crossed the limit.

**Next:** after installing, run `asscode qualify`, retry the failed chat.

**Memory cap (owner's request):** models get the newest 32 KiB of notes per workspace (at most 200), first in, first out. Saving a
note moves older ones to `memory/<id>.archive.jsonl`; reading changes nothing.

## 2026-12-22 · 1.0.27-1: meter service renamed to mesmer-meter.service

**Stage:** released as 1.0.27-1 on the owner's request (GitHub and AUR; see the release commits). The owner installs it.

**Why:** the owner wants a name that is not mistaken for a leftover and removed.

**Done**
- `packaging/asscode-usage-meter.service` → `packaging/mesmer-meter.service` (same command, `Conflicts=` the old name).
- `METER_SERVICE` in `crates/asscode-providers/src/admission.rs`, the CLI hint, PKGBUILD, README and FILETREE use the new name.
- `packaging/aur/asscode.install` disables and stops the old name, then enables and restarts the new one.
- The readings folder stays `$XDG_RUNTIME_DIR/usage-meter/`, so the widget and older AssCode versions keep reading it.
- Checked: 43 usage-meter tests and the `asscode-providers` tests pass. The install script's upgrade path was not run.
- This machine: `~/.config/systemd/user/mesmer-meter.service` enabled and running; the old home unit went to the trash and the old
  name is masked for the user (the 1.0.26 package still ships and globally enables it). Remove the mask after the next release is
  installed: `systemctl --user unmask asscode-usage-meter.service`.

**Released:** source b666472, main and tag v1.0.27-1 at 893f307, AUR 6e0e411 (tree matches `packaging/aur`). `scripts/finish-release.sh` stopped at its AUR step with "AUR has changed": its base check compares AUR with the source commit's `packaging/aur`, which this source commit itself edited. AUR was confirmed identical to the 1.0.26-1 pin tree, then `ASSCODE_AUR_BASE_TREE=<that tree> scripts/aur-publish.sh` published. Fix the script to take the base from the previous release's pin.

**Next:** the install script was checked with stub systemctl and runuser only; a real upgrade from 1.0.26 is the owner's install.

**2026-12-21 — AssCode 1.0.25-1, Usage Meter fallback.** At the 5-hour rollover Claude Code's `/usage` report failed to parse; the helper cleared its reading and waited five minutes, so admission refused every Claude job. Admission now falls back to the last good reading (`$XDG_DATA_HOME/asscode/last-claude-limits.json`) for up to 6 hours, only with extra usage confirmed off and every window above the reserve or reset since; a current refusal is never overridden. The helper retries after 60 s and keeps a ChatGPT row with its reason. Live probes: admitted on the real meter and on a simulated ValueError state; refused extra usage on, 2% left and a 7-hour-old reading. Source `98f6b1d` passed CI; the GitHub archive matched git archive (207 files, modes). Clean makepkg --check passed 10 Rust test groups and 43 meter tests; both binaries report 1.0.25-1. Pin `ca75988` passed CI; `finish-release.sh` tagged v1.0.25-1, verified checksum and provenance, and published the AUR package. A stale second `gh` account made `gh auth status` fail; the run used a one-off shim adding `--active`. Next: owner installs (`paru -S asscode`) and reopens AssCode.

**2026-12-20 — Local coding candidate 1.0.24-1.** Added route checks, guard and direct modes, one-send receipts, offline qualification and command verification. Private Ollama 0.40.24 with qwen2.5-coder:7b passed the repair, independent test, review and undo on both paths. Earlier plain-answer contract failure led to a typed job outcome. A guarded run was held while capturing video. The workspace suite, GTK, stub broker, one-send recovery and both real repair paths passed. Next verify the public source archive, upgrade and release.

**2026-12-20 — Plasma evidence opening, 1.0.22-1.** The session manager supplied KDE_SESSION_VERSION=6 but the desktop command filter omitted it. This sent xdg-open to kfmclient and a misleading zero exit. Added just the version name. Regression failed before and passed after. Workspace, GTK attachment and draft checks, fmt and Clippy passed. A separate Cargo probe of run_on_desktop reported Plasma 6 and selected KDE with no kfmclient warning. Tab visibility needs owner confirmation. Next verify the source pin and packaged upgrade.

**2026-12-20 — Quit shortcut.** Settings records a GTK accelerator in desktop-layout.json. Default Ctrl+Q uses the normal close request. Private Xvfb and XTest verified exit, reassignment, restart and reset. Removed an invalid CSS class after a GTK critical. Initial test setup lacked /tmp/opencode. Created it and built the CLI, then 25 tests passed. Next check native Wayland. GitHub only.

**2026-12-19 — 1.0.17-1.** Stream saved media into the report, newest checkpoint first, above collapsed details. Local links render as labels. First fixture expected oldest first. Corrected fixture ordering, verified the copied report after removing its private store. Brave played WebM, decoded PNG and toggled details. Original byte checks passed. target/check-257826.log passed 140 default tests, GTK, fmt and Clippy. target/evidence/comparison.html is a synthetic chat with actual private KWin captures. Desktop-only files lack checkpoints. Next verify packaged output and publication.

**2026-12-19 — Markdown and chat scrolling.** Native GTK tags, literal code and visible destinations. Reparse the changing tail, keep tool rows. Follow defaults on in desktop layout. Fixed a GTK callback compile error and a delayed layout failure with a bounded frame check. A parallel follow-up fixture encountered a busy lock, passed serially, then passed in parallel after explicit unlock inside inbox guard. Cause of original contention unconfirmed. Final target/check-191768.log passed fmt, 140 default tests, operator with 130 streaming lines, manual hold and final jump, restart, previews and Clippy. target/markdown-end.png. No live model or sustained performance test. Next qualify a release candidate.

**2026-12-19 — 1.0.15-1 clipboard.** Shared GTK paste signal for button, keyboard and context action. Retain text editing and check attachments before send. 138 tests, Clippy, operator, restart and both themes passed. Private KWin clipboard assertions passed for text, texture, file list and four-file cap. Initial session shutdown returned nonzero with portal mount cleanup issues. Private bus with working replies and --exit-with-session passed cleanly in 0.87s. No live provider test. Archive matched, clean makepkg checks and protocol plus 20 tools passed. Package SHA-256 f2df0ab8f5ae9d69fadb26651203e484a7ff328cf80aa2fd0cc21b4e3712425c. Next publish after packaging CI.

**2026-12-19 — 1.0.14-1 local chat drafts.** Save private text and normalized attachments on chat switches and window close. Clear on successful send. Keep Ctrl+Enter beside status. Owner confirmed corrections during a turn and readable popups on 1.0.13-1. Formatting, Clippy and 138 default tests passed (24 ignored). Initial GTK fixture correctly rejected a nonprivate store. Fixed the fixture to use 0700. Separate-process and same-window restart checks passed with deleted source files, isolated chats, clearing and no auto-send. Adwaita light/dark and desktop operator actions including correction delivery passed. CI 50481187971 failed from competing GTK main contexts. Isolated restart in a subprocess. Both fixtures together passed locally and source CI 50481736147 passed. All 184 files and executable flags matched 449a1d7. Clean makepkg --check passed including draft roundtrip, SHA-256 597aa3e331a844dc201446f9d82a3219aeb2be43736373afb3c9c4b57fe4e112. Packaged versions, Wayland blur and native decorations checked. Protocol and 20 tools qualified. Next publish after packaging CI and confirm installed behavior after owner upgrade. No crash recovery guarantee or live model qualification in these checks.

**2026-12-19 — 1.0.13-1 workspace blur.** GTK 4.24+ now requests compositor blur only on the main window. With the desktop theme, installed 1.0.12-1 omitted set_blur_region and the candidate sent it. Both requested KWin decoration mode 2. Two-window test showed only one blur request and both Adwaita decision snapshots had alpha 255 throughout. Formatting, Clippy, 137 tests passed, 22 ignored by default. Initial missing /tmp/opencode corrected before compilation. Source CI 50476883889 passed. All 183 archive files and executable flags matched source 50dec8a. Clean makepkg --check passed, package SHA-256 e5669bccba195659d39fbd8659cc7928dda27ee66d580143996be16efb989daf. Both packaged binaries reported 1.0.13-1. Three packaged previews requested blur and KWin decorations. Next publish after packaging CI. Final focused Mineral Glass appearance needs desktop review.

**2026-12-19 — 1.0.12-1 package pin.** GitHub CI 50472805576 passed for c8cf1c4afd57edf0ee981771641a7cf04b86e8e7. All 182 source files and executable flags matched. Clean AUR build passed 42 Rust tests and 15 meter tests with two Rust tests ignored. Local package SHA-256 1e107dda087045405f2ac178806823043b5e74f45ffc63b3f83de604d8d78db5. Both binaries reported 1.0.12-1 and the packaged window negotiated KDE server decorations. Next verify the release signature and published AUR tree. Owner installs locally.

**2026-12-19 — 1.0.12-1 chat attachments and GTK windows.** Direct snapshots for up to four local files per message, including static PNG previews for Claude and Codex. Ollama text uses its reserved input budget. No new model file access. Real plan-only Claude and OpenAI turns each identified PLUM72 and a blue circle from two generated files, 29.05 seconds combined. Workspace tests 137 passed and 22 ignored. Formatting and Clippy passed. Initial GTK test used an invalid list item type, corrected to a checked object downcast. Switched from a guessed test executable name to Cargo JSON. The light and dark GTK fixtures verified drop, removal and question answers. After correcting initial focus both question captures were fully opaque. GTK emitted the RADV nonconformance warning. Wayland showed KDE decoration mode 2 requests and replies for both windows. Exact compositor effects and interactive file picker remain owner checks. Next verify CI, package and publish without a local install.

**2026-12-19 — 1.0.11-1 AUR pin.** Source 5c6d9710a42e2010a3fe9391e7c8ec9c5ecd50f5 passed GitHub CI 50464699349. GitHub archive matched 177 files and executable flags. Native GTK package SHA-256 44b03542a93d8ab9672a79f1c1d95b9cc7baf58640d31fa5238fd7eda5a7db88. The earlier local Claude-only build with the same version is obsolete. Package checks passed 39 Rust and 15 Python tests, two Rust ignored. Both binaries reported 1.0.11-1. Packaged CLI admitted the live Claude report in strict mode and rejected missing or enabled credits and stale data in isolated fixtures. No prompt, provider qualification or local install. Next verify the release workflow, provenance and AUR HEAD.

**2026-12-19 — GTK desktop for 1.0.11-1.** Owner added removal of Appearance before publishing. Removed the page, controls, style provider, material renderer, QuickJS and shaders. The sidebar toggle now writes desktop-layout.json. Prior implementation and notices remain in 02f09bd. The optional Plasma widget is separate. GTK preview captured on Wayland and cropped for the README. GTK emitted a RADV nonconformance warning. No direct Vulkan or C++ dependency in the binary. Formatting and Clippy passed. One automatic assignment fixture lost a temporary folder when the run shared XDG_CONFIG_HOME. With the normal test environment 134 passed and 20 were ignored. Rebuild the AUR pin from this combined source, verify CI, release and AUR.

**2026-12-19 — 1.0.11-1 Claude meter.** Based on upstream 4f4469f. Installed 1.0.9-1 reported expired login, 1.0.10-1 lacked billing confirmation. Claude Code 2.1.352 structured `/usage` returned both plan windows, Fable and credits off with zero cost and zero turns. Disabling nonessential traffic returned no limits. Live fetch plus 50 cached reads took 0.803 seconds. All 15 meter tests passed. Formatting and Clippy passed. First workspace test failed because target/debug/asscode was absent. Building the workspace first with target linked to RAM yielded 135 passes and 21 ignored. No model qualification or local installation. Next verify the packaged helper and release pin.

**2026-12-18 — AssCode 1.0.10-1 release pin.** [Merged source CI](https://github.com/TheAssFoundation/asscode/actions/runs/50271805494) passed. The AUR recipe pins `fcad939648fca268ff763a27daf62ec76108a5b4`. All 209 files matched the reviewed Git tree. Archive SHA-256 `97d36a36b9d5c18d8be326009b6ba9c596005f13abfbf6322d0a5275a4e6064f`. Arch makepkg passed 40 Rust checks and six meter tests with two ignored Rust tests. Repeated the checks after adding the meter guide to the package and compared both executables byte for byte.

The outer build environment denied Bubblewrap's network namespace setup. An offline stock Arch 7.3.9 QEMU guest passed 220/220 protocol and tool cases across 19 tools with CLI SHA-256 `50630990632d2e9a85c143de229ce6b5a97735a462c4deecd8a561f8eaa74ae0`, identical to the installed CLI. No provider sign-in, hardware Vulkan or live Plasma session was tested. In disposable Pacman roots with scriptlets disabled, fresh install and upgrade from the 1.0.9-1 recipe produced identical files, with zero altered entries. Removal left no package files. Verified the GTK title and fallback preview, widget files, offline unit enable/disable, helper output and nine release scenarios using a local Git remote and simulated GitHub responses.

The status-line fixture showed 90% and 75% remaining. All five Claude admission probes refused the missing extra-usage setting. No chargeable requests were made. The release notes and upgrade message call out that limitation. The optional Unreal guard remains outside the package. The tag, attested GitHub release and AUR upload are separate from this pin. See [release instructions](docs/releasing.md#finish-an-approved-release-from-arch).

**2026-12-17 — AssCode 1.0.9-1 release pin.** [Source CI](https://github.com/TheAssFoundation/asscode/actions/runs/49979604366) passed. The AUR recipe pins `8150d6f781e1343c0c9a75212196ad685a5b9185`. All 202 files and executable bits in GitHub's archive matched the tested source. The [GitHub release](https://github.com/TheAssFoundation/asscode/releases/tag/v1.0.9-1) and [AUR package](https://aur.archlinux.org/packages/asscode) use the same full version.

The clean AUR build passed 40 tests (two ignored). All 69 payload files matched the local candidate, including both executables: 237/237 checks, all 22 tools through Claude and Codex, and `AssCode 1.0.9-1` on Wayland. A fresh install, upgrade from 1.0.8-1, integrity checks and removal passed in an isolated pacman root without scriptlets. Checked Plasma widget discovery, service enable/disable and a CPU reading separately. Release receipt on the build machine: `target/asscode-1.0.9-1-receipt.json`. Next on this machine: when existing jobs finish, update with `paru -S asscode` and reopen AssCode. KVM is a separate opt-in under Settings.

**2026-12-16 — 1.0.9-1 local candidate, Settings-only desktop access and RAM sandboxes.** Source `8150d6f`. The saved desktop switch is now authoritative. Both foreground and background requests return immediately when off; legacy desktop questions are dismissed silently. KVM has its own default-off switch. Only `ram_scope: "vm"` receives `/dev/kvm`. `small` and `build` run inside the usual overlay with 8 GiB private tmpfs, checked user scopes and no user bus. A shared host lock replaces an experimental fixed scope name which could remain busy between short jobs. Ordinary sandbox `/tmp` is still 256 MiB.

Verified formatting, strict Clippy, 135 workspace tests (21 ignored), five extra private KWin tests and the opt-in `cargo test --locked -p asscode-mcp ram_profiles_enforce_limits_inside_the_overlay -- --ignored` check. Kernel policy, both policy hook suites, gameplay gates, portable supervisor and transfer fixtures passed. A separate MCP exercise checked two restarts with a pre-KVM settings file, repeated no-dialog refusals, device isolation, KVM API 12, timeout, background stop, native/overlay mutual exclusion and reuse of the slot.

Clean makepkg build from a local Git archive: 40 package tests passed, two ignored; 237/237 tool checks and all 22 tools via Claude and Codex. The CLI, desktop binary and actual Wayland window agreed on `1.0.9-1`. Fresh installation, upgrade from 1.0.7-5 and removal passed in a disposable pacman root without scriptlets. Local package: `target/asscode-1.0.9-1-x86_64.pkg.tar.zst`. Next: install the candidate and restart to use it locally. Public GitHub and AUR remain at `1.0.8-1`; for publication follow `docs/releasing.md` with the reviewed archive pin.

**2026-12-16 — AssCode 1.0.8-1, one release number.** Cargo now supplies the full number to the CLI, desktop `--version`, window title and header. The GitHub release workflow checks both binaries, the tag and Arch metadata; the AUR publisher checks the latest public GitHub release. Bump the app version and reset the revision to 1 for code changes. See [releasing](docs/releasing.md).

[Source CI](https://github.com/TheAssFoundation/asscode/actions/runs/49967236753) passed for `1e96442`. Formatting, strict Clippy, 135 workspace tests, five extra GTK tests and 40 package tests passed (20 workspace and two package tests ignored). All 200 archive files matched; the Vulkan checksum check passed. The AUR window reported `AssCode 1.0.8-1` and both binaries agreed. Full qualification: 234/234 cases, Claude 28/28 and Codex 29/29, all 22 tools through each. Verified fresh install, upgrade from 1.0.7-5 and removal in a private pacman root without scriptlets; tested Plasma, service enable/disable and meter updates separately. Release evidence: `target/asscode-1.0.8-1-receipt.json` on the build machine. After updating with `paru -S asscode`, reopen AssCode to see the new number.

**2026-12-16 — AssCode 1.0.7-5, title bar and GitHub Actions.** The header and desktop window title use the running build's version. The AUR recipe embeds `pkgver-pkgrel`; other builds use Cargo's workspace version. A private Wayland session reported `AssCode` for the old package and `AssCode 1.0.7` for the new development build. Workspace tests (135 passed, 20 ignored), five additional GTK checks, formatting and strict Clippy passed.

The [1.0.6 run](https://github.com/TheAssFoundation/asscode/actions/runs/49760122691) flagged `actions/checkout@v4` for Node.js 20. Its failed test was the separate GTK GitHub-page issue. Both workflows already used checkout v5 as of `211a64f`. The tag workflow still indirectly used Node.js 20 for provenance; replaced that action with `actions/attest@v4`. Verified the three actions' upstream manifests target Node.js 24. AUR revisions do not trigger a tagged GitHub binary release.

[Source CI](https://github.com/TheAssFoundation/asscode/actions/runs/49963340107) passed with zero warnings for `5ed4ca84193b47f3bbde373ccfb0d8322cf1db53`. All 199 archive files matched, including a Vulkan checksum cross-check. The clean package passed 40 tests (two ignored), and the running Wayland window reported `AssCode 1.0.7-5`. Full isolated `asscode qualify`: 234/234 conformance cases, Claude 28/28 and Codex 29/29 checks, all 22 tools through both providers. Fresh install, upgrade from 1.0.7-4 and removal passed in a disposable pacman root without scriptlets. Checked the packaged widget, service enable/disable and meter updates separately. Next on the owner's machine: `paru -S asscode`, then reopen AssCode and check the title.

**2026-12-16 — AssCode 1.0.7-4 release pin and installation checks.** [Source CI passed](https://github.com/TheAssFoundation/asscode/actions/runs/49955861354) for `f5a4a1aeaf8d10059df799621fc6e2a6367c10b8`. The GitHub archive matched the local Git archive (199 files and executable bits). SHA-256 `64d91710986eda39e560239ad38f50b45d9c281e4d767c5f8c992ef4da42e3ed` also matched on Vulkan. Clean makepkg build: 40 tests passed, two ignored. The packaged CLI passed 234/234 cases across all 22 tools with the optional language servers and web helper available. Its sandbox saw all 34 previously hidden Unreal files and `test -x` passed for `UnrealEditor`.

Disposable pacman root: fresh install, upgrade from 1.0.7-3, integrity checks (zero altered files) and removal passed. Tested the unchanged migration function separately in a temporary home, the packaged widget registration, service enable/disable and daemon updates without live plan queries. The packaged window mapped and submitted four frames under virtual KWin with the Vulkan worker active; it closed normally and the supervisor released its lock. Next for this machine: install the [AUR package](https://aur.archlinux.org/packages/asscode) with `paru -S asscode`, restart AssCode and qualify the provider on first use. Desktop commands require opt-in. The full eight-hour Unreal run is separate.

**2026-12-16 — Desktop commands and secret file visibility, release candidate for 1.0.7-4.** Finished the inherited runner and wired it into Bash, Settings, the permission dialog, job status, chat, recipes and evidence pages. Ordinary Bash still uses bubblewrap. Desktop calls need a separate opt-in, write immediately without copy-back or Undo, and support detached jobs up to 24 hours. A launch or stop request is distinct from the result. Fixed a reproduced mismatch where an exit-7 background command was audited as failed but returned a successful MCP response. The optional name-only mode keeps secret-looking files available to programs while withholding contents from file tools. Both switches default off. The owner's local policy now lists EngineWire's `unreal` tool with a file-backed header.

Verified: 135 workspace tests passed (20 ignored), five additional virtual KWin tests passed, formatting, workspace check and strict Clippy passed. The development CLI passed 217/217 conformance cases for the 19 tools installed in the isolated profile. A guarded offscreen Unreal launch through AssCode's desktop Bash and the Codex client with AssCode's generated provider configuration returned the live level summary, 12,601 actors and zero unsaved packages. Shut down the test editor and confirmed the guard was free. A short job verified the eight-hour setting and reconnection, not eight hours of execution. No cloud model turn was used for this check. Next: verify the pinned release archive, package and upgrade, then publish the owner-approved AUR update. Provider qualification runs with the first message after installation.

**2026-12-16 (night) — 1.0.7-3: the shared-folder fix is out.** Owner chose "ship now". Pushed `18d60150bdbc78d39d6a5597fa45898bf903bbd5` to GitHub `main`; the downloaded archive matched `git archive` file for file (198 files), SHA-256 `d03d21732bc966beab294d340db8412cb08d9de01a813ddf0fbafd1758070355`, also matched on the GPU. `makepkg --cleanbuild --check` built 1.0.7-3 in RAM: 40 package tests passed, same 97 package entries as 1.0.7-2, no missing libraries. From the built package: `qualify --tools-only` 191/191; through its MCP server on the owner's folders 34 of 34 engine files visible and `UnrealEditor` executable; in a throwaway pacman root install of 1.0.7-2, upgrade to 1.0.7-3 (0 altered files), removal (0 files left) and a fresh install passed (install script unchanged, not run there). Owner's AssCode rules file: the duplicated 127-line block removed and the Unreal rule reworded to the owner's rule (one editor at a time, through the guard); the copy in Documents matches. Next, chosen by the owner: a "desktop commands" switch so jobs can start Unreal through the guard, secret-looking files kept on disk but never shown by the file tools, and EngineWire listed in the policy (the "my own MCP servers" switch was on with no server listed, so jobs never had it).

**2026-12-16 (evening) — A shared folder is shared whole. Development checkout, not installed, not pushed.** Owner rule after five "blocked" reports: "if I share a folder that's the law", "no more symlink lies at all, none". Cause found on the real machine: bash hid 34 Unreal Engine files including `UnrealEditor` because `perf` keeps a second hard link to each in `~/.debug`. Removed every link-count check (bash mask, read, view, search, write, edit, patch, delete, undo, rule approval, command inputs, gameplay evidence, policy adapter); writes replace the one name given. File tools follow symbolic links that stay inside the folders and apply the real path's rules; a link that leaves is refused by name with its target; `list_dir` shows link targets. bash no longer drops a command's new symbolic links silently: build-output links stay in the sandbox, others are named as not kept. Check access rewritten to list what is really out of reach. Evidence: real MCP server on the owner's policy, installed 1.0.7-2 0/34 engine files visible, this build 34/34 with `UnrealEditor` executable, 25 secret paths still hidden; `asscode qualify --tools-only` 191/191; workspace tests, fmt, Clippy -D warnings; `tests/kernel_policy.py`, `policy_hooks.py` (both modes), `supervisor.py --portable`, `opencode_transfer.py`, `gameplay_gates.py`; five GTK tests on a private virtual KWin including the Check access window. Not done: release build, version bump, AUR pin, install (needs the owner). Open decision for the owner: a host-side way to start Unreal through the `unreal-run` guard; bash cannot do it (own process space, guard outside the folders, six-hour ceiling). Also noticed, not changed: `~/.config/asscode/AGENTS.md` still says Unreal is "always started by the owner's tooling" and its last 127 lines (290-416) are an exact copy of lines 163-289.

**2026-12-16 — Folder diagnostics first, development only.** Bash reported 34 masked Unreal hard links including UnrealEditor. The desktop guard is outside the selected folders. Owner selected diagnostics without a host launch action. Added Folders → Check access using the same visibility and scan code as Bash, on a background thread. Shows metadata and link counts, withholds protected names and checks guard metadata without executing it. No permissions, installation or FastGeo job changed. Initial module order failed fmt and was corrected. Job b1797459596103044775 passed formatting, diff check, strict Clippy, MCP tests (16 passed, two ignored) and two Folders tests. Fixtures cover external links, protected aliases, internal links, changed visibility and missing/present guard. No xvfb-run. Next verify the GTK snapshot on the desktop against the 34 reported links and actual guard before considering a guarded launch path. No eight-hour retry.

**2026-12-16 — Owner tested and approved the app-only build.** Pushed `1f8fad98ce6367214ad3497122f07cd73e9835ae` to GitHub `main`. [GitHub CI passed](https://github.com/TheAssFoundation/asscode/actions/runs/49832964603). Published [AUR `asscode 1.0.7-2`](https://aur.archlinux.org/packages/asscode) at `187b6906de0aeac68c92831972240069900f8f74`, pinned to that exact source. A fresh public AUR clone matched all three package inputs. GitHub's source archive SHA-256 is `9ecfa5001d35a57d4b14e116657da591f9ac0ae15d9b324391a15d9bd7a238e4`; all 197 paths matched the local Git archive.

The isolated `makepkg --cleanbuild --check` run passed 40 tests (two ignored) with no packaging warnings. Verified all 27 Mineral Glass files, three SPIR-V modules, 199/199 packaged CLI tool cases and an active Vulkan worker with zero blur requests under virtual KWin. Disposable pacman install, upgrade from `1.0.7-1` and removal passed. Both installations reported 97 files and zero missing. Verified the widget registration, service enablement and daemon output without plan logins; tested the local-copy migration with a separate temporary home. The test launcher stays pinned to the approved build.

Next: update the installed package with `paru -S asscode` when desired.

**2026-12-16 — App-only Mineral Glass, local test build.** Removed the compositor glass switch, Wayland capability probe, desktop effects launcher and automatic contrast. The 16 Vulkan materials stay opaque. **Panel tint** changes the panes above them; **Light text** and **Dark text** remain fixed across material changes. Old automatic selections load as light text, old manual choices are preserved, and old glass flags are ignored. GTK 4.24+ gets a scoped `backdrop-filter: none` rule so a theme cannot re-enable blur for AssCode.

The release build, formatting, Clippy with warnings denied and 22 desktop unit tests passed. Two additional GTK tests passed in virtual KWin. A Wayland trace with the old saved glass setting counted one blur region on `b7ca479` and zero on this build, even with a test `gtk.css` requesting blur. The Vulkan sweep verified opaque pixels for all 16 materials, manual text colours, pause, motion, unmap, fresh surface and resize. An earlier synthetic hide/show on a reused surface produced a GDK 4.24.2 timing warning during Wayland configure. The final test recreates the native surface after checking the hidden frame. The interaction check used GTK Cairo with the material renderer on Vulkan. A deliberately missing driver exercised the palette fallback.

Next: try **AssCode Test → Appearance** from the existing test launcher. The desktop update reuses the qualified CLI from `b7ca479`.

**2026-12-16 — Mineral Glass, post-1.0.7 local test build.** The 16 saved Appearance choices now select the actual [Mineral Glass shaders](crates/asscode-app/assets/mineral/README.md) from `73c05dd`. A bounded Vulkan worker renders the animated Chapter I backdrop and selected material under the GTK workspace. The desktop remembers **Animate material**, pauses when hidden, and reports the palette fallback if no suitable device is available. Updated the build workflows, installer notices and README screenshot. The AUR source pin still represents its published build; see `docs/releasing.md` for the next pin.

Verified the original 21 upstream files against Git, all three SPIR-V modules, formatting, workspace Clippy and 125 workspace tests. Six additional desktop checks passed in virtual KWin. The hardware check passed Vulkan validation on a Radeon RX 9070 XT: 16 distinct textured frames, motion, pause, hidden/resume, saved settings and resize. Forcing a missing driver exercised the fallback. A separate broader GTK interaction run with GSK Vulkan reported a zero-count `vkWaitForFences` call in GTK 4.24.2 `gsk_renderer_unrealize` (traced in GDB); that suite passed validation using Cairo for GTK with the material worker still on Vulkan. The tarball installed to a scratch prefix with matching binaries and all 27 material files. The test CLI passed 199 qualification cases and both providers passed 22 tools each.

Next: open **AssCode Test → Appearance** and check the material while reading a real chat. The app and CLI are staged separately from the system installation.

**2026-12-16 — Agent tools and revisions, post-1.0.7 source update.** Request revision requeues the last step with owner feedback and fresh verification. Retry step recovers older jobs stuck in Needs revision. Retries restore a task/step handoff and continue an open Git checkout. Desktop and CLI Undo preflight the open attempts together and refresh the combined diff. Send correction uses the next AssCode tool result; late input carries over to the next chat turn or job retry.

`search_files` now pages by file and counts every matching line in files-only mode. Added `read_file` line ranges, grouped `patch_files` preview/apply/undo, live `job_status` verification, scoped background job discovery and notices, clangd support and project recipes saved on request. See [tool examples](docs/tools.md#working-in-small-steps) and [local model limits](docs/providers.md#ollama-with-asscode-tools).

Workspace build, format and Clippy with warnings denied passed. Workspace tests: 125 passed, 19 ignored; five additional desktop tests passed in virtual KWin, including the chat and job correction controls. The portable supervisor, gameplay gate fixtures, budget, kernel policy, both policy hook suites and OpenCode transfer passed. The production MCP server found both matching files in the 2,049-file pagination regression (0.67 s including handshake). A scripted Ollama endpoint with real workers verified a 2,000-character correction, late-input blocking, retry context and fresh check evidence.

Full `asscode qualify` passed in a separate profile on the owner's machine: 199 checks across 23 groups, including web tools and real rust-analyzer and clangd in temporary mounts. Claude Code 2.1.337 and codex-cli 0.178.0 each passed with all 22 tools through MCP. Tested CLI SHA-256: `49a4c90ffa09ef0ca6ce66f0da0e3043012ae4792500d6ddc8b43c0119f0f659`. Next: try a revision on a real project. The language servers are optional local dependencies; install the desired one before qualifying the deployed build. This is a source update on `main`, with no release tag or package change.

**2026-12-16 — Next update, not released.** After 1.0.7 the owner still saw the old app: an earlier build in `~/.local/bin` is found before `/usr/bin`. At the owner's request, the package's install script now moves that copy (programs, launcher, icon) to `~/.local/share/asscode/replaced-local-copy`, as the installing user. Tested with a scratch user and a stand-in for systemctl, not through pacman.

**2026-12-16 — 1.0.7.** The owner's update to 1.0.6 hung for three minutes and then refused both Claude and Codex. Cause: pacman now runs install scripts without network; the qualification there waited for connections and saved both network errors as failed checks. Installing no longer checks anything; the first message or job for a provider does, inside the app, after the sign-in is confirmed. Checked with the real codex 0.178.0 against a stand-in model server: it ran AssCode's tools without asking for permission, and its own tool list is unchanged. Without network the check now ends in seconds and records nothing. Not tested: the new first-message check with a real plan.

**2026-12-16 — 1.0.6.** The owner tested the app and accepted it for GitHub and the AUR. Contains the owner's earlier unreleased edits, shared context, Automatic self assign, the GitHub page and tell_owner. Both plan CLIs passed `asscode qualify` on the owner's machine with the build before tell_owner. The AUR recipe is pinned in a separate commit, as docs/releasing.md asks. `docs/github-review-push.md`, the AUR preflight notes and the EngineWire review stay local.

**2026-12-16 — tell_owner, source only.** A model can show a notification and say it aloud, after the owner allows it. Tests, GTK run, Clippy and tool qualification passed on a copy, with stand-ins for the notification service and espeak-ng. Not tested: a real popup and real sound. The PKGBUILD needs `espeak-ng` as an optional dependency, next to `github-cli`.

**2026-12-16 — Automatic self assign: folders are the truth, source only.** The owner's first test queued nothing, because an unregistered brief beside a ledger was held back. The ledger check is gone, the owner can choose the model, and the switch looks for work at once and then every 3 seconds. Checked with the real desktop, supervisor and queue on a copy: an unregistered brief beside a ledger was running within 2 seconds of the window opening (its stand-in model server then refused the request). Still not tested with a real plan.

**2026-12-16 — Automatic self assign rebuilt, GitHub added, source only.** The owner reported that auto-assign did nothing. Causes: it read only files directly in the folder on screen, needed a model chosen first, started nothing at 50% weekly allowance or less, ended with the window, and the window dropped clicks while another action was loading. Now the owner assigns high, normal and low priority folders, one list serves the page and the switch, and the status line says what it waits for. GitHub: sign-in in Settings, a GitHub page, and pushes that send exactly what was shown. See README and DECISIONS. Workspace tests, GTK tests as CI runs them, Clippy, formatting and tool qualification passed on a copy. Not tested: a real GitHub sign-in, push or pull request (stand-ins for gh and GitHub were used) and a real provider job started by the switch. Nothing was committed, installed or published. Next: the owner tries both with `scripts/check-shared-context.sh --open`; `github-cli` should become an optional dependency in the next PKGBUILD.

**2026-12-15 — Shared agent context, source only.** Built from the owner's handoff: new crate `asscode-context`, the `shared_context` tool, a Settings section, `asscode context`, a loaded-files row in chats and `context.json` per turn and attempt. See docs/context.md for the rules, what was checked on disk and what is untested. Developed on a copy of this checkout and applied on top of the uncommitted work here; nothing was committed, installed or published. Workspace tests, the GTK tests as CI runs them, Clippy and formatting passed there, and `asscode qualify --tools-only` passed for every tool offered. `tests/supervisor.py` fails there with and without this change (the container's python3 is outside /usr). `scripts/check-shared-context.sh` on this machine (builds on the side, checks every rule against the real folders and proves the build with the Claude and Codex CLIs without touching the installed AssCode's qualification record) passed there on 2026-12-15 at 20:17: all 18 tools it could check (not `lsp`), Claude Code 2.1.337 and codex-cli 0.177.4, and known phrases found again in real Claude Code and Codex sessions. The first `--open` window refused every chat: it was given the record of the build before it, and AssCode itself accepted a CLI result from another build, so its automatic check never ran. Both fixed: `--open` qualifies first and opens only on a pass, and a record of another build now starts the automatic check (`cli_verdict`). Next: a live chat with sources on (`--open`).

**2026-12-15 — 1.0.5 candidate.** Review explains check evidence. Handoffs run serially with optional assignment above 50% weekly remaining. Release tooling verifies pinned archives with optional Vulkan checking. Update the AUR pin separately after source publication.

**2026-12-15 — 1.0.5 release candidate, unpublished.** Updated Cargo.toml and Cargo.lock. Isolated Review checks, serialized and automatic handoffs and archive verification from unrelated edits in `../asscode-1.0.5/`. See its SESSION.md for failure evidence and release steps. Architecture map proposed for AGENTS.md, approval r1797338847166637204. Offline patch comparison, Vulkan hashes, format, Clippy and release build passed. Initial supervisor fixture failure resolved by building the debug CLI first. Workspace retry had 78 passed, 19 ignored and one loopback EPERM in mock Ollama. Package check also blocked there. Next run full desktop checks and qualification via the isolated release script. GitHub push dry run lacked authentication. AUR publisher identity unavailable. No install or upload.

**2026-12-15 — Serial handoffs and owner-enabled automatic assignment.** Owner chose strictly more than 50% weekly remaining and only open registered briefs directly in the selected folder. The per-store queue serializes all handoffs while independent jobs can still run. Handoffs has a session-only opt-in with an explicit cloud model and status. The desktop checks the local ledger and plan every 15 seconds. The supervisor checks again before dispatch. No external ledger writes or automatic approvals. See README for behavior and remaining manual choices.

The first queue fixture used a nonprivate temporary directory and failed the 0700 guard. Corrected the fixture to let AssCode create its own private store. With local changes present, 36 targeted tests passed, one ignored. The standalone `projects/asscode-auto-handoffs.patch` against 6d01095 passed 32 targeted tests, one ignored, formatting and Clippy with warnings denied. Job b1797338051621281528 returned 0. A two-slot CLI supervisor recorded 19 fixture events with no handoff overlap, an independent job overlapping and a synthetic 50% weekly automatic dispatch blocked before model launch. GTK Broadway could not listen on its private Unix socket (EPERM). The GTK operator test was extended but its button interactions, live provider usage and rendering remain unverified. No install or publication. Next check the desktop toggle in a qualified test build with a disposable ledger.

**2026-12-15 — Review check evidence, source only.** The old exact-match rule missed common commands such as `cargo test --locked` and reset evidence on every successful `bash_job` call. The tool server now records background IDs, completion status, repeats, command truncation and workspace change information. Review and the evidence page explain what ran or why verification is missing. Jobs with tools are asked to check the final edits and report limitations. Existing outcomes and manual approval remain intact. See `docs/tools.md` and `crates/asscode-core/src/checks.rs`.

Two original baseline tests passed. On a clean archive of `6d01095` with only the relevant source edits, 27 core tests, 7 MCP tests and the desktop Review/Undo/evidence test passed, with two MCP tests ignored. Formatting and Clippy with warnings denied passed. Background completion was tested with synthetic runner records and real temporary file copy-back. The owner's original private attempt was unavailable. Next verify a real background test and Undo in a separately qualified desktop build. No install, publication or approval performed.

**2026-12-15 — Desktop AUR build confirmed.** Owner reported makepkg completion at 04:54:31 EST. Inspected `packaging/aur/asscode-1.0.4-1-x86_64.pkg.tar.zst` and verified checks enabled, matching recipe, source and install script, binaries and desktop payload. See `docs/aur-preflight-1.0.4.md` for hashes and limitations. Next correct the pinned README’s obsolete signing instructions and validate installation and live behavior before publication. No install or upload performed.

**2026-12-15 — Owner chose SHA-256 and optional Vulkan verification.** Supersedes the previous personal release-key plan. AUR pins the GitHub archive for `6d01095`, with regenerated metadata. Both preflight modes verified source without uploading. GitHub release workflow retains automatic keyless attestation and checks the checksum. RX 9070 XT matched 141 files, the archive and nine vectors. CPU hashing was faster. Four package rejection tests and two GPU output rejection tests passed. Full evidence including warnings and earlier failures in `docs/aur-preflight-1.0.4.md`. Release build and staging succeeded, package checks remain blocked by mock loopback EPERM. Next follow `docs/releasing.md` in a clean host build environment. No publication, install, commit or live harness change.

**2026-12-15 — AssCode AUR release preflight and GitHub workflow proposal.** Confirmed the owner's watchdog push on GitHub main at `6d01095`. See `docs/aur-preflight-1.0.4.md`. Release build and staged payload checks passed. Hold publication pending a real signing identity, public key, updated metadata, signed tag and clean package checks. The mock Ollama listener failed to bind loopback with EPERM. Across targeted release tests 51 passed, 1 failed and 2 were ignored. No package installation or publication. Owner chose Review then push for future GitHub access. `docs/github-review-push.md` describes a desktop-only one-use approval for the exact changes and destination including main. No runtime changes. Next steps are maintainer signing preparation, host package checks, and separate review of the GitHub proposal.

**2026-12-15 — Job inactivity and manual Resume, development checkout only.** The reported 15-minute wording identifies the supervisor idle path. The original attempt is unavailable, so the reason it went quiet is unknown. The allowance guard has separate wording. The old sampler could miss Claude deltas below 4096 bytes of process I/O per five seconds with low CPU and no transcript or tool log growth. It also skipped review transcripts and could expire just before a scheduled sample.

The candidate records a single dot at most once per second in a private `model.progress` file on nonempty Claude text, thinking or tool input deltas. No delta content is copied into that file. The supervisor checks main and advisory review output and takes a final sample at the idle deadline. Per owner choice a silent worker is terminated and reaped, its task pauses in Review with the last observed signal, and only Resume retries the unfinished step. Inspect existing changes before retrying. No automatic replay. The desktop default remains 15 minutes. Plan admission, usage checks, cancellation and the six-hour limit are unchanged. No database migration or retroactive change to old failures.

Baseline `cargo test --locked -p asscode-core --lib activity_tests` passed 5/5. With the candidate, all 23 core library tests and 10 provider launch tests passed. The simulated 900-second deadline covers a final small event, genuine inactivity and the hard ceiling. The real sleep worker with a one-second test limit passed in the suite and three more times (2.10, 2.11, 2.10 seconds). Core and provider Clippy with warnings denied passed. First desktop fixture failed at backend.rs:1346 because it selected Work queue for a paused job. Corrected the fixture to use Review and exercise the actual Resume action. Both `idle_task_view_offers_resume` and `task_view_shows_diffs_and_undo_restores_files` passed, as did desktop Clippy with warnings denied, `cargo fmt --all -- --check` and `git diff --check`. Existing unrelated checkout edits retained.

Next, owner review and qualification of a separate build, then verify a live Claude job with sparse output and compare against the prior build using the same prompt. Check a genuinely silent job pauses once, stays paused through restart and retries only on Resume. Live Claude behavior, desktop rendering and performance remain unverified. No installed files or live jobs changed.

**2026-12-14 — EngineWire binary preflight.** Updated docs/enginewire-review.html with the sandbox AssCode SHA-256 and refreshed source references. The sandbox ELF lacks the checkout’s three header markers. Verify the active supervisor and test with a synthetic marker before live use. No registered commands or host controls for the required editor, installed policy, chats, private scan or submission. All ten live checks remain blocked. No live changes to restore. Next step is the owner-operated session described in the review.

**2026-12-14 — EngineWire recheck supersedes the earlier configuration finding.** The working tree uses Claude headersHelper and Codex env_http_headers. Updated docs/enginewire-review.html. AssCode Bash job b1797301759081240526 reported exit 101 for `cargo test --locked -p asscode-providers --lib` with 23 passed, 1 failed and 1 ignored. Synthetic header tests passed. The fake Ollama listener failed to bind loopback with EPERM at http.rs:218. All ten live checks remain blocked. Verify the installed build and use an owner-operated session with Unreal, settings, both chats, private scanning and handoff access. Restore the backup and previous switch state afterwards. No live setup or cleanup here.

**2026-12-14 — EngineWire live test blocked.** See docs/enginewire-review.html (HTML requested by this brief). No live checks or token scan. Provider code writes file-backed headers to temporary CLI configs, conflicting with the original-file-only criterion. Resolve that before live testing. Owner-operated Unreal, installed settings, both provider chats, private store verification and handoff submission are unavailable in this session. No live setup to undo. Owner chose restoration of the policy backup and previous switch state after the future test.

**Owner's release rule:** during rapid iteration, do not push to GitHub or publish to the AUR. Push and release only a build that passed fmt, clippy, tests and a full `asscode qualify` on the owner's machine with no further changes after that run.

**Owner's review format:** reports, review pages and evidence for the owner are Markdown (`.md`); the owner opens them in a browser Markdown viewer with a dark theme. No HTML review pages for new work.

**Stage:** MCP tool layer live: qualified tools for Claude and Codex through the supervisor; providers, desktop queue/review/history.

**Evidence:** see `PROGRESS.md`. The old evidence-forgery regression now rejects the false report after a forced restart. The original AgentForge repository remains intact.

**Resume:** work from the native supervisor and typed evidence contracts. Add the durable standalone coding run and its provider boundary. For gameplay phase testing, the trusted Unreal collector must assemble the six independent receipts from the real production build and gameplay.

The native queue now wires the six gameplay gates into review and approval. The official repository is private at `LucipurrsDad/asscode`. Hosted GitHub Actions are disabled while included-only execution is unverified; the workflow and reproduction commands are committed.

The locked release CLI `0.1.0` is installed at `~/.local/bin/asscode`. The full local integration suite passed against the identical staged install. No service was started.

**Desktop milestone:** The GTK 4 desktop is installed separately at `~/.local/bin/asscode-desktop` with launcher `org.asscode.Desktop`. Local queue, approvals, saved sessions and theme persistence passed the real GTK widget test. KWin received the app's blur region through GTK's Wayland background-effect protocol. The installed desktop is open for the owner; its supervisor was not started. Continue standalone proposal and cloud provider work next.

**2026-12-11 night:** providers crate and provider queue step, Usage Meter admission (`~/.config/asscode/providers.toml` = usage-meter on this machine), desktop provider/model pickers with live streaming, supervisor autostart and stop-on-close-when-idle, folder/file dialogs and remembered handoff root. Verified: real Claude and Codex answers through the supervisor, Fable refused, Ollama blocked by the guard while Unreal ran, GTK test, all suites. Resume: AUR optdepends/release, Diff and Usage views, real gameplay receipts.

**2026-12-12:** MCP tool layer (stdio, rmcp) with qualification gate per binary and per CLI version; Codex profile hardened after the probe found built-ins left on; real tool jobs verified for Claude and Codex. Resume: Diff view and checkpoint rollback for tool writes, Ollama tool loop (guard needs multi-turn), AUR packaging.

**2026-12-12 (later):** diff view and undo for model writes (checkpoint-or-refuse, conflict-safe undo), and the CLI gate now proves every tool through every CLI version. Resume: Ollama tool loop, AUR packaging.

**2026-12-12 (evening):** full bash (sandboxed copy, changes applied back with checkpoints), search_files, find_files, edit_file; hard-link leak fixed; 69 cases, all nine tools through both CLIs. Resume: Ollama tool loop.

**2026-12-12 (night):** Settings page (network, own MCP servers; all off), network question dialog, overlay bash, read_only/sandbox_only, [mcp_servers] passthrough verified with a stand-in server via both CLIs. Resume: try EngineWire live when an editor is up; Ollama tool loop.

**2026-12-12 (late):** provider dropdown offers only providers found working (others named with the reason); fallback icons so dropdown arrows and the app logo show under icon themes that lack them; README "What you need".

**2026-12-12 (late night):** Chat page with tabs and real CLI sessions; New policy for a folder; .git write guard. Resume: Ollama tool loop; live EngineWire test.

**2026-12-12 (night, later):** instructions for all providers, remember tool + Memory page, Continue in chat, own Codex home. Owner must press Log in to Codex in Settings (Codex unavailable until then). Resume: Ollama tool loop.

**2026-12-12 (night, last):** ask_owner tool + question window. Resume: Codex sign-in by owner, then qualify; Ollama tool loop.

**2026-12-12 (night, review):** fixed new-folder writes, workspace path in instructions, remembered tools checkbox; Codex signed in and qualified (11/11).

**2026-12-12 (night, models):** named model lists (Fable/Opus/... and Codex's account list), Claude sign-in in Settings, model_used shown.

**2026-12-12 (night, secrets):** hidden paths + secret guard across all tools; Documents policy hides the recovery codes.

**2026-12-12 (night, scan cache):** incremental secret/hard-link scan for bash (warm 0.57 s on ~/Documents).

**2026-12-12 (night, scan cache 2):** find_files/search_files list files from the scan cache (0.7 s warm for 521k files).

**2026-12-12 (night, multithreaded):** parallel scan + multithreaded search replace the cache (bash scan 0.25 s, find 0.23 s, search 0.73 s warm on ~/Documents). Open: web search source for models (free, e.g. self-hosted SearXNG) if the owner wants it.

**2026-12-12 (night, web):** web_search/web_fetch via SearXNG; both CLIs 13/13; live chat verified.

**2026-12-12 (morning):** evidence pages in the browser; GPU hang investigation for ShrinkBallwood running separately (Saved/GPUHang-20261212).
**2026-12-12 08:15:** fixed 'Starting supervisor…' stuck after launch (newer supervisor message now replaces the older one); desktop installed and checked by close/reopen.
**2026-12-12 (late morning):** bash on bun workspaces fixed (hard links by inode); Folders page replaces policy files, several folders per policy (owner's: Documents + projects).
**2026-12-12 (afternoon):** agent wishlist done: search paging/skip build output, real paths in bash, named hidden files, view_image, GPU switch (Vulkan + Cycles HIP verified), background bash jobs (bash_job); 16/16 tools qualified on both CLIs. Desktop install + supervisor restart pending (window open).
**2026-12-12 (evening):** qualify retries a skipped tool list; e2e for Codex too (both 9/9); EngineWire test brief in high priority; Open review page button; AssCode 1.0 submitted for owner verification (Reports/AssCode 1.0 - 2026-12-12/index.html); GPU: ping-pong never hangs, random jumps with FastGeo off running.
**2026-12-12 (late):** Fable admission tested (refused only while its own week is used up). Gate 5 brief in normal priority. Ollama gets AssCode tools (own tool loop over the same MCP server; schema-bounded replies; e2e 9/9 with qwen2.5-coder:7b and qwen3.5:4b on CPU). Next: owner's verdict on AssCode 1.0; EngineWire brief when Unreal is free.
**2026-12-12 (night):** Gate 6 done: CI green on GitHub (fmt, clippy -D warnings, tests incl. GTK under Xvfb, red-team suites); v1.0.0 released (tarball, SHA256, Sigstore provenance verified); AUR package asscode published (owner's account CommanderBeef, key ~/.ssh/aur) and installed from the AUR in clean Arch 142/142; README screenshots. Fixed on the way: git missing killed qualification; a failed case ended the suite; Stop right after start; CI runner quirks. Next release: bump Cargo.toml + PKGBUILD, release notes, tag, scripts/aur-publish.sh. Review: Reports/AssCode Gate 6 Release - 2026-12-12/index.html.

**2026-12-13 (bash copy-back fixes, from an AssCode chat):** `git_ignored` now asks the closest repository holding each path (repos nested in a folder, e.g. `projects/<name>/target/`, were never consulted, so their build output was copied back). Folders a bash command deletes are removed on the host once empty, deepest first (never a folder root, `.git`, a protected or hidden path, or a symlink); undo of a deleted file recreates its folder. Unit tests in `asscode-mcp` (`bash_apply`). Verified in the chat sandbox: `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -D warnings` clean; `cargo test --workspace` all pass except `asscode-providers http::tests::streams_a_chat_from_a_fake_ollama` (loopback bind refused in the sandbox, untouched code); `asscode-app` backend tests need `/tmp/opencode` to exist. Not yet done: an `asscode qualify` case for a nested repository, install of a new build. Resume: rebuild/install, re-run the chat probes (nested-repo `target/` must stay in the sandbox; `rm -r` of a folder must remove it on the host).

**2026-12-14:** `asscode qualify` now covers the 12-13 bash fixes: a nested project's own `.gitignore` keeps its `target/` in the sandbox, and `rm -r` of a folder removes it on the host (undo brings it back). Written and clippy-clean, not yet run (needs bubblewrap). README no longer says briefs only get a plan (fixed in 1.0.2). Resume: run `asscode qualify --tools-only` on the owner's machine.

**2026-12-13 — Gate 5, source verification only.** The starting checkout had uncommitted changes for all seven features, including the worker activity timer. Preserved those changes. Extended worktree review for disjoint paths, conflict refusal and interrupted workers. Added a live worker stop test using synthetic readings, checked future timestamps, tightened shell check recognition and kept completion detail. Moved plan restoration before admission, added retry coverage, marked checks and notes stale after Undo, reset per-job options, added a GTK Usage capture assertion, required actual error diagnostics in LSP qualification and added tests/gate5_providers.py for the installed two-provider workflow. See docs/gate5-review.html for evidence and limitations.

AssCode Bash reports show formatting, locked build, Clippy, gate5_budget and gameplay gates passed. Workspace totals were 52 passed, 19 ignored, 1 failed (fake Ollama loopback bind denied). Intermediate E0382 in the expanded test fixed by borrowing the audit path. GTK could not initialize. Kernel, policy hooks in both modes, portable supervisor and transfer checks failed at Bubblewrap. Tools-only qualification returned 1 twice, most recently 11/15 tools passing with 24 failed cases. No rust-analyzer was present. No installed changes, real jobs, screenshots, commit or handoff submission. Next use an owner-operated isolated host with a display, working namespace and loopback fixtures, rust-analyzer and plan logins. Repeat all gates before deployment, verify the desktop is closed, qualify the installed build, collect real evidence and submit for owner review.

**2026-12-14 — 1.0.4.** Cause of "the Usage Meter has no Claude plan-limit reading": two widget instances share one helper; after a reboot the instance with live plan limits off held the lock. Fix: the helper's state carries `live_limits`; a standby with `--live-limits` asks a writer without them to step aside (`takeover` file). The Usage Meter now ships in `usage-meter/` with the login service `packaging/asscode-usage-meter.service`; `admission::ensure_meter` starts it when no helper publishes limits (also at desktop start). Sidebar + Usage page show plan bars (`admission::meters`). `asscode qualify` draws rows with progress bars on a terminal (`--json` / non-terminal keep JSON, `--rows` for logs); the AUR install script runs qualify as SUDO_USER and restarts the meter. Gate 5 work rebased on 1.0.3 (one duplicated activity block removed). Verified on the owner's desktop: fmt, tests, release build, live limits within 4 s of the service starting, qualify with both CLIs (17 tools), JSON and rows modes. Clippy's last finding (is_multiple_of) fixed after that run. Not verified live: Gate 5 features in real jobs, the AUR install script under paru.
Later the same day: PR #1's qualify cases (nested project, deleted folder) found that undo refused files whose folder bash had deleted (`target()` needs the folder); `changes::undo_all` now treats them as absent and recreates the folder. qualify prints each failed case's detail. Jobs run `asscode qualify` themselves when the CLI version is unchecked (`qualify_now`, locked next to the record). Note: qualifying a dev build (`./target/release/asscode qualify`) replaces the shared record, so the installed build then reports its CLIs as unchecked until it is qualified again.

**2026-12-14 — EngineWire owner preflight.** Supervisor stop_reason_tests documents this model-reported blocker. Synthetic `_mcp-headers` probe returned unknown command (1) from sandbox /usr/bin/asscode and the expected JSON (0) from target/release/asscode. Added scripts/enginewire-check.sh. First offline validation missed the CLI's stderr diagnostic (1), corrected capture and passed check (0) using the real release helper and both policies. A simulated ss result pointing at Bash was refused, and the fixture's original policy stayed unchanged. No live token accessed. No installation, Unreal launch, provider runs, private scan or submission. Live checks still 0/10. Owner next runs the editor via unreal-run, then `bash scripts/enginewire-check.sh live` with other AssCode work closed. Separate test config and store, shared plan logins and qualification record. Requalify the installed CLI afterward even if interrupted. Keep receipts, screenshots, counts-only private scan and project comparison for review. Follow-up proposal for the repeated blocked job: mark desktop prerequisites in the brief UI and show the owner the missing steps before queueing. Test both missing and ready prerequisites against today's repeated blocked attempts without granting new access.

**2026-12-14 — EngineWire listener preflight.** Owner run ended before qualification. Latest project log shows a listener starting and stopping, but launch flags differ, so it cannot establish this run's PID. Updated scripts/enginewire-check.sh to wait up to 180 seconds for an initially absent listener and distinguish address, count, missing PID and later disconnect errors. Shell syntax, offline check and simulated empty-then-wrong-process refusal passed. No host editor control, live checks or qualification performed.
The first fixture lacked an editor path. Made path lookup failures explicit and repeated with a placeholder path, confirming refusal of the wrong executable.

**2026-12-14 — Repeated 180-second timeouts.** Latest project log visible at 03:37 UTC recorded native MCP start at 03:16:59 and stop at 03:19:27, with an assertion during shutdown. No newer startup seen there. Cause of the owner's timeouts remains unknown. Added explicit owner-only `bash scripts/enginewire-check.sh start` mode, with editor-slot and port checks, launch via unreal-run, early exit reporting and per-launch identity verification. `live` remains attach-only. Syntax and offline policy checks passed. Synthetic runner returning 37 and simulated busy editor both produced the expected refusals. No actual editor, provider, qualification or installed change from this session. Next owner runs start when free, keeps the terminal open and checks the reported PID for manual shutdown.

**2026-12-14 — Fab startup.** Owner-launched session logged native MCP startup at 03:39:53 UTC before Fab reported missing persistent auth and failed exchange-code fallback. UE 5.6.1 FabAuthentication.cpp calls LoginUsingExchangeCode with an empty string after a failed persistent login. Fab.Login opens the account portal in a visible editor. Added -DisablePlugins=Fab only to future offscreen start calls, following the project's Hero2 precedent. Syntax, offline preflight and synthetic launcher argument checks passed. No engine, project, login or running session changes. Actual offscreen behavior and interactive login remain unverified.

## 2026-12-19 — 1.0.16 chat delivery

Busy chat accepts text and attachments. A test exposed a duplicate turn while an item was in flight. Separating waiting and sending files fixed it. Workspace tests, clippy, GTK operator, draft restart and light/dark checks passed in isolation. Provider delivery was simulated. Check the release package and live use after installation.

Source 19a6391 passed GitHub CI. Clean makepkg --check passed. Local package SHA-256 739094dc64620f40f9f142787b363698ceb5db5049e615c4b5dc939d04650498. Extracted binary passed the protocol and all 20 tool checks. Next verify release provenance and public AUR tree.

2026-12-19 — Archive 7928cfc matched source. Clean makepkg --check and protocol plus 20 tools passed. SHA-256 7beb41e1dcb081600745c95c0d16ef3c325c2d297327a5d977b32bd4a1fa997f. Browser fixture passed for job and chat reports after removing the source store. Packaged chat HTML identical to debug build. Verify release provenance and public trees.

**2026-12-20 — 1.0.20-1 source.** The installed 1.0.19 client kept two notes and rejected six WebPs for each KDE portal, Dolphin drop and Dolphin clipboard test. Private nested KWin allowed native Wayland interactions after Xvfb drag failed and direct KWin on Xvfb lacked DRI3. Candidate kept 2, 6 and 8 distinct files and typed text on each route. Reopened drafts retained every other item after one removal. XFixes captured the Copy hand. Format, Clippy, 144 workspace tests, focused private clipboard, draft restart and operator checks passed. Offline provider fixtures only. Next verify archive, package, upgrade and public release.

## 2026-12-20 · Evidence reviews, 1.0.21-1 candidate

Separate development worktree from e94e59e. Added local report references, native chooser, provider branch checks and masked command display. Provider transcript stubs, four core branch pairings and a private GTK chooser test passed. The GTK fixture uses a worker receipt stub and preserves two files and draft text. Build first failed on moved GTK handles, then lint flagged nested conditions and item order. Corrected those before rerunning. No live provider calls. Next check the final package, desktop registration and publication. Video stays local. Fresh history and tracked workspace checks depend on local records. Cross-provider packets are bounded.

## 2026-12-20 · Quiet background completions

Isolated checkout from 0526df4. Version 1.0.23-1 removes the desktop notifier's scan of bash-jobs. Command receipts and status collection stay intact. The completion regression failed on 1.0.22-1 and passed with success, failure, timeout and cancellation fixtures after the change. Cargo workspace tests, rustfmt, Clippy with warnings denied and the running supervisor question test passed. Logs are under target/quiet-{before,after}.log. Test packaging from the reviewed archive next. No live replacement.

Packaging check passed against the exact GitHub archive of 244b597. Source CI 50679885103 passed. makepkg --cleanbuild --check produced local 1.0.23-1 with SHA-256 d64249a5f83cdc62cb49acb1f1d0cf2318d0ffcaa99f2a6a336c38a3de08cdef. The release workflow and AUR publication follow the packaging commit. Owner installs separately.

## 2026-12-20 · Local broker CI

Source run 50686749805 failed shell qualification on Noble. Bubblewrap 0.9 lacks overlay support. Built and checked upstream 0.13.1 with Meson 1.3.2. Pin it on the disposable runner only. Recheck CI and the new source archive before release.

## 2026-12-20 · Local profile account isolation

CI 50687339334 passed. During staged GTK startup a fresh local-only profile still invoked hosted login stubs. Disabled those checks, login actions and GitHub access in that profile. Added a desktop regression. Workspace, Clippy, offline web helper, login sentinel, route preview and private GTK tests passed. Rebuild the pin and check the final packaged profile matrix next.

## 2026-12-20 · 1.0.24-1 packaging

Source dafa2ef passed CI 50687857268. The codeload tree matched git archive and the recipe verified. Local package SHA-256 6cf99955fe5fbb0f44dc0b8a44806c83783efcdf596fcd5355d5ec7c016131c0. Disposable install, 1.0.23-1 upgrade, removal, four startup profiles, private service payload and widget passed. The packaged CLI passed the real public-path repair and undo with installed weights. Next verify packaging CI, release provenance and the public AUR tree. Owner installs separately.

## 2026-12-21 · Text size (1.0.26-1)

Owner on a 4K TV at 100 % scale found AssCode text too small. Added Settings › Text size (A−/A+ in 10 % steps, 70–300 %, Reset) and Ctrl +/−/0, stored as `text_size` in desktop-layout.json. It scales only this process's `gtk-font-name`. fmt, Clippy -D warnings and 165 workspace tests passed. New GUI test `text_size_controls` passed in a private nested KWin (`target/textsize-proof/run.sh`, `each.sh`), and its 100 %/160 % shots are under target/textsize-proof/. In that nested session `evidence_chooser` failed at `same.is_sensitive()` on both this change and unchanged dedc33a, because there was no ready provider (CI starts tests/fake_ollama.py). All other ignored GUI tests passed. Checkboxes and icons don't scale with text. The attach dialog size is COSMIC's portal (cosmic-files fixed 1024×640), not AssCode.

Released 1.0.26-1. Source cbeeb3b passed CI, packaging commit 088219f with tag v1.0.26-1 passed the release workflow and provenance, AUR 90f9759 (PKGBUILD/.SRCINFO/asscode.install byte-identical to packaging/aur). Clean makepkg --check package SHA-256 8452a851984620b009fe00cffdae1e09f7f39ade616def28c93b091439b7a65f. Two release snags: finish-release.sh stopped on `gh auth status` because an inactive stale gh account failed (fixed with `--active`, cbeeb3b), and then the AUR base-tree guard compared against the intermediate unpublished pin ff953f8. Verified the AUR was still exactly the 1.0.25-1 tree ad16d30 and published with ASSCODE_AUR_BASE_TREE set to it. Lesson: make the pin commit directly on top of the final source commit, with no commits in between. Installed was still 1.0.25-1. The owner updates.

## 2026-12-30 (AssCode chat): window will not narrow when tiled (AC-52)
- Measured, not guessed: the test chat's smallest window width was 771 px. Labels that do not wrap set a minimum as wide as their whole text (the tools checkbox needed 440 px). The code boxes were not the cause (removing their width setting left 771 px).
- Fix: layout::wrap_labels (ui.rs calls it once after the content is set): labels not cut with an ellipsis wrap, long words break (owner's choice). Test ui::tests::code_block_lets_the_window_narrow: fails before (771 px), passes after (562 px, code box inside its text).
- Build: /ram/acbuild.sh (network on) then /ram/acrun.sh TEST LOG (private_net on; the two steps must be separate calls: no network inside a private_net call, and the display needs private_net). Full GUI run: 12 pass, 6 fail; 3 pass alone, 2 need a machine-id file, 1 (desktop_commits_real_operator_actions) fails the same without this change.
- Committed locally 17831d0 on bundled-decisions, not pushed. Not installed: AssCode 1.0.48-1 is still the installed program. Owed: a package (version to decide), install, owner's look at a tiled window; labels created later (chat tabs, dialogs) are not covered by the one-time pass.

## 2026-12-30 (AssCode chat): 1.0.49-1 packaged with the window-narrowing fix (AC-52)
- Commits (local, not pushed): 17831d0 the fix and its test, 54a1f7c version bump 1.0.49-1 (Cargo.toml, Cargo.lock, packaging/aur/PKGBUILD).
- Package: dist/asscode-1.0.49-1-x86_64.pkg.tar.zst (sha256 87cade3254b1429e…), built by dist/v1049/build.sh from the committed tree; metadata checked (asscode 1.0.49-1).
- Not verified: the packaged program's own tool check (bwrap nesting limit in the build sandbox); the tiled window on the owner's screen.
- Next: owner runs `bash ~/Documents/asscode/dist/v1049/install.sh` (pkexec; restarts AssCode), then drags the window narrow with a code block in the chat.

# Backlog

Every owner request for AssCode, with its acceptance criteria and evidence. Statuses: Pending, In Progress, Blocked,
Implemented but Unverified, Verified, Owner Deferred, Owner Cancelled. "Verified" means checked against the criteria; only
the owner decides that something is done. Pictures and the clip: `dist/ui-round/review.html` (local, not in git).

## Open

| Id | Requested | Requirement | Status | What remains |
|---|---|---|---|---|
| AC-14 | 2026-12-26 | Audit the "Run Boot Check" chat: why three turns failed, and that no work was lost | Verified (audit); proposal open | Audited 26 Dec from the chat records. Every failed turn is the provider's own refusal, returned in place of an answer: "Codex reported an error: This content was flagged for possible cybersecurity risk" (OpenAI, turns 2 to 4 of that chat and 3 of 5 in the follow-up chat, including the plain question which rule was broken). AssCode showed it word for word and retried nothing. The flagged turn had made 97 tool calls; their results were on disk and in Mesmerize's backlog, and a Claude chat finished the work from there (Mesmerize d175b04). Owner, 26 Dec: solved by not using OpenAI. No AssCode code was changed. Proposal, not started, owner decides: when a provider refuses a turn, say so in plain words under the error (the files and the backlog are untouched; the same chat will be refused again because the whole conversation is sent each time) and offer "continue in a new chat with another provider" carrying the project's backlog. |
| AC-VM25 | 2026-12-25 | Record the guest tools for AssCode sessions | Verified | qemu-system-x86 11.2.0, virtiofsd 1.15.0 and busybox 1.36.1 are installed (25 Dec 23:51). `~/Documents/Mesmerize/scripts/guest-run.sh GUEST_SCRIPT OUTDIR [FILE...]` boots a throwaway KVM guest on this computer's /usr; 11 guests ran on 26 Dec with `desktop: true`. In sandboxed bash it fails, also with `ram_scope: "vm"`: /dev/kvm is there, but virtiofsd may not open its socket ("Error creating listener: Operation not permitted"), tried twice on 26 Dec. So: guests that need /usr run on the desktop. A way without virtiofsd (qemu's own 9p share, modules in the initrd) would let them run in the sandbox; not built. |
| AC-9 | 2026-12-22 | `scripts/finish-release.sh` stopped with "AUR has changed" when the source commit itself had raised the version | Implemented but Unverified | Compares AUR with the last published release now; that value equals the live AUR tree (46ae03e1, read only). The whole script runs at the next release |
| AC-10 | 2026-12-17 | Owner rule: a failure and friction ledger kept by the supervisor, not by models | Pending | Tool calls and their results are stored per chat; nothing collects failures across chats |
| AC-11 | 2026-12-25 | Owner rule: the supervisor compares a "finished" claim with the project's `BACKLOG.md` | Pending | Needs a design: which file, and what happens to a chat that stops early |
| AC-12 | 2026-12-14 | EngineWire (Unreal) through AssCode, live | Implemented but Unverified | Works with a stand-in server; no recorded run with a live editor |
| AC-13 | 2026-12-16 | A model can speak to the owner (`tell_owner` with sound) | Implemented but Unverified | The popup is tested; nobody has recorded hearing it |

## Verified on 2026-12-25 (installed as 1.0.30-1), awaiting the owner's verdict

| Id | Requirement | Evidence |
|---|---|---|
| AC-0 | Go through older session notes and chats and add what is still open | `SESSION.md`, `PROGRESS.md` and every chat message in the store that names AssCode were read. Result: AC-9 to AC-13. Chats from other apps were only searched, so this is not proof that nothing else exists |
| AC-1 | All tool calls of a chat under one collapsible tree at the top, none inside the conversation | Window test, pictures old and new, clip |
| AC-2 | Message box resizable by hand, grows by itself to half the height, then scrolls | Window test (sizes measured, also after a restart), pictures, clip |
| AC-3 | Plan meters only for providers that are signed in | Test of the filter with one, two and no signed-in providers, and the pictures (Claude and ChatGPT signed in) |
| AC-4 | The chat title is renewed now and then to match the topic | With the first answer, then every third message. Real Haiku requests gave "Fix tiled window shadows and widgets" and "Video wallpaper pausing when windows cover it" |
| AC-5 | Handoff "AssCode memory launch hardening", items 1 to 5 | See below |
| AC-6 | Scrolling up during an answer stays put (fault in 1.0.29-1, found after installing it) | Window test 61 of 61 runs; an earlier attempt at the fix failed 1 of 30 |
| AC-7 | The review-chooser test read this computer's plan meter and failed when a plan was used up | The test has its own runtime folder now |
| AC-8 | Open chats keep working after AssCode is updated | Found when a background job failed after the 1.0.29 install. Test replaces a running program; and the installed build, replaced under its open window, answered a real message |

### AC-5: "Argument list too long (os error 7)"

**Root cause.** All rules and memory notes went to Claude in one `--append-system-prompt` argument. Linux allows 131,072 bytes
in one argument, including its closing NUL. The notes had grown until rules and notes together passed that.

| Item | Done |
|---|---|
| 1. Memory out of the command line | Claude reads it from a private file by path (since 1.0.28-1), Codex and local models on stdin or over HTTP |
| 2. Cap by bytes if it stays in argv | Does not apply: it is no longer there. Models still get at most 32 KiB of notes, counted in bytes |
| 3. Measure before every start | `asscode-sandbox/src/spawn.rs`: names the argument or variable and its size, never its contents, and starts nothing |
| 4. Pinned notes | Pin on the Memory page or `remember` with `pin`; up to 16 KiB; never moved out. The archive brings older notes back |
| 5. Tests | `claude_launches_with_a_300_kib_memory`, `claude_launches_with_one_200_kib_note`, `a_pinned_note_survives_eviction_and_an_archived_one_comes_back`, `an_oversized_argument_is_named_instead_of_os_error_7`: all pass |

The earlier brief on the same fault also asked for prompts over 128 KiB and 2 MiB with repeats:
`long_prompts_arrive_whole_every_time` sends 129 KiB, 2 MiB and 5 MiB three times each and compares every byte.

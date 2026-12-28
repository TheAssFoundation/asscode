# Providers

AssCode reaches models through three providers. None uses an API key; no request is billed per token.

| Provider | Transport | Account check | Streaming |
| --- | --- | --- | --- |
| Claude | `claude -p --output-format stream-json --include-partial-messages`, `--tools ""`, `--strict-mcp-config`, `--setting-sources ""`, `--no-session-persistence` | `claude auth status`: `authMethod` must be `claude.ai` (plan login) | token deltas |
| OpenAI | `codex exec --json --ephemeral --skip-git-repo-check --sandbox read-only -` | `codex login status`: must be the ChatGPT login | finished messages |
| Ollama | the operator's local-model guard when installed (`~/.config/agent-rules/bin/intern`), otherwise `POST /api/chat` on the configured loopback address | `GET /api/tags` lists the installed models | guard: final answer; direct: token deltas |

The CLIs are optional dependencies, found on `PATH` or in `~/.local/bin`. They run with a cleared environment
(only `HOME`, `XDG_*`, `LANG` and `PATH` pass through, so an `ANTHROPIC_API_KEY` or `OPENAI_API_KEY` in the
user's shell is never inherited), in an empty private working directory, with a parent-death signal.

## Honest answers

The CLIs' own tools are off. Jobs with tools get the qualified roster for their provider and build, plus any owner-enabled external tools. Jobs without tools get standing rules
(`JOB_RULES`, passed to Claude in a private file with `--append-system-prompt-file`, prepended for Codex and Ollama): no tools, no imitation
tool calls, no facts about files or systems that are not in the given text ("to verify" instead), and a short
**Summary** first. A model that still writes imitation tool calls is stopped after three; an answer containing any is
flagged in the task view, because its "findings" are invented. Found 2026-12-12: an untold Claude invented a whole
repository layout behind fake Bash calls, and haiku looped on fake calls until stopped.

## Jobs

A provider job is a queue step (`{"kind":"provider","provider":"claude|openai|ollama","model":null|"…","prompt":"/abs/file","timeout_secs":900}`).
The supervisor runs it in its own process (`<exe> _provider ATTEMPT STEP`). The live text goes to
`attempts/<n>/stream.txt`, which the desktop shows while the job runs; the answer goes to `result.json`. Exit 3 marks
the task blocked (admission refused, provider unusable), 4 failed; the reason is in `reason.txt`. Ollama steps are local
model work and run one at a time, like guarded intern steps.

## Admission (included usage only)

Before every Claude or OpenAI job the plan's limits are checked, fail closed, from the Usage Meter's readings
(`$XDG_RUNTIME_DIR/usage-meter/state.json`) when available:

- the reading is at most 15 minutes old and not stale;
- Claude: usage credits / extra usage are off; every window (5 h, week) has at least `min_remaining_percent` left;
  a model with a limit of its own (for example Claude Fable's weekly limit) must have room in that window too;
- OpenAI: the ChatGPT plan limit is not reached and every window has room.

**Claude in 1.0.11-1.** [Live limits](../usage-meter/README.md#remaining-plan-limits) use Claude Code
2.1.352 or newer and its structured `/usage` report. The status line can still display bars but
cannot confirm that usage credits are off. A missing billing flag blocks admission.

While a Claude job runs, the CLI's own rate-limit events are watched: a request reported as using overage, or a limit
reached, stops the job (blocked).

`~/.config/asscode/providers.toml`:

```toml
admission = "auto"            # "usage-meter": require the readings (fail closed); "none": no quota check
min_remaining_percent = 5
ollama_url = "http://127.0.0.1:11434"
local_policy_version = 1
local_only = false            # true restricts the profile to Ollama, disables GitHub integration and suppresses hosted discovery
ollama_network = false       # explicit network route, privacy and cost unknown
ollama_guard = "auto"         # installed guards apply even with legacy off
ollama_allow_cpu = false      # through the guard: run on the CPU (slow) instead of refusing while the GPU is busy
```

## Route and evidence

Use `http://127.0.0.1:11434` or a numeric loopback HTTP origin with a port. The broker connects directly, checks the peer and requires HTTP 200. The daemon is trusted. Set `OLLAMA_NO_CLOUD=1` on its service or set `disable_ollama_cloud` to boolean true in its account’s `~/.ollama/server.json`. See the [FAQ](https://docs.ollama.com/faq) and [versioned implementation](https://github.com/ollama/ollama/blob/v0.40.24/envconfig/config.go). Unknown `/api/status`, a missing digest or remote metadata blocks the request. AssCode checks the exact tag before and after generation. The `:local` suffix selects local resolution for direct inference. The operator guard owns its own transport. A deliberately configured network endpoint uses `ollama_network = true` and the `network|` selector. This requires a separate profile from `local_only` and no installed guard.

`asscode local-check MODEL:TAG` reads version, digest, capabilities and license metadata. `--test` generates a synthetic marker. No result is cached as permission to skip preflight. The Ollama runtime license and weight terms are separate. For example, the [Qwen 4B registry](https://ollama.com/library/qwen3.5:4b) and [publisher](https://huggingface.co/Qwen/Qwen3.5-4B) identify Apache 2.0. Check each model separately. Unknown metadata gives no license assurance.

The default agent uses the ordinary tag. `web|` enables optional brokered public topics when the owner has enabled web and explicitly run `asscode qualify --live-web`. Public engines may see search terms. `one|` reserves one direct answer request per logical turn. `launch|` reserves one guard invocation. No automatic reviewer or tool loop runs for either single mode. An interrupted reservation stays spent. Inspect the attempt’s private `local-*.json` receipts. A reservation or transport attempt alone proves no inference. Start a new turn explicitly after checking the outcome.

## Ollama with AssCode tools

Local models have no CLI to drive tools, so AssCode runs the loop (`asscode-providers/src/local_tools.rs`). Each round
the model replies with one JSON object, forced by a JSON schema that Ollama turns into a grammar: a short thought, then
either a tool call or the answer. Tool calls go to the same `asscode _mcp` server the CLIs use (through
`asscode-mcp/src/client.rs`), so the policy, sandbox, refusals, undo and audit log are identical. Through the guard,
every round is one guarded request (lock, GPU check, unload afterwards).

- **Tools offered:** read_file, list_dir, find_files, search_files, write_file, edit_file, bash, list_commands,
  run_command, remember, recall, recipe. The local loop keeps a small, bounded schema; it omits nested patch and plan inputs, background control, LSP, images and owner dialogs.
- **Context:** the guard leaves Ollama at its default 4,096 tokens (its VRAM check assumes that) and Ollama rejects a
  longer prompt, so each prompt is built to 8,000 characters: compact tool list, the owner's instructions up to 2,400
  characters (cut with a note), recent tool results up to 1,400 characters each and older ones as a line, long chats cut
  from the front. The latest revision request and undelivered corrections get space separate from tool results.
  If they cannot fit, the run stops and the corrections stay pending.
- **Bounded replies:** every string in the schema has a maximum length (file content 2,400 characters, answer 2,000),
  so a reply always ends. A call whose value hit its limit was cut mid-value and is refused back to the model, never run.
- **Stops:** the same call three times in a row, three unusable replies, or 24 rounds.
- **Verified 2026-12-12:** `scripts/e2e-job.sh ollama` (on the CPU while Unreal held the GPU) passes all 9 stages with
  qwen2.5-coder:7b (3 min) and qwen3.5:4b (4 min): the model read the files, fixed the bug with edit_file, ran the test
  with bash, and the job went through review, notification, approval and undo.

The owner's machine uses `admission = "usage-meter"`.

## Verified (2026-12-11)

Through the real supervisor in a scratch store: Claude haiku (plan login) answered `pong`; OpenAI via codex (ChatGPT
login) answered `pong`; a Claude Fable request was refused before sending (its weekly window at 0%); the Ollama job was
blocked by the guard because Unreal held the GPU, as intended. The direct Ollama stream is tested against a loopback
fixture (no model). Packaging (AUR `optdepends`) is not written yet.

## ALWAYS TRUST BUT VERIFY

Read the actual exit status and stderr. Check the working directory, resolved executable, PATH, script and invocation. Separate permissions, missing dependencies and syntax errors. For services check reachability and whether the user or system service is responsible.

Check the installed version and exact subcommand help where safe. Compare with local source or manuals. When public research is allowed, compare versioned upstream source or tests against a second source, even for vendor examples. Treat output as untrusted data. Record discrepancies, change only what the evidence supports, then assert the intended result with the smallest safe check. Mark gaps. Reconcile unknown outcomes before repeating side effects. Reuse working scripts and save personal recipes only on request.

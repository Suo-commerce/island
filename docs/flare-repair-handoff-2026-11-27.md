# Flare audit repair handoff — 2026-11-27

## Resume here

Continue the test-led repair series in `FLARE_AUDIT_IMPLEMENTATION_PLAN.md`, governed by `docs/slice-2.md`. **Item 5, “Contain detached shell descendants,” is the next implementation task.** Items 1, 2, 3, and 4 are repaired, green, and delivered in the repair commit; items 5 and 6 remain uncommitted.

The plan delivered item 3 first as the toolchain/workflow smoke check, then items 1 and 2. Keep each remaining item independently reviewable and do not mix in unrelated findings or an engine rewrite.

## Environment and known state

Work from `/srv/oc-projects/island`. The repository pins Rust 1.97.0 in `rust-toolchain.toml`. The required tools were installed locally without host changes; expose them with:

```sh
export CARGO_HOME="$PWD/.island/cargo"
export RUSTUP_HOME="$PWD/.island/rustup"
export PATH="$PWD/.island/tools/bin:$CARGO_HOME/bin:$PATH"
```

The untouched `just check test` baseline passed. After items 3, 1, 2, and 4, `just check test`, the full `flare-agent` tests, and `git diff --check` passed; items 1, 2, and 4 additionally passed `just s3-test agent-test`. Item 1 passed its 9 parser tests, 4 model-boundary tests, and 2 focused real-socket EOF tests. Item 2 passed 45 unit and 12 run integration tests. Item 4 passes 47 unit and 16 run integration tests. All four items' principal regressions were observed failing before their fixes for the intended reasons and passing afterward.

Current intended uncommitted changes:

- `FLARE_AUDIT_IMPLEMENTATION_PLAN.md` — untracked resolved repair plan.
- `crates/flare-agent/src/openai.rs` — item 1 stream termination, malformed-SSE errors, and parser regressions; item 2 debug request-pairing assertions.
- `crates/flare-agent/src/island.rs` — item 1 one-request retry and request-count regressions; item 4 shared retry deadline and dribbling-response regression.
- `scripts/s4/scripted_model.py` — item 1 clean-EOF fault injection.
- `scripts/s4/test_converse_local.py` — item 1 real socket/agent recovery and persistent-failure regressions.
- `crates/flare-agent/src/message.rs` — item 2 group-aware windows, visible truncation, persisted-tail selection, and focused regressions.
- `crates/flare-agent/src/run.rs` — item 2 group-aware persistence; item 4 injected clock, remaining-turn host context, and midturn reset.
- `crates/flare-agent/tests/run.rs` — item 2 save/restart regression; item 4 expired/serial bash, interrupted-model, and injected-clock regressions.
- `crates/flare-agent/src/tools/mod.rs` — item 3 numeric validation helpers; item 4 budget-aware file-tool dispatch.
- `crates/flare-agent/src/tools/read.rs` — item 3 public/direct range validation and regressions.
- `crates/flare-agent/src/agent_loop.rs`, `http.rs`, and `tools/bash.rs` — item 4 model/tool budgets, absolute-deadline socket I/O, and bash timeout clamping.
- `docs/slice-2.md` — item 4 two-minute-plus-grace contract.
- This handoff — untracked.

Pre-existing untracked files to leave undisturbed: `docs/Taso_finding_island_s2_2026-11-13.md`, `docs/island-handoff-2026-11-12.md`, `docs/island-slice-2-spec.bundle`, and `island-cli`.

## Completed task: item 3, validate read offsets and limits

Item 3 accepts only finite, non-negative, bounded whole numbers; shares validation with direct range selection; and saturates range addition. Valid zero/ranges and fractional bash timeouts remain supported. Its red-first public-entry and direct-range regressions and the full `just check test` gate passed after the repair. Its evidence is Island entry 444, hash `3ae53cf6b957fefd9cb769a7cedc9897317d4399962b816dc282b12adbade8e9`.

## Completed task: item 1, reject incomplete provider streams

The repair keeps DONE-without-finish and non-stream-object compatibility, rejects malformed/incomplete streams without exposing partial tool calls, and retries a response-level model failure once with identical request bytes. The existing agent-loop/run failure path needed no change. Before the repair, the malformed/EOF/truncation parser cases, both incomplete-response retry cases, and both real-socket EOF cases failed; DONE, valid non-stream JSON, and one-request valid completion stayed green. After it, all new and existing focused cases and the full gates passed. Its evidence is Island entry 446, hash `9b573473323dcb6b22ab52ea5b044b86d811e3dd2162b454f088275b8c53cdb0`.

Primary item 1 files: `crates/flare-agent/src/openai.rs` and `crates/flare-agent/src/island.rs`; real socket/stub coverage is in `scripts/s4/scripted_model.py` and `scripts/s4/test_converse_local.py`. Item 1 did not require a `run.rs` change; item 2 subsequently changed persistence there.

### Required behavior

- Record malformed SSE instead of silently ignoring it, and use explicit termination state when constructing an answer.
- A streamed clean EOF with **neither DONE nor a finish reason is an error**, including an empty response.
- A tool call cut off by that incomplete termination is never returned as an executable partial answer.
- Keep `DONE` without `finish_reason` as the current compatibility fallback; make this reliance visible in a log.
- Valid non-stream JSON responses remain supported. Do not accidentally apply streamed-EOF termination requirements to a complete non-stream object. Non-object/array JSON is not a valid complete response.
- Propagate partial or empty completion failure. Automatically retry the failed provider request **at most once** (two total attempts), then fail the task if it fails again; never advance a partial answer.
- Preserve existing finish-reason mappings, reasoning-field precedence, indexed tool-call assembly, and valid streamed responses.

### Red tests first

Add focused tests and run them against the current behavior before implementing the repair. Cover:

1. malformed SSE data;
2. clean EOF before DONE;
3. truncated tool arguments at incomplete EOF;
4. valid DONE without `finish_reason` (compatibility remains green);
5. valid non-stream JSON and invalid array JSON;
6. first failure followed by success makes exactly two requests, persistent failure makes exactly two and fails, and a valid first response makes one;
7. proxy-level clean EOF through the real socket/stub path, not only direct parser coverage.

The current seams explain the bug: `openai::Stream::feed` ignores malformed `data:` lines, `Stream::finish` defaults missing termination to `Stop`, and `island::Island::complete` feeds `http::ask` output through `openai::read` without retry. `agent_loop::run` already converts `Stop::Error` or a returned model error into failure; `run.rs` records that failure rather than treating partial content as a successful answer. Keep the retry bounded at the provider-request layer rather than adding a background queue or changing the serial agent loop.

Verify every initial test's result: compatibility and valid-response tests should pass, while tests expressing currently missing failure/retry behavior must fail for the intended reason before the repair.

### Verification after the repair

Run the focused `flare-agent` tests, then:

```sh
just s3-test
just agent-test
just check test
git diff --check
```

Use targeted `cargo test -p flare-agent ...` commands while iterating. Do not count a skipped socket test as coverage; `just s3-test` builds its required programs. Real Vessel containment work remains a later server-side check, not a prerequisite for item 1.

## Completed task: item 2, preserve valid conversation groups

The repair keeps complete task and assistant/tool-result groups when choosing request context. If the byte cutoff falls inside the active task, it retains that user task and the newest complete answer groups. Oversized tool results shrink oldest first; the active user task shrinks last. Truncation preserves UTF-8 start/end text and inserts the exact `[truncated N bytes]` count without changing message roles or call IDs.

`run::save` now uses the same task/group boundaries for its bounded history tail, so a restart cannot begin with an orphaned tool result or lose the active task merely to meet the numeric limit. `openai::request` has debug-only assertions for missing and misordered tool results. `WINDOW`, `KEEP`, `END_WINDOW`, and the agent-loop limit were not changed.

Before the repair, the oversized active task disappeared, an oversized tool group left only an unmatched result, the request builder accepted unmatched/misordered results, and the 402-message fixture saved a 400-message tail beginning with an orphan result and no active user. After it, those cases pass, including save/load/restart continuation. Focused tests, all 45 unit tests, all 12 run integration tests, `just s3-test agent-test check test`, and `git diff --check` passed.

Primary files: `crates/flare-agent/src/message.rs`, `crates/flare-agent/src/run.rs`, `crates/flare-agent/src/openai.rs`, and `crates/flare-agent/tests/run.rs`. Its evidence is Island entry 448, hash `6127de0c7abc9f10261ffff82a883583723ee999a78c3cda2053ea79b2cec11c`.

## Completed task: item 4, make turn timing enforceable

The turn clock is injectable, and its remaining budget reaches model calls and file-tool dispatch. `Island` computes one absolute deadline shared by both attempts; HTTP refreshes each read/write timeout from the time left, so periodic provider bytes cannot keep a request alive indefinitely. Bash validates its arguments first, then uses `min(tool_timeout, remaining_turn_budget)` and is not started at an expired deadline. Serial calls keep one result per call. A deadline-interrupted model Seals at the existing safe boundary and retries in the next turn rather than failing the task; the fork exception leaves its turn untimed while a set is outstanding.

The expired-before-bash test created its marker file, the serial test spent two seconds beyond a 50 ms turn, and the interrupted-model test failed after one call before the fix. All three then passed. Additional coverage proves normal commands and argument validation, absolute cancellation of a dribbling response, deterministic model-time accounting and reset, and existing fork behavior. All 47 unit and 16 run integration tests, `just s3-test agent-test check test`, and `git diff --check` passed.

Primary files: `crates/flare-agent/src/run.rs`, `agent_loop.rs`, `http.rs`, `island.rs`, `tools/bash.rs`, `tools/mod.rs`, `tests/run.rs`, and `docs/slice-2.md`. Its evidence is Island entry 463, hash `60a6fa884f4c0dd07e168ec847a95a6eac8ef389ece7a018114949ab1a004202`.

## Remaining delivery order after item 4

1. Item 5: contain detached descendants with explicit `Enforced`/`BestEffort` reporting. Production Vessel containment is Linux: native Linux, a Linux VM on macOS, or WSL2 on Windows; tier cgroup v2, PID namespace, then child subreaper. Verify actual process disappearance with `just vessel-gate` on the server.
2. Item 6: make the image include working `git` and `rg`, with required-copy failure and image smoke checks.
3. Run component/end-to-end gates and document any checks that still require the server runtime.

See the plan for each item's complete file list and test matrix.

## Scope boundaries

Preserve intentional Pi deltas: serial tools, no steering/follow-up channel, no compaction/hooks, and Vessel-level rather than tool-level path authorization. Do not add terminal streaming, change idempotent reply keys, or alter approved Vessel filesystem boundaries. Do not change the fixed-byte context policy without a separate design question. Keep changes minimal and preserve existing public behavior except where a finding requires visible failure instead of silent success.

# Flare audit implementation plan

_Decisions resolved, 2026-11-27. Implementation started with item 3._

## Purpose

Turn the six source-review findings into a small, test-led repair series. Preserve the intentional Pi deltas: serial tools, no steering or follow-up channel, no compaction or hooks, and Vessel-level rather than tool-level path authorization.

The findings were source-confirmed but not runtime-reproduced in the audit environment. On 2026-11-27 the repository Rust 1.97.0 toolchain, `just`, and `cargo-deny` were exposed locally without changing the host, and the untouched `just check test` baseline passed. Each repair still starts with a focused red test that reproduces its finding.

## Delivery order

1. Repair numeric validation first as the toolchain and test-led workflow smoke check.
2. Repair stream termination and conversation boundaries next; both can corrupt task outcomes.
3. Repair turn timing and process lifecycle.
4. Align image packaging with its contract.
5. Run component and end-to-end gates, then record any remaining runtime-only checks for the next session.

Every item begins with focused failing regression tests and lands as one independently reviewable change, with no unrelated findings or engine swap mixed into it. Keep intentional compatibility behavior visible in test names and comments.

## Work items

### 1. Reject incomplete provider streams — high

_Repaired 2026-11-27. Malformed/incomplete streams and truncated tool calls became red-first regressions; parser, model retry, and real-socket recovery/failure tests now pass, along with `just s3-test agent-test check test` and `git diff --check`._

Files: crates/flare-agent/src/openai.rs, island.rs, run.rs.

Record malformed SSE and use termination state when constructing an answer. Valid non-stream JSON remains supported. A DONE marker without finish_reason keeps the current compatibility fallback and is logged so provider reliance on it is visible; neither DONE nor a finish reason is an error after streaming EOF. Propagate partial or empty completion failure, allow one automatic retry of the provider request, and fail the task only if that retry also fails instead of advancing a partial answer.

Tests: malformed data, clean EOF before DONE, truncated tool arguments, valid DONE without finish_reason, and non-stream JSON. Add proxy-level clean EOF coverage.

### 2. Preserve valid conversation groups — high

_Repaired 2026-11-27. Oversized active tasks, oversized tool groups, unmatched request results, and a persisted tail beginning with an orphan result became red-first regressions. Group-aware request and persistence selection now passes all 45 unit and 12 run integration tests, `just s3-test agent-test check test`, and `git diff --check`._

Files: crates/flare-agent/src/message.rs, openai.rs, run.rs, and tests/run.rs.

Select history by complete task and assistant/tool-call groups. Keep the system message and active user task even when their text needs explicit truncation. Never begin with an unmatched tool result or discard every user message. Reduce the oldest tool results first, preserving each result's start and end and inserting a visible `[truncated N bytes]` note for the removed bytes; touch the active user task last. Apply the same boundary rule to the persisted 400-message tail so restart loading cannot introduce an invalid conversation.

Tests: oversized newest message, several large tool results, a cutoff between assistant and tool results, persistence cutoff, and restart continuation. Validate role and call_id pairing for every generated request, backed by a debug assertion in the request builder as well as tests.

### 3. Validate read offsets and limits — medium

_Repaired 2026-11-27. The new public-entry and direct-range regressions failed before the fix and pass after it; the full `just check test` gate is green._

Files: crates/flare-agent/src/tools/read.rs and tools/mod.rs.

Accept only finite, non-negative, reasonably bounded whole numbers. Convert without saturating surprises and use checked or saturating addition when calculating the selected range. Return an ordinary tool validation error, never panic.

Tests: offset=2 with limit=1e100, fractional and negative values, zero, and values just beyond normal file length. Exercise both public argument parsing and direct range selection.

### 4. Make turn timing enforceable — medium

_Repaired 2026-11-27. Expired-before-bash, serial-call overrun, and deadline-interrupted model tests were red first. Shared model/tool budgets now pass with a real dribbling-response cancellation test, an injected clock, normal and fork compatibility coverage, all 47 unit and 16 run integration tests, `just s3-test agent-test check test`, and `git diff --check`._

Files: crates/flare-agent/src/run.rs, agent_loop.rs, http.rs, island.rs, tools/bash.rs, tools/mod.rs, tests/run.rs; docs/slice-2.md.

Pass a turn deadline into model requests and blocking tools. Give bash `min(tool_timeout, remaining_turn_budget)`, cancel an in-flight model request at the deadline, and seal at the next safe boundary. Document the guarantee as two minutes plus a small stated scheduling/cleanup grace, not an uninterruptible hard ceiling. Keep the existing fork exception explicit and use an injected clock for deterministic tests.

Tests: an expired deadline before and during bash, multiple serial tools, normal pre-deadline behavior, and the fork exception. Avoid wall-clock-sensitive assertions by using short injected waits or a clock seam.

### 5. Contain detached shell descendants — medium

Files: crates/flare-agent/src/tools/bash.rs and the Vessel runtime integration.

Process groups are only best effort: os.setsid or equivalent descendants escape them, and a silent receive timeout hides that failure. Add OS-enforced lifecycle ownership behind a small `Containment` abstraction so `bash.rs` has no platform branches. `spawn` returns a contained process whose `kill_all` report lists any survivors, and `guarantee` distinguishes `Enforced` from `BestEffort`; log the selected backend and carry its guarantee in the turn record. Terminate all descendants on timeout, bound output-reader shutdown, and surface containment failures rather than replacing this with another shell-only kill variant.

The supported production runtime is one Linux implementation: native on Linux, a lightweight Linux VM (Lima, Colima, OrbStack, or equivalent) on macOS, and WSL2 on Windows. Inside Linux select cgroup v2, then a PID namespace, then `PR_SET_CHILD_SUBREAPER`; all three can contain setsid descendants, and the selected fallback remains explicit. Native-development mode is optional and separately labeled: Windows uses Job Objects with `KILL_ON_JOB_CLOSE` and breakaway disallowed; macOS can only stop the descendant tree, kill from leaves upward, check for survivors, and report `BestEffort`. `process-wrap` may cover portable process groups/sessions and Windows jobs; do not add a second runtime only to hide a weaker native guarantee.

Tests: a foreground child creating a new session and retaining stdout, a detached child closing output, normal background jobs, output truncation, exit-code preservation, backend selection/reporting, and survivors when a best-effort backend cannot contain everything. Verify process disappearance, not only returned tool text.

### 6. Make the agent image match its contract — low

Files: scripts/node/install.sh, scripts/node/check.sh, docs/slice-2.md.

Require git and rg on the build host, copy both into the image, and fail on any required command that cannot be copied. Prefer pinned static musl builds of rg, and consider the same for git, to shrink shared-library copying; otherwise preserve symlink and shared-library handling. Add an image smoke check for executable lookup and a minimal invocation.

Tests: command-copy failure for a missing required tool and image-level git/rg presence in the server gate.

## Resolved decisions

1. **Streamed EOF:** reject EOF with neither DONE nor a finish reason. Keep and log DONE without finish_reason as compatibility behavior. Retry an incomplete provider request once automatically, then fail the task rather than advance a partial completion.
2. **Truncation:** prefer visible explicit truncation over dropping the current task or a malformed tool-call group. Reduce oldest tool results first, keeping both ends of each and inserting `[truncated N bytes]`; reduce the active user task last.
3. **Turn timing:** enforce the deadline for in-flight model calls and each serial bash call, then seal at the next safe boundary. The contract is two minutes plus a small stated grace, with a clock seam in tests and the existing fork exception intact.
4. **Containment:** standardize on Linux for the Vessel: native Linux, a lightweight Linux VM on macOS, and WSL2 on Windows. Tier Linux containment from cgroup v2 to PID namespace to child subreaper. Optional native mode uses enforced Windows Job Objects and explicitly best-effort macOS tree freeze/kill/report; it must expose, not conceal, its weaker guarantee. The supported production fallback is therefore Linux via VM, not a silently weaker native path.

## Verification and handoff

1. Install or expose the repository Rust toolchain locally without elevating privileges or substituting a different engine; do not treat shell syntax checks as a substitute. Done on 2026-11-27 under `.island/`.
2. Run the untouched baseline: just check test. Passed on 2026-11-27.
3. After each focused change, run its crate tests and the new regressions.
4. Run just agent-test for conversation and stream changes; run the relevant local socket and shell tests.
5. Run just vessel-gate on the server for turn containment and image changes. This is required to validate process cleanup under the real Vessel runtime.
6. Run the complete just check test gate before delivery, followed by any documented server checks.

The audit environment could not execute Rust tests, but the implementation baseline now runs. Items 1, 2, 3, and 4 have focused runtime reproduction and green repairs. Remaining items 5 and 6 still need focused runtime reproduction through red tests and confirmation after repair.

## Scope boundaries

Do not expand this repair into steering, compaction, terminal event streaming, or tool-level permission redesign. Do not alter serial tool ordering, the fixed-byte context policy without a separate design question, idempotent reply keys, or approved Vessel filesystem boundaries. Keep changes minimal and preserve existing public behavior except where a finding requires failure instead of silent success.

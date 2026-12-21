# Business requirements verification and validation

**Date:** 21 December 2026 · **Decision: HOLD for production acceptance.**

This is an engineering verification and validation record against [REQUIREMENTS.md](../REQUIREMENTS.md), [ANALYSIS.md](ANALYSIS.md) (F1–F27, 35 acceptance criteria), and [DESIGN.md](DESIGN.md). It is not client sign-off. Proposed targets in the analysis are used as engineering gates, not claimed as approved contractual SLAs.

## Executive decision

Updated after the complete run of 21 December, 07:03 WIB, in [TEST_RESULTS.md](TEST_RESULTS.md): all 36 gates passed.

| Business requirement | Evidence | Verdict |
| --- | --- | --- |
| BR-01 — meal plan suitability | Criteria, limits, shortage, calendar, undo, concurrent edits and chat confirmation pass at unit, database and browser level | **Functions verified on invented recipes. Understanding of free text is not proven:** 39 of 50 (78%) on new messages scored once, under the 90% mark, with 1 mistake that would change a plan. Q-01 passes (32 of 34, none), but on a set used for improving |
| BR-02 — grocery accuracy | Every amount of 1,342 recipes equals an independently worked-out total; notes, updates, offline copy and deletion pass in the browser | **Verified on invented recipes.** The review of 300 real catalog lines is open |
| BR-03 — operational quality and control | Import, row balance, rollback, change log, permissions, privacy, retention and AI outage pass | **Verified on invented recipes.** Alerts, backup, real sign-in and the client's database are open |
| BR-03.1 — local AI cost efficiency | Real models run locally; only local addresses are accepted | **Not accepted.** Messages reach 78% on 50 new messages, under their mark of 90%, with 1 mistake that would change a plan; ingredient suggestions with the 4B model and two guards get 24 of 24 with no wrong name, but on the set the guards were written for; with 20 users at once most plans come from the basic method, and total cost has not been compared |

**What would change HOLD:** better understanding of new messages (78% of 90% now, checked on a larger set written by someone else), a fair ingredient set (Q-02 passes only on the set the guards were written for), then the real-catalog review and the open items under "Not tested" in the results.

## Evidence of the earlier restricted run

| Check | Observed result |
| --- | --- |
| Rust rules and endpoint guards | 26 passed |
| Rust shared contracts | 2 passed |
| Python service/action/contract suite with socket-free ASGI transport | 32 passed |
| Web rules and monitoring calculations | 12 passed |
| Source extraction privacy regression | 1 passed |
| **Unique exercised automated cases** | **73 passed; 0 failed in portable deterministic scope** |
| Direct real local model smoke, 4 chosen rows from final.jsonl | **3 passed, 1 failed (75% of chosen smoke cases)** |
| Frontend production build / Rust formatting | Passed |
| Docker PostgreSQL, actual TCP gateway, browser E2E | Blocked in this environment; existing full-stack report remains incomplete |

The 73 count excludes duplicate native cases when U-03/I-01 run again inside I-04. It excludes the 3,000 generated plans and 80 nested quantity comparisons as additional test counts. The portable runner executed 6/6 suites in 6.46 s under Node v22.23.2 and npm 10.9.8 (run ID `2b89384c-70d8-44e6-b322-5e59cf7c65ac`, 18:01:01 WIB). HTML/JSON and generated Allure 3 report are in `qa/reports/validation/`. Report files exist; serving the UI and browser verification remain blocked by local socket restrictions. The QA dependencies are installed locally from a verified existing tree with all 191 lockfile entries identical, because registry access was blocked and the offline npm cache was incomplete. Individual native logs are in `qa/reports/validation-*.log`. The earlier full-stack run remains separately documented in [TEST_RESULTS.md](TEST_RESULTS.md).

**Real model test:** Qwen3.5-2B-Q4_K_M GGUF using llama-completion in offline CPU mode, 4 threads, 4,096 context, temperature 0, application prompt/schema and production conversation normalizer. CLI requires manual Qwen chat framing because the sandbox blocked GPU command queues and the CLI's Jinja conversation path failed. This is direct model smoke evidence, not a substitute for the normal HTTP service, Rust approved-word handling, real embedding evaluation or 34-case whole-system score. It does not measure the normal production model latency.

| Fixture row | Intent | Result | CPU process wall time |
| --- | --- | --- | ---: |
| 1 | 7 days, eggs | Pass | 10.70 s |
| 11 | Swap day 2 to squid, unspecified meal | Pass | 12.35 s |
| 24 | Save-plan request | Pass at action understanding only | 13.97 s |
| 34 | Decline unrelated football schedule | **Fail**: returned make_plan for 1 day; still so with `actions.v3` (21 December) | 11.87 s |

The original README records the 34-case whole-system held-out score of 28/34 (82.35%), below the proposed 90% pass mark, plus 2 wrong results that would change a plan. That result is historical project evidence; the four-case direct CPU smoke is newly measured and re-confirms the unrelated-request failure. The latter is a selected sample, not an unbiased new estimate of overall accuracy. No model training, prompt changes or test-label changes were made to force a pass.

## Defects and changes during verification

| ID / priority | Finding | Change and retest |
| --- | --- | --- |
| BV-01 / P0 | Rust AI service and embedding endpoint configuration lacked the local-only check required by BR-03.1 and F17. Python allowed arbitrary single-label DNS names. | Both reject public/unqualified DNS endpoints, non-HTTP(S) schemes, userinfo, query and fragment; only localhost or explicit loopback/RFC1918/ULA addresses permitted. Rust checks at construction before a request; Python regression expanded. A deployment-level egress rule is still required to establish AC14 and prevent a private gateway forwarding externally. |
| BV-02 / P1 | Reviewer dashboard did not show row accounting/balance or input/output token counts despite the API already returning them (AC25/F19). | Added read/loaded/set-aside/excluded/difference columns, version age in hours, and token columns. Two unit tests for age/balance and build passed; real DB/UI rendering remains unverified. |
| BV-03 / P1 | Rust AI failure logs could include decoder error details quoting model output, which risks violating F19. | Error detail replaced by failure classification; compile/unit regression passed; real runtime log review remains necessary. |
| BV-07 / P2 | A wish with accented or non-Latin letters was refused below the 200 characters the page allows. | Fixed and tested (I-07). |
| BV-08 / P2 | A long chat and the review tables on a phone could not be scrolled with a keyboard. | Fixed and tested (E-11). |
| BV-09 / P1 | With the real model and 20 users at once, 30 of 40 plans waited 10 s for nothing and then used the basic method. | Fixed: a request that cannot be answered in time uses the basic method at once; 95% within 7.3 s (P-03). About 7 of 40 plans come from the AI, the limit of one model on this Mac. |
| BV-04 / P0 | Off-topic football schedule incorrectly creates a meal-plan action. | Confirmed with actual local model; open. Next: improve model intent gating with a diverse development set and evaluate on a new independently labelled set. Do not memorize this benchmark fixture. |
| BV-05 / P0 | Management reports usage and token counts but no validated total-cost comparison or agreed cost baseline. | Open business/operational decision; do not fabricate savings. |
| BV-06 / P0 | Daily nutritional needs and source ingredient/version ambiguity do not have confirmed business definitions. | Open client decision (analysis conclusions 1–2); cannot certify real diet suitability or source accuracy. |

## Disposition of all 35 analysis acceptance criteria

V = verified on invented recipes, P = partly, N = not tested. **26 verified, 8 partly, 1 not tested.** Production acceptance also needs real data where the criterion asks for it.

| AC | Result | Evidence and what remains |
| ---: | --- | --- |
| 1 | V | U-01, I-03, I-07: 90 criteria combinations against the answer file |
| 2 | V | U-01, I-03, E-02, E-09 |
| 3 | V | I-03 with simultaneous requests; E-06 |
| 4 | V | I-03 |
| 5 | V | I-07, E-06 |
| 6 | V | U-01, I-03 |
| 7 | V | U-01; I-07 on every ready recipe |
| 8 | V | U-01, I-07 with the exact example |
| 9 | V | U-01, I-07. Which real brands count as the same needs business review |
| 10 | V | U-01, I-03, I-07 |
| 11 | V | I-03, I-07, E-01, E-07 |
| 12 | P | I-07 and E-12: valid plan, says it is basic, failures on the operator page. No alert is sent |
| 13 | V | I-03, I-07 |
| 14 | P | Only local addresses are accepted. The README records message tests without network; not every AI task was tested that way |
| 15 | V | I-03 |
| 16 | V | E-03, E-09 |
| 17 | V | Rules: U-01, I-03, E-03. Understanding by the real model: 91% on a set that was also used for improving |
| 18 | V | I-03 |
| 19 | V | U-01, I-07, E-03, E-10 |
| 20 | V | I-07: catalog identical after hostile requests and answers |
| 21 | V | I-03 |
| 22 | V | I-03 |
| 23 | P | I-03 for bad source files. Not every stage, and no alert |
| 24 | V | I-03, I-07 |
| 25 | V | I-07, E-05 |
| 26 | V | I-03 |
| 27 | P | I-03 with a stand-in model. With the real one, search by meaning is not clearly better |
| 28 | V | I-03, I-07 |
| 29 | V | I-07 for every kind of name. The earlier check could not fail (QA-02) |
| 30 | N | Needs the client's database or an agreed copy |
| 31 | V | I-03, I-06 |
| 32 | P | I-06: catches up after a stop without loss. Not one hour |
| 33 | P | U-01, I-06 on the practice database. The real account is not checked |
| 34 | P | 2.2 to 2.4 GB at most in samples, without graphics memory |
| 35 | P | About 650 tokens with the buttons; about 2,170 by chat, above 1,500 (`actions.v3` adds 380) |

## Required release verification

1. Done on 20 December 2026: the full suite ran with Docker and real local models. BV-09 is fixed. Decide the model question.
2. Evaluate the unchanged entire held-out set in the working application. The existing score is below 90%; require a revised independently reviewed benchmark before accepting a model improvement. Run all AI tasks under approved egress isolation, including search/menu/ingredient workflows.
3. Validate 300 independently reviewed real approved ingredient lines with no lost or incorrect ingredients/amounts; confirm nutrient basis, source versions, variant and unit rules. Synthetic fixtures cannot replace this review.
4. Run isolated 20-user workload and 5-chat concurrency with actual model, collect p95 and errors, correctness, memory, tokens, CDC freshness and recovery results. The analysis targets are proposed; confirm with owner.
5. Agree cost comparison per successful task, baseline task time/completion, operations budget, production authentication and reviewer roles, and report approval. Real-client data access and destructive/fault operations require explicit authorization.

No data was sent to external AI during the new validation. No real client files were opened or changed. Direct model inference ran with offline flag; this alone is not proof of isolated egress for all system components.

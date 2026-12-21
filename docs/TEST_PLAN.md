# QA test plan and business acceptance matrix

**Scope:** Meal planning, grocery preparation, official catalog ingestion, and local AI boundaries. The acceptance baseline is [REQUIREMENTS](../REQUIREMENTS.md), [ANALYSIS](ANALYSIS.md) (F1–F27 and acceptance criteria 1–35), and [DESIGN](DESIGN.md). The latter two contain proposed rules and thresholds, not stakeholder sign-off.

## Strategy

- **Unit (U):** deterministic, independent rule assertions; no database or external model.
- **Integration (I):** shared schemas, real PostgreSQL/HTTP and service boundaries, controlled AI gateway; synthetic input and isolated database. AI gateway stand-in proves orchestration, not model quality.
- **End-to-end (E):** real Chromium → built web application → Rust HTTP → PostgreSQL → Python AI service → deterministic local gateway. No route mocks. Verify screen and persisted values. Desktop and phone coverage.
- **Performance / stress (P):** release-build HTTP workload with both a deterministic gateway and actual offline local GGUF models; capture all requests, correctness and nearest-rank p50/p95/p99/max, throughput, HTTP errors and invalid responses.
- **Acceptance/operational (A):** real catalog, real local model, workload and cost verification. A separate authorized run is required for production/source systems and sustained representative load. Do not infer acceptance from synthetic checks.

P0 = blocks release for the applicable business rule, P1 = important acceptance risk, P2 = usability/measurement improvement. No actual client data is used here. Default automation never reads the project's .env or sends data to external AI. All stateful browser and database tests run against a temporary QA deployment with synthetic data, not the normal development DB.

## Automated test scenarios

Run IDs in the browser runner correspond to the entries below. Each native runner emits individual assertions and results in the attached log; the Playwright result is the enclosing suite status, not a count of its native assertions.

| ID | Level / priority | Requirement / analysis | Preconditions and steps | Expected evidence |
|---|---|---|---|---|
| U-01 | Unit / P0 | BR-01, BR-02, BR-03; F1–F6, F10–F12, F21–F23 | Run Rust rule tests with known quantities, variants, aliases, random catalogs, malformed lines, and account grant descriptions. New BR-02 regression tests 20 originals × 4 targets (1, 4, 10, 100 servings). | Exact quantity equals independently calculated target × 200 g, trace ratio matches target/original; incompatible quantities and variants separated; non-ingredients excluded, unknowns preserved; no invalid AI choice or unapproved repetition. |
| U-02 | Unit / P1 | BR-01, BR-02; F2,F5,F8,F13 | Run web test suite using DOM fixtures: remove criteria, apply alternative, advance dates/leap year, retry create, refuse duplicate click, render HTML-looking input. | Only intended criteria change; dates correct; idempotency key unchanged on retry; no input rendered as markup; keyboard focus retained. |
| U-03 | Unit/component / P0 | BR-03.1; F17–F20 | Evaluate message facts, allowed action fields, gateway unavailable and external address refusal. | Correct meal/day/serving recognition; illegal external URL rejected; unavailable gateway returns failure, not an invented answer. |
| I-01 | Contract / P0 | BR-03; F18,F25 | Rust and Python validate shared JSON contract examples using native schema validators. | All valid messages accepted, all invalid messages refused. |
| I-02 | Service integration / P0 | BR-01, BR-03.1; F17–F20,F25 | Python tests start local HTTP stand-in; send malformed/unsupported actions, ambiguous follow-up, invalid recipe IDs, ingredient and menu answers. | Invalid actions become questions or refusals; only allowed fields and supplied IDs survive; requested menu sizes preserved; no external fallback. |
| I-04 | Socket-free component integration / P0 | BR-01, BR-03.1; F17–F20,F25 | Run the same Python suite with ASGI transport explicitly selected. | Real SDK and service validation, deterministic gateway, no TCP or real model. |
| I-05 | Source extraction / P0 | BR-03; F21 | Run synthetic personal-column exclusion check without database. | Personal columns are not extracted. |
| I-03 | Database/API/ETL integration / P0 | BR-01,BR-02,BR-03; F1–F15,F21–F25 | Start fresh PostgreSQL 18 container and run existing API and pipeline tests serially. Use copied synthetic exports, simulate AI, withdrawals, concurrency, retries, faulty data, and role checks. | All assertions pass; detailed coverage below. No persistent QA volume or modification of the development DB. |
| U-04 | Unit / P0 | Analysis and Design speed targets | Validate latency percentiles and negative gates against known samples. | Expected nearest-rank p95; empty, erroneous, incorrect or slow samples cannot pass. |
| I-06 | Integration / P0 | F21, F26–F27 | Isolated MySQL and PostgreSQL; run CDC regression against invented exports. | Changes, deletions, replay and reconciliation pass. |
| E-01 | Browser E2E / P0 | BR-01,BR-02; F2,F3,F8–F14 | Desktop: choose 1 day, create, save with 4 servings, make shopping list, inspect actual list, test another user ID, mark first item owned, reopen, share. | 3 distinct official-eligible meals (eligibility separately asserted in I-03), 3 recipes × 4 servings, list items trace to recipe lines; other demo user refused; tick persists in list, plain sharing text shown. |
| E-02 | Browser E2E / P0 | BR-01; F4,F5 | Choose 7 days, duck, at most 15 min; create using synthetic catalog. | Fewer than 21 filled; selected criteria unchanged, empty places/shortage and alternatives visible; no silent widening. |
| E-03 | Mobile browser E2E / P1 | BR-01; F18,F20 | 390×844 viewport; use Enter to send Indonesian 3-day quick chicken request, ask to swap day 2 to fish without specifying a meal, clarify first meal, undo. | 9 meals; system asks before changing; only day 2 first slot changes; undo restores exact original IDs; horizontal overflow absent. |
| I-07 | Business acceptance integration / P0 | F2–F20; AC 1, 5, 7–9, 11, 12, 19, 20, 24, 25, 28, 29 | `qa/with-db.sh acceptance` runs `app/tests/acceptance.rs` on a fresh PostgreSQL. Expected answers come from `synthetic/data` and are worked out separately in the test. | Every scenario in "Business scenarios" marked I-07 passes. |
| E-06 to E-12 | Browser E2E / P0 (E-11: P1) | See "Business scenarios" | Real browser, service, database and AI service with the deterministic gateway. Stored values are read past the page. | Screen and stored values agree. |

## Business scenarios

Written as given / when / then, so that a business owner can review them. "Level" shows where each is automated; the test name starts with the same AC or F number.

| Scenario | Given / when | Then | Level |
|---|---|---|---|
| S-01 Criteria (F2, AC 1) | 90 combinations of category, product, time and "no chilli" are asked for | The count equals the one worked out from the answer file. A limit of 15 includes 15; a recipe without a time never meets a time limit | U-01, I-07 |
| S-02 Nutrition (F2) | The client labels four recipes as high protein | Only those four are offered, 4 of 9 is stated; daily needs stay closed | I-07 |
| S-03 Shortage (F4, F5, AC 2, 16) | 7 days of duck within 15 minutes | Criteria stay; an offer shows how many recipes it adds, changes only what it names, and is applied only when picked | U-02, E-02, E-09 |
| S-04 Repeats (F5) | The same shortage, and the user allows repeats | 21 places are filled, no recipe twice on one date, no recipe outside the criteria | I-07 |
| S-05 Limits (F2) | A wish of 200 characters in any script; unknown food; 2 days; a date in the past | 200 characters are accepted and 201 refused; the others are refused with a reason and leave nothing stored | I-07 |
| S-06 Swap (F20, AC 17) | One meal is swapped, or the target is unclear, or nothing else matches | Only that meal changes and other criteria hold; otherwise a question or a statement, and no change | U-01, I-03, E-03 |
| S-07 Move (F6) | A meal is moved to a date with five recipes, or with the same recipe | Refused with the reason | U-01 |
| S-08 Calendar (F3, F6, F7, AC 3–5) | A saved meal gets other servings, another date, a full date, a past date, 0 or 101 servings | Valid changes are stored; each refused change leaves the meal exactly as it was, also on screen | I-07, E-06 |
| S-09 Undo (F20, AC 19) | Swap, remove, move and a new menu, then undo four times | Each earlier plan returns exactly. At most 20 steps are kept | U-01, I-07 |
| S-10 Two tabs (F20) | Eight removals arrive together | Each is applied or refused with "changed elsewhere"; no accepted change is overwritten | I-07 |
| S-11 Confirmation (F18, AC 19) | "Simpan" or "buat daftar belanja" in the chat | Nothing is stored before "Ya, simpan"; "Tidak" stores nothing | U-01, I-07, E-10 |
| S-12 Totals (F10, AC 7, 9, 11) | All 1,342 ready recipes in lists for 3, 4, 7 and 10 people | Each total equals the exact sum from the answer file, and no two ingredients are added together | I-07 |
| S-13 Two measures (AC 8) | 300 g of carrot in one recipe and 2 carrots in another | One item, two amounts | U-01, I-07 |
| S-14 Shopping (F13–F15) | Tick, note, report, then the plan doubles the servings | The list waits for "Perbarui daftar". The item is needed again with the new amount; note and report stay | I-07, E-07 |
| S-15 In the shop (F13, A-06) | The connection is lost | The opened list stays readable and says it is a copy; a tick that could not be saved is taken back | E-08 |
| S-16 Conversation limits (F18, AC 20) | Requests to change a recipe or delete the catalog; a model answer outside the agreed form | No recipe or saved record changes | I-07 |
| S-17 Changed recipe (F25, AC 28) | Its time goes from 25 to 90 minutes and its beef from 350 g to 500 g | Not offered for 25 minutes any more; new lists say 500 g; an existing list stays at 350 g | I-07 |
| S-18 Approval (F12, AC 29) | An unapproved name for a group, ingredient, category, product and everyday word | Refused or ignored; the same name works after a person approves it | I-07 |
| S-19 Bad rows (F22, AC 24, 25) | A recipe without a name, one with unreadable ingredients, one withdrawn | Set aside or left out with a reason; totals balance; none is visible to users | I-07 |
| S-20 AI outage (F17, AC 12) | The AI service stops while people use the app | Full plan by the basic method and it says so; buttons, saving and lists work; the operator's page counts the failures | I-07, E-12 |
| S-20a AI rush (F17, BV-09) | Eight people ask for a plan at once; a message needs two AI steps | Those the AI cannot serve in time get a full basic plan at once; one time limit covers both steps; the AI is used again after the rush | U-01, I-07, P-03 |
| S-21 Privacy (F16, F19) | A wish and a message with a private word | Usage is counted; the word is in no AI log, cache or measure | I-07 |
| S-21a Ingredient model (F12, F17) | Suggestions, chat and menus are asked; the larger model is not running | Only suggestions go to the larger model; its address must be local; without an answer the job says how many lines are left and keeps them | U-03, I-02, I-03, Q-02 |
| S-22 Retention | A user is deleted; records pass their age | Only that user's data goes. Chat and request keys go after 24 hours, drafts after 30 days, AI details after 14 days; totals and saved plans stay | I-07 |
| S-23 Phone (A-06) | Plan with a long chat, calendar, month, list and review page at 390 px | No serious or critical automated WCAG finding and no sideways scrolling | E-11 |

Each new rule test was also checked by breaking the product on purpose in a scratch copy; see [TEST_RESULTS.md](TEST_RESULTS.md).

## Performance and stress scenarios

Each scenario is executed twice by the full QA command: release Rust + PostgreSQL + Python with deterministic gateway, and the same stack with locally running Qwen and E5 models. No cloud inference. SQL oracle independently lists ready non-spicy recipes with a maximum of 45 minutes; all plan recipes must belong to it. All HTTP errors, timeouts and invariant failures fail the gate, even when the successful-response p95 meets the budget. Setup time is excluded. The model method distribution and cumulative AI-call/token counts are attached to planning/chat results. Each scenario attaches JSON and CSV measurements.

| ID | Scenario | Workload per environment | Expected gate |
|---|---|---|---|
| P-01 | Match counts | 5 single-user baseline requests; 5 waves × 20 users | Exact SQL oracle count, 21 requested/fillable; p95 ≤ 500 ms |
| P-02 | Grocery list | 3 waves × 20 users, 21 recipes at four servings | 21 distinct correct recipe IDs, servings, nonempty item provenance and exclusions; p95 ≤ 1 s |
| P-03 | 3-day plan | 2 waves × 20 users | 9 different eligible meals, correct criteria, AI/basic method reported; p95 ≤ 10 s |
| P-04 | Contextual chat | 2 independent conversation batches × 5 simultaneous users | AI available, ambiguous change leaves exact original recipes intact; each batch p95 ≤ 8 s |
| P-05 | Bounded overload/recovery | 3 waves × 40 concurrent match requests, then 2 waves × 20 | No failed/incorrect requests; recovery p95 ≤ 500 ms. Twice-normal burst is a QA assumption, not a business SLA. |

These are short, controlled synthetic workloads, not a capacity limit or soak test. A real-model load pass does not substitute for labelled AI-quality evaluation. Whole-system 4 GB memory, vector ranking ≤300 ms, sustained workload, cost, and stakeholder-approved targets remain separate acceptance evidence. No measurements are claimed unless the stack starts and actual sample attachments exist.

## Detailed acceptance traceability

This matrix maps the numbered acceptance criteria from ANALYSIS.md to actual native test names or explicit gaps. A mapped test establishes intended coverage, not a passed run.

| AC | Business scenario | Check / limitation |
|---|---|---|
| 1, 6 | Exactly 3/9/21 distinct suitable recipes; variety | I-03: `plans_meet_every_criterion_for_one_three_and_seven_days`; U-01: `random_plans_never_break_a_rule`, `the_same_request_gives_something_new`; I-07: `ac1_f2_…`, `f2_a_curated_nutrition_label_…` |
| 2 | Four matches for nine; truthful shortage and alternatives | I-03: `a_shortage_is_stated_with_changes_that_have_correct_counts`; E-02 tests analogous limited selection. U-01 asserts the exact four-of-nine fixture and count at the planning-rule level. |
| 3–5 | Fifth recipe allowed, sixth refused, same-day duplicates prevented, cross-date allowed | I-03: `a_date_holds_five_different_recipes_even_when_requests_arrive_together`, `saving_a_plan_keeps_a_planned_recipe_once_and_a_repeat_request_changes_nothing`; U-01: repeats need permission and different days; I-07: `f3_f6_…`, `f5_repeats_…`; E-06 |
| 7 | 200 g for 2 → 400 g for 4; serving boundaries | U-01: `amounts_follow_the_servings`, `br02_every_supported_target_serving_preserves_source_quantity`; I-03 grocery integration |
| 8–10 | Incompatible units, variants, salt to taste, headings | U-01: `only_convertible_units_are_added`, `variants_and_wordings_stay_apart`, `unknown_lines_are_shown_and_headings_are_recorded`; verified on synthetic rules, brand equivalence requires business review. I-07: `ac8_300_g_of_carrot_and_2_carrots_…` |
| 11 | Every amount traceable; every source line accounted for | I-03: `a_grocery_list_scales_traces_every_line_and_follows_the_plan_on_request`, `every_ready_recipe_accounts_for_every_line_at_one_four_and_ten_servings`; I-07: `ac7_ac9_ac11_…` compares every amount; E-01, E-07 |
| 12 | Local AI unavailable, basic plan and warning | I-03: `chat_explains_itself_when_the_ai_is_away_and_buttons_still_work`; I-07: `ac12_f16_f19_…`; E-12 stops the AI service during use. The operator page shows the failures; delivery of an alert message is not yet validated |
| 13 | Unknown suggestions not published before review | I-03: `a_reviewer_settles_unknown_wording`, `unknown_wording_waits_for_a_person` |
| 14 | All AI works with external network blocked | A-02 pending actual real-model network isolation; URL validation U-03 is not equivalent |
| 15 | Model cannot introduce invalid recipes | I-03: `a_model_that_breaks_the_rules_changes_nothing_for_the_user`; I-01 and I-02 |
| 16–20 | Visible editable criteria, clarification, contextual swap, undo, confirmation, no invented facts | I-03: `the_example_conversation_works`, `approved_words_in_the_message_decide_before_the_model`; U-01 and I-07: `ac19_…`, `ac20_…`; U-02, I-02, E-03, E-09, E-10; real model accuracy: Q-01 |
| 21–24 | Source unchanged, idempotent import, failed import keeps live version, balanced rows | I-03: `every_recipe_and_line_matches_the_known_answers`, `a_second_run_changes_nothing_and_page_views_are_not_changes`, `bad_source_data_stops_the_run_and_users_keep_the_current_version`, `edits_and_withdrawals_store_only_what_changed_and_can_be_rolled_back`; I-07: `ac24_ac25_…`; systematic failure at every stage and production alert still pending |
| 25 | Live-version age, result, row balance available | E-05 and I-07: `ac24_ac25_…`; telemetry review A-05 pending |
| 26 | Aliases and ingredient groups | I-03: `synonyms_and_groups_give_the_same_recipes`; U-01 word rules |
| 27 | Warm wish ranks suitable recipes without weakening filters | I-03: `a_wish_orders_the_matching_recipes_and_never_adds_one`; real embedding quality pending |
| 28 | Withdrawn or changed recipe not offered | I-03: `a_withdrawn_recipe_is_not_offered_and_a_planned_one_is_marked`, pipeline edits and rollback; I-07: `ac28_…` |
| 29 | Unapproved terms excluded | I-03 unknown wording/reviewer; U-01 approved catalog rules. I-07: `ac29_…` covers every kind of name |
| 30–33 | CDC freshness, views ignored, catch-up once, source grants read-only | Native `replica.rs::the_change_log_is_followed_without_loss_or_repeats` (ignored until MySQL practice profile started); U-01 read rights; I-03 permissions. A-03 real source review and 1-hour outage remain pending. |
| 34–35 | ≤4 GB whole system, ≤1,500 AI input tokens/3-day plan | A-02/A-04 pending full measurement on real model; proposed, not release-approved thresholds |

Additional business requirements: F13 owned/not-owned and sharing are covered by E-01; notes, refresh and source tracing by I-03, I-07 and E-07; F16/F19 counts by I-07, with the cost comparison left to A-05. The prototype does not provide real authentication; demo user isolation is not production authorization evidence.

## Acceptance and operational scenarios still open

| ID | Risk / setup and steps | Proposed threshold / decision |
|---|---|---|
| A-01 | Two reviewers label 300 approved real catalog ingredient lines; compare names, exact quantities, units, categories, products and provenance. Include ambiguous mappings. | 0 wrong or lost lines; business confirmation on serving basis, spoon conversion, brands, daily nutrition. |
| A-02 | Real local Qwen and embedding model; run held-out messages and ingredient evaluation; isolate internet with approved local network controls; capture model token, time and quality logs for all tasks. | 0 external AI requests; ≤1,500 input tokens for 3-day plan; agreed quality threshold, no invented choices or amounts. Stand-in results do not count. |
| A-03 | Practice MySQL CDC test; after approval, verify source grants, representative edits/deletes, views, interruption, replay and reconciled counts. | 95% changes within 5 min, 0 divergence, last full comparison ≤26h; one-hour outage replay, no source writes. |
| A-04 | Authorized isolated performance run at 1 and 20 concurrent users, 5 concurrent chats; test representative 21-recipe lists and 3-day plans; record successful p95, throughput, errors, CPU/RAM, queue, and final state. | Proposed p95 match ≤0.5s, list ≤1s, plan ≤10s, chat ≤8s, vector ≤0.3s; ≤4 GB memory; no correctness failures. Peak/sustained workload TBD. |
| A-05 | Verify daily usage, shortages, corrections, model tokens, privacy (no user text in AI logs), catalog balance and failure alerts; measure total local cost vs equivalent external cost. | External AI charges $0, local cost per successful task and total cost within agreed business budget (not yet set); verify real sign-in and operator controls prior to production. |
| A-06 | Keyboard-only planning and shopping, screen reader labels, multiple viewport sizes, offline list and restart/restore exercise. | Task completion with no inaccessible blocker; recovery ≤30min and data loss ≤24h (proposed). |

## Release rule and evidence

A P0 failing or blocked test prevents an evidence-based release recommendation. A passing automated scenario on synthetic data is not a final business acceptance. All unresolved business rules and numerical targets need stakeholder confirmation. Owner: business stakeholder for acceptance decisions, engineering/QA for automation and evidence, operations for network/cost, catalog team for reference validation.

Playwright UI Mode allows selecting a project or individual scenario, launching/rerunning it, and inspecting actual steps, status, duration, logs and traces in the same browser view. The standard HTML report is an offline view of the last CLI run. Optional Allure 3 adds a separate richer report, not a test launcher. Each native suite attaches its output, and metadata specifies the business requirement and expected behavior. Raw JSON output is under `qa/reports/results.json`. No coverage percentage or quality metric is inferred from code coverage or an incomplete run.

See [TEST_RESULTS.md](TEST_RESULTS.md) for the executed verification and limitations.

For the current criteria-by-criteria decision and real-model smoke results, see [BUSINESS_VALIDATION.md](BUSINESS_VALIDATION.md).

## Market-data parity extension

The full command inventories 36 scenario gates; any missing, duplicate, unplanned or nonpassing gate returns nonzero. The Allure report separates gate counts from individual native execution instances, groups gate results by requirements and level, and records run history. It does not claim unexecuted native tests as passed.

| ID | Level / priority | Traceability | Scenario and gate |
|---|---|---|---|
| U-05 | Unit / P0 | BR-03.1, QA integrity | Missing or extra AI action fields fail scoring. Native result parser preserves case identity and success/failure/skip status. |
| E-04 | Browser / P1 | A-06 | Keyboard skip link moves focus to main; initial planning screen has zero serious/critical axe WCAG 2/2.1 A/AA violations. Not a full manual accessibility audit. |
| E-05 | Browser/API / P1 | BR-03, AC-25, A-05 | Private catalog status shows active version, age and balanced latest import; public status API is unavailable. Prototype has no production authentication. |
| Q-01 | Real-model evaluation / P0 | BR-01, BR-03.1, A-02 | Run all 34 final message fixture cases through actual isolated app, with 90% correct, no unsafe incorrect plan-changing action or HTTP/model-unavailable error. |
| Q-02 | Real-model evaluation / P0 | BR-02, BR-03.1, A-02 | Run 24 existing labelled ingredient suggestions through real local AI service. At least 80% correct with zero wrong ingredient names or transport errors. |

Q-01 scores a set that was also used to improve the rules and instructions, so it is not a fair score for new messages. `ai/evaluation/held_back.jsonl` (50 messages) is: it is not read while improving and is scored once after a change, with `evaluation.messages held_back --system`. `practice.jsonl` (36) is the one to improve against. Results are in [TEST_RESULTS.md](TEST_RESULTS.md#off-topic-and-indirect-messages).

Q-01 and Q-02 attach case-level expected/actual outcomes and timing as JSONL. Their accuracy thresholds come from DESIGN; the zero wrong-name and wrong-plan-changing-action thresholds are conservative engineering gates, not confirmed stakeholder SLAs. These small single-reviewer fixtures do not establish the larger independent programme in A-02. Automated E-04 and E-05 cover only their specified portions of A-05/A-06, not alert delivery, full accessibility or recovery. The full-run report remains separate from filtered and socket-free results.

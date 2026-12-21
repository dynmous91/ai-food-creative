# Meal planning and grocery preparation

Local AI helps users plan meals and prepare grocery lists from the client's official recipes.

**Status (20 December 2026):** the application is built and runs on one Mac with invented recipes and **real local AI models**. The example conversation works, but the small chat model does not reach the 90% pass mark yet: see [results with the real models](#results-with-the-real-models). Since 21 December 2026 it is also deployed as containers with Prometheus metrics, alerts, a Grafana dashboard, logs, backups and rollback: see [deployments-experiments/ai-food-creative](../deployments-experiments/ai-food-creative/README.md) and its [metrics analysis](../deployments-experiments/ai-food-creative/docs/METRICS.md). It is a demonstration deployment, not production: no real sign-in, no owner, no schedule. Automated load/stress scenarios are implemented but not yet validated on a full stack.

## What it does

| Page | What users can do |
| --- | --- |
| Buat rencana | Write what they want, or tap choices. See the plan at once, swap, move, remove, undo, and save it |
| Kalender | See saved meals as a list or month. Change servings, date or recipe. Make a grocery list from chosen dates |
| Belanja | Tick off ingredients, add notes, see which recipe needs what, share as text, update after the plan changes. The local AI reads every ingredient line; where it reads a line differently from the rules, the item says "AI membaca berbeda, cek resepnya", and lines only the AI recognised say "dicocokkan AI, belum dicek" |
| Periksa bahan (private address) | A reviewer approves unknown ingredient wording. Also shows updates, AI use and usage totals |

The pages are in Indonesian, as the design asks. Messages can be in Indonesian or English.

## How it works

| Part | Job |
| --- | --- |
| `app/` (Rust) | `pipeline` reads the recipes and publishes a checked catalog. `service` holds all rules, the API and the pages |
| `ai/` (Python) | Turns a message, a recipe list or an ingredient line into one answer in a fixed form. It cannot change data |
| `web/` (TypeScript) | The pages |
| `catalog/`, `contracts/` | Ingredient names, units and rules; the form of source files and AI answers |
| PostgreSQL 18 | The catalog, plans and lists |

Rules check every AI answer. If the model is missing, slow or wrong, plans use the basic method and the buttons still work.

## Run it

Needs Docker, Rust 1.89, [uv](https://docs.astral.sh/uv/) and Node 22 or newer. Ports 8090 to 8095 and 55433 must be free. Everything listens on this Mac only.

```bash
scripts/dev.sh
```

Then open http://127.0.0.1:8090 for planning, and http://127.0.0.1:8091 for ingredient review. Ctrl+C stops it; the database keeps its data.

To try the chat without a model, use the stand-in. It is not AI and says nothing about a model's quality, although the page then says "Dipilih oleh AI lokal":

```bash
scripts/dev.sh --fake-ai
```

### With the real local models

Once, to get the models (about 4.5 GB of downloads and on disk):

1. Install llama.cpp: `brew install llama.cpp`. Tested with version 1.1.1.
2. Download [Qwen3.5-2B-Q4_K_M.gguf](https://huggingface.co/unsloth/Qwen3.5-2B-GGUF) (1.28 GB) and [Qwen3.5-4B-Q4_K_M.gguf](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF) (2.74 GB) into `models/`.
3. Download `model.safetensors`, `config.json`, `sentencepiece.bpe.model` and the tokenizer files of [multilingual-e5-small](https://huggingface.co/intfloat/multilingual-e5-small) into `models/e5-source/`.
4. Convert it with [convert_search_model.py](scripts/convert_search_model.py). This needs the llama.cpp source of the same version (tag `b12977`) and its `requirements/requirements-convert_hf_to_gguf.txt`, with `sentencepiece==0.2.1`. Afterwards `models/e5-source/` can be deleted.

Then start every local model in one terminal, and the application in another:

```bash
scripts/models.sh
```

```bash
scripts/dev.sh
```

| Model | Port | Used for |
| --- | --- | --- |
| Qwen3.5-2B | 8093 | Chat and menus. `scripts/models.sh 4b` uses 4B here instead, to compare |
| multilingual-e5-small | 8095 | Recipe search by meaning |
| Qwen3.5-4B | 8096 | Naming unknown recipe lines, for grocery lists and the reviewer |

Each model leaves memory after ten minutes without use and loads again at the next request, which then takes a few seconds longer. With all three busy at once, memory passes the 4 GB budget (about 6 GB); see [results with the real models](#results-with-the-real-models).

The models listen on this Mac only. `AI_GATEWAY_URL`, `AI_EMBEDDINGS_URL` and `INGREDIENT_GATEWAY_URL` in `.env` point to them; other OpenAI-compatible servers work too. Only explicit loopback or private IP addresses (or localhost) are accepted by both AI paths; container DNS aliases are no longer accepted. Use an explicit private IP or loopback address. Deployment egress isolation is still required.

There is no real sign-in. "Pengguna contoh" 1 to 20 are test users, so this must not be opened to other people.

### Pipeline commands

Load the settings first with `set -a; . ./.env; set +a`.

| Command | Does |
| --- | --- |
| `app/target/debug/pipeline run` | Compares the export with the catalog and publishes what changed |
| `... run --source mysql` | The same, from the mobile database |
| `... follow` | Follows the mobile database's change log, with a batch every minute |
| `... suggest` | Asks the local AI about unknown lines that have no saved answer. `run` and `follow` do this after publishing when the ingredient model answers. Use `scripts/suggest.sh`, which starts the model too if `scripts/models.sh` is not running |
| `... rollback <version>` | Makes an earlier version live |
| `... clean` | Removes expired data |

Reading MySQL needs an account that can only read. Any other account is refused. The table names are assumptions until the client shows the real tables; they are all in [mysql.rs](app/src/pipeline/mysql.rs).

### Metrics

The service serves Prometheus measurements at `http://127.0.0.1:8091/metrics` (private address only): requests and latency by route, AI calls, time and tokens by task, plans by who chose them, catalog, pipeline, review queue and today's business totals. Labels hold route patterns and task names only, never users or text. `scripts/models.sh` starts llama.cpp with `--metrics` too. What each measurement means: [METRICS.md](../deployments-experiments/ai-food-creative/docs/METRICS.md).

### Logs

Each part prints one line per step, with its name in front: `[service]`, `[ai]`, `[pipeline]`, and in the models terminal `[chat-model]`, `[search-model]`. The lines of the last start are also in `logs/<part>.log`. A plan made with the real model looks like this, one request id joining the steps:

```text
[service]  2026-12-21T01:16:20.391Z INFO request: event="ai.call" task="menu" model="qwen3.5-2b menus.v2" result="ok" ms=2293 tokens_in=594 tokens_out=58 id="3cf1fdcd"
[service]  2026-12-21T01:16:20.395Z INFO request: event="plan.made" days=3 meals=9 matching=1342 chosen_by=LocalAi ai_kept=9 corrected=false wish=true wish_met=true id="3cf1fdcd"
[service]  2026-12-21T01:16:20.400Z INFO event="http" request="3cf1fdcd" method=POST route="/v1/plans" status=200 ms=2385
[ai]       2026-12-21T01:16:21.045Z INFO ai.rules action=swap_meal changed=-
```

Logs never hold what a user wrote. Settings: `LOG_FORMAT=json` for one JSON object per line, `RUST_LOG=debug` for more detail, `LOG_LEVEL` for the AI service, and `MODEL_LOG_VERBOSITY=1` for model errors only. The full list of events is in [DESIGN.md](docs/DESIGN.md#logs).

## Test it

### Business acceptance and interactive QA

The consolidated suite maps BR-01/BR-02/BR-03 and the analysis acceptance criteria to Unit, Integration, E2E, performance/stress and real-model quality scenarios. See [test plan](docs/TEST_PLAN.md), [results](docs/TEST_RESULTS.md) (latest complete run: all 36 gates pass; on 50 new messages the real model gets 78%, under the 90% mark), and [current business validation](docs/BUSINESS_VALIDATION.md). The results below this section describe earlier experiments and are not the current QA run.

**Setup (once):** Docker Desktop running; Rust, Node ≥22.18, uv; ports 55439, 53316 and 18090–18096 free (set `QA_POSTGRES_PORT` and `QA_MYSQL_PORT` to use others for the databases); llama.cpp and the three local GGUF files for the real-model performance project. From the project root:

```bash
(cd ai && uv sync --locked)
(cd web && npm ci)
(cd qa && npm ci && npx playwright install chromium)
```

**Run or rerun in the browser (local operator):**

```bash
cd qa
npm run ui
```

Open http://127.0.0.1:18199. Select unit, integration, e2e, performance or performance-real and click Run; drill into steps, expected results, native command output, status, duration, traces and screenshots. The UI test selection controls launch actual predefined tests. Do not expose this execution console to other machines.

**Command-line and reporting alternatives:**

| Command (inside `qa`) | Purpose |
| --- | --- |
| `npm run unit` | Rules, frontend logic and AI facts |
| `npm run integration` | Shared schemas, AI HTTP, PostgreSQL/API/ETL, change log, and business acceptance scenarios |
| `npm run e2e` | 12 journeys: planning, shortage, chat, calendar, shopping, lost connection, AI outage, accessibility and catalog status |
| `npm run verify:local` | Socket-free unit/contract/component checks; report in qa/reports/validation, not full acceptance |
| `npm test` / `npm run full` | Full 36 scenario gates: unit → integration → E2E → performance/stress → real local AI quality; generates both reports even on failure |
| `npm run performance` | All load/stress gates in both environments; isolated filtered reports |
| `npm run stress` | 40-concurrent-request stress and recovery only, in both environments |
| `npm run test:allure` | Execute all suites and generate Allure 3 even on test failure |
| `npm run quality` | Real local model: 34 final message cases and 24 ingredient cases; isolated filtered reports |
| `npm run report` | Main grouped Allure report at http://127.0.0.1:18201 |
| `npm run playwright:report` | Full-run HTML report at http://127.0.0.1:18200 |
| `npm run filtered:report` | Latest selected-suite Allure report at http://127.0.0.1:18203 |
| `npm run allure:report` | Allure 3 report at http://127.0.0.1:18201 |

Playwright UI provides execution and result inspection; Allure provides the Market Data-style grouped report, not an execution console. Allure has separate views for scenario gates, requirements, unit, integration, E2E, performance/stress, real AI quality and individual native executions. The CSV includes both kinds, so do not sum them as unique tests. Rust, pytest and Vitest cases are extracted from observed native output; repeated cases in different modes are distinct execution instances, not unique coverage. Gate-level native logs and direct steps remain attached; per-native-case times are not fabricated. Full-run inventory mismatches or nonpassing gates fail the command. The latest full summary is `qa/reports/summary.json`; history persists in `qa/reports/history.jsonl`. Selected runs and socket-free validation have separate report directories and history so they cannot replace the full evidence. Run ID, baseline fingerprint, environment and timestamps are included in JSON. Allure reports and attached logs use synthetic data only.

The isolated Docker DB uses a temporary Compose project and tmpfs. Native integration and E2E run serially and are torn down; no development database or real client export is used. E2E starts the actual Rust service and Python AI service with the deterministic gateway, so it validates integration, not model quality. The full runner includes isolated MySQL CDC and release-build load/stress tests against both a deterministic gateway and local GGUF model servers. No client data is used. Real-model quality gates use the existing small labelled message (90% correct) and ingredient (80% correct) fixtures, with zero wrong plan-changing actions, wrong ingredient names or transport errors as conservative QA gates. Independent review of larger model datasets, source-data quality, whole-system memory, vector ranking and user acceptance remain separately tracked in the test plan. A bounded offline CPU smoke can be reproduced from ai/ with `.venv/bin/python -m evaluation.offline_smoke --cases 1,11,24,34`; this is not the full system evaluation.


PostgreSQL must be running: `docker compose up -d --wait postgres`

| Command | Checks | Result |
| --- | --- | --- |
| `cd app && cargo test` | Rules, pipeline, API, AI contracts, business acceptance | 80 passed |
| `cd app && cargo test --test replica -- --ignored` | Live MySQL changes. First run `docker compose --profile practice up -d --wait mysql` | 1 passed |
| `cd ai && uv run pytest` | AI service with a stand-in gateway, and the rules for numbers and ingredients | 85 passed |
| `cd web && npm test` | Page logic | 21 passed |
| `python3 database/check.py` | Database schema | 21 passed |
| `cd ai && uv run python -m evaluation.messages final --system` | The real model in the running application | 32 of 34 |
| `cd ai && uv run python -m evaluation.messages held_back --system` | New messages, to score only after improving | 39 of 50 |

What the tests showed with 1,400 invented recipes:

- The ingredient, amount and unit of all 14,581 lines match the known answers.
- Plans for 1, 3 and 7 days met every criterion, checked separately in the database.
- Six simultaneous requests for the last place on a date: one accepted, five refused.
- From 530 change events, the reader found exactly the 15 edits and 5 deletions. It also caught up after a stop.
- In the browser, the example conversation worked from first message to grocery list, at desktop and phone size. This used the stand-in.

Speed and memory on an Apple M4, one user, no model, optimised build:

| Measure | Median | 95% within |
| --- | ---: | ---: |
| Count matching recipes | 0.9 ms | 1.0 ms |
| New 7-day plan, basic method | 4.3 ms | 9.8 ms |
| Swap a meal | 3.0 ms | 5.0 ms |
| Grocery list from 21 recipes | 6.4 ms | 11.6 ms |

Memory: service 15 MB, AI service 142 MB, PostgreSQL 54 MB.

## Results with the real models

Measured on 20 December 2026 on an Apple M4 with 16 GB, with one user and invented recipes. The message scores were repeated with outside network access blocked. Chat model: Qwen3.5-2B, 4-bit. Search model: multilingual-e5-small.

**Understanding messages** (pass mark 90%). A detail that the message does not give counts as wrong.

| Test set | First version, model only | Now, whole system |
| --- | ---: | ---: |
| `final`, 34 messages, later used for improving | Not run | 82%, then **91%** with better rules |
| `unseen`, 40 messages, later used for improving | 2% | 90% |
| `messages`, 16 messages, used for improving | 6% | 100% |

Only the 82% was a fair score: the rules were improved after reading those mistakes, so new messages are needed. One of the three mistakes left would change a plan, which the user can undo. The typical mistakes: a request about another subject ("jadwal bola malam ini") becomes a meal plan, and an unusual way to ask for a swap is missed. Saving always needs a confirmation.

What made the difference: the model chooses the action and is offered only the fields that action can use. Numbers, dish names, foods and spiciness are then read from the message by rules.

| Task | Result |
| --- | --- |
| Choose a menu | All 44 menus came from the model, and 39 needed no correction. Before its form was fixed, it returned an empty menu every time and the rules filled it |
| Search by meaning, 10 wishes | 65 of the first 100 results suit the wish, 59 with plain word search. 6 of 10 wishes reach the target of 7 in 10. **Not clearly better yet.** Wishes about little time or hot weather fail |
| Suggest an ingredient, 24 unusual lines | 16 right, **7 show a wrong ingredient**. Regional and short names ("laos", "baput") are the weak point, so a reviewer must not trust a suggestion |

| Speed, one user | Median | Slowest |
| --- | ---: | ---: |
| Chat message | 0.7 to 1 s | 9.4 s, when it also makes a plan |
| New 1-day plan | 0.9 s | 1.1 s |
| New 3-day plan | 2.7 s | 2.9 s |
| New 7-day plan | 6.2 s | 7.6 s |
| First answer after the model left memory | 2 s | One measurement |

| Memory | In use |
| --- | ---: |
| Chat model | 1.2 GB, plus its 1.3 GB file that macOS can drop when needed |
| Search model | 0.1 GB, plus its 0.2 GB file |
| AI service, main service, PostgreSQL | 0.2 GB together |

That is about 3 GB, within the 4 GB budget, but the chat model alone passes its own 2 GB limit. Unused, it falls to about 0.2 GB.

### The larger 4B model

Qwen3.5-4B (4-bit, 2.74 GB) got the same prompts and tests. `compare` is a new set of 40 messages, written before 4B was tried.

| | 2B | 4B |
| --- | ---: | ---: |
| `final` and `compare` together, 74 messages | 61 (82%) | 65 (88%) |
| Example conversation: "ganti hari ke-2 jadi ikan" understood | 3 of 3 | 1 of 3; otherwise it asks again |
| Unusual ingredient lines | 16 of 24, 7 wrong names | **22 of 24, 2 wrong names**  With two guards since 21 December: 24 of 24, on the same lines |
| Menus | 25 of 166 corrected | None of 157 corrected, but 4 more took over 10 s and used the basic method |
| Chat message to an existing plan, median | 0.5 s | 1.3 s |
| New 7-day plan, median | 5.2 s | 9.4 s, close to the 10 s limit |
| Chat model memory, plus its file | 0.8 + 1.3 GB | 1.0 + 2.7 GB |

Both miss the 90% pass mark, and a difference of 4 messages in 74 can be chance. The prompts were written with 2B, which may favour it. **So 2B does chat and menus, and 4B does ingredient suggestions**, which run in the background. A person still checks each one.

`scripts/models.sh` starts 4B with the other models. It reads every ingredient line of the grocery lists, 1 to 2 seconds a wording, and leaves memory ten minutes later. Both chat models in memory at once pass the 4 GB budget, so the reading is done ahead, after loading recipes, not while a user waits.

With 4B running, `scripts/dev.sh` starts reading every line in the background (about 15 minutes the first time for the 498 wordings of the invented recipes; afterwards only new wordings), the pipeline reads new unknown lines after it publishes, and grocery lists use the saved answers at once. Each list logs `groceries.ai_read` with how many lines the AI read and where it agreed with the rules. `INGREDIENT_GATEWAY_URL` and `INGREDIENT_MODEL` in `.env` choose the model; without them, it is the chat model. Lines that already have an answer from the same model are not read again. To read lines published while 4B was not running, with `scripts/dev.sh` running:

```bash
scripts/suggest.sh
```

If `scripts/models.sh` is not running, it starts 4B for the job and stops it again. It then refuses while the 2B model is in memory, which is until ten minutes after the last chat or plan; `--now` starts it anyway. Until a line has an answer, a grocery list asks about at most 20 new lines itself, and the rest show "Periksa resepnya".

## Files

| File | Contents |
| --- | --- |
| [REQUIREMENTS.md](REQUIREMENTS.md) | Business problem and requirements |
| [docs/ANALYSIS.md](docs/ANALYSIS.md) | Findings, requirements and acceptance criteria |
| [docs/DESIGN.md](docs/DESIGN.md) | System design, and where the build differs from it |
| [database/schema.sql](database/schema.sql) | PostgreSQL 18 schema |
| [synthetic/generate.py](synthetic/generate.py) | Creates the test data |

## Create the test data

Needs Python 3.10 or later and no packages. It takes under a second.

```bash
python3 synthetic/generate.py
```

Options: `--recipes` from 100 to 2,560 (default 1,400), `--seed` and `--out`. The same seed always gives identical files.

| Output in `synthetic/data/` | Contents |
| --- | --- |
| `source/recipes.csv`, `categories.csv`, `recipes_products.csv` | Same columns as the mobile database export |
| `source/changes.jsonl` | 530 changes for testing CDC: page views, edits, deletions and repeats |
| `expected/recipes.csv`, `lines.csv` | Correct criteria, and the correct ingredient, amount and unit for each line |
| `expected/concepts.json` | Ingredient names, synonyms and groups |
| `expected/ai_cases.json` | Example wishes and chat messages with the right result |
| `expected/summary.json` | Known counts, and the identifier of every planted problem |

All recipes are invented. Identifiers start at 900001, and no name, description or identifier matches a recipe in the client's export.

**Planted problems**, based on faults found in the real export: deleted recipes, missing ingredients, servings or descriptions, impossible cooking times, two differing ingredient versions, chilli without the spicy tag, links to outside recipes, and repeated links.

## Check the schema

Needs Docker with the `postgres:18` image, and `numpy`. It starts a temporary database limited to 256 MB, opens no network port, and deletes the database afterwards.

```bash
python3 database/check.py
```

Result on 20 December 2026 (Apple M4, 1,400 synthetic recipes): **all 21 checks passed**.

| Measure | Result |
| --- | ---: |
| Search by group, time and spiciness | 0.1 ms in the database |
| Rank all recipes by vector | Under 0.1 ms |
| Vectors in memory | 2.1 MB |
| Database memory | 29 MB |
| Rows added when 15 recipes change | 15 |
| Recipes needing the AI model after those changes | 5 |
| Text sent to the AI for each recipe | 44 characters (median) |

## Limits of these tests

- The labelled messages, wishes and ingredient lines are small sets by one person, and nobody else checked them.
- The similarity limit for wishes (0.825) was set with ten wishes and three unrelated texts. Set it again with real recipes.
- In `check.py` the vectors are random. They show speed and size, not whether search by meaning works.
- `check.py` uses a file of changes and ready-made ingredient lines. The tests in `app/` cover the real change log and the ingredient parser.
- Times are for one user and leave out network time. They are not a load test.
- Synthetic text is simpler and tidier than real recipes. Final quality must be measured on real recipes and real Indonesian messages.
- Most test changes are page views by design. The real share is unknown.

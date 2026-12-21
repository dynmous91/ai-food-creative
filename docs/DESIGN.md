# Meal Planning and Grocery Preparation: System Design

| | |
| --- | --- |
| Status | Steps 0 to 5 are built with invented data; the 2B chat model understands 91% of a message set that was also used for improving; a new set is needed. Step 6 (operation) is not built. See [differences](#differences-in-the-build) |
| Date | 2026-12-20 |
| Input | [REQUIREMENTS.md](../REQUIREMENTS.md), [ANALYSIS.md](ANALYSIS.md) |
| Target | Demonstration on one Mac (M4, 16 GB), standalone |

## Design objectives

1. Every proposed recipe is official and meets every criterion the user chose.
2. Every grocery amount is exact, or shown as written, and traceable to its recipe.
3. The user always knows when choices are limited, and decides what to change.
4. All AI runs on a local model. There is no external AI service, even as a fallback, and rules check every AI answer.
5. The client's existing data is read-only. Nothing is ever written back to it.
6. One person can run, update and recover the system.

## Proposed solution

One main service with three parts, backed by PostgreSQL, and a small AI service beside it:

- **Catalog** holds a checked copy of the client's recipes. A read-only [CDC and ETL pipeline](#data-pipeline-cdc-and-etl) keeps it in step with the mobile database.
- **Planner** finds matching recipes with fixed rules. The local model then chooses a menu from them.
- **Grocery** scales and combines the approved ingredient data.

The **local model** has three tasks:

| Task | When | Who checks the answer |
| --- | --- | --- |
| Understand a message and choose one action | Each chat message | Rules check the action; the user can undo it |
| Choose a menu from matching recipes | Every plan | Rules, automatically |
| Read every ingredient line for grocery lists | Ahead, beside the **pipeline**; when a list is made, only for lines without a saved answer | Rules: they decide every known line and every amount. Users see a different reading; a reviewer approves answers for unknown lines |

Grocery amounts come from ingredient data the AI helped prepare, and are calculated exactly. The central idea: **AI handles language and choice; rules guarantee facts and limits.**

The AI finds recipes through a [semantic catalog, vector search and RAG](#recipe-knowledge-for-ai), so it works from the client's real data.

The system uses two languages, each for what it does best: **Rust for data, rules and the API; Python for AI.** See [how they work together](#rust-and-python).

All three tasks go through **LiteLLM**, a gateway that gives the system one address for local models. Models can be changed, and other homelab projects can share them, without changing this system.

## Architecture overview

### System context diagram

```mermaid
flowchart LR
  U[Meal planner<br/>and shopper] --> S[Meal planning and<br/>grocery system]
  R[Catalog reviewer] --> S
  O[Operator and<br/>management] --> S
  C[(Client's recipe data<br/>read only)] --> S
  S -->|list as text| M[User's messaging app]
```

### Container diagram

```mermaid
flowchart TB
  B[Web page<br/>TypeScript] -->|HTTPS or localhost, JSON| A
  subgraph docker[Docker on the Mac]
    A[Main service<br/>Rust]
    Y[AI service<br/>Python, LangGraph]
    D[(PostgreSQL 18)]
  end
  subgraph native[Directly on the Mac]
    E[CDC and ETL pipeline<br/>Rust, with AI suggestions]
    L[llama.cpp server<br/>small chat model and<br/>embedding model]
  end
  G[LiteLLM gateway<br/>local models only]
  F[(Mobile database<br/>or export, read only)] --> E
  A -->|chat message, matching recipes| Y
  E -->|one line and a short list of candidates| Y
  Y --> G
  A -->|text for vectors| G
  E -->|text for vectors| G
  G --> L
  E -->|new version| D
  A --> D
  P[Prometheus and Grafana] -->|private port| A
```

The model runs directly on the Mac because containers on macOS cannot use the Mac's GPU. LiteLLM runs in its own container and has no route to the internet.

### Rust and Python

| | Rust | Python |
| --- | --- | --- |
| Programs | Main service; CDC and ETL pipeline | AI service; AI evaluation |
| Does | Reads and cleans data, applies every rule, calculates amounts, saves, serves the page | Writes the instructions for the model, runs the conversation steps, returns structured answers |
| Why this language | Little memory, exact types, one file per program | LangChain, LangGraph and the evaluation tools are made for it, and instructions are quick to change |
| Can use the database | Yes | **No** |
| If it stops | The system is unavailable | Plans use the basic method; tap options, saved plans and grocery lists still work |

**The boundary:** Rust decides what is true and allowed. Python only suggests. Rust sends the AI service exactly the data it needs, with no user identity, and checks every answer before using it.

| Internal endpoint of the AI service | Receives | Returns |
| --- | --- | --- |
| `POST /v1/actions` | Message, draft plan, meal changed last, recent messages | One action from the fixed list |
| `POST /v1/menus` | Up to 40 recipe cards and the places to fill | Recipe numbers for each day |
| `POST /v1/ingredients` | One line and up to 12 candidates | One suggestion |

Every answer also includes the model name and tokens used, and Rust records them. The request and answer formats are written once, as JSON Schema files in `contracts/ai/`. Tests in both languages use the same files, so a change on one side cannot silently break the other.

Vectors need no instructions or steps, so Rust requests them from the gateway directly.

**Keeping Python easy and light:**

| Concern | Answer |
| --- | --- |
| Difficult to configure | One tool, `uv`, installs the right Python version and the exact package versions from a lock file. For normal use it runs as a container, started by the same command as everything else |
| Heavy on resources | One small process with a 256 MB limit. No pandas, no PyTorch and no model inside it; models run in llama.cpp |
| Grows over time | It may not hold business rules or read the database |

A throwaway version with FastAPI, LangChain and LangGraph was measured on 20 December 2026, using a fake model: packages installed in 6 seconds and took 59 MB on disk, it started in 2.7 seconds, and it used **136 MB** after 201 requests. This shows the cost of the tools, not the quality or speed of real AI answers.

The main service and the pipeline are built from one Rust project, so both use the same rules for units, amounts and ingredients.

### Component diagram

```mermaid
flowchart TB
  subgraph catalog[Catalog]
    I[Extract and validate] --> N[Line parser] --> X[Matcher] --> V[Reconcile<br/>and publish]
    X -.-> Q[Review queue] -.-> X
  end
  subgraph planner[Planner]
    EL[Eligibility] --> FI[Filter and count]
    SE[Plan checker]
    RQ[Conversation<br/>Rust, with LangGraph and local AI] --> FI
    FI --> AL[Alternatives]
    FI --> VR[Vector ranking] --> MC[Menu chooser<br/>local AI] --> SE
    SEM[Semantic catalog] --> FI
  end
  subgraph grocery[Grocery]
    SC[Scaler] --> CO[Combiner] --> LI[List and sharing]
  end
  ME[Planned meals]
  V --> EL
  V --> SC
  SE --> ME --> SC
```

| Component | Owns | Must never |
| --- | --- | --- |
| Extract and validate | Reading the source, checking each row | Write to the source, or change the active catalog |
| Line parser | Amount, unit, name, preparation, line type | Guess a missing amount |
| Matcher | Ingredient identity from rules, mapping or AI suggestion | Approve an AI suggestion |
| Reconcile and publish | Balancing totals, then switching the active catalog in one step | Publish a version that fails its checks |
| Filter and count | Which recipes match | Loosen a criterion |
| Conversation | Remembering the draft plan and recent messages, and turning a message into one allowed action | Save, delete or change a saved plan without the user's confirmation |
| Semantic catalog | Approved meanings, synonyms and groups | Use an entry that nobody approved |
| Vector ranking | Ordering matching recipes by a wish | Add a recipe that the filter removed |
| Menu chooser | Choosing among matching recipes | Receive or return any other recipe |
| Plan checker | Variety and repeat rules, and the basic method if AI fails | Accept an AI choice that breaks a rule |
| Planned meals | Date limits and uniqueness | Trust limits checked earlier by the page |
| Combiner | Adding amounts | Combine different identities or unconvertible units |

### Sequence diagram

```mermaid
sequenceDiagram
  actor U as User
  participant W as Web page
  participant S as Service
  participant D as Database
  participant L as Local AI
  U->>W: Days, ingredients, categories
  W->>S: POST /v1/plans/matches
  S-->>W: 4 recipes match, 9 needed, with alternatives
  U->>W: Accept "45 minutes or less"
  W->>S: POST /v1/plans
  S->>D: Read matches and meals already planned
  S->>L: Choose from these recipes only
  L-->>S: Choices
  S->>S: Check every rule
  S-->>W: Proposal, 3 days
  U->>W: Save day 1
  W->>S: POST /v1/meals
  S->>D: Lock the date, recheck limits, save
  S-->>W: Saved, or the reason it was refused
  U->>W: Make grocery list, 4 servings
  W->>S: POST /v1/grocery-lists
  S->>D: Scale, combine, store the list and its sources
  S-->>W: List by category
```

### Data flow diagram

```mermaid
flowchart TB
  T[Ingredient line<br/>as written] --> P[Parse with rules]
  P --> K{Known ingredient<br/>by name or alias?}
  K -->|yes| OK[Approved by rule]
  K -->|no| H{Exactly one match in<br/>the client's mapping?}
  H -->|yes| S1[Approved by mapping,<br/>sampled for quality]
  H -->|no| AI[Local AI suggests from<br/>a short list, or 'none']
  AI --> G{Passes automatic<br/>checks?}
  G -->|yes| RV[Reviewer sees the suggestion]
  G -->|no| RN[Reviewer sees no suggestion]
  RV --> Y[Approved by person]
  RN --> Y
  RV -.->|not reviewed yet| Z[Shown as original text]
  RN -.->|not reviewed yet| Z
  OK --> PUB[Published catalog version]
  S1 --> PUB
  Y --> PUB
  Z --> PUB
```

**Grocery lists are generated with AI, as the client's specification asks, and checked by rules.** The ingredient model (4B) reads every ingredient line of a list and names the approved ingredient it means, choosing among the 12 closest in spelling. Branded products are matched exactly by the client's product list and are not read. The rules read every line too, and read and scale every amount:

| Line | AI reading | On the list |
| --- | --- | --- |
| Known to the rules | The same ingredient | The ingredient, with no note |
| Known to the rules | Another ingredient, or not an ingredient | The rules' ingredient and amount, marked "AI membaca berbeda, cek resepnya", with the AI's reading beside the line |
| Unknown to the rules | An ingredient | That ingredient, marked "dicocokkan AI, belum dicek", kept apart from approved items. The answer is offered to the reviewer |
| Unknown to the rules | None, or no answer | The recipe's own words, marked "check the recipe" |

The pipeline reads lines ahead, because 4B needs 1 to 2 seconds a line: after a full run it reads the unknown lines, `pipeline suggest` reads the rest (`scripts/dev.sh` starts it in the background), and changes followed from the mobile database are read in full. Answers are saved by line, candidates and model, so a list uses them at once, and the same line gives the same answer on every list and refresh. Only lines without a saved answer are read while the user waits, unknown lines first, at most 20 per list within the AI time limit. Every list logs `groceries.ai_read`: how many lines the AI read, from saved answers or now, and where it agreed with the rules.

An unreviewed line is **never dropped**. If the AI is away, slow, or gives no usable answer, the rules' result stands, and an unknown line appears in the recipe's own words, marked "check the recipe", not scaled or combined. Launch does not depend on reviewing every line.

Measured on 22 unusual lines (21 December 2026): 4B gave 19 right answers, and its misses mostly left the line as written; 2B gave 16 and named a wrong ingredient for every miss. So list answers come from 4B, and 2B is not used for this task.

### Entity relationship diagram

```mermaid
erDiagram
  CATALOG_VERSION ||--o{ RECIPE : contains
  RECIPE ||--o{ RECIPE_LINE : has
  RECIPE }o--o{ CATEGORY : "tagged with"
  INGREDIENT ||--o{ INGREDIENT_ALIAS : "also called"
  INGREDIENT |o--o{ RECIPE_LINE : identifies
  PRODUCT |o--o{ RECIPE_LINE : "named in"
  PLANNED_MEAL }o--|| RECIPE : uses
  PROPOSAL ||--o{ PROPOSAL_MEAL : offers
  PROPOSAL_MEAL }o--|| RECIPE : uses
  GROCERY_LIST ||--o{ GROCERY_ITEM : has
  GROCERY_LIST ||--o{ GROCERY_RECIPE : "made from"
  GROCERY_ITEM ||--o{ ITEM_SOURCE : "adds up"
  ITEM_SOURCE }o--|| RECIPE_LINE : "traces to"
```

### Requirement coverage

| Requirement | Design response | Check |
| --- | --- | --- |
| F1 official only | Eligibility rule in the catalog, applied before any filter | Test with one recipe failing each condition |
| F2 to F5 criteria and shortages | Filter and count, alternatives, no automatic loosening | Acceptance 1 and 2 |
| F6 date limits | Unique rules in the database | Acceptance 3 to 5 |
| F7 variation | Random start and comparison with the last proposal | Acceptance 6 |
| F8 manage meals | Meals endpoints | API and browser tests |
| F9, F10 scaling | Exact fractions | Acceptance 7 |
| F11 combining | Identity and unit-group rules | Acceptance 8 and 9 |
| F12 unspecified amounts | Line types, original text always kept | Acceptance 10 |
| F13, F14 using lists | Item state, notes, filter, saved copies, text sharing | Browser tests |
| F15 review | Review queue | Acceptance 11 and 13 |
| F16 reporting | Usage events and dashboard | Compare the dashboard with known test activity |
| F17, BR-03.1 local AI | Local model behind a local-only gateway, no internet route | Acceptance 12 and 14 |
| F18 AI in planning | Conversation and menu chooser | Acceptance 15 and 16 |
| F20 change a plan by chatting | Conversation state and allowed actions | Acceptance 17 to 20 |
| F21, F22 read-only source and monitored pipeline | Data pipeline | Acceptance 21 to 25 |
| F23 to F25 recipe knowledge | Semantic catalog, vector ranking, RAG | Acceptance 26 to 29 |
| F26 sync with the mobile database | CDC, change inbox, daily comparison | Acceptance 30 to 33 |
| F27 resource limits | Resource budget, schema, daily AI usage | Acceptance 34 and 35 |
| F19 AI usage | AI usage log and dashboard | Compare with known test requests |

## Domain model

### Recipe readiness

| State | Condition | Can be planned | Can be used for groceries |
| --- | --- | --- | --- |
| Ready | Official, has servings and readable ingredients | Yes | Yes |
| Incomplete | Official, missing servings or ingredients | No | No |
| Not eligible | Not verified, unpublished or deleted | No | No |

Incomplete recipes are left out of planning because a plan must lead to a usable grocery list. Today that affects 36 of 1,405. A recipe without a cooking time stays plannable, but is excluded when the user sets a duration.

### Line types

| Type | Example | In the grocery list |
| --- | --- | --- |
| Measured | `200 g chicken` | Scaled and combined |
| Unspecified | `salt to taste` | Shown as written, once per distinct wording |
| Alternative | `cream or evaporated milk` | Shown as written with a scaled amount, not combined |
| Unresolved | Not yet reviewed | Shown as written, marked "check the recipe" |
| Heading or tip | `Garnish:` | Left out, recorded as excluded |

### Planning rules

1. Keep ready recipes that match **any** chosen ingredient, **any** chosen category, and **every** optional criterion.
2. An ingredient matches through its approved identity, never through a text search. Main choices such as "chicken" are groups of identities; seasoning and stock are outside the group.
3. A product matches by its approved line or its existing link, so missing links do not hide recipes.
4. Nutrition uses the three curated tags. "Daily nutritional needs" is visible but unavailable until its data is confirmed.
5. For each date, free places are the smaller of 3 and (5 − meals already planned). Meals already on a date are excluded for that date.
6. Shuffle the matches, or rank them by meaning when the user expressed a wish, and give the local model up to 40 of them. It chooses a menu, varying main ingredients and dishes within each day.
   The plan checker replaces any choice that breaks a rule. If the model is late or fails, the **basic method** fills places from the shuffled list, avoiding a repeated main ingredient on the same day where possible.
7. If the result has the same recipes as the user's last proposal with these criteria, and more recipes match than are needed, replace at least one.
8. If matches run out, leave places empty and state how many.

With 1,405 recipes, checking all of them takes very little time, so no separate search engine is needed.

### Alternatives when recipes run short

The system tests each change on its own and shows only those that add recipes, ordered by the number added:

- allow a longer cooking time
- remove the product or nutrition choice
- add another category or ingredient
- plan fewer days
- repeat recipes on different days

### Grocery rules

1. Scale: `amount × target servings ÷ original servings`, held as an exact fraction. Round only for display.
2. Combine lines only when ingredient, variant and brand are all the same.
3. Within an item, add amounts only inside one unit group.

| Unit group | Units | Combined as |
| --- | --- | --- |
| Weight | g, kg | g or kg |
| Volume | ml, l, tablespoon (15 ml), teaspoon (5 ml) | ml, or spoons when every source uses spoons |
| Each counted unit | piece, clove, stalk, sheet, packet, and so on | Only with the same unit |

4. An item with several unit groups shows each amount: `Carrot: 300 g + 2 pieces`.
5. A conversion such as "one carrot = 100 g" is used only if the client approves it in a conversion table. The table starts empty.
6. A range such as "2–3" stays a range after scaling.
7. A packet size stated in the recipe is kept as part of the product description. It is not used for rounding.
8. Display rounds to a sensible kitchen amount, without rounding up to pack sizes. An amount that is not zero is never shown as zero.

### Rules that must always hold

- A user has at most five meals on a date, and no recipe twice on the same date.
- Each line of a chosen recipe is either in the list or recorded as excluded, with the reason.
- No amount exists without a source line.
- Users see approved matches, AI matches marked as not checked, or original text.
- Saved lists do not change when the catalog changes.

### Grocery list freshness

A list is a saved copy. If the plan changes afterwards, the list shows "Your plan has changed" and offers an update. Updating keeps ticks and notes on items whose ingredient, variant and brand are unchanged. If an amount went up, the item is unticked and marked as changed.

## API design

JSON over HTTP. Errors use one shape: `{"error": {"code", "message", "details"}}`. Requests that create something accept an `Idempotency-Key`, so a retry does not create it twice.

| Endpoint | Purpose |
| --- | --- |
| `GET /v1/options` | Ingredient groups, categories, products, tags and durations, with counts |
| `GET /v1/ingredients?q=` | Find other ingredients, tolerating spelling differences. Compared in the service's memory, because there are few names |
| `POST /v1/conversations` | Start a conversation |
| `POST /v1/conversations/{id}/messages` | Send a message. Returns the reply, the action taken and the updated draft plan |
| `POST /v1/conversations/{id}/undo` | Undo the last change to the draft |
| `DELETE /v1/conversations/{id}` | Delete the conversation and its messages |
| `POST /v1/plans/matches` | Number of matches and useful alternatives |
| `POST /v1/plans` | Create a proposal |
| `GET /v1/recipes?q=`, `GET /v1/recipes/{id}` | Find and read recipes |
| `GET /v1/meals?from=&to=` | Planned meals |
| `POST /v1/meals` | Add one recipe, or save a proposed day |
| `PATCH /v1/meals/{id}`, `DELETE /v1/meals/{id}` | Swap, move or remove |
| `POST /v1/grocery-lists` | Create from recipes or dates |
| `GET /v1/grocery-lists`, `GET`, `PATCH`, `DELETE /v1/grocery-lists/{id}` | Reuse, rename or delete |
| `PATCH /v1/grocery-lists/{id}/items/{itemId}` | Mark as owned, add a note, report a problem |
| `POST /v1/grocery-lists/{id}/refresh` | Update after a plan change |
| `GET /v1/grocery-lists/{id}/text` | Text for sharing |

### `POST /v1/plans`

```json
{
  "startDate": "2026-12-21",
  "days": 3,
  "ingredients": ["chicken", "fish"],
  "categories": ["cooked-vegetables"],
  "nutrition": null,
  "products": [],
  "maxMinutes": 25,
  "allowRepeats": false
}
```

```json
{
  "id": "plan_7f3a",
  "requested": 9,
  "filled": 4,
  "chosenBy": "local-ai",
  "days": [
    {
      "date": "2026-12-21",
      "existingMeals": 1,
      "recipes": [{"id": "1043", "name": "…", "minutes": 20, "servings": 4, "matched": ["chicken", "cooked-vegetables", "maxMinutes"]}],
      "emptyPlaces": 0
    }
  ],
  "alternatives": [
    {"change": {"maxMinutes": 45}, "adds": 21, "wouldFill": true}
  ]
}
```

`chosenBy` is `local-ai` or `basic`. The example is shortened and its numbers are illustrative. The duration choice "60 minutes or more" is sent as `minMinutes: 60`.

### `POST /v1/grocery-lists`

Request: `name`, `targetServings`, and either `mealIds`, `recipeIds` or `dates`. One item in the response:

```json
{
  "id": "item_12",
  "name": "Carrot",
  "category": "Vegetables and fruit",
  "amounts": [{"value": "300", "unit": "g"}, {"value": "2", "unit": "piece"}],
  "status": "needed",
  "note": null,
  "sources": [
    {"recipeId": "1043", "recipe": "…", "original": "150 g carrot, sliced", "scaledBy": "2"},
    {"recipeId": "877", "recipe": "…", "original": "2 carrots", "scaledBy": "1"}
  ]
}
```

Amounts are text, not decimal numbers, so fractions stay exact.

### Refusals

| Code | When | User sees |
| --- | --- | --- |
| `DATE_FULL` | Five meals already on the date | "This day already has 5 recipes" |
| `ALREADY_PLANNED` | Same recipe added by hand to the same date | "This recipe is already on this day" |
| `RECIPE_UNAVAILABLE` | Recipe is no longer official or active | "This recipe is no longer available" |
| `INVALID_INPUT` | Wrong days, servings below 1 or above 100, and so on | The field and what is allowed |

When a proposed day is saved, recipes already on that date are kept once and reported as `alreadyThere`. If the rest do not all fit, nothing is saved and the user chooses which to keep.

### Review and operation, on a private port

| Endpoint | Purpose |
| --- | --- |
| `GET /admin/v1/review` | Uncertain lines, with those in the most recipes first |
| `POST /admin/v1/review/{id}` | Accept, correct or mark as a note |
| `POST /admin/v1/catalog/{version}/activate` | Publish or roll back |
| `GET /health/live`, `GET /health/ready`, `GET /metrics` | Health and metrics |

Approving a name applies to every line with the same cleaned text, so each wording is reviewed once.

## Interface design

One responsive web page in plain Indonesian. The question wording follows the client's approved flow.

| View | What it does |
| --- | --- |
| Make a plan | A chat beside the draft plan. Users can tap the client's questions, type freely, or mix both. Every change appears in the plan at once, with Undo |
| Result | One card per day. Each recipe can be swapped. Empty places explain why and offer alternatives |
| My plan | Upcoming days as a list or a month, with swap, move and remove |
| Grocery list | Items grouped by category, tick-off, filter by recipe, notes, sharing |
| Review (private) | Original text, suggestion, reason and similar lines. Can be used with the keyboard alone |

| State | What the user sees |
| --- | --- |
| Few matches | "4 recipes match. You need 9." with alternatives and their counts |
| AI choosing | The client's "please wait" message, for up to 10 seconds |
| AI unavailable | A valid plan, with "made with the basic method" |
| No match | Which single choice blocks the result, when one does |
| Unresolved line | Original text with "check the recipe" |
| Several amounts | `300 g + 2 pieces`, with an explanation on request |
| Leaving unsaved results | A reminder to save first, as the specification asks |
| Service unavailable | Saved lists already open stay readable, with "not updated" shown |

Status always uses words as well as colour. Touch targets are at least 44 px. Calorie totals are not displayed until their basis is confirmed. A short note says results are not checked for allergies.

## Recipe knowledge for AI

The local model does not know the client's recipes. For every request, the system finds the right recipes first and then gives them to the model. This is retrieval-augmented generation (RAG). Three parts work together:

| Part | Job | Example |
| --- | --- | --- |
| **Semantic catalog** | Holds the agreed meaning of words | *cabe* and *cabai* are both chilli; salmon is a fish |
| **Vector search** | Ranks recipes by similar meaning | "Something warm for a rainy day" puts soups and stews first |
| **RAG** | Gives the model only those recipes, with their facts | The model chooses from up to 40 real recipes |

### How a request is answered

```mermaid
flowchart TB
  M["'Something warm for a rainy day,<br/>with chicken, under 45 minutes'"] --> A[Local AI separates<br/>criteria from wishes]
  A -->|chicken, 45 minutes| S[Semantic catalog<br/>finds the agreed meaning]
  S --> F[Exact filter<br/>official recipes only]
  A -->|warm, rainy day| V[Vector search<br/>ranks the filtered recipes]
  F --> V
  V --> T[Up to 40 recipes<br/>with their facts]
  T --> L[Local AI chooses<br/>the menu]
  L --> C[Plan checker] --> R[Plan and reply]
```

**Order matters: filter first, then rank.** Vector search can only change the order of recipes that already meet every criterion. It can never add a 60-minute recipe to a 45-minute request. Without a wish, the matches are shuffled as before.

To keep results varied, the recipes sent to the model are drawn at random from the best-ranked matches, with a better rank giving a better chance.

### Semantic catalog

| Content | Starts from | Example |
| --- | --- | --- |
| Ingredients and their other names | The client's 829 ingredients and mapping | *sereh*, *serai* → lemongrass |
| Ingredient groups | The client's 5 shopping groups, plus main-ingredient groups | salmon, tuna → fish |
| Categories and parent categories | The client's 42 categories | *soto* → soup dishes |
| Units | The conversion rules | *sdm* → tablespoon |
| Product names | The client's 68 products | Different spellings of one product |
| Everyday words | Added from words users type, after review | "quick" → 25 minutes or less |

- Each entry has an owner, a source and a status: suggested or approved. **Only approved entries are used.**
- AI may suggest entries. A person approves them in the same review page as ingredients.
- It never states that food is halal, allergy-safe or suitable for an illness, because the source has no verified data for this.
- It is stored as ordinary tables. A separate graph database is not needed at this size.

### Vector search

| Item | Design |
| --- | --- |
| Text used | Recipe name, description, categories and main ingredients |
| Model | multilingual-e5-small, run locally (MIT). It lists Indonesian and has 118 million parameters. Use Qwen3-Embedding-0.6B (Apache 2.0, 0.64 GB), five times larger, only if the small model fails the test |
| Storage | An ordinary column in the same PostgreSQL database, 1.4 MB for all recipes |
| Search | The service keeps the vectors in memory (2.1 MB) and compares every matching recipe. Ranking 1,398 vectors took under 0.1 ms, so pgvector is not needed yet |
| Weak matches | If nothing is close enough, the reply says so instead of pretending |

Recipe descriptions have a median of 78 words, which is enough to compare meaning. 170 recipes have fewer than 10 words, so they rely on name, category and ingredients.

### Keeping it in sync

The data pipeline prepares this knowledge in its Transform step:

1. Recipes whose text changed get a new vector. Unchanged recipes keep theirs.
2. Vectors and recipes are published together as one version.
3. If the embedding model is unavailable, the recipe update still goes ahead. Affected recipes are ranked without a vector, and an alert appears. Removing a withdrawn recipe must never wait for AI.
4. Changing the embedding model creates new vectors for every recipe in a new version. Vectors from different models are never mixed.

### Proving that it helps

| Test | Pass mark (proposed) |
| --- | --- |
| 100 everyday wishes, with suitable recipes marked by two people | At least 7 of the first 10 results suit the request |
| Comparison with word search on the same wishes | Clearly better; otherwise vector search stays off |
| Synonyms and groups | 100% of approved entries resolve correctly |
| Criteria | 0 recipes outside the user's criteria |

## Resource budget

**Goal: the whole system, with AI running, uses 4 GB of memory or less, and about 1 GB when nobody is using AI.** This Mac also runs other projects, so every part has a fixed limit.

| Part | Limit | Evidence |
| --- | ---: | --- |
| Chat model, 2B | 2 GB | The file is 1.28 GB. Memory in use is not measured yet |
| Ingredient model, 4B | 3.7 GB while busy, about 0.2 GB idle | 1.0 GB plus its 2.7 GB file. Busy only after new recipes are loaded, so it is outside the 4 GB goal during normal use; with chat busy at the same time, the total is about 6 GB |
| Embedding model, small | 0.3 GB | Estimate, not measured |
| LiteLLM | 512 MB | Not measured yet |
| PostgreSQL | 256 MB | **Measured: 29 MB** with 1,400 synthetic recipes and one connection |
| Main service, Rust | 128 MB | Estimate. The Rust service in `market-data` peaked at 39 MB with 1,000 viewers (measured, different work) |
| AI service, Python | 256 MB | A small test version used **136 MB** (measured) |
| Change reader and pipeline, Rust | 128 MB | Estimate. A Rust test reader used **5 MB** for 1,919 row changes (measured); the full pipeline is not built |
| Monitoring | No new copy | The existing Grafana already uses 406 MB and Prometheus 116 MB (measured) |

### Cheapest step first

Each request stops at the first step that can answer it:

1. **Buttons and forms** use rules only. Tapping "swap" or choosing "fish" never calls the chat model.
2. **Saved AI results** are reused when the same input returns.
3. **SQL filter and vector ranking** take under 1 ms each in the test.
4. **The small chat model** runs only to understand a typed message or choose a menu.
5. **The larger 4B model** names unknown recipe lines, after a catalog update. A grocery list uses the saved answer.

### Rules that limit AI work

| Rule | Effect |
| --- | --- |
| Send a short card for each recipe, not the full recipe | A card has a median of 44 characters. A full real recipe has 1,623 |
| Send twice as many recipes as meals needed, up to 40 | A 3-day plan sends 18 cards: about 800 characters, instead of 65,000 for 40 full recipes |
| Ignore page views | No rebuild and no AI work when someone only views a recipe |
| Store vectors by text | A changed cooking time needs no new vector. In the test, 15 recipes changed and only 5 needed the model |
| Limit the answer length and the conversation to 6 messages | Every request has a known maximum size |
| One AI request at a time, with a queue no longer than 9.5 seconds | Memory cannot grow with the number of users, and nobody waits for an answer that comes too late |
| Unload the chat model after 10 minutes without use | Frees its memory. The next request is slower while it loads |
| Create vectors and ingredient suggestions in the background | They never compete with a waiting user |

Daily AI usage is shown on the dashboard: calls, tokens, reused results and seconds the model was busy. An alert appears when busy time passes 4 hours in a day, which is a starting value to adjust.

## Local AI design

### Gateway

| Setting | Value |
| --- | --- |
| Models | Local only. Names describe the task, such as `planner`, `ingredients` and `embeddings`, so a model can be changed in one place |
| Fallback | None to external services. If the model fails, the service uses the basic method |
| Network | Outside access blocked; only the model server on the Mac can be reached. Docker on macOS may need a small relay for this, so step 0 proves it |
| Access | A separate key for each project, with request limits |
| Logging | Task, model, tokens, time and result. Request text is not stored |
| Version | Pinned image, checked against its published fingerprint, with no cloud credentials. LiteLLM's Python package was compromised in [March 2026](https://www.openwall.com/lists/oss-security/2026/03/24/6), so updates are deliberate |

The AI service reaches the gateway through LangChain's chat model. LangGraph manages the steps that understand a message: ask the model, check that the answer has the right form, and turn an unclear answer into a question. It keeps nothing between messages. The conversation's memory is the `proposal` and `conversation` rows, which Rust reads and sends with each request. Asking the user to confirm, carrying out the action and Undo also belong to Rust, because they change data.

Menus and ingredient suggestions are single requests, so they use LangChain without LangGraph.

The gateway's address is a setting. If LiteLLM uses too much memory or adds little, both languages can call llama.cpp directly.

### Task 1: hold the conversation

```mermaid
flowchart LR
  M[User message] --> R[Local AI chooses<br/>one action]
  R --> C{Allowed and<br/>clear?}
  C -->|no| Q[Ask one short question]
  C -->|yes| K{Changes something<br/>already saved?}
  K -->|yes| F[User confirms] --> X[Rules carry it out]
  K -->|no| X
  X --> P[Updated plan,<br/>reply and Undo]
```

For each message, the model receives the message, the current draft plan, the meal changed last, and the six most recent messages. It returns **one action** from a fixed list, with exact criteria and any free-text wish kept separate. The Rust service checks and carries out the action; the model never changes data itself.

| Action | Example |
| --- | --- |
| Make or restart a plan | "3 days, quick meals, with chicken", or "something warm for a rainy day" |
| Swap a meal | "Change day 2 to fish" |
| Adjust a meal | "Make that one less spicy" |
| Remove or move a meal | "Skip dinner on Friday" |
| Explain | "Why this recipe?" |
| Save the plan, or make a grocery list | "Save it and make my shopping list" (with confirmation) |
| Ask the user | The message could mean more than one thing |
| Out of scope | Anything other than meals and groceries gets a polite fixed reply |

How the example conversation works:

| User says | What the system does |
| --- | --- |
| "3 days, quick meals, with chicken" | Sets 3 days, chicken and 25 minutes or less, shows those criteria, and makes the plan |
| "Change day 2 to fish" | Day 2 has three meals, so it asks which one, unless the user just discussed one. It swaps only that meal and keeps the 25-minute limit |
| "Make that one less spicy" | "That one" is the meal changed last. It finds another quick fish recipe with no spicy tag and no chilli in its ingredients |

**"Less spicy" means a different recipe, not a rewritten one.** Official recipes are never altered by AI. The catalog has no scale of spiciness, and its spicy tag is incomplete: of 146 fish recipes without the tag, 79 list chilli or chilli sauce. The system therefore checks both the tag and the ingredients. In this example, 6 fish recipes of 25 minutes or less pass both checks. The reply says "I chose a fish recipe without chilli". If none matches, it says so and offers alternatives.

Other rules:

- Earlier criteria stay in force until the user changes them, and are always visible as labels that can be removed.
- Replies about recipes, counts and amounts use fixed wording filled with real data. The model does not write facts.
- A message uses one model request. Making a new plan uses a second one to choose the menu. Swaps are chosen by rules, so they stay quick.
- If the local model is unavailable, the tap options and manual swaps still work.
- Chat messages are deleted 24 hours after the last one (proposed). The plan is kept separately.

### Task 2: choose a menu

The model receives up to 40 matching recipes, each with a short number, name, main ingredient, category and time. It returns recipe numbers for each day. It never sees user identity or earlier plans. Repeated, unknown or missing numbers are corrected by the plan checker. Plans wait at most 9.5 seconds for the AI, including any queue and all AI steps of one request. A request that would come too late uses the basic method at once.

### Task 3: suggest ingredient matches

For one line, the model receives the original text, the recipe name, and up to 12 candidate ingredients. The candidates come from the client's mapping for that recipe and from the closest names by spelling. It must return this structure, which llama.cpp enforces:

```json
{
  "type": "measured | unspecified | alternative | heading | tip",
  "candidate": "c3 or none",
  "amount": "1/2",
  "unit": "tsp",
  "preparation": "finely chopped"
}
```

### Automatic checks on ingredient suggestions

- The candidate is one of those offered, or `none`.
- The amount and unit appear in the original text.
- "Heading" and "tip" are not accepted for text that contains an amount.
- Anything else is discarded, and the reviewer sees the line without a suggestion.

Recipe text is treated as data. The model has no tools, no network access and no ability to write to the catalog. The worst result of misleading text is a wrong suggestion that a person can reject.

### Choosing the model

| Candidate | Licence | Size on disk | View |
| --- | --- | ---: | --- |
| Qwen3.5-2B, 4-bit | Apache 2.0 | 1.3 GB | **Try first.** Half the size of the 4B model |
| Qwen3.5-4B, 4-bit | Apache 2.0 | 2.7 GB | Use if the 2B model fails a pass mark. States support for 201 languages |
| Gemma 4 E4B, 4-bit | Apache 2.0 | 5.0 GB | Not planned. Exceeds the memory budget |
| Qwen3.5-9B, 4-bit | Apache 2.0 | 5.7 GB | Not planned. Exceeds the memory budget |

The Qwen and Gemma model cards do not give a result for Indonesian cooking text, so a test must decide.

**Evaluation before use:**

| Item | Plan |
| --- | --- |
| Test sets | 300 ingredient lines; 100 single messages and 50 conversations of 3 to 6 messages, in everyday Indonesian; 100 plan requests. Labelled by one person, checked by another. One third is held back for the final decision |
| Baselines | Rules plus the client's mapping; known-word search; the basic method |
| Pass marks (proposed) | Ingredients: 80% accepted without change. Messages: 90% give the right action and details. Conversations: 80% reach the right plan without the user repeating themselves, and none changes a meal the user did not mean without asking or offering Undo. Menus: 95% need no correction, and reviewers prefer them to the basic method |
| Format | Structured answers must survive the gateway. This is tested first, because LiteLLM's documentation does not clearly cover llama.cpp |
| If a model fails a task | Improve the instructions, try the next local model, then a larger local machine. An external service is not an option |

### Expected running cost

About 280 lines have no single match today. One published test reports about 27 tokens a second for the 4B model on this type of Mac. At an assumed 60 output tokens a line plus reading time, a full run should take **about 20 minutes** (estimate). Later runs cover only new or changed lines.

With the 4B model, a menu request should take **about 5 to 10 seconds** (estimate: up to 1,200 tokens read and 100 written). The 2B model should be faster. A chat change should take about 3 to 6 seconds (estimate). Reading speed on this Mac is unknown, so this is the first thing to measure. The Mac serves one such request at a time; others wait, and receive the basic method after 10 seconds.

## Database design

The full schema is in [schema.sql](../database/schema.sql). It needs no database extensions and passed 21 checks with synthetic data; see the [README](../README.md).

| Group | Tables | Purpose |
| --- | --- | --- |
| Versions | `catalog_version`, `active_catalog` | Publishing or rolling back changes one row |
| Meaning | `concept`, `concept_name` | Ingredients, groups, categories, units and products, with approved names |
| Search and AI | `recipe`, `text_vector` | Narrow table with the recipe card, and vectors stored by text |
| Reading | `recipe_detail`, `recipe_line` | Long text and ingredient lines, read only when needed |
| Review | `line_decision` | Each decision, with who and when. Never overwritten |
| AI cost | `ai_cache`, `ai_call`, `daily_ai_usage` | Reused results, short-lived log, daily totals |
| Planning | `proposal`, `conversation`, `planned_meal` | Draft, last six messages, saved meals |
| Groceries | `grocery_list`, `grocery_item` | A saved copy with sources |
| Sync | `change_inbox`, `sync_state`, `pipeline_run`, `set_aside_row` | Real changes, log position, run results |
| Reports | `daily_measure`, `request_key` | Daily totals without personal data, and protection from repeated requests |

### How the schema keeps processing cheap

| Choice | Why it saves resources |
| --- | --- |
| Search uses one narrow table, 424 KB with indexes | The database reads about 300 KB for a search, so the whole table stays in memory |
| Ingredients, groups and categories are small numbers in one column | No joins to filter recipes |
| A new version adds rows only for changed recipes | 15 changes added 15 rows, not 1,398 |
| The recipe card is prepared once | No text is assembled for each AI request |
| Vectors use 384 numbers at 2 bytes each | 1.4 MB stored, 2.1 MB in memory |
| AI results are stored by the content they came from | The same work is never paid for twice |
| Detailed logs expire; daily totals stay | The database does not grow without limit |

### Retention

| Data | Kept |
| --- | --- |
| Conversations, request keys | 24 hours |
| AI call log, change inbox | 14 days |
| Unsaved proposals, reused AI results | 30 days |
| Recipe versions | 7 days, or while a saved meal or proposal uses them |
| Daily totals, review decisions | Kept |

One daily job deletes expired rows in small batches.

- **Exact amounts:** whole-number numerator and denominator. Ranges have two amounts.
- **Date limit:** each saved meal has a place from 1 to 5, and each place and recipe is unique for that user and date. Two requests at once cannot pass the limit, and no extra lock is needed.
- **Approvals survive imports:** they are stored against the cleaned text, so unchanged wording is not reviewed again.
- **Permissions:** the service cannot change catalog tables. The pipeline cannot read user tables. Neither can write to the client's data.

## Data pipeline (CDC and ETL)

### Read-only rule

**The client's existing data is never changed.** The system reads it, copies what it needs, and works only on its own copy.

| Protection | How |
| --- | --- |
| Files | Opened for reading only, from a folder the pipeline cannot write to |
| Mobile database | A separate account that cannot change recipes or user data, on a replica |
| Code | Only the change reader and the extract step can reach the source. Neither is given a way to write to it |
| Proof | Files: fingerprints are compared before and after each run. Database: the account's permissions are checked at every start, and the sync refuses to run if it could change data |
| Corrections | Stored in this system as separate decisions. The client receives a report and chooses whether to correct the source |

### Sync from the mobile database (CDC)

Change data capture (CDC) reads the mobile database's own change log. It copies recipe changes to the RAG database within minutes, without repeatedly querying the tables. The client's import script shows that the mobile database is MySQL; the client should confirm this.

```mermaid
flowchart LR
  subgraph client[Client side, read only]
    M[(Mobile database<br/>MySQL)] --> RP[(Read replica)]
  end
  RP -->|change log| DZ[Change reader<br/>chosen tables only]
  DZ --> FL{Real content<br/>change?}
  FL -->|no, a page view| SK[Count and skip]
  FL -->|yes| IN[(Change inbox)]
  IN --> ST[Same steps:<br/>validate to publish]
  ST --> RG[(RAG database<br/>recipes, meanings, vectors)]
  RG --> AI[Local AI]
  RP -.->|daily full comparison| ST
```

| Part | Design |
| --- | --- |
| Reader | Part of the Rust pipeline, using the `mysql_async` library (MIT or Apache 2.0). No Java or Kafka is needed |
| What is copied | Recipes, categories, products and their links. Only approved columns. No user tables |
| Filter | Page views are counted but not stored. Other changes are compared by fingerprint |
| Change inbox | Each real change is saved in the same transaction as the log position, so none is lost. Kept for 14 days |
| Batches | Changes are grouped for one minute, then each affected recipe is rebuilt from its latest state |
| Vectors | Recreated only when the recipe's text changed |
| Daily comparison | Compares everything once a day, and repairs and reports any difference |

**The filter is essential.** In the export, `updated_at` equals `last_visited_at` in 1,332 of 1,407 recipes, so viewing a recipe appears to update its row. CDC would report each view as a change. Without the filter, the system would rebuild recipes and vectors all day for nothing.

**Tested on 20 December 2026** with a small throwaway Rust reader and a temporary MySQL 8.0, filled with invented rows:

| Check | Result |
| --- | --- |
| Account with only the rights listed below | Reads the log; its attempt to update a recipe was refused |
| 1,400 new rows, 500 page views, 15 edits, 3 deletions | All counted correctly, and page views separated from edits |
| Restart from the saved position | Received only the one change made since |
| Time and memory | 28 ms and 5 MB |

This proves the library can do the job. It does not test long outages, changed table structures, a lost connection or the client's own server. Step 1b covers those, except the client's server, which needs their access.

**Rules that keep it correct:**

- After a restart, the reader can receive the same change twice. Each change is identified by its position in the log, so a repeat has no effect.
- Changes to one recipe are applied in log order. An older change never replaces a newer one.
- A deleted, unpublished or unverified recipe is removed from use in the next batch. It never waits for AI or review.
- If a batch would remove more than 5% of recipes, it stops until an operator confirms.
- A change in table structure that affects an approved column stops the sync and raises an alert.

**What the client must provide:**

| Need | Why |
| --- | --- |
| A read replica, ideally holding only the recipe tables | Reading the log and the daily comparison add work. On a replica, the mobile app is unaffected |
| Row-based change log with full rows and column names, kept for at least 7 days | Needed to read changes, and to catch up after an outage. MySQL 8.0.14 or later |
| An account that can read the chosen tables and the change log | It needs `SELECT` on the recipe tables, plus MySQL's `REPLICATION SLAVE` and `REPLICATION CLIENT` rights. It has no permission to insert, update or delete |
| Agreement on personal data | MySQL's log permission covers the **whole server**, not single tables. The log may contain user data even though we keep none of it. A replica with only recipe tables avoids this |

If the sync stops for longer than the log is kept, it cannot simply continue. The daily comparison restores the correct state, and CDC starts again from the current position.

**Starting order:** files first, then CDC when the client provides access. Both use the same steps, so nothing is rebuilt. Until then, CDC is tested against a practice MySQL database on this Mac, filled with invented recipes.

### Steps

```mermaid
flowchart TB
  SRC[(Client data<br/>read only)] --> E
  E[1. Extract<br/>copy allowed columns] --> RAW[(Raw copy<br/>never edited)]
  RAW --> V{2. Validate}
  V -->|file is unusable| STOP[Stop and alert.<br/>Users keep the current version]
  V -->|one bad row| QU[(Set aside<br/>with a reason)]
  V -->|good| T[3. Transform<br/>clean, parse, match]
  T --> L[(4. Load<br/>new version, not yet visible)]
  L --> R{5. Reconcile<br/>and check}
  R -->|fails| STOP
  R -->|passes| P[6. Publish<br/>switch in one step]
  P --> U[Users]
  L -.-> AI[Local AI suggests,<br/>people review]
  AI -.->|approved, next version| T
```

| Step | Does | Guarantee |
| --- | --- | --- |
| 1. Extract | Copies only listed files and columns | Personal columns, such as the recipe author, are not copied. The file of saved recipes with user names is not on the list |
| 2. Validate | Checks structure, then each row | Nothing is fixed silently |
| 3. Transform | Cleans text, parses lines, matches ingredients, creates vectors for changed recipes | The same input, rules and model version give the same result |
| 4. Load | Prepares a new version beside the current one, storing only what changed | Users see no partial data |
| 5. Reconcile | Compares totals and key results | Every source row is accounted for |
| 6. Publish | Makes the new version active in one transaction | The previous version can be restored at once |

AI and human review run **beside** the pipeline. A slow model or reviewer never delays a catalog update; unresolved lines show their original text.

### Running it

- **Schedule:** with CDC, every minute when there are changes. The full comparison runs once a day, and on request. If the files have not changed, the run ends early and records "no change".
- **Full comparison:** the source is about 18 MB, so the pipeline reads all of it and compares each recipe with the last version. This finds new, changed and removed recipes without relying on dates. Only changed lines are parsed and matched again, unless the rules change.
- **Safe to repeat:** the same files and rule version do not create a second version.
- **One at a time:** a lock prevents two runs from overlapping.
- **Restart:** a failed run continues from its last completed step, using the same raw copy.
- **Retries:** three attempts for temporary faults, such as a lost connection. Bad data is not retried.

### Data quality rules

| Rule | If it fails |
| --- | --- |
| Expected files and columns exist, and text is readable | Stop |
| Recipe identifiers are present and unique | Stop |
| Eligible recipes have not fallen by more than 5% | Stop until an operator confirms |
| Ingredient text can be read | Set the recipe aside |
| Servings and ingredients are present | Load, mark incomplete (36 recipes today) |
| Cooking time is 5 minutes or more | Load, mark time as unknown (108 today) |
| Two ingredient versions have the same numbers | Load the newer one, add to the report (281 differ today) |
| Category and product links point to an official recipe | Leave out and count |
| Links are not repeated | Keep one and count |

The last two rules matter. **20,618 of 22,982 category links point to recipes outside the official export**, and 51 product links are repeated. The links outside the export are expected, so they are counted and watched for sudden change, not treated as faults.

### Reconciliation

Each run must balance: `rows read = loaded + set aside + left out, by reason`. The current export gives fixed results to test against: 1,407 recipes read, 1,405 eligible, 15,365 ingredient lines.

### Pipeline monitoring

Each run writes its result to the database. The service publishes these figures to Prometheus, so short runs are never missed.

| Dashboard panel | Question it answers |
| --- | --- |
| Sync | How far behind the mobile database are we, how many changes arrived, and how many were only page views? |
| Catalog status | Which version is live, how old is it, and did the last run pass? |
| Run history | How long did each step take, and where did a run stop? |
| Row balance | How many rows were read, loaded, set aside and left out, and why? |
| Changes | How many recipes are new, changed or removed? |
| Data quality | Which rules are failing, and is it getting better? |
| Recipe knowledge | How many recipes lack a vector, and which words did users type that the catalog does not know? |
| Ingredient matching | How many lines were matched by rule, mapping or person, and how many are waiting? |

| Alert | Condition | First action |
| --- | --- | --- |
| Source changed during a run | Fingerprints differ | Check who updated the source, then run again |
| Sync behind | More than 10 minutes behind for 5 minutes | Check the change reader, then the replica |
| Sync at risk | Stopped for more than 2 days, while the log is kept for 7 | Restore it before the log expires |
| Daily comparison found differences | Any recipe differs after the sync caught up | Find the missed change; the comparison has already repaired it |
| Pipeline failed | Any stopped run | Read the failed step and rule in the run report |
| No successful run | None for 26 hours | Check the schedule and source access |
| Unusual change | Eligible recipes, set-aside rows or left-out links move more than 5% | Compare with the previous version before publishing |
| Vectors missing | More than 1% of live recipes have none | Check the embedding model, then run the pipeline again |
| Review waiting | Unreviewed lines older than 7 days | Contact the catalog reviewer |

Logs record the run, step, rule and recipe identifier. They do not contain full rows. Every run also produces a short readable report for the catalog team.

### Keeping it maintainable

| Practice | Effect |
| --- | --- |
| One module per step, with a defined input and output | A step can be changed or tested alone |
| One written contract per source file: columns, types, format | Format differences stay in one place. The current files already need different rules for special characters |
| Quality rules, units and aliases held as data, not scattered in code | Changes are small and easy to review |
| Cleaning rules have a version number | Any result can be traced to the files and rules that made it |
| Small invented test files for every known problem | A fixed problem stays fixed |

```text
contracts/
  sources/          one file per source: columns, types, format
  ai/               request and answer formats shared by Rust and Python
app/                Rust
  Cargo.toml        one project, two programs
  src/
    bin/
      service.rs    starts the API
      pipeline.rs   starts a run or the change reader
    rules/          units, exact amounts, line parser, plan checker (used by both)
    pipeline/
      extract.rs    the only code that reads source files or tables
      changes.rs    receives, orders and filters CDC changes
      validate.rs
      transform.rs  clean, parse, match
      load.rs
      reconcile.rs
      publish.rs
      run.rs        order of steps, lock, restart, run record
ai/                 Python
  pyproject.toml, uv.lock
  service.py        the three internal endpoints
  conversation.py   LangGraph steps
  prompts/          instructions for each task, with version numbers
  evaluation/       test sets and scoring
```

In the pipeline, Rust reads, cleans and parses the text. PostgreSQL compares totals and switches versions, because SQL does that work simply and close to the data.

### Retention

Change inbox entries are kept for 14 days. Raw copies of the last five changed exports are kept, plus any used by a live or restorable version. They stay on this machine and outside version control.

## Quality attributes and measurable targets

All targets are proposed. Only the figures marked as measured have been tested, and with synthetic data.

| Attribute | Target | How it is met | How it is checked |
| --- | --- | --- | --- |
| Correct plans | 100% meet every criterion | One filter, used for both counts and selection | Generated tests against an independent check |
| Correct groceries | 0 errors in 300 sampled lines | Exact fractions, approved identities | Two reviewers |
| Nothing lost | 0 unaccounted lines | Every line has a type and result | Test across all ready recipes |
| Match count speed | 95% within 0.5 s, 20 users | Small catalog, indexed | Load test |
| AI plan speed | 95% within 10 s, 20 users, including the basic method | Short list, queue, time limit | Load test |
| Chat change speed | 95% within 8 s, 5 people chatting | One model request per message | Load test |
| Vector ranking speed | 95% within 0.3 s, including the user's wish | Small model, small catalog | Load test |
| Local only | 0 AI requests outside the machine | No internet route | Run all AI tasks with the network blocked |
| List speed, 21 recipes | 95% within 1 s, 20 users | Structured data, no AI | Load test |
| Memory, everything with AI running | 4 GB or less | [Resource budget](#resource-budget) and a limit for each part | Measured under load |
| Memory, no AI use for 10 minutes | About 1 GB | Chat model unloads | Measured when idle |
| AI text for a 3-day plan | 1,500 tokens or less, including instructions | Recipe cards, short list | AI call log |
| Sync delay | 95% of real changes live within 5 minutes | Change log, one-minute batches | Change a practice recipe and time it |
| Sync accuracy | 0 differences after catching up | Daily full comparison | Comparison report |
| Recovery | Restored within 30 minutes, at most 24 hours of data lost | Daily backup | Restore exercise |

## Technology selection

| Need | Choice | Why | Main alternative |
| --- | --- | --- | --- |
| Change capture | `mysql_async` in Rust | Part of the pipeline program; suits one small source; [tested](#sync-from-the-mobile-database-cdc) | Debezium: more established and more features, but a separate Java service. Use it if several systems need the changes |
| Data pipeline | Rust, PostgreSQL and the system scheduler | One small job with six shared steps. One file to install and little memory | DuckDB: good for analysing large files, but this source is 18 MB and the hard part is parsing text. Airflow or Dagster: useful with many pipelines, too heavy for one |
| Main service and rules | Rust with Tokio, Axum and SQLx | Same tools as `market-data`, low memory, and one set of rules shared with the pipeline. `num-rational` gives exact fractions | Python for everything: one language, but heavier, and harder to set up in past experience |
| Storage | PostgreSQL 18, standard image | Transactions, recipes and vectors in one place, in 29 MB of memory (measured) | SQLite: simpler, but weaker for simultaneous edits and later growth |
| Page | TypeScript and Vite | Same approach as `market-data` | A mobile app, once the platform is known |
| Model server | llama.cpp | Uses the Mac GPU, enforces JSON structure, and has health and metrics endpoints | Ollama: easier setup, less direct control. MLX: fast on Macs, less portable |
| Vector storage | PostgreSQL column, ranked in the service | Under 0.1 ms for all recipes (measured), with nothing extra to run | pgvector: add it at about 50,000 recipes, or when measurement shows a need. Qdrant or Milvus: for millions |
| Model gateway | LiteLLM, as a ready-made container | One address for local models, keys, limits and usage logs; suits a homelab shared by several projects | Calling llama.cpp directly: fewer parts and less memory, and the fallback choice if the gateway adds little |
| AI service | Python 3.13 with FastAPI, LangChain and LangGraph, managed by `uv` | Ready-made steps and structured answers, quick to improve, and evaluated with the same code that runs | Rust for everything: one less program and about 136 MB less memory, but the AI steps and evaluation tools would be our own code |
| Monitoring | The existing Prometheus and Grafana | Already running in this workspace, so no second copy | A custom status page |

Exact versions are fixed when building starts. This Mac has Rust 1.89, and the newest SQLx (0.9) needs 1.94, so start with SQLx 0.8 as `market-data` does, or update Rust first. Python versions come from the lock file. The page tools need a newer Node.js than version 16, which is the default on this Mac.

## Alternative approaches

| Approach | Benefit | Why not chosen |
| --- | --- | --- |
| AI chooses from the whole catalog, unchecked | Simplest use of AI | May break rules or invent recipes |
| Rules choose, AI only prepares data | Fastest, lightest | Does not match the specification, which gives AI a part in recommendations |
| Vector search alone | Simple, flexible | Similar is not the same as suitable: it could return a 40-minute recipe for a 25-minute request |
| Training a model on the recipes | No search step | Outdated after each change, can invent recipes, and cannot show its source |
| AI reads every ingredient for each list | No preparation step | The same line could give different answers on different days. Adopted only for lines not yet approved, with answers cached by line |
| External AI service, alone or as a fallback | Best language quality, low token price | Not allowed by BR-03.1 |
| Rules only, no AI | Simplest | Not allowed by BR-03.1. Used only as a short-term reduced mode |

## Architecture decisions and tradeoffs

| # | Decision | Reason | Accepted cost | Revisit when |
| --- | --- | --- | --- | --- |
| 1 | Rules find matching recipes; local AI chooses among them | Meets the specification, and criteria hold every time | Plans take seconds, not milliseconds | Tests show the AI's menus are no better |
| 2 | Ingredients are resolved before use | Accuracy, speed, no cost per request | Needs a review process | Recipes change many times a day |
| 3 | AI suggests and people approve | A wrong ingredient harms trust | Review effort | A year of data shows a class of suggestions is always right |
| 4 | Several amounts instead of guessed conversions | No invented totals | Slightly longer rows | The client approves conversions |
| 5 | Never loosen criteria automatically | Users must know when choices are limited | One more tap | Never, it is a business rule |
| 6 | One main service, with AI as the only separate one | One team and one machine. AI needs other tools and must be able to fail alone | One internal connection to maintain | Other parts need separate teams or scaling |
| 7 | Grocery lists are saved copies | A list must not change in the shop | Refresh logic | Not expected |
| 8 | Local models only, behind LiteLLM | Client requirement; models can change freely | One more part to run and update | The gateway adds little in practice |
| 9 | Conversation with a fixed list of actions, not a free-acting AI agent | Predictable, testable, and suits a small local model | Cannot do things outside the list | Tests show users need more |
| 10 | Read-only copy, kept in step by CDC and checked by a daily full comparison | Changes arrive in minutes; the comparison catches anything missed | A change reader to run, and access to arrange with the client | The client cannot give log access: use an hourly comparison instead |
| 11 | Exact filter first, then vector ranking, then AI choice | Understands wishes without breaking criteria | A second small model to run | Tests show no gain over word search |
| 12 | Smallest parts first: 2B model, small embedding model, no pgvector, no Debezium | Shares one 16 GB machine with other projects | Small models may need more tuning | A part fails its quality or speed target |
| 13 | Rust for data, rules and the API; Python for AI only | Each language does what it is best at. Most of the system stays light, and AI work stays quick to change | Two toolchains, and shared formats to keep in step | The AI service stays so simple that it could move into Rust, or the owning team does not know Rust |

## Security design

| Asset or boundary | Risk | Control |
| --- | --- | --- |
| Users' plans and lists | One user reads another's | Every query is limited to the signed-in user. Others' records return "not found" |
| Identity | Pretending to be another user | Demonstration: test users on this Mac only. Integration: verify the client platform's signed token |
| Review and operation | Unauthorised catalog changes | Separate private port, reviewer role, decision history |
| Client's existing data | Changed or deleted by mistake | Read-only access, one extract module, fingerprint check on every run |
| Catalog and typed text | Script or misleading instructions | Remove markup, show as text only, limited AI tasks, every answer checked |
| Model gateway | Sends data to an outside model, or a tampered update | Local models only, no internet route, no cloud credentials, pinned version |
| AI service | Misleading text or a tampered package changes data | No database access, no internet route, no user identity, locked package versions. LangSmith, LangChain's online logging, stays switched off. Rust checks every answer |
| Model file | Tampered download | Official source, recorded fingerprint checked at start |
| Network | Data leaves the Mac | Service, model and database listen on this machine only |
| Notes and chat | Personal details kept or logged | Never logged or used as metrics. Chat is deleted after 24 hours and visible only to its user |

Personal data is limited to a user identifier, plans, lists, notes and short-lived chat messages. People may mention health details in chat, so messages never leave the machine. Names, saved recipes and health profiles are not collected. "Daily nutritional needs" would require health-related data and needs its own privacy review. Deleting a user deletes their plans and lists.

Sharing sends text through the user's own app. There are no public links, so nothing needs to be revoked.

## Scalability and performance

**The local model is the first limit.** This Mac handles one AI request at a time, and chatting creates several per plan. Everything else is light. A demonstration works if few people ask at the same moment; production needs a local server with a suitable GPU, sized from these measurements.

| Growth | Response |
| --- | --- |
| More users | Run more copies of the service. It holds no user state in memory |
| 10 times more recipes | Same design; add indexes shown to help by measurement |
| Frequent catalog changes | CDC processes only the recipes that changed |
| Several systems need recipe changes | Replace the change reader with Debezium and Kafka |
| More AI requests | Add local model servers behind the gateway |
| Production | Move the service and the model to client-controlled servers |

Stop other projects' containers during demonstrations and pipeline runs. This Mac was already using 3.3 GB of swap when checked.

## Reliability and fault tolerance

| Failure | What happens |
| --- | --- |
| AI service, local model or gateway fails | Plans use the basic method and say so, chat falls back to the tap options, and the operator is alerted |
| Too many AI requests | They wait only if their turn can come in time. The others use the basic method at once |
| Pipeline stops halfway | It continues from the last completed step. Users keep the current version |
| AI suggestions stop halfway | They continue from the last completed line |
| Bad source data | The run stops before publishing, or the previous version is restored |
| The change reader stops | It continues from the last confirmed position. Users keep the current version |
| Sync stops for longer than the log is kept | The full comparison repairs the data, and CDC starts from the current position |
| Source unavailable | Users keep the current version. The dashboard shows its age |
| Database unavailable | Clear message. No partial save, and retries are safe |
| Same request sent twice | One result, through the idempotency key |
| Recipe withdrawn after planning | The meal stays, marked unavailable, with a swap offered |
| Review falls behind | Original text is shown. An alert appears |

## Observability

| Question | Measure |
| --- | --- |
| Are people finishing? | Plans started, proposed, saved; saved plans that lead to lists; time to save |
| Are choices too limited? | Requests with too few matches, by criterion; alternatives accepted |
| Are lists right? | Problems reported per 1,000 items; unresolved lines shown |
| Is AI useful? | Plans chosen by AI or the basic method; corrections by the plan checker; recipes users swap; ingredient suggestions accepted |
| Does the AI find the right recipes? | Wishes with no close match, swaps after a wish, unknown words |
| Does chat help? | Messages per saved plan, clarifying questions, undo, abandoned conversations |
| Is local AI keeping up? | Queue, response time, tokens, failures, by task |
| Is the service healthy? | Requests, errors, response time, database connections, memory |
| What does it cost? | AI run hours, review hours, outside AI charges (expected to be zero) |

Separate Grafana dashboards cover business results, service health and the [data pipeline](#pipeline-monitoring). Logs are structured and carry a request identifier.

### Logs

Every step writes one line with an event name and its fields. Lines are readable text by default and JSON with `LOG_FORMAT=json`, for a log collector. Times are UTC in every part. The lines hold names, ids, counts, times and results, never what a user wrote: messages, wishes and list names stay out, and an acceptance test and an AI service test check it with a secret word.

| Part | Events |
| --- | --- |
| Main service | `http` (route pattern, status, time, request id); `plan.made` (days, meals, matching recipes, AI or basic method, wish met); `chat.answered` (action, changed, needs confirmation, AI available); `ai.call` (task, model and instructions, result, time, tokens); `ai.unavailable` (task, reason); `meals.saved`; `groceries.made`; `catalog.loaded`; `request.failed` |
| Pipeline | `pipeline.started`; `pipeline.finished` (rows read, loaded, set aside, left out, report); `pipeline.vectors`; `sync.*` for the change log |
| AI service | `ai.answered` (task, model and instructions, action, time, tokens); `ai.rules` (action, names of fields the rules changed); `ai.ask_user` (why the user is asked); `ai.bad_answer`, `ai.unavailable` |
| Models (llama.cpp) | Each request and its timing, at info level. Prompts are not written at this level; this was checked with a marked message |

Lines logged while a request runs carry its request id, so one plan can be followed from the request through the AI calls to the answer. `RUST_LOG=debug` adds health checks and page files. The start scripts put the part's name in front of each line and keep the lines of the last start in `logs/`.

| Alert | Condition | First action |
| --- | --- | --- |
| Service failing | More than 2% errors for 10 minutes | Check the database, then the last release |
| Slow match counts | 95th percentile above 0.5 s for 15 minutes | Check database load |
| Local AI failing | More than 10% of plans use the basic method for 10 minutes | Check memory, the model server, the gateway, then the AI service |
| Backup missing | None for 26 hours | Run and verify a backup |
| Correction spike | Reports at 3 times the weekly normal | Check the latest catalog version, roll back if needed |

## DevOps and deployment architecture

- One command starts the main service, AI service, gateway, database and page with Docker Compose. The model server starts directly on the Mac. The pipeline runs daily, and one command runs it on request.
- Deployment files follow the existing pattern in `deployments-experiments`, with separate ports, volumes and database so that `market-data` is unaffected.
- Monitoring adds this service to the existing Prometheus and Grafana rather than starting a second copy.
- Settings come from environment values. Secrets stay outside version control.

## CI/CD, configuration, and release strategy

1. Each change runs formatting, lint and type checks for both languages, unit and database tests, page tests, and dependency checks.
2. CI uses the [synthetic data](../README.md), which has known correct answers. Client recipes and names never enter the repository. The two existing test scripts, `generate.py` and `check.py`, stay in Python.
3. A release is two container images, one for each language, with the same version number. Rolling back means starting the previous pair.
4. Database changes stay compatible with the previous release.
5. Catalog, rules and model versions are recorded separately, because each can be rolled back on its own.

## Backup, recovery, and operational ownership

| Item | Plan |
| --- | --- |
| User data and review decisions | Daily backup, kept 14 days, copied to another disk |
| Catalog | Rebuilt from the raw copies and review decisions |
| Model | Downloaded again and checked against its fingerprint |
| Restore exercise | Before the demonstration, then every three months |

| Responsibility | Owner |
| --- | --- |
| Catalog corrections and approvals | Client catalog team (person to be named) |
| Service, backups and alerts | Engineering |
| Nutrition, unit and wording decisions | Client product owner |

## Testing strategy

| Level | What it proves |
| --- | --- |
| Rule tests | Scaling, fractions, unit groups, ranges, parsing of real text patterns using invented examples |
| Generated tests | For random catalogs and criteria: no repeats, every criterion met, no line lost, scaling up then down returns the original |
| CDC tests | Edits, page views, deletes, repeated and late changes, a long outage, a changed table, and a check that the source is never written to |
| Recipe knowledge tests | Synonyms, groups, everyday wishes against word search, missing vectors |
| Pipeline tests | Read-only protection, repeated runs, removed recipes, duplicates, changed columns, a failure at every step, and restart |
| Shared format tests | Rust and Python accept the same valid examples and refuse the same invalid ones |
| Database tests | Date limits with simultaneous requests, permissions, catalog switching |
| Catalog test, run locally only | Every ready recipe at 1, 4 and 10 servings accounts for every line |
| AI evaluation | Results for all three tasks, for each model, instruction or gateway change |
| Browser tests | The acceptance criteria that users can see, keyboard use, phone size |
| Load test | 20 users planning and building lists at once |
| Failure tests | Outside network blocked, model stopped, model slow, invalid AI answers, database stopped, bad source data, repeated request |

Results are published as a readable test report, as in `market-data`.

## Cost estimation

| Item | Estimate |
| --- | --- |
| Software licences | $0. All choices are open source |
| External AI charges | $0 |
| Local AI | The machine, electricity and upkeep. Measured during the demonstration, as cost per completed plan |
| First review | About 260 distinct lines at 30 seconds each, so 2 to 3 hours, plus the labelled sample |
| Ongoing | Mostly people: review of new recipes, updates and backups |
| External AI, for comparison | About $55 for 100,000 plans with a low-cost model |

Local AI is a requirement, so this comparison measures the saving and does not reopen the choice. On token price alone the saving is small. The total needs the client's volume, hosting and staff rates.

## Implementation plan

Each step can be demonstrated on its own.

| Step | Delivers | Done when |
| --- | --- | --- |
| 0. Local AI check | Model, gateway and a first Python AI service running on this Mac, structured answers, measured speed and memory | All three tasks and the example conversation return valid answers with the outside network blocked |
| 1. Data pipeline | Read-only ETL, rules, mapping, first semantic catalog, versions, run report and pipeline dashboard | Acceptance 21 to 25 pass; every line of every ready recipe has a result; the first 300-line sample is checked |
| 1b. CDC | Change reader with a practice MySQL database, then the client's replica when available | Acceptance 30 to 33 pass on the practice database |
| 2. Grocery | Scaling, combining, lists, sharing | Acceptance 7 to 11 pass |
| 3. Planner | Criteria, counts, alternatives, meals, vector ranking, local AI menu | Acceptance 1 to 6, 12, 14, 15 and 26 to 29 pass |
| 4. Conversation and page | Chat with LangGraph, plan, calendar and grocery views | Acceptance 16 to 20 pass, and a new user goes from first message to list without help |
| 5. Ingredient review | Local AI suggestions, review page, full AI evaluation | Acceptance 13 passes, and a local model is chosen for each task |
| 6. Operation | Dashboards, alerts, backup, load test | Targets measured and a restore completed |

The local AI check comes first because it is mandatory and unproven on this Mac. The catalog follows because everything users see depends on it.

### Differences in the build

| Design | Built | Why |
| --- | --- | --- |
| Review endpoints under `/admin/v1`, publish and roll back through the API | `/review/v1`; rollback is a `pipeline` command | The service account cannot change the catalog |
| `/health/live`, `/health/ready`, `/metrics` | One `/health`, and a status section on the review page | Metrics belong to step 6 |
| Filter in SQL | Filter in memory, over the active version | One filter for counts, choices and swaps. The catalog is small |
| Vectors ready before publishing | Publish first, then add vectors | Withdrawn recipes never wait for the AI |
| `alreadyThere` in the save answer | Recipes already on the date are kept once, without a separate list | The page does not need it |
| `INVALID_INPUT` | `INVALID`, with `DATE_PAST` and `UNKNOWN_CHOICE` for their own cases | The page can explain each one |
| Not decided | Meals cannot be added to past dates | To be confirmed by the client |
| The model fills in one form with every field | It is offered only the fields of each action; rules read numbers and approved words from the message | With the full form, the 2B model invented details in nearly every answer |
| Recent messages go to the model | Only a short answer ("the first one") is joined to the request before it | Shorter, and nothing from earlier messages leaks in |
| One chat model for every task | Ingredient suggestions use Qwen3.5-4B, started by `scripts/suggest.sh` only for that work | 22 of 24 right instead of 16. Both models at once would pass the 4 GB budget |
| LiteLLM between the services and the models | Both call llama.cpp directly | Fewer parts and less memory, as the design allows |
| Chat model limit of 2 GB | About 2.5 GB including its file | A smaller cache slowed each message from 1 to 4 seconds |
| Client's question wording and "please wait" message | Own plain wording | The approved wording is not in the project |

Measurements with the real models are in the [README](../README.md#results-with-the-real-models). Acceptance criteria that need real recipes, reviewers or a load test remain open.

### Open risks

| Risk | Needed |
| --- | --- |
| Mapping matches have not been checked for correctness | The labelled sample in step 1. If errors exceed 1%, mapping matches also go to review |
| Nutrition basis unknown | Client confirmation |
| No reviewer named | Client decision |
| Neither chat model reached 90% on new messages: 2B had 82%, 4B had 88% and is more than twice as slow. Better rules brought 2B to 91% on one of those sets, which is not new any more | Use 2B for chat and 4B for ingredient suggestions. Decide again with a checked set of 100 real messages |
| Access to the mobile database's change log is not agreed | Client decision; files work until then |
| This Mac cannot serve many AI requests | A production server sized from step 0 |
| Production hosting and user numbers unknown | Decisions before production design |

## Sources

- [llama.cpp server documentation](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md): structured output, health and metrics
- [Qwen3.5-2B 4-bit files](https://huggingface.co/unsloth/Qwen3.5-2B-GGUF), [Qwen3.5-4B](https://huggingface.co/Qwen/Qwen3.5-4B), [4-bit files](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF) and [Gemma 4 E4B](https://huggingface.co/google/gemma-4-E4B-it)
- [Qwen3.5-4B speed on an M4 with 16 GB](https://modelfit.io/r/d5nx2qmufz/): one third-party result, to be measured again here
- [LiteLLM structured output](https://docs.litellm.ai/docs/completion/json_mode)
- [Qwen3-Embedding-0.6B](https://huggingface.co/Qwen/Qwen3-Embedding-0.6B), [multilingual-e5-small](https://huggingface.co/intfloat/multilingual-e5-small) and [pgvector](https://github.com/pgvector/pgvector)
- [mysql_async](https://github.com/blackbeam/mysql_async), and the alternative [Debezium MySQL connector](https://debezium.io/documentation/reference/stable/connectors/mysql.html)
- [Claude API pricing](https://platform.claude.com/docs/en/about-claude/pricing): price benchmark, checked 2026-12-20

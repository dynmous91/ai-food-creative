# Meal Planning and Grocery Preparation: System Analysis

| | |
| --- | --- |
| Status | Draft for business review |
| Date | 2026-12-20 |
| Input | [REQUIREMENTS.md](../REQUIREMENTS.md) |
| Companion | [DESIGN.md](DESIGN.md) |
| Evidence | Client feature specifications (30 September and 8 October 2026), shopping list formula, duplication clarification (12 and 14 October), ingredient mapping, and a catalog export last updated 2 October 2026. All were read without changes. |

## Summary

The product is feasible on the agreed machine (Mac M4, 16 GB). The difficult part is the catalog data, not the AI. Checking the real catalog of 1,405 official recipes changed the problem in five ways:

1. **Many choices users are offered cannot fill a plan.** "Cream Soup" is a headline option in the client's question flow, and the catalog has 4 such recipes. Of 195 pairings of one main ingredient with one category, 25 can fill a 7-day plan and 44 match nothing. Handling a shortage well is a main feature, not an error case.
2. **Nutrition numbers cannot support calorie totals or daily needs yet.** It is unclear whether the values are per serving or per recipe. Three curated tags (high protein, high fibre, low fat) look usable, with 50 recipes each.
3. **Grocery lists are mostly a rules problem.** Simple rules plus the client's own ingredient mapping match about 98% of 15,365 ingredient lines to an ingredient. A few hundred lines need AI suggestions or a person.
4. **Not every ingredient can be added up.** In simulated lists of nine recipes, 93% contained at least one ingredient measured in units that do not convert, such as carrots in grams and in pieces.
5. **Local AI is mandatory, and its savings still need proving.** It removes external AI charges and dependence on a supplier. A low-cost external model would cost only about $55 for 100,000 plans, so total cost must include the machine and upkeep.

**Recommendation:** run every AI task on a local model. It lets users build and change a plan by chatting, chooses a varied menu from recipes that already meet the criteria, and suggests ingredient matches. A semantic catalog and local vector search give it the right recipes to work from. Fixed rules enforce the criteria and calculate every amount. Seven decisions are needed from the client; they are listed in the [conclusion](#conclusion).

## Background

The client runs an official recipe catalog and wants to help people move from "what shall I cook?" to "what must I buy?". The requirements describe two linked stages: a meal plan for 1, 3 or 7 days, and a grocery list built from chosen recipes.

This is analysed as a new, standalone system. An earlier prototype exists and was deliberately not reviewed.

## Problem statement

People need a plan that fits their ingredients, tastes and time, and a grocery list they can trust in a shop. Two failures would damage trust most:

- **A plan that quietly ignores what the user asked for** because too few recipes matched.
- **A grocery list that is confidently wrong**: an ingredient missing, doubled, or added up across units that do not match.

In both cases, saying "only 4 recipes match" or "check this line" is better than hiding the problem.

## Business objectives

| Requirement | What it means for the system |
| --- | --- |
| BP-01, BR-01: suitable plans | Strict criteria, variety, and an honest answer when recipes run short |
| BP-02, BR-02: accurate groceries | Exact scaling, safe combining, and every amount traceable to its recipe |
| BP-03, BR-03: control and value | Measured usage, outcomes and corrections, with little personal data |
| BR-03.1: local AI | **Mandatory.** Every AI task runs on a local model, with no external AI service. Savings are judged on total cost |

## Stakeholders and user personas

| Persona | Question they bring | What they need |
| --- | --- | --- |
| Meal planner | "What can I cook this week with chicken?" | Few questions, suitable recipes, easy changes |
| Shopper | "What do I still need, and how much?" | A clear list by category, tick-off, notes, sharing |
| Catalog team | "Which recipes have problems?" | A review queue with the original text beside each suggestion |
| Management | "Is this helping, and what does it cost?" | Completion, shortages, corrections, cost |
| Operator | "Is it working, and can I undo a bad import?" | Health, alerts, catalog rollback |

These roles come from the requirements and still need confirmation.

## Current system analysis

Figures describe one catalog export. Matching uses simple text rules, so treat ingredient and unit results as close estimates. Simulated lists used 2,000 random selections for each size.

### Finding 1: the official catalog is clear, with some incomplete recipes

| Check | Recipes |
| --- | ---: |
| In the export | 1,407 |
| Officially verified, published and not deleted | **1,405** |
| No serving size (recorded as 0) | 34 |
| Cooking time missing (0) | 102 |
| Cooking time implausible (1 to 4 minutes) | 6 |
| No readable ingredients | 2 |
| Has a serving size and ingredients, so can be used for groceries | **1,369** |

Some serving sizes also look wrong: 11 recipes state more than 20 servings, up to 400.

**630 recipes hold two versions of their ingredients**, an older and a newer field. In 281 of them the numbers differ. In one example, the newer version no longer lists the egg. The catalog team must confirm which version is correct.

### Finding 2: the offered choices often cannot fill a plan

A 1, 3 or 7-day plan needs 3, 9 or 21 different recipes. With one main ingredient and one category selected:

| Criteria | Can fill 1 day | Can fill 3 days | Can fill 7 days | No match |
| --- | ---: | ---: | ---: | ---: |
| 5 ingredients × 5 headline categories (25) | 7 | 3 | 1 | 7 |
| 5 ingredients × all 39 categories (195) | 96 | 52 | 25 | 44 |
| The same, plus 25 minutes or less (195) | 30 | 4 | 0 | 118 |
| The same, plus one nutrition tag (585) | 15 | 2 | 0 | 500 |

Choosing several ingredients or categories improves these results. Even so, shortages will be common.

| Headline category | Official recipes |
| --- | ---: |
| Cooked vegetables | 164 |
| Sweet | 32 |
| Sweet snacks | 28 |
| Cold desserts | 18 |
| Cream soup | 4 |

**Searching the recipe text is not a safe alternative.** "Chicken" (*ayam*) appears in 628 recipes but is an actual ingredient in about 378. The rest mostly mention chicken-flavoured seasoning, stock or eggs.

### Finding 3: the duration choices leave gaps

| Choice in the specification | Recipes |
| --- | ---: |
| 15 minutes or less | 91 |
| 25 minutes or less | 240 |
| 45 minutes or less | 1,177 |
| More than 60 minutes | 13 |

107 recipes take 46 to 60 minutes, and 93 of those take exactly 60. None of the four choices finds them. Changing the last choice to "60 minutes or more" raises it from 13 recipes to 106.

### Finding 4: nutrition values have no reliable basis

| Serving size | Median energy recorded (kcal) |
| --- | ---: |
| 1 to 2 | 841 |
| 3 to 4 | 874 |
| 7 to 12 | 901 |

Whole-recipe values should rise with the number of servings. They do not (correlation 0.01). Per-serving values should not include a median of 148 g of protein, which is what recipes tagged "high protein" record. The likely explanation is a mixture of both.

In addition, 40 recipes have no energy value, and in 364 of the other 1,365 the energy differs by more than 20% from what their protein, fat and carbohydrate imply.

The specification asks for total calories per person per day. Publishing that now would give users wrong health information. The three curated tags point in the right direction (low-fat recipes have a median of 13 g of fat against 47 g overall), so they can be used as labels.

### Finding 5: most ingredient text can be understood without AI

| How a line is matched to an ingredient | Lines | Share |
| --- | ---: | ---: |
| Rules and the client's list of 829 ingredients | 12,597 | 82.0% |
| Plus one clear match in the client's recipe mapping | 2,257 | 14.7% |
| Recognised as a heading, not an ingredient | 231 | 1.5% |
| Several possible matches | 57 | 0.4% |
| Nothing found | 223 | 1.5% |
| **Total** | **15,365** | **100%** |

The client's mapping sheet is a valuable asset. It covers 1,382 of the 1,405 official recipes, and 98.8% of its names appear in the recipe's own text. Where rules and mapping both give an answer, they agree 97.4% of the time.

Two limits apply. These figures show that a match was found, not that it is correct, so a labelled sample is still required. Also, about 21% of the mapping's names are not in the list of 829, so names need aligning.

About 11% of lines have no leading amount. Some say "to taste", some put the amount after the name, and some are cooking tips written among the ingredients.

### Finding 6: combining ingredients needs care

| Recipes in the list | Distinct ingredients | Shared by recipes | Shared, but units do not convert | Lists with at least one such case |
| ---: | ---: | ---: | ---: | ---: |
| 3 | 22 | 3 | 0.4 | 30% |
| 9 | 53 | 12 | 2.9 | 93% |
| 21 | 99 | 30 | 9.5 | 100% |

Carrots appear by weight in 143 lines and by piece in 66. Converting needs an average weight per carrot, which the client has not supplied. The safe result is one row that shows both: "Carrot: 300 g + 2 pieces".

### Finding 7: links to client products are incomplete

1,345 official recipes name a client product in their ingredients, but only 1,180 have a product link. 200 name one without a link, and 35 have a link without naming one. A filter that relies on links alone misses suitable recipes.

### Finding 8: the source files add to, and conflict with, the requirements

The requirements say the source files could not be found. They are available and were checked. The core rules match. These points differ:

| Topic | Source | Effect |
| --- | --- | --- |
| Chat | A fixed series of questions with options to tap | Extended here with free conversation; the tap options stay |
| Role of AI | AI searches for recipes that meet the criteria, and grocery lists are generated with AI | The local model takes part in both; rules check its work |
| AI usage | AI usage is logged for management | Missing from the requirements; included here |
| Repeated requests | The same criteria must not produce exactly the same recipes | Missing from the requirements; included here |
| Past dates | The 8 October specification blocks adding to past dates. The 12 October note says its duplicate rule is not a general ban | Conflict; confirm |
| Saving a duplicate | Adding by hand is refused. Saving a generated plan treats it as one | Both included here |
| Existing schedule | Duplicates must be checked against both the user's meal plan and their schedule | Matters when integrating |
| Stock and pack sizes | The formula sheet defines both, but the sample has no stock or pack data | Stays undecided, as the requirements say |
| Daily reminder and calendar sync | Reminder at 08:00 the day before; calendar permission | Not in the requirements; treated as out of scope |
| Membership limits | Described as "on discussion" | Open |

### Finding 9: the spicy tag is incomplete

Of 146 fish recipes without a spicy tag, 79 list chilli or chilli sauce. Across the catalog, 464 untagged recipes do. A request such as "less spicy" must therefore check ingredients as well as tags. Some of these recipes use little chilli or offer it as an accompaniment, so this check is cautious.

### Finding 10: the source files need a controlled import

20,618 of 22,982 category links point to recipes outside the official export, and 51 product links are repeated. The files also follow different rules for special characters, and 10 recipes store their ingredients in an unusual format. A one-off script would hide such problems. A repeatable, monitored process is needed.

### Finding 11: users and the catalog use different words

| Word a user might type | Recipe descriptions containing it |
| --- | ---: |
| Warm (*hangat*) | 411 |
| Rain (*hujan*) | 8 |
| Party (*pesta*) | 2 |
| Pre-dawn meal (*sahur*) | 2 |

Searching for "rain" finds 8 recipes, although hundreds describe warm dishes. Spelling also varies, as with *sereh* and *serai* for lemongrass. Agreed synonyms solve the second problem; searching by meaning can solve the first. It needs testing on Indonesian requests before it is relied on.

### Finding 12: the source's update date cannot be trusted

In 1,332 of 1,407 recipes, `updated_at` is identical to `last_visited_at`, so viewing a recipe appears to update its row. The date marks 894 recipes as changed in the last 24 hours of the export. Real edits must be found by comparing content, including when changes arrive through CDC.

## Functional requirements

| ID | Requirement | Source |
| --- | --- | --- |
| F1 | Use only recipes that are officially verified, published and not deleted | BR-01 |
| F2 | Ask for days (1, 3, 7), ingredients and categories. Offer nutrition, product and duration as optional | BR-01 |
| F3 | Propose three recipes a day without repeats while enough recipes match | BR-01 |
| F4 | Show how many recipes match. When too few do, offer specific changes with the number each would add | BR-01, finding 2 |
| F5 | Never loosen a criterion without the user's agreement | BR-01 |
| F6 | Allow at most five recipes on a date and each recipe once on that date | BR-01 |
| F7 | Vary results when the same criteria are used again | Specification |
| F8 | Let users save, swap, move and remove planned meals | Specification |
| F9 | Build a named grocery list from chosen recipes or dates, with target servings | BR-02 |
| F10 | Scale amounts by target servings ÷ original servings | BR-02 |
| F11 | Combine only the same ingredient, variant and brand, and only in convertible units | BR-02 |
| F12 | Keep unspecified amounts as written. Exclude headings and notes, and keep a record of what was excluded | BR-02 |
| F13 | Show which recipes need each item, let users mark what they have, filter by recipe and add notes | BR-02 |
| F14 | Keep lists for later use and share them as text | BR-02 |
| F15 | Let the catalog team review uncertain ingredients and trace each to its source text | BR-03 |
| F16 | Report usage, shortages, corrections and cost | BR-03 |
| F17 | Run all AI on a local model, with no external AI service, including as a fallback | BR-03.1 |
| F18 | Use local AI to turn typed requests into criteria that the user can see and change, and to choose a menu from matching recipes | Specification |
| F19 | Log AI usage: task, time, tokens, result and failures, without the user's text | Specification |
| F20 | Let users change a plan through a conversation that remembers earlier messages, such as "change day 2 to fish" then "make that one less spicy" | Project decision, 2026-12-20 |
| F21 | Treat the client's existing data as read-only: never write, update or delete it | Project decision, 2026-12-20 |
| F22 | Bring data in through a repeatable ETL process with checks, monitoring and rollback | Project decision, 2026-12-20; BR-03 |
| F23 | Keep a semantic catalog of approved synonyms, groups and everyday words | Project decision, 2026-12-20; BR-02 |
| F24 | Find recipes by meaning for wishes that are not fixed criteria | Project decision, 2026-12-20; BP-01 |
| F25 | Give the AI only recipes retrieved from the live catalog, with their facts | Project decision, 2026-12-20; BR-03 |
| F26 | Copy recipe changes from the mobile database to the RAG database through CDC, with a daily full comparison | Project decision, 2026-12-20 |
| F27 | Keep memory and AI processing within a fixed budget, starting with the smallest models that pass the quality tests | Project decision, 2026-12-20; BR-03.1 |

### Proposed rules where the requirements are silent

| Rule | Proposal | Reason |
| --- | --- | --- |
| Several answers to one question | Any of them may match | "Chicken, fish" means either is acceptable |
| Different questions | All must match | Each answer narrows the choice |
| Duration | 15, 25 and 45 mean "up to" | It is a time budget |
| Too few recipes | Fill what matches, leave the rest empty, offer changes | The user stays in control |
| Repeats in a short plan | Only on different days and only if the user accepts | Keeps the variety rule visible |
| Dates | Consecutive days from a date the user picks, today by default | Lets date rules apply before the proposal |
| Spoon measures | 1 tablespoon = 15 ml, 1 teaspoon = 5 ml | Lets spoon amounts be added; needs approval |

## Non-functional requirements

| Quality | Need |
| --- | --- |
| Correctness | No invented amounts, no silently missing ingredients |
| Speed | Match counts and lists feel immediate. An AI-chosen plan may take a few seconds; the client's flow already includes a "please wait" step |
| Availability | If the local model fails, planning continues in a reduced mode while it is restored |
| Privacy | Hold only a user identifier, plans, lists, notes and short-lived chat messages |
| Source protection | The client's existing data cannot be changed by this system |
| Maintainability | Each import step can be tested and changed alone, and each run explains what it did |
| Traceability | Every grocery amount leads back to a recipe line and catalog version |
| Accessibility | Usable by keyboard and screen reader, and one-handed on a phone |
| Cost | No use of an outside AI service |

## Operating environment and workload

| Item | Value | Status |
| --- | --- | --- |
| Machine | Mac, Apple M4, 10 cores, 16 GB memory, 57 GB free disk | Measured |
| Memory pressure | 3.3 GB of 4 GB swap in use while other projects' containers were running | Measured |
| Catalog | 1,405 recipes, 15,365 ingredient lines | Measured |
| Users at once | 20 in a demonstration | Assumption |
| Production users | Unknown | Open |

Two consequences follow. A small model is the sensible choice. This machine also suits a demonstration, not a public service: it can answer only one or two AI requests at a time (estimate), and a conversation makes several. Production needs a larger local AI server.

## Constraints and assumptions

- AI runs only on this Mac. No recipe or user text leaves it. An external model is not allowed, even as a fallback.
- No AI tooling is installed. A model file of about 2.7 GB must be downloaded, with approval.
- The client's name and product names stay out of project files.
- Existing client data is read-only. Corrections are kept separately and reported to the client.
- The export is a snapshot. CDC from the mobile database is the planned supply; the client has not yet agreed to access.
- The feeding folder also contains a file of saved recipes with real user names. It was not opened, is not needed, and should be removed or anonymised.

## Existing solutions

| Option | Strength | Why it is not enough alone |
| --- | --- | --- |
| Browse the catalog by hand | Works today | Leaves all planning and calculation to the user |
| General AI chat assistant | Flexible language | Can invent recipes and amounts; not tied to official status |
| Spreadsheet formula from the client | Correct arithmetic | Needs clean ingredient identities, which is the hard part |
| Off-the-shelf meal planner | Ready-made features | Uses its own recipes, not the official catalog |

## Feasibility analysis

### Where AI helps

| Task | Rules | AI | Choice |
| --- | --- | --- | --- |
| Check recipes against criteria | Exact, instant, explainable | Can ignore a rule or invent a recipe | Rules |
| Rank recipes for a wish such as "warm for a rainy day" | Finds only the same words | Compares meaning | Local vector search, only among matching recipes |
| Choose a menu from matching recipes | Basic variety only | Can weigh how dishes go together | Local AI, limited to matching recipes |
| Scale and add amounts | Exact | Unreliable arithmetic | Rules |
| Identify unusual ingredient text | Misses spelling and wording | Good at varied language | AI proposes, a person approves |
| Understand a typed request such as "quick meals with leftover chicken" | Finds only known words | Good at varied language | Local AI sets the criteria, the user sees and can change them |

This meets the local AI requirement and the client's specification. The AI chooses the menu, but only from recipes that rules have already checked, so it cannot break a criterion or add an unofficial recipe.

### Cost of AI

Published prices for one external provider, checked on 2026-12-20, serve as a benchmark only. The estimate assumes 3,000 input and 500 output tokens for each AI-generated plan.

| Approach | Cost for 100,000 plans |
| --- | ---: |
| External, low-cost model ($0.10 / $0.50 per million tokens) | about $55 |
| External, mid-range model ($2 / $10 per million tokens) | about $1,100 |
| Required approach: local model | $0 in external AI charges, plus the machine and upkeep |

Running a server or employing someone to maintain a model would cost more than $55. **The local model is settled; the size of the saving is not.** To calculate it, the client must supply the comparison service, the expected volume and the staff cost. Independence and data control are further benefits.

### Overall

| Question | Answer |
| --- | --- |
| Technically feasible? | Yes, with ordinary components |
| Feasible on this Mac? | Yes, for demonstration and catalog processing |
| Enough data to plan meals? | Yes, if shortages are handled openly |
| Enough data for nutrition totals? | No, until the basis is confirmed |
| Ready for production? | No. Workload, hosting, identity and catalog supply are open |

## Risk analysis

| Risk | Likelihood | Impact | Response |
| --- | --- | --- | --- |
| Wrong ingredient match reaches a list | Medium | High | Approval before use, labelled sample, "report a problem" on each item |
| Wrong nutrition information | High if shown | High | Show tags only; hide totals until confirmed |
| Users find too few recipes | High | Medium | Live match counts and useful alternatives |
| Newer ingredient version has errors | Medium | High | Flag the 281 differing recipes for review |
| A catalog update breaks approved matches | Medium | High | Versioned ETL runs, checks before publishing, rollback |
| Client data changed by mistake | Low | High | Read-only access and a fingerprint check on every run |
| CDC access exposes user data in the change log | Medium | High | Use a replica with recipe tables only; keep approved columns only |
| CDC setup slows or blocks the mobile database | Low | High | Never connect to the main database; use a replica |
| A failed or outdated import goes unnoticed | Medium | Medium | Pipeline dashboard, and alerts for failure and age |
| Small model performs poorly in Indonesian | Medium | High | Test several local models. Tune the task or use a larger local machine; never an external service |
| Search by meaning ranks unsuitable recipes | Medium | Medium | Exact filter first, test against word search, say when nothing is close |
| Chat misunderstands which meal is meant | Medium | Medium | Ask when unclear, show every change, offer Undo |
| Many users ask for AI plans at once | High in production | Medium | Queue with a time limit, reduced mode, larger local server |
| Allergy or dietary harm | Low | High | Do not present results as allergy-safe. Agree wording with the client |
| Personal data in shared files | Present now | Medium | Remove the file with user names |

## Success metrics and quality targets

No baseline exists. All targets are proposed.

| Outcome | Measure | Target | How it is measured |
| --- | --- | --- | --- |
| Suitable plans | Proposed recipes that meet every criterion | 100% | Automated check on every proposal |
| Variety | Unaccepted repeats in a plan | 0 | Automated check |
| Accurate groceries | Wrong amounts or ingredients in a labelled sample of 300 approved lines | 0 (shows an error rate below about 1%, with 95% confidence) | Two reviewers |
| Complete groceries | Source lines neither shown nor recorded as excluded | 0 | Automated count on every list |
| Fresh data | Time from a real recipe change to live, with CDC | 95% within 5 minutes | Pipeline dashboard |
| Verified data | Age of the last full comparison | 26 hours or less | Pipeline dashboard |
| Balanced imports | Source rows not accounted for | 0 | Check in every run |
| Planning effort | Median time to a saved plan | 2 minutes or less | Usage events |
| Value of the catalog | Saved plans that lead to a grocery list | Set after a four-week baseline | Usage events |
| Speed | 95% of match counts / lists returned within | 0.5 s / 1 s | Load test with 20 users |
| AI speed | 95% of plans returned, including the reduced mode | 10 s | Load test with 20 users |
| AI contribution | Plans chosen by the local model, not the reduced mode | Set after the model test | AI usage log |
| AI cost | External AI charges; total local cost per completed plan | $0; agreed with the client | Network check; cost report |

## Acceptance criteria

1. A request with enough matches returns 3, 9 or 21 different recipes, all meeting every criterion.
2. A request with 4 matches for 9 places returns those 4, says so, and offers changes with correct counts.
3. With four recipes already on a date, only one more can be added, even if two requests arrive together.
4. A recipe already on a date is refused when added by hand, and kept once when a plan is saved.
5. The same recipe can be planned on another date.
6. Running the same criteria twice gives a different selection whenever more recipes match than are needed.
7. 200 g of chicken for two servings becomes 400 g for four.
8. 300 g of carrot and 2 carrots appear as one item with two amounts, never one invented total.
9. Two variants or brands of a similar ingredient stay separate.
10. "Salt to taste" appears as written. A heading such as "Garnish:" does not appear as an ingredient.
11. Every grocery amount can be traced to its recipe and original text.
12. With the local model stopped, planning still returns a valid plan, says it used the basic method, and alerts the operator.
13. No AI ingredient match appears to users before a person approves it.
14. With the outside network blocked, every AI task still works.
15. Every recipe the AI chooses comes from the matching set. Anything else is rejected.
16. Criteria understood from a message are always shown, and the user can change them.
17. "Change day 2 to fish" changes only the intended meal and keeps the other criteria. If the meal is unclear, the system asks.
18. "Make that one less spicy", sent next, replaces the meal just changed with an official fish recipe that has no spicy tag and no chilli in its ingredients, or says none matches.
19. Every draft change can be undone. Saving, or changing a saved plan, needs confirmation.
20. The conversation never alters an official recipe or states an amount that is not in the catalog.
21. After any pipeline run, including a failed one, the client's source files are identical to before.
22. Running the pipeline twice on the same files creates one version, not two.
23. If a run fails at any step, users keep the previous version and an alert appears.
24. Every source row is loaded, set aside or left out, with a reason, and the totals balance.
25. The dashboard shows the live version, its age, the last result and the row balance.
26. *Cabe* and *cabai* give the same results, and "fish" includes salmon and tuna.
27. "Something warm for a rainy day, with chicken, under 45 minutes" returns only chicken recipes of 45 minutes or less, with warm dishes ranked first.
28. After a recipe changes or is withdrawn, the AI uses the new facts, or stops offering it, as soon as the new version is live.
29. No unapproved synonym, group or meaning affects a user's results.
30. A real recipe edit in the mobile database is used by the AI within 5 minutes.
31. Viewing a recipe causes no new version and no new vector.
32. After the sync is stopped for an hour and restarted, every change is applied once and the full comparison finds no difference.
33. The sync account cannot insert, update or delete recipes or user data, and the sync refuses to start if it can.
34. With AI running, the whole system uses 4 GB of memory or less.
35. A 3-day plan sends the AI 1,500 tokens or less.

### Suggested corrections to the requirements

- Section 8: the source files are available. Record that they were checked, and the differences in finding 8.
- BR-01: add that repeated requests must vary, and change "more than 60 minutes" to "60 minutes or more".
- BR-01: mark "daily nutritional needs" as blocked until the nutrition basis is known.
- BR-02: state that an item may show more than one amount when units do not convert.
- BR-03.1: state that external AI is not allowed even as a fallback, and name the comparison service and volume.
- BR-01: add changing a plan by conversation and finding recipes by meaning, once the client agrees.
- BR-03: state that existing data is read-only and kept in step through a monitored process.
- BR-03: add AI usage logging, which the specification includes.

## Conclusion

Proceed with the design in [DESIGN.md](DESIGN.md). Work on the catalog data comes first, because it determines the quality of everything users see.

**Decisions needed from the client:**

| # | Decision | Recommendation | If it waits |
| --- | --- | --- | --- |
| 1 | Are nutrition values per serving or per recipe? | Client confirms, and corrects its own data if needed | Calorie totals and daily needs stay hidden |
| 2 | Which ingredient version is right in the 281 differing recipes? | Use the newer one and review differences | Some lists may miss ingredients |
| 3 | Is it acceptable that rules check recipes first, and local AI then chooses the menu from them? | Yes | Building could follow the wrong expectation |
| 4 | Who approves ingredient matches? | A named person in the catalog team | Uncertain lines are shown as original text only |
| 5 | What machine will run the local model in production, and what service and volume are the cost comparison? | Size it from the demonstration's measurements | Capacity and savings cannot be confirmed |
| 6 | Does the client accept free conversation in addition to its fixed questions? | Yes, with the tap options kept | Step 4 covers tap options only |
| 7 | Can we have a read replica of the recipe tables, with access to its change log? | Yes, recipe tables only | Updates depend on exported files or an hourly comparison |

Also open: adding meals to past dates, membership limits, number of users, stock and pack-size calculation, and how long to keep user data.

## Sources

- [Claude API pricing](https://platform.claude.com/docs/en/about-claude/pricing), used as a price benchmark, not a supplier recommendation
- [Qwen3.5-4B model card](https://huggingface.co/Qwen/Qwen3.5-4B) and [Gemma 4 E4B model card](https://huggingface.co/google/gemma-4-E4B-it)
- Client files listed in the header; their contents are summarised here, not copied

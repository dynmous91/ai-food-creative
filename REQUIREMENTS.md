# Business Problem & Requirements — Meal Planning and Grocery Preparation

## 1. Background

The client provides an official recipe catalog that people can use as a reference when preparing everyday meals. However, finding appealing recipes does not necessarily address all users' needs, from deciding what to cook to determining which ingredients to buy.

Users need to make decisions based on available ingredients, food preferences, nutritional needs, cooking time, serving sizes, and meal plans spanning multiple days. Once they have selected their meals, they still need to identify the shopping requirements for each selected recipe.

**Core business problem:** there is a gap between the availability of recipe information and users' need to make practical, relevant, and reliable meal planning and shopping decisions.

This document defines the business problems, requirements, constraints, and expected outcomes. It does not prescribe solutions, feature designs, technologies, or architecture.

## 2. Stakeholders

| Stakeholder | Needs and interests |
| --- | --- |
| Users planning meals | Decide what to cook based on their everyday needs, circumstances, and preferences without spending excessive time. |
| Users preparing grocery lists | Accurately determine the types and quantities of ingredients required for their planned meals and serving sizes. |
| Recipe platform management | Maintain the relevance of the recipe catalog, information quality, and user trust while understanding service usage and benefits. |
| Consumer food brand stakeholders | Ensure the user experience aligns with official recipe information, consumer needs, and the relevance of the client’s branded products. |
| Operations team | Maintain service quality and continuity while keeping operational costs and data-related risks under control. |

## 3. Business Problems

### BP-01 — Difficulty planning meals that meet user needs

**Context:** users want to plan meals for one or more days but must consider several requirements at the same time.

| Aspect | Problem | Potential impact |
| --- | --- | --- |
| Meal selection | Many available recipes may not match the ingredients users have or their preferred food categories. | Users spend time searching for and comparing recipes. |
| Individual needs | Nutritional needs, product preferences, and available cooking time vary between users and from day to day. | Selected meals may not suit users' circumstances. |
| Meal variety | Users struggle to maintain variety when planning meals across multiple days. | Meals become repetitive and food choices become limited. |
| Plan consistency | New recipe choices must account for meals already planned for the same date. | Duplicate recipes or unnecessary meals may be added. |
| Recipe reliability | Users need current, official recipes they can rely on. | Invalid or irrelevant information reduces user trust. |
| Limited choices | Certain combinations of preferences may leave few or no suitable recipes. | Users struggle to determine whether their meal plan is realistic. |

**User need:** establish a meal plan that fits individual circumstances, provides sufficient variety, does not conflict with existing plans, and serves as a reliable basis for meal preparation and grocery shopping.

### BP-02 — Difficulty determining grocery requirements from meal plans

**Context:** after selecting meals, users need to identify all the ingredients required for one or more recipes. Each recipe may have different serving sizes, ingredient names, and units of measurement.

| Aspect | Problem | Potential impact |
| --- | --- | --- |
| Ingredient collection | Users must read the ingredient list of every recipe they intend to prepare. | Preparing a grocery list requires additional time and attention. |
| Serving size adjustment | Recipe quantities may not match the number of people who will eat the meal. | Users risk buying too few or too many ingredients. |
| Repeated ingredients | Several recipes may use the same ingredient in different quantities and units. | Total quantities are difficult to determine, and duplicate purchases may occur. |
| Ambiguous information | Recipes may contain non-ingredient notes, unspecified quantities, and differences in ingredient names, brands, or variants. | Required ingredients may be omitted, incorrectly identified, or confused with one another. |
| Grocery requirement management | Users need to distinguish ingredients they already have from those they still need and understand how they relate to planned meals. | Shopping becomes less efficient and ingredients may go to waste. |
| Shopping coordination | Grocery lists may be reused, modified, or shared with other household members. | Shopping information may become inconsistent or be forgotten. |

**User need:** determine complete, accurate, and understandable grocery requirements that reflect the meal plan, target serving sizes, and ingredients already available.

### BP-03 — Need to control quality and measure business value

The client needs to understand whether meal planning and grocery preparation assistance actually benefits its users. Without sufficient information about usage and outcome quality, management will struggle to evaluate service effectiveness, identify recurring problems, and prioritize improvements.

Beyond outcome quality, the business must consider affordable operating costs, service continuity, its ability to meet user demand, and the protection of personal information. Stakeholders require locally operated AI to reduce operational costs and dependence on external AI service costs. The expected savings and acceptable cost limits have not yet been established.

## 4. Relationship Between Business Problems

Meal planning and grocery preparation are two stages of a single user need: preparing everyday meals.

1. Users decide what food they want to prepare based on their needs and circumstances.
2. Users establish the meals, dates, and serving sizes required.
3. Users determine the complete ingredient requirements for those meals.
4. Users distinguish requirements that are already met from those that still need to be purchased.

Meal selection errors can affect grocery requirements. Conversely, an appropriate meal plan cannot deliver its full value if the ingredient requirements and serving sizes are unreliable.

## 5. Business Requirements and Rules

The following requirements preserve the business rules recorded in the previous requirements document without prescribing how they must be fulfilled.

### BR-01 — Meal plan suitability (BP-01)

- Planning scope: 1, 3, or 7 days, with three recipes per day (3, 9, or 21 recipes in total when sufficient suitable choices are available).
- Primary considerations: number of days, ingredients, and food categories.
- Optional considerations: nutrition (high-protein, high-fiber, low-fat, or daily nutritional needs), client-branded product preferences, and cooking duration (15, 25, 45, or more than 60 minutes).
- Recipes must come from the official recipe catalog, have the client’s official recipe verification status, be published, and remain active.
- Meal plans must offer variety when suitable alternatives exist. Recipes must not repeat within a single meal plan when sufficient choices are available.
- A maximum of five recipes may be planned for a single date. Recipes already planned for that date must not be counted or added again as new meals. The same recipe may still be used on different dates.
- Users must be aware when suitable choices are limited. Unavailable recipes or recipes that do not meet the criteria must not be treated as valid choices.
- Selected meal plans must serve as a reference for subsequent grocery requirements.

### BR-02 — Grocery requirement accuracy (BP-02)

- Grocery requirements must cover ingredients from one or more selected recipes, including requirements based on meals planned for a specific date.
- The grocery list name, associated recipes, and target serving sizes must provide the context users need.
- Ingredient quantities must be adjusted proportionally based on the ratio of the target serving size to the original recipe serving size. For example, 200 grams of chicken for two servings is equivalent to 400 grams for four servings.
- Quantities of genuinely identical ingredients must be combined when their units are compatible. Ingredients with different brands, variants, or identities must not be treated as identical without a valid basis.
- Ingredient names, quantities, units, applicable ingredient categories, and associated client-branded products must remain consistent with the source recipes.
- Non-ingredient notes must not be treated as grocery requirements. Unspecified quantities, such as "salt to taste," must be preserved as stated in the source without inventing measurements.
- Users need to understand which recipes require each ingredient, which ingredients they already have, which ingredients they still need, and any relevant shopping notes.
- Established grocery requirements must remain available for future reference and sharing according to user needs.
- Quantitative stock deductions and adjustments based on package sizes are not finalized business rules until the relevant data availability and business conditions are confirmed.

### BR-03 — Quality and operational control (BP-03)

- Recipe and ingredient information must be trustworthy and traceable to official sources.
- Management needs information about service usage, outcome quality, and difficulties experienced by users.
- The use of personal information must be limited to relevant needs.
- Operational costs, service continuity, and the ability to meet user demand must remain within limits agreed upon by the business.
- **BR-03.1 — Cost efficiency through local AI:** stakeholders require locally operated AI to reduce the operational costs associated with meal planning and grocery preparation assistance. Cost efficiency must not compromise the quality of outcomes required by users. Cost savings must be evaluated based on total operating costs, including operation and maintenance, compared with alternative external AI services.

## 6. Expected Business Outcomes

| Objective | Proposed success indicators |
| --- | --- |
| Reduce meal planning effort | Time required to establish a meal plan; meal plan completion rate. |
| Improve meal relevance and variety | Proportion of recipes that meet user criteria; rate of unwanted recipe repetition; user satisfaction with selected meals. |
| Improve grocery requirement accuracy | Proportion of ingredients and quantities consistent with recipes and serving sizes; number of ingredient-related corrections or complaints. |
| Reduce shopping effort and errors | Time required to prepare grocery requirements; instances of insufficient, excessive, or missing ingredients. |
| Strengthen the value of the official recipe catalog | Usage rate of official recipes in meal plans and proportion of meal plans that proceed to grocery preparation. |
| Maintain service value and continuity | Completion rate of user tasks and number of complaints. |
| Reduce AI operational costs | Total monthly AI operating costs, cost per completed user task, and percentage savings against an agreed external AI service cost benchmark. |

These indicators are proposed measures of business outcomes, not demonstrated results. No baseline measurements or agreed numerical targets are available in the source document.

## 7. Scope and Open Business Questions

The business scope covers meal selection from the official recipe catalog, meal planning, preparation of grocery requirements, and the management of service quality and business value. Purchase transactions, payments, and ingredient delivery are not included in the available requirements.

| Area | Unresolved business questions |
| --- | --- |
| Users | Who are the primary user segments, and how much time or difficulty do they currently experience? |
| Nutrition and preferences | How are daily nutritional needs defined? Which preferences are mandatory when multiple criteria conflict? |
| Variety and dates | What are the recipe repetition rules for multi-day plans, future dates, and situations where suitable recipes are limited? |
| Membership | Are there usage limits based on membership level, and do users need access to their previous meal plan history? |
| Grocery shopping | Are quantitative stock calculations and package sizes required? What rules govern ingredient equivalence, unit conversion, and purchase quantity rounding? |
| Quality and operations | What error limits, quality targets, costs, service continuity levels, and completion times are acceptable to the business? What are the agreed local AI cost-saving targets and comparison costs? |

## 8. Information Sources and Validation Status

This document reformulates the previously recorded client requirements. The requirement to use local AI for cost efficiency was added based on stakeholder direction. Stakeholders have been identified based on roles implied by the requirements and still need to be confirmed. Business references cited in the original document include:

- Client requirements, October 8, 2026 — *Detailing Feature Phase 4 - FY 2026_08010.xlsx* (Meal Plan Recommendation, List Question and Option, and Create Shopping List).
- Client requirements, September 30, 2026 — *Detailing Feature Phase 4 - FY 2026.xlsx*.
- *Smart_Shopping_List_Formula.xlsx* — serving size adjustment and ingredient aggregation rules.
- Recipe source clarification, October 8, 2026 — official catalog and official recipe verification status.
- Recipe duplication clarification, October 12 and 14, 2026 — date-specific duplication constraints and meal variety.

The original reference files are unavailable at their previously specified locations and could not be directly verified. The business rules above are based on the contents of the original requirements document. Potential impacts, proposed success indicators, and open questions are analytical formulations that still need stakeholder validation.

-- Meal planning database, PostgreSQL 18. No extensions are needed.
--
-- Rules that keep processing cheap:
--   1. Narrow tables for searching, separate tables for long text.
--   2. A changed recipe adds one row. Unchanged recipes are never copied.
--   3. AI results are stored by the content they came from, so the same work is
--      never done twice.
--   4. Detailed logs are short-lived. Daily totals are kept.

BEGIN;
CREATE SCHEMA mealplan;
SET LOCAL search_path = mealplan;

-- ---------------------------------------------------------------- catalog versions

CREATE TABLE catalog_version (
    version       integer PRIMARY KEY,
    status        text NOT NULL CHECK (status IN ('preparing', 'ready', 'failed')),
    rules_version text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);

-- One row. Publishing or rolling back changes only this row.
CREATE TABLE active_catalog (
    only_row     boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    version      integer NOT NULL REFERENCES catalog_version,
    activated_at timestamptz NOT NULL DEFAULT now()
);

-- ---------------------------------------------------------------- semantic catalog

CREATE TABLE concept (
    concept_id smallint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind       text NOT NULL CHECK (kind IN ('ingredient', 'group', 'category', 'unit', 'product', 'everyday')),
    name       text NOT NULL,
    parent_id  smallint REFERENCES concept,      -- salmon -> fish
    approved   boolean NOT NULL DEFAULT false,
    UNIQUE (kind, name)
);

CREATE TABLE concept_name (
    name        text NOT NULL CHECK (name = lower(name)),
    concept_id  smallint NOT NULL REFERENCES concept,
    source      text NOT NULL CHECK (source IN ('client', 'rule', 'ai', 'person')),
    approved_by text,                            -- empty means suggested: do not use
    PRIMARY KEY (name, concept_id)
);

-- ---------------------------------------------------------------- recipes

-- The only recipe table used for searching and for AI. Keep it narrow.
CREATE TABLE recipe (
    recipe_id    integer NOT NULL,
    valid_from   integer NOT NULL REFERENCES catalog_version (version),
    valid_to     integer REFERENCES catalog_version (version),  -- empty means still current
    minutes      smallint CHECK (minutes >= 5),                 -- empty means unknown
    servings     smallint CHECK (servings > 0),
    ready        boolean NOT NULL,               -- has servings and ingredients
    spicy        boolean NOT NULL,               -- tagged spicy, or contains chilli
    main_concept smallint REFERENCES concept,
    concepts     smallint[] NOT NULL,            -- ingredients, their groups and categories
    name         text NOT NULL,
    card         text NOT NULL CHECK (length(card) <= 120),     -- the text sent to the AI
    content_hash bytea NOT NULL CHECK (length(content_hash) = 16), -- everything the rules made from the source
    text_hash    bytea NOT NULL CHECK (length(text_hash) = 16), -- finds the vector
    PRIMARY KEY (recipe_id, valid_from),
    CHECK (valid_to > valid_from),
    CHECK (NOT ready OR servings IS NOT NULL)
);
CREATE UNIQUE INDEX recipe_one_current ON recipe (recipe_id) WHERE valid_to IS NULL;

-- Long text, read only when a user opens one recipe.
CREATE TABLE recipe_detail (
    content_hash bytea PRIMARY KEY,
    description  text NOT NULL,
    steps        jsonb NOT NULL,
    image_url    text
);

CREATE TABLE recipe_line (
    content_hash bytea NOT NULL,
    line_number  smallint NOT NULL,
    kind         text NOT NULL CHECK (kind IN ('item', 'heading', 'to_taste', 'product', 'unresolved')),
    concept_id   smallint REFERENCES concept,
    amount_top   integer,                        -- exact fraction: 3/4 is 3 and 4
    amount_under integer CHECK (amount_under > 0),
    upper_top    integer,                        -- only for a range such as 2-3
    upper_under  integer CHECK (upper_under > 0),
    unit         text,
    variant      text,                           -- lines with different variants are never added together
    preparation  text,
    original     text NOT NULL,
    PRIMARY KEY (content_hash, line_number),
    CHECK ((amount_top IS NULL) = (amount_under IS NULL)),
    CHECK ((upper_top IS NULL) = (upper_under IS NULL))
);

-- Stored by text, not by recipe or version: unchanged text never needs the model again.
CREATE TABLE text_vector (
    text_hash bytea NOT NULL,
    model     text NOT NULL,
    vector    bytea NOT NULL CHECK (length(vector) = 768),      -- 384 numbers, 2 bytes each
    PRIMARY KEY (model, text_hash)
);

-- Version columns are left out, so preparing a new version changes nothing readers can see.
CREATE VIEW live_recipe AS
SELECT r.recipe_id, r.minutes, r.servings, r.ready, r.spicy, r.main_concept, r.concepts, r.name, r.card,
       r.content_hash, r.text_hash
FROM recipe r
JOIN active_catalog a ON r.valid_from <= a.version AND (r.valid_to IS NULL OR r.valid_to > a.version);

-- ---------------------------------------------------------------- ingredient decisions

-- A new decision replaces the old one but never deletes it. "Approved" without a concept
-- means the line is not an ingredient, such as a cooking tip.
CREATE TABLE line_decision (
    line_text  text NOT NULL,                    -- cleaned text; one decision serves every recipe
    concept_id smallint REFERENCES concept,
    status     text NOT NULL CHECK (status IN ('suggested', 'approved', 'rejected')),
    decided_by text,
    decided_at timestamptz NOT NULL DEFAULT now(),
    current    boolean NOT NULL DEFAULT true,
    PRIMARY KEY (line_text, decided_at),
    CHECK (status = 'suggested' OR decided_by IS NOT NULL)
);
CREATE UNIQUE INDEX line_decision_one_current ON line_decision (line_text) WHERE current;

-- ---------------------------------------------------------------- AI cost control

-- The key is a hash of the task, model, prompt version and complete input.
-- Never store conversations here: only results that are the same for every user.
CREATE TABLE ai_cache (
    cache_key  bytea PRIMARY KEY CHECK (length(cache_key) = 32),
    task       text NOT NULL,
    result     jsonb NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX ai_cache_expiry ON ai_cache (expires_at);

-- Kept for 14 days. No user text.
CREATE TABLE ai_call (
    call_id       bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    called_at     timestamptz NOT NULL DEFAULT now(),
    task          text NOT NULL,
    model         text NOT NULL,
    input_tokens  integer NOT NULL,
    output_tokens integer NOT NULL,
    duration_ms   integer NOT NULL,
    result        text NOT NULL CHECK (result IN ('ok', 'corrected', 'cached', 'timeout', 'failed'))
);
CREATE INDEX ai_call_time ON ai_call USING brin (called_at);

-- ---------------------------------------------------------------- plans and conversations

-- A suggested plan that is not saved yet. Deleted after 30 days.
CREATE TABLE proposal (
    proposal_id     uuid PRIMARY KEY DEFAULT uuidv7(),
    owner_id        uuid NOT NULL,
    start_date      date NOT NULL,
    days            smallint NOT NULL CHECK (days IN (1, 3, 7)),
    catalog_version integer NOT NULL REFERENCES catalog_version,
    criteria        jsonb NOT NULL,
    meals           jsonb NOT NULL,              -- recipe numbers for each day, and the meal changed last
    undo            jsonb,                       -- criteria and meals before the last change
    revision        integer NOT NULL DEFAULT 1,  -- stops two edits overwriting each other
    updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX proposal_owner ON proposal (owner_id, updated_at DESC);
CREATE INDEX proposal_age ON proposal (updated_at);

-- The proposal and the last six messages are all the AI receives. Deleted after 24 hours.
CREATE TABLE conversation (
    proposal_id uuid PRIMARY KEY REFERENCES proposal ON DELETE CASCADE,
    messages    jsonb NOT NULL DEFAULT '[]'
                CHECK (jsonb_typeof(messages) = 'array' AND jsonb_array_length(messages) <= 6),
    updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX conversation_age ON conversation (updated_at);

-- Saved meals. The two unique rules enforce the business limits without extra locking:
-- at most five recipes on a date, and no recipe twice on the same date.
CREATE TABLE planned_meal (
    meal_id    uuid PRIMARY KEY DEFAULT uuidv7(),
    owner_id   uuid NOT NULL,
    planned_on date NOT NULL,
    place      smallint NOT NULL CHECK (place BETWEEN 1 AND 5),
    recipe_id  integer NOT NULL,
    servings   smallint NOT NULL CHECK (servings > 0),
    UNIQUE (owner_id, planned_on, place),
    UNIQUE (owner_id, planned_on, recipe_id)
);

CREATE TABLE grocery_list (
    list_id    uuid PRIMARY KEY DEFAULT uuidv7(),
    owner_id   uuid NOT NULL,
    name       text NOT NULL,
    sources    jsonb NOT NULL,                   -- recipes, dates and servings it was made from
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX grocery_owner ON grocery_list (owner_id, created_at DESC);

-- A saved copy, so a catalog change never alters a list someone is shopping with.
CREATE TABLE grocery_item (
    list_id     uuid NOT NULL REFERENCES grocery_list ON DELETE CASCADE,
    item_number smallint NOT NULL,
    content     jsonb NOT NULL,                  -- name, category, amounts and source lines
    status      text NOT NULL DEFAULT 'needed' CHECK (status IN ('needed', 'owned')),
    note        text,
    PRIMARY KEY (list_id, item_number)
);

-- A repeated request returns the first answer instead of doing the work again. Kept for 24 hours.
CREATE TABLE request_key (
    owner_id   uuid NOT NULL,
    key        text NOT NULL,
    response   jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (owner_id, key)
);

-- ---------------------------------------------------------------- sync and pipeline

-- Only changes that pass the page-view filter are stored here. Kept for 14 days.
CREATE TABLE change_inbox (
    position    text PRIMARY KEY,                -- place in the source log; blocks repeats
    recipe_id   integer NOT NULL,
    removed     boolean NOT NULL,
    content     jsonb,
    received_at timestamptz NOT NULL DEFAULT now(),
    applied_in  integer REFERENCES catalog_version,
    CHECK (removed OR content IS NOT NULL)
);
CREATE INDEX change_waiting ON change_inbox (received_at) WHERE applied_in IS NULL;

CREATE TABLE sync_state (
    only_row      boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    position      text NOT NULL,
    page_views    bigint NOT NULL DEFAULT 0,     -- counted, not stored
    last_event_at timestamptz NOT NULL
);

CREATE TABLE pipeline_run (
    run_id      bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    kind        text NOT NULL CHECK (kind IN ('changes', 'full_comparison')),
    started_at  timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    result      text CHECK (result IN ('published', 'no_change', 'stopped', 'failed')),
    rows_read   integer NOT NULL DEFAULT 0,
    rows_loaded integer NOT NULL DEFAULT 0,
    set_aside   integer NOT NULL DEFAULT 0,
    left_out    integer NOT NULL DEFAULT 0,
    report      jsonb NOT NULL DEFAULT '{}',
    CHECK (result IS DISTINCT FROM 'published' OR rows_read = rows_loaded + set_aside + left_out)
);

CREATE TABLE set_aside_row (
    run_id    bigint NOT NULL REFERENCES pipeline_run ON DELETE CASCADE,
    recipe_id integer NOT NULL,
    reason    text NOT NULL,
    PRIMARY KEY (run_id, recipe_id, reason)
);

-- ---------------------------------------------------------------- reports: daily totals only

CREATE TABLE daily_ai_usage (
    day           date NOT NULL,
    task          text NOT NULL,
    model         text NOT NULL,
    calls         integer NOT NULL,
    cached        integer NOT NULL,
    failed        integer NOT NULL,
    input_tokens  bigint NOT NULL,
    output_tokens bigint NOT NULL,
    busy_seconds  integer NOT NULL,              -- time the model was working
    PRIMARY KEY (day, task, model)
);

-- Examples: plans_started, plans_saved, seconds_to_save, too_few_recipes, undo, amount_problems.
CREATE TABLE daily_measure (
    day   date NOT NULL,
    name  text NOT NULL,
    times integer NOT NULL,
    total bigint NOT NULL DEFAULT 0,             -- for measures with a value, such as seconds
    PRIMARY KEY (day, name)
);

COMMIT;

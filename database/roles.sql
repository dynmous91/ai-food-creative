-- Two accounts with different reach. The service cannot change the catalog, and the
-- pipeline cannot read anything that belongs to a user. Safe to run again.

DO $$ BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mealplan_service') THEN
        CREATE ROLE mealplan_service LOGIN;
    END IF;
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'mealplan_pipeline') THEN
        CREATE ROLE mealplan_pipeline LOGIN;
    END IF;
END $$;

GRANT USAGE ON SCHEMA mealplan TO mealplan_service, mealplan_pipeline;

-- Catalog: the pipeline writes, the service reads.
GRANT SELECT, INSERT, UPDATE, DELETE ON
    mealplan.catalog_version, mealplan.active_catalog, mealplan.concept, mealplan.concept_name, mealplan.recipe,
    mealplan.recipe_detail, mealplan.recipe_line, mealplan.text_vector, mealplan.change_inbox,
    mealplan.sync_state, mealplan.pipeline_run, mealplan.set_aside_row
    TO mealplan_pipeline;
GRANT SELECT ON
    mealplan.catalog_version, mealplan.active_catalog, mealplan.concept, mealplan.concept_name, mealplan.recipe,
    mealplan.recipe_detail, mealplan.recipe_line, mealplan.text_vector, mealplan.live_recipe,
    mealplan.sync_state, mealplan.pipeline_run, mealplan.set_aside_row
    TO mealplan_service;
GRANT SELECT ON mealplan.live_recipe TO mealplan_pipeline;

-- Both: ingredient decisions (history is never deleted) and the AI records, which hold no user text.
GRANT SELECT, INSERT, UPDATE ON mealplan.line_decision TO mealplan_service, mealplan_pipeline;
GRANT SELECT, INSERT, UPDATE, DELETE ON mealplan.ai_cache, mealplan.ai_call
    TO mealplan_service, mealplan_pipeline;

-- User data: the service only.
GRANT SELECT, INSERT, UPDATE, DELETE ON
    mealplan.proposal, mealplan.conversation, mealplan.planned_meal, mealplan.grocery_list,
    mealplan.grocery_item, mealplan.request_key, mealplan.daily_ai_usage, mealplan.daily_measure
    TO mealplan_service;

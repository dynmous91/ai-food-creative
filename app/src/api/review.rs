//! For the catalog reviewer and the operator, on the private address only.

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiError, App, Body};
use crate::rules::words::normalize;

/// Unknown wording, with an example from a live recipe and the local AI's suggestion if there is one.
pub async fn lines(State(app): State<App>) -> Result<Json<Value>, ApiError> {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('lineText', q.line_text, 'waitingSince', q.decided_at, 'suggestedBy', q.decided_by,
                    'suggestion', (SELECT jsonb_build_object('conceptId', c.concept_id, 'name', c.name)
                                   FROM concept c WHERE c.concept_id = q.concept_id),
                    'examples', e.examples, 'recipes', e.recipes)
         FROM line_decision q CROSS JOIN LATERAL (
             SELECT coalesce(jsonb_agg(found.example) FILTER (WHERE found.number <= 3), '[]') AS examples, count(*) AS recipes
             FROM (SELECT jsonb_build_object('recipeId', r.recipe_id, 'recipe', r.name, 'original', l.original) AS example,
                          row_number() OVER (ORDER BY r.recipe_id) AS number
                   FROM recipe_line l JOIN live_recipe r USING (content_hash)
                   WHERE l.kind = 'unresolved' AND strpos(lower(l.original), q.line_text) > 0) found
         ) e
         WHERE q.current AND q.status = 'suggested' AND e.recipes > 0 ORDER BY e.recipes DESC, q.line_text LIMIT 200",
    )
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(json!({"lines": rows})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Decide {
    line_text: String,
    decision: Decision,
    concept_id: Option<i16>,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Decision {
    /// The line is this ingredient.
    IsIngredient,
    /// The line is a tip or a heading, and is left out of grocery lists.
    NotIngredient,
    /// Keep showing the recipe's own words.
    KeepAsWritten,
}

/// Records who decided what. Earlier decisions stay in the history. The next pipeline run applies it.
pub async fn decide(
    State(app): State<App>,
    headers: HeaderMap,
    Body(request): Body<Decide>,
) -> Result<StatusCode, ApiError> {
    let reviewer = headers.get("x-reviewer").and_then(|name| name.to_str().ok()).map(str::trim).unwrap_or_default();
    if !(1..=60).contains(&reviewer.len()) || reviewer.starts_with("ai:") {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "REVIEWER_REQUIRED", "Isi nama Anda dulu"));
    }
    let snapshot = app.snapshot().await?;
    let is_ingredient = |id: &i16| snapshot.concepts.get(id).is_some_and(|concept| concept.kind == "ingredient");
    let (status, concept) = match request.decision {
        Decision::IsIngredient => {
            let concept = request.concept_id.filter(is_ingredient);
            ("approved", Some(concept.ok_or_else(|| ApiError::invalid("Pilih bahan dari daftar"))?))
        }
        Decision::NotIngredient => ("approved", None),
        Decision::KeepAsWritten => ("rejected", None),
    };
    let line = normalize(&request.line_text);
    let mut tx = app.pool.begin().await?;
    let replaced = sqlx::query("UPDATE line_decision SET current = false WHERE line_text = $1 AND current")
        .bind(&line)
        .execute(&mut *tx)
        .await?;
    if replaced.rows_affected() == 0 {
        return Err(ApiError::not_found("Baris"));
    }
    sqlx::query(
        "INSERT INTO line_decision (line_text, concept_id, status, decided_by, decided_at) VALUES ($1, $2, $3, $4, clock_timestamp())",
    )
    .bind(&line)
    .bind(concept)
    .bind(status)
    .bind(reviewer)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Is the catalog current, did the last run pass, and how much is the local AI used?
pub async fn status(State(app): State<App>) -> Result<Json<Value>, ApiError> {
    let status: Value = sqlx::query_scalar(
        "SELECT jsonb_build_object(
            'catalog', (SELECT jsonb_build_object('version', version, 'activatedAt', activated_at, 'rules', rules_version,
                            'recipes', (SELECT count(*) FROM live_recipe), 'ready', (SELECT count(*) FROM live_recipe WHERE ready),
                            'withoutVector', (SELECT count(*) FROM live_recipe r WHERE NOT EXISTS (
                                SELECT FROM text_vector v WHERE v.text_hash = r.text_hash AND v.model = $1)))
                        FROM active_catalog JOIN catalog_version USING (version)),
            'runs', (SELECT coalesce(jsonb_agg(to_jsonb(r) ORDER BY run_id DESC), '[]')
                     FROM (SELECT * FROM pipeline_run ORDER BY run_id DESC LIMIT 10) r),
            'sync', (SELECT to_jsonb(s) - 'only_row' FROM sync_state s),
            'linesWaiting', (SELECT count(*) FROM line_decision WHERE current AND status = 'suggested'),
            'ai', (SELECT coalesce(jsonb_agg(to_jsonb(u)), '[]') FROM (
                SELECT task, model, count(*) AS calls, count(*) FILTER (WHERE result = 'cached') AS cached,
                       count(*) FILTER (WHERE result = 'corrected') AS corrected,
                       count(*) FILTER (WHERE result IN ('failed', 'timeout')) AS failed, sum(input_tokens) AS input_tokens,
                       sum(output_tokens) AS output_tokens, round(sum(duration_ms) / 1000.0, 1) AS busy_seconds
                FROM ai_call WHERE called_at >= current_date GROUP BY task, model ORDER BY task, model) u),
            'measures', (SELECT coalesce(jsonb_object_agg(name, jsonb_build_object('times', times, 'total', total)), '{}')
                         FROM (SELECT name, sum(times) AS times, sum(total) AS total FROM daily_measure
                               WHERE day > current_date - 7 GROUP BY name) m))",
    )
    .bind(app.ai.embedding_model())
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(status))
}

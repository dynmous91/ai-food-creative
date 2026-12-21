//! What can be chosen, and reading recipes.

use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ApiError, App};
use crate::planner::criteria::nutrition_name;
use crate::rules::{spelling::nearest, words::normalize};

const RESULTS: usize = 20;

pub async fn options(State(app): State<App>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let words = &app.catalog.words;
    let ready = || snapshot.recipes.iter().filter(|recipe| recipe.ready);
    let count = |id: i16| ready().filter(|recipe| recipe.concepts.contains(&id)).count();
    let list = |kind: &str, wanted: &dyn Fn(&str) -> bool| {
        let mut found: Vec<(usize, &str)> = snapshot
            .concepts
            .iter()
            .filter(|(_, concept)| concept.kind == kind && wanted(&concept.name))
            .map(|(id, concept)| (count(*id), concept.name.as_str()))
            .filter(|(count, _)| *count > 0)
            .collect();
        found.sort_by_key(|(count, name)| (std::cmp::Reverse(*count), *name));
        found.into_iter().map(|(count, name)| json!({"id": name, "name": name, "count": count})).collect::<Vec<_>>()
    };
    let nutrition: Vec<Value> = words
        .nutrition
        .keys()
        .map(|label| {
            let count: usize = snapshot.find(label, &["category"]).into_iter().map(count).sum();
            json!({"id": label, "name": nutrition_name(label), "count": count, "available": count > 0})
        })
        // Shown but not offered: the source does not say whether its values are per serving.
        .chain([json!({"id": "daily-needs", "name": "kebutuhan gizi harian", "count": 0, "available": false})])
        .collect();
    let within = |limit: i16| ready().filter(|recipe| recipe.minutes.is_some_and(|minutes| minutes <= limit)).count();
    let long = ready().filter(|recipe| recipe.minutes.is_some_and(|minutes| minutes >= 60)).count();
    let mut durations: Vec<Value> =
        [15, 25, 45].map(|limit| json!({"maxMinutes": limit, "count": within(limit)})).to_vec();
    durations.push(json!({"minMinutes": 60, "count": long}));
    Ok(Json(json!({
        "catalogVersion": snapshot.version,
        "days": [1, 3, 7],
        "ingredients": list("group", &|name| words.groups.get(name).is_some_and(|group| group.main)),
        "categories": list("category", &|name| !words.nutrition.contains_key(name)),
        "products": list("product", &|_| true),
        "nutrition": nutrition,
        "durations": durations,
    })))
}

#[derive(Deserialize)]
pub struct Search {
    #[serde(default)]
    q: String,
}

pub async fn ingredients(State(app): State<App>, Query(search): Query<Search>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let names = snapshot
        .approved_names()
        .flat_map(|(name, ids)| ids.iter().map(move |id| (name, *id)))
        .filter(|(_, id)| snapshot.concepts[id].kind == "ingredient");
    let found: Vec<Value> = nearest(&normalize(&search.q), names, RESULTS)
        .into_iter()
        .map(|(matched, id)| json!({"id": snapshot.name_of(Some(id)), "conceptId": id, "name": snapshot.name_of(Some(id)), "matched": matched}))
        .collect();
    Ok(Json(json!({"ingredients": found})))
}

pub async fn recipes(State(app): State<App>, Query(search): Query<Search>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let wanted = normalize(&search.q);
    let found: Vec<Value> = snapshot
        .recipes
        .iter()
        .filter(|recipe| recipe.ready && !wanted.is_empty())
        .filter(|recipe| {
            let name = normalize(&recipe.name);
            wanted.split(' ').all(|word| name.contains(word))
        })
        .take(RESULTS)
        .map(|recipe| json!({"id": recipe.id, "name": recipe.name, "minutes": recipe.minutes, "servings": recipe.servings}))
        .collect();
    Ok(Json(json!({"recipes": found})))
}

pub async fn recipe(State(app): State<App>, Path(id): Path<i32>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let recipe = snapshot.recipe(id).ok_or_else(|| ApiError::not_found("Resep"))?;
    let (description, steps, image, ingredients): (String, Value, Option<String>, Value) = sqlx::query_as(
        "SELECT description, steps, image_url,
                coalesce((SELECT jsonb_agg(jsonb_build_object('text', original, 'heading', kind = 'heading') ORDER BY line_number)
                          FROM recipe_line l WHERE l.content_hash = d.content_hash), '[]')
         FROM recipe_detail d WHERE content_hash = $1",
    )
    .bind(&recipe.content_hash)
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(json!({
        "id": recipe.id, "name": recipe.name, "minutes": recipe.minutes, "servings": recipe.servings,
        "description": description, "steps": steps, "image": image, "ingredients": ingredients,
    })))
}

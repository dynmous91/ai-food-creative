//! The calendar of saved meals: at most five recipes on a date, and each recipe once on that date.

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::NaiveDate;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{
    ApiError, App, Body, RequestKey, User, measure,
    plans::{check_date, date_of, recipes_of_day},
};
use crate::{catalog::Snapshot, planner::RECIPES_A_DATE};

#[derive(Deserialize)]
pub struct Range {
    from: NaiveDate,
    to: NaiveDate,
}

pub async fn list(State(app): State<App>, user: User, Query(range): Query<Range>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let rows: Vec<(Uuid, NaiveDate, i32, i16, Option<String>)> = sqlx::query_as(
        "SELECT meal_id, planned_on, recipe_id, servings,
                (SELECT name FROM recipe r WHERE r.recipe_id = m.recipe_id ORDER BY valid_from DESC LIMIT 1)
         FROM planned_meal m WHERE owner_id = $1 AND planned_on BETWEEN $2 AND $3 ORDER BY planned_on, place LIMIT 500",
    )
    .bind(user.0)
    .bind(range.from)
    .bind(range.to)
    .fetch_all(&app.pool)
    .await?;
    let meals: Vec<Value> = rows
        .into_iter()
        .map(|(id, date, recipe, servings, name)| {
            json!({
                "id": id, "date": date, "recipeId": recipe, "servings": servings, "name": name,
                "minutes": snapshot.recipe(recipe).and_then(|recipe| recipe.minutes),
                "available": snapshot.ready(recipe).is_some(),
            })
        })
        .collect();
    Ok(Json(json!({"meals": meals})))
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum CreateMeals {
    #[serde(rename_all = "camelCase")]
    FromPlan {
        plan_id: Uuid,
        /// Days of the plan, from 1. Every day if left out.
        days: Option<Vec<usize>>,
        servings: Option<i16>,
    },
    #[serde(rename_all = "camelCase")]
    One { recipe_id: i32, date: NaiveDate, servings: Option<i16> },
}

pub async fn create(
    State(app): State<App>,
    user: User,
    key: RequestKey,
    Body(request): Body<CreateMeals>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let mut tx = app.pool.begin().await?;
    if let Some(answer) = key.earlier_answer(&mut tx, &user).await? {
        return Ok(Json(answer));
    }
    let mut saved = Vec::new();
    let plan = match request {
        CreateMeals::One { recipe_id, date, servings } => {
            check_date(date)?;
            saved.push(add(&mut tx, &user, &snapshot, Uuid::new_v4(), date, recipe_id, servings).await?);
            None
        }
        CreateMeals::FromPlan { plan_id, days, servings } => {
            let (start, recipes) = recipes_of_day(&mut *tx, &user, plan_id).await?;
            let chosen = days.unwrap_or_else(|| (1..=recipes.len()).collect());
            for (at, recipes) in recipes.iter().enumerate().filter(|(at, _)| chosen.contains(&(at + 1))) {
                let date = check_date(date_of(start, at))?;
                for recipe in recipes {
                    let present: Option<Uuid> = sqlx::query_scalar(
                        "SELECT meal_id FROM planned_meal WHERE owner_id = $1 AND planned_on = $2 AND recipe_id = $3",
                    )
                    .bind(user.0)
                    .bind(date)
                    .bind(recipe)
                    .fetch_optional(&mut *tx)
                    .await?;
                    // A recipe that is already on this date counts once.
                    saved.push(match present {
                        Some(id) => id,
                        None => add(&mut tx, &user, &snapshot, Uuid::new_v4(), date, *recipe, servings).await?,
                    });
                }
            }
            if saved.is_empty() {
                return Err(ApiError::invalid("Rencana ini belum punya masakan untuk disimpan"));
            }
            Some(plan_id)
        }
    };
    tracing::info!(event = "meals.saved", meals = saved.len(), from_plan = plan.is_some());
    let answer = json!({"mealIds": saved});
    key.remember(&mut tx, &user, &answer).await?;
    tx.commit().await?;
    if let Some(plan) = plan {
        let seconds: f64 = sqlx::query_scalar("SELECT extract(epoch FROM now() - uuid_extract_timestamp($1))::float8")
            .bind(plan)
            .fetch_one(&app.pool)
            .await?;
        measure(&app.pool, "plans_saved", 0).await;
        measure(&app.pool, "seconds_to_save", seconds as i64).await;
    }
    Ok(Json(answer))
}

/// Takes the first free place. The unique rules of the table decide, so two requests that arrive
/// together cannot pass the limits.
async fn add(
    tx: &mut PgConnection,
    user: &User,
    snapshot: &Snapshot,
    id: Uuid,
    date: NaiveDate,
    recipe: i32,
    servings: Option<i16>,
) -> Result<Uuid, ApiError> {
    let found = snapshot.ready(recipe).ok_or_else(|| {
        ApiError::conflict("RECIPE_UNAVAILABLE", "Resep ini sudah tidak tersedia").with(json!({"recipeId": recipe}))
    })?;
    let servings = servings.or(found.servings).unwrap_or(1);
    check_servings(servings)?;
    for _ in 0..=RECIPES_A_DATE {
        let added = sqlx::query(
            "INSERT INTO planned_meal (meal_id, owner_id, planned_on, place, recipe_id, servings)
             SELECT $1, $2, $3, place, $4, $5 FROM generate_series(1, 5) place
             WHERE place NOT IN (SELECT place FROM planned_meal WHERE owner_id = $2 AND planned_on = $3)
             ORDER BY place LIMIT 1 ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(user.0)
        .bind(date)
        .bind(recipe)
        .bind(servings)
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 1 {
            return Ok(id);
        }
        let planned: Vec<i32> =
            sqlx::query_scalar("SELECT recipe_id FROM planned_meal WHERE owner_id = $1 AND planned_on = $2")
                .bind(user.0)
                .bind(date)
                .fetch_all(&mut *tx)
                .await?;
        if planned.contains(&recipe) {
            return Err(
                ApiError::conflict("ALREADY_PLANNED", "Resep ini sudah ada di tanggal itu").with(json!({"date": date}))
            );
        }
        if planned.len() >= RECIPES_A_DATE {
            return Err(ApiError::conflict(
                "DATE_FULL",
                format!("Tanggal {} sudah berisi {RECIPES_A_DATE} resep", date.format("%-d/%-m/%Y")),
            )
            .with(json!({"date": date})));
        }
        // Another request took that place a moment ago. Try the next one.
    }
    Err(ApiError::conflict("TRY_AGAIN", "Tanggal ini sedang diubah. Coba lagi"))
}

pub fn check_servings(servings: i16) -> Result<(), ApiError> {
    if (1..=100).contains(&servings) { Ok(()) } else { Err(ApiError::invalid("Pilih 1 sampai 100 porsi")) }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateMeal {
    recipe_id: Option<i32>,
    date: Option<NaiveDate>,
    servings: Option<i16>,
}

pub async fn update(
    State(app): State<App>,
    user: User,
    Path(id): Path<Uuid>,
    Body(change): Body<UpdateMeal>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let mut tx = app.pool.begin().await?;
    let (date, recipe, servings): (NaiveDate, i32, i16) = sqlx::query_as(
        "SELECT planned_on, recipe_id, servings FROM planned_meal WHERE meal_id = $1 AND owner_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(user.0)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("Masakan"))?;
    let servings = change.servings.unwrap_or(servings);
    check_servings(servings)?;
    let (new_date, new_recipe) = (change.date.unwrap_or(date), change.recipe_id.unwrap_or(recipe));
    if (new_date, new_recipe) == (date, recipe) {
        sqlx::query("UPDATE planned_meal SET servings = $2 WHERE meal_id = $1")
            .bind(id)
            .bind(servings)
            .execute(&mut *tx)
            .await?;
    } else {
        if new_date != date {
            check_date(new_date)?;
        }
        // Removed and added again under the same identifier, so the same limits apply.
        sqlx::query("DELETE FROM planned_meal WHERE meal_id = $1").bind(id).execute(&mut *tx).await?;
        add(&mut tx, &user, &snapshot, id, new_date, new_recipe, Some(servings)).await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"mealIds": [id]})))
}

pub async fn delete(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<StatusCode, ApiError> {
    let removed = sqlx::query("DELETE FROM planned_meal WHERE meal_id = $1 AND owner_id = $2")
        .bind(id)
        .bind(user.0)
        .execute(&app.pool)
        .await?;
    if removed.rows_affected() == 0 { Err(ApiError::not_found("Masakan")) } else { Ok(StatusCode::NO_CONTENT) }
}

/// Deletes everything that belongs to the user.
pub async fn delete_user(State(app): State<App>, user: User) -> Result<StatusCode, ApiError> {
    let mut tx = app.pool.begin().await?;
    for table in ["proposal", "planned_meal", "grocery_list", "request_key"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE owner_id = $1")).bind(user.0).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

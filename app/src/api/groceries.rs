//! Grocery lists. A list is a saved copy: a change to the plan or the catalog never alters it
//! until the user asks for an update.

use std::collections::HashMap;

use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json as Stored};
use uuid::Uuid;

use super::{ApiError, App, Body, RequestKey, Service, User, meals::check_servings, measure};
use crate::{
    catalog::{self, Recipe, Snapshot},
    grocery::{self, Cooking, Excluded, Item, StoredLine},
    pipeline::suggest::{self, NoAnswer},
    rules::{lines::LineKind, words::normalize},
};

const MOST_RECIPES: usize = 60;
/// Lines without a saved answer that the AI reads while one list is made. Saved answers are used for every line.
const MOST_AI_LINES: usize = 20;

/// What the list is made from. Exactly one field is set.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Selection {
    #[serde(skip_serializing_if = "Option::is_none")]
    meal_ids: Option<Vec<Uuid>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe_ids: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dates: Option<Vec<NaiveDate>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chosen {
    meal_id: Option<Uuid>,
    recipe_id: i32,
    date: Option<NaiveDate>,
    servings: i16,
    #[serde(default)]
    name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sources {
    selection: Selection,
    target_servings: Option<i16>,
    recipes: Vec<Chosen>,
    excluded: Vec<Excluded>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Content {
    #[serde(flatten)]
    item: Item,
    /// An update needs more of this than before.
    #[serde(default)]
    changed: bool,
    #[serde(default)]
    problem_reported: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateList {
    name: String,
    /// For every recipe. If left out, each planned meal keeps its own servings.
    target_servings: Option<i16>,
    #[serde(flatten)]
    selection: Selection,
}

fn check_name(name: &str) -> Result<&str, ApiError> {
    let name = name.trim();
    let length = name.chars().count();
    if (1..=100).contains(&length) {
        Ok(name)
    } else {
        Err(ApiError::invalid("Beri nama daftar, 1 sampai 100 karakter"))
    }
}

/// The recipes the selection means at this moment.
async fn choose(
    tx: &mut PgConnection,
    user: &User,
    selection: &Selection,
    target: Option<i16>,
) -> Result<Vec<Chosen>, ApiError> {
    type Row = (Uuid, i32, NaiveDate, i16);
    let rows: Vec<Row> = match selection {
        Selection { meal_ids: Some(ids), recipe_ids: None, dates: None } => {
            sqlx::query_as(
                "SELECT meal_id, recipe_id, planned_on, servings FROM planned_meal
                 WHERE owner_id = $1 AND meal_id = ANY($2) ORDER BY planned_on, place",
            )
            .bind(user.0)
            .bind(ids)
            .fetch_all(tx)
            .await?
        }
        Selection { meal_ids: None, recipe_ids: None, dates: Some(dates) } => {
            sqlx::query_as(
                "SELECT meal_id, recipe_id, planned_on, servings FROM planned_meal
                 WHERE owner_id = $1 AND planned_on = ANY($2) ORDER BY planned_on, place",
            )
            .bind(user.0)
            .bind(dates)
            .fetch_all(tx)
            .await?
        }
        Selection { meal_ids: None, recipe_ids: Some(ids), dates: None } => {
            let servings = target.ok_or_else(|| ApiError::invalid("Pilih jumlah porsi"))?;
            let chosen = |id: &i32| Chosen { meal_id: None, recipe_id: *id, date: None, servings, name: String::new() };
            return Ok(ids.iter().map(chosen).collect());
        }
        _ => return Err(ApiError::invalid("Pilih masakan, resep, atau tanggal")),
    };
    Ok(rows
        .into_iter()
        .map(|(meal, recipe_id, date, servings)| Chosen {
            meal_id: Some(meal),
            recipe_id,
            date: Some(date),
            servings: target.unwrap_or(servings),
            name: String::new(),
        })
        .collect())
}

async fn build(
    tx: &mut PgConnection,
    app: &Service,
    snapshot: &Snapshot,
    chosen: &mut [Chosen],
) -> Result<(Vec<Item>, Vec<Excluded>), ApiError> {
    if chosen.is_empty() {
        return Err(ApiError::invalid("Belum ada masakan terencana untuk dibuatkan daftar"));
    }
    if chosen.len() > MOST_RECIPES {
        return Err(ApiError::invalid(format!("Satu daftar paling banyak berisi {MOST_RECIPES} resep")));
    }
    let mut recipes = Vec::new();
    for choice in chosen.iter_mut() {
        let recipe = snapshot.ready(choice.recipe_id).ok_or_else(|| {
            ApiError::conflict("RECIPE_UNAVAILABLE", "Salah satu resep sudah tidak tersedia. Ganti dulu resepnya")
                .with(json!({"recipeId": choice.recipe_id}))
        })?;
        choice.name.clone_from(&recipe.name);
        recipes.push(recipe);
    }
    let hashes: Vec<&[u8]> = recipes.iter().map(|recipe| recipe.content_hash.as_slice()).collect();
    let mut lines = catalog::lines(tx, &hashes).await?;
    read_lines_with_ai(app, &recipes, &mut lines).await?;
    let cooking: Vec<Cooking> = recipes
        .iter()
        .zip(chosen.iter())
        .map(|(recipe, choice)| Cooking {
            recipe_id: recipe.id,
            recipe: &recipe.name,
            servings: recipe.servings.unwrap_or(1),
            target: choice.servings,
            lines: lines.get(&recipe.content_hash).map(Vec::as_slice).unwrap_or_default(),
        })
        .collect();
    let words = &app.catalog.words;
    let describe = |id: i16| {
        let group = snapshot.concepts.get(&id).and_then(|concept| words.groups.get(snapshot.name_of(concept.parent)));
        (snapshot.name_of(Some(id)).to_owned(), group.map_or("Bahan lain", |group| &group.aisle).to_owned())
    };
    Ok(grocery::build(&cooking, words, describe))
}

/// The local AI reads every ingredient line of the list. For a line the rules do not know, its answer names
/// the ingredient, shown as not checked. For a line the rules know, the rules decide, and a different reading
/// asks the user to check the recipe. The pipeline has usually asked already, so the answers are saved; only
/// new lines are asked about here, unknown ones first. Rules always read and scale the amount. If the AI is
/// slow or away, lines keep what the rules say.
async fn read_lines_with_ai(
    app: &Service,
    recipes: &[&Recipe],
    lines: &mut HashMap<Vec<u8>, Vec<StoredLine>>,
) -> Result<(), ApiError> {
    let readable = |line: &StoredLine| matches!(line.kind, LineKind::Item | LineKind::ToTaste | LineKind::Unresolved);
    // Unknown lines first: without an answer they cannot show an ingredient at all.
    let mut work: Vec<(Vec<u8>, usize, String, String, bool)> = Vec::new();
    for recipe in recipes {
        for (at, line) in lines.get(&recipe.content_hash).into_iter().flatten().enumerate().filter(|(_, l)| readable(l))
        {
            let unknown = line.kind == LineKind::Unresolved;
            work.push((recipe.content_hash.clone(), at, line.original.clone(), recipe.name.clone(), unknown));
        }
    }
    work.sort_by_key(|(.., unknown)| !unknown);
    let total: usize = recipes.iter().filter_map(|recipe| lines.get(&recipe.content_hash)).map(Vec::len).sum();
    let (ingredient_lines, unknown) = (work.len(), work.iter().filter(|(.., unknown)| *unknown).count());

    let names = if work.is_empty() { Vec::new() } else { suggest::ingredient_names(&app.pool).await? };
    let until = app.ai.deadline();
    let mut read: HashMap<String, Option<i16>> = HashMap::new();
    let (mut saved, mut asked, mut available) = (0, 0, true);
    let (mut agrees, mut disagrees, mut not_read, mut matched) = (0, 0, 0, 0);
    for (hash, at, original, recipe, is_unknown) in work {
        let text = normalize(&original);
        let answer = match read.get(&text) {
            Some(answer) => Some(*answer),
            None => {
                let answer = match suggest::known_name(&app.ai, &names, &original).await {
                    Some(known) => {
                        saved += 1;
                        Ok(known)
                    }
                    None if !available || asked >= MOST_AI_LINES => Err(NoAnswer::Unavailable),
                    None => {
                        asked += 1;
                        let answer =
                            suggest::name_line(&app.ai, &app.pool, &names, &original, &recipe, until, is_unknown).await;
                        available &= answer != Err(NoAnswer::Unavailable);
                        answer
                    }
                };
                let answer = answer.ok();
                if let Some(answer) = answer {
                    read.insert(text, answer);
                }
                answer
            }
        };
        let Some(answer) = answer else {
            not_read += 1;
            continue;
        };
        let line = &mut lines.get_mut(&hash).expect("the line was found above")[at];
        if is_unknown {
            if let Some(concept) = answer {
                *line = line.named_by_ai(concept, &app.catalog.words);
                matched += 1;
            }
        } else {
            line.ai_read = Some(answer);
            if answer == line.concept { agrees += 1 } else { disagrees += 1 }
        }
    }
    // One line for every list: how the AI read its lines, and where the answers came from.
    tracing::info!(
        event = "groceries.ai_read",
        lines = total,
        ingredient_lines,
        from_saved_ai_answers = saved,
        asked_ai_now = asked,
        ai_agrees_with_rules = agrees,
        ai_disagrees = disagrees,
        unknown,
        matched_by_ai = matched,
        not_read_by_ai = not_read,
        ai_available = available,
        ai_model = app.ai.ingredient_model(),
    );
    if matched > 0 {
        measure(&app.pool, "list_items_ai_matched", i64::from(matched)).await;
    }
    if disagrees > 0 {
        measure(&app.pool, "list_lines_ai_disagrees", i64::from(disagrees)).await;
    }
    Ok(())
}

struct Row {
    content: Content,
    status: String,
    note: Option<String>,
}

async fn store_items(tx: &mut PgConnection, list: Uuid, rows: &[Row]) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM grocery_item WHERE list_id = $1").bind(list).execute(&mut *tx).await?;
    for (number, row) in (1_i16..).zip(rows) {
        sqlx::query(
            "INSERT INTO grocery_item (list_id, item_number, content, status, note) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(list)
        .bind(number)
        .bind(Stored(&row.content))
        .bind(&row.status)
        .bind(&row.note)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

pub async fn create(
    State(app): State<App>,
    user: User,
    key: RequestKey,
    Body(request): Body<CreateList>,
) -> Result<Json<Value>, ApiError> {
    let name = check_name(&request.name)?;
    request.target_servings.map_or(Ok(()), check_servings)?;
    let snapshot = app.snapshot().await?;
    let mut tx = app.pool.begin().await?;
    if let Some(answer) = key.earlier_answer(&mut tx, &user).await? {
        return Ok(Json(answer));
    }
    let mut recipes = choose(&mut tx, &user, &request.selection, request.target_servings).await?;
    let (items, excluded) = build(&mut tx, &app, &snapshot, &mut recipes).await?;
    let sources = Sources { selection: request.selection, target_servings: request.target_servings, recipes, excluded };
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO grocery_list (owner_id, name, sources) VALUES ($1, $2, $3) RETURNING list_id")
            .bind(user.0)
            .bind(name)
            .bind(Stored(&sources))
            .fetch_one(&mut *tx)
            .await?;
    let rows: Vec<Row> = items.into_iter().map(new_row).collect();
    store_items(&mut tx, id, &rows).await?;
    let answer = view(&mut tx, &user, id).await?;
    key.remember(&mut tx, &user, &answer).await?;
    tx.commit().await?;
    measure(&app.pool, "lists_made", 0).await;
    let unknown = rows.iter().filter(|row| row.content.item.check_recipe).count();
    measure(&app.pool, "list_items_to_check", i64::try_from(unknown).unwrap_or(0)).await;
    tracing::info!(
        event = "groceries.made",
        recipes = sources.recipes.len(),
        excluded = sources.excluded.len(),
        items = rows.len(),
        to_check = unknown,
    );
    Ok(Json(answer))
}

fn new_row(item: Item) -> Row {
    Row { content: Content { item, changed: false, problem_reported: false }, status: "needed".into(), note: None }
}

async fn view(tx: &mut PgConnection, user: &User, id: Uuid) -> Result<Value, ApiError> {
    let (name, sources, created): (String, Stored<Sources>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("SELECT name, sources, created_at FROM grocery_list WHERE list_id = $1 AND owner_id = $2")
            .bind(id)
            .bind(user.0)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| ApiError::not_found("Daftar belanja"))?;
    let now = choose(tx, user, &sources.selection, sources.target_servings).await?;
    let same = |choice: &Chosen| (choice.meal_id, choice.recipe_id, choice.servings);
    let plan_changed = !now.iter().map(same).eq(sources.recipes.iter().map(same));
    let items: Vec<(i16, Value, String, Option<String>)> = sqlx::query_as(
        "SELECT item_number, content, status, note FROM grocery_item WHERE list_id = $1 ORDER BY item_number",
    )
    .bind(id)
    .fetch_all(tx)
    .await?;
    let items: Vec<Value> = items
        .into_iter()
        .map(|(number, mut item, status, note)| {
            item["id"] = json!(number);
            item["status"] = json!(status);
            item["note"] = json!(note);
            item
        })
        .collect();
    Ok(json!({
        "id": id, "name": name, "createdAt": created, "targetServings": sources.target_servings,
        "recipes": sources.recipes, "excluded": sources.excluded, "planChanged": plan_changed, "items": items,
    }))
}

pub async fn list(State(app): State<App>, user: User) -> Result<Json<Value>, ApiError> {
    let rows: Vec<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id', list_id, 'name', name, 'createdAt', created_at,
                    'recipes', jsonb_array_length(sources->'recipes'),
                    'needed', (SELECT count(*) FROM grocery_item i WHERE i.list_id = l.list_id AND status = 'needed'))
         FROM grocery_list l WHERE owner_id = $1 ORDER BY created_at DESC LIMIT 100",
    )
    .bind(user.0)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(json!({"lists": rows})))
}

pub async fn read(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    Ok(Json(view(&mut *app.pool.acquire().await?, &user, id).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    name: String,
}

pub async fn rename(
    State(app): State<App>,
    user: User,
    Path(id): Path<Uuid>,
    Body(request): Body<Rename>,
) -> Result<Json<Value>, ApiError> {
    sqlx::query("UPDATE grocery_list SET name = $3 WHERE list_id = $1 AND owner_id = $2")
        .bind(id)
        .bind(user.0)
        .bind(check_name(&request.name)?)
        .execute(&app.pool)
        .await?;
    read(State(app), user, Path(id)).await
}

pub async fn delete(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<StatusCode, ApiError> {
    let removed = sqlx::query("DELETE FROM grocery_list WHERE list_id = $1 AND owner_id = $2")
        .bind(id)
        .bind(user.0)
        .execute(&app.pool)
        .await?;
    if removed.rows_affected() == 0 { Err(ApiError::not_found("Daftar belanja")) } else { Ok(StatusCode::NO_CONTENT) }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateItem {
    status: Option<String>,
    /// An empty note removes it.
    note: Option<String>,
    #[serde(default)]
    report_problem: bool,
}

pub async fn update_item(
    State(app): State<App>,
    user: User,
    Path((list, item)): Path<(Uuid, i16)>,
    Body(change): Body<UpdateItem>,
) -> Result<StatusCode, ApiError> {
    if change.status.as_deref().is_some_and(|status| !["needed", "owned"].contains(&status)) {
        return Err(ApiError::invalid("Status bahan harus \"needed\" atau \"owned\""));
    }
    let note = change.note.as_deref().map(str::trim);
    if note.is_some_and(|note| note.chars().count() > 200) {
        return Err(ApiError::invalid("Catatan paling panjang 200 karakter"));
    }
    let updated = sqlx::query(
        "UPDATE grocery_item i SET status = coalesce($4, status),
             note = CASE WHEN $5::text IS NULL THEN note ELSE nullif($5, '') END,
             content = CASE WHEN $6 THEN content || '{\"problemReported\": true}' ELSE content END
         FROM grocery_list l WHERE l.list_id = i.list_id AND l.owner_id = $1 AND i.list_id = $2 AND item_number = $3",
    )
    .bind(user.0)
    .bind(list)
    .bind(item)
    .bind(&change.status)
    .bind(note)
    .bind(change.report_problem)
    .execute(&app.pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::not_found("Bahan"));
    }
    if change.report_problem {
        measure(&app.pool, "amount_problems", 0).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Rebuilds the list from the current plan. Ticks and notes stay with items whose identity is the
/// same, but an item is needed again if its amount went up.
pub async fn refresh(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let mut tx = app.pool.begin().await?;
    let mut sources: Sources = sqlx::query_scalar::<_, Stored<Sources>>(
        "SELECT sources FROM grocery_list WHERE list_id = $1 AND owner_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(user.0)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::not_found("Daftar belanja"))?
    .0;
    sources.recipes = choose(&mut tx, &user, &sources.selection, sources.target_servings).await?;
    let (items, excluded) = build(&mut tx, &app, &snapshot, &mut sources.recipes).await?;
    sources.excluded = excluded;

    let old: Vec<(Stored<Content>, String, Option<String>)> =
        sqlx::query_as("SELECT content, status, note FROM grocery_item WHERE list_id = $1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    let mut old: HashMap<String, Row> = old
        .into_iter()
        .map(|(content, status, note)| (content.0.item.key.clone(), Row { content: content.0, status, note }))
        .collect();
    let rows: Vec<Row> = items
        .into_iter()
        .map(|item| {
            let Some(before) = old.remove(&item.key) else { return new_row(item) };
            let more = grocery::needs_more(&before.content.item, &item, &app.catalog.words);
            Row {
                status: if more { "needed".into() } else { before.status },
                note: before.note,
                content: Content { item, changed: more, problem_reported: before.content.problem_reported },
            }
        })
        .collect();
    store_items(&mut tx, id, &rows).await?;
    sqlx::query("UPDATE grocery_list SET sources = $2 WHERE list_id = $1")
        .bind(id)
        .bind(Stored(&sources))
        .execute(&mut *tx)
        .await?;
    let answer = view(&mut tx, &user, id).await?;
    tx.commit().await?;
    Ok(Json(answer))
}

pub async fn text(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<impl IntoResponse, ApiError> {
    let name: String = sqlx::query_scalar("SELECT name FROM grocery_list WHERE list_id = $1 AND owner_id = $2")
        .bind(id)
        .bind(user.0)
        .fetch_optional(&app.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("Daftar belanja"))?;
    let needed: Vec<(Stored<Content>, Option<String>)> = sqlx::query_as(
        "SELECT content, note FROM grocery_item WHERE list_id = $1 AND status = 'needed' ORDER BY item_number",
    )
    .bind(id)
    .fetch_all(&app.pool)
    .await?;
    let text = grocery::to_text(&name, needed.iter().map(|(content, note)| (&content.item, note.as_deref())));
    Ok(([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text))
}

//! Plans that are not saved yet, and the conversation about them. A conversation has the same
//! identifier as its plan.

use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{Days, Local, NaiveDate};
use rand::{rngs::StdRng, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgExecutor, types::Json as Stored};
use uuid::Uuid;

use super::{ApiError, App, Body, RequestKey, Service, User, measure};
use crate::{
    ai::Task,
    catalog::{Recipe, Snapshot},
    planner::{
        self, alternatives, capacity,
        changes::{
            Action, ActionKind, ChosenBy, Context, Draft, Meal, Plan, State as PlanState, Step, apply_words, not_known,
        },
        criteria::{Criteria, Filter},
        fill::{Day, fill},
        matching, rank, vary,
    },
};

const LONGEST_MESSAGE: usize = 500;
const REMEMBERED_MESSAGES: usize = 6;
const MOST_CARDS: usize = 40;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanRequest {
    start_date: Option<NaiveDate>,
    days: i16,
    /// Replace the menu of this plan, which keeps its conversation and its undo steps.
    plan_id: Option<Uuid>,
    #[serde(default)]
    ingredients: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
    nutrition: Option<String>,
    #[serde(default)]
    products: Vec<String>,
    max_minutes: Option<i16>,
    min_minutes: Option<i16>,
    #[serde(default)]
    not_spicy: bool,
    #[serde(default)]
    allow_repeats: bool,
    wish: Option<String>,
}

impl PlanRequest {
    fn check(self) -> Result<(NaiveDate, i16, Criteria, Option<Uuid>), ApiError> {
        check_days(self.days)?;
        let lists = [&self.ingredients, &self.categories, &self.products];
        if lists.iter().any(|list| list.len() > 20) || self.wish.as_ref().is_some_and(|wish| wish.chars().count() > 200)
        {
            return Err(ApiError::invalid("Pilihan terlalu banyak atau terlalu panjang"));
        }
        let criteria = Criteria {
            ingredients: self.ingredients,
            categories: self.categories,
            nutrition: self.nutrition,
            products: self.products,
            max_minutes: self.max_minutes,
            min_minutes: self.min_minutes,
            not_spicy: self.not_spicy,
            allow_repeats: self.allow_repeats,
            wish: self.wish.map(|wish| wish.trim().to_owned()).filter(|wish| !wish.is_empty()),
        };
        Ok((check_date(self.start_date.unwrap_or_else(today))?, self.days, criteria, self.plan_id))
    }
}

fn check_days(days: i16) -> Result<(), ApiError> {
    if [1, 3, 7].contains(&days) { Ok(()) } else { Err(ApiError::invalid("Pilih 1, 3, atau 7 hari")) }
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

pub fn check_date(date: NaiveDate) -> Result<NaiveDate, ApiError> {
    let today = today();
    if date < today {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DATE_PAST",
            "Pilih hari ini atau tanggal sesudahnya",
        ));
    }
    if date > today + Days::new(366) {
        return Err(ApiError::invalid("Pilih tanggal dalam satu tahun ke depan"));
    }
    Ok(date)
}

fn known(criteria: &Criteria, snapshot: &Snapshot) -> Result<Filter, ApiError> {
    criteria.filter(snapshot).map_err(|unknown| {
        ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "UNKNOWN_CHOICE", not_known(&unknown))
            .with(json!({"unknown": unknown.0}))
    })
}

// ---------------------------------------------------------------- storage

struct Saved {
    id: Uuid,
    revision: i32,
    plan: Plan,
}

impl Saved {
    async fn load(database: impl PgExecutor<'_>, user: &User, id: Uuid) -> Result<Self, ApiError> {
        type Row = (NaiveDate, i16, Stored<Criteria>, Stored<Draft>, Option<Stored<Vec<PlanState>>>, i32);
        let row: Option<Row> = sqlx::query_as(
            "SELECT start_date, days, criteria, meals, undo, revision FROM proposal WHERE proposal_id = $1 AND owner_id = $2",
        )
        .bind(id)
        .bind(user.0)
        .fetch_optional(database)
        .await?;
        let (start_date, requested_days, criteria, draft, undo, revision) =
            row.ok_or_else(|| ApiError::not_found("Rencana"))?;
        let state = PlanState { start_date, requested_days, criteria: criteria.0, draft: draft.0 };
        Ok(Self { id, revision, plan: Plan { state, undo: undo.map(|undo| undo.0).unwrap_or_default() } })
    }

    /// Refuses to overwrite a change made meanwhile, for example in another tab.
    async fn update(&mut self, tx: &mut PgConnection, snapshot: &Snapshot) -> Result<(), ApiError> {
        let state = &self.plan.state;
        let updated = sqlx::query(
            "UPDATE proposal SET start_date = $3, days = $4, criteria = $5, meals = $6, undo = $7, catalog_version = $8,
                 revision = revision + 1, updated_at = now() WHERE proposal_id = $1 AND revision = $2",
        )
        .bind(self.id)
        .bind(self.revision)
        .bind(state.start_date)
        .bind(state.requested_days)
        .bind(Stored(&state.criteria))
        .bind(Stored(&state.draft))
        .bind(Stored(&self.plan.undo))
        .bind(snapshot.version)
        .execute(tx)
        .await?;
        if updated.rows_affected() == 0 {
            return Err(ApiError::conflict(
                "PLAN_CHANGED",
                "Rencana ini sudah diubah di tempat lain. Muat ulang, lalu coba lagi",
            ));
        }
        self.revision += 1;
        Ok(())
    }

    async fn insert(
        tx: &mut PgConnection,
        user: &User,
        state: PlanState,
        snapshot: &Snapshot,
    ) -> Result<Self, ApiError> {
        let id = sqlx::query_scalar(
            "INSERT INTO proposal (owner_id, start_date, days, catalog_version, criteria, meals)
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING proposal_id",
        )
        .bind(user.0)
        .bind(state.start_date)
        .bind(state.requested_days)
        .bind(snapshot.version)
        .bind(Stored(&state.criteria))
        .bind(Stored(&state.draft))
        .fetch_one(tx)
        .await?;
        Ok(Self { id, revision: 1, plan: Plan { state, undo: Vec::new() } })
    }

    async fn view(&self, database: impl PgExecutor<'_>, user: &User, snapshot: &Snapshot) -> Result<Value, ApiError> {
        let state = &self.plan.state;
        let days = planned_days(database, user, state.start_date, state.requested_days).await?;
        // Names that were known when the plan was made can leave the catalog later.
        let filter = state.criteria.filter(snapshot).ok();
        let recipes = filter.as_ref().map(|filter| matching(snapshot, filter)).unwrap_or_default();
        let requested: usize = days.iter().map(|day| day.free).sum();
        let empty: Vec<Meal> = Vec::new();
        let shown: Vec<Value> = days
            .iter()
            .enumerate()
            .map(|(at, day)| {
                let meals = state.draft.days.get(at).unwrap_or(&empty);
                let recipes: Vec<Value> = meals
                    .iter()
                    .map(|meal| match snapshot.ready(meal.recipe) {
                        Some(recipe) => json!({
                            "id": recipe.id, "name": recipe.name, "minutes": recipe.minutes, "servings": recipe.servings,
                            "matched": meal.only.as_ref().unwrap_or(&state.criteria).matched(recipe, snapshot),
                            "available": true, "alreadyPlanned": day.existing.contains(&recipe.id),
                        }),
                        None => json!({"id": meal.recipe, "name": "Sudah tidak tersedia", "available": false}),
                    })
                    .collect();
                json!({
                    "date": date_of(state.start_date, at), "existingMeals": day.existing.len(),
                    "emptyPlaces": day.free.saturating_sub(recipes.len()), "recipes": recipes,
                })
            })
            .collect();
        let offers =
            filter.as_ref().map(|filter| alternatives(snapshot, &state.criteria, filter, &days)).unwrap_or_default();
        Ok(json!({
            "id": self.id, "revision": self.revision, "startDate": state.start_date, "requestedDays": state.requested_days,
            "criteria": state.criteria, "matches": recipes.len(), "requested": requested,
            "filled": state.draft.days.iter().map(Vec::len).sum::<usize>(),
            "chosenBy": state.draft.chosen_by, "wishMet": state.draft.wish_met, "days": shown,
            "lastChanged": state.draft.last.map(|(day, place)| json!({"day": day + 1, "place": place + 1})),
            "canUndo": !self.plan.undo.is_empty(), "alternatives": offers,
        }))
    }
}

pub fn date_of(start: NaiveDate, day: usize) -> NaiveDate {
    start + Days::new(day as u64)
}

async fn planned_days(
    database: impl PgExecutor<'_>,
    user: &User,
    start: NaiveDate,
    days: i16,
) -> Result<Vec<Day>, ApiError> {
    let count = usize::try_from(days).unwrap_or(0);
    let rows: Vec<(NaiveDate, i32)> = sqlx::query_as(
        "SELECT planned_on, recipe_id FROM planned_meal WHERE owner_id = $1 AND planned_on BETWEEN $2 AND $3",
    )
    .bind(user.0)
    .bind(start)
    .bind(date_of(start, count))
    .fetch_all(database)
    .await?;
    let mut existing: HashMap<NaiveDate, HashSet<i32>> = HashMap::new();
    for (date, recipe) in rows {
        existing.entry(date).or_default().insert(recipe);
    }
    Ok((0..count).map(|day| Day::new(existing.remove(&date_of(start, day)).unwrap_or_default())).collect())
}

/// The recipes a user chose for one day of a plan.
pub async fn recipes_of_day(
    database: impl PgExecutor<'_>,
    user: &User,
    id: Uuid,
) -> Result<(NaiveDate, Vec<Vec<i32>>), ApiError> {
    let saved = Saved::load(database, user, id).await?;
    let days = saved.plan.state.draft.days.iter().map(|meals| meals.iter().map(|meal| meal.recipe).collect()).collect();
    Ok((saved.plan.state.start_date, days))
}

// ---------------------------------------------------------------- making a menu

#[derive(Serialize)]
struct MenuRequest<'a> {
    places: Vec<usize>,
    wish: Option<&'a str>,
    recipes: Vec<Card<'a>>,
}

#[derive(Serialize)]
struct Card<'a> {
    number: usize,
    card: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MenuAnswer {
    days: Vec<Vec<usize>>,
}

async fn propose(
    app: &Service,
    user: &User,
    snapshot: &Snapshot,
    criteria: &Criteria,
    start: NaiveDate,
    days: i16,
    until: Instant,
) -> Result<Draft, ApiError> {
    let filter = known(criteria, snapshot)?;
    let places = planned_days(&app.pool, user, start, days).await?;
    let needed: usize = places.iter().map(|day| day.free).sum();
    let mut recipes = matching(snapshot, &filter);
    let mut random: StdRng = rand::make_rng();
    recipes.shuffle(&mut random);

    let mut wish_met = None;
    if let Some(wish) = &criteria.wish
        && let Some(vector) = wish_vector(app, wish, until).await
    {
        let close;
        (recipes, close) = rank(&recipes, &vector, app.closest_needed);
        wish_met = Some(close);
        if !close {
            measure(&app.pool, "wish_without_close_match", 0).await;
        }
    }
    let shortlist = (needed * 2).min(MOST_CARDS).min(recipes.len());
    recipes[..shortlist].shuffle(&mut random);

    let choices = if needed > 0 && shortlist > 0 {
        choose_menu(app, criteria, &places, &recipes[..shortlist], until).await
    } else {
        None
    };
    let filled = fill(&recipes, &places, choices.as_ref().map_or(&[], |(choices, _)| choices), criteria.allow_repeats);
    if let Some((_, reply)) = &choices {
        app.ai.record(Task::Menu, reply, filled.corrected).await;
    }
    let mut menu = filled.places;
    if recipes.len() > needed {
        let previous = previous_recipes(app, user, criteria, days).await?;
        vary(&mut menu, &previous, &recipes, &places);
    }
    let to_meal = |recipe: i32| Meal { recipe, only: None };
    measure(&app.pool, "plans_started", 0).await;
    if capacity(&recipes, &places, false) < needed {
        measure(&app.pool, "too_few_recipes", 0).await;
    }
    let chosen_by = if filled.kept > 0 { ChosenBy::LocalAi } else { ChosenBy::Basic };
    crate::metrics::plan(&format!("{chosen_by:?}"), filled.corrected && filled.kept > 0);
    tracing::info!(
        event = "plan.made", days, meals = needed, matching = recipes.len(), chosen_by = ?chosen_by,
        ai_kept = filled.kept, corrected = filled.corrected, wish = criteria.wish.is_some(), wish_met,
    );
    Ok(Draft {
        days: menu.into_iter().map(|day| day.into_iter().map(to_meal).collect()).collect(),
        last: None,
        chosen_by,
        wish_met,
    })
}

/// The local AI sees only short cards of matching recipes, under numbers made for this request.
async fn choose_menu(
    app: &Service,
    criteria: &Criteria,
    places: &[Day],
    recipes: &[&Recipe],
    until: Instant,
) -> Option<(Vec<Vec<i32>>, crate::ai::Reply<()>)> {
    let request = MenuRequest {
        places: places.iter().map(|day| day.free).collect(),
        wish: criteria.wish.as_deref(),
        recipes: (1..).zip(recipes).map(|(number, recipe)| Card { number, card: &recipe.card }).collect(),
    };
    let reply = app.ai.ask::<MenuAnswer>(Task::Menu, request.places.iter().sum(), &request, until).await.ok()?;
    // A number that was not offered becomes 0, which no recipe has, so the checker refuses it.
    let recipe = |number: usize| number.checked_sub(1).and_then(|at| recipes.get(at)).map_or(0, |recipe| recipe.id);
    let choices = reply.answer.days.iter().map(|day| day.iter().map(|number| recipe(*number)).collect()).collect();
    Some((choices, reply.without_answer()))
}

/// The same wish gives the same vector, so it is kept under a hash. The words are not stored.
async fn wish_vector(app: &Service, wish: &str, until: Instant) -> Option<Vec<f32>> {
    let key = Sha256::digest(format!("wish\n{}\n{}", app.ai.embedding_model(), wish.to_lowercase()));
    if let Some(saved) = app.ai.cached(&key).await {
        app.ai.record_cached(Task::Embedding).await;
        return serde_json::from_value(saved).ok();
    }
    let vector: Vec<f32> =
        app.ai.embed("query", &[wish.to_owned()], until).await.ok()?.remove(0).iter().map(|v| v.to_f32()).collect();
    app.ai.remember(&key, Task::Embedding, &json!(vector)).await;
    Some(vector)
}

async fn previous_recipes(
    app: &Service,
    user: &User,
    criteria: &Criteria,
    days: i16,
) -> Result<HashSet<i32>, ApiError> {
    let draft: Option<Stored<Draft>> = sqlx::query_scalar(
        "SELECT meals FROM proposal WHERE owner_id = $1 AND criteria = $2 AND days = $3 ORDER BY updated_at DESC LIMIT 1",
    )
    .bind(user.0)
    .bind(Stored(criteria))
    .bind(days)
    .fetch_optional(&app.pool)
    .await?;
    Ok(draft.map(|draft| draft.0.days.iter().flatten().map(|meal| meal.recipe).collect()).unwrap_or_default())
}

// ---------------------------------------------------------------- endpoints

pub async fn matches(
    State(app): State<App>,
    user: User,
    Body(request): Body<PlanRequest>,
) -> Result<Json<Value>, ApiError> {
    let (start, days, criteria, _) = request.check()?;
    let snapshot = app.snapshot().await?;
    let filter = known(&criteria, &snapshot)?;
    let places = planned_days(&app.pool, &user, start, days).await?;
    let recipes = matching(&snapshot, &filter);
    Ok(Json(json!({
        "matches": recipes.len(),
        "requested": places.iter().map(|day| day.free).sum::<usize>(),
        "canFill": capacity(&recipes, &places, criteria.allow_repeats),
        "alternatives": alternatives(&snapshot, &criteria, &filter, &places),
    })))
}

pub async fn create(
    State(app): State<App>,
    user: User,
    key: RequestKey,
    Body(request): Body<PlanRequest>,
) -> Result<Json<Value>, ApiError> {
    let (start_date, requested_days, criteria, plan_id) = request.check()?;
    let snapshot = app.snapshot().await?;
    let existing = match plan_id {
        Some(id) => Some(Saved::load(&app.pool, &user, id).await?),
        None => None,
    };
    let draft = propose(&app, &user, &snapshot, &criteria, start_date, requested_days, app.ai.deadline()).await?;
    let state = PlanState { start_date, requested_days, criteria, draft };
    // The AI answers before the transaction starts, so no connection waits for it.
    let mut tx = app.pool.begin().await?;
    if let Some(answer) = key.earlier_answer(&mut tx, &user).await? {
        return Ok(Json(answer));
    }
    let saved = match existing {
        Some(mut saved) => {
            saved.plan.replace(state);
            saved.update(&mut tx, &snapshot).await?;
            saved
        }
        None => Saved::insert(&mut tx, &user, state, &snapshot).await?,
    };
    let answer = saved.view(&mut *tx, &user, &snapshot).await?;
    key.remember(&mut tx, &user, &answer).await?;
    tx.commit().await?;
    Ok(Json(answer))
}

pub async fn read(State(app): State<App>, user: User, Path(id): Path<Uuid>) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    Ok(Json(Saved::load(&app.pool, &user, id).await?.view(&app.pool, &user, &snapshot).await?))
}

/// Carries out one action from a button. It never needs the chat model.
pub async fn change(
    State(app): State<App>,
    user: User,
    Path(id): Path<Uuid>,
    Body(action): Body<Action>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let mut saved = Saved::load(&app.pool, &user, id).await?;
    let outcome = carry_out(&app, &user, &snapshot, &mut saved, &action, app.ai.deadline()).await?;
    if outcome.changed {
        let mut tx = app.pool.begin().await?;
        saved.update(&mut tx, &snapshot).await?;
        tx.commit().await?;
    }
    Ok(Json(outcome.answer(&saved.view(&app.pool, &user, &snapshot).await?, &action)))
}

pub async fn undo(state: State<App>, user: User, id: Path<Uuid>) -> Result<Json<Value>, ApiError> {
    let action = serde_json::from_value(json!({"action": "undo"})).map_err(anyhow::Error::from)?;
    change(state, user, id, Body(action)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartConversation {
    plan_id: Option<Uuid>,
}

pub async fn start_conversation(
    State(app): State<App>,
    user: User,
    Body(request): Body<StartConversation>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = app.snapshot().await?;
    let mut tx = app.pool.begin().await?;
    let saved = match request.plan_id {
        Some(id) => Saved::load(&mut *tx, &user, id).await?,
        None => {
            let state = PlanState {
                start_date: today(),
                requested_days: 3,
                criteria: Criteria::default(),
                draft: Draft::default(),
            };
            Saved::insert(&mut tx, &user, state, &snapshot).await?
        }
    };
    sqlx::query("INSERT INTO conversation (proposal_id) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(saved.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"id": saved.id, "plan": saved.view(&app.pool, &user, &snapshot).await?})))
}

pub async fn delete_conversation(
    State(app): State<App>,
    user: User,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    Saved::load(&app.pool, &user, id).await?;
    sqlx::query("DELETE FROM conversation WHERE proposal_id = $1").bind(id).execute(&app.pool).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendMessage {
    text: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Remembered {
    role: String,
    text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionRequest<'a> {
    message: &'a str,
    plan: Vec<Vec<&'a str>>,
    criteria: &'a Criteria,
    last_changed: Option<Value>,
    recent_messages: &'a [Remembered],
}

pub async fn message(
    State(app): State<App>,
    user: User,
    Path(id): Path<Uuid>,
    Body(request): Body<SendMessage>,
) -> Result<Json<Value>, ApiError> {
    let text = request.text.trim();
    if text.is_empty() || text.chars().count() > LONGEST_MESSAGE {
        return Err(ApiError::invalid(format!("Tulis pesan 1 sampai {LONGEST_MESSAGE} karakter")));
    }
    let snapshot = app.snapshot().await?;
    let mut saved = Saved::load(&app.pool, &user, id).await?;
    let mut messages: Vec<Remembered> =
        sqlx::query_scalar::<_, Stored<Vec<Remembered>>>("SELECT messages FROM conversation WHERE proposal_id = $1")
            .bind(id)
            .fetch_optional(&app.pool)
            .await?
            .ok_or_else(|| ApiError::not_found("Percakapan"))?
            .0;

    let state = &saved.plan.state;
    let name = |recipe: i32| snapshot.recipe(recipe).map_or("", |recipe| recipe.name.as_str());
    let question = ActionRequest {
        message: text,
        plan: state.draft.days.iter().map(|day| day.iter().map(|meal| name(meal.recipe)).collect()).collect(),
        criteria: &state.criteria,
        last_changed: state.draft.last.map(|(day, place)| json!({"day": day + 1, "place": place + 1})),
        recent_messages: &messages,
    };
    let until = app.ai.deadline();
    let Ok(reply) = app.ai.ask::<Action>(Task::Action, 1, &question, until).await else {
        crate::metrics::chat(false);
        tracing::warn!(event = "chat.answered", ai = false, "the local AI did not answer; the buttons still work");
        return Ok(Json(json!({
            "reply": "AI lokal sedang tidak tersedia. Tombol tetap berfungsi: pilih kriteria, ganti masakan, dan simpan.",
            "aiAvailable": false, "changed": false, "plan": saved.view(&app.pool, &user, &snapshot).await?,
        })));
    };
    app.ai.record(Task::Action, &reply, false).await;
    let mut action = reply.answer;
    if matches!(action.action, ActionKind::MakePlan | ActionKind::SwapMeal | ActionKind::AdjustMeal) {
        apply_words(text, &snapshot, &app.catalog.words, &mut action);
    }
    let outcome = carry_out(&app, &user, &snapshot, &mut saved, &action, until).await?;

    messages.push(Remembered { role: "user".into(), text: text.into() });
    messages.push(Remembered { role: "assistant".into(), text: outcome.reply.clone() });
    messages.drain(..messages.len().saturating_sub(REMEMBERED_MESSAGES));
    let mut tx = app.pool.begin().await?;
    if outcome.changed {
        saved.update(&mut tx, &snapshot).await?;
    }
    sqlx::query("UPDATE conversation SET messages = $2, updated_at = now() WHERE proposal_id = $1")
        .bind(id)
        .bind(Stored(&messages))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    measure(&app.pool, "chat_messages", 0).await;
    crate::metrics::chat(true);
    tracing::info!(
        event = "chat.answered", ai = true, action = ?action.action, changed = outcome.changed,
        to_confirm = outcome.confirm.is_some(), remembered = messages.len(),
    );
    Ok(Json(outcome.answer(&saved.view(&app.pool, &user, &snapshot).await?, &action)))
}

struct Outcome {
    reply: String,
    changed: bool,
    /// What the user must confirm. Nothing saved is ever changed by a message alone.
    confirm: Option<Value>,
}

impl Outcome {
    fn answer(self, plan: &Value, action: &Action) -> Value {
        json!({
            "reply": self.reply, "action": action.action, "understood": action, "changed": self.changed, "confirm": self.confirm,
            "aiAvailable": true, "plan": plan,
        })
    }
}

async fn carry_out(
    app: &Service,
    user: &User,
    snapshot: &Snapshot,
    saved: &mut Saved,
    action: &Action,
    until: Instant,
) -> Result<Outcome, ApiError> {
    let say = |reply: String| Outcome { reply, changed: false, confirm: None };
    if let Some(days) = action.days {
        check_days(days)?;
    }
    let state = &saved.plan.state;
    let places = planned_days(&app.pool, user, state.start_date, state.requested_days).await?;
    let swaps = matches!(action.action, ActionKind::SwapMeal | ActionKind::AdjustMeal);
    let vector = match &action.wish {
        Some(wish) if swaps => wish_vector(app, wish, until).await,
        _ => None,
    };
    let context = Context { snapshot, days: &places, wish: vector.as_deref(), closest_needed: app.closest_needed };
    let step = saved.plan.act(action, &context, &mut rand::make_rng::<StdRng>());
    Ok(match step {
        Step::Say(reply) => say(reply),
        Step::Changed(reply) => {
            let name = match action.action {
                ActionKind::Undo => "undo",
                ActionKind::SwapMeal | ActionKind::AdjustMeal => "swaps",
                _ => "other_changes",
            };
            measure(&app.pool, name, 0).await;
            Outcome { reply, changed: true, confirm: None }
        }
        Step::ConfirmSave => {
            Outcome { confirm: Some(json!({"action": "save_plan"})), ..say("Simpan rencana ini ke kalender?".into()) }
        }
        Step::ConfirmGroceryList(servings) => Outcome {
            confirm: Some(json!({"action": "make_grocery_list", "servings": servings})),
            ..say("Simpan rencana ini dan buat daftar belanjanya?".into())
        },
        Step::Propose(criteria, requested_days) => {
            if let Err(unknown) = criteria.filter(snapshot) {
                measure(&app.pool, "unknown_words", 0).await;
                return Ok(say(not_known(&unknown)));
            }
            let start_date = saved.plan.state.start_date.max(today());
            let draft = propose(app, user, snapshot, &criteria, start_date, requested_days, until).await?;
            let places = planned_days(&app.pool, user, start_date, requested_days).await?;
            let reply = proposed(&criteria, &draft, places.iter().map(|day| day.free).sum());
            saved.plan.replace(PlanState { start_date, requested_days, criteria, draft });
            Outcome { reply, changed: true, confirm: None }
        }
    })
}

fn proposed(criteria: &Criteria, draft: &Draft, needed: usize) -> String {
    let filled: usize = draft.days.iter().map(Vec::len).sum();
    let what = planner::changes::described(criteria);
    let mut reply = match filled {
        0 => format!("Tidak ada resep yang cocok dengan {what}. Pilih salah satu perubahan di bawah."),
        _ if filled < needed => {
            format!(
                "Hanya ada {filled} masakan dari {needed} yang dibutuhkan untuk {what}. Pilih salah satu perubahan di bawah."
            )
        }
        _ => format!("Ini rencana {} hari dengan {what}.", draft.days.len()),
    };
    if draft.wish_met == Some(false) && filled > 0 {
        reply.push_str(
            " Tidak ada resep yang benar-benar dekat dengan keinginan Anda, jadi ini hanya memenuhi pilihan lainnya.",
        );
    }
    if draft.chosen_by == ChosenBy::Basic && filled > 0 {
        reply.push_str(" Dibuat dengan cara dasar, karena AI lokal tidak menjawab tepat waktu.");
    }
    reply
}

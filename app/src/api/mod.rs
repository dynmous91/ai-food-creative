//! The HTTP interface. Every query that touches user data is limited to the signed-in user.

mod groceries;
mod meals;
mod options;
mod plans;
mod review;
pub mod upkeep;

use std::{path::PathBuf, sync::Arc, time::Instant};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, MatchedPath, Request, rejection::JsonRejection},
    http::{HeaderName, HeaderValue, StatusCode, header, request::Parts},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};
use tracing::Instrument;
use uuid::Uuid;

use crate::{
    ai::Ai,
    catalog::{Catalog, Snapshot},
};

const LARGEST_BODY: usize = 64 * 1024;
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                      img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub struct Service {
    pub pool: PgPool,
    pub ai: Ai,
    pub catalog: Catalog,
    /// Below this similarity, a recipe does not count as close to a wish.
    pub closest_needed: f32,
    /// Test users on this machine. Real use needs the client platform's signed identity instead.
    pub demo_users: u32,
}

pub type App = Arc<Service>;

impl Service {
    async fn snapshot(&self) -> Result<Arc<Snapshot>, ApiError> {
        self.catalog
            .snapshot()
            .await?
            .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "NO_CATALOG", "Katalog resep belum siap"))
    }
}

/// What users reach.
pub fn public(app: App, pages: Option<PathBuf>) -> Router {
    let routes = Router::new()
        .route("/v1/options", get(options::options))
        .route("/v1/ingredients", get(options::ingredients))
        .route("/v1/recipes", get(options::recipes))
        .route("/v1/recipes/{id}", get(options::recipe))
        .route("/v1/plans/matches", post(plans::matches))
        .route("/v1/plans", post(plans::create))
        .route("/v1/plans/{id}", get(plans::read))
        .route("/v1/plans/{id}/changes", post(plans::change))
        .route("/v1/conversations", post(plans::start_conversation))
        .route("/v1/conversations/{id}", axum::routing::delete(plans::delete_conversation))
        .route("/v1/conversations/{id}/messages", post(plans::message))
        .route("/v1/conversations/{id}/undo", post(plans::undo))
        .route("/v1/meals", get(meals::list).post(meals::create))
        .route("/v1/meals/{id}", patch(meals::update).delete(meals::delete))
        .route("/v1/grocery-lists", get(groceries::list).post(groceries::create))
        .route("/v1/grocery-lists/{id}", get(groceries::read).patch(groceries::rename).delete(groceries::delete))
        .route("/v1/grocery-lists/{id}/items/{item}", patch(groceries::update_item))
        .route("/v1/grocery-lists/{id}/refresh", post(groceries::refresh))
        .route("/v1/grocery-lists/{id}/text", get(groceries::text))
        .route("/v1/me", axum::routing::delete(meals::delete_user))
        .route("/health", get(health));
    finish(routes, app, pages.map(|pages| (pages.clone(), pages.join("index.html"))))
}

/// Review and operation. It listens on its own address, which must stay private.
pub fn private(app: App, pages: Option<PathBuf>) -> Router {
    let routes = Router::new()
        .route("/review/v1/lines", get(review::lines))
        .route("/review/v1/decisions", post(review::decide))
        .route("/review/v1/ingredients", get(options::ingredients))
        .route("/review/v1/status", get(review::status))
        .route("/metrics", get(metrics));
    finish(routes, app, pages.map(|pages| (pages.clone(), pages.join("review.html"))))
}

fn finish(routes: Router<App>, app: App, pages: Option<(PathBuf, PathBuf)>) -> Router {
    let mut router =
        routes.layer(DefaultBodyLimit::max(LARGEST_BODY)).layer(middleware::from_fn(log_request)).with_state(app);
    if let Some((directory, start)) = pages {
        router = router.route_service("/", ServeFile::new(start)).fallback_service(ServeDir::new(directory));
    }
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
    ] {
        router = router.layer(SetResponseHeaderLayer::overriding(name, HeaderValue::from_static(value)));
    }
    router
}

/// One line for each request: the route pattern (never ids or text), status and time. Every line logged while the
/// request runs carries the same short request id, so the steps of one request can be followed.
async fn log_request(request: Request, next: Next) -> Response {
    let began = Instant::now();
    let method = request.method().clone();
    let route = request.extensions().get::<MatchedPath>().map(|path| path.as_str().to_owned());
    let id = Uuid::new_v4().simple().to_string()[..8].to_owned();
    let response = next.run(request).instrument(tracing::info_span!("request", id)).await;
    let (status, took) = (response.status().as_u16(), began.elapsed());
    let ms = took.as_millis();
    if let Some(route) = route.as_deref().filter(|route| *route != "/metrics") {
        crate::metrics::http(method.as_str(), route, status, took);
    }
    match route.as_deref() {
        None | Some("/health" | "/metrics") => {
            tracing::debug!(event = "http", request = id, %method, route, status, ms)
        }
        Some(route) if status >= 500 => tracing::error!(event = "http", request = id, %method, route, status, ms),
        Some(route) => tracing::info!(event = "http", request = id, %method, route, status, ms),
    }
    response
}

async fn health(axum::extract::State(app): axum::extract::State<App>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"status": "ok", "catalogVersion": app.snapshot().await?.version})))
}

/// Prometheus reads this. Private address only: it names the catalog and AI use, never users.
async fn metrics(axum::extract::State(app): axum::extract::State<App>) -> impl IntoResponse {
    let body = crate::metrics::render(&app.pool, app.ai.embedding_model()).await;
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], body)
}

// ---------------------------------------------------------------- errors

/// Every refusal has the same form: `{"error": {"code", "message", "details"}}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    details: Value,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into(), details: Value::Null }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "INVALID", message)
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    /// Also used for other users' records, so their existence is not revealed.
    pub fn not_found(thing: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", format!("{thing} tidak ditemukan"))
    }

    pub fn with(self, details: Value) -> Self {
        Self { details, ..self }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        use sqlx::Error::{Io, PoolClosed, PoolTimedOut};
        tracing::error!(event = "request.failed", error = format!("{error:#}"));
        match error.downcast_ref::<sqlx::Error>() {
            Some(Io(_) | PoolTimedOut | PoolClosed) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "DATABASE_UNAVAILABLE",
                "Layanan sedang tidak bisa membaca atau menyimpan. Tidak ada yang berubah; coba lagi",
            ),
            _ => Self::new(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL", "Terjadi kesalahan. Coba lagi"),
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        anyhow::Error::from(error).into()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({"error": {"code": self.code, "message": self.message, "details": self.details}});
        (self.status, Json(body)).into_response()
    }
}

/// A JSON body whose errors have the common form.
pub struct Body<T>(pub T);

impl<T, S> axum::extract::FromRequest<S> for Body<T>
where
    Json<T>: axum::extract::FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(request: axum::extract::Request, state: &S) -> Result<Self, ApiError> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(rejection) => Err(ApiError::invalid(rejection.body_text())),
        }
    }
}

// ---------------------------------------------------------------- users and repeated requests

/// The signed-in user. The custom header also keeps other websites from calling this address.
pub struct User(pub Uuid);

const USER_HEADER: HeaderName = HeaderName::from_static("x-demo-user");

impl FromRequestParts<App> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, ApiError> {
        let number = parts.headers.get(USER_HEADER).and_then(|value| value.to_str().ok()?.parse::<u32>().ok());
        match number.filter(|number| (1..=app.demo_users).contains(number)) {
            Some(number) => Ok(Self(Uuid::new_v5(&Uuid::NAMESPACE_OID, format!("mealplan-demo-{number}").as_bytes()))),
            None => Err(ApiError::new(StatusCode::UNAUTHORIZED, "SIGN_IN_REQUIRED", "Pilih pengguna dulu")),
        }
    }
}

/// The `Idempotency-Key` of a request that creates something.
pub struct RequestKey(Option<String>);

impl FromRequestParts<App> for RequestKey {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self, ApiError> {
        let Some(value) = parts.headers.get("idempotency-key") else { return Ok(Self(None)) };
        let key = value.to_str().ok().filter(|key| (8..=100).contains(&key.len()));
        let key = key.ok_or_else(|| ApiError::invalid("Idempotency-Key harus 8 sampai 100 karakter"))?;
        Ok(Self(Some(format!("{} {} {key}", parts.method, parts.uri.path()))))
    }
}

impl RequestKey {
    /// Reserves the key inside the transaction that does the work. A second request with the same key
    /// waits for the first and then gets the same answer.
    pub async fn earlier_answer(&self, tx: &mut PgConnection, user: &User) -> Result<Option<Value>, ApiError> {
        let Some(key) = &self.0 else { return Ok(None) };
        let reserved = sqlx::query("INSERT INTO request_key (owner_id, key) VALUES ($1, $2) ON CONFLICT DO NOTHING")
            .bind(user.0)
            .bind(key)
            .execute(&mut *tx)
            .await?;
        if reserved.rows_affected() == 1 {
            return Ok(None);
        }
        Ok(sqlx::query_scalar("SELECT response FROM request_key WHERE owner_id = $1 AND key = $2")
            .bind(user.0)
            .bind(key)
            .fetch_one(tx)
            .await?)
    }

    pub async fn remember(&self, tx: &mut PgConnection, user: &User, answer: &Value) -> Result<(), ApiError> {
        if let Some(key) = &self.0 {
            sqlx::query("UPDATE request_key SET response = $3 WHERE owner_id = $1 AND key = $2")
                .bind(user.0)
                .bind(key)
                .bind(answer)
                .execute(tx)
                .await?;
        }
        Ok(())
    }
}

/// Adds to a daily total. Totals hold no personal data, and losing one never fails a request.
async fn measure(pool: &PgPool, name: &str, value: i64) {
    let saved = sqlx::query(
        "INSERT INTO daily_measure (day, name, times, total) VALUES (current_date, $1, 1, $2)
         ON CONFLICT (day, name) DO UPDATE SET times = daily_measure.times + 1, total = daily_measure.total + excluded.total",
    )
    .bind(name)
    .bind(value)
    .execute(pool)
    .await;
    if let Err(error) = saved {
        tracing::warn!(event = "measure.failed", name, %error);
    }
}

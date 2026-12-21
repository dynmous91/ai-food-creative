//! The service with its own database, and a stand-in that answers as the AI service.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    routing::post,
};
use chrono::{Days, Local, NaiveDate};
use mealplan::{
    api::{self, Service},
    catalog::Catalog,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{Database, SourceCopy, project, words};

/// Answers with what a test queued, and keeps what it was asked.
#[derive(Clone, Default)]
pub struct StandIn {
    pub actions: Arc<Mutex<Vec<Value>>>,
    pub menu: Arc<Mutex<Option<Value>>>,
    pub asked: Arc<Mutex<Vec<Value>>>,
    /// How long it thinks about each message or menu.
    pub thinks: Arc<Mutex<Duration>>,
}

/// The Python service refuses anything else, so a request that differs must fail a test here.
fn follow_contract(task: &str, request: &Value) {
    let path = project().join(format!("contracts/ai/{task}.request.json"));
    let schema = jsonschema::validator_for(&serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()).unwrap();
    assert!(schema.is_valid(request), "{task}: {request}");
}

impl StandIn {
    pub async fn start(&self) -> String {
        let envelope =
            |answer: Value| Json(json!({"answer": answer, "model": "stand-in", "inputTokens": 1, "outputTokens": 1}));
        let router = Router::new()
            .route(
                "/v1/actions",
                post(move |State(it): State<StandIn>, Json(body): Json<Value>| async move {
                    follow_contract("actions", &body);
                    it.asked.lock().unwrap().push(body);
                    it.think().await;
                    envelope(it.actions.lock().unwrap().remove(0))
                }),
            )
            .route(
                "/v1/menus",
                post(move |State(it): State<StandIn>, Json(body): Json<Value>| async move {
                    follow_contract("menus", &body);
                    it.asked.lock().unwrap().push(body.clone());
                    it.think().await;
                    // By default, the recipes in the order given.
                    let mut next = 0;
                    let days: Vec<Vec<i64>> = body["places"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|n| {
                            (0..n.as_i64().unwrap())
                                .map(|_| {
                                    next += 1;
                                    next
                                })
                                .collect()
                        })
                        .collect();
                    envelope(it.menu.lock().unwrap().clone().unwrap_or(json!({"days": days})))
                }),
            )
            // Always the closest name, as the pipeline offers it first.
            .route(
                "/v1/ingredients",
                post(move |Json(body): Json<Value>| async move {
                    follow_contract("ingredients", &body);
                    envelope(json!({"type": "measured", "candidate": "c1", "amount": null, "unit": null, "preparation": null}))
                }),
            )
            // Two directions are enough: one for "warm" words and one for everything else.
            .route(
                "/embeddings",
                post(|Json(body): Json<Value>| async move {
                    let data: Vec<Value> = body["input"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .enumerate()
                        .map(|(index, text)| {
                            let warm =
                                ["hangat", "hujan", "Kuahnya"].iter().any(|word| text.as_str().unwrap().contains(word));
                            let mut vector = vec![0.0; 384];
                            vector[usize::from(warm)] = 1.0;
                            json!({"index": index, "embedding": vector})
                        })
                        .collect();
                    Json(json!({"data": data, "usage": {"prompt_tokens": 1}}))
                }),
            )
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        address
    }

    async fn think(&self) {
        let time = *self.thinks.lock().unwrap();
        tokio::time::sleep(time).await;
    }

    pub fn will_answer(&self, action: &str, fields: Value) {
        let mut answer = json!({"action": action});
        answer.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        self.actions.lock().unwrap().push(answer);
    }
}

pub struct Test {
    pub database: Database,
    pub source: SourceCopy,
    pub public: Router,
    pub private: Router,
    pub ai: StandIn,
    pub address: Option<String>,
}

impl Test {
    pub async fn new(with_ai: bool) -> Self {
        let (database, source, ai) = (Database::new().await, SourceCopy::new(), StandIn::default());
        let address = if with_ai { Some(ai.start().await) } else { None };
        let mut pipeline = database.pipeline(&source.0);
        pipeline.ai = database.ai(address.as_deref());
        pipeline.run(false).await.unwrap();
        let client = database.ai(address.as_deref());
        let app = Arc::new(Service {
            catalog: Catalog::new(database.pool.clone(), client.embedding_model().into(), words()),
            ai: client,
            pool: database.pool.clone(),
            closest_needed: 0.8,
            demo_users: 5,
        });
        Self { database, source, public: api::public(app.clone(), None), private: api::private(app, None), ai, address }
    }

    pub async fn publish_again(&self) {
        let mut pipeline = self.database.pipeline(&self.source.0);
        pipeline.ai = self.database.ai(self.address.as_deref());
        pipeline.run(false).await.unwrap();
    }

    pub async fn call(&self, user: u32, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.send(user, method, path, body, None).await
    }

    pub async fn send(
        &self,
        user: u32,
        method: &str,
        path: &str,
        body: Value,
        key: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path).header("x-demo-user", user.to_string());
        request = request.header("x-reviewer", "Test reviewer").header("content-type", "application/json");
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let router = if path.starts_with("/review") { &self.private } else { &self.public };
        let response = router.clone().oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes))))
    }

    pub async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(1, method, path, body).await;
        assert!(status.is_success(), "{method} {path}: {status} {answer}");
        answer
    }

    /// Facts straight from the database, so the planner is not checked with its own filter.
    pub async fn facts(&self, recipe: i64) -> (Option<i16>, bool, Vec<String>) {
        sqlx::query_as(
            "SELECT minutes, spicy, array(SELECT name FROM concept WHERE concept_id = ANY(concepts)) FROM live_recipe WHERE recipe_id = $1",
        )
        .bind(i32::try_from(recipe).unwrap())
        .fetch_one(&self.database.pool)
        .await
        .unwrap()
    }
}

pub fn recipes(plan: &Value) -> Vec<Vec<i64>> {
    let days = plan["days"].as_array().unwrap();
    days.iter()
        .map(|day| day["recipes"].as_array().unwrap().iter().map(|r| r["id"].as_i64().unwrap()).collect())
        .collect()
}

pub fn day(offset: u64) -> NaiveDate {
    Local::now().date_naive() + Days::new(offset)
}

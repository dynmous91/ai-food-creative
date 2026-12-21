//! The only way out to AI: the Python service for language tasks and the local gateway for vectors.
//! Every answer is a suggestion. Callers check it against the rules before using it.

use std::{
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use half::f16;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::{sync::Semaphore, time::timeout};

pub const VECTOR_SIZE: usize = 384;

#[derive(Clone, Debug)]
pub struct AiConfig {
    pub service_url: String,
    pub embeddings_url: String,
    pub key: String,
    pub embedding_model: String,
    /// The model the AI service uses for ingredient lines. Saved answers are kept per model.
    pub ingredient_model: String,
    /// For everything one user request asks of the AI, including the wait for earlier requests.
    pub time_limit: Duration,
}

impl AiConfig {
    pub fn from_env(time_limit: Duration) -> Self {
        let read = |name: &str, default: &str| {
            std::env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| default.into())
        };
        let gateway = read("AI_GATEWAY_URL", "http://127.0.0.1:8093/v1");
        Self {
            service_url: read("AI_SERVICE_URL", "http://127.0.0.1:8092"),
            embeddings_url: read("AI_EMBEDDINGS_URL", &gateway),
            key: read("AI_GATEWAY_KEY", "local"),
            embedding_model: read("EMBEDDING_MODEL", "multilingual-e5-small"),
            // As the AI service chooses it.
            ingredient_model: read("INGREDIENT_MODEL", &read("CHAT_MODEL", "qwen3.5-2b")),
            time_limit,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Action,
    Menu,
    Ingredient,
    Embedding,
}

impl Task {
    fn name(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Menu => "menu",
            Self::Ingredient => "ingredient",
            Self::Embedding => "embedding",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Action => "/v1/actions",
            Self::Menu => "/v1/menus",
            Self::Ingredient | Self::Embedding => "/v1/ingredients",
        }
    }

    /// Roughly the time on an Apple M4 with the 2B model, for a menu per meal and for vectors per text.
    /// Real answers replace it quickly.
    fn first_guess(self) -> Duration {
        Duration::from_millis(match self {
            Self::Action => 1_000,
            Self::Menu => 250,
            Self::Ingredient => 500,
            Self::Embedding => 100,
        })
    }
}

/// How much work is waiting for the model, so a request that would be too late is refused at once.
struct Queue {
    ahead: Duration,
    /// The usual time of each task, in the order of `Task`. For a menu per meal, for vectors per text.
    usual: [Duration; 4],
}

impl Queue {
    fn new() -> Self {
        Self {
            ahead: Duration::ZERO,
            usual: [Task::Action, Task::Menu, Task::Ingredient, Task::Embedding].map(Task::first_guess),
        }
    }

    fn needs(&self, task: Task, size: u32) -> Duration {
        self.usual[task as usize] * size
    }

    /// The time to reserve and whether nobody is ahead, or nothing when the answer would come too late. With nobody ahead the
    /// model is always asked, so one slow period cannot switch the AI off for good.
    fn join(&mut self, task: Task, size: u32, left: Duration) -> Option<(Duration, bool)> {
        let own = self.needs(task, size);
        let alone = self.ahead.is_zero();
        (alone || self.ahead + own <= left).then(|| {
            self.ahead += own;
            (own, alone)
        })
    }

    fn leave(&mut self, reserved: Duration) {
        self.ahead = self.ahead.saturating_sub(reserved);
    }

    fn learn(&mut self, task: Task, size: u32, took: Duration) {
        let usual = &mut self.usual[task as usize];
        *usual = (*usual * 3 + took / size.max(1)) / 4;
    }
}

/// A place in the queue. It is given back on every way out, also when the user goes away.
struct Place<'a> {
    queue: &'a Mutex<Queue>,
    reserved: Duration,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner).leave(self.reserved);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply<T> {
    pub answer: T,
    pub model: String,
    #[serde(default)]
    pub input_tokens: i32,
    #[serde(default)]
    pub output_tokens: i32,
    #[serde(skip)]
    pub duration: Duration,
}

impl<T> Reply<T> {
    /// Keeps what the call record needs.
    pub fn without_answer(self) -> Reply<()> {
        let Self { model, input_tokens, output_tokens, duration, .. } = self;
        Reply { answer: (), model, input_tokens, output_tokens, duration }
    }
}

/// The local AI did not answer in time, or at all. The cause is in the log and the call record.
#[derive(Debug)]
pub struct Unavailable;

#[derive(Clone)]
pub struct Ai {
    config: AiConfig,
    http: reqwest::Client,
    pool: PgPool,
    /// One request at a time, so memory does not grow with the number of users.
    gate: Arc<Semaphore>,
    queue: Arc<Mutex<Queue>>,
}

/// Only explicitly local network addresses are permitted. A DNS name could resolve externally.
fn validate_local_url(address: &str) -> Result<()> {
    let url = reqwest::Url::parse(address)?;
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let local = if host == "localhost" {
        true
    } else {
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private(),
            Ok(IpAddr::V6(ip)) => {
                ip.is_loopback()
                    || ip.is_unique_local()
                    || ip.to_ipv4_mapped().is_some_and(|ip| ip.is_loopback() || ip.is_private())
            }
            Err(_) => false,
        }
    };
    ensure!(
        local
            && matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "AI endpoint must use HTTP(S) on an explicit loopback or private IP address"
    );
    Ok(())
}

impl Ai {
    pub fn new(config: AiConfig, pool: PgPool) -> Result<Self> {
        validate_local_url(&config.service_url)?;
        validate_local_url(&config.embeddings_url)?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self { config, http, pool, gate: Arc::new(Semaphore::new(1)), queue: Arc::new(Mutex::new(Queue::new())) })
    }

    pub fn embedding_model(&self) -> &str {
        &self.config.embedding_model
    }

    pub fn ingredient_model(&self) -> &str {
        &self.config.ingredient_model
    }

    /// When the AI steps of a user request that starts now must be finished.
    pub fn deadline(&self) -> Instant {
        Instant::now() + self.config.time_limit
    }

    /// `size` is the number of meals for a menu, and 1 for other tasks.
    pub async fn ask<T: DeserializeOwned>(
        &self,
        task: Task,
        size: usize,
        body: &impl Serialize,
        until: Instant,
    ) -> Result<Reply<T>, Unavailable> {
        let url = format!("{}{}", self.config.service_url, task.path());
        let (reply, duration): (Reply<T>, _) = self.send(task, size, self.http.post(url).json(body), until).await?;
        Ok(Reply { duration, ..reply })
    }

    /// Records an answer. `corrected` means that the rules replaced a part of it.
    pub async fn record<T>(&self, task: Task, reply: &Reply<T>, corrected: bool) {
        let result = if corrected { "corrected" } else { "ok" };
        self.log(task, &reply.model, (reply.input_tokens, reply.output_tokens), reply.duration, result).await;
    }

    /// Vectors of length one. `purpose` is "query" or "passage", as the e5 models expect.
    pub async fn embed(&self, purpose: &str, texts: &[String], until: Instant) -> Result<Vec<Vec<f16>>, Unavailable> {
        #[derive(Deserialize)]
        struct Answer {
            data: Vec<Item>,
            #[serde(default)]
            usage: Value,
        }
        #[derive(Deserialize)]
        struct Item {
            index: usize,
            embedding: Vec<f32>,
        }
        let input: Vec<String> = texts.iter().map(|text| format!("{purpose}: {text}")).collect();
        let request = self
            .http
            .post(format!("{}/embeddings", self.config.embeddings_url))
            .bearer_auth(&self.config.key)
            .json(&json!({"model": self.config.embedding_model, "input": input, "encoding_format": "float"}));
        let (mut answer, duration): (Answer, _) = self.send(Task::Embedding, texts.len(), request, until).await?;
        answer.data.sort_by_key(|item| item.index);
        let vectors: Option<Vec<_>> = answer.data.iter().map(|item| unit_vector(&item.embedding)).collect();
        let tokens = answer.usage["prompt_tokens"].as_i64().and_then(|n| i32::try_from(n).ok()).unwrap_or(0);
        let valid = vectors.filter(|vectors| vectors.len() == texts.len());
        let result = if valid.is_some() { "ok" } else { "failed" };
        self.log(Task::Embedding, &self.config.embedding_model, (tokens, 0), duration, result).await;
        valid.ok_or(Unavailable)
    }

    pub async fn cached(&self, key: &[u8]) -> Option<Value> {
        sqlx::query_scalar("SELECT result FROM ai_cache WHERE cache_key = $1 AND expires_at > now()")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
    }

    pub async fn remember(&self, key: &[u8], task: Task, result: &Value) {
        let saved = sqlx::query(
            "INSERT INTO ai_cache VALUES ($1, $2, $3, now() + interval '30 days')
             ON CONFLICT (cache_key) DO UPDATE SET result = excluded.result, expires_at = excluded.expires_at",
        )
        .bind(key)
        .bind(task.name())
        .bind(result)
        .execute(&self.pool)
        .await;
        if let Err(error) = saved {
            tracing::warn!(event = "ai.cache_failed", %error);
        }
    }

    pub async fn record_cached(&self, task: Task) {
        self.log(task, &self.config.embedding_model, (0, 0), Duration::ZERO, "cached").await;
    }

    async fn send<T: DeserializeOwned>(
        &self,
        task: Task,
        size: usize,
        request: reqwest::RequestBuilder,
        until: Instant,
    ) -> Result<(T, Duration), Unavailable> {
        let size = u32::try_from(size).unwrap_or(u32::MAX);
        let left = until.saturating_duration_since(Instant::now());
        let queue = || self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((reserved, alone)) = queue().join(task, size, left) else {
            return self.too_late(task, "queue too long").await;
        };
        let place = Place { queue: &self.queue, reserved };
        let Ok(Ok(_turn)) = timeout(left, self.gate.acquire()).await else {
            return self.too_late(task, "time limit in the queue").await;
        };
        let left = until.saturating_duration_since(Instant::now());
        // Earlier answers took longer than expected. An answer nobody waits for would delay the next user.
        if !alone && queue().needs(task, size) > left {
            return self.too_late(task, "queue slower than expected").await;
        }
        let began = Instant::now();
        let work = async { request.send().await?.error_for_status()?.json::<T>().await };
        let (result, reason) = match timeout(left, work).await {
            Ok(Ok(answer)) => {
                let took = began.elapsed();
                queue().learn(task, size, took);
                return Ok((answer, took));
            }
            // A decoder error can quote text from the model's response. Record only
            // the failure class so a conversation cannot leak into operational logs.
            Ok(Err(error)) => {
                let reason = if error.is_connect() {
                    "connect"
                } else if error.is_timeout() {
                    "timeout"
                } else if error.is_status() {
                    "http status"
                } else if error.is_decode() {
                    "invalid response"
                } else {
                    "request failed"
                };
                ("failed", reason)
            }
            Err(_) => {
                queue().learn(task, size, began.elapsed());
                ("timeout", "time limit")
            }
        };
        drop(place);
        tracing::warn!(event = "ai.unavailable", task = task.name(), result, reason);
        self.log(task, "", (0, 0), began.elapsed(), result).await;
        Err(Unavailable)
    }

    /// The model was not asked, so this counts as a timeout that kept it busy for no time.
    async fn too_late<T>(&self, task: Task, reason: &str) -> Result<T, Unavailable> {
        tracing::warn!(event = "ai.unavailable", task = task.name(), result = "timeout", reason);
        self.log(task, "", (0, 0), Duration::ZERO, "timeout").await;
        Err(Unavailable)
    }

    async fn log(&self, task: Task, model: &str, tokens: (i32, i32), duration: Duration, result: &str) {
        let saved = sqlx::query(
            "INSERT INTO ai_call (task, model, input_tokens, output_tokens, duration_ms, result)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(task.name())
        .bind(model)
        .bind(tokens.0)
        .bind(tokens.1)
        .bind(i32::try_from(duration.as_millis()).unwrap_or(i32::MAX))
        .bind(result)
        .execute(&self.pool)
        .await;
        if let Err(error) = saved {
            tracing::warn!(event = "ai.log_failed", %error);
        }
        crate::metrics::ai_call(task.name(), result, duration, tokens);
        // A call that never reached a model is already logged with its reason, as ai.unavailable.
        if !model.is_empty() {
            let (task, ms, (tokens_in, tokens_out)) = (task.name(), duration.as_millis(), tokens);
            tracing::info!(event = "ai.call", task, model, result, ms, tokens_in, tokens_out);
        }
    }
}

fn unit_vector(values: &[f32]) -> Option<Vec<f16>> {
    let length = values.iter().map(|v| v * v).sum::<f32>().sqrt();
    (values.len() == VECTOR_SIZE && length.is_finite() && length > 0.0)
        .then(|| values.iter().map(|v| f16::from_f32(v / length)).collect())
}

pub fn to_bytes(vector: &[f16]) -> Vec<u8> {
    vector.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn from_bytes(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(2).map(|pair| f16::from_le_bytes([pair[0], pair[1]]).to_f32()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(time: u64) -> Duration {
        Duration::from_millis(time)
    }

    #[test]
    fn bv09_the_queue_takes_only_what_can_be_answered_in_time() {
        let mut queue = Queue::new();
        let (reserved, _) = queue.join(Task::Menu, 12, ms(9_000)).unwrap();
        assert!(queue.join(Task::Menu, 12, ms(9_000)).is_some());
        assert!(queue.join(Task::Menu, 12, ms(9_000)).is_some(), "exactly in time");
        assert!(queue.join(Task::Menu, 12, ms(9_000)).is_none(), "a fourth would end after 12 seconds");
        assert!(queue.join(Task::Embedding, 1, ms(9_000)).is_none());
        assert!(queue.join(Task::Menu, 3, ms(9_800)).is_some(), "a small menu fits where a large one does not");
        queue.leave(ms(750));
        queue.leave(reserved);
        assert!(queue.join(Task::Embedding, 1, ms(9_000)).is_some(), "a place is free again");
    }

    #[test]
    fn bv09_a_slow_period_never_switches_the_ai_off() {
        let mut queue = Queue::new();
        for _ in 0..20 {
            queue.learn(Task::Menu, 12, ms(60_000));
        }
        let (reserved, _) = queue.join(Task::Menu, 12, ms(9_000)).expect("with nobody ahead the model is always asked");
        assert!(queue.join(Task::Menu, 12, ms(9_000)).is_none());
        queue.leave(reserved);
        for _ in 0..20 {
            queue.learn(Task::Menu, 12, ms(1_000));
        }
        queue.join(Task::Menu, 12, ms(9_000)).unwrap();
        assert!(queue.join(Task::Menu, 12, ms(9_000)).is_some(), "it learns that the model is fast again");
    }

    #[tokio::test]
    async fn both_ai_service_and_embedding_configuration_fail_closed() {
        let pool = PgPool::connect_lazy("postgres://unused:unused@127.0.0.1:9/unused").unwrap();
        let valid = AiConfig {
            service_url: "http://127.0.0.1:8092".into(),
            embeddings_url: "http://127.0.0.1:8095/v1".into(),
            key: "test".into(),
            embedding_model: "test".into(),
            ingredient_model: "test".into(),
            time_limit: Duration::from_secs(1),
        };
        assert!(Ai::new(valid.clone(), pool.clone()).is_ok());
        let mut external = valid.clone();
        external.service_url = "https://api.example.com/v1".into();
        assert!(Ai::new(external, pool.clone()).is_err());
        let mut external = valid;
        external.embeddings_url = "https://api.example.com/v1".into();
        assert!(Ai::new(external, pool).is_err());
    }

    #[test]
    fn br03_ai_addresses_must_be_explicitly_local() {
        for address in [
            "http://127.0.0.1:8092",
            "http://localhost:8093/v1",
            "http://10.0.0.5/v1",
            "http://172.16.0.1/v1",
            "http://192.168.1.1/v1",
            "http://[::1]:8092",
            "http://[fd00::1]/v1",
            "http://[::ffff:127.0.0.1]:8092",
        ] {
            assert!(validate_local_url(address).is_ok(), "{address}");
        }
        for address in [
            "https://api.example.com/v1",
            "http://8.8.8.8/v1",
            "http://gateway/v1",
            "http://100.64.1.1/v1",
            "http://0.0.0.0/v1",
            "http://[::ffff:8.8.8.8]",
            "ftp://127.0.0.1",
            "http://127.0.0.1@8.8.8.8",
            "http://user@localhost/v1",
            "http://localhost/v1?proxy=external",
            "",
        ] {
            assert!(validate_local_url(address).is_err(), "{address}");
        }
    }
}

//! Prometheus measurements, served at `/metrics` on the private address only.
//!
//! Two kinds:
//! - Counted in this process since it started: requests, AI calls, plans and chat answers. Prometheus turns them
//!   into rates, so a restart costs nothing.
//! - Read from the database at each scrape: catalog, pipeline, review queue and today's business totals. These
//!   survive restarts and also cover the pipeline, which runs as a separate program.
//!
//! Labels hold route patterns, task names and results only: never ids, users or text, so the number of series
//! stays small and nothing personal leaves the service. No extra crate is needed for this small text format.

use std::{
    collections::BTreeMap,
    fmt::Write,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sqlx::PgPool;

/// Request time buckets, in seconds. Targets: match counts 0.5 s, lists 1 s, chat 8 s, plans 10 s.
const HTTP_BUCKETS: &[f64] = &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 8.0, 10.0, 15.0, 30.0];
/// Model time buckets, in seconds. The service gives the model at most 9.5 s, queue included.
const AI_BUCKETS: &[f64] = &[0.1, 0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 8.0, 9.5, 12.0, 20.0, 30.0];

type Labels = Vec<(&'static str, String)>;
/// Catalog version, activation, recipes, ready, without vector, waiting, oldest waiting, last success, last sync event.
type CatalogRow = (Option<i32>, Option<f64>, i64, i64, i64, i64, Option<f64>, Option<f64>, Option<f64>);

#[derive(Default)]
struct Histogram {
    counts: Vec<u64>,
    sum: f64,
    count: u64,
}

#[derive(Default)]
struct Registry {
    counters: BTreeMap<(&'static str, Labels), f64>,
    histograms: BTreeMap<(&'static str, Labels), Histogram>,
}

struct Metrics {
    registry: Mutex<Registry>,
    started: f64,
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| Metrics { registry: Mutex::default(), started: now() })
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |time| time.as_secs_f64())
}

fn add(name: &'static str, labels: Labels, value: f64) {
    if let Ok(mut registry) = metrics().registry.lock() {
        *registry.counters.entry((name, labels)).or_default() += value;
    }
}

fn observe(name: &'static str, labels: Labels, buckets: &[f64], seconds: f64) {
    if let Ok(mut registry) = metrics().registry.lock() {
        let histogram = registry.histograms.entry((name, labels)).or_default();
        if histogram.counts.is_empty() {
            histogram.counts = vec![0; buckets.len()];
        }
        for (count, bound) in histogram.counts.iter_mut().zip(buckets) {
            if seconds <= *bound {
                *count += 1;
            }
        }
        histogram.sum += seconds;
        histogram.count += 1;
    }
}

/// Call once at start, so the start time is the process's and not the first scrape's.
pub fn start() {
    let _ = metrics();
}

/// One finished HTTP request. `route` is the pattern, such as `/v1/plans/{id}`, never the path itself.
pub fn http(method: &str, route: &str, status: u16, took: Duration) {
    let class = format!("{}xx", status / 100);
    add(
        "mealplan_http_requests_total",
        vec![("method", method.into()), ("route", route.into()), ("status", class)],
        1.0,
    );
    observe("mealplan_http_request_duration_seconds", vec![("route", route.into())], HTTP_BUCKETS, took.as_secs_f64());
}

/// One AI call. `result` is ok, corrected, cached, timeout or failed.
pub fn ai_call(task: &str, result: &str, took: Duration, tokens: (i32, i32)) {
    add("mealplan_ai_calls_total", vec![("task", task.into()), ("result", result.into())], 1.0);
    if result != "cached" && !took.is_zero() {
        observe("mealplan_ai_call_duration_seconds", vec![("task", task.into())], AI_BUCKETS, took.as_secs_f64());
    }
    for (direction, tokens) in [("input", tokens.0), ("output", tokens.1)] {
        if tokens > 0 {
            add(
                "mealplan_ai_tokens_total",
                vec![("task", task.into()), ("direction", direction.into())],
                f64::from(tokens),
            );
        }
    }
}

/// One proposed plan: who chose its meals, the local AI or the basic method.
pub fn plan(chosen_by: &str, corrected: bool) {
    add("mealplan_plans_total", vec![("chosen_by", chosen_by.into())], 1.0);
    if corrected {
        add("mealplan_plans_corrected_total", vec![], 1.0);
    }
}

/// One chat answer, with whether the local AI understood the message or the buttons took over.
pub fn chat(ai: bool) {
    add("mealplan_chat_answers_total", vec![("ai", ai.to_string())], 1.0);
}

fn labels(labels: &[(&str, String)]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let inner: Vec<String> = labels
        .iter()
        .map(|(name, value)| {
            format!("{name}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " "))
        })
        .collect();
    format!("{{{}}}", inner.join(","))
}

fn help(out: &mut String, name: &str, kind: &str, text: &str) {
    let _ = writeln!(out, "# HELP {name} {text}\n# TYPE {name} {kind}");
}

fn gauge(out: &mut String, name: &str, text: &str, values: &[(Labels, f64)]) {
    help(out, name, "gauge", text);
    for (pairs, value) in values {
        let _ = writeln!(out, "{name}{} {value}", labels(pairs));
    }
}

const DESCRIPTIONS: &[(&str, &str)] = &[
    ("mealplan_http_requests_total", "HTTP requests by route pattern and status class"),
    ("mealplan_ai_calls_total", "AI calls by task and result: ok, corrected, cached, timeout, failed"),
    ("mealplan_ai_tokens_total", "Tokens sent to and received from the local models"),
    ("mealplan_plans_total", "Plans proposed, by who chose the meals: LocalAi or Basic"),
    ("mealplan_plans_corrected_total", "Plans whose AI choice the plan checker had to correct"),
    ("mealplan_chat_answers_total", "Chat messages answered, by whether the local AI understood them"),
];

/// The whole text that Prometheus reads.
pub async fn render(pool: &PgPool, embedding_model: &str) -> String {
    let mut out = String::with_capacity(16 * 1024);
    let info = vec![
        ("version", env!("CARGO_PKG_VERSION").to_owned()),
        ("revision", std::env::var("GIT_REVISION").unwrap_or_else(|_| "unknown".into())),
        ("environment", std::env::var("DEPLOYMENT_ENVIRONMENT").unwrap_or_else(|_| "local".into())),
    ];
    gauge(&mut out, "mealplan_build_info", "The running version; always 1", &[(info, 1.0)]);
    gauge(&mut out, "mealplan_start_time_seconds", "When this process started", &[(vec![], metrics().started)]);
    if let Some(bytes) = resident_memory() {
        gauge(&mut out, "process_resident_memory_bytes", "Memory in use by this process", &[(vec![], bytes)]);
    }

    if let Ok(registry) = metrics().registry.lock() {
        let mut last = "";
        for ((name, pairs), value) in &registry.counters {
            if *name != last {
                let text = DESCRIPTIONS.iter().find(|(known, _)| known == name).map_or("", |(_, text)| text);
                help(&mut out, name, "counter", text);
                last = name;
            }
            let _ = writeln!(out, "{name}{} {value}", labels(pairs));
        }
        last = "";
        for ((name, pairs), histogram) in &registry.histograms {
            let buckets = if name.starts_with("mealplan_ai") { AI_BUCKETS } else { HTTP_BUCKETS };
            if *name != last {
                help(&mut out, name, "histogram", "Time taken, in seconds");
                last = name;
            }
            for (count, bound) in histogram.counts.iter().zip(buckets) {
                let mut with = pairs.clone();
                with.push(("le", bound.to_string()));
                let _ = writeln!(out, "{name}_bucket{} {count}", labels(&with));
            }
            let mut with = pairs.clone();
            with.push(("le", "+Inf".into()));
            let _ = writeln!(out, "{name}_bucket{} {}", labels(&with), histogram.count);
            let _ = writeln!(out, "{name}_sum{} {}", labels(pairs), histogram.sum);
            let _ = writeln!(out, "{name}_count{} {}", labels(pairs), histogram.count);
        }
    }

    let up = match from_database(pool, embedding_model, &mut out).await {
        Ok(()) => 1.0,
        Err(error) => {
            tracing::warn!(event = "metrics.database_failed", %error);
            0.0
        }
    };
    gauge(&mut out, "mealplan_database_up", "1 when the database answered this scrape", &[(vec![], up)]);
    out
}

async fn from_database(pool: &PgPool, embedding_model: &str, out: &mut String) -> Result<(), sqlx::Error> {
    let mut text = String::new();
    // One round trip for the catalog, pipeline, review queue and sync.
    let row: CatalogRow = sqlx::query_as(
        "SELECT (SELECT version FROM active_catalog),
                (SELECT extract(epoch FROM activated_at)::float8 FROM active_catalog),
                (SELECT count(*) FROM live_recipe),
                (SELECT count(*) FROM live_recipe WHERE ready),
                (SELECT count(*) FROM live_recipe r WHERE NOT EXISTS (
                     SELECT FROM text_vector v WHERE v.text_hash = r.text_hash AND v.model = $1)),
                (SELECT count(*) FROM line_decision WHERE current AND status = 'suggested'),
                (SELECT extract(epoch FROM min(decided_at))::float8 FROM line_decision WHERE current AND status = 'suggested'),
                (SELECT extract(epoch FROM max(finished_at))::float8 FROM pipeline_run WHERE result IN ('published', 'no_change')),
                (SELECT extract(epoch FROM last_event_at)::float8 FROM sync_state)",
    )
    .bind(embedding_model)
    .fetch_one(pool)
    .await?;
    let (version, activated, recipes, ready, without_vector, waiting, oldest_waiting, last_success, sync_event) = row;
    let one = |value: f64| vec![(Labels::new(), value)];
    gauge(&mut text, "mealplan_catalog_version", "The live catalog version", &one(version.map_or(0.0, f64::from)));
    if let Some(activated) = activated {
        gauge(
            &mut text,
            "mealplan_catalog_activated_timestamp_seconds",
            "When the live catalog version went live",
            &one(activated),
        );
    }
    #[allow(clippy::cast_precision_loss)]
    {
        gauge(
            &mut text,
            "mealplan_catalog_recipes",
            "Recipes in the live catalog; ready ones can be planned",
            &[(vec![("state", "all".into())], recipes as f64), (vec![("state", "ready".into())], ready as f64)],
        );
        gauge(
            &mut text,
            "mealplan_catalog_recipes_without_vector",
            "Live recipes that recipe search by meaning cannot rank",
            &one(without_vector as f64),
        );
        gauge(
            &mut text,
            "mealplan_review_lines_waiting",
            "Ingredient wordings waiting for a reviewer",
            &one(waiting as f64),
        );
    }
    if let Some(oldest) = oldest_waiting {
        gauge(
            &mut text,
            "mealplan_review_oldest_waiting_timestamp_seconds",
            "When the oldest waiting wording was suggested",
            &one(oldest),
        );
    }
    if let Some(last_success) = last_success {
        gauge(
            &mut text,
            "mealplan_pipeline_last_success_timestamp_seconds",
            "When a pipeline run last finished without error",
            &one(last_success),
        );
    }
    if let Some(sync_event) = sync_event {
        gauge(
            &mut text,
            "mealplan_sync_last_event_timestamp_seconds",
            "Time of the last change read from the mobile database",
            &one(sync_event),
        );
    }

    // The last run of each kind, with its row balance.
    let runs: Vec<(String, String, f64, i32, i32, i32, i32)> = sqlx::query_as(
        "SELECT DISTINCT ON (kind) kind, coalesce(result, 'running'), extract(epoch FROM coalesce(finished_at, started_at))::float8,
                rows_read, rows_loaded, set_aside, left_out
         FROM pipeline_run ORDER BY kind, run_id DESC",
    )
    .fetch_all(pool)
    .await?;
    let mut finished = Vec::new();
    let mut balance = Vec::new();
    for (kind, result, at, read, loaded, set_aside, left_out) in runs {
        finished.push((vec![("kind", kind.clone()), ("result", result)], at));
        for (rows, value) in [("read", read), ("loaded", loaded), ("set_aside", set_aside), ("left_out", left_out)] {
            balance.push((vec![("kind", kind.clone()), ("rows", rows.into())], f64::from(value)));
        }
    }
    gauge(
        &mut text,
        "mealplan_pipeline_last_run_timestamp_seconds",
        "When the last run of each kind finished, with its result",
        &finished,
    );
    gauge(
        &mut text,
        "mealplan_pipeline_last_run_rows",
        "Row balance of the last run: read = loaded + set aside + left out",
        &balance,
    );

    // Today's business totals, kept in the database so they survive restarts. They start again at midnight.
    let measures: Vec<(String, i64, i64)> =
        sqlx::query_as("SELECT name, times::bigint, total FROM daily_measure WHERE day = current_date ORDER BY name")
            .fetch_all(pool)
            .await?;
    #[allow(clippy::cast_precision_loss)]
    let (times, totals): (Vec<_>, Vec<_>) = measures
        .into_iter()
        .map(|(name, times, total)| {
            ((vec![("name", name.clone())], times as f64), (vec![("name", name)], total as f64))
        })
        .unzip();
    gauge(
        &mut text,
        "mealplan_today_events",
        "Business events today: plans_started, lists_made, chat_messages, too_few_recipes and others",
        &times,
    );
    gauge(
        &mut text,
        "mealplan_today_value",
        "Summed value of today's business events, such as list items to check",
        &totals,
    );

    // Model busy time today, by task: the cost of local AI.
    let busy: Vec<(String, f64, i64)> = sqlx::query_as(
        "SELECT task, coalesce(sum(duration_ms), 0)::float8 / 1000, count(*) FROM ai_call WHERE called_at >= current_date GROUP BY task ORDER BY task",
    )
    .fetch_all(pool)
    .await?;
    #[allow(clippy::cast_precision_loss)]
    let (seconds, calls): (Vec<_>, Vec<_>) = busy
        .into_iter()
        .map(|(task, seconds, calls)| ((vec![("task", task.clone())], seconds), (vec![("task", task)], calls as f64)))
        .unzip();
    gauge(&mut text, "mealplan_ai_busy_seconds_today", "Seconds the local models worked today, by task", &seconds);
    gauge(&mut text, "mealplan_ai_calls_today", "AI calls today, by task, including cached answers", &calls);

    out.push_str(&text);
    Ok(())
}

/// Resident memory from /proc on Linux, the container's system. None elsewhere.
fn resident_memory() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: f64 = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kib * 1024.0)
}

//! One run from source to live version: the order of the steps, the lock and the run record.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use sqlx::{Connection, PgPool};

use super::{
    Stop, extract, mysql,
    publish::{Outcome, Scope, publish},
    suggest, vectors,
};
use crate::{ai::Ai, rules::words::Words};

const LOCK: i64 = 0x6d65_616c; // any fixed number

pub enum Source {
    Files { directory: PathBuf, raw: PathBuf },
    Mysql(mysql::Replica),
}

pub struct Pipeline {
    pub pool: PgPool,
    pub words: Words,
    pub ai: Ai,
    pub source: Source,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunResult {
    Published(i32),
    NoChange,
}

impl Pipeline {
    /// Reads everything and compares it with the live version.
    pub async fn run(&self, allow_large_drop: bool) -> Result<RunResult> {
        self.recorded("full_comparison", async {
            let data = match &self.source {
                Source::Files { directory, raw } => {
                    let extracted = extract::read_files(directory)?;
                    extract::save_raw(raw, &extracted).context("cannot keep the raw copy")?;
                    extracted.data
                }
                Source::Mysql(replica) => replica.read(None).await?,
            };
            publish(&self.pool, &self.words, &data, Scope::Everything, allow_large_drop).await
        })
        .await
    }

    /// Reads only these recipes again, in their latest state.
    pub async fn run_for(&self, recipes: &[i32]) -> Result<RunResult> {
        let Source::Mysql(replica) = &self.source else { bail!("changes are only read from a database") };
        self.recorded("changes", async {
            let data = replica.read(Some(recipes)).await?;
            publish(&self.pool, &self.words, &data, Scope::Only(recipes), false).await
        })
        .await
    }

    async fn recorded(&self, kind: &str, work: impl Future<Output = Result<Outcome>>) -> Result<RunResult> {
        // The lock belongs to this connection, so it is released even if the program is killed.
        let mut lock = self.pool.acquire().await?.detach();
        if !sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(LOCK).fetch_one(&mut lock).await? {
            bail!("another run is in progress");
        }
        let run: i64 = sqlx::query_scalar("INSERT INTO pipeline_run (kind) VALUES ($1) RETURNING run_id")
            .bind(kind)
            .fetch_one(&self.pool)
            .await?;
        tracing::info!(event = "pipeline.started", run, kind);
        let finished = match work.await {
            Ok(outcome) => {
                let result = if outcome.version.is_some() { "published" } else { "no_change" };
                for (recipe, reason) in &outcome.set_aside {
                    sqlx::query("INSERT INTO set_aside_row VALUES ($1, $2, $3)")
                        .bind(run)
                        .bind(recipe)
                        .bind(reason)
                        .execute(&self.pool)
                        .await?;
                }
                let mut report = outcome.report;
                report["version"] = json!(outcome.version);
                let rows = [outcome.read, outcome.loaded, outcome.set_aside.len(), outcome.left_out];
                self.finish(run, result, rows, &report).await?;
                let [read, loaded, set_aside, left_out] = rows;
                tracing::info!(event = "pipeline.finished", run, kind, result, read, loaded, set_aside, left_out, %report);
                Ok(outcome.version.map_or(RunResult::NoChange, RunResult::Published))
            }
            Err(error) => {
                let result = if error.is::<Stop>() { "stopped" } else { "failed" };
                self.finish(run, result, [0; 4], &json!({"reason": format!("{error:#}")})).await?;
                tracing::error!(event = "pipeline.finished", run, kind, result, reason = format!("{error:#}"));
                Err(error)
            }
        };
        lock.close().await?;
        let finished = finished?;

        let filled = vectors::fill(&self.pool, &self.ai).await?;
        tracing::info!(event = "pipeline.vectors", missing = filled.missing);
        if filled.missing > 0 {
            tracing::warn!(event = "pipeline.vectors_missing", missing = filled.missing, "the next run tries again");
        }
        // Grocery lists then find the AI's reading waiting instead of asking the model. A full run asks only about
        // unknown lines, so it ends quickly; `pipeline suggest` reads the rest. Changes followed from the mobile
        // database are few, so every line is read. A batch that published nothing has no new lines.
        let lines = if kind == "changes" { suggest::Lines::All } else { suggest::Lines::Unknown };
        if matches!(finished, RunResult::Published(_)) || kind == "full_comparison" {
            match suggest::suggest(&self.pool, &self.ai, lines).await {
                Ok((matched, asked)) => tracing::info!(event = "pipeline.ingredients_asked", asked, matched),
                Err(error) => tracing::warn!(
                    event = "pipeline.ingredients_waiting",
                    reason = %error,
                    "unknown lines stay as written until the ingredient model answers: run scripts/suggest.sh"
                ),
            }
        }
        Ok(finished)
    }

    async fn finish(&self, run: i64, result: &str, rows: [usize; 4], report: &Value) -> Result<()> {
        let [read, loaded, set_aside, left_out] = rows.map(|n| i32::try_from(n).unwrap_or(i32::MAX));
        sqlx::query(
            "UPDATE pipeline_run SET finished_at = now(), result = $2, rows_read = $3, rows_loaded = $4,
             set_aside = $5, left_out = $6, report = $7 WHERE run_id = $1",
        )
        .bind(run)
        .bind(result)
        .bind(read)
        .bind(loaded)
        .bind(set_aside)
        .bind(left_out)
        .bind(report)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Makes an earlier version live again. The next run that finds a real change publishes a new one.
pub async fn roll_back(pool: &PgPool, version: i32) -> Result<()> {
    let complete: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM catalog_version v WHERE version = $1 AND status = 'ready' AND NOT EXISTS (
             SELECT FROM catalog_version next WHERE next.version > v.version AND next.created_at < now() - interval '7 days'))",
    )
    .bind(version)
    .fetch_one(pool)
    .await?;
    if !complete {
        bail!("version {version} does not exist or is too old to restore");
    }
    sqlx::query("UPDATE active_catalog SET version = $1, activated_at = clock_timestamp()")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}

//! Follows the replica's change log (CDC). Page views are counted and ignored. Each real change is
//! saved together with the log position, then the affected recipes are read again in batches.

use std::{collections::BTreeMap, time::Duration};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use mysql_async::{
    BinlogStream, BinlogStreamRequest, Conn, Value,
    binlog::{
        events::{EventData, RowsEventData},
        row::BinlogRow,
        value::BinlogValue,
    },
    prelude::Queryable,
};
use serde_json::json;
use sqlx::PgPool;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep};

use super::{
    Stop,
    mysql::{LINKS, RECIPE_COLUMNS, RECIPES, Replica},
    run::{Pipeline, RunResult, Source},
};

/// Any number that no real replica uses.
const READER_ID: u32 = 914_273;
const SAVE_EVERY: Duration = Duration::from_secs(1);
const LOG_FILE_MISSING: u16 = 1236;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Position {
    file: String,
    offset: u64,
}

impl Position {
    fn parse(text: &str) -> Option<Self> {
        let (file, offset) = text.rsplit_once(':')?;
        Some(Self { file: file.into(), offset: offset.parse().ok()? })
    }
}

impl std::fmt::Display for Position {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.file, self.offset)
    }
}

/// One real change to one recipe.
struct Change {
    position: String,
    recipe: i32,
    removed: bool,
    /// Which columns changed, for the record. Never their contents.
    columns: Vec<String>,
}

#[derive(Default)]
struct Unsaved {
    changes: Vec<Change>,
    page_views: i64,
    position: Option<Position>,
    last_event: u32,
}

/// Runs until something needs an operator. A lost connection is retried.
pub async fn follow(pipeline: &Pipeline, batch_every: Duration) -> Result<()> {
    let Source::Mysql(replica) = &pipeline.source else { bail!("follow needs SOURCE_MYSQL_URL") };
    let mut wait = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        let error = match follow_once(pipeline, replica, batch_every).await {
            Ok(()) => anyhow::anyhow!("the replica closed the connection"),
            Err(error) => error,
        };
        if error.is::<Stop>() {
            return Err(error);
        }
        if let Some(mysql_async::Error::Server(server)) = error.downcast_ref::<mysql_async::Error>()
            && server.code == LOG_FILE_MISSING
        {
            tracing::error!(event = "sync.log_expired", "the saved log position is gone; comparing everything again");
            sqlx::query("DELETE FROM sync_state").execute(&pipeline.pool).await?;
            continue;
        }
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        tracing::warn!(event = "sync.interrupted", error = format!("{error:#}"), retry_seconds = wait.as_secs());
        sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

async fn follow_once(pipeline: &Pipeline, replica: &Replica, batch_every: Duration) -> Result<()> {
    let pool = &pipeline.pool;
    let mut lookup = replica.connect().await?;
    check_settings(&mut lookup).await?;
    let saved: Option<String> = sqlx::query_scalar("SELECT position FROM sync_state").fetch_optional(pool).await?;
    let start = match saved {
        Some(text) => Position::parse(&text).context("the saved log position is not readable")?,
        None => {
            // Take the position first: changes made while comparing are then read twice, never missed.
            let position = current_position(&mut lookup).await?;
            pipeline.run(false).await?;
            sqlx::query("INSERT INTO sync_state (position, last_event_at) VALUES ($1, now())")
                .bind(position.to_string())
                .execute(pool)
                .await?;
            position
        }
    };
    let request = BinlogStreamRequest::new(READER_ID).with_filename(start.file.as_bytes()).with_pos(start.offset);
    let mut stream = replica.connect().await?.get_binlog_stream(request).await?;
    tracing::info!(event = "sync.started", position = %start);

    let mut file = start.file;
    let mut pending = Vec::new(); // the transaction being read
    let mut pending_views = 0;
    let mut unsaved = Unsaved::default();
    let mut save = interval(SAVE_EVERY);
    let mut batch = interval(batch_every);
    batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            event = stream.next() => {
                let Some(event) = event else { return Ok(()) };
                let event = event?;
                let (end, time) = (u64::from(event.header().log_pos()), event.header().timestamp());
                let mut complete = false;
                match event.read_data()? {
                    Some(EventData::RotateEvent(rotate)) => file = rotate.name().into_owned(),
                    Some(EventData::RowsEvent(rows)) => {
                        let (changes, views) = read_rows(&stream, &rows, replica, &mut lookup, &file, end).await?;
                        pending.extend(changes);
                        pending_views += views;
                    }
                    Some(EventData::XidEvent(_)) => complete = true,
                    Some(EventData::QueryEvent(query)) => complete = query.query() != "BEGIN",
                    _ => {}
                }
                if complete && end > 0 {
                    unsaved.changes.append(&mut pending);
                    unsaved.page_views += std::mem::take(&mut pending_views);
                    unsaved.position = Some(Position { file: file.clone(), offset: end });
                    unsaved.last_event = time;
                }
            }
            _ = save.tick() => keep(pool, &mut unsaved).await?,
            _ = batch.tick() => {
                keep(pool, &mut unsaved).await?;
                apply(pipeline).await?;
            }
        }
    }
}

async fn check_settings(connection: &mut Conn) -> Result<()> {
    let settings: Option<(String, String, String)> =
        connection.query_first("SELECT @@binlog_format, @@binlog_row_image, @@binlog_row_metadata").await?;
    if settings != Some(("ROW".into(), "FULL".into(), "FULL".into())) {
        return Err(Stop("the replica's change log needs row format, full rows and full metadata".into()).into());
    }
    Ok(())
}

async fn current_position(connection: &mut Conn) -> Result<Position> {
    let (major, minor, _) = connection.server_version();
    let statement = if (major, minor) >= (8, 4) { "SHOW BINARY LOG STATUS" } else { "SHOW MASTER STATUS" };
    let row: mysql_async::Row = connection.query_first(statement).await?.context("the replica has no change log")?;
    Ok(Position { file: row.get(0).context("log file name")?, offset: row.get(1).context("log position")? })
}

/// Turns one log event into changes, and counts the page views in it.
async fn read_rows(
    stream: &BinlogStream,
    event: &RowsEventData<'_>,
    replica: &Replica,
    lookup: &mut Conn,
    file: &str,
    end: u64,
) -> Result<(Vec<Change>, i64)> {
    let table = stream.get_tme(event.table_id()).context("the log has rows without their table")?;
    let name = table.table_name();
    let link = LINKS.iter().find(|link| link.table == name || link.join == name);
    if table.database_name() != replica.database || (name != RECIPES && link.is_none()) {
        return Ok((Vec::new(), 0));
    }
    let (mut changes, mut views) = (Vec::new(), 0);
    for (number, row) in event.rows(table).enumerate() {
        let (before, after) = row?;
        let row = after.as_ref().or(before.as_ref()).context("an empty change")?;
        let mut add = |recipe, removed, columns| {
            // Fixed width keeps positions in log order when they are sorted as text.
            let position = format!("{file}:{end:012}:{number:05}:{recipe}");
            changes.push(Change { position, recipe, removed, columns });
        };
        match link {
            None => {
                let columns = differences(before.as_ref(), after.as_ref(), &RECIPE_COLUMNS)?;
                if columns.is_empty() {
                    views += 1;
                } else {
                    add(number_in(row, "id")?, after.is_none(), columns);
                }
            }
            Some(link) if link.join == name => {
                for row in [&before, &after].into_iter().flatten() {
                    add(number_in(row, "recipe_id")?, false, vec![link.join.into()]);
                }
            }
            Some(link) => {
                let columns = differences(before.as_ref(), after.as_ref(), link.columns)?;
                if !columns.is_empty() {
                    // A renamed category or product changes every recipe that uses it.
                    let id = number_in(row, "id")?;
                    let recipes: Vec<i32> = lookup
                        .exec(format!("SELECT recipe_id FROM {} WHERE {} = ?", link.join, link.key), (id,))
                        .await?;
                    recipes.into_iter().for_each(|recipe| add(recipe, false, vec![link.table.into()]));
                }
            }
        }
    }
    Ok((changes, views))
}

fn value<'a>(row: &'a BinlogRow, column: &str) -> Result<Option<&'a BinlogValue<'a>>> {
    let at = row.columns_ref().iter().position(|found| found.name_str() == column);
    // A renamed or removed column would silently empty recipes, so it stops the sync.
    let at = at.ok_or_else(|| Stop(format!("the source table no longer has the column \"{column}\"")))?;
    Ok(row.as_ref(at))
}

fn number_in(row: &BinlogRow, column: &str) -> Result<i32> {
    match value(row, column)? {
        Some(BinlogValue::Value(Value::Int(n))) => Ok(i32::try_from(*n)?),
        Some(BinlogValue::Value(Value::UInt(n))) => Ok(i32::try_from(*n)?),
        other => bail!("\"{column}\" is not a number: {other:?}"),
    }
}

fn differences(before: Option<&BinlogRow>, after: Option<&BinlogRow>, columns: &[&str]) -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for column in columns {
        let old = before.map(|row| value(row, column)).transpose()?.flatten();
        let new = after.map(|row| value(row, column)).transpose()?.flatten();
        if old != new {
            changed.push((*column).to_owned());
        }
    }
    Ok(changed)
}

/// Saves the changes and the position together, so none is lost and a repeat has no effect.
async fn keep(pool: &PgPool, unsaved: &mut Unsaved) -> Result<()> {
    let Some(position) = &unsaved.position else { return Ok(()) };
    let mut tx = pool.begin().await?;
    for change in &unsaved.changes {
        sqlx::query(
            "INSERT INTO change_inbox (position, recipe_id, removed, content) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(&change.position)
        .bind(change.recipe)
        .bind(change.removed)
        .bind(json!({"changed": change.columns}))
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE sync_state SET position = $1, page_views = page_views + $2, last_event_at = $3")
        .bind(position.to_string())
        .bind(unsaved.page_views)
        .bind(DateTime::<Utc>::from_timestamp(unsaved.last_event.into(), 0).unwrap_or_default())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    *unsaved = Unsaved::default();
    Ok(())
}

/// Rebuilds the recipes that changed, and compares everything once a day.
async fn apply(pipeline: &Pipeline) -> Result<()> {
    let pool = &pipeline.pool;
    let waiting: Vec<(String, i32)> =
        sqlx::query_as("SELECT position, recipe_id FROM change_inbox WHERE applied_in IS NULL ORDER BY position")
            .fetch_all(pool)
            .await?;
    if !waiting.is_empty() {
        let recipes: BTreeMap<i32, ()> = waiting.iter().map(|(_, recipe)| (*recipe, ())).collect();
        match pipeline.run_for(&recipes.into_keys().collect::<Vec<_>>()).await {
            Ok(_) => {
                let positions: Vec<&str> = waiting.iter().map(|(position, _)| position.as_str()).collect();
                sqlx::query(
                    "UPDATE change_inbox SET applied_in = (SELECT max(version) FROM catalog_version) WHERE position = ANY($1)",
                )
                .bind(positions)
                .execute(pool)
                .await?;
            }
            // The run record says why. The changes stay in the inbox until an operator confirms.
            Err(error) if error.is::<Stop>() => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let due: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM pipeline_run WHERE kind = 'full_comparison'
           AND result IN ('published', 'no_change') AND started_at > now() - interval '24 hours')",
    )
    .fetch_one(pool)
    .await?;
    if due {
        match pipeline.run(false).await {
            Ok(RunResult::Published(version)) => {
                // A name that no recipe uses any more is only tidied away. A recipe that differs was missed.
                let missed: i64 = sqlx::query_scalar(
                    "SELECT sum(value::bigint)::bigint FROM pipeline_run, jsonb_each_text(report->'recipes')
                     WHERE run_id = (SELECT max(run_id) FROM pipeline_run)",
                )
                .fetch_one(pool)
                .await?;
                if missed > 0 {
                    tracing::error!(
                        event = "sync.changes_missed",
                        version,
                        missed,
                        "the daily comparison repaired them"
                    );
                }
            }
            Ok(RunResult::NoChange) => super::clean::clean(pool).await?,
            Err(error) if error.is::<Stop>() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_survives_saving() {
        let position = Position { file: "binlog.000012".into(), offset: 1234 };
        assert_eq!(Position::parse(&position.to_string()), Some(position));
        assert_eq!(Position::parse("nothing"), None);
    }
}

//! Following a real MySQL change log. It needs the practice database, so it runs on request:
//!   docker compose --profile practice up -d --wait mysql
//!   cargo test --test replica -- --ignored

mod common;

use std::{collections::BTreeSet, process::Command, time::Duration};

use common::{Database, project};
use mealplan::pipeline::{
    Stop, changes,
    mysql::Replica,
    run::{Pipeline, Source},
};
use mysql_async::{Conn, Opts, prelude::Queryable};
use serde_json::Value;
use sqlx::PgPool;
use tokio::task::JoinHandle;

fn address() -> String {
    std::env::var("TEST_MYSQL_ADDRESS").unwrap_or_else(|_| "127.0.0.1:53306/mobile".into())
}

fn script(arguments: &[&str]) -> String {
    let path = project().join("synthetic/load_practice_mysql.py");
    let output = Command::new("python3").arg(path).args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn pipeline(database: &Database, user: &str) -> Pipeline {
    let replica = Replica::new(&format!("mysql://{user}:dev@{}", address())).unwrap();
    Pipeline { source: Source::Mysql(replica), ..database.pipeline(&project()) }
}

fn follow(database: &Database) -> JoinHandle<anyhow::Result<()>> {
    let pipeline = pipeline(database, "mealplan_reader");
    tokio::spawn(async move { changes::follow(&pipeline, Duration::from_secs(1)).await })
}

/// Waits until a query gives the expected number.
async fn until(pool: &PgPool, query: &str, wanted: i64) {
    let mut found = -1;
    for _ in 0..150 {
        found = sqlx::query_scalar(query).fetch_one(pool).await.unwrap();
        if found == wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("{query}: {found} instead of {wanted}");
}

async fn recipes(pool: &PgPool) -> BTreeSet<(i32, Vec<u8>)> {
    sqlx::query_as("SELECT recipe_id, content_hash FROM live_recipe")
        .fetch_all(pool)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

#[tokio::test]
#[ignore = "needs the practice MySQL"]
async fn the_change_log_is_followed_without_loss_or_repeats() {
    let mut source = Conn::new(Opts::from_url(&format!("mysql://root:dev@{}", address())).unwrap()).await.unwrap();
    source.query_drop(script(&[])).await.unwrap();

    // The database and the exported files give the same catalog.
    let (database, from_files) = (Database::new().await, Database::new().await);
    let following = follow(&database);
    until(&database.pool, "SELECT count(*) FROM sync_state", 1).await;
    from_files.pipeline(&project().join("synthetic/data/source")).run(false).await.unwrap();
    let before = recipes(&database.pool).await;
    assert!(before == recipes(&from_files.pool).await);

    // 15 edits and 5 deletions among 500 page views.
    source.query_drop(script(&["--changes"])).await.unwrap();
    let summary: Value =
        serde_json::from_slice(&std::fs::read(project().join("synthetic/data/expected/summary.json")).unwrap())
            .unwrap();
    let ids = |name: &str| -> BTreeSet<i32> {
        summary["changes"][name].as_array().unwrap().iter().map(|id| id.as_i64().unwrap() as i32).collect()
    };
    let (edited, deleted) = (ids("recipes_really_changed"), ids("recipes_deleted"));
    let live = i64::try_from(before.len() - deleted.len()).unwrap();
    until(&database.pool, "SELECT count(*) FROM live_recipe", live).await;
    until(&database.pool, "SELECT count(*) FROM change_inbox WHERE applied_in IS NULL", 0).await;
    let after = recipes(&database.pool).await;
    let changed: BTreeSet<i32> = after.difference(&before).map(|(id, _)| *id).collect();
    assert_eq!(changed, edited);
    let removed: BTreeSet<i32> = sqlx::query_scalar("SELECT DISTINCT recipe_id FROM change_inbox WHERE removed")
        .fetch_all(&database.pool)
        .await
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(removed, deleted);
    let views: i64 = sqlx::query_scalar("SELECT page_views FROM sync_state").fetch_one(&database.pool).await.unwrap();
    assert!(views > 450, "{views}");

    // Changes made while the program is stopped arrive after it starts again.
    following.abort();
    let _ = following.await;
    let (one, other) = (*edited.first().unwrap(), *edited.last().unwrap());
    source.query_drop(format!("UPDATE recipes SET recipe_name = 'Nama Baru' WHERE id = {one}")).await.unwrap();
    source
        .query_drop("UPDATE categories SET category_name = 'Kuah Baru' WHERE category_name = 'Berkuah'")
        .await
        .unwrap();
    source.query_drop(format!("UPDATE recipes SET is_publish = 0 WHERE id = {other}")).await.unwrap();
    let following = follow(&database);
    until(&database.pool, "SELECT count(*) FROM live_recipe WHERE name = 'Nama Baru'", 1).await;
    until(&database.pool, "SELECT count(*) FROM live_recipe", live - 1).await;
    let renamed: i64 = source
        .query_first(
            "SELECT count(DISTINCT l.recipe_id) FROM category_recipe l JOIN categories c ON c.id = l.category_id
             JOIN recipes r ON r.id = l.recipe_id
             WHERE category_name = 'Kuah Baru' AND is_publish = 1 AND is_approved = 1 AND r.deleted_at IS NULL",
        )
        .await
        .unwrap()
        .unwrap();
    until(
        &database.pool,
        "SELECT count(*) FROM live_recipe WHERE concepts && array(SELECT concept_id FROM concept WHERE name = 'Kuah Baru')",
        renamed,
    ).await;

    // An edit that is taken back leaves no new version.
    let version: i32 =
        sqlx::query_scalar("SELECT version FROM active_catalog").fetch_one(&database.pool).await.unwrap();
    source.query_drop(format!("UPDATE recipes SET recipe_time = recipe_time + 1 WHERE id = {one}")).await.unwrap();
    source.query_drop(format!("UPDATE recipes SET recipe_time = recipe_time - 1 WHERE id = {one}")).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    until(&database.pool, "SELECT count(*) FROM change_inbox WHERE applied_in IS NULL", 0).await;
    let now: i32 = sqlx::query_scalar("SELECT version FROM active_catalog").fetch_one(&database.pool).await.unwrap();
    assert!(now <= version + 2, "{now} after {version}"); // Seen between the two edits, or not at all.

    // A comparison with the whole source finds no recipe that was missed. The name "Berkuah" is tidied away.
    pipeline(&database, "mealplan_reader").run(false).await.unwrap();
    let recipes: Value = sqlx::query_scalar("SELECT report->'recipes' FROM pipeline_run ORDER BY run_id DESC LIMIT 1")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(recipes, serde_json::json!({"added": 0, "changed": 0, "removed": 0}));

    // A column that disappears stops the sync and leaves the catalog as it was.
    source.query_drop("ALTER TABLE recipes RENAME COLUMN recipe_portion TO portion").await.unwrap();
    source.query_drop(format!("UPDATE recipes SET recipe_name = 'Rusak' WHERE id = {one}")).await.unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(20), following).await.unwrap().unwrap().unwrap_err();
    assert!(stopped.is::<Stop>() && stopped.to_string().contains("recipe_portion"), "{stopped}");
    until(&database.pool, "SELECT count(*) FROM live_recipe WHERE name = 'Nama Baru'", 1).await;

    // An account that could change the source is refused.
    let refused = pipeline(&database, "root").run(false).await.unwrap_err();
    assert!(refused.is::<Stop>() && refused.to_string().contains("only read"), "{refused}");
    for database in [database, from_files] {
        database.finish().await;
    }
}

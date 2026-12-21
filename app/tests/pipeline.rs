//! The pipeline against the synthetic export, whose right answers are known.

mod common;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use common::{Database, SourceCopy, project, service::StandIn};
use mealplan::pipeline::{
    extract::read_files,
    run::{RunResult, roll_back},
    suggest::{Lines, suggest},
};
use serde_json::Value;

fn expected_rows(file: &str) -> Vec<HashMap<String, String>> {
    let path = project().join("synthetic/data/expected").join(file);
    csv::ReaderBuilder::new().delimiter(b';').from_path(path).unwrap().deserialize().map(Result::unwrap).collect()
}

fn expected_json(file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(project().join("synthetic/data/expected").join(file)).unwrap()).unwrap()
}

fn source_snapshot(source: &SourceCopy) -> BTreeMap<String, Vec<u8>> {
    ["recipes.csv", "categories.csv", "recipes_products.csv"]
        .into_iter()
        .map(|file| (file.to_owned(), std::fs::read(source.0.join(file)).unwrap()))
        .collect()
}

async fn live_ids(database: &Database) -> BTreeSet<i32> {
    let ids: Vec<i32> =
        sqlx::query_scalar("SELECT recipe_id FROM live_recipe").fetch_all(&database.pool).await.unwrap();
    ids.into_iter().collect()
}

#[tokio::test]
async fn every_recipe_and_line_matches_the_known_answers() {
    let database = Database::new().await;
    let source = SourceCopy::new();
    assert_eq!(database.pipeline(&source.0).run(false).await.unwrap(), RunResult::Published(1));

    // Compare ingredient names, not numbers: each expected key has a list of names.
    let names: HashMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT n.name, c.name FROM concept_name n JOIN concept c USING (concept_id) WHERE kind = 'ingredient'",
    )
    .fetch_all(&database.pool)
    .await
    .unwrap()
    .into_iter()
    .collect();
    let mut wanted_name: HashMap<String, String> =
        HashMap::from([("garam".into(), "garam".into()), ("merica".into(), "merica".into())]);
    for (key, concept) in expected_json("concepts.json").as_object().unwrap() {
        let shown: BTreeSet<_> =
            concept["names"].as_array().unwrap().iter().map(|name| names[name.as_str().unwrap()].clone()).collect();
        assert_eq!(shown.len(), 1, "{key}: all names must lead to one ingredient");
        wanted_name.insert(key.clone(), shown.into_iter().next().unwrap());
    }
    for (product, name) in [("product_1", "Kaldu Contoh"), ("product_2", "Bumbu Contoh"), ("product_3", "Saus Contoh")]
    {
        wanted_name.insert(product.into(), name.into());
    }

    type Stored = (i32, i16, String, Option<String>, Option<i32>, Option<i32>, Option<String>, String);
    let stored: BTreeMap<(i32, i16), Stored> = sqlx::query_as::<_, Stored>(
        "SELECT recipe_id, line_number, l.kind, c.name, amount_top, amount_under, unit, original
         FROM live_recipe JOIN recipe_line l USING (content_hash) LEFT JOIN concept c USING (concept_id)",
    )
    .fetch_all(&database.pool)
    .await
    .unwrap()
    .into_iter()
    .map(|row| ((row.0, row.1), row))
    .collect();
    let live = live_ids(&database).await;
    let mut compared = 0;
    for line in expected_rows("lines.csv") {
        let key = (line["recipe_id"].parse().unwrap(), line["line"].parse().unwrap());
        if !live.contains(&key.0) {
            continue;
        }
        let (_, _, kind, name, top, under, unit, original) = &stored[&key];
        let amount = top.map(|top| match under.unwrap() {
            1 => top.to_string(),
            under => format!("{top}/{under}"),
        });
        let found = (
            kind.as_str(),
            name.clone().unwrap_or_default(),
            amount.unwrap_or_default(),
            unit.clone().unwrap_or_default(),
        );
        let wanted = wanted_name.get(&line["ingredient"]).cloned().unwrap_or_default();
        assert_eq!(found, (line["kind"].as_str(), wanted, line["amount"].clone(), line["unit"].clone()), "{original}");
        assert_eq!(*original, line["text"]);
        compared += 1;
    }
    assert_eq!(compared, stored.len());

    type Facts = (i32, String, Option<i16>, Option<i16>, bool, bool, String);
    let facts: Vec<Facts> = sqlx::query_as(
        "SELECT recipe_id, r.name, minutes, servings, ready, spicy, coalesce(c.name, '')
         FROM live_recipe r LEFT JOIN concept c ON c.concept_id = main_concept ORDER BY recipe_id",
    )
    .fetch_all(&database.pool)
    .await
    .unwrap();
    let expected = expected_rows("recipes.csv");
    assert_eq!(facts.len(), expected.len());
    for (found, wanted) in facts.iter().zip(&expected) {
        let main = if wanted["ready"] == "1" || wanted["servings"] == "0" {
            wanted_name[&wanted["main"]].clone()
        } else {
            String::new()
        };
        let servings = wanted["servings"].parse().ok().filter(|n| *n > 0);
        let right: Facts = (
            wanted["recipe_id"].parse().unwrap(),
            wanted["name"].clone(),
            wanted["minutes"].parse().ok(),
            servings,
            wanted["ready"] == "1",
            wanted["spicy"] == "1",
            main,
        );
        assert_eq!(*found, right);
    }
    database.finish().await;
}

#[tokio::test]
async fn a_second_run_changes_nothing_and_page_views_are_not_changes() {
    let database = Database::new().await;
    let source = SourceCopy::new();
    let pipeline = database.pipeline(&source.0);
    let original_source = source_snapshot(&source);
    pipeline.run(false).await.unwrap();
    assert_eq!(source_snapshot(&source), original_source);
    assert_eq!(pipeline.run(false).await.unwrap(), RunResult::NoChange);
    assert_eq!(source_snapshot(&source), original_source);
    source.edit(|row, at| {
        row[at("updated_at")] = "2026-12-20 10:00:00.000".into();
        row[at("last_visited_at")] = "2026-12-20 10:00:00.000".into();
        true
    });
    assert_eq!(pipeline.run(false).await.unwrap(), RunResult::NoChange);
    database.finish().await;
}

#[tokio::test]
async fn edits_and_withdrawals_store_only_what_changed_and_can_be_rolled_back() {
    let database = Database::new().await;
    let source = SourceCopy::new();
    let pipeline = database.pipeline(&source.0);
    pipeline.run(false).await.unwrap();
    let before = live_ids(&database).await;
    source.edit(|row, at| {
        match row[0].as_str() {
            "900001" => row[at("recipe_time")] = "35".into(),
            "900003" => row[at("is_publish")] = "0".into(),
            "900004" => row[at("is_approved")] = "0".into(),
            "900005" => row[at("deleted_at")] = "2026-12-20 10:00:00.000".into(),
            "900006" => row[at("ingredients_new")] = "{broken".into(),
            "900007" => return false,
            _ => {}
        }
        true
    });
    assert_eq!(pipeline.run(false).await.unwrap(), RunResult::Published(2));
    let gone: Vec<i32> = before.difference(&live_ids(&database).await).copied().collect();
    assert_eq!(gone, [900003, 900004, 900005, 900006, 900007]);
    let added: i64 =
        sqlx::query_scalar("SELECT count(*) FROM recipe WHERE valid_from = 2").fetch_one(&database.pool).await.unwrap();
    assert_eq!(added, 1);
    let aside: Vec<(i32, String)> =
        sqlx::query_as("SELECT recipe_id, reason FROM set_aside_row").fetch_all(&database.pool).await.unwrap();
    assert_eq!(aside, [(900006, "the ingredient text cannot be read".into())]);

    roll_back(&database.pool, 1).await.unwrap();
    assert_eq!(live_ids(&database).await, before);
    assert!(roll_back(&database.pool, 99).await.is_err());
    database.finish().await;
}

#[tokio::test]
async fn bad_source_data_stops_the_run_and_users_keep_the_current_version() {
    let database = Database::new().await;
    let source = SourceCopy::new();
    let pipeline = database.pipeline(&source.0);
    pipeline.run(false).await.unwrap();
    let before = live_ids(&database).await;
    let original = std::fs::read(source.0.join("recipes.csv")).unwrap();

    // Too many recipes disappear.
    let mut row_number = 0;
    source.edit(|_, _| {
        row_number += 1;
        row_number % 10 != 0
    });
    let failed_input = source_snapshot(&source);
    let error = pipeline.run(false).await.unwrap_err().to_string();
    assert!(error.contains("more than 5%"), "{error}");
    assert_eq!(source_snapshot(&source), failed_input);
    // An identifier is repeated.
    std::fs::write(source.0.join("recipes.csv"), &original).unwrap();
    source.edit(|row, _| {
        if row[0] == "900002" {
            row[0] = "900001".into();
        }
        true
    });
    let failed_input = source_snapshot(&source);
    assert!(pipeline.run(false).await.unwrap_err().to_string().contains("appears twice"));
    assert_eq!(source_snapshot(&source), failed_input);
    // A column is missing.
    let text = String::from_utf8(original).unwrap().replacen("\"recipe_portion\"", "\"portion\"", 1);
    std::fs::write(source.0.join("recipes.csv"), text).unwrap();
    let failed_input = source_snapshot(&source);
    assert!(pipeline.run(false).await.unwrap_err().to_string().contains("\"recipe_portion\" is missing"));
    assert_eq!(source_snapshot(&source), failed_input);

    assert_eq!(live_ids(&database).await, before);
    let results: Vec<String> =
        sqlx::query_scalar("SELECT result FROM pipeline_run ORDER BY run_id").fetch_all(&database.pool).await.unwrap();
    assert_eq!(results, ["published", "stopped", "stopped", "stopped"]);
    database.finish().await;
}

#[tokio::test]
async fn unknown_wording_waits_for_a_person() {
    let database = Database::new().await;
    let source = SourceCopy::new();
    let unknown = r#"{"1":{"section":"Bahan","contents":[{"v_page_element_ingredient_item":"200 g ayam negeri"}]}}"#;
    source.edit(|row, at| {
        if row[0] == "900001" {
            row[at("ingredients_new")] = unknown.into();
        }
        true
    });
    let pipeline = database.pipeline(&source.0);
    pipeline.run(false).await.unwrap();
    let line = "SELECT l.kind, c.name FROM live_recipe JOIN recipe_line l USING (content_hash)
                LEFT JOIN concept c USING (concept_id) WHERE recipe_id = 900001";
    let found: (String, Option<String>) = sqlx::query_as(line).fetch_one(&database.pool).await.unwrap();
    assert_eq!(found, ("unresolved".into(), None));
    let queue: Vec<String> = sqlx::query_scalar("SELECT line_text FROM line_decision WHERE current")
        .fetch_all(&database.pool)
        .await
        .unwrap();
    assert_eq!(queue, ["ayam negeri"]);

    // Without an answer the job says that it is not finished, and the line keeps its place in the queue.
    let decided = "SELECT decided_by FROM line_decision WHERE current";
    let stopped = suggest(&database.pool, &database.ai(None), Lines::Unknown).await.unwrap_err().to_string();
    assert!(stopped.contains("0 of 1 lines"), "{stopped}");
    let by: Option<String> = sqlx::query_scalar(decided).fetch_one(&database.pool).await.unwrap();
    assert_eq!(by, None);
    // With one, the suggestion names the model that made it, and is not asked again.
    let ai = database.ai(Some(&StandIn::default().start().await));
    assert_eq!(suggest(&database.pool, &ai, Lines::Unknown).await.unwrap(), (1, 1));
    let by: Option<String> = sqlx::query_scalar(decided).fetch_one(&database.pool).await.unwrap();
    assert_eq!(by.as_deref(), Some("ai:stand-in"));
    assert_eq!(suggest(&database.pool, &ai, Lines::Unknown).await.unwrap(), (0, 0));

    // A suggestion alone changes nothing.
    let chicken: i16 = sqlx::query_scalar("SELECT concept_id FROM concept WHERE name = 'ayam'")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE line_decision SET concept_id = $1, decided_by = 'ai:test'")
        .bind(chicken)
        .execute(&database.pool)
        .await
        .unwrap();
    assert_eq!(pipeline.run(false).await.unwrap(), RunResult::NoChange);
    sqlx::query("UPDATE line_decision SET status = 'approved', decided_by = 'reviewer'")
        .execute(&database.pool)
        .await
        .unwrap();
    assert_eq!(pipeline.run(false).await.unwrap(), RunResult::Published(2));
    let found: (String, Option<String>) = sqlx::query_as(line).fetch_one(&database.pool).await.unwrap();
    assert_eq!(found, ("item".into(), Some("ayam".into())));
    database.finish().await;
}

#[tokio::test]
async fn each_account_reaches_only_its_own_part() {
    let database = Database::new().await;
    for (role, statement) in [
        ("mealplan_service", "UPDATE recipe SET ready = true"),
        ("mealplan_service", "INSERT INTO concept (kind, name) VALUES ('group', 'x')"),
        ("mealplan_service", "DELETE FROM line_decision"),
        ("mealplan_pipeline", "SELECT * FROM planned_meal"),
        ("mealplan_pipeline", "SELECT * FROM conversation"),
        ("mealplan_pipeline", "SELECT * FROM grocery_item"),
    ] {
        let mut tx = database.pool.begin().await.unwrap();
        sqlx::query(&format!("SET LOCAL ROLE {role}")).execute(&mut *tx).await.unwrap();
        let error = sqlx::query(statement).execute(&mut *tx).await.unwrap_err().to_string();
        assert!(error.contains("permission denied"), "{role}: {statement}: {error}");
    }
    database.finish().await;
}

#[test]
fn personal_columns_are_never_read() {
    let source = SourceCopy::new();
    source.edit(|row, at| {
        row[at("user_id")] = "someone@example.com".into();
        true
    });
    let extracted = read_files(&source.0).unwrap();
    assert!(!serde_json::to_string(&extracted.data.recipes).unwrap().contains("someone@example.com"));
}

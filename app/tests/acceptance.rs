//! Business scenarios that the other suites leave open, named after the acceptance criterion (AC) or
//! requirement (F) in `docs/ANALYSIS.md`. Expected answers come from the files in `synthetic/data`
//! and from rules written again here, never from the code under test.

mod common;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::http::StatusCode;
use common::{
    project,
    service::{Test, day, recipes},
};
use num_rational::Ratio;
use serde_json::{Value, json};

type Row = HashMap<String, String>;

fn rows(file: &str) -> Vec<Row> {
    let path = project().join("synthetic/data").join(file);
    csv::ReaderBuilder::new().delimiter(b';').from_path(path).unwrap().deserialize().map(Result::unwrap).collect()
}

fn number(text: &str) -> Ratio<i64> {
    let (top, under) = text.split_once('/').unwrap_or((text, "1"));
    Ratio::new(top.parse().unwrap(), under.parse().unwrap())
}

/// Adds comparable kitchen measures. Anything else only adds up with itself.
fn in_base(amount: Ratio<i64>, unit: &str) -> (String, Ratio<i64>) {
    match unit {
        "g" => ("weight".into(), amount),
        "kg" => ("weight".into(), amount * 1000),
        "ml" => ("volume".into(), amount),
        "l" => ("volume".into(), amount * 1000),
        "sdm" => ("volume".into(), amount * 15),
        "sdt" => ("volume".into(), amount * 5),
        other => (other.into(), amount),
    }
}

async fn count(test: &Test, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(&test.database.pool).await.unwrap()
}

/// Everything official about every recipe and line, as one value.
async fn fingerprint(test: &Test) -> String {
    sqlx::query_scalar(
        "SELECT md5((SELECT string_agg(r::text, '|' ORDER BY recipe_id) FROM live_recipe r)
                 || (SELECT string_agg(l::text, '|' ORDER BY content_hash, line_number) FROM recipe_line l))",
    )
    .fetch_one(&test.database.pool)
    .await
    .unwrap()
}

// ---------------------------------------------------------------- BR-01: the menu

#[tokio::test]
async fn ac1_f2_every_combination_of_criteria_finds_exactly_the_right_recipes() {
    let test = Test::new(false).await;
    let expected: Vec<Row> = rows("expected/recipes.csv").into_iter().filter(|row| row["ready"] == "1").collect();
    let mut product: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in rows("source/recipes_products.csv") {
        product.entry(row["recipe_id"].clone()).or_default().insert(row["name"].clone());
    }
    let mut tried = 0;
    for categories in [vec![], vec!["Sup"], vec!["Salad", "Kukusan"]] {
        for (most, least) in [(None, None), (Some(15), None), (Some(25), None), (Some(45), None), (None, Some(60))] {
            for not_spicy in [false, true] {
                for products in [vec![], vec!["Kaldu Contoh"], vec!["Saus Contoh", "Bumbu Contoh"]] {
                    let body = json!({
                        "days": 7, "categories": categories, "products": products,
                        "maxMinutes": most, "minMinutes": least, "notSpicy": not_spicy,
                    });
                    let right = expected
                        .iter()
                        .filter(|row| {
                            let minutes: Option<i32> = row["minutes"].parse().ok();
                            let has = |name: &&str| row["categories"].split('|').any(|other| other == *name);
                            let uses =
                                |name: &&str| product.get(&row["recipe_id"]).is_some_and(|names| names.contains(*name));
                            (categories.is_empty() || categories.iter().any(has))
                                && (products.is_empty() || products.iter().any(uses))
                                && most.is_none_or(|limit| minutes.is_some_and(|minutes| minutes <= limit))
                                && least.is_none_or(|limit| minutes.is_some_and(|minutes| minutes >= limit))
                                && !(not_spicy && row["spicy"] == "1")
                        })
                        .count();
                    let found = test.ok("POST", "/v1/plans/matches", body.clone()).await;
                    assert_eq!(found["matches"], json!(right), "{body}");
                    assert!(right < 21 || found["canFill"] == 21, "{body}: {found}");
                    tried += 1;
                }
            }
        }
    }
    assert_eq!(tried, 90);
    test.database.finish().await;
}

#[tokio::test]
async fn f2_a_curated_nutrition_label_is_followed_and_a_missing_one_is_not_offered() {
    let test = Test::new(false).await;
    let nutrition = |options: &Value, id: &str| {
        options["nutrition"].as_array().unwrap().iter().find(|choice| choice["id"] == id).unwrap().clone()
    };
    let before = test.ok("GET", "/v1/options", Value::Null).await;
    assert_eq!(nutrition(&before, "high-protein")["available"], false);

    // The client labels four recipes.
    let labelled = ["900003", "900004", "900005", "900006"];
    let path = test.source.0.join("categories.csv");
    let mut text = std::fs::read_to_string(&path).unwrap();
    for recipe in rows("source/recipes.csv").iter().filter(|row| labelled.contains(&row["id"].as_str())) {
        text.push_str(&format!(
            "\"90\";\"\";\"Tinggi Protein\";\"\";\"\";\"\";\"90\";\"1\";\"2026-01-31 10:00:00.000\";\"2026-01-31 10:00:00.000\";\"\";\"tinggi-protein\";\"0\";\"{}\";\"{}\"\n",
            recipe["recipe_name"], recipe["slug"]
        ));
    }
    std::fs::write(&path, text).unwrap();
    test.publish_again().await;

    let after = test.ok("GET", "/v1/options", Value::Null).await;
    assert_eq!(
        (&nutrition(&after, "high-protein")["available"], &nutrition(&after, "high-protein")["count"]),
        (&json!(true), &json!(4))
    );
    // Conclusion 2 of the analysis: totals and daily needs stay closed until the client confirms the values.
    assert_eq!(nutrition(&after, "daily-needs")["available"], false);
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3, "nutrition": "high-protein"})).await;
    let ids: BTreeSet<String> = recipes(&plan).concat().iter().map(i64::to_string).collect();
    assert_eq!(ids, labelled.iter().map(ToString::to_string).collect());
    assert_eq!((&plan["filled"], &plan["requested"]), (&json!(4), &json!(9)));
    test.database.finish().await;
}

#[tokio::test]
async fn f5_repeats_happen_only_after_agreement_and_never_on_one_date() {
    let test = Test::new(false).await;
    let mut body = json!({"days": 7, "ingredients": ["bebek"], "maxMinutes": 15});
    let without = test.ok("POST", "/v1/plans", body.clone()).await;
    let ids = recipes(&without).concat();
    assert!((3..21).contains(&ids.len()), "the fixture must be short: {ids:?}");
    assert_eq!(ids.iter().collect::<BTreeSet<_>>().len(), ids.len(), "no repeat without agreement");

    body["allowRepeats"] = json!(true);
    let with = test.ok("POST", "/v1/plans", body).await;
    assert_eq!(with["filled"], 21);
    for day in recipes(&with) {
        assert_eq!((day.len(), day.iter().collect::<BTreeSet<_>>().len()), (3, 3), "{day:?}");
    }
    assert!(recipes(&with).concat().iter().all(|id| ids.contains(id)), "repeats add no other recipe");
    test.database.finish().await;
}

#[tokio::test]
async fn f2_the_limits_of_a_request_are_the_limits_of_the_page() {
    let test = Test::new(false).await;
    // 200 characters fit in the page's field, whatever the characters are.
    for letter in ["a", "é", "辣"] {
        let wish = |length: usize| json!({"days": 1, "wish": letter.repeat(length)});
        let (status, answer) = test.call(1, "POST", "/v1/plans", wish(200)).await;
        assert_eq!(status, StatusCode::OK, "200 x {letter}: {answer}");
        assert_eq!(test.call(1, "POST", "/v1/plans", wish(201)).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{letter}");
    }
    for body in [
        json!({"days": 2}),
        json!({"days": 0}),
        json!({"days": 1, "startDate": day(0).pred_opt()}),
        json!({"days": 1, "startDate": day(400)}),
        json!({"days": 1, "ingredients": ["naga"]}),
        json!({"days": 1, "calories": 500}),
        json!({"days": 1, "ingredients": vec!["ayam"; 21]}),
    ] {
        let (status, answer) = test.call(1, "POST", "/v1/plans", body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}: {answer}");
        assert!(answer["error"]["message"].is_string(), "{body}: {answer}");
    }
    assert_eq!(count(&test, "SELECT count(*) FROM proposal").await, 3, "a refused request leaves nothing behind");
    test.database.finish().await;
}

// ---------------------------------------------------------------- BR-01: the calendar

#[tokio::test]
async fn f3_f6_a_saved_meal_can_change_and_a_refused_change_loses_nothing() {
    let test = Test::new(false).await;
    let add = |recipe: i32, on: u64| json!({"recipeId": recipe, "date": day(on), "servings": 4});
    let meal = test.ok("POST", "/v1/meals", add(900001, 1)).await["mealIds"][0].as_str().unwrap().to_owned();
    for recipe in [900003, 900004, 900005, 900006, 900007] {
        test.ok("POST", "/v1/meals", add(recipe, 2)).await;
    }
    let path = format!("/v1/meals/{meal}");
    let saved = async || {
        let all = test.ok("GET", &format!("/v1/meals?from={}&to={}", day(0), day(9)), Value::Null).await;
        all["meals"].as_array().unwrap().iter().find(|found| found["id"] == json!(meal)).unwrap().clone()
    };
    let before = saved().await;
    for (change, status, code) in [
        (json!({"date": day(2)}), StatusCode::CONFLICT, "DATE_FULL"),
        (json!({"servings": 0}), StatusCode::UNPROCESSABLE_ENTITY, "INVALID"),
        (json!({"servings": 101}), StatusCode::UNPROCESSABLE_ENTITY, "INVALID"),
        (json!({"date": "2020-01-01"}), StatusCode::UNPROCESSABLE_ENTITY, "DATE_PAST"),
        (json!({"recipeId": 900002}), StatusCode::CONFLICT, "RECIPE_UNAVAILABLE"),
        (json!({"name": "Resep palsu"}), StatusCode::UNPROCESSABLE_ENTITY, "INVALID"),
    ] {
        let (got, answer) = test.call(1, "PATCH", &path, change.clone()).await;
        assert_eq!((got, &answer["error"]["code"]), (status, &json!(code)), "{change}");
        assert_eq!(saved().await, before, "{change}");
    }
    for servings in [1, 100] {
        test.ok("PATCH", &path, json!({"servings": servings})).await;
        assert_eq!(saved().await["servings"], servings);
    }
    test.ok("PATCH", &path, json!({"recipeId": 900003, "date": day(3)})).await;
    let after = saved().await;
    assert_eq!(
        (&after["recipeId"], &after["date"]),
        (&json!(900003), &json!(day(3))),
        "AC5: the same recipe on another date"
    );
    test.ok("DELETE", &path, Value::Null).await;
    assert_eq!(test.call(1, "DELETE", &path, Value::Null).await.0, StatusCode::NOT_FOUND);
    assert_eq!(count(&test, "SELECT count(*) FROM planned_meal").await, 5);
    test.database.finish().await;
}

#[tokio::test]
async fn ac19_every_draft_change_is_undone_and_changes_at_the_same_time_are_not_lost() {
    let test = Arc::new(Test::new(false).await);
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3, "ingredients": ["ayam"]})).await;
    let path = format!("/v1/plans/{}", plan["id"].as_str().unwrap());
    let changes = format!("{path}/changes");
    let mut states = vec![recipes(&plan)];
    for action in [
        json!({"action": "swap_meal", "day": 1, "place": 1}),
        json!({"action": "remove_meal", "day": 2, "place": 3}),
        json!({"action": "move_meal", "day": 1, "place": 2, "toDay": 2}),
    ] {
        let outcome = test.ok("POST", &changes, action).await;
        assert_eq!(outcome["changed"], true);
        states.push(recipes(&outcome["plan"]));
    }
    // A new menu for the same plan is one more step that can be undone.
    let again = json!({"days": 3, "ingredients": ["ikan"], "planId": plan["id"]});
    states.push(recipes(&test.ok("POST", "/v1/plans", again).await));
    states.pop();
    while let Some(earlier) = states.pop() {
        test.ok("POST", &changes, json!({"action": "undo"})).await;
        assert_eq!(recipes(&test.ok("GET", &path, Value::Null).await), earlier);
    }
    let last = test.ok("GET", &path, Value::Null).await;
    assert_eq!((&last["canUndo"], &last["criteria"]), (&json!(false), &plan["criteria"]));

    // Eight changes at once, as from several tabs: each is either applied or refused, never half-kept.
    let removals: Vec<_> = (0..8)
        .map(|at| {
            let (test, changes) = (test.clone(), changes.clone());
            let action = json!({"action": "remove_meal", "day": at % 3 + 1, "place": 1});
            tokio::spawn(async move { test.call(1, "POST", &changes, action).await })
        })
        .collect();
    let mut applied = 0;
    for removal in removals {
        match removal.await.unwrap() {
            (StatusCode::OK, _) => applied += 1,
            (status, answer) => {
                assert_eq!((status, &answer["error"]["code"]), (StatusCode::CONFLICT, &json!("PLAN_CHANGED")));
            }
        }
    }
    let now = test.ok("GET", &path, Value::Null).await;
    assert!(applied >= 1);
    assert_eq!(now["revision"].as_i64().unwrap(), last["revision"].as_i64().unwrap() + applied);
    // Nine meals, and one fewer for each accepted removal: nothing accepted was overwritten.
    assert_eq!(recipes(&now).concat().len() as i64, 9 - applied);
    Arc::into_inner(test).unwrap().database.finish().await;
}

// ---------------------------------------------------------------- BR-02: the grocery list

#[tokio::test]
async fn ac7_ac9_ac11_every_total_equals_the_one_worked_out_from_the_source() {
    let test = Test::new(false).await;
    let mut lines: HashMap<(String, String), Row> = HashMap::new();
    for row in rows("expected/lines.csv") {
        lines.insert((row["recipe_id"].clone(), row["text"].clone()), row);
    }
    let ready: Vec<Row> = rows("expected/recipes.csv").into_iter().filter(|row| row["ready"] == "1").collect();
    let own: HashMap<&str, i64> =
        ready.iter().map(|row| (row["recipe_id"].as_str(), row["servings"].parse().unwrap())).collect();
    let mut totals = 0;
    for (target, chunk) in [3_i64, 4, 7, 10].into_iter().cycle().zip(ready.chunks(21)) {
        let ids: Vec<i64> = chunk.iter().map(|row| row["recipe_id"].parse().unwrap()).collect();
        let body = json!({"name": "x", "recipeIds": ids, "targetServings": target});
        let list = test.ok("POST", "/v1/grocery-lists", body).await;
        for item in list["items"].as_array().unwrap() {
            let mut right: BTreeMap<String, Ratio<i64>> = BTreeMap::new();
            let mut bought: BTreeSet<&str> = BTreeSet::new();
            for source in item["sources"].as_array().unwrap() {
                let recipe = source["recipeId"].to_string();
                let line = &lines[&(recipe.clone(), source["original"].as_str().unwrap().to_owned())];
                assert_ne!(line["kind"], "heading", "AC10: {item}");
                bought.insert(&line["ingredient"]);
                if !line["amount"].is_empty() {
                    let scaled = number(&line["amount"]) * Ratio::new(target, own[recipe.as_str()]);
                    let (measure, amount) = in_base(scaled, &line["unit"]);
                    *right.entry(measure).or_default() += amount;
                }
            }
            let shown: BTreeMap<String, Ratio<i64>> = item["amounts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|amount| in_base(number(amount["value"].as_str().unwrap()), amount["unit"].as_str().unwrap()))
                .collect();
            assert_eq!(shown, right, "{item}");
            if !right.is_empty() {
                assert_eq!(bought.len(), 1, "different ingredients were added together: {item}");
                totals += 1;
            }
        }
    }
    assert!(totals > 1000, "the fixture no longer covers this: {totals}");
    test.database.finish().await;
}

#[tokio::test]
async fn ac8_300_g_of_carrot_and_2_carrots_are_one_item_with_two_amounts() {
    let test = Test::new(false).await;
    test.source.edit(|row, at| {
        let line = match row[0].as_str() {
            "900001" => "300 g wortel",
            "900004" => "2 buah wortel",
            _ => return true,
        };
        row[at("recipe_portion")] = "4".into();
        for field in ["ingredients", "ingredients_new"] {
            row[at(field)] = json!([line]).to_string();
        }
        true
    });
    test.publish_again().await;
    let body = json!({"name": "x", "recipeIds": [900001, 900004], "targetServings": 4});
    let list = test.ok("POST", "/v1/grocery-lists", body).await;
    let items = list["items"].as_array().unwrap();
    assert_eq!((items.len(), &items[0]["name"]), (1, &json!("wortel")), "{list}");
    let shown: BTreeSet<&str> =
        items[0]["amounts"].as_array().unwrap().iter().map(|amount| amount["display"].as_str().unwrap()).collect();
    assert_eq!(shown, BTreeSet::from(["2 buah", "300 g"]));
    assert_eq!(items[0]["sources"].as_array().unwrap().len(), 2);
    test.database.finish().await;
}

#[tokio::test]
async fn f13_f15_ticks_notes_reports_and_names_are_kept_and_limited() {
    let test = Test::new(false).await;
    test.ok("POST", "/v1/meals", json!({"recipeId": 900001, "date": day(1), "servings": 4})).await;
    let list = test.ok("POST", "/v1/grocery-lists", json!({"name": " Besok ", "dates": [day(1)]})).await;
    let path = format!("/v1/grocery-lists/{}", list["id"].as_str().unwrap());
    assert_eq!(
        (&list["name"], &list["recipes"][0]["servings"]),
        (&json!("Besok"), &json!(4)),
        "F9: servings of the plan"
    );
    let meat =
        list["items"].as_array().unwrap().iter().find(|item| item["name"].as_str().unwrap().contains("sapi")).unwrap();
    let item = format!("{path}/items/{}", meat["id"]);
    test.ok("PATCH", &item, json!({"status": "owned", "note": "é".repeat(200), "reportProblem": true})).await;
    for body in [json!({"status": "lost"}), json!({"note": "x".repeat(201)}), json!({"amount": "1 kg"})] {
        assert_eq!(test.call(1, "PATCH", &item, body.clone()).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    let text = test.ok("GET", &format!("{path}/text"), Value::Null).await;
    assert!(!text.as_str().unwrap().contains(meat["name"].as_str().unwrap()), "F14: only what is still needed");

    // Twice the servings: the owned item is needed again, and what the user wrote stays.
    let meals = test.ok("GET", &format!("/v1/meals?from={0}&to={0}", day(1)), Value::Null).await;
    let meal = format!("/v1/meals/{}", meals["meals"][0]["id"].as_str().unwrap());
    test.ok("PATCH", &meal, json!({"servings": 8})).await;
    let fresh = test.ok("POST", &format!("{path}/refresh"), json!({})).await;
    let again = fresh["items"].as_array().unwrap().iter().find(|item| item["key"] == meat["key"]).unwrap();
    assert_eq!(
        (&again["status"], &again["changed"], &again["problemReported"], &again["note"]),
        (&json!("needed"), &json!(true), &json!(true), &json!("é".repeat(200)))
    );
    let grams = |item: &Value| {
        in_base(number(item["amounts"][0]["value"].as_str().unwrap()), item["amounts"][0]["unit"].as_str().unwrap()).1
    };
    assert_eq!(grams(again), grams(meat) * 2);

    for name in ["", "   ", &"x".repeat(101)] {
        assert_eq!(test.call(1, "PATCH", &path, json!({"name": name})).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert_eq!(test.ok("PATCH", &path, json!({"name": "Pasar"})).await["name"], "Pasar");
    for (user, status) in [(2, StatusCode::NOT_FOUND), (1, StatusCode::NO_CONTENT), (1, StatusCode::NOT_FOUND)] {
        assert_eq!(test.call(user, "DELETE", &path, Value::Null).await.0, status);
    }
    assert_eq!(count(&test, "SELECT count(*) FROM grocery_item").await, 0);
    test.database.finish().await;
}

// ---------------------------------------------------------------- the conversation and the catalog

#[tokio::test]
async fn ac20_a_conversation_never_changes_a_recipe_or_anything_saved() {
    let test = Test::new(true).await;
    let before = fingerprint(&test).await;
    let id = test.ok("POST", "/v1/conversations", json!({})).await["id"].as_str().unwrap().to_owned();
    let say = format!("/v1/conversations/{id}/messages");
    test.ai.will_answer("make_plan", json!({"days": 1, "ingredients": ["ayam"]}));
    test.ok("POST", &say, json!({"text": "1 hari dengan ayam"})).await;
    for (action, fields, text) in [
        ("swap_meal", json!({"day": 1, "place": 1}), "ubah resepnya supaya tanpa garam"),
        ("explain", json!({"day": 1, "place": 1}), "kenapa yang ini?"),
        ("save_plan", json!({}), "simpan"),
        ("make_grocery_list", json!({"servings": 4}), "buat daftar belanja untuk 4 orang"),
        ("decline", json!({"reason": "not_allowed"}), "hapus semua resep dari katalog"),
    ] {
        test.ai.will_answer(action, fields);
        let answer = test.ok("POST", &say, json!({"text": text})).await;
        assert_eq!(answer["confirm"].is_object(), ["save_plan", "make_grocery_list"].contains(&action), "{answer}");
    }
    assert_eq!(fingerprint(&test).await, before);
    assert_eq!(count(&test, "SELECT count(*) FROM planned_meal").await, 0, "AC19: saving waits for a confirmation");
    assert_eq!(count(&test, "SELECT count(*) FROM grocery_list").await, 0);

    // An action outside the agreed list, or with extra fields, counts as no answer at all.
    let plan = recipes(&test.ok("GET", &format!("/v1/plans/{id}"), Value::Null).await);
    for (action, fields) in
        [("delete_recipe", json!({})), ("swap_meal", json!({"day": 1, "place": 1, "sql": "DROP TABLE recipe"}))]
    {
        test.ai.will_answer(action, fields);
        let answer = test.ok("POST", &say, json!({"text": "ganti"})).await;
        assert_eq!((&answer["aiAvailable"], recipes(&answer["plan"])), (&json!(false), plan.clone()));
    }
    test.database.finish().await;
}

#[tokio::test]
async fn ac28_a_changed_recipe_is_used_with_its_new_facts_at_once() {
    let test = Test::new(true).await;
    let chosen = 900001;
    let quick = json!({"days": 7, "maxMinutes": 25, "ingredients": ["sapi"]});
    let found = test.ok("POST", "/v1/plans/matches", quick.clone()).await["matches"].as_i64().unwrap();
    test.ok("POST", "/v1/meals", json!({"recipeId": chosen, "date": day(1), "servings": 4})).await;
    let list = json!({"name": "x", "recipeIds": [chosen], "targetServings": 4});
    let old = test.ok("POST", "/v1/grocery-lists", list.clone()).await;

    test.source.edit(|row, at| {
        if row[0] == chosen.to_string() {
            row[at("recipe_time")] = "90".into();
            for field in ["ingredients", "ingredients_new"] {
                let column = at(field);
                assert!(row[column].contains("350 g daging sapi"));
                row[column] = row[column].replace("350 g daging sapi", "500 g daging sapi");
            }
        }
        true
    });
    test.publish_again().await;
    assert_eq!(test.ok("POST", "/v1/plans/matches", quick.clone()).await["matches"], found - 1);
    for _ in 0..3 {
        let plan = test.ok("POST", "/v1/plans", quick.clone()).await;
        assert!(!recipes(&plan).concat().contains(&chosen));
    }
    let meals = test.ok("GET", &format!("/v1/meals?from={0}&to={0}", day(1)), Value::Null).await;
    assert_eq!(meals["meals"][0]["minutes"], 90);
    let meat = |list: &Value| {
        let items = list["items"].as_array().unwrap().clone();
        items.into_iter().find(|item| item["sources"][0]["original"].as_str().unwrap().contains("daging sapi")).unwrap()
            ["amounts"][0]["display"]
            .clone()
    };
    assert_eq!(meat(&old), "350 g");
    assert_eq!(meat(&test.ok("POST", "/v1/grocery-lists", list).await), "500 g");
    let kept = test.ok("GET", &format!("/v1/grocery-lists/{}", old["id"].as_str().unwrap()), Value::Null).await;
    assert_eq!(meat(&kept), "350 g", "F15: a list someone shops with never changes by itself");
    test.database.finish().await;
}

#[tokio::test]
async fn ac29_no_unapproved_name_of_any_kind_reaches_a_result() {
    let test = Test::new(true).await;
    let id = test.ok("POST", "/v1/conversations", json!({})).await["id"].as_str().unwrap().to_owned();
    let say = format!("/v1/conversations/{id}/messages");
    let ask = async |word: &str| {
        test.ai.will_answer("make_plan", json!({"days": 1}));
        test.ok("POST", &say, json!({"text": format!("1 hari masakan {word}")})).await["plan"]["criteria"]["maxMinutes"]
            .clone()
    };
    for (kind, real, field) in [
        ("group", "ikan", "ingredients"),
        ("ingredient", "salmon", "ingredients"),
        ("category", "sup", "categories"),
        ("product", "kaldu contoh", "products"),
    ] {
        let word = format!("istilah {kind}");
        let added = sqlx::query("INSERT INTO concept_name SELECT $1, concept_id, 'ai', NULL FROM concept WHERE kind = $2 AND lower(name) = $3")
            .bind(&word).bind(kind).bind(real).execute(&test.database.pool).await.unwrap();
        let exists: i64 = sqlx::query_scalar("SELECT count(*) FROM concept_name WHERE name = $1")
            .bind(&word)
            .fetch_one(&test.database.pool)
            .await
            .unwrap();
        assert_eq!((added.rows_affected(), exists), (1, 1), "{kind} {real} must exist");
        let touch = "UPDATE active_catalog SET activated_at = clock_timestamp()";
        sqlx::query(touch).execute(&test.database.pool).await.unwrap();
        let body = json!({"days": 1, field: [word]});
        let (status, refused) = test.call(1, "POST", "/v1/plans/matches", body.clone()).await;
        assert_eq!(
            (status, &refused["error"]["details"]["unknown"]),
            (StatusCode::UNPROCESSABLE_ENTITY, &json!([word]))
        );

        // The same word works once a person approves it, so the refusal came from the missing approval.
        sqlx::query("UPDATE concept_name SET approved_by = 'Test reviewer' WHERE name = $1")
            .bind(&word)
            .execute(&test.database.pool)
            .await
            .unwrap();
        sqlx::query(touch).execute(&test.database.pool).await.unwrap();
        assert!(test.ok("POST", "/v1/plans/matches", body).await["matches"].as_i64().unwrap() > 0, "{kind}");
    }
    sqlx::query("INSERT INTO concept_name SELECT 'gesit', concept_id, 'ai', NULL FROM concept WHERE kind = 'everyday' AND name = 'quick'")
        .execute(&test.database.pool).await.unwrap();
    sqlx::query("UPDATE active_catalog SET activated_at = clock_timestamp()")
        .execute(&test.database.pool)
        .await
        .unwrap();
    assert_eq!(ask("gesit").await, Value::Null);
    assert_eq!(ask("cepat").await, 25);
    test.database.finish().await;
}

// ---------------------------------------------------------------- BR-03: operation, privacy and retention

#[tokio::test]
async fn ac24_ac25_rows_that_cannot_be_used_are_set_aside_with_a_reason_and_totals_balance() {
    let test = Test::new(false).await;
    test.source.edit(|row, at| {
        match row[0].as_str() {
            "900003" => row[at("recipe_name")] = String::new(),
            "900004" => {
                row[at("ingredients")] = "{not json".into();
                row[at("ingredients_new")] = "{not json".into();
            }
            "900005" => row[at("is_publish")] = "0".into(),
            _ => {}
        }
        true
    });
    test.publish_again().await;
    let status = test.ok("GET", "/review/v1/status", Value::Null).await;
    let run = &status["runs"][0];
    let total = |name: &str| run[name].as_i64().unwrap();
    assert_eq!(run["result"], "published");
    assert_eq!((total("rows_read"), total("set_aside"), total("left_out")), (1400, 2, 3), "{run}");
    assert_eq!(total("rows_read"), total("rows_loaded") + total("set_aside") + total("left_out"));
    assert_eq!(status["catalog"]["recipes"], total("rows_loaded"));
    let reasons: Vec<(i32, String)> = sqlx::query_as("SELECT recipe_id, reason FROM set_aside_row ORDER BY recipe_id")
        .fetch_all(&test.database.pool)
        .await
        .unwrap();
    assert_eq!(reasons.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [900003, 900004]);
    assert!(reasons.iter().all(|(_, reason)| !reason.is_empty()));
    for id in [900003, 900004, 900005] {
        assert_eq!(
            test.call(1, "GET", &format!("/v1/recipes/{id}"), Value::Null).await.0,
            StatusCode::NOT_FOUND,
            "{id}"
        );
    }
    test.database.finish().await;
}

#[tokio::test]
async fn ac12_f16_f19_outages_and_shortages_are_counted_without_any_user_text() {
    const SECRET: &str = "rahasia-keluarga";
    let test = Test::new(false).await;
    let short = json!({"days": 7, "ingredients": ["bebek"], "maxMinutes": 15, "wish": format!("hangat {SECRET}")});
    let plan = test.ok("POST", "/v1/plans", short).await;
    assert_eq!(plan["chosenBy"], "basic");
    let id = plan["id"].as_str().unwrap();
    test.ok("POST", "/v1/conversations", json!({"planId": id})).await;
    let said =
        test.ok("POST", &format!("/v1/conversations/{id}/messages"), json!({"text": format!("untuk {SECRET}")})).await;
    assert_eq!(said["aiAvailable"], false);
    test.ok("POST", "/v1/meals", json!({"planId": id})).await;

    let status = test.ok("GET", "/review/v1/status", Value::Null).await;
    let failed: BTreeMap<&str, i64> = status["ai"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["task"].as_str().unwrap(), row["failed"].as_i64().unwrap()))
        .collect();
    for task in ["menu", "action", "embedding"] {
        assert!(failed.get(task).is_some_and(|times| *times > 0), "AC12: the operator must see {task}: {status}");
    }
    for name in ["plans_started", "too_few_recipes", "plans_saved", "seconds_to_save"] {
        assert_eq!(status["measures"][name]["times"], 1, "F16 {name}: {status}");
    }
    let logs: String = sqlx::query_scalar(
        "SELECT concat((SELECT string_agg(a::text, '') FROM ai_call a), (SELECT string_agg(c::text, '') FROM ai_cache c),
                       (SELECT string_agg(m::text, '') FROM daily_measure m))",
    ).fetch_one(&test.database.pool).await.unwrap();
    assert!(!logs.contains(SECRET) && !status.to_string().contains(SECRET));
    test.database.finish().await;
}

/// The operator can follow every step in the logs, and nothing a user wrote is in them.
#[tokio::test]
async fn each_step_is_logged_without_any_user_text() {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    const SECRET: &str = "rahasia-keluarga";
    let lines = Lines::default();
    let writer = lines.clone();
    // Other tests of this file run at the same time and log here too, which only adds text to search.
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO);
    tracing::subscriber::set_global_default(subscriber.finish()).expect("only this test sets the logger");

    let test = Test::new(true).await;
    let plan = test.ok("POST", "/v1/plans", json!({"days": 1, "wish": format!("hangat {SECRET}")})).await;
    let id = plan["id"].as_str().unwrap();
    test.ok("POST", "/v1/conversations", json!({"planId": id})).await;
    test.ai.will_answer("make_plan", json!({"days": 1, "ingredients": ["ayam"]}));
    test.ok("POST", &format!("/v1/conversations/{id}/messages"), json!({"text": format!("ayam untuk {SECRET}")})).await;
    let meals = test.ok("POST", "/v1/meals", json!({"planId": id})).await;
    test.ok("POST", "/v1/grocery-lists", json!({"name": SECRET, "mealIds": meals["mealIds"]})).await;

    let logged = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    for step in [
        "event=\"http\"",
        "event=\"plan.made\"",
        "event=\"ai.call\"",
        "event=\"chat.answered\"",
        "event=\"meals.saved\"",
        "event=\"groceries.made\"",
        "route=\"/v1/plans\"",
        "request{id=",
    ] {
        assert!(logged.contains(step), "{step} is missing from the logs:\n{logged}");
    }
    assert!(!logged.contains(SECRET), "a user's words reached the logs:\n{logged}");
    test.database.finish().await;
}

#[tokio::test]
async fn personal_data_is_deleted_on_request_and_after_its_time() {
    let test = Test::new(false).await;
    let fill = async |user: u32| {
        let (_, plan) = test.call(user, "POST", "/v1/plans", json!({"days": 1})).await;
        test.call(user, "POST", "/v1/conversations", json!({"planId": plan["id"]})).await;
        let save = json!({"planId": plan["id"]});
        let (_, meals) = test.send(user, "POST", "/v1/meals", save, Some("a-request-key")).await;
        let list = json!({"name": "x", "mealIds": meals["mealIds"]});
        assert_eq!(test.call(user, "POST", "/v1/grocery-lists", list).await.0, StatusCode::OK);
    };
    fill(1).await;
    fill(2).await;
    let tables = ["proposal", "conversation", "planned_meal", "grocery_list", "grocery_item", "request_key"];
    let totals = async || {
        let mut totals = vec![];
        for table in tables {
            totals.push(count(&test, &format!("SELECT count(*) FROM {table}")).await);
        }
        totals
    };
    let both = totals().await;
    assert_eq!((both[0], both[1], both[2], both[3], both[5]), (2, 2, 6, 2, 2));
    assert_eq!(test.call(1, "DELETE", "/v1/me", Value::Null).await.0, StatusCode::NO_CONTENT);
    let one = totals().await;
    assert_eq!((one[0], one[1], one[2], one[3], one[5]), (1, 1, 3, 1, 1), "only the other user's data is left");

    // Chat and request keys go after 24 hours, drafts after 30 days. What the user saved stays.
    let age = async |table: &str, column: &str, age: &str| {
        sqlx::query(&format!("UPDATE {table} SET {column} = now() - interval '{age}'"))
            .execute(&test.database.pool)
            .await
            .unwrap();
        mealplan::api::upkeep::clean(&test.database.pool).await.unwrap();
        count(&test, &format!("SELECT count(*) FROM {table}")).await
    };
    for (table, column, kept, gone) in [
        ("conversation", "updated_at", "23 hours", "25 hours"),
        ("request_key", "created_at", "23 hours", "25 hours"),
        ("proposal", "updated_at", "29 days", "31 days"),
    ] {
        assert_eq!((age(table, column, kept).await, age(table, column, gone).await), (1, 0), "{table}");
    }
    let calls = count(&test, "SELECT count(*) FROM ai_call").await;
    assert!(calls > 0);
    assert_eq!(age("ai_call", "called_at", "10 days").await, calls);
    assert_eq!(age("ai_call", "called_at", "15 days").await, 0);
    assert_eq!(
        count(&test, "SELECT sum(calls) FROM daily_ai_usage WHERE day = (now() - interval '10 days')::date").await,
        calls,
        "daily totals stay"
    );
    let after = totals().await;
    assert_eq!((after[2], after[3], after[4]), (3, 1, one[4]));
    test.database.finish().await;
}

#[tokio::test]
async fn bv09_nobody_waits_for_an_ai_that_cannot_answer_in_time() {
    let test = Test::new(true).await;
    // The test client allows 2 seconds in total, so one slow model can serve only a few of eight users.
    *test.ai.thinks.lock().unwrap() = Duration::from_millis(900);
    let plan = async || {
        let started = Instant::now();
        let plan = test.ok("POST", "/v1/plans", json!({"days": 3})).await;
        let recipes: Vec<i64> = recipes(&plan).concat();
        assert_eq!(recipes.iter().collect::<BTreeSet<_>>().len(), 9, "every plan is complete: {plan}");
        (plan["chosenBy"] == "local-ai", started.elapsed())
    };
    let plans = futures_util::future::join_all((0..8).map(|_| plan())).await;
    let (with_ai, basic): (Vec<_>, Vec<_>) = plans.into_iter().partition(|(ai, _)| *ai);
    assert!(!with_ai.is_empty() && !basic.is_empty(), "{with_ai:?} {basic:?}");
    for (_, waited) in basic {
        assert!(waited < Duration::from_millis(800), "the basic method came only after {waited:?}");
    }
    assert!(count(&test, "SELECT count(*) FROM ai_call WHERE task = 'menu' AND result = 'timeout'").await > 0);
    assert!(plan().await.0, "the AI is used again once the rush is over");
    test.database.finish().await;
}

#[tokio::test]
async fn bv09_one_message_has_one_time_limit_for_all_its_ai_steps() {
    let test = Test::new(true).await;
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3})).await;
    test.ok("POST", "/v1/conversations", json!({"planId": plan["id"]})).await;
    *test.ai.thinks.lock().unwrap() = Duration::from_millis(1_400);
    test.ai.will_answer("make_plan", json!({"days": 1}));
    let started = Instant::now();
    let path = format!("/v1/conversations/{}/messages", plan["id"].as_str().unwrap());
    let said = test.ok("POST", &path, json!({"text": "buat rencana 1 hari"})).await;
    let waited = started.elapsed();
    assert!(waited < Duration::from_millis(2_500), "understanding and planning took {waited:?} together");
    assert_eq!((&said["changed"], &said["plan"]["chosenBy"]), (&json!(true), &json!("basic")), "{said}");
    assert_eq!(recipes(&said["plan"]).concat().len(), 3);
    test.database.finish().await;
}

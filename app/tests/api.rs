//! The acceptance criteria that users can see, through the real HTTP interface and database.
//! A stand-in answers as the AI service, so each test decides what "the model" says.

mod common;

use std::sync::Arc;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use common::service::{Test, day, recipes};
use serde_json::{Value, json};
use tower::ServiceExt;

#[tokio::test]
async fn plans_meet_every_criterion_for_one_three_and_seven_days() {
    let test = Test::new(true).await;
    for days in [1, 3, 7] {
        let body = json!({"days": days, "ingredients": ["fish", "ayam"], "maxMinutes": 45, "notSpicy": true});
        let plan = test.ok("POST", "/v1/plans", body.clone()).await;
        let ids = recipes(&plan).concat();
        assert_eq!(ids.len(), days * 3);
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), ids.len());
        assert_eq!(plan["chosenBy"], "local-ai");
        for id in &ids {
            let (minutes, spicy, concepts) = test.facts(*id).await;
            assert!(minutes.unwrap() <= 45 && !spicy);
            assert!(concepts.iter().any(|name| name == "ikan" || name == "ayam"), "{concepts:?}");
        }
        // The same request again gives a different selection.
        let mut again = recipes(&test.ok("POST", "/v1/plans", body).await).concat();
        let mut ids = ids;
        again.sort();
        ids.sort();
        assert_ne!(ids, again);
    }
    test.database.finish().await;
}

#[tokio::test]
async fn a_shortage_is_stated_with_changes_that_have_correct_counts() {
    let test = Test::new(true).await;
    let body = json!({"days": 7, "ingredients": ["bebek"], "maxMinutes": 15});
    let found = test.ok("POST", "/v1/plans/matches", body.clone()).await;
    let matches = found["matches"].as_u64().unwrap();
    assert!(matches < 21, "{found}");
    let plan = test.ok("POST", "/v1/plans", body.clone()).await;
    assert_eq!((plan["filled"].as_u64().unwrap(), plan["requested"].as_u64().unwrap()), (matches, 21));
    let mut tried = 0;
    for offer in found["alternatives"].as_array().unwrap() {
        let mut changed = body.clone();
        for (field, value) in offer["change"].as_object().unwrap() {
            match field.as_str() {
                "addIngredient" => changed["ingredients"].as_array_mut().unwrap().push(value.clone()),
                _ => changed[field.as_str()] = value.clone(),
            }
        }
        let after = test.ok("POST", "/v1/plans/matches", changed).await;
        assert_eq!(after["matches"].as_u64().unwrap(), matches + offer["adds"].as_u64().unwrap(), "{offer}");
        assert_eq!(after["canFill"] == after["requested"], offer["wouldFill"].as_bool().unwrap(), "{offer}");
        tried += 1;
    }
    assert!(tried >= 4);
    test.database.finish().await;
}

#[tokio::test]
async fn a_date_holds_five_different_recipes_even_when_requests_arrive_together() {
    let test = Arc::new(Test::new(false).await);
    let add = |recipe: i32, date| json!({"recipeId": recipe, "date": date});
    for recipe in [900001, 900003, 900004, 900005] {
        test.ok("POST", "/v1/meals", add(recipe, day(1))).await;
    }
    let (status, refused) = test.call(1, "POST", "/v1/meals", add(900001, day(1))).await;
    assert_eq!((status, &refused["error"]["code"]), (StatusCode::CONFLICT, &json!("ALREADY_PLANNED")));
    test.ok("POST", "/v1/meals", add(900001, day(2))).await;

    let together = [900006, 900007, 900008, 900009, 900010, 900011].map(|recipe| {
        let test = test.clone();
        tokio::spawn(
            async move { test.call(1, "POST", "/v1/meals", json!({"recipeId": recipe, "date": day(1)})).await },
        )
    });
    let mut accepted = 0;
    for task in together {
        let (status, answer) = task.await.unwrap();
        match status {
            StatusCode::OK => accepted += 1,
            _ => assert_eq!(answer["error"]["code"], "DATE_FULL"),
        }
    }
    assert_eq!(accepted, 1);

    // A plan for that date leaves the full day empty.
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3, "startDate": day(1)})).await;
    assert_eq!(recipes(&plan).iter().map(Vec::len).collect::<Vec<_>>(), [0, 3, 3]);
    let (status, _) = test.call(1, "POST", "/v1/meals", json!({"recipeId": 900001, "date": "2020-01-01"})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    Arc::into_inner(test).unwrap().database.finish().await;
}

#[tokio::test]
async fn saving_a_plan_keeps_a_planned_recipe_once_and_a_repeat_request_changes_nothing() {
    let test = Test::new(false).await;
    let plan = test.ok("POST", "/v1/plans", json!({"days": 1})).await;
    assert_eq!(plan["chosenBy"], "basic");
    let first = recipes(&plan)[0][0];
    test.ok("POST", "/v1/meals", json!({"recipeId": first, "date": day(0)})).await;
    let save = json!({"planId": plan["id"], "days": [1]});
    let (_, one) = test.send(1, "POST", "/v1/meals", save.clone(), Some("save-the-plan")).await;
    let (_, two) = test.send(1, "POST", "/v1/meals", save, Some("save-the-plan")).await;
    assert_eq!((one["mealIds"].as_array().unwrap().len(), &one), (3, &two));
    let path = format!("/v1/meals?from={0}&to={0}", day(0));
    assert_eq!(test.ok("GET", &path, Value::Null).await["meals"].as_array().unwrap().len(), 3);

    // Nobody else can see or change any of it.
    assert_eq!(test.call(2, "GET", &path, Value::Null).await.1["meals"], json!([]));
    for (method, path, body) in [
        ("GET", format!("/v1/plans/{}", plan["id"].as_str().unwrap()), Value::Null),
        ("DELETE", format!("/v1/meals/{}", one["mealIds"][0].as_str().unwrap()), Value::Null),
        ("POST", "/v1/meals".into(), json!({"planId": plan["id"]})),
    ] {
        assert_eq!(test.call(2, method, &path, body).await.0, StatusCode::NOT_FOUND, "{method} {path}");
    }
    assert_eq!(test.call(99, "GET", &path, Value::Null).await.0, StatusCode::UNAUTHORIZED);
    test.database.finish().await;
}

#[tokio::test]
async fn the_example_conversation_works() {
    let test = Test::new(true).await;
    let id = test.ok("POST", "/v1/conversations", json!({})).await["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/conversations/{id}/messages");
    let say = |text: &str| json!({"text": text});

    // "Quick" is an approved everyday word, so the rules set the limit themselves.
    test.ai.will_answer("make_plan", json!({"days": 3, "ingredients": ["ayam"]}));
    let made = test.ok("POST", &path, say("3 hari, masakan cepat dengan ayam")).await;
    let before = recipes(&made["plan"]);
    assert_eq!(before.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 3]);
    assert_eq!(made["plan"]["criteria"]["maxMinutes"], 25);

    // Day 2 has three meals, so the system asks.
    test.ai.will_answer("swap_meal", json!({"day": 2, "ingredients": ["ikan"]}));
    let asked = test.ok("POST", &path, say("ganti hari ke-2 jadi ikan")).await;
    assert_eq!(asked["changed"], false);
    assert!(asked["reply"].as_str().unwrap().starts_with("Masakan mana di hari ke-2? 1. "));
    test.ai.will_answer("swap_meal", json!({"day": 2, "place": 1, "ingredients": ["ikan"]}));
    let swapped = test.ok("POST", &path, say("yang pertama")).await;
    let after = recipes(&swapped["plan"]);
    let differences: Vec<(usize, usize)> =
        (0..3).flat_map(|d| (0..3).map(move |p| (d, p))).filter(|(d, p)| before[*d][*p] != after[*d][*p]).collect();
    assert_eq!(differences, [(1, 0)]);
    let (minutes, _, concepts) = test.facts(after[1][0]).await;
    assert!(minutes.unwrap() <= 25 && concepts.contains(&"ikan".into()), "other criteria stay");

    // "That one" is the meal changed last.
    test.ai.will_answer("adjust_meal", json!({"spicy": false}));
    let milder = test.ok("POST", &path, say("yang itu jangan terlalu pedas")).await;
    if milder["changed"] == true {
        let now = recipes(&milder["plan"]);
        let (minutes, spicy, concepts) = test.facts(now[1][0]).await;
        assert!(now[1][0] != after[1][0] && !spicy && minutes.unwrap() <= 25);
        assert!(concepts.contains(&"ikan".into()) && !concepts.contains(&"cabai".into()));
        test.ok("POST", &format!("/v1/conversations/{id}/undo"), json!({})).await;
    } else {
        assert!(milder["reply"].as_str().unwrap().starts_with("Tidak ada resep lain"));
    }
    let undone = test.ok("POST", &format!("/v1/conversations/{id}/undo"), json!({})).await;
    assert_eq!(recipes(&undone["plan"]), before);

    // Saving needs a confirmation, and nothing is saved by the message itself.
    test.ai.will_answer("save_plan", json!({}));
    let save = test.ok("POST", &path, say("simpan")).await;
    assert_eq!(save["confirm"]["action"], "save_plan");
    let saved: i64 =
        sqlx::query_scalar("SELECT count(*) FROM planned_meal").fetch_one(&test.database.pool).await.unwrap();
    assert_eq!(saved, 0);

    test.ai.will_answer("decline", json!({"reason": "medical"}));
    let medical = test.ok("POST", &path, say("ini aman untuk penderita diabetes?")).await;
    assert!(medical["reply"].as_str().unwrap().contains("dokter"));
    test.ai.will_answer("make_plan", json!({"ingredients": ["unicorn"]}));
    let unknown = test.ok("POST", &path, say("masak unicorn")).await;
    assert_eq!((&unknown["changed"], unknown["reply"].as_str().unwrap().contains("unicorn")), (&json!(false), true));

    // Only the last six messages are kept, and no user identity is sent.
    let kept: i32 = sqlx::query_scalar("SELECT jsonb_array_length(messages) FROM conversation")
        .fetch_one(&test.database.pool)
        .await
        .unwrap();
    assert_eq!(kept, 6);
    assert!(!json!(*test.ai.asked.lock().unwrap()).to_string().contains("owner"));
    test.database.finish().await;
}

#[tokio::test]
async fn approved_words_in_the_message_decide_before_the_model() {
    let test = Test::new(true).await;
    let id = test.ok("POST", "/v1/conversations", json!({})).await["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/conversations/{id}/messages");
    for (message, model_says, foods, nutrition, not_spicy) in [
        ("3 hari pakai udang dan telur", json!({}), json!(["udang", "telur"]), json!(null), json!(null)),
        ("plan with beef and no chilli", json!({"ingredients": ["bebek"]}), json!(["beef"]), json!(null), json!(false)),
        ("yang banyak seratnya", json!({"ingredients": ["serat"]}), json!([]), json!("high-fiber"), json!(null)),
        ("daging sapi tanpa udang", json!({}), json!(["daging sapi"]), json!(null), json!(null)),
        ("masakan naga", json!({"ingredients": ["naga"]}), json!(["naga"]), json!(null), json!(null)),
    ] {
        test.ai.will_answer("make_plan", model_says);
        let understood = &test.ok("POST", &path, json!({"text": message})).await["understood"];
        assert_eq!(understood["ingredients"], foods, "{message}");
        assert_eq!(understood["nutrition"], nutrition, "{message}");
        assert_eq!(understood["spicy"], not_spicy, "{message}");
    }
    test.ai.will_answer("swap_meal", json!({"day": 1, "place": 1, "ingredients": ["ayam"]}));
    let swap = test.ok("POST", &path, json!({"text": "ganti opor ayam jadi ikan"})).await;
    assert_eq!(swap["understood"]["ingredients"], json!(["ikan"]), "the old meal is not a wish");
}

#[tokio::test]
async fn a_model_that_breaks_the_rules_changes_nothing_for_the_user() {
    let test = Test::new(true).await;
    *test.ai.menu.lock().unwrap() = Some(json!({"days": [[1, 1, 40], [1], [39, 38, 37]]}));
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3, "ingredients": ["salmon"], "maxMinutes": 45})).await;
    let ids = recipes(&plan).concat();
    assert_eq!(ids.len(), 9);
    for id in &ids {
        let (minutes, _, concepts) = test.facts(*id).await;
        assert!(minutes.unwrap() <= 45 && concepts.contains(&"salmon".into()));
    }
    let results: Vec<String> = sqlx::query_scalar("SELECT result FROM ai_call WHERE task = 'menu'")
        .fetch_all(&test.database.pool)
        .await
        .unwrap();
    assert_eq!(results, ["corrected"]);
    // The model saw cards only, and at most twice as many as needed.
    let asked = test.ai.asked.lock().unwrap().last().unwrap().clone();
    assert!(asked["recipes"].as_array().unwrap().len() <= 18);

    // An answer in the wrong form counts as no answer.
    *test.ai.menu.lock().unwrap() = Some(json!({"sql": "DROP TABLE recipe"}));
    assert_eq!(test.ok("POST", "/v1/plans", json!({"days": 1})).await["chosenBy"], "basic");
    test.database.finish().await;
}

#[tokio::test]
async fn a_wish_orders_the_matching_recipes_and_never_adds_one() {
    let test = Test::new(true).await;
    let body =
        json!({"days": 1, "ingredients": ["ayam"], "maxMinutes": 45, "wish": "sesuatu yang hangat untuk hari hujan"});
    let plan = test.ok("POST", "/v1/plans", body.clone()).await;
    assert_eq!(plan["wishMet"], true);
    for id in recipes(&plan).concat() {
        let (minutes, _, concepts) = test.facts(id).await;
        assert!(minutes.unwrap() <= 45 && concepts.contains(&"ayam".into()));
        let description: String = sqlx::query_scalar(
            "SELECT description FROM live_recipe JOIN recipe_detail USING (content_hash) WHERE recipe_id = $1",
        )
        .bind(id as i32)
        .fetch_one(&test.database.pool)
        .await
        .unwrap();
        assert!(description.contains("hangat"), "{description}");
    }
    test.ok("POST", "/v1/plans", body).await;
    let cached: i64 = sqlx::query_scalar("SELECT count(*) FROM ai_call WHERE result = 'cached'")
        .fetch_one(&test.database.pool)
        .await
        .unwrap();
    assert_eq!(cached, 1, "the same wish is not computed twice");
    test.database.finish().await;
}

#[tokio::test]
async fn synonyms_and_groups_give_the_same_recipes() {
    let test = Test::new(false).await;
    let mut counts = Vec::new();
    for names in [["cabe"], ["cabai"], ["ikan"], ["fish"]] {
        let found = test.ok("POST", "/v1/plans/matches", json!({"days": 1, "ingredients": names})).await;
        counts.push(found["matches"].as_u64().unwrap());
    }
    assert_eq!((counts[0], counts[2]), (counts[1], counts[3]));
    let found =
        test.ok("POST", "/v1/plans/matches", json!({"days": 1, "ingredients": ["salmon", "tuna", "ikan nila"]})).await;
    assert_eq!(found["matches"].as_u64().unwrap(), counts[2]);

    // An unapproved name has no effect.
    let added = sqlx::query(
        "INSERT INTO concept_name SELECT 'protein laut', concept_id, 'ai', NULL FROM concept
         WHERE kind = 'group' AND name = 'ikan'",
    )
    .execute(&test.database.pool)
    .await
    .unwrap();
    assert_eq!(added.rows_affected(), 1, "without this row the check below would prove nothing");
    sqlx::query("UPDATE active_catalog SET activated_at = clock_timestamp()")
        .execute(&test.database.pool)
        .await
        .unwrap();
    let (_, refused) =
        test.call(1, "POST", "/v1/plans/matches", json!({"days": 1, "ingredients": ["protein laut"]})).await;
    assert_eq!(refused["error"]["code"], "UNKNOWN_CHOICE");
    test.database.finish().await;
}

#[tokio::test]
async fn a_withdrawn_recipe_is_not_offered_and_a_planned_one_is_marked() {
    let test = Test::new(false).await;
    test.ok("POST", "/v1/meals", json!({"recipeId": 900001, "date": day(1)})).await;
    test.source.edit(|row, _| row[0] != "900001");
    test.publish_again().await;
    let meals = test.ok("GET", &format!("/v1/meals?from={0}&to={0}", day(1)), Value::Null).await;
    assert_eq!(meals["meals"][0]["available"], false);
    assert!(!meals["meals"][0]["name"].as_str().unwrap().is_empty());
    let (_, refused) = test.call(1, "POST", "/v1/meals", json!({"recipeId": 900001, "date": day(2)})).await;
    assert_eq!(refused["error"]["code"], "RECIPE_UNAVAILABLE");
    let (_, refused) = test.call(1, "POST", "/v1/grocery-lists", json!({"name": "x", "dates": [day(1)]})).await;
    assert_eq!(refused["error"]["code"], "RECIPE_UNAVAILABLE");
    test.database.finish().await;
}

#[tokio::test]
async fn a_grocery_list_scales_traces_every_line_and_follows_the_plan_on_request() {
    let test = Test::new(false).await;
    for recipe in [900001, 900003, 900004] {
        test.ok("POST", "/v1/meals", json!({"recipeId": recipe, "date": day(1), "servings": 4})).await;
    }
    let list = test
        .ok("POST", "/v1/grocery-lists", json!({"name": "Minggu ini", "dates": [day(1)], "targetServings": 8}))
        .await;
    let path = format!("/v1/grocery-lists/{}", list["id"].as_str().unwrap());

    // Every source line is in an item or recorded as excluded.
    let lines: i64 = sqlx::query_scalar("SELECT count(*) FROM live_recipe JOIN recipe_line USING (content_hash) WHERE recipe_id IN (900001, 900003, 900004)")
        .fetch_one(&test.database.pool).await.unwrap();
    let items = list["items"].as_array().unwrap();
    let shown: usize = items.iter().map(|item| item["sources"].as_array().unwrap().len()).sum();
    assert_eq!(shown + list["excluded"].as_array().unwrap().len(), usize::try_from(lines).unwrap());
    assert!(
        items.iter().any(|item| item["name"].as_str().unwrap().ends_with("secukupnya") && item["amounts"] == json!([]))
    );
    assert!(items.iter().all(|item| item["name"] != "Bumbu:"));

    let measured = items.iter().find(|item| !item["amounts"].as_array().unwrap().is_empty()).unwrap();
    let item = format!("{path}/items/{}", measured["id"]);
    test.ok("PATCH", &item, json!({"status": "owned", "note": "di kulkas"})).await;
    let text = test.ok("GET", &format!("{path}/text"), Value::Null).await;
    assert!(text.as_str().unwrap().starts_with("Minggu ini\n"));
    assert_eq!(test.call(2, "PATCH", &item, json!({"status": "needed"})).await.0, StatusCode::NOT_FOUND);

    // The plan changes: the list stays the same until the user updates it.
    test.ok("POST", "/v1/meals", json!({"recipeId": 900005, "date": day(1)})).await;
    let stale = test.ok("GET", &path, Value::Null).await;
    assert_eq!((&stale["planChanged"], stale["items"].as_array().unwrap().len()), (&json!(true), items.len()));
    let fresh = test.ok("POST", &format!("{path}/refresh"), json!({})).await;
    assert_eq!((fresh["planChanged"].as_bool(), fresh["recipes"].as_array().unwrap().len()), (Some(false), 4));
    let same = fresh["items"].as_array().unwrap().iter().find(|item| item["key"] == measured["key"]).unwrap();
    assert_eq!(same["note"], "di kulkas");
    let unchanged = same["amounts"] == measured["amounts"];
    assert_eq!((same["status"] == "owned", same["changed"] == false), (unchanged, unchanged));
    test.database.finish().await;
}

#[tokio::test]
async fn every_ready_recipe_accounts_for_every_line_at_one_four_and_ten_servings() {
    let test = Test::new(false).await;
    let ids: Vec<i32> = sqlx::query_scalar("SELECT recipe_id FROM live_recipe WHERE ready")
        .fetch_all(&test.database.pool)
        .await
        .unwrap();
    for servings in [1, 4, 10] {
        for ids in ids.chunks(50) {
            let list = test
                .ok("POST", "/v1/grocery-lists", json!({"name": "x", "recipeIds": ids, "targetServings": servings}))
                .await;
            let lines: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM live_recipe JOIN recipe_line USING (content_hash) WHERE recipe_id = ANY($1)",
            )
            .bind(ids)
            .fetch_one(&test.database.pool)
            .await
            .unwrap();
            let shown: usize =
                list["items"].as_array().unwrap().iter().map(|item| item["sources"].as_array().unwrap().len()).sum();
            assert_eq!(shown + list["excluded"].as_array().unwrap().len(), usize::try_from(lines).unwrap());
        }
    }
    test.database.finish().await;
}

#[tokio::test]
async fn the_local_ai_maps_unknown_recipe_lines_ahead_or_when_a_list_is_made() {
    let test = Test::new(true).await;
    let lines = |lines: &[&str]| {
        let contents: Vec<Value> = lines.iter().map(|line| json!({"v_page_element_ingredient_item": line})).collect();
        json!({"1": {"section": "Bahan", "contents": contents}}).to_string()
    };
    let asked = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM ai_call WHERE task = 'ingredient' AND result = 'ok'")
            .fetch_one(&test.database.pool)
            .await
            .unwrap()
    };
    let first = lines(&["200 g ayam negeri", "350 g daging sapi, iris tipis"]);
    test.source.edit(|row, at| {
        if row[0] == "900001" {
            row[at("ingredients_new")] = first.clone();
        }
        true
    });
    // Published while the model was away: the list asks about the new line itself.
    test.database.pipeline(&test.source.0).run(false).await.unwrap();
    assert_eq!(asked().await, 0);
    let list = json!({"name": "x", "recipeIds": [900001], "targetServings": 8});
    let made = test.ok("POST", "/v1/grocery-lists", list.clone()).await;
    assert_eq!(asked().await, 2, "the known line is read too");
    let items = made["items"].as_array().unwrap();
    let chicken = items.iter().find(|item| item["sources"][0]["original"] == "200 g ayam negeri").unwrap();
    // The AI named the ingredient; the rules read and scaled the amount from the line.
    assert_eq!(
        (&chicken["name"], &chicken["amounts"][0]["display"], &chicken["aiMatched"], &chicken["checkRecipe"]),
        (&json!("ayam"), &json!("400 g"), &json!(true), &json!(false))
    );
    let approved = items.iter().find(|item| item["sources"][0]["original"] == "350 g daging sapi, iris tipis").unwrap();
    // The AI read the known line as the rules did, so nothing asks the user to check it.
    assert_eq!((&approved["aiMatched"], &approved["aiDisagrees"]), (&json!(false), &json!(false)));
    // The reviewer sees the same suggestion, and a second list asks the model nothing new.
    let suggested: Option<String> = sqlx::query_scalar(
        "SELECT decided_by FROM line_decision WHERE line_text = 'ayam negeri' AND current AND concept_id IS NOT NULL",
    )
    .fetch_optional(&test.database.pool)
    .await
    .unwrap();
    assert_eq!(suggested.as_deref(), Some("ai:stand-in"));
    let again = test.ok("POST", "/v1/grocery-lists", list).await;
    assert_eq!((again["items"] == made["items"], asked().await), (true, 2));

    // Published while the model answers: the pipeline asks, and the list finds the answer waiting.
    let second = lines(&["300 g dada ayam negeri"]);
    test.source.edit(|row, at| {
        if row[0] == "900003" {
            row[at("ingredients_new")] = second.clone();
        }
        true
    });
    test.publish_again().await;
    assert_eq!(asked().await, 3);
    let list =
        test.ok("POST", "/v1/grocery-lists", json!({"name": "y", "recipeIds": [900003], "targetServings": 4})).await;
    assert_eq!((&list["items"][0]["aiMatched"], asked().await), (&json!(true), 3));
    test.database.finish().await;
}

#[tokio::test]
async fn a_reviewer_settles_unknown_wording() {
    let test = Test::new(false).await;
    let unknown = r#"{"1":{"section":"Bahan","contents":[{"v_page_element_ingredient_item":"200 g ayam negeri"},{"v_page_element_ingredient_item":"Simpan di kulkas"}]}}"#;
    test.source.edit(|row, at| {
        if row[0] == "900001" {
            row[at("ingredients_new")] = unknown.into();
        }
        true
    });
    test.publish_again().await;
    let waiting = test.ok("GET", "/review/v1/lines", Value::Null).await;
    let texts: Vec<&str> =
        waiting["lines"].as_array().unwrap().iter().map(|line| line["lineText"].as_str().unwrap()).collect();
    assert_eq!(texts, ["ayam negeri", "simpan di kulkas"]);
    let list = json!({"name": "x", "recipeIds": [900001], "targetServings": 4});
    let before = test.ok("POST", "/v1/grocery-lists", list.clone()).await;
    assert!(before["items"].as_array().unwrap().iter().all(|item| item["checkRecipe"] == true));

    let found = test.ok("GET", "/review/v1/ingredients?q=ayam", Value::Null).await;
    let chicken =
        found["ingredients"].as_array().unwrap().iter().find(|item| item["name"] == "ayam").unwrap()["conceptId"]
            .clone();
    test.ok(
        "POST",
        "/review/v1/decisions",
        json!({"lineText": "ayam negeri", "decision": "isIngredient", "conceptId": chicken}),
    )
    .await;
    test.ok("POST", "/review/v1/decisions", json!({"lineText": "simpan di kulkas", "decision": "notIngredient"})).await;
    test.publish_again().await;
    let after = test.ok("POST", "/v1/grocery-lists", list).await;
    assert_eq!((&after["items"][0]["name"], after["excluded"].as_array().unwrap().len()), (&json!("ayam"), 1));
    let status = test.ok("GET", "/review/v1/status", Value::Null).await;
    assert_eq!((&status["linesWaiting"], &status["catalog"]["version"]), (&json!(0), &json!(3)));
    // Review is not reachable from the users' address.
    let request = Request::builder().uri("/review/v1/lines").body(Body::empty()).unwrap();
    assert_eq!(test.public.clone().oneshot(request).await.unwrap().status(), StatusCode::NOT_FOUND);
    test.database.finish().await;
}

#[tokio::test]
async fn chat_explains_itself_when_the_ai_is_away_and_buttons_still_work() {
    let test = Test::new(false).await;
    let plan = test.ok("POST", "/v1/plans", json!({"days": 3, "ingredients": ["ayam"]})).await;
    let id = plan["id"].as_str().unwrap();
    test.ok("POST", "/v1/conversations", json!({"planId": id})).await;
    let answer = test.ok("POST", &format!("/v1/conversations/{id}/messages"), json!({"text": "halo"})).await;
    assert_eq!(answer["aiAvailable"], false);
    let swap =
        test.ok("POST", &format!("/v1/plans/{id}/changes"), json!({"action": "swap_meal", "day": 1, "place": 2})).await;
    assert_eq!(swap["changed"], true);
    assert_ne!(recipes(&swap["plan"])[0][1], recipes(&plan)[0][1]);
    let removed = test
        .ok("POST", &format!("/v1/plans/{id}/changes"), json!({"action": "remove_meal", "day": 3, "place": 1}))
        .await;
    assert_eq!(recipes(&removed["plan"])[2].len(), 2);
    let moved = test
        .ok(
            "POST",
            &format!("/v1/plans/{id}/changes"),
            json!({"action": "move_meal", "day": 1, "place": 1, "toDay": 3}),
        )
        .await;
    assert_eq!(recipes(&moved["plan"]).iter().map(Vec::len).collect::<Vec<_>>(), [2, 3, 3]);
    test.database.finish().await;
}

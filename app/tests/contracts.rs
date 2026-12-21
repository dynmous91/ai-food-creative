//! Rust and Python read the same contracts. The Python tests use the same examples.

mod common;

use common::project;
use mealplan::{pipeline::suggest, planner::changes::Action};
use serde_json::{Value, json};

fn read(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(project().join("contracts/ai").join(name)).unwrap()).unwrap()
}

fn check(name: &str, accepts: impl Fn(Value) -> bool) {
    let schema = jsonschema::validator_for(&read(&format!("{name}.json"))).unwrap();
    let examples = read(&format!("examples/{name}.json"));
    for example in examples["valid"].as_array().unwrap() {
        assert!(schema.is_valid(example) && accepts(example.clone()), "{example}");
    }
    for example in examples["invalid"].as_array().unwrap() {
        assert!(!schema.is_valid(example), "{example}");
    }
}

#[test]
fn answers_have_one_form_in_both_languages() {
    check("actions.answer", |example| serde_json::from_value::<Action>(example).is_ok());
    check("ingredients.answer", |example| serde_json::from_value::<suggest::Answer>(example).is_ok());
    check("menus.answer", |_| true);
}

#[test]
fn ingredient_requests_follow_the_contract() {
    let request = suggest::Request {
        line: "200 g ayam negeri".into(),
        recipe: "Sup".into(),
        candidates: vec![suggest::Candidate { id: "c1".into(), name: "ayam".into() }],
    };
    let schema = jsonschema::validator_for(&read("ingredients.request.json")).unwrap();
    assert!(schema.is_valid(&json!(request)));
}

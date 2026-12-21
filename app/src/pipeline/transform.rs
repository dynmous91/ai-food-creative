//! Cleans and reads the source text. The same input, rules and decisions always give the same result.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::SourceRecipe;
use crate::rules::{
    lines::{Decision, Line, LineKind, LineReader},
    words::{Words, normalize},
};

const CARD_LENGTH: usize = 120;
const SHORTEST_MINUTES: i32 = 5;

/// Database numbers for approved names.
#[derive(Debug, Default)]
pub struct Concepts {
    pub groups: HashMap<String, i16>,
    pub ingredients: HashMap<String, i16>,
    pub products: HashMap<String, i16>,
    pub categories: HashMap<String, i16>,
    /// Ingredient number to its name and group.
    pub details: HashMap<i16, (String, String)>,
}

#[derive(Debug)]
pub struct Recipe {
    pub id: i32,
    pub name: String,
    pub minutes: Option<i16>,
    pub servings: Option<i16>,
    pub ready: bool,
    pub spicy: bool,
    pub main: Option<i16>,
    pub concepts: Vec<i16>,
    pub card: String,
    pub description: String,
    pub steps: Value,
    pub image: Option<String>,
    pub lines: Vec<Line>,
    pub content_hash: [u8; 16],
    pub text_hash: [u8; 16],
}

#[derive(Debug, Default)]
pub struct Transformed {
    pub recipes: Vec<Recipe>,
    pub set_aside: Vec<(i32, &'static str)>,
    pub not_official: usize,
    /// Counts for the run report.
    pub quality: BTreeMap<&'static str, usize>,
}

pub fn transform(
    source: &[SourceRecipe],
    words: &Words,
    concepts: &Concepts,
    decisions: &HashMap<String, Decision>,
) -> Transformed {
    let reader = LineReader { words, ingredients: &concepts.ingredients, products: &concepts.products, decisions };
    let mut result = Transformed::default();
    for recipe in source {
        if !recipe.eligible {
            result.not_official += 1;
        } else if recipe.name.is_empty() {
            result.set_aside.push((recipe.id, "the recipe has no name"));
        } else if let Some((texts, differs)) = ingredient_texts(recipe) {
            let recipe = build(recipe, &texts, words, concepts, &reader);
            let mut count = |name, amount| *result.quality.entry(name).or_default() += amount;
            count("ingredient_versions_differ", usize::from(differs));
            count("incomplete", usize::from(!recipe.ready));
            count("unknown_time", usize::from(recipe.minutes.is_none()));
            count("lines", recipe.lines.len());
            count("lines_unresolved", recipe.lines.iter().filter(|l| l.kind == LineKind::Unresolved).count());
            result.recipes.push(recipe);
        } else {
            result.set_aside.push((recipe.id, "the ingredient text cannot be read"));
        }
    }
    result
}

fn build(source: &SourceRecipe, texts: &[String], words: &Words, concepts: &Concepts, reader: &LineReader) -> Recipe {
    let mapped: Vec<(i16, &str)> = source
        .mapped
        .iter()
        .filter_map(|name| concepts.ingredients.get_key_value(&normalize(name)).map(|(name, id)| (*id, name.as_str())))
        .collect();
    let lines: Vec<Line> = texts.iter().map(|text| reader.read(text, &mapped)).collect();

    let group_of = |id: i16| concepts.details.get(&id).and_then(|(_, group)| words.groups.get_key_value(group));
    let mut all = BTreeSet::new();
    let (mut main, mut spicy) = (None, false);
    for id in lines.iter().filter_map(|line| line.concept) {
        all.insert(id);
        if let Some((name, group)) = group_of(id) {
            all.extend(concepts.groups.get(name));
            spicy |= group.spicy;
            if group.main && main.is_none() {
                main = Some(id);
            }
        }
    }
    all.extend(source.products.iter().filter_map(|name| concepts.products.get(&normalize(name))));
    let mut categories: Vec<&str> = source.categories.iter().map(String::as_str).collect();
    categories.sort_unstable();
    all.extend(categories.iter().filter_map(|name| concepts.categories.get(&normalize(name))));
    spicy |= categories.iter().any(|name| words.spicy_categories.contains(&normalize(name)));

    let name = plain_text(&source.name);
    let description = plain_text(&source.description);
    let minutes = (source.minutes >= SHORTEST_MINUTES).then(|| i16::try_from(source.minutes).ok()).flatten();
    let servings = (source.servings > 0).then(|| i16::try_from(source.servings).ok()).flatten();
    let main_name = main.and_then(|id| concepts.details.get(&id)).map_or("", |(name, _)| name.as_str());
    let categories = categories.join("|");
    let shown_minutes = minutes.map_or_else(|| "?".into(), |m| m.to_string());
    let card: String =
        format!("{name}; {main_name}; {categories}; {shown_minutes} min").chars().take(CARD_LENGTH).collect();
    let steps = steps(&source.steps);
    let image = source.image.starts_with("https://").then(|| source.image.clone());
    let ready = servings.is_some() && lines.iter().any(|line| line.kind != LineKind::Heading);

    let text_hash = hash(&[&name, &description, &categories, main_name]);
    let content_hash = hash(&[
        &card,
        &name,
        &description,
        &steps.to_string(),
        image.as_deref().unwrap_or_default(),
        &format!("{minutes:?}{servings:?}{ready}{spicy}{main:?}{all:?}"),
        &format!("{lines:?}"),
    ]);
    Recipe {
        id: source.id,
        name,
        minutes,
        servings,
        ready,
        spicy,
        main,
        concepts: all.into_iter().collect(),
        card,
        description,
        steps,
        image,
        lines,
        content_hash,
        text_hash,
    }
}

fn hash(parts: &[&str]) -> [u8; 16] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    let mut short = [0; 16];
    short.copy_from_slice(&hash.finalize()[..16]);
    short
}

/// The newer ingredient field, or the older one if it is empty, and whether their numbers differ.
/// Nothing at all means an incomplete recipe. Text that is not valid means `None`.
fn ingredient_texts(recipe: &SourceRecipe) -> Option<(Vec<String>, bool)> {
    let newer = texts(&recipe.ingredients)?;
    let older = texts(&recipe.ingredients_old);
    let numbers = |lines: &[String]| {
        let mut found: Vec<String> = lines
            .iter()
            .flat_map(|line| line.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).map(str::to_owned))
            .collect();
        found.sort();
        found
    };
    if newer.is_empty() {
        return Some((older?, false));
    }
    let differs = older.is_some_and(|older| !older.is_empty() && numbers(&older) != numbers(&newer));
    Some((newer, differs))
}

fn texts(field: &str) -> Option<Vec<String>> {
    if matches!(field.trim(), "" | "null" | "NULL") {
        return Some(Vec::new());
    }
    let mut found = Vec::new();
    collect(&serde_json::from_str(field).ok()?, &mut found);
    Some(found.iter().map(|text| plain_text(text)).filter(|text| !text.is_empty()).collect())
}

/// The export holds lists of text, and sections of objects with a text inside.
fn collect(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => found.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
        Value::Object(fields) => {
            if let Some(Value::String(text)) = fields.get("v_page_element_ingredient_item") {
                found.push(text.clone());
            } else if let Some(contents) = fields.get("contents") {
                collect(contents, found);
            } else {
                in_order(fields).into_iter().filter(|item| !item.is_string()).for_each(|item| collect(item, found));
            }
        }
        _ => {}
    }
}

/// Objects with numbered keys are lists: "2" comes before "10".
fn in_order(fields: &serde_json::Map<String, Value>) -> Vec<&Value> {
    let mut items: Vec<_> = fields.iter().collect();
    items.sort_by_key(|(key, _)| key.parse::<u32>().unwrap_or(u32::MAX));
    items.into_iter().map(|(_, value)| value).collect()
}

fn steps(field: &str) -> Value {
    let Ok(value) = serde_json::from_str::<Value>(field) else { return json!([]) };
    let items = match &value {
        Value::Array(items) => items.iter().collect(),
        Value::Object(fields) => in_order(fields),
        _ => Vec::new(),
    };
    let text = |item: &Value| {
        item.as_str().or_else(|| item["step"].as_str()).or_else(|| item["text"].as_str()).map(plain_text)
    };
    items.into_iter().filter_map(text).filter(|text| !text.is_empty()).collect()
}

/// Removes markup. The result is only ever shown as text.
pub fn plain_text(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut rest = html;
    while let Some((before, after)) = rest.split_once('<') {
        text.push_str(before);
        if after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            text.push(' ');
            rest = after.split_once('>').map_or("", |(_, after)| after);
        } else {
            text.push('<');
            rest = after;
        }
    }
    text.push_str(rest);
    for (code, character) in [
        ("&nbsp;", " "),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&frac12;", "½"),
        ("&amp;", "&"),
    ] {
        text = text.replace(code, character);
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_removed_and_text_is_kept() {
        assert_eq!(plain_text("<p>Sup&nbsp;ayam</p><script>x</script> 1 < 2"), "Sup ayam x 1 < 2");
    }

    #[test]
    fn every_known_ingredient_format_is_read() {
        let item = |text: &str| json!({"v_page_element_ingredient_item": text});
        let numbered: serde_json::Map<_, _> = (1..=11).map(|n| (n.to_string(), item(&format!("line {n}")))).collect();
        assert_eq!(texts(&json!(["a", "b"]).to_string()).unwrap(), ["a", "b"]);
        assert_eq!(texts(&json!({"1": {"section": "Bahan", "contents": [item("a")]}}).to_string()).unwrap(), ["a"]);
        let lines = texts(&json!({"1": {"section": "Bahan", "contents": numbered}}).to_string()).unwrap();
        assert_eq!((lines[1].as_str(), lines[10].as_str()), ("line 2", "line 11"));
        assert_eq!(texts(""), Some(vec![]));
        assert_eq!(texts("{broken"), None);
    }
}

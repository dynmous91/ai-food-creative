//! Asks the local AI which approved ingredient a recipe line names. The AI reads every ingredient line, also
//! those the rules know: for an unknown line its answer names the ingredient, shown as not checked and
//! offered to a reviewer; for a known line the rules decide, and a different answer asks the user to check.
//! The pipeline asks ahead, so grocery lists find the answers waiting; a list asks only about new lines.
//! Both use [`name_line`], so one line gets one answer, cached by the model that gave it.

use std::time::Instant;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::{
    ai::{Ai, Task},
    rules::{amount, spelling::nearest, words::normalize},
};

const CANDIDATES: usize = 12;
/// Changing how a line is asked about means changing this, so earlier answers are not reused.
const PROMPT_VERSION: &str = "ingredient-line-1";

#[derive(Serialize)]
pub struct Request {
    pub line: String,
    pub recipe: String,
    pub candidates: Vec<Candidate>,
}

#[derive(Serialize)]
pub struct Candidate {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub r#type: LineType,
    pub candidate: String,
    pub amount: Option<String>,
    pub unit: Option<String>,
    #[serde(rename = "preparation")]
    pub _preparation: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LineType {
    Measured,
    Unspecified,
    Alternative,
    Heading,
    Tip,
}

/// Which lines to ask about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// Lines the rules do not know. Few, and needed before a list can show them.
    Unknown,
    /// Every ingredient line. The first time this takes 1 to 2 seconds a wording with the 4B model.
    All,
}

/// Why a line has no answer yet.
#[derive(Debug, PartialEq, Eq)]
pub enum NoAnswer {
    /// The model did not answer in time, or at all. Asking about the next line will not help.
    Unavailable,
    /// The answer broke a rule. It is not kept, so the line is asked about again next time.
    Refused,
}

/// Approved ingredient names, sorted, so the pipeline and the service offer the model the same candidates.
pub async fn ingredient_names(pool: &PgPool) -> Result<Vec<(String, i16)>> {
    Ok(sqlx::query_as(
        "SELECT n.name, n.concept_id FROM concept_name n JOIN concept c USING (concept_id)
         WHERE c.kind = 'ingredient' AND c.approved AND n.approved_by IS NOT NULL ORDER BY n.name, n.concept_id",
    )
    .fetch_all(pool)
    .await?)
}

fn candidates<'a>(names: &'a [(String, i16)], line: &str) -> Vec<(&'a str, i16)> {
    nearest(&normalize(line), names.iter().map(|(name, id)| (name.as_str(), *id)), CANDIDATES)
}

fn cache_key(ai: &Ai, line: &str, options: &[(&str, i16)]) -> Vec<u8> {
    let offered: Vec<&str> = options.iter().map(|(name, _)| *name).collect();
    let text = format!("{PROMPT_VERSION}\n{}\n{}\n{}", ai.ingredient_model(), normalize(line), offered.join("\n"));
    Sha256::digest(text).to_vec()
}

/// The answer already given for this line, if any: `Some(None)` means it names no ingredient.
pub async fn known_name(ai: &Ai, names: &[(String, i16)], line: &str) -> Option<Option<i16>> {
    let options = candidates(names, line);
    if options.is_empty() {
        return Some(None);
    }
    let cached = ai.cached(&cache_key(ai, line, &options)).await?;
    ai.record_cached(Task::Ingredient).await;
    Some(cached["concept"].as_i64().and_then(|id| i16::try_from(id).ok()))
}

/// The ingredient a line names, or `None` if it names none. A saved answer is used when there is one.
pub async fn name_line(
    ai: &Ai,
    pool: &PgPool,
    names: &[(String, i16)],
    line: &str,
    recipe: &str,
    until: Instant,
    unknown: bool,
) -> Result<Option<i16>, NoAnswer> {
    if let Some(known) = known_name(ai, names, line).await {
        return Ok(known);
    }
    let options = candidates(names, line);
    let offered = (1..).zip(&options).map(|(n, (name, _))| Candidate { id: format!("c{n}"), name: (*name).to_owned() });
    let request = Request { line: line.to_owned(), recipe: recipe.to_owned(), candidates: offered.collect() };
    let reply = ai.ask::<Answer>(Task::Ingredient, 1, &request, until).await.map_err(|_| NoAnswer::Unavailable)?;
    let checked = check(&reply.answer, line, &options);
    ai.record(Task::Ingredient, &reply, checked.is_none()).await;
    let concept = checked.ok_or(NoAnswer::Refused)?;
    ai.remember(&cache_key(ai, line, &options), Task::Ingredient, &json!({ "concept": concept })).await;
    if !unknown {
        return Ok(concept);
    }
    // The reviewer sees the answer for the waiting wording. Without an ingredient it stays in the queue.
    let offered = sqlx::query(
        "UPDATE line_decision SET concept_id = $2, decided_by = $3
         WHERE current AND status = 'suggested' AND decided_by IS NULL AND strpos($1, line_text) > 0",
    )
    .bind(normalize(line))
    .bind(concept)
    .bind(format!("ai:{}", reply.model))
    .execute(pool)
    .await;
    if let Err(error) = offered {
        tracing::warn!(event = "ingredients.offer_failed", %error);
    }
    Ok(concept)
}

/// Asks about the lines of the live recipes that have no answer yet, unknown lines first. Returns how many
/// lines got an ingredient and how many were asked about. Branded products are matched exactly by the
/// client's product list, so they are not asked about.
pub async fn suggest(pool: &PgPool, ai: &Ai, lines: Lines) -> Result<(usize, usize)> {
    let names = ingredient_names(pool).await?;
    let kinds: &[&str] = match lines {
        Lines::Unknown => &["unresolved"],
        Lines::All => &["unresolved", "item", "to_taste"],
    };
    let found: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT original, name, unknown FROM (
             SELECT DISTINCT ON (lower(l.original)) l.original, r.name, l.kind = 'unresolved' AS unknown
             FROM recipe_line l JOIN live_recipe r USING (content_hash)
             WHERE l.kind = ANY($1) ORDER BY lower(l.original), l.kind = 'unresolved' DESC, r.recipe_id
         ) found ORDER BY NOT unknown, lower(original)",
    )
    .bind(kinds)
    .fetch_all(pool)
    .await?;
    let mut waiting = Vec::new();
    for (line, recipe, unknown) in found {
        if known_name(ai, &names, &line).await.is_none() {
            waiting.push((line, recipe, unknown));
        }
    }
    let lines = waiting.len();
    let (mut suggested, mut seen) = (0, 0);
    if lines > 0 {
        tracing::info!(event = "ingredients.asking", lines, model = ai.ingredient_model());
    }
    for (line, recipe, unknown) in waiting {
        match name_line(ai, pool, &names, &line, &recipe, ai.deadline(), unknown).await {
            Ok(concept) => suggested += usize::from(concept.is_some()),
            Err(NoAnswer::Refused) => {}
            Err(NoAnswer::Unavailable) => {
                bail!("the local AI did not answer. {seen} of {lines} lines are done; run this again for the rest")
            }
        }
        seen += 1;
        if seen % 50 == 0 {
            tracing::info!(event = "ingredients.progress", done = seen, of = lines);
        }
    }
    Ok((suggested, seen))
}

/// `None` if the answer breaks a rule, `Some(None)` if it names no ingredient.
fn check(answer: &Answer, line: &str, options: &[(&str, i16)]) -> Option<Option<i16>> {
    let text = line.to_lowercase();
    let copied = |part: &Option<String>| part.as_ref().is_none_or(|part| text.contains(&part.to_lowercase()));
    let has_amount = amount::read(line).is_some();
    if !copied(&answer.amount) || !copied(&answer.unit) {
        return None;
    }
    match answer.r#type {
        LineType::Heading | LineType::Tip if has_amount => None,
        LineType::Heading | LineType::Tip | LineType::Alternative => Some(None),
        LineType::Measured | LineType::Unspecified if answer.candidate == "none" => Some(None),
        LineType::Measured | LineType::Unspecified => {
            let number: usize = answer.candidate.strip_prefix('c')?.parse().ok()?;
            options.get(number.checked_sub(1)?).map(|(_, id)| Some(*id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(text: &str) -> Answer {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_suggestion_must_come_from_the_line_and_the_list() {
        let options = [("ayam", 7), ("bayam", 8)];
        let check = |text: &str, line: &str| check(&answer(text), line, &options);
        let good = r#"{"type":"measured","candidate":"c1","amount":"200","unit":"g","preparation":null}"#;
        assert_eq!(check(good, "200 g ayam negeri"), Some(Some(7)));
        assert_eq!(check(good, "300 g ayam negeri"), None, "invented amount");
        let outside = r#"{"type":"measured","candidate":"c9","amount":null,"unit":null,"preparation":null}"#;
        assert_eq!(check(outside, "200 g ayam negeri"), None, "not offered");
        let tip = r#"{"type":"tip","candidate":"none","amount":null,"unit":null,"preparation":null}"#;
        assert_eq!(check(tip, "200 g ayam"), None, "a tip has no amount");
        assert_eq!(check(tip, "simpan di kulkas"), Some(None));
    }
}

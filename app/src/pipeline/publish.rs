//! Loads a new version, checks it and makes it live in one transaction. A failure at any point
//! leaves the current version untouched.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, QueryBuilder, Row};

use super::{
    SourceData, Stop,
    transform::{Concepts, Recipe, transform},
};
use crate::rules::{
    lines::{Decision, LineKind},
    words::{Words, normalize},
};

/// Stop if more than this share of recipes would disappear.
const LARGEST_DROP_PERCENT: i64 = 5;

pub enum Scope<'a> {
    /// The source holds every recipe, so a missing one has been removed.
    Everything,
    /// Only these recipes were read again.
    Only(&'a [i32]),
}

pub struct Outcome {
    pub version: Option<i32>,
    pub read: usize,
    pub loaded: usize,
    pub set_aside: Vec<(i32, &'static str)>,
    pub left_out: usize,
    pub report: Value,
}

pub async fn publish(
    pool: &PgPool,
    words: &Words,
    data: &SourceData,
    scope: Scope<'_>,
    allow_large_drop: bool,
) -> Result<Outcome> {
    let mut tx = pool.begin().await?;
    let (concepts, names_changed) = sync_concepts(&mut tx, words, data, matches!(scope, Scope::Everything)).await?;
    let decisions = decisions(&mut tx).await?;
    let new = transform(&data.recipes, words, &concepts, &decisions);

    let current: HashMap<i32, (i32, Vec<u8>)> = sqlx::query_as::<_, (i32, i32, Vec<u8>)>(
        "SELECT recipe_id, valid_from, content_hash FROM recipe WHERE valid_to IS NULL",
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|(id, from, hash)| (id, (from, hash)))
    .collect();
    let kept: HashSet<i32> = new.recipes.iter().map(|recipe| recipe.id).collect();
    let removed: Vec<i32> = match scope {
        Scope::Everything => current.keys().filter(|id| !kept.contains(id)).copied().collect(),
        Scope::Only(ids) => ids.iter().filter(|id| current.contains_key(id) && !kept.contains(id)).copied().collect(),
    };
    let changed: Vec<&Recipe> = new
        .recipes
        .iter()
        .filter(|recipe| current.get(&recipe.id).is_none_or(|(_, hash)| *hash != recipe.content_hash))
        .collect();
    let added = changed.iter().filter(|recipe| !current.contains_key(&recipe.id)).count();

    let read = match scope {
        Scope::Everything => data.recipes.len(),
        Scope::Only(ids) => ids.len(),
    };
    let mut outcome = Outcome {
        version: None,
        read,
        loaded: new.recipes.len(),
        left_out: read - new.recipes.len() - new.set_aside.len(),
        set_aside: new.set_aside,
        report: json!({
            "rules": words.version,
            "recipes": {"added": added, "changed": changed.len() - added, "removed": removed.len()},
            "leftOut": {"notOfficial": new.not_official},
            "quality": new.quality,
            "links": {"categories": data.category_links, "products": data.product_links},
        }),
    };

    let before = i64::try_from(current.len())?;
    let after = before - i64::try_from(removed.len())? + i64::try_from(added)?;
    if !allow_large_drop && (before - after) * 100 > before * LARGEST_DROP_PERCENT {
        return Err(Stop(format!(
            "official recipes would fall from {before} to {after}, more than {LARGEST_DROP_PERCENT}%. \
             Check the source, then run again with --allow-large-drop"
        ))
        .into());
    }
    if changed.is_empty() && removed.is_empty() && names_changed == 0 {
        tx.commit().await?;
        return Ok(outcome);
    }

    let version: i32 =
        sqlx::query_scalar("INSERT INTO catalog_version SELECT coalesce(max(version), 0) + 1, 'ready', $1 FROM catalog_version RETURNING version")
            .bind(&words.version)
            .fetch_one(&mut *tx)
            .await?;
    let closed: Vec<i32> = removed.iter().copied().chain(changed.iter().map(|recipe| recipe.id)).collect();
    sqlx::query("UPDATE recipe SET valid_to = $1 WHERE valid_to IS NULL AND recipe_id = ANY($2)")
        .bind(version)
        .bind(&closed)
        .execute(&mut *tx)
        .await?;
    load(&mut tx, version, &changed).await?;
    reconcile(&mut tx, after, &changed).await?;
    sqlx::query(
        "INSERT INTO active_catalog (version) VALUES ($1)
         ON CONFLICT (only_row) DO UPDATE SET version = excluded.version, activated_at = clock_timestamp()",
    )
    .bind(version)
    .execute(&mut *tx)
    .await?;
    queue_for_review(&mut tx, &new.recipes).await?;
    tx.commit().await?;
    outcome.version = Some(version);
    Ok(outcome)
}

async fn load(tx: &mut PgConnection, version: i32, recipes: &[&Recipe]) -> Result<()> {
    for part in recipes.chunks(2000) {
        QueryBuilder::new(
            "INSERT INTO recipe (recipe_id, valid_from, minutes, servings, ready, spicy, main_concept, concepts, \
             name, card, content_hash, text_hash) ",
        )
        .push_values(part, |mut row, recipe| {
            row.push_bind(recipe.id)
                .push_bind(version)
                .push_bind(recipe.minutes)
                .push_bind(recipe.servings)
                .push_bind(recipe.ready)
                .push_bind(recipe.spicy)
                .push_bind(recipe.main)
                .push_bind(&recipe.concepts)
                .push_bind(&recipe.name)
                .push_bind(&recipe.card)
                .push_bind(&recipe.content_hash[..])
                .push_bind(&recipe.text_hash[..]);
        })
        .build()
        .execute(&mut *tx)
        .await?;
        QueryBuilder::new("INSERT INTO recipe_detail (content_hash, description, steps, image_url) ")
            .push_values(part, |mut row, recipe| {
                row.push_bind(&recipe.content_hash[..])
                    .push_bind(&recipe.description)
                    .push_bind(&recipe.steps)
                    .push_bind(&recipe.image);
            })
            .push(" ON CONFLICT DO NOTHING")
            .build()
            .execute(&mut *tx)
            .await?;
    }
    let lines: Vec<_> = recipes
        .iter()
        .flat_map(|recipe| (1_i16..).zip(&recipe.lines).map(|(number, line)| (&recipe.content_hash, number, line)))
        .collect();
    let small = |part: Option<i64>| part.map(i32::try_from).transpose();
    for part in lines.chunks(4000) {
        let mut amounts = Vec::with_capacity(part.len());
        for (_, _, line) in part {
            let (low, high) = (line.quantity.map(|q| q.low), line.quantity.and_then(|q| q.high));
            amounts.push([
                small(low.map(|a| *a.numer()))?,
                small(low.map(|a| *a.denom()))?,
                small(high.map(|a| *a.numer()))?,
                small(high.map(|a| *a.denom()))?,
            ]);
        }
        QueryBuilder::new(
            "INSERT INTO recipe_line (content_hash, line_number, kind, concept_id, amount_top, amount_under, \
             upper_top, upper_under, unit, variant, preparation, original) ",
        )
        .push_values(part.iter().zip(&amounts), |mut row, ((hash, number, line), amount)| {
            row.push_bind(&hash[..]).push_bind(number).push_bind(line.kind.as_str()).push_bind(line.concept);
            for value in amount {
                row.push_bind(value);
            }
            row.push_bind(&line.unit).push_bind(&line.variant).push_bind(&line.preparation).push_bind(&line.original);
        })
        .push(" ON CONFLICT DO NOTHING")
        .build()
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Compares what was stored with what was prepared, before anyone can see it.
async fn reconcile(tx: &mut PgConnection, recipes: i64, changed: &[&Recipe]) -> Result<()> {
    let hashes: Vec<&[u8]> = changed.iter().map(|recipe| &recipe.content_hash[..]).collect();
    let row = sqlx::query(
        "SELECT (SELECT count(*) FROM recipe WHERE valid_to IS NULL) AS recipes,
                (SELECT count(*) FROM recipe_line WHERE content_hash = ANY($1)) AS lines,
                (SELECT count(*) FROM recipe r WHERE valid_to IS NULL
                   AND NOT EXISTS (SELECT FROM recipe_detail d WHERE d.content_hash = r.content_hash)) AS no_detail,
                (SELECT count(*) FROM recipe r WHERE valid_to IS NULL AND ready
                   AND NOT EXISTS (SELECT FROM recipe_line l WHERE l.content_hash = r.content_hash)) AS no_lines",
    )
    .bind(&hashes)
    .fetch_one(tx)
    .await?;
    // Two recipes can have the same content, which is stored once.
    let unique: HashMap<_, _> = changed.iter().map(|recipe| (recipe.content_hash, recipe.lines.len())).collect();
    let found: (i64, i64, i64, i64) = (row.get("recipes"), row.get("lines"), row.get("no_detail"), row.get("no_lines"));
    let expected = (recipes, i64::try_from(unique.values().sum::<usize>())?, 0, 0);
    ensure!(found == expected, "totals do not balance: found {found:?}, expected {expected:?}");
    Ok(())
}

pub async fn decisions(tx: &mut PgConnection) -> Result<HashMap<String, Decision>> {
    let rows: Vec<(String, Option<i16>)> =
        sqlx::query_as("SELECT line_text, concept_id FROM line_decision WHERE current AND status = 'approved'")
            .fetch_all(tx)
            .await?;
    Ok(rows.into_iter().map(|(text, id)| (text, id.map_or(Decision::NotAnIngredient, Decision::Is))).collect())
}

/// Lists new unrecognised lines for the reviewer, once for each wording.
async fn queue_for_review(tx: &mut PgConnection, recipes: &[Recipe]) -> Result<()> {
    let phrases: BTreeSet<&str> = recipes
        .iter()
        .flat_map(|recipe| &recipe.lines)
        .filter(|line| line.kind == LineKind::Unresolved && !line.phrase.is_empty())
        .map(|line| line.phrase.as_str())
        .collect();
    sqlx::query(
        "INSERT INTO line_decision (line_text, status)
         SELECT phrase, 'suggested' FROM unnest($1::text[]) phrase
         WHERE NOT EXISTS (SELECT FROM line_decision d WHERE d.line_text = phrase AND d.current)",
    )
    .bind(phrases.into_iter().collect::<Vec<_>>())
    .execute(tx)
    .await?;
    Ok(())
}

/// Brings the approved names in the database in line with the catalog files and the source.
/// Returns how many names were added or removed.
async fn sync_concepts(
    tx: &mut PgConnection,
    words: &Words,
    data: &SourceData,
    complete: bool,
) -> Result<(Concepts, usize)> {
    // kind, shown name -> every approved name. Nutrition labels are categories under an agreed name.
    /// The group it belongs to, its names, and who approved them.
    type Wanted<'a> = (Option<&'a str>, BTreeSet<String>, &'a str);
    let mut wanted: BTreeMap<(&str, String), Wanted> = BTreeMap::new();
    for (name, group) in &words.groups {
        // The name shown to users is always a name they can use.
        let names = group.names.iter().chain([name]).cloned().collect();
        wanted.insert(("group", name.clone()), (None, names, "rule"));
    }
    for item in &words.ingredients {
        let names = item.names.iter().cloned().collect();
        wanted.insert(("ingredient", item.name.clone()), (Some(&item.group), names, "rule"));
    }
    for (name, everyday) in &words.everyday {
        wanted.insert(("everyday", name.clone()), (None, everyday.names.iter().cloned().collect(), "rule"));
    }
    let labels: HashMap<&str, &str> = words
        .nutrition
        .iter()
        .flat_map(|(label, names)| names.iter().map(move |name| (name.as_str(), label.as_str())))
        .collect();
    let eligible = || data.recipes.iter().filter(|recipe| recipe.eligible);
    for category in eligible().flat_map(|recipe| &recipe.categories).filter(|name| !name.is_empty()) {
        let name = normalize(category);
        let shown = labels.get(name.as_str()).map_or_else(|| category.clone(), |label| (*label).to_owned());
        let names = &mut wanted.entry(("category", shown.clone())).or_insert((None, BTreeSet::new(), "client")).1;
        names.insert(name);
        names.insert(normalize(&shown));
    }
    for product in eligible().flat_map(|recipe| &recipe.products).filter(|name| !name.is_empty()) {
        wanted.insert(("product", product.clone()), (None, BTreeSet::from([normalize(product)]), "client"));
    }

    let mut ids: HashMap<(String, String), i16> = all_concepts(tx).await?;
    // Groups first, because ingredients refer to them. Only missing rows are inserted: the numbers are
    // small, and a refused insert would still use one up.
    for parents in [true, false] {
        for ((kind, name), (group, ..)) in &wanted {
            let key = ((*kind).to_owned(), name.clone());
            if (*kind == "group") != parents || ids.contains_key(&key) {
                continue;
            }
            let parent = group.and_then(|group| ids.get(&("group".into(), group.into())).copied());
            let id = sqlx::query_scalar(
                "INSERT INTO concept (kind, name, parent_id, approved) VALUES ($1, $2, $3, true) RETURNING concept_id",
            )
            .bind(kind)
            .bind(name)
            .bind(parent)
            .fetch_one(&mut *tx)
            .await?;
            ids.insert(key, id);
        }
    }

    let mut names: HashMap<(String, i16), &str> = HashMap::new();
    let mut concepts = Concepts::default();
    for ((kind, name), (group, approved, source)) in &wanted {
        let id = ids[&((*kind).to_owned(), name.clone())];
        names.extend(approved.iter().map(|approved| ((approved.clone(), id), *source)));
        let map = match *kind {
            "group" => {
                concepts.groups.insert(name.clone(), id);
                continue;
            }
            "ingredient" => {
                concepts.details.insert(id, (name.clone(), group.unwrap_or_default().to_owned()));
                &mut concepts.ingredients
            }
            "product" => &mut concepts.products,
            "category" => &mut concepts.categories,
            _ => continue,
        };
        map.extend(approved.iter().map(|approved| (approved.clone(), id)));
    }
    let existing: HashSet<(String, i16)> =
        sqlx::query_as("SELECT name, concept_id FROM concept_name WHERE source IN ('rule', 'client')")
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();
    let missing: Vec<_> = names.iter().filter(|(key, _)| !existing.contains(key)).collect();
    if !missing.is_empty() {
        QueryBuilder::new("INSERT INTO concept_name (name, concept_id, source, approved_by) ")
            .push_values(&missing, |mut row, ((name, id), source)| {
                row.push_bind(name).push_bind(id).push_bind(source).push_bind("catalog files");
            })
            .push(" ON CONFLICT (name, concept_id) DO NOTHING")
            .build()
            .execute(&mut *tx)
            .await?;
    }
    // A partial read does not show which names are no longer used.
    let unused: Vec<_> = existing.iter().filter(|key| complete && !names.contains_key(key)).collect();
    for (name, id) in &unused {
        sqlx::query("DELETE FROM concept_name WHERE name = $1 AND concept_id = $2")
            .bind(name)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    Ok((concepts, missing.len() + unused.len()))
}

async fn all_concepts(tx: &mut PgConnection) -> Result<HashMap<(String, String), i16>> {
    let rows: Vec<(String, String, i16)> =
        sqlx::query_as("SELECT kind, name, concept_id FROM concept").fetch_all(tx).await?;
    Ok(rows.into_iter().map(|(kind, name, id)| ((kind, name), id)).collect())
}

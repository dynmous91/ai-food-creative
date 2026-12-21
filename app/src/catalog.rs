//! The live catalog in memory. It is small, so every search looks at every recipe.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use anyhow::Result;
use chrono::{DateTime, Utc};
use num_rational::Ratio;
use sqlx::{PgExecutor, PgPool, Row};
use tokio::sync::RwLock;

use crate::{
    ai,
    grocery::StoredLine,
    rules::{
        amount::Quantity,
        lines::LineKind,
        words::{Words, normalize},
    },
};

pub struct Recipe {
    pub id: i32,
    pub name: String,
    pub card: String,
    pub minutes: Option<i16>,
    pub servings: Option<i16>,
    pub ready: bool,
    pub spicy: bool,
    pub main: Option<i16>,
    pub concepts: Vec<i16>,
    pub content_hash: Vec<u8>,
    vector: Option<Vec<f32>>,
}

pub struct Concept {
    pub kind: String,
    pub name: String,
    pub parent: Option<i16>,
}

pub struct Snapshot {
    pub version: i32,
    activated_at: DateTime<Utc>,
    pub recipes: Vec<Recipe>,
    positions: HashMap<i32, usize>,
    pub concepts: BTreeMap<i16, Concept>,
    /// Approved names only. One name can mean several things: "daging" is beef or lamb.
    names: HashMap<String, Vec<i16>>,
}

impl Snapshot {
    /// A recipe that is official, and has servings and ingredients.
    pub fn ready(&self, id: i32) -> Option<&Recipe> {
        self.recipe(id).filter(|recipe| recipe.ready)
    }

    pub fn recipe(&self, id: i32) -> Option<&Recipe> {
        self.positions.get(&id).map(|at| &self.recipes[*at])
    }

    /// What an approved name means within these kinds. The first kind that knows the name wins, so
    /// "ikan" is the whole fish group and not a line that says only "ikan".
    pub fn find(&self, name: &str, kinds: &[&str]) -> Vec<i16> {
        let ids = self.names.get(&normalize(name)).map(Vec::as_slice).unwrap_or_default();
        let of_kind = |kind: &str| ids.iter().filter(|id| self.concepts[id].kind == kind).copied().collect::<Vec<_>>();
        kinds.iter().map(|kind| of_kind(kind)).find(|found| !found.is_empty()).unwrap_or_default()
    }

    pub fn approved_names(&self) -> impl Iterator<Item = (&str, &[i16])> {
        self.names.iter().map(|(name, ids)| (name.as_str(), ids.as_slice()))
    }

    pub fn name_of(&self, concept: Option<i16>) -> &str {
        concept.and_then(|id| self.concepts.get(&id)).map_or("", |concept| concept.name.as_str())
    }

    /// How close a recipe is to a wish, from -1 to 1. `None` without a vector.
    pub fn similarity(recipe: &Recipe, wish: &[f32]) -> Option<f32> {
        recipe.vector.as_ref().map(|vector| vector.iter().zip(wish).map(|(a, b)| a * b).sum())
    }
}

pub struct Catalog {
    pool: PgPool,
    model: String,
    pub words: Words,
    current: RwLock<Option<Arc<Snapshot>>>,
}

impl Catalog {
    pub fn new(pool: PgPool, model: String, words: Words) -> Self {
        Self { pool, model, words, current: RwLock::default() }
    }

    /// The live version. One small query per request means a new version is used at once.
    /// `None` before the first version is published.
    pub async fn snapshot(&self) -> Result<Option<Arc<Snapshot>>> {
        let Some((version, activated_at)) = active(&self.pool).await? else { return Ok(None) };
        let is_current =
            |snapshot: &Arc<Snapshot>| snapshot.version == version && snapshot.activated_at == activated_at;
        if let Some(snapshot) = self.current.read().await.as_ref().filter(|s| is_current(s)) {
            return Ok(Some(snapshot.clone()));
        }
        let mut current = self.current.write().await;
        if let Some(snapshot) = current.as_ref().filter(|s| is_current(s)) {
            return Ok(Some(snapshot.clone())); // Another request has just loaded it.
        }
        let snapshot = Arc::new(self.load().await?);
        tracing::info!(event = "catalog.loaded", version = snapshot.version, recipes = snapshot.recipes.len());
        *current = Some(snapshot.clone());
        Ok(Some(snapshot))
    }

    async fn load(&self) -> Result<Snapshot> {
        let mut tx = self.pool.begin().await?;
        // Everything below comes from one moment, even if a new version is published meanwhile.
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
        let (version, activated_at): (i32, DateTime<Utc>) =
            sqlx::query_as("SELECT version, activated_at FROM active_catalog").fetch_one(&mut *tx).await?;
        let recipes: Vec<Recipe> = sqlx::query(
            "SELECT r.*, v.vector FROM live_recipe r
             LEFT JOIN text_vector v ON v.text_hash = r.text_hash AND v.model = $1 ORDER BY recipe_id",
        )
        .bind(&self.model)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(|row| Recipe {
            id: row.get("recipe_id"),
            name: row.get("name"),
            card: row.get("card"),
            minutes: row.get("minutes"),
            servings: row.get("servings"),
            ready: row.get("ready"),
            spicy: row.get("spicy"),
            main: row.get("main_concept"),
            concepts: row.get("concepts"),
            content_hash: row.get("content_hash"),
            vector: row.get::<Option<Vec<u8>>, _>("vector").map(|bytes| ai::from_bytes(&bytes)),
        })
        .collect();
        let concepts = sqlx::query_as::<_, (i16, String, String, Option<i16>)>(
            "SELECT concept_id, kind, name, parent_id FROM concept WHERE approved",
        )
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .map(|(id, kind, name, parent)| (id, Concept { kind, name, parent }))
        .collect();
        let mut names: HashMap<String, Vec<i16>> = HashMap::new();
        for (name, id) in sqlx::query_as::<_, (String, i16)>(
            "SELECT n.name, concept_id FROM concept_name n JOIN concept c USING (concept_id)
             WHERE n.approved_by IS NOT NULL AND c.approved ORDER BY concept_id",
        )
        .fetch_all(&mut *tx)
        .await?
        {
            names.entry(name).or_default().push(id);
        }
        let positions = recipes.iter().enumerate().map(|(at, recipe)| (recipe.id, at)).collect();
        Ok(Snapshot { version, activated_at, recipes, positions, concepts, names })
    }
}

async fn active(pool: &PgPool) -> Result<Option<(i32, DateTime<Utc>)>> {
    Ok(sqlx::query_as("SELECT version, activated_at FROM active_catalog").fetch_optional(pool).await?)
}

/// The ingredient lines of these recipes, in recipe order.
pub async fn lines(database: impl PgExecutor<'_>, hashes: &[&[u8]]) -> Result<HashMap<Vec<u8>, Vec<StoredLine>>> {
    let rows = sqlx::query("SELECT * FROM recipe_line WHERE content_hash = ANY($1) ORDER BY content_hash, line_number")
        .bind(hashes)
        .fetch_all(database)
        .await?;
    let mut lines: HashMap<Vec<u8>, Vec<StoredLine>> = HashMap::new();
    for row in rows {
        let fraction = |top: &str, under: &str| {
            let (top, under): (Option<i32>, Option<i32>) = (row.get(top), row.get(under));
            top.zip(under).map(|(top, under)| Ratio::new(top.into(), under.into()))
        };
        let low = fraction("amount_top", "amount_under");
        lines.entry(row.get("content_hash")).or_default().push(StoredLine {
            kind: LineKind::parse(row.get("kind")).unwrap_or(LineKind::Unresolved),
            concept: row.get("concept_id"),
            quantity: low.map(|low| Quantity { low, high: fraction("upper_top", "upper_under") }),
            unit: row.get("unit"),
            variant: row.get("variant"),
            original: row.get("original"),
            by_ai: false,
            ai_read: None,
        });
    }
    Ok(lines)
}

#[cfg(test)]
impl Snapshot {
    /// Number, main ingredient, minutes, spicy, and extra concepts.
    #[allow(clippy::type_complexity)]
    pub fn for_tests(recipes: &[(i32, i16, Option<i16>, bool, &[i16])]) -> Self {
        let recipes: Vec<Recipe> = recipes
            .iter()
            .map(|(id, main, minutes, spicy, concepts)| Recipe {
                id: *id,
                name: format!("recipe {id}"),
                card: String::new(),
                minutes: *minutes,
                servings: Some(4),
                ready: true,
                spicy: *spicy,
                main: Some(*main),
                concepts: std::iter::once(*main).chain(concepts.iter().copied()).collect(),
                content_hash: Vec::new(),
                vector: None,
            })
            .collect();
        let positions = recipes.iter().enumerate().map(|(at, recipe)| (recipe.id, at)).collect();
        let (concepts, names) = (BTreeMap::new(), HashMap::new());
        Self { version: 1, activated_at: Utc::now(), recipes, positions, concepts, names }
    }
}

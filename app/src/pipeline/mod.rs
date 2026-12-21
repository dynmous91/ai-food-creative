//! Keeps a checked copy of the client's recipes. One module per step.

pub mod changes;
pub mod clean;
pub mod extract;
pub mod mysql;
pub mod publish;
pub mod run;
pub mod suggest;
pub mod transform;
pub mod vectors;

use serde::{Deserialize, Serialize};

/// One recipe as the source has it, with its links. Only these fields are ever copied.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SourceRecipe {
    pub id: i32,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub minutes: i32,
    pub servings: i32,
    pub image: String,
    pub steps: String,
    pub ingredients: String,
    /// The older ingredient field, used if the newer one is empty.
    pub ingredients_old: String,
    /// Officially verified, published and not deleted.
    pub eligible: bool,
    pub categories: Vec<String>,
    pub products: Vec<String>,
    /// Ingredient names from the client's mapping.
    pub mapped: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Links {
    pub read: usize,
    pub used: usize,
    pub outside: usize,
    pub repeated: usize,
}

#[derive(Debug, Default)]
pub struct SourceData {
    pub recipes: Vec<SourceRecipe>,
    pub category_links: Links,
    pub product_links: Links,
}

/// A problem in the source that stops the run. Users keep the current version.
#[derive(Debug)]
pub struct Stop(pub String);

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Stop {}

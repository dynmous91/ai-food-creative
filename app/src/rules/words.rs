//! The approved words and measures, read from the files in `catalog/`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::RULES_VERSION;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UnitGroup {
    Weight,
    Volume,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub names: Vec<String>,
    /// Units in a group convert into each other. Without a group, a unit only adds up with itself.
    pub group: Option<UnitGroup>,
    #[serde(default = "one")]
    pub size: i64,
    #[serde(default)]
    pub spoon: bool,
}

fn one() -> i64 {
    1
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub aisle: String,
    pub main: bool,
    #[serde(default)]
    pub spicy: bool,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Everyday {
    pub names: Vec<String>,
    pub max_minutes: Option<i16>,
    #[serde(default)]
    pub not_spicy: bool,
    pub nutrition: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IngredientFile {
    groups: BTreeMap<String, Group>,
    ingredients: BTreeMap<String, Vec<Vec<String>>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WordFile {
    units: BTreeMap<String, Unit>,
    lines: LineWords,
    categories: CategoryWords,
    nutrition: BTreeMap<String, Vec<String>>,
    everyday: BTreeMap<String, Everyday>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineWords {
    pub to_taste: Vec<String>,
    pub headings: Vec<String>,
    pub preparations: Vec<String>,
    pub variants: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CategoryWords {
    spicy: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Ingredient {
    pub name: String,
    pub group: String,
    pub names: Vec<String>,
}

pub struct Words {
    /// The rules version with a fingerprint of the files.
    pub version: String,
    pub groups: BTreeMap<String, Group>,
    pub ingredients: Vec<Ingredient>,
    pub units: BTreeMap<String, Unit>,
    pub lines: LineWords,
    pub spicy_categories: BTreeSet<String>,
    pub nutrition: BTreeMap<String, Vec<String>>,
    pub everyday: BTreeMap<String, Everyday>,
    unit_names: HashMap<String, String>,
}

impl Words {
    pub fn load(directory: &Path) -> Result<Self> {
        let read = |name: &str| {
            let path = directory.join(name);
            std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))
        };
        Self::parse(&read("ingredients.toml")?, &read("words.toml")?)
    }

    pub fn parse(ingredient_text: &str, word_text: &str) -> Result<Self> {
        let IngredientFile { groups, ingredients } = toml::from_str(ingredient_text).context("ingredients.toml")?;
        let WordFile { units, mut lines, categories, nutrition, everyday } =
            toml::from_str(word_text).context("words.toml")?;

        let mut seen = BTreeSet::new();
        let mut list = Vec::new();
        for (group, entries) in ingredients {
            ensure!(groups.contains_key(&group), "ingredient group {group} is not defined");
            for names in entries {
                for name in &names {
                    ensure!(*name == normalize(name), "\"{name}\" must be lower case with single spaces");
                    ensure!(seen.insert(name.clone()), "\"{name}\" names two ingredients");
                }
                let name = names.first().context("an ingredient has no name")?.clone();
                list.push(Ingredient { name, group: group.clone(), names });
            }
        }
        let mut unit_names = HashMap::new();
        for (unit, details) in &units {
            ensure!(details.size > 0, "unit {unit} needs a positive size");
            for name in &details.names {
                ensure!(unit_names.insert(name.clone(), unit.clone()).is_none(), "\"{name}\" names two units");
            }
        }
        // Longer endings first, so "iris tipis" is removed whole.
        for endings in [&mut lines.preparations, &mut lines.variants] {
            endings.sort_by_key(|ending| std::cmp::Reverse(ending.len()));
        }
        let fingerprint = Sha256::new().chain_update(ingredient_text).chain_update(word_text).finalize();
        Ok(Self {
            version: format!("{RULES_VERSION}+{:x}", fingerprint)[..RULES_VERSION.len() + 9].to_owned(),
            groups,
            ingredients: list,
            units,
            lines,
            spicy_categories: categories.spicy.into_iter().collect(),
            nutrition,
            everyday,
            unit_names,
        })
    }

    /// Finds a unit at the start of the text: "sendok makan gula" gives "sdm" and "gula".
    pub fn read_unit<'a>(&self, text: &'a str) -> Option<(&str, &'a str)> {
        let text = text.trim_start();
        let ends = text.match_indices(' ').map(|(at, _)| at).chain([text.len()]).take(2);
        let found = ends.filter_map(|end| {
            let name = text[..end].trim_end_matches('.').to_lowercase();
            Some((self.unit_names.get(&name)?.as_str(), &text[end..]))
        });
        found.last()
    }
}

/// Lower case with single spaces: the form in which names are stored and compared.
pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Where the words first appear in the text as whole words.
pub fn word_at(text: &str, words: &str) -> Option<usize> {
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    text.match_indices(words).map(|(at, _)| at).find(|at| {
        !words.is_empty()
            && !letter(text[..*at].chars().next_back())
            && !letter(text[at + words.len()..].chars().next())
    })
}

pub fn contains_words(text: &str, words: &str) -> bool {
    word_at(text, words).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_files_are_valid() {
        let words = Words::load(Path::new("../catalog")).unwrap();
        assert!(words.ingredients.len() > 100);
        assert_eq!(words.read_unit("sendok makan gula"), Some(("sdm", " gula")));
        assert_eq!(words.read_unit("gr ayam"), Some(("g", " ayam")));
        assert_eq!(words.read_unit("ayam"), None);
    }

    #[test]
    fn whole_words_only() {
        assert!(contains_words("sup ayam, pedas", "ayam"));
        assert!(!contains_words("bayam rebus", "ayam"));
    }
}

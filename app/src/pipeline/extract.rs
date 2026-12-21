//! Reads the client's files. This module and `mysql` are the only code that can reach the source,
//! and neither has a way to write to it.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{SourceData, SourceRecipe, Stop};

const RAW_COPIES: usize = 5;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contract {
    file: String,
    delimiter: char,
    escape: Escape,
    #[serde(default)]
    optional: bool,
    columns: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Escape {
    DoubledQuote,
    Backslash,
}

const CONTRACTS: [(&str, &str); 4] = [
    ("recipes", include_str!("../../../contracts/sources/recipes.toml")),
    ("categories", include_str!("../../../contracts/sources/categories.toml")),
    ("products", include_str!("../../../contracts/sources/products.toml")),
    ("mapping", include_str!("../../../contracts/sources/mapping.toml")),
];

type Row = HashMap<String, String>;

pub struct Extracted {
    pub data: SourceData,
    /// Identifies the exact files this came from.
    pub fingerprint: String,
}

/// Reads the files and proves they did not change while being read.
pub fn read_files(directory: &Path) -> Result<Extracted> {
    let contracts = CONTRACTS
        .iter()
        .map(|(name, text)| Ok((*name, toml::from_str::<Contract>(text).with_context(|| format!("contract {name}"))?)))
        .collect::<Result<Vec<_>>>()?;
    let before = fingerprint(directory, &contracts)?;
    let mut tables = HashMap::new();
    for (name, contract) in &contracts {
        tables.insert(*name, read_table(directory, contract)?);
    }
    if fingerprint(directory, &contracts)? != before {
        return Err(Stop("the source files changed during the run".into()).into());
    }
    let table = |name: &str| tables.get(name).map(Vec::as_slice).unwrap_or_default();
    let data = combine(table("recipes"), table("categories"), table("products"), table("mapping"))?;
    Ok(Extracted { data, fingerprint: before })
}

fn fingerprint(directory: &Path, contracts: &[(&str, Contract)]) -> Result<String> {
    let mut hash = Sha256::new();
    for (name, contract) in contracts {
        let path = directory.join(&contract.file);
        if contract.optional && !path.exists() {
            continue;
        }
        let mut file = File::open(&path).map_err(|e| Stop(format!("cannot open {}: {e}", contract.file)))?;
        hash.update(name);
        std::io::copy(&mut file, &mut hash)?;
    }
    Ok(format!("{:x}", hash.finalize())[..16].to_owned())
}

fn read_table(directory: &Path, contract: &Contract) -> Result<Vec<Row>> {
    let path = directory.join(&contract.file);
    if contract.optional && !path.exists() {
        return Ok(Vec::new());
    }
    let mut builder = csv::ReaderBuilder::new();
    builder.delimiter(contract.delimiter as u8);
    if matches!(contract.escape, Escape::Backslash) {
        builder.double_quote(false).escape(Some(b'\\'));
    }
    let unusable = |error: csv::Error| Stop(format!("{}: {error}", contract.file));
    let mut reader = builder.from_path(&path).map_err(unusable)?;
    let headers = reader.headers().map_err(unusable)?.clone();
    let mut positions = Vec::new();
    for (field, header) in &contract.columns {
        // "slug#2" is the second column with that name.
        let (header, number) =
            header.split_once('#').map_or((header.as_str(), 1), |(h, n)| (h, n.parse().unwrap_or(1)));
        let found =
            headers.iter().enumerate().filter(|(_, name)| name.trim_matches('\u{feff}') == header).nth(number - 1);
        let (at, _) = found.ok_or_else(|| Stop(format!("{}: column \"{header}\" is missing", contract.file)))?;
        positions.push((field.clone(), at));
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(unusable)?;
        rows.push(positions.iter().map(|(field, at)| (field.clone(), record[*at].to_owned())).collect());
    }
    Ok(rows)
}

fn combine(recipes: &[Row], categories: &[Row], products: &[Row], mapping: &[Row]) -> Result<SourceData> {
    let text = |row: &Row, field: &str| row.get(field).map(|value| value.trim().to_owned()).unwrap_or_default();
    let on = |row: &Row, field: &str| matches!(text(row, field).as_str(), "1" | "true");
    let present = |row: &Row, field: &str| !matches!(text(row, field).as_str(), "" | "NULL");

    let mut data = SourceData::default();
    let (mut by_id, mut by_slug) = (HashMap::new(), HashMap::new());
    for row in recipes {
        let id: i32 = text(row, "id")
            .parse()
            .map_err(|_| Stop(format!("recipes: \"{}\" is not a recipe identifier", text(row, "id"))))?;
        if by_id.insert(id, data.recipes.len()).is_some() {
            return Err(Stop(format!("recipes: identifier {id} appears twice")).into());
        }
        by_slug.insert(text(row, "slug"), data.recipes.len());
        let number = |field: &str| text(row, field).parse().unwrap_or(0);
        let newer = text(row, "steps");
        data.recipes.push(SourceRecipe {
            id,
            slug: text(row, "slug"),
            name: text(row, "name"),
            description: text(row, "description"),
            minutes: number("minutes"),
            servings: number("servings"),
            image: text(row, "image"),
            steps: if newer.is_empty() { text(row, "steps_old") } else { newer },
            ingredients: text(row, "ingredients"),
            ingredients_old: text(row, "ingredients_old"),
            eligible: on(row, "verified") && on(row, "published") && !present(row, "deleted_at"),
            ..Default::default()
        });
    }

    let mut seen = HashSet::new();
    for row in categories {
        data.category_links.read += 1;
        let recipe = by_slug.get(&text(row, "recipe_slug"));
        let name = text(row, "name");
        match recipe {
            Some(at) if !present(row, "deleted_at") => {
                if seen.insert((*at, name.clone())) {
                    data.category_links.used += 1;
                    data.recipes[*at].categories.push(name);
                } else {
                    data.category_links.repeated += 1;
                }
            }
            _ => data.category_links.outside += 1,
        }
    }
    seen.clear();
    for row in products {
        data.product_links.read += 1;
        let recipe = text(row, "recipe_id").parse::<i32>().ok().and_then(|id| by_id.get(&id));
        let name = text(row, "name");
        match recipe {
            Some(at) if on(row, "active") && !present(row, "deleted_at") => {
                if seen.insert((*at, name.clone())) {
                    data.product_links.used += 1;
                    data.recipes[*at].products.push(name);
                } else {
                    data.product_links.repeated += 1;
                }
            }
            _ => data.product_links.outside += 1,
        }
    }
    for row in mapping {
        if let Some(at) = text(row, "recipe_id").parse::<i32>().ok().and_then(|id| by_id.get(&id)) {
            data.recipes[*at].mapped.push(text(row, "ingredient"));
        }
    }
    Ok(data)
}

/// Keeps the exact input of a version, so it can be rebuilt. Only the listed columns are in it.
pub fn save_raw(directory: &Path, extracted: &Extracted) -> Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let path = directory.join(format!("{}.json", extracted.fingerprint));
    let partial = path.with_extension("partial");
    serde_json::to_writer(std::io::BufWriter::new(File::create(&partial)?), &extracted.data.recipes)?;
    fs::rename(&partial, &path)?;

    let mut copies: Vec<_> = fs::read_dir(directory)?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()? == "json").then_some((path.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    copies.sort();
    for (_, old) in copies.iter().rev().skip(RAW_COPIES) {
        fs::remove_file(old)?;
    }
    Ok(path)
}

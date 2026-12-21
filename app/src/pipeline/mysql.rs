//! Reads the mobile database replica. Like `extract`, it can only read: it refuses to work with an
//! account that could change anything.
//!
//! The export joins recipes with their links, and the client has not yet shown the real tables. The
//! names in `RECIPES` and `LINKS` are therefore assumptions, kept in this one place.

use std::collections::HashMap;

use anyhow::{Context, Result};
use mysql_async::{Conn, Opts, prelude::Queryable};

use super::{Links, SourceData, SourceRecipe, Stop};

pub const RECIPES: &str = "recipes";

/// The only recipe columns that are read or compared.
pub const RECIPE_COLUMNS: [&str; 14] = [
    "id",
    "slug",
    "recipe_name",
    "recipe_descr",
    "recipe_time",
    "recipe_portion",
    "recipe_image",
    "steps_new",
    "steps",
    "ingredients_new",
    "ingredients",
    "is_approved",
    "is_publish",
    "deleted_at",
];

pub struct Link {
    /// The table that holds the names, its name column, and every other column that is used.
    pub table: &'static str,
    pub columns: &'static [&'static str],
    pub join: &'static str,
    pub key: &'static str,
    usable: &'static str,
}

pub const LINKS: [Link; 2] = [
    Link {
        table: "categories",
        columns: &["id", "category_name", "deleted_at"],
        join: "category_recipe",
        key: "category_id",
        usable: "t.deleted_at IS NULL",
    },
    Link {
        table: "products",
        columns: &["id", "name", "is_active", "deleted_at"],
        join: "product_recipe",
        key: "product_id",
        usable: "t.deleted_at IS NULL AND t.is_active = 1",
    },
];

const ALLOWED_RIGHTS: [&str; 5] = ["USAGE", "SELECT", "REPLICATION SLAVE", "REPLICATION CLIENT", "SHOW VIEW"];

#[derive(Clone)]
pub struct Replica {
    options: Opts,
    pub database: String,
}

impl Replica {
    pub fn new(url: &str) -> Result<Self> {
        // The address holds a password, so it is left out of the message.
        let options = Opts::from_url(url).ok().context("SOURCE_MYSQL_URL is not valid")?;
        let database = options.db_name().context("SOURCE_MYSQL_URL needs a database name")?.to_owned();
        Ok(Self { options, database })
    }

    /// Connects, and proves that this account cannot change the source.
    pub async fn connect(&self) -> Result<Conn> {
        let mut connection = Conn::new(self.options.clone()).await.context("cannot connect to the replica")?;
        let grants: Vec<String> = connection.query("SHOW GRANTS").await?;
        if let Some(right) = grants.iter().find_map(|grant| forbidden_right(grant)) {
            return Err(Stop(format!("the source account has the right \"{right}\"; it may only read")).into());
        }
        Ok(connection)
    }

    /// Every recipe, or only those asked for, all from one moment.
    pub async fn read(&self, only: Option<&[i32]>) -> Result<SourceData> {
        let mut connection = self.connect().await?;
        connection.query_drop("START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY").await?;
        let filter = |column: &str| match only {
            Some([]) => "FALSE".into(),
            Some(ids) => format!("{column} IN ({})", ids.iter().map(i32::to_string).collect::<Vec<_>>().join(",")),
            None => "TRUE".to_owned(),
        };
        let columns = RECIPE_COLUMNS.map(|column| format!("CAST({column} AS CHAR)")).join(", ");
        let rows: Vec<mysql_async::Row> =
            connection.query(format!("SELECT {columns} FROM {RECIPES} WHERE {} ORDER BY id", filter("id"))).await?;
        let mut data = SourceData::default();
        let mut by_id = HashMap::new();
        for row in rows {
            let mut fields = row.unwrap().into_iter().map(|value| {
                mysql_async::from_value_opt::<Option<String>>(value).ok().flatten().map(|text| text.trim().to_owned())
            });
            let mut next = || fields.next().flatten().unwrap_or_default();
            let mut recipe = SourceRecipe {
                id: next().parse().context("recipe identifier")?,
                slug: next(),
                name: next(),
                description: next(),
                minutes: next().parse().unwrap_or(0),
                servings: next().parse().unwrap_or(0),
                image: next(),
                steps: next(),
                ..Default::default()
            };
            let older_steps = next();
            if recipe.steps.is_empty() {
                recipe.steps = older_steps;
            }
            recipe.ingredients = next();
            recipe.ingredients_old = next();
            recipe.eligible = next() == "1" && next() == "1" && next().is_empty();
            by_id.insert(recipe.id, data.recipes.len());
            data.recipes.push(recipe);
        }
        for link in &LINKS {
            let names: Vec<(i32, String)> = connection
                .query(format!(
                    "SELECT l.recipe_id, CAST(t.{} AS CHAR) FROM {} l JOIN {} t ON t.id = l.{} WHERE {} AND {} ORDER BY 1, 2",
                    link.columns[1], link.join, link.table, link.key, link.usable, filter("l.recipe_id"),
                ))
                .await?;
            let counts = if link.table == "products" { &mut data.product_links } else { &mut data.category_links };
            *counts = Links { read: names.len(), ..Links::default() };
            for (recipe, name) in names {
                let Some(recipe) = by_id.get(&recipe).and_then(|at| data.recipes.get_mut(*at)) else {
                    counts.outside += 1;
                    continue;
                };
                let list = if link.table == "products" { &mut recipe.products } else { &mut recipe.categories };
                if list.contains(&name) {
                    counts.repeated += 1;
                } else {
                    counts.used += 1;
                    list.push(name);
                }
            }
        }
        connection.query_drop("COMMIT").await?;
        connection.disconnect().await?;
        Ok(data)
    }
}

fn forbidden_right(grant: &str) -> Option<String> {
    let Some((rights, rest)) = grant.strip_prefix("GRANT ").and_then(|text| text.split_once(" ON ")) else {
        return Some(grant.to_owned()); // A role: what it allows is not visible here.
    };
    if rest.ends_with("WITH GRANT OPTION") {
        return Some("GRANT OPTION".into());
    }
    // "SELECT (`id`, `slug`)" is a right on some columns.
    let mut depth = 0;
    let plain: String = rights
        .chars()
        .filter(|c| {
            depth += i32::from(*c == '(');
            let keep = depth == 0;
            depth -= i32::from(*c == ')');
            keep
        })
        .collect();
    plain.split(',').map(str::trim).find(|right| !ALLOWED_RIGHTS.contains(right)).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reading_rights_are_accepted() {
        for grant in [
            "GRANT USAGE ON *.* TO `r`@`%`",
            "GRANT REPLICATION SLAVE, REPLICATION CLIENT ON *.* TO `r`@`%`",
            "GRANT SELECT (`id`, `slug`) ON `mobile`.`recipes` TO `r`@`%`",
        ] {
            assert_eq!(forbidden_right(grant), None, "{grant}");
        }
        for (grant, right) in [
            ("GRANT SELECT, UPDATE ON `mobile`.* TO `r`@`%`", "UPDATE"),
            ("GRANT ALL PRIVILEGES ON *.* TO `r`@`%`", "ALL PRIVILEGES"),
            ("GRANT SELECT ON *.* TO `r`@`%` WITH GRANT OPTION", "GRANT OPTION"),
            ("GRANT `writer`@`%` TO `r`@`%`", "GRANT `writer`@`%` TO `r`@`%`"),
        ] {
            assert_eq!(forbidden_right(grant).as_deref(), Some(right));
        }
    }
}

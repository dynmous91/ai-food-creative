//! Each test gets its own database, so tests can run together. They need the development
//! PostgreSQL: docker compose up -d --wait postgres
#![allow(dead_code)]

pub mod service;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use mealplan::{
    ai::{Ai, AiConfig},
    db,
    pipeline::run::{Pipeline, Source},
    rules::words::Words,
};
use sqlx::PgPool;
use uuid::Uuid;

pub const SERVER: &str = "postgres://postgres:dev@127.0.0.1:55433";

pub fn project() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned()
}

pub fn words() -> Words {
    Words::load(&project().join("catalog")).unwrap()
}

/// Removes its database when the test ends.
pub struct Database {
    pub name: String,
    pub pool: PgPool,
}

impl Database {
    pub async fn new() -> Self {
        let server = server();
        let name = format!("test_{}", Uuid::new_v4().simple());
        let admin = PgPool::connect(&format!("{server}/postgres")).await.expect("start PostgreSQL first");
        sqlx::query(&format!("CREATE DATABASE {name}")).execute(&admin).await.unwrap();
        let pool = db::connect(&format!("{server}/{name}"), 10).await.unwrap();
        // Roles belong to the whole server, so parallel tests take turns.
        let mut turn = admin.acquire().await.unwrap();
        sqlx::query("SELECT pg_advisory_lock(1)").execute(&mut *turn).await.unwrap();
        db::initialize(&pool).await.unwrap();
        sqlx::query("SELECT pg_advisory_unlock(1)").execute(&mut *turn).await.unwrap();
        Self { name, pool }
    }

    pub async fn finish(self) {
        self.pool.close().await;
        let admin = PgPool::connect(&format!("{}/postgres", server())).await.unwrap();
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name)).execute(&admin).await.unwrap();
    }

    /// An AI client for an address where nothing answers, or for a stand-in.
    pub fn ai(&self, address: Option<&str>) -> Ai {
        let address = address.unwrap_or("http://127.0.0.1:9");
        let config = AiConfig {
            service_url: address.into(),
            embeddings_url: address.into(),
            key: "test".into(),
            embedding_model: "test".into(),
            ingredient_model: "test".into(),
            time_limit: Duration::from_secs(2),
        };
        Ai::new(config, self.pool.clone()).unwrap()
    }

    pub fn pipeline(&self, directory: &Path) -> Pipeline {
        let raw = std::env::temp_dir().join(&self.name);
        let source = Source::Files { directory: directory.into(), raw };
        Pipeline { pool: self.pool.clone(), words: words(), ai: self.ai(None), source }
    }
}

fn server() -> String {
    std::env::var("TEST_POSTGRES_URL").unwrap_or_else(|_| SERVER.into())
}

/// A copy of the synthetic export that a test may change.
pub struct SourceCopy(pub PathBuf);

impl SourceCopy {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("source_{}", Uuid::new_v4().simple()));
        std::fs::create_dir(&path).unwrap();
        for file in ["recipes.csv", "categories.csv", "recipes_products.csv"] {
            std::fs::copy(project().join("synthetic/data/source").join(file), path.join(file))
                .expect("run synthetic/generate.py first");
        }
        Self(path)
    }

    /// Changes the fields of each recipe row; returning false removes the row.
    pub fn edit(&self, mut change: impl FnMut(&mut Vec<String>, &dyn Fn(&str) -> usize) -> bool) {
        let path = self.0.join("recipes.csv");
        let mut reader = csv::ReaderBuilder::new().delimiter(b';').from_path(&path).unwrap();
        let headers = reader.headers().unwrap().clone();
        let at = |name: &str| headers.iter().position(|header| header == name).unwrap();
        let rows: Vec<Vec<String>> = reader
            .records()
            .filter_map(|row| {
                let mut row: Vec<String> = row.unwrap().iter().map(str::to_owned).collect();
                change(&mut row, &at).then_some(row)
            })
            .collect();
        let mut writer = csv::WriterBuilder::new().delimiter(b';').from_path(&path).unwrap();
        writer.write_record(&headers).unwrap();
        rows.iter().for_each(|row| writer.write_record(row).unwrap());
        writer.flush().unwrap();
    }
}

impl Drop for SourceCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

//! Gives live recipes a vector. This runs after publishing, so a withdrawn recipe never waits for AI:
//! until its vector exists, a recipe is found by its criteria and ranked without meaning.

use anyhow::Result;
use sqlx::PgPool;

use crate::ai::{self, Ai};

const BATCH: usize = 32;

pub struct Filled {
    pub added: usize,
    pub missing: usize,
}

pub async fn fill(pool: &PgPool, ai: &Ai) -> Result<Filled> {
    // The same text that `text_hash` was made from.
    let waiting: Vec<(Vec<u8>, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (r.text_hash) r.text_hash, concat_ws('. ', r.name, nullif(d.description, ''),
                (SELECT string_agg(c.name, ', ' ORDER BY c.name) FROM concept c
                 WHERE c.concept_id = ANY(r.concepts) AND c.kind = 'category'), m.name)
         FROM live_recipe r JOIN recipe_detail d USING (content_hash) LEFT JOIN concept m ON m.concept_id = r.main_concept
         WHERE NOT EXISTS (SELECT FROM text_vector v WHERE v.model = $1 AND v.text_hash = r.text_hash)",
    )
    .bind(ai.embedding_model())
    .fetch_all(pool)
    .await?;

    let mut added = 0;
    for batch in waiting.chunks(BATCH) {
        let texts: Vec<String> = batch.iter().map(|(_, text)| text.clone()).collect();
        let Ok(vectors) = ai.embed("passage", &texts, ai.deadline()).await else { break };
        for ((hash, _), vector) in batch.iter().zip(vectors) {
            sqlx::query("INSERT INTO text_vector VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
                .bind(hash)
                .bind(ai.embedding_model())
                .bind(ai::to_bytes(&vector))
                .execute(pool)
                .await?;
        }
        added += batch.len();
    }
    if added > 0 {
        // The service reads the catalog again when this time changes.
        sqlx::query("UPDATE active_catalog SET activated_at = clock_timestamp()").execute(pool).await?;
    }
    Ok(Filled { added, missing: waiting.len() - added })
}

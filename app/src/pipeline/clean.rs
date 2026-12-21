//! The pipeline's part of the daily clean-up. The service removes expired user data itself.

use anyhow::Result;
use sqlx::PgPool;

/// Old recipe rows go after seven days. The newest row of each recipe always stays, so a saved meal
/// can still show the name of a withdrawn recipe.
pub async fn clean(pool: &PgPool) -> Result<()> {
    for statement in [
        "DELETE FROM recipe r USING catalog_version v
         WHERE v.version = r.valid_to AND v.created_at < now() - interval '7 days'
           AND r.valid_to <= (SELECT version FROM active_catalog)
           AND EXISTS (SELECT FROM recipe newer WHERE newer.recipe_id = r.recipe_id AND newer.valid_from > r.valid_from)",
        "DELETE FROM recipe_detail d WHERE NOT EXISTS (SELECT FROM recipe r WHERE r.content_hash = d.content_hash)",
        "DELETE FROM recipe_line l WHERE NOT EXISTS (SELECT FROM recipe r WHERE r.content_hash = l.content_hash)",
        "DELETE FROM text_vector v WHERE NOT EXISTS (SELECT FROM recipe r WHERE r.text_hash = v.text_hash)",
        "DELETE FROM change_inbox WHERE received_at < now() - interval '14 days' AND applied_in IS NOT NULL",
    ] {
        sqlx::query(statement).execute(pool).await?;
    }
    Ok(())
}

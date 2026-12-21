//! The service's part of the daily clean-up.

use sqlx::PgPool;

pub async fn clean(pool: &PgPool) -> Result<(), sqlx::Error> {
    for statement in [
        // Whole days only, so a total is never made from half a day.
        "INSERT INTO daily_ai_usage
         SELECT called_at::date, task, model, count(*), count(*) FILTER (WHERE result = 'cached'),
                count(*) FILTER (WHERE result IN ('timeout', 'failed')), sum(input_tokens), sum(output_tokens),
                round(sum(duration_ms) / 1000.0)
         FROM ai_call WHERE called_at >= current_date - 13 GROUP BY 1, 2, 3
         ON CONFLICT (day, task, model) DO UPDATE SET calls = excluded.calls, cached = excluded.cached,
             failed = excluded.failed, input_tokens = excluded.input_tokens, output_tokens = excluded.output_tokens,
             busy_seconds = excluded.busy_seconds",
        "DELETE FROM ai_call WHERE called_at < current_date - 13",
        "DELETE FROM ai_cache WHERE expires_at < now()",
        "DELETE FROM conversation WHERE updated_at < now() - interval '24 hours'",
        "DELETE FROM request_key WHERE created_at < now() - interval '24 hours'",
        "DELETE FROM proposal WHERE updated_at < now() - interval '30 days'",
    ] {
        sqlx::query(statement).execute(pool).await?;
    }
    Ok(())
}

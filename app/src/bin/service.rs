use std::{env, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use mealplan::{
    ai::{Ai, AiConfig},
    api::{self, Service},
    catalog::Catalog,
    db,
    rules::words::Words,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    time::interval,
};

/// The longest time a user waits for the local AI, including the queue. Shorter than the target of
/// 10 seconds for the whole request, so the basic method still finishes within it.
const AI_TIME_LIMIT: Duration = Duration::from_millis(9_500);

#[tokio::main]
async fn main() -> Result<()> {
    mealplan::logs::init(
        tracing_subscriber::fmt::writer::BoxMakeWriter::new(std::io::stdout),
        std::io::IsTerminal::is_terminal(&std::io::stdout()),
    );
    mealplan::metrics::start();
    let read = |name: &str, default: &str| {
        env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| default.into())
    };
    let pool = db::connect(&env::var("SERVICE_DATABASE_URL").context("SERVICE_DATABASE_URL is not set")?, 10).await?;
    let ai = Ai::new(AiConfig::from_env(AI_TIME_LIMIT), pool.clone())?;
    let words = Words::load(&PathBuf::from(read("CATALOG_DIR", "catalog")))?;
    let app = Arc::new(Service {
        catalog: Catalog::new(pool.clone(), ai.embedding_model().to_owned(), words),
        closest_needed: read("WISH_MIN_SIMILARITY", "0.825").parse().context("WISH_MIN_SIMILARITY")?,
        demo_users: read("DEMO_USERS", "20").parse().context("DEMO_USERS")?,
        ai,
        pool: pool.clone(),
    });
    let pages = PathBuf::from(read("WEB_DIR", "web/dist"));
    let pages = pages.is_dir().then_some(pages);
    if pages.is_none() {
        tracing::warn!(event = "service.no_pages", "WEB_DIR does not exist; only the API is served");
    }

    let public = TcpListener::bind(read("PUBLIC_ADDR", "127.0.0.1:8090")).await.context("PUBLIC_ADDR")?;
    let private = TcpListener::bind(read("PRIVATE_ADDR", "127.0.0.1:8091")).await.context("PRIVATE_ADDR")?;
    // Users are only test users, and reviewers are not checked, so neither may be reachable from outside.
    for listener in [&public, &private] {
        let inside = listener.local_addr()?.ip().is_loopback() || read("ALLOW_OTHER_MACHINES", "") == "yes";
        ensure!(inside, "this demonstration has no real sign-in, so it listens on this machine only");
    }
    tracing::info!(event = "service.started", public = %public.local_addr()?, private = %private.local_addr()?);

    tokio::spawn(async move {
        let mut hourly = interval(Duration::from_secs(3600));
        loop {
            hourly.tick().await;
            if let Err(error) = api::upkeep::clean(&pool).await {
                tracing::error!(event = "upkeep.failed", %error);
            }
        }
    });
    let public = axum::serve(public, api::public(app.clone(), pages.clone())).with_graceful_shutdown(stopped());
    let private = axum::serve(private, api::private(app, pages)).with_graceful_shutdown(stopped());
    tokio::try_join!(public.into_future(), private.into_future())?;
    Ok(())
}

async fn stopped() {
    let Ok(mut terminate) = signal(SignalKind::terminate()) else { return };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

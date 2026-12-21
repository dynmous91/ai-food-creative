use std::{env, path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use mealplan::{
    ai::{Ai, AiConfig},
    db,
    pipeline::{changes, clean, mysql::Replica, run, suggest},
    rules::words::Words,
};

const USAGE: &str = "usage: pipeline <command>

  init                                       create the database schema and accounts
  run [--source mysql] [--allow-large-drop]  compare the whole source and publish what changed
  follow [--batch-seconds 60]                follow the mobile database's change log
  suggest                                    have the local AI read every ingredient line without an answer
  rollback <version>                         make an earlier version live
  clean                                      remove expired catalog data";

#[tokio::main]
async fn main() -> Result<()> {
    mealplan::logs::init(
        tracing_subscriber::fmt::writer::BoxMakeWriter::new(std::io::stderr),
        std::io::IsTerminal::is_terminal(&std::io::stderr()),
    );
    let arguments: Vec<String> = env::args().skip(1).collect();
    let option =
        |name: &str| arguments.iter().position(|a| a == name).and_then(|at| arguments.get(at + 1)).map(String::as_str);
    let setting = |name: &str| env::var(name).with_context(|| format!("{name} is not set"));

    let command = arguments.first().map(String::as_str);
    if command == Some("init") {
        let admin = db::connect(&setting("ADMIN_DATABASE_URL")?, 1).await?;
        return db::initialize(&admin).await;
    }
    let Some(command @ ("run" | "follow" | "suggest" | "rollback" | "clean")) = command else { bail!(USAGE) };
    let pool = db::connect(&setting("PIPELINE_DATABASE_URL")?, 4).await?;
    match command {
        "rollback" => {
            let version = arguments.get(1).and_then(|text| text.parse().ok()).context(USAGE)?;
            return run::roll_back(&pool, version).await;
        }
        "clean" => return clean::clean(&pool).await,
        _ => {}
    }
    // Nobody is waiting, so the model may take longer than in the service.
    let ai = Ai::new(AiConfig::from_env(Duration::from_secs(60)), pool.clone())?;
    if command == "suggest" {
        let (suggested, seen) = suggest::suggest(&pool, &ai, suggest::Lines::All).await?;
        println!("{suggested} suggestions for {seen} unknown lines");
        return Ok(());
    }
    let directory = |name: &str, default: &str| PathBuf::from(env::var(name).unwrap_or_else(|_| default.into()));
    let source = if command == "follow" || option("--source") == Some("mysql") {
        run::Source::Mysql(Replica::new(&setting("SOURCE_MYSQL_URL")?)?)
    } else {
        run::Source::Files { directory: PathBuf::from(setting("SOURCE_DIR")?), raw: directory("RAW_DIR", "data/raw") }
    };
    let words = Words::load(&directory("CATALOG_DIR", "catalog"))?;
    let pipeline = run::Pipeline { pool, words, ai, source };
    if command == "follow" {
        let seconds = option("--batch-seconds").map_or(Ok(60), str::parse).context(USAGE)?;
        return changes::follow(&pipeline, Duration::from_secs(u64::max(seconds, 1))).await;
    }
    let result = pipeline.run(arguments.iter().any(|a| a == "--allow-large-drop")).await?;
    println!("{result:?}");
    Ok(())
}

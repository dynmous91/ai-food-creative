//! How both programs log. Readable lines by default; `LOG_FORMAT=json` gives one JSON object per line for a
//! log collector. `RUST_LOG` chooses the detail, "info" when not set; "debug" adds health checks and page files.
//!
//! Only names, ids, counts, times and results are logged. Never what a user wrote: messages and wishes stay out,
//! and the acceptance test of privacy checks it.

use tracing_subscriber::{EnvFilter, fmt, fmt::writer::BoxMakeWriter};

/// `terminal`: colours only when a person reads the lines directly, not in a file or a collector.
pub fn init(writer: BoxMakeWriter, terminal: bool) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let lines = fmt().with_env_filter(filter).with_target(false).with_ansi(terminal).with_writer(writer);
    if std::env::var("LOG_FORMAT").is_ok_and(|format| format == "json") {
        lines.json().init();
    } else {
        lines.compact().init();
    }
}

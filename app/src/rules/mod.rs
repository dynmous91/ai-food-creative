//! Rules shared by the pipeline and the service. Nothing here touches a database or a network.

pub mod amount;
pub mod lines;
pub mod spelling;
pub mod words;

/// Change this when a rule in this module changes, so any result can be traced to its rules.
pub const RULES_VERSION: &str = "rules-1";

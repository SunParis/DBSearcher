//! Application diagnostics for unattended CLI runs.
use std::io;

use anyhow::Result;
use tracing::Level;
use tracing_subscriber::{filter::Targets, prelude::*};
use url::Url;

pub fn init(verbose: bool) -> Result<()> {
    let level = if verbose { Level::DEBUG } else { Level::INFO };
    let output = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_target(false)
        .with_filter(Targets::new().with_target("dbsearcher", level));
    tracing_subscriber::registry().with(output).try_init()?;
    Ok(())
}

/// Query values can contain session tokens, even on a GET request.
pub fn address(url: &Url) -> String {
    format!("{}{}", url.origin().ascii_serialization(), url.path())
}

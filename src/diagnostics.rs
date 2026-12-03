//! Application diagnostics for unattended CLI runs.
use std::io;

use anyhow::Result;
use reqwest::blocking::Response;
use tracing::{Level, debug};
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

pub fn capture(kind: &str, url: &Url, content: &str) {
    debug!(kind, %url, bytes = content.len(), %content, "Captured page content");
}

/// Read error bodies only when the caller has enabled payload logging.
pub fn log_error_body(response: Response) {
    if tracing::enabled!(Level::DEBUG) {
        read_error_body(response);
    }
}

pub fn read_error_body(response: Response) -> Option<String> {
    let url = address(response.url());
    let status = response.status().as_u16();
    match response.text() {
        Ok(body) => {
            debug!(%url, status, %body, "HTTP error response");
            Some(body)
        }
        Err(error) => {
            debug!(%url, status, reason = %error.without_url(), "Could not read HTTP error response");
            None
        }
    }
}

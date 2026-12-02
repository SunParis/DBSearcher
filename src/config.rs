//! User inputs and validation shared by the CLI and search loop.
use std::path::PathBuf;

use anyhow::{Result, ensure};
use clap::Parser;
use url::Url;

#[derive(Parser)]
#[command(version, about)]
pub struct Args {
    /// Show HTTP timing, model attempts, tool results and queue details on stderr.
    #[arg(short, long)]
    pub verbose: bool,
    /// TOML file containing the [llm] connection settings.
    #[arg(long)]
    pub llm_config: PathBuf,
    /// Starting HTTP(S) URL of the catalog.
    #[arg(long)]
    pub url: Url,
    /// Natural-language description of the records to collect.
    #[arg(long)]
    pub query: String,
    /// Parent directory for archived records.
    #[arg(long)]
    pub output: PathBuf,
    /// HTTP, HTTPS, or SOCKS5 proxy for catalog requests.
    #[arg(long)]
    pub proxy: Option<Url>,
    /// Catalog login name, paired with DBSEARCHER_PASSWORD.
    #[arg(
        long,
        env = "DBSEARCHER_USERNAME",
        hide_env_values = true,
        requires = "password"
    )]
    pub username: Option<String>,
    /// Catalog password. Prefer setting DBSEARCHER_PASSWORD in the environment.
    #[arg(
        long,
        env = "DBSEARCHER_PASSWORD",
        hide_env_values = true,
        requires = "username"
    )]
    pub password: Option<String>,
}

impl Args {
    pub fn validate(&self) -> Result<()> {
        validate_http(&self.url)?;
        ensure!(!self.query.trim().is_empty(), "the search query is empty");
        if let Some(proxy) = &self.proxy {
            ensure!(
                matches!(proxy.scheme(), "http" | "https" | "socks5")
                    && proxy.host().is_some()
                    && proxy.username().is_empty()
                    && proxy.password().is_none()
                    && matches!(proxy.path(), "" | "/")
                    && proxy.query().is_none()
                    && proxy.fragment().is_none(),
                "use a proxy URL such as http://127.0.0.1:7890"
            );
        }
        Ok(())
    }
}

pub fn validate_http(url: &Url) -> Result<()> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "expected an HTTP(S) URL without embedded credentials"
    );
    Ok(())
}

//! User inputs and validation shared by the CLI and search loop.
use std::path::PathBuf;

use anyhow::{Result, ensure};
use clap::Parser;
use url::{Position, Url};

const SINGLE_FILE_EXECUTABLE: &str = "third_party/single-file-cli-bin/single-file-x86_64-linux";

#[derive(Parser)]
#[command(version, about)]
pub struct Args {
    /// Print full model exchanges, page captures and diagnostic timings to stderr.
    #[arg(short, long)]
    pub verbose: bool,
    /// Chromium executable for browser navigation and optional SingleFile snapshots.
    #[arg(long, default_value = "chromium")]
    pub chromium: PathBuf,
    #[arg(long, num_args = 0..=1, default_missing_value = SINGLE_FILE_EXECUTABLE,
          value_name = "EXECUTABLE", help = format!("Add a page.html snapshot using SingleFile [default executable: {SINGLE_FILE_EXECUTABLE}]"))]
    pub single_file: Option<PathBuf>,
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
    /// Chromium's proxy switch takes a scheme and authority. A URL path, even "/", is invalid.
    pub fn browser_proxy(&self) -> Option<&str> {
        self.proxy.as_ref().map(|url| &url[..Position::BeforePath])
    }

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

/// Spawn failures that will recur with the same executable during this run.
pub fn missing_executable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|cause| {
        matches!(
            cause.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_proxy_preserves_the_scheme_host_and_port() {
        for (input, expected) in [
            ("http://127.0.0.1:7890", "http://127.0.0.1:7890"),
            ("https://proxy.example/", "https://proxy.example"),
            ("socks5://[::1]:1080/", "socks5://[::1]:1080"),
        ] {
            let args = Args::parse_from([
                "dbsearcher",
                "--llm-config",
                "model.toml",
                "--url",
                "https://catalog.example",
                "--query",
                "books",
                "--output",
                "records",
                "--proxy",
                input,
            ]);
            args.validate().unwrap();
            assert_eq!(args.browser_proxy(), Some(expected));
        }
    }
}

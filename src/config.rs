//! User inputs and validation shared by the CLI and search loop.
use std::{fs, path::PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, arg, value_parser};
use serde::{Deserialize, Deserializer};
use url::{Position, Url};

const SINGLE_FILE_EXECUTABLE: &str = "third_party/single-file-cli-bin/single-file-x86_64-linux";

#[derive(Parser, Deserialize)]
#[command(
    version,
    about,
    arg_required_else_help = true,
    override_usage = "dbsearcher --config <FILE>\n       dbsearcher --url <URL> --query <QUERY> --output <OUTPUT> --model-url <URL> --model-name <NAME> --api-key <KEY> --effort <EFFORT> [OPTIONS]"
)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Args {
    #[command(flatten)]
    pub llm: ModelSettings,
    /// Print full model exchanges, page captures and diagnostic timings to stderr.
    #[arg(short, long)]
    #[serde(default)]
    pub verbose: bool,
    /// Chromium executable for browser navigation and optional SingleFile snapshots.
    #[arg(long, default_value_os_t = default_chromium())]
    #[serde(default = "default_chromium")]
    pub chromium: PathBuf,
    #[arg(long, num_args = 0..=1, default_missing_value = SINGLE_FILE_EXECUTABLE,
        value_name = "EXECUTABLE", help = format!("Add a page.html snapshot using SingleFile [default executable: {SINGLE_FILE_EXECUTABLE}]"))]
    #[serde(default, deserialize_with = "single_file_setting")]
    pub single_file: Option<PathBuf>,
    /// Save supported attachments selected by the model, including JavaScript source files.
    #[arg(long)]
    #[serde(default)]
    pub expand_attachments: bool,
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
    /// Catalog login name, paired with the catalog password.
    #[arg(long, requires = "password")]
    pub username: Option<String>,
    /// Catalog login password, paired with the catalog username.
    #[arg(long, requires = "username")]
    pub password: Option<String>,
}

#[derive(clap::Args, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ModelSettings {
    /// Model service base URL or full Chat Completions URL.
    #[arg(long, value_name = "URL")]
    #[serde(rename = "url")]
    pub model_url: Url,
    /// Model service API key.
    #[arg(long, value_name = "KEY")]
    pub api_key: String,
    /// Model name accepted by the service.
    #[arg(long, value_name = "NAME")]
    pub model_name: String,
    /// Reasoning effort for model requests.
    #[arg(long)]
    pub effort: String,
}

fn default_chromium() -> PathBuf {
    "chromium".into()
}

fn single_file_setting<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PathBuf>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SingleFile {
        Enabled(bool),
        Executable(PathBuf),
    }
    Ok(match SingleFile::deserialize(deserializer)? {
        SingleFile::Enabled(false) => None,
        SingleFile::Enabled(true) => Some(SINGLE_FILE_EXECUTABLE.into()),
        SingleFile::Executable(path) => Some(path),
    })
}

impl Args {
    pub fn load() -> Result<Args> {
        let mut matches = Self::command()
            .arg(
                arg!(--config <FILE> "Read all settings from one TOML file")
                    .value_parser(value_parser!(PathBuf))
                    .exclusive(true),
            )
            .get_matches();
        let args = if let Some(path) = matches.remove_one::<PathBuf>("config") {
            let text = fs::read_to_string(&path)
                .with_context(|| format!("reading configuration {}", path.display()))?;
            // Parser diagnostics may quote a line containing credentials.
            let mut args: Args = toml::from_str(&text).map_err(|_| {
                anyhow::anyhow!(
                    "invalid configuration in {}; see examples/run.toml",
                    path.display()
                )
            })?;
            let base = path.parent().context("missing configuration directory")?;
            args.output = base.join(args.output);
            for tool in std::iter::once(&mut args.chromium).chain(args.single_file.iter_mut()) {
                if tool.components().count() > 1 {
                    *tool = base.join(&*tool);
                }
            }
            args
        } else {
            Self::from_arg_matches_mut(&mut matches)?
        };
        args.validate()?;
        Ok(args)
    }

    /// Chromium's proxy switch takes a scheme and authority. A URL path, even "/", is invalid.
    pub fn browser_proxy(&self) -> Option<&str> {
        self.proxy.as_ref().map(|url| &url[..Position::BeforePath])
    }

    pub fn validate(&self) -> Result<()> {
        validate_http(&self.url)?;
        validate_http(&self.llm.model_url)?;
        ensure!(
            [&self.llm.api_key, &self.llm.model_name, &self.llm.effort]
                .iter()
                .all(|value| !value.trim().is_empty()),
            "api-key, model-name and effort must be nonempty"
        );
        ensure!(
            self.username.is_some() == self.password.is_some(),
            "provide both username and password"
        );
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
                "--model-url",
                "https://model.example",
                "--model-name",
                "fixture",
                "--api-key",
                "fixture-key",
                "--effort",
                "medium",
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

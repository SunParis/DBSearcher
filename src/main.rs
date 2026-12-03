//! Command-line entry point for model-guided catalog searches.
mod agent;
mod archive;
mod browser;
mod catalog;
mod config;
mod diagnostics;
mod model;

use std::{process::ExitCode, time::Instant};

use anyhow::Result;
use clap::Parser;

fn main() -> Result<ExitCode> {
    let args = config::Args::parse();
    diagnostics::init(args.verbose)?;
    let start = Instant::now();
    let summary = match run(&args) {
        Ok(summary) => summary,
        Err(error) => {
            tracing::error!(elapsed_ms = start.elapsed().as_millis(), reason = %format_args!("{error:#}"), "Search failed");
            return Ok(ExitCode::FAILURE);
        }
    };
    tracing::info!(
        records = summary.records,
        pages = summary.pages,
        elapsed_ms = start.elapsed().as_millis(),
        "Search complete"
    );
    println!(
        "Records matched: {}. Page states examined: {}.",
        summary.records, summary.pages
    );
    Ok(ExitCode::SUCCESS)
}

fn run(args: &config::Args) -> Result<agent::Summary> {
    args.validate()?;
    tracing::info!(catalog = %diagnostics::address(&args.url), proxy = args.proxy.is_some(),
        login_available = args.username.is_some(), "Starting catalog search");
    let model = model::Model::open(&args.llm_config)?;
    let archive = archive::Archive::open(&args.output)?;
    let mut catalog = catalog::Catalog::new(args)?;
    agent::search(args, &model, &mut catalog, &archive)
}

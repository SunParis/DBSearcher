//! Command-line entry point for model-guided catalog searches.
mod agent;
mod archive;
mod browser;
mod config;
mod model;

use anyhow::{Context, Result};
use clap::Parser;

fn main() -> Result<()> {
    let args = config::Args::parse();
    args.validate()?;
    let model = model::Model::open(&args.llm_config)?;
    let archive = archive::Archive::open(&args.output)?;
    let mut browser = browser::Browser::launch(args.proxy.as_ref())
        .context("starting Chromium through ChromeDriver")?;
    let summary = agent::search(&args, &model, &mut browser, &archive)?;
    println!(
        "Matched {} records across {} page states.",
        summary.records, summary.pages
    );
    Ok(())
}

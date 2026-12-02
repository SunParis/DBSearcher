//! Command-line entry point for model-guided catalog searches.
mod agent;
mod archive;
mod catalog;
mod config;
mod model;

use anyhow::Result;
use clap::Parser;

fn main() -> Result<()> {
    let args = config::Args::parse();
    args.validate()?;
    let model = model::Model::open(&args.llm_config)?;
    let archive = archive::Archive::open(&args.output)?;
    let catalog = catalog::Catalog::new(&args)?;
    let summary = agent::search(&args, &model, &catalog, &archive)?;
    println!(
        "Records matched: {}. Page states examined: {}.",
        summary.records, summary.pages
    );
    Ok(())
}

//! Traverse catalog branches while preserving listing evidence for detail pages.
mod protocol;

use std::{
    collections::{HashSet, VecDeque},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{archive::Archive, browser::Browser, config::Args, model::Model};
pub use protocol::{Action, Record};
use protocol::{Decision, Plan};

pub struct Summary {
    pub records: usize,
    pub pages: usize,
}

pub fn search(
    args: &Args,
    model: &Model,
    browser: &mut Browser,
    archive: &Archive,
) -> Result<Summary> {
    let plan: Plan = model
        .decide(include_str!("plan.txt"), &json!({"query":args.query}))
        .context("interpreting the search request")?;
    ensure!(
        plan.limit != Some(0),
        "model returned an invalid record count"
    );
    let mut pending = VecDeque::from([(args.url.clone(), String::new())]);
    let mut scheduled = HashSet::from([args.url.clone()]);
    let mut seen_states = HashSet::new();
    let mut records = HashSet::new();
    let mut pages = 0;
    while let Some((url, mut context)) = pending.pop_front() {
        browser.visit(&url)?;
        let mut after_action = false;
        let mut waits = 0;
        loop {
            let page = browser.observe(&args.url)?;
            let state = (page.url.clone(), Sha256::digest(page.outline.as_bytes()));
            let fresh = seen_states.insert(state);
            if !fresh && waits == 0 {
                ensure!(
                    !after_action,
                    "a catalog control returned to an already examined page state"
                );
                break;
            }
            scheduled.insert(page.url.clone());
            pages += 1;
            eprintln!(
                "Inspecting page state {pages} ({} records matched).",
                records.len()
            );
            let known: Vec<_> = page
                .links
                .iter()
                .filter(|(_, link)| scheduled.contains(*link))
                .map(|(id, _)| id)
                .collect();
            let input = json!({"request":args.query, "plan":plan, "url":page.url, "title":page.title,
                "outline":page.outline, "context":context, "already_scheduled_link_ids":known,
                "credentials_available":args.username.is_some(), "matched_count":records.len()});
            let decision: Decision = model
                .decide(include_str!("inspect.txt"), &input)
                .with_context(|| format!("interpreting page state {pages}"))?;
            for record in &decision.records {
                ensure!(
                    !record.title.trim().is_empty()
                        && !record.content.is_empty()
                        && !record.evidence.trim().is_empty(),
                    "model returned a record without a title, content or match evidence"
                );
                let html = browser.extract(&record.content)?;
                let path = archive.save(&page.url, record, &html)?;
                if records.insert(path.clone()) {
                    println!("Record: {}", path.display());
                }
                if plan.limit.is_some_and(|limit| records.len() >= limit) {
                    return Ok(Summary {
                        records: records.len(),
                        pages,
                    });
                }
            }
            if let Some(reason) = decision.blocked.filter(|s| !s.trim().is_empty()) {
                anyhow::bail!("catalog search incomplete on page state {pages}: {reason}");
            }
            for link in decision.links {
                let url = page
                    .links
                    .get(&link.id)
                    .with_context(|| format!("invalid catalog link #{}", link.id))?;
                if scheduled.insert(url.clone()) {
                    pending.push_back((url.clone(), link.context));
                }
            }
            let Some(action) = decision.action else { break };
            if matches!(action, Action::Wait) {
                waits += 1;
                ensure!(
                    waits <= 3,
                    "catalog page is still loading after repeated observations"
                );
                thread::sleep(Duration::from_secs(2));
            } else {
                waits = 0;
                browser.act(&action, &page, args)?;
            }
            context = decision.context;
            after_action = true;
        }
    }
    Ok(Summary {
        records: records.len(),
        pages,
    })
}

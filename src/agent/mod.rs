//! Traverse catalog branches while preserving listing evidence for detail pages.
mod protocol;

use std::{
    collections::{HashSet, VecDeque},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{archive::Archive, browser::Browser, config::Args, model::Model};
pub use protocol::{Action, Record};
use protocol::{Decision, Plan};

pub struct Summary {
    pub records: usize,
    pub pages: usize,
}

pub fn search(args: &Args, model: &Model, browser: &Browser, archive: &Archive) -> Result<Summary> {
    let plan: Plan = model
        .decide(
            include_str!("plan.txt"),
            &json!({
                "query": args.query, "search_started_at": Local::now().to_rfc3339()
            }),
        )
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
        let mut previous_action = None;
        let mut waits = 0;
        let mut repeated = 0;
        loop {
            let page = browser.observe(&args.url)?;
            let state = (page.url.clone(), Sha256::digest(page.outline.as_bytes()));
            let fresh = seen_states.insert(state);
            if !fresh && previous_action.is_none() {
                break;
            }
            if fresh {
                repeated = 0;
                waits = 0;
            } else if !matches!(previous_action, Some(Action::Wait)) {
                repeated += 1;
                ensure!(
                    !matches!(previous_action, Some(Action::Login { .. })),
                    "sign-in returned to an already examined page; check the catalog credentials"
                );
                ensure!(
                    repeated <= 2,
                    "catalog controls repeatedly returned to an already examined page state"
                );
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
                "credentials_available":args.username.is_some(), "matched_count":records.len(),
                "previous_action":previous_action, "repeated_state":!fresh});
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
            previous_action = Some(action);
        }
    }
    Ok(Summary {
        records: records.len(),
        pages,
    })
}

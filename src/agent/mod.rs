//! Traverse catalog branches while preserving listing evidence for detail pages.
mod protocol;

use std::collections::{HashSet, VecDeque};

use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{archive::Archive, catalog::Catalog, config::Args, model::Model};
pub use protocol::{Action, Record};
use protocol::{Decision, Plan};

pub struct Summary {
    pub records: usize,
    pub pages: usize,
}

pub fn search(args: &Args, model: &Model, catalog: &Catalog, archive: &Archive) -> Result<Summary> {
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
    let mut blocked = Vec::new();
    while let Some((url, mut context)) = pending.pop_front() {
        let mut page = catalog.visit(&url)?;
        let mut previous_action = None;
        let mut repeated = 0;
        loop {
            let state = (page.url.clone(), Sha256::digest(page.outline.as_bytes()));
            let fresh = seen_states.insert(state);
            if !fresh && previous_action.is_none() {
                break;
            }
            if fresh {
                repeated = 0;
            } else {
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
                "pending_page_count":pending.len(), "previous_action":previous_action, "repeated_state":!fresh});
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
                let html = page.extract(&record.content)?;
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
            for link in decision.links {
                let url = page
                    .links
                    .get(&link.id)
                    .with_context(|| format!("invalid catalog link #{}", link.id))?;
                if scheduled.insert(url.clone()) {
                    pending.push_back((url.clone(), link.context));
                }
            }
            if let Some(reason) = decision.blocked.filter(|s| !s.trim().is_empty()) {
                blocked.push(format!("page state {pages}: {reason}"));
                break;
            }
            let Some(action) = decision.action else { break };
            page = catalog.act(&action, &page, args)?;
            context = decision.context;
            previous_action = Some(action);
        }
    }
    ensure!(
        blocked.is_empty(),
        "catalog search incomplete ({} records saved): {}",
        records.len(),
        blocked.join(" | ")
    );
    Ok(Summary {
        records: records.len(),
        pages,
    })
}

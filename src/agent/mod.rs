//! Traverse catalog branches while preserving listing evidence for detail pages.
mod inspect;
mod protocol;

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde_json::json;
use sha2::{Digest, Sha256};
use tracing::{debug, info, info_span, warn};

use crate::{
    archive::{Archive, SingleFile, attachments},
    catalog::Catalog,
    config::Args,
    diagnostics::address,
    model::Model,
};
use protocol::Plan;
pub use protocol::{Action, Record};

pub struct Summary {
    pub records: usize,
    pub pages: usize,
}

pub fn search(
    args: &Args,
    model: &Model,
    catalog: &mut Catalog,
    archive: &Archive,
) -> Result<Summary> {
    let plan: Plan = model
        .decide(
            "planning",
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
    info!(limit = ?plan.limit, "Search plan ready");
    let mut pending = VecDeque::from([(args.url.clone(), String::new(), false)]);
    let mut scheduled = HashSet::from([args.url.clone()]);
    let mut seen_states = HashMap::new();
    let mut records = HashSet::new();
    let mut snapshots = SingleFile::new(args);
    let mut pages = 0;
    let mut blocked = Vec::new();
    while let Some((url, mut context, from_browser)) = pending.pop_front() {
        info!(url = %address(&url), remaining = pending.len(), "Opening queued page");
        let mut page = match catalog.visit(&url, args, from_browser) {
            Ok(page) => page,
            Err(error) => {
                let failure = format!("{}: {error:#}", address(&url));
                warn!(reason = %failure, "Branch incomplete");
                blocked.push(failure);
                continue;
            }
        };
        let mut previous_action: Option<Action> = None;
        let mut feed = None;
        let mut previous_state = 0;
        let mut revisits = HashMap::new();
        loop {
            let state = (
                page.generation.is_some(),
                page.url.clone(),
                Sha256::digest(page.outline.as_bytes()),
            );
            let next_id = seen_states.len();
            let state_id = *seen_states.entry(state).or_insert(next_id);
            let fresh = state_id == next_id;
            if !fresh && previous_action.is_none() {
                debug!(url = %address(&page.url), "Skipping previously inspected page");
                break;
            }
            if fresh {
                revisits.clear();
            } else if let Some(action) = &previous_action {
                // Backtracking through several known pages is progress. Replaying one transition is a cycle.
                let transition = (previous_state, action.name(), state_id);
                let count = revisits.entry(transition).or_insert(0);
                *count += 1;
                debug!(url = %address(&page.url), visits = *count, "Revisited page state");
                let problem = if matches!(action, Action::Login { .. }) && !page.http_fallback {
                    Some(
                        "sign-in returned to an already examined page; check the catalog credentials",
                    )
                } else if *count >= 3 {
                    Some(
                        "the same catalog action returned to the same page state three times without finding a new state",
                    )
                } else {
                    None
                };
                if let Some(problem) = problem {
                    warn!(reason = problem, "Branch incomplete");
                    blocked.push(format!("{}: {problem}", address(&page.url)));
                    break;
                }
            }
            previous_state = state_id;
            scheduled.insert(page.url.clone());
            pages += 1;
            let _page = info_span!("page", id = pages, url = %address(&page.url)).entered();
            info!(
                matched = records.len(),
                pending = pending.len(),
                links = page.links.len(),
                sources = page.sources.len(),
                external_scripts = page.external_scripts,
                script_shell = page.script_shell,
                "Inspecting page"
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
            let decision = inspect::inspect(model, catalog, args, &page, input, feed.as_ref())
                .with_context(|| format!("interpreting page state {pages}"))?;
            let mut saved = Vec::new();
            for (record, html) in &decision.records {
                let path = archive.save(&page.url, record, html).with_context(|| {
                    format!(
                        "archiving a record from page {pages} ({})",
                        address(&page.url)
                    )
                })?;
                if records.insert(path.clone()) {
                    println!("Record: {}", path.display());
                    if args.expand_attachments {
                        match attachments::expand(model, catalog, &path, &page.url) {
                            Ok(files) => {
                                pending.retain(|(url, _, _)| !files.contains(url));
                                scheduled.extend(files);
                            }
                            Err(error) => {
                                warn!(record = %path.display(), reason = %format_args!("{error:#}"), "Attachment review failed")
                            }
                        }
                    }
                }
                saved.push((path, html.as_str()));
                if plan.limit == Some(records.len()) {
                    break;
                }
            }
            snapshots.capture(catalog, &page.url, &saved);
            if plan.limit == Some(records.len()) {
                info!(matched = records.len(), "Requested record count reached");
                return Ok(Summary {
                    records: records.len(),
                    pages,
                });
            }
            let before = pending.len();
            for link in decision.links {
                let url = page
                    .links
                    .get(&link.id)
                    .with_context(|| format!("invalid catalog link #{}", link.id))?;
                if scheduled.insert(url.clone()) {
                    pending.push_back((url.clone(), link.context, page.generation.is_some()));
                }
            }
            debug!(
                added = pending.len() - before,
                pending = pending.len(),
                matched = records.len(),
                "Queue updated"
            );
            if let Some(reason) = decision.blocked {
                warn!(%reason, "Branch incomplete");
                blocked.push(format!(
                    "page state {pages} ({}): {reason}",
                    address(&page.url)
                ));
                break;
            }
            let Some((action, next, navigation_context, next_feed)) = decision.next else {
                break;
            };
            page = next;
            feed = next_feed;
            context = navigation_context;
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

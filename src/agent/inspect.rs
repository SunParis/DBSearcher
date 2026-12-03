//! Let the model inspect a single observation and act on each tool result.
use std::time::Instant;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use tracing::{debug, info, info_span, warn};
use url::Url;

use super::protocol::{Action, Decision, Link, Record};
use crate::{
    catalog::{Catalog, Page, PageTools},
    config::Args,
    diagnostics::address,
    model::Model,
};

#[derive(Default)]
pub struct Inspection {
    pub records: Vec<(Record, String)>,
    pub links: Vec<Link>,
    pub blocked: Option<String>,
    pub next: Option<(Action, Page, String, Option<Url>)>,
}

/// Validate page references before accepting any part of a proposal.
fn selection(reply: &Value, page: &Page) -> Result<(Decision, Vec<String>)> {
    let decision = match Decision::deserialize(reply) {
        Ok(decision) => decision,
        Err(error) => {
            // Some models return just the tool call when reading source in place.
            let call = reply.get("action").unwrap_or(reply);
            let Ok(action @ Action::ReadSource { .. }) = Action::deserialize(call) else {
                return Err(error.into());
            };
            ensure!(
                reply.get("records").is_none() && reply.get("links").is_none(),
                "{error}"
            );
            Decision {
                action: Some(action),
                ..Default::default()
            }
        }
    };
    for link in &decision.links {
        ensure!(
            page.links.contains_key(&link.id),
            "#{} is not a navigable link on this page",
            link.id
        );
    }
    let mut html = Vec::with_capacity(decision.records.len());
    for record in &decision.records {
        ensure!(
            !record.title.trim().is_empty()
                && !record.content.is_empty()
                && !record.evidence.trim().is_empty(),
            "a record needs a title, content references, and match evidence"
        );
        html.push(page.extract(&record.content)?);
    }
    Ok((decision, html))
}

/// Collect decisions against one immutable set of element IDs before changing pages.
pub fn inspect(
    model: &Model,
    catalog: &mut Catalog,
    args: &Args,
    page: &Page,
    mut input: Value,
    feed: Option<&Url>,
) -> Result<Inspection> {
    let mut tools = PageTools::default();
    let mut result = Inspection::default();
    input["sources"] = serde_json::to_value(&page.sources)?;
    input["can_render"] = json!(catalog.can_render(&page.url));
    input["http_fallback"] = json!(page.http_fallback);
    input["rendered"] = json!(page.generation.is_some());
    input["script_shell"] = json!(page.script_shell);
    input["external_script_count"] = json!(page.external_scripts);
    input["feed_url"] = json!(feed);
    input["available_link_ids"] = json!(page.links.keys().collect::<Vec<_>>());
    let mut invalid_replies = 0;
    for turn in 1_u64.. {
        let _decision = info_span!("decision", turn).entered();
        input["tool_history"] = json!(tools.history);
        let reply: Value = model.decide("inspection", include_str!("inspect.txt"), &input)?;
        let (decision, html) = match selection(&reply, page) {
            Ok(selection) => selection,
            Err(error) => {
                invalid_replies += 1;
                warn!(invalid_replies, %error, "Invalid page decision");
                ensure!(
                    invalid_replies <= 2,
                    "invalid page decision after feedback: {error}"
                );
                tools
                    .history
                    .push(json!({"invalid_reply": reply, "error": error.to_string()}));
                continue;
            }
        };
        debug!(
            records = decision.records.len(),
            links = decision.links.len(),
            action = decision.action.as_ref().map(Action::name).unwrap_or("none"),
            blocked = decision.blocked.is_some(),
            "Model decision received"
        );
        if input.get("archive_review").is_none() && !html.is_empty() {
            let fragments: Vec<_> = decision.records.iter().zip(&html)
                .map(|(record, html)| {
                    json!({"title": record.title, "refs": record.content, "selected_html": html})
                })
                .collect();
            info!(
                records = fragments.len(),
                "Requesting archive selection review"
            );
            input["archive_review"] = json!({"proposal":reply, "fragments":fragments});
            continue;
        }
        result
            .records
            .extend(decision.records.into_iter().zip(html));
        result.links.extend(decision.links);
        if let Some(reason) = decision.blocked.filter(|s| !s.trim().is_empty()) {
            result.blocked = Some(reason);
            break;
        }
        let Some(action) = decision.action else {
            if result.links.is_empty() && result.records.is_empty() {
                if page.script_shell {
                    result.blocked =
                        Some("the script shell yielded no accessible catalog data".into());
                } else if page.http_fallback
                    && !decision
                        .completion_evidence
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|quote| !quote.is_empty() && page.outline.contains(quote))
                {
                    result.blocked =
                        Some("HTTP fallback yielded no evidence of a completed search".into());
                }
            }
            break;
        };
        let _tool = info_span!("tool", name = action.name()).entered();
        if tools.already_called(&action) {
            warn!("Repeated tool call on this page");
            result.blocked = Some("the model repeated a tool call on the same observation".into());
            break;
        }
        info!("Running tool");
        let started = Instant::now();
        let next = match &action {
            Action::Render if page.generation.is_none() => catalog
                .browser_step(args, &page.url, None)
                .map(|p| (p, None)),
            Action::Render => Err(anyhow::anyhow!("already rendered; use observe")),
            Action::Observe
            | Action::Back
            | Action::Click { .. }
            | Action::Fill { .. }
            | Action::Scroll { .. }
            | Action::Login { .. }
                if page.generation.is_some() =>
            {
                catalog
                    .browser_step(args, &page.url, Some((&action, page)))
                    .map(|p| (p, None))
            }
            Action::Observe
            | Action::Back
            | Action::Click { .. }
            | Action::Fill { .. }
            | Action::Scroll { .. } => Err(anyhow::anyhow!("render this page first")),
            _ if page.generation.is_some() => Err(anyhow::anyhow!("use a rendered page operation")),
            Action::OpenJson { source, after } => {
                debug!(source, "Opening JSON from source");
                tools
                    .open_json(catalog, page, *source, after)
                    .map(|p| (p, None))
            }
            Action::ReadSource {
                source,
                find,
                offset,
            } => {
                debug!(
                    source,
                    offset,
                    text_search = find.is_some(),
                    "Reading source"
                );
                match tools.read(catalog, page, *source, find.as_deref(), *offset) {
                    Ok(observation) => {
                        debug!(
                            elapsed_ms = started.elapsed().as_millis(),
                            "Source read complete"
                        );
                        tools
                            .history
                            .push(json!({"call":action, "result":observation}));
                        continue;
                    }
                    Err(error) => Err(error),
                }
            }
            Action::GetData { endpoint, query } => tools
                .data_url(page, endpoint, query, feed)
                .and_then(|(url, feed)| Ok((catalog.data(&url)?, Some(feed)))),
            Action::Search { .. } | Action::Login { .. } => {
                catalog.act(&action, page, args).map(|next| (next, None))
            }
        };
        match next {
            Ok((next_page, feed)) => {
                debug!(url = %address(&next_page.url), elapsed_ms = started.elapsed().as_millis(), "Tool returned a page");
                result.next = Some((action, next_page, decision.context, feed));
                break;
            }
            Err(error) => {
                let reason = format!("{error:#}");
                warn!(%reason, elapsed_ms = started.elapsed().as_millis(), "Tool failed");
                if input["can_render"] == true && !catalog.can_render(&page.url) {
                    // Both the browser and the recovery GET failed for this branch.
                    result.blocked = Some(reason);
                    break;
                }
                tools
                    .history
                    .push(json!({"call":action, "result":{"error":reason}}));
            }
        }
    }
    Ok(result)
}

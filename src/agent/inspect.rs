//! Let the model inspect a single observation and act on each tool result.
use std::time::Instant;

use anyhow::{Context, Result, ensure};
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
fn selection(
    reply: &Value,
    page: &Page,
    expand_attachments: bool,
) -> Result<(Decision, Vec<String>)> {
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
        if expand_attachments {
            let links = record
                .attachment_links
                .as_ref()
                .context("return attachment_links for each record, using [] when there are none")?;
            for id in links {
                ensure!(
                    page.contains_link(&record.content, *id),
                    "attachment #{id} must be a same-origin link inside the selected content of {}",
                    record.title
                );
            }
        }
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
    let mut feed = feed.cloned();
    let mut http_fallback = page.http_fallback;
    input["sources"] = serde_json::to_value(&page.sources)?;
    let rendered = page.generation.is_some();
    input["rendered"] = json!(rendered);
    input["expand_attachments"] = json!(args.expand_attachments);
    input["script_shell"] = json!(page.script_shell);
    input["external_script_count"] = json!(page.external_scripts);
    input["available_link_ids"] = json!(page.links.keys().collect::<Vec<_>>());
    let mut invalid_replies = 0;
    let mut reminded_about_repeat = false;
    let mut unchanged_requests = 0;
    for turn in 1_u64.. {
        let _decision = info_span!("decision", turn).entered();
        let browser_available = catalog.can_render(&page.url);
        input["can_render"] = json!(!rendered && browser_available);
        input["tool_history"] = json!(tools.history);
        input["http_fallback"] = json!(http_fallback);
        input["feed_url"] = json!(feed);
        let reply: Value = model.decide("inspection", include_str!("inspect.txt"), &input)?;
        let (decision, html) = match selection(&reply, page, args.expand_attachments) {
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
                } else if http_fallback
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
            if reminded_about_repeat {
                result.blocked = Some(
                    "the model kept repeating tool calls after feedback on the same observation"
                        .into(),
                );
                break;
            }
            reminded_about_repeat = true;
            debug!("Reusing prior tool result and requesting a different action");
            tools.history.push(json!({"call":action, "result":{"already_called":true,
                "message":"Use the earlier result in tool_history and choose a different action or finish the branch."}}));
            continue;
        }
        info!("Running tool");
        let started = Instant::now();
        let next = match (&action, rendered) {
            (Action::Render, false) => catalog
                .browser_step(args, &page.url, None)
                .map(|p| (p, None)),
            (
                Action::Observe
                | Action::Back
                | Action::Click { .. }
                | Action::Fill { .. }
                | Action::Scroll { .. }
                | Action::Login { .. },
                true,
            ) => catalog
                .browser_step(args, &page.url, Some((&action, page)))
                .map(|p| (p, None)),
            (Action::OpenJson { source, after }, false) => {
                debug!(source, "Opening JSON from source");
                tools
                    .open_json(catalog, page, *source, after)
                    .map(|p| (p, None))
            }
            (
                Action::ReadSource {
                    source,
                    find,
                    offset,
                },
                false,
            ) => {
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
            (Action::GetData { endpoint, query }, false) => tools
                .data_url(page, endpoint, query, feed.as_ref())
                .and_then(|(url, feed)| Ok((catalog.data(&url)?, Some(feed)))),
            (Action::Search { .. } | Action::Login { .. }, false) => {
                catalog.act(&action, page, args).map(|next| (next, None))
            }
            (_, true) => Err(anyhow::anyhow!("use a rendered page operation")),
            (_, false) => Err(anyhow::anyhow!("render this page first")),
        };
        match next {
            Ok((next_page, next_feed)) => {
                debug!(url = %address(&next_page.url), elapsed_ms = started.elapsed().as_millis(), "Tool returned a page");
                if !rendered
                    && (next_page.http_fallback || matches!(action, Action::GetData { .. }))
                    && next_page.url == page.url
                    && next_page.document == page.document
                {
                    // The same HTTP document still owns these references and its source cache.
                    unchanged_requests += 1;
                    if unchanged_requests >= 3 {
                        result.blocked = Some(
                            "three navigation attempts returned the same HTTP document".into(),
                        );
                        break;
                    }
                    http_fallback |= next_page.http_fallback;
                    if next_feed.is_some() {
                        feed = next_feed;
                    }
                    tools
                        .history
                        .push(json!({"call":action, "result":{"unchanged":true}, "context":decision.context}));
                    debug!("Continuing inspection of unchanged HTTP document");
                    continue;
                }
                result.next = Some((action, next_page, decision.context, next_feed));
                break;
            }
            Err(error) => {
                let reason = format!("{error:#}");
                warn!(%reason, elapsed_ms = started.elapsed().as_millis(), "Tool failed");
                if browser_available && !catalog.can_render(&page.url) {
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

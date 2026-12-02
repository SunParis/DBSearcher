//! Let the model inspect a single observation and act on each tool result.
use anyhow::Result;
use serde_json::{Value, json};
use url::Url;

use super::protocol::{Action, Decision, Link, Record};
use crate::{
    catalog::{Catalog, Page, PageTools},
    config::Args,
    model::Model,
};

pub struct Inspection {
    pub records: Vec<Record>,
    pub links: Vec<Link>,
    pub blocked: Option<String>,
    pub next: Option<(Action, Page, String, Option<Url>)>,
}

/// Collect decisions against one immutable set of element IDs before changing pages.
pub fn inspect(
    model: &Model,
    catalog: &Catalog,
    args: &Args,
    page: &Page,
    mut input: Value,
    feed: Option<&Url>,
) -> Result<Inspection> {
    let mut tools = PageTools::default();
    let mut result = Inspection {
        records: vec![],
        links: vec![],
        blocked: None,
        next: None,
    };
    input["sources"] = serde_json::to_value(&page.sources)?;
    input["script_shell"] = json!(page.script_shell);
    input["feed_url"] = json!(feed);
    input["available_link_ids"] = json!(page.links.keys().collect::<Vec<_>>());
    let mut invalid_replies = 0;
    let mut reviewed_selection = false;
    loop {
        input["tool_history"] = json!(tools.history);
        let reply: Value = model.decide(include_str!("inspect.txt"), &input)?;
        let decision = match serde_json::from_value::<Decision>(reply.clone()) {
            Ok(decision) => decision,
            Err(error) => {
                // A source read has no effect on pending matches or the active page.
                let call = reply.get("action").unwrap_or(&reply).clone();
                if let Ok(action @ Action::ReadSource { .. }) = serde_json::from_value(call) {
                    Decision {
                        records: vec![],
                        links: vec![],
                        action: Some(action),
                        context: String::new(),
                        blocked: None,
                    }
                } else {
                    invalid_replies += 1;
                    anyhow::ensure!(
                        invalid_replies <= 2,
                        "invalid page decision after feedback: {error}"
                    );
                    tools.history.push(json!({"invalid_reply": reply, "error": format!("Return the full decision object with records, links, action, context, and blocked. {error}")}));
                    continue;
                }
            }
        };
        let validation = (|| -> Result<Vec<Value>> {
            for link in &decision.links {
                anyhow::ensure!(
                    page.links.contains_key(&link.id),
                    "#{} is not a navigable link on this page",
                    link.id
                );
            }
            decision.records.iter().map(|record| {
                anyhow::ensure!(!record.title.trim().is_empty() && !record.content.is_empty() && !record.evidence.trim().is_empty(),
                    "a record needs a title, content references, and match evidence");
                Ok(json!({"title":record.title, "refs":record.content, "selected_html":page.extract(&record.content)?}))
            }).collect()
        })();
        let previews = match validation {
            Ok(previews) => previews,
            Err(error) => {
                invalid_replies += 1;
                anyhow::ensure!(
                    invalid_replies <= 2,
                    "invalid page references after feedback: {error}"
                );
                tools
                    .history
                    .push(json!({"invalid_reply":reply,"error":error.to_string()}));
                continue;
            }
        };
        if !reviewed_selection && !previews.is_empty() {
            input["archive_review"] = json!({"proposal": reply, "fragments":previews});
            reviewed_selection = true;
            continue;
        }
        result.records.extend(decision.records);
        result.links.extend(decision.links);
        if let Some(reason) = decision.blocked.filter(|s| !s.trim().is_empty()) {
            result.blocked = Some(reason);
            break;
        }
        let Some(action) = decision.action else {
            if page.script_shell && result.links.is_empty() && result.records.is_empty() {
                result.blocked = Some("the script shell yielded no accessible catalog data".into());
            }
            break;
        };
        if !tools.claim(&action)? {
            result.blocked = Some("the model repeated a tool call on the same observation".into());
            break;
        }
        let next = match &action {
            Action::OpenJson { source, after } => tools
                .open_json(catalog, page, *source, after)
                .map(|p| (p, None)),
            Action::ReadSource {
                source,
                find,
                offset,
            } => {
                let response = tools.read(catalog, page, *source, find.as_deref(), *offset);
                let observation =
                    response.unwrap_or_else(|error| json!({"error":error.to_string()}));
                tools
                    .history
                    .push(json!({"call":action, "result":observation}));
                continue;
            }
            Action::GetData { endpoint, query } => tools
                .data_url(page, endpoint, query, feed)
                .and_then(|(url, feed)| Ok((catalog.visit(&url)?, Some(feed)))),
            Action::Search { .. } | Action::Login { .. } => {
                catalog.act(&action, page, args).map(|next| (next, None))
            }
        };
        match next {
            Ok((next_page, feed)) => {
                result.next = Some((action, next_page, decision.context, feed));
                break;
            }
            Err(error) => tools
                .history
                .push(json!({"call":action, "result":{"error":error.to_string()}})),
        }
    }
    Ok(result)
}

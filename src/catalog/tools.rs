//! Page-provided sources and read-only catalog requests available to the model.
use std::collections::{BTreeMap, HashMap, hash_map::Entry};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use url::{Position, Url};

use super::{Catalog, Page, structured};
use crate::{agent::Action, config::validate_http};

#[derive(Serialize)]
pub struct Source {
    pub label: String,
    #[serde(skip)]
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<Url>,
}

impl Source {
    pub fn linked(label: &str, url: Url) -> Self {
        Self {
            label: label.to_owned(),
            text: String::new(),
            url: Some(url),
        }
    }

    pub fn inline(label: String, text: String) -> Self {
        Self {
            label,
            text,
            url: None,
        }
    }
}

/// Observations and cached source files apply only to the page that declared them.
#[derive(Default)]
pub struct PageTools {
    pub history: Vec<Value>,
    cache: HashMap<u32, String>,
}

impl PageTools {
    pub fn already_called(&self, action: &Action) -> bool {
        let call = json!(action);
        self.history
            .iter()
            .any(|entry| entry.get("call") == Some(&call))
    }

    fn source<'a>(&'a mut self, catalog: &Catalog, page: &'a Page, source: u32) -> Result<&'a str> {
        let entry = page
            .sources
            .get(&source)
            .context("unknown source ID on this page")?;
        let Some(url) = &entry.url else {
            return Ok(&entry.text);
        };
        Ok(match self.cache.entry(source) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => slot.insert(catalog.source_text(url)?),
        })
    }

    pub fn open_json(
        &mut self,
        catalog: &Catalog,
        page: &Page,
        source: u32,
        after: &str,
    ) -> Result<Page> {
        let text = self.source(catalog, page, source)?;
        let (_, tail) = text
            .split_once(after)
            .context("marker not found in source")?;
        let value = serde_json::Deserializer::from_str(tail.trim_start())
            .into_iter::<Value>()
            .next()
            .context("no JSON after marker")?
            .context("marker must end immediately before a JSON array or object")?;
        ensure!(
            value.is_object() || value.is_array(),
            "expected a JSON object or array"
        );
        Page::parse(page.url.clone(), &structured::html(&value))
    }

    pub fn read(
        &mut self,
        catalog: &Catalog,
        page: &Page,
        source: u32,
        find: Option<&str>,
        offset: usize,
    ) -> Result<Value> {
        let text = self.source(catalog, page, source)?;
        let start = text
            .char_indices()
            .nth(offset)
            .map(|(i, _)| i)
            .unwrap_or(text.len());
        let tail = &text[start..];
        let find = find.filter(|s| !s.is_empty());
        let index = find.and_then(|needle| tail.find(needle));
        let (start, tail) = if let Some(index) = index {
            // Include surrounding code when a match is inside a minified bundle.
            let prefix = &tail[..index];
            let before = prefix
                .char_indices()
                .rev()
                .nth(300)
                .map(|(i, _)| i)
                .unwrap_or(0);
            (offset + prefix[..before].chars().count(), &tail[before..])
        } else {
            (offset, tail)
        };
        let end = tail
            .char_indices()
            .nth(6000)
            .map(|(i, _)| i)
            .unwrap_or(tail.len());
        let excerpt = &tail[..end];
        let next_offset = (end < tail.len()).then(|| start + excerpt.chars().count());
        let mut result = json!({"text":excerpt, "start":start, "next_offset":next_offset});
        if find.is_some() {
            result["matched"] = json!(index.is_some());
        }
        Ok(result)
    }

    pub fn data_url(
        &self,
        page: &Page,
        endpoint: &str,
        query: &BTreeMap<String, String>,
        previous_feed: Option<&Url>,
    ) -> Result<(Url, Url)> {
        let endpoint = endpoint.trim();
        ensure!(
            !endpoint.is_empty(),
            "supply the endpoint shown in the source"
        );
        let mut url = page.base.join(endpoint)?;
        validate_http(&url)?;
        ensure!(
            url.origin() == page.url.origin() && url.fragment().is_none(),
            "data endpoint must be on the catalog origin and have no fragment"
        );
        let feed = url.clone();
        let declared = self
            .history
            .iter()
            .filter_map(|entry| entry.pointer("/result/text")?.as_str())
            .any(|text| {
                declares(text, endpoint)
                    || declares(text, url.as_str())
                    || declares(text, &url[Position::BeforePath..])
            })
            || previous_feed == Some(&feed)
            || page.links.values().any(|link| link == &feed);
        ensure!(
            declared,
            "read the source containing the literal endpoint first, or reuse the supplied feed URL"
        );
        if !query.is_empty() {
            let fixed: Vec<_> = url
                .query_pairs()
                .filter(|(key, _)| !query.contains_key(key.as_ref()))
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();
            url.set_query(None);
            url.query_pairs_mut()
                .extend_pairs(fixed)
                .extend_pairs(query);
        }
        Ok((url, feed))
    }
}

// Accept a quoted URL, including the path before a query string in a URL template.
fn declares(source: &str, path: &str) -> bool {
    ['\'', '"', '`'].into_iter().any(|quote| {
        let prefix = format!("{quote}{path}");
        source.match_indices(&prefix).any(|(i, _)| {
            let rest = &source[i + prefix.len()..];
            rest.starts_with(quote) || rest.starts_with('?')
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn followup_request_uses_declared_path_and_encodes_cursor() {
        let url = Url::parse("https://catalog.test/reports/index").unwrap();
        let page = Page::parse(url, "<main>Reports</main>").unwrap();
        let tools = PageTools {
            history: vec![json!({"result": {"text":"fetch('../feed?kind=wet')"}})],
            ..Default::default()
        };
        let query = BTreeMap::from([("after".into(), "a&b +/".into())]);
        let (next, feed) = tools
            .data_url(&page, "../feed?kind=wet", &query, None)
            .unwrap();
        assert_eq!(
            next.as_str(),
            "https://catalog.test/feed?kind=wet&after=a%26b+%2B%2F"
        );
        let subsequent = PageTools::default()
            .data_url(&page, feed.as_str(), &query, Some(&feed))
            .unwrap();
        assert_eq!(subsequent.0, next);
    }

    #[test]
    fn data_tool_rejects_undeclared_paths_and_other_origins() {
        let url = Url::parse("https://catalog.test/start").unwrap();
        let page = Page::parse(url, "<main>Records</main>").unwrap();
        let tools = PageTools {
            history: vec![
                json!({"result": {"text":"fetch('/reports/items'); fetch('https://elsewhere.test/feed')"}}),
            ],
            ..Default::default()
        };
        for path in ["/reports", "/missing", "https://elsewhere.test/feed"] {
            assert!(tools.data_url(&page, path, &BTreeMap::new(), None).is_err());
        }
    }
}

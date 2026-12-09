//! Immutable HTML source, model-visible references and static archive fragments.
use std::{collections::BTreeMap, fmt::Write, ops::Range};

use anyhow::{Context, Result, ensure};
use ego_tree::NodeId;
use html5ever::{ParseOpts, parse_document, tendril::TendrilSink, tree_builder::TreeBuilderOpts};
use scraper::{ElementRef, Html, HtmlTreeSink, Node};
use serde_json::{Map, Value};
use url::Url;

use super::{structured, tools::Source};
use crate::config::validate_http;

pub struct Page {
    pub generation: Option<u64>,
    pub http_fallback: bool,
    browser_refs: BTreeMap<u32, u32>,
    pub url: Url,
    pub base: Url,
    pub title: String,
    pub outline: String,
    pub links: BTreeMap<u32, Url>,
    pub sources: BTreeMap<u32, Source>,
    pub script_shell: bool,
    pub external_scripts: usize,
    pub document: Html,
    controls: BTreeMap<u32, NodeId>,
    ranges: BTreeMap<u32, Range<usize>>,
    archive: String,
    serial: u32,
    has_content: bool,
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

impl Page {
    pub fn parse(url: Url, html: &str) -> Result<Self> {
        Self::build(url, html, None)
    }

    pub fn rendered(url: Url, html: &str, generation: u64) -> Result<Self> {
        Self::build(url, html, Some(generation))
    }

    pub fn browser_ref(&self, id: u32) -> Result<u32> {
        self.browser_refs
            .get(&id)
            .copied()
            .with_context(|| format!("unknown browser element #{id}"))
    }

    fn build(url: Url, html: &str, generation: Option<u64>) -> Result<Self> {
        let options = ParseOpts {
            tree_builder: TreeBuilderOpts {
                scripting_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let document = parse_document(HtmlTreeSink::new(Html::new_document()), options).one(html);
        let root = document.root_element();
        let base = root
            .descendent_elements()
            .find(|e| e.value().name() == "base" && e.attr("href").is_some())
            .and_then(|e| url.join(e.attr("href")?).ok())
            .unwrap_or_else(|| url.clone());
        let title = root
            .descendent_elements()
            .find(|e| e.value().name() == "title")
            .map(|e| e.text().collect::<String>())
            .unwrap_or_default();
        // Build from a borrowed document, then move it into the completed page.
        let mut page = Self {
            generation,
            http_fallback: false,
            browser_refs: BTreeMap::new(),
            url,
            base,
            title,
            document: Html::new_document(),
            outline: String::new(),
            links: BTreeMap::new(),
            sources: BTreeMap::new(),
            script_shell: false,
            external_scripts: 0,
            controls: BTreeMap::new(),
            ranges: BTreeMap::new(),
            archive: String::new(),
            serial: 0,
            has_content: false,
        };
        let mut structured_data = Vec::new();
        let mut scripts = false;
        for element in root.descendent_elements() {
            match element.value().name() {
                "script" => {
                    scripts = true;
                    if matches!(
                        element.attr("type"),
                        Some("application/json" | "application/ld+json")
                    ) && let Ok(data) =
                        serde_json::from_str::<Value>(&element.text().collect::<String>())
                    {
                        structured_data.push(data);
                    } else if let Some(src) = element.attr("src") {
                        if let Ok(url) = page.base.join(src)
                            && validate_http(&url).is_ok()
                        {
                            if url.origin() == page.url.origin() {
                                page.add_source(Source::linked("linked script", url));
                            } else {
                                page.external_scripts += 1;
                            }
                        }
                    } else {
                        let code = element.text().collect::<String>();
                        if !code.trim().is_empty() {
                            page.add_source(Source::inline("inline script".into(), code));
                        }
                    }
                }
                "link"
                    if element.attr("type").is_some_and(|mime| {
                        mime.eq_ignore_ascii_case("application/opensearchdescription+xml")
                    }) && element.attr("rel").is_some_and(|rel| {
                        rel.split_ascii_whitespace()
                            .any(|token| token.eq_ignore_ascii_case("search"))
                    }) =>
                {
                    if let Some(url) = element.attr("href").and_then(|v| page.base.join(v).ok())
                        && validate_http(&url).is_ok()
                        && url.origin() == page.url.origin()
                    {
                        page.add_source(Source::linked("OpenSearch description", url));
                    }
                }
                "link"
                    if matches!(
                        element.attr("type"),
                        Some("application/json" | "application/ld+json")
                    ) || element.attr("rel").is_some_and(|rel| {
                        rel.split_whitespace()
                            .any(|r| r.eq_ignore_ascii_case("next"))
                    }) =>
                {
                    page.capture(element, 0)?;
                }
                _ => {}
            }
        }
        if let Some(body) = root
            .descendent_elements()
            .find(|e| e.value().name() == "body")
        {
            page.capture(body, 0)?;
        }
        page.document = document;
        for data in structured_data {
            let fragment = Html::parse_fragment(&structured::html(&data));
            page.outline.push_str("Embedded JSON data\n");
            page.capture(fragment.root_element(), 0)?;
        }
        page.script_shell =
            (scripts || generation.is_some()) && !page.has_content && page.links.is_empty();
        Ok(page)
    }

    fn add_source(&mut self, source: Source) -> u32 {
        let id = self.sources.len() as u32 + 1;
        self.sources.insert(id, source);
        id
    }

    pub fn element(&self, id: u32) -> Result<ElementRef<'_>> {
        self.controls
            .get(&id)
            .and_then(|&id| self.document.tree.get(id))
            .and_then(ElementRef::wrap)
            .with_context(|| format!("unknown form control #{id}"))
    }

    pub fn extract(&self, ids: &[u32]) -> Result<String> {
        let mut ranges = Vec::new();
        for id in ids {
            let range = self
                .ranges
                .get(id)
                .with_context(|| format!("unknown record reference #{id}"))?;
            if !ranges.contains(&range) {
                ranges.push(range);
            }
        }
        Ok(ranges
            .iter()
            .filter(|r| {
                !ranges
                    .iter()
                    .any(|p| p != *r && p.start <= r.start && p.end >= r.end)
            })
            .map(|r| &self.archive[r.start..r.end])
            .collect::<Vec<_>>()
            .join("\n"))
    }

    pub fn contains_link(&self, selection: &[u32], link: u32) -> bool {
        self.links.contains_key(&link)
            && self.ranges.get(&link).is_some_and(|child| {
                selection
                    .iter()
                    .filter_map(|id| self.ranges.get(id))
                    .any(|parent| parent.start <= child.start && child.end <= parent.end)
            })
    }

    fn capture(&mut self, element: ElementRef<'_>, depth: usize) -> Result<()> {
        ensure!(
            depth < 512,
            "catalog HTML exceeds the supported nesting depth"
        );
        let tag = element.value().name();
        if matches!(
            tag,
            "script" | "style" | "template" | "meta" | "head" | "iframe" | "object"
        ) || element.attr("hidden").is_some()
            || element.attr("type") == Some("hidden")
        {
            return Ok(());
        }
        self.serial += 1;
        let id = self.serial;
        self.has_content |= matches!(tag, "input" | "select" | "textarea");
        let start = self.archive.len();
        let mut notes = Map::new();
        if self.generation.is_some()
            && let Some(reference) = element.attr("data-db-ref").and_then(|s| s.parse().ok())
        {
            self.browser_refs.insert(id, reference);
            if let Some(value) = element.attr("data-db-value") {
                notes.insert("value".into(), Value::from(value));
            }
            if element.attr("data-db-control").is_some() {
                notes.insert("interactive".into(), Value::Bool(true));
            }
        }
        for name in [
            "name",
            "type",
            "role",
            "aria-label",
            "placeholder",
            "alt",
            "datetime",
            "title",
            "method",
            "rel",
        ] {
            if let Some(value) = element.attr(name) {
                notes.insert(name.into(), Value::from(value));
            }
        }
        for name in ["disabled", "checked", "selected", "multiple"] {
            if element.attr(name).is_some() {
                notes.insert(name.into(), Value::Bool(true));
            }
        }
        if (tag == "option"
            || (tag == "input"
                && matches!(element.attr("type"), Some("submit" | "radio" | "checkbox"))))
            && let Some(value) = element.attr("value")
        {
            notes.insert("value".into(), Value::from(value));
        }
        if element.attr("onclick").is_some()
            || element.attr("onchange").is_some()
            || (tag == "button" && element.attr("type") == Some("button"))
        {
            notes.insert("script_control".into(), Value::Bool(true));
        }
        if self.generation.is_none() {
            if matches!(tag, "input" | "select" | "textarea" | "button") {
                self.controls.insert(id, element.id());
            }
            let attributes: Vec<_> = element
                .value()
                .attrs()
                .filter(|(name, _)| name.starts_with("data-") || name.starts_with("on"))
                .map(|(name, value)| format!("{name}={}", Value::from(value)))
                .collect();
            if !attributes.is_empty() {
                let source = self.add_source(Source::inline(
                    format!("attributes of #{id} {tag}"),
                    attributes.join("\n"),
                ));
                notes.insert("source".into(), Value::from(source));
            }
        }
        if let Some(dom_id) = element.attr("id") {
            notes.insert("id".into(), Value::from(dom_id));
        }
        let safe_tag = match tag {
            "article" | "section" | "main" | "header" | "footer" | "nav" | "aside" | "h1"
            | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "span" | "ul" | "ol" | "li"
            | "dl" | "dt" | "dd" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td"
            | "caption" | "blockquote" | "pre" | "code" | "b" | "strong" | "i" | "em" | "br"
            | "small" | "sup" | "sub" | "time" | "figure" | "figcaption" | "a" | "label" => tag,
            _ => "span",
        };
        write!(self.archive, "<{safe_tag}")?;
        if matches!(tag, "a" | "link")
            && let Some(href) = element.attr("href")
        {
            let link = self
                .base
                .join(href)
                .ok()
                .filter(|url| validate_http(url).is_ok());
            notes.insert("queueable".into(), Value::Bool(false));
            if let Some(url) = link {
                write!(self.archive, " href=\"{}\"", escape(url.as_str()))?;
                if tag == "a"
                    && let Some(name) = element.attr("download")
                {
                    write!(self.archive, " download=\"{}\"", escape(name))?;
                    notes.insert("download".into(), Value::from(name));
                }
                notes.insert("href".into(), Value::from(url.as_str()));
                if url.origin() == self.url.origin()
                    && !href.trim().is_empty()
                    && (self.generation.is_some() || !href.trim().starts_with('#'))
                {
                    self.links.insert(id, url);
                    notes.insert("queueable".into(), Value::Bool(true));
                }
            }
        }
        if tag == "time"
            && let Some(date) = element.attr("datetime")
        {
            write!(self.archive, " datetime=\"{}\"", escape(date))?;
        }
        self.archive.push('>');
        if tag == "img"
            && let Some(alt) = element.attr("alt")
        {
            self.has_content |= !alt.trim().is_empty();
            self.archive.push_str(&escape(alt));
        }
        let indent = " ".repeat(depth);
        write!(self.outline, "{indent}#{id} {tag}")?;
        if !notes.is_empty() {
            write!(self.outline, " {}", Value::Object(notes))?;
        }
        self.outline.push('\n');
        for node in element.children() {
            if let Node::Text(text) = node.value() {
                self.archive.push_str(&escape(text));
                let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !words.is_empty() {
                    self.has_content = true;
                    writeln!(self.outline, "{indent} {words}")?;
                }
            } else if let Some(child) = ElementRef::wrap(node) {
                self.capture(child, depth + 1)?;
            }
        }
        if safe_tag != "br" {
            write!(self.archive, "</{safe_tag}>")?;
        }
        self.ranges.insert(id, start..self.archive.len());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_fallback_links_and_embedded_records_remain_accessible() {
        let url = Url::parse("https://catalog.test/start").unwrap();
        let source = r#"<head><base href="/reports/"><link rel="alternate" type="application/json" href="feed"></head>
            <body><noscript><a href="page2">Page two</a></noscript>
            <script type="application/json">[{"title":"A & B","text":"<unsafe>","url":"one"}]</script></body>"#;
        let page = Page::parse(url, source).unwrap();
        let paths = page
            .links
            .values()
            .map(|url| url.path())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["/reports/feed", "/reports/page2", "/reports/one"]);
        let article = page
            .outline
            .lines()
            .map(str::trim)
            .find(|line| line.ends_with(" article"))
            .unwrap();
        let id = article[1..]
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let html = page.extract(&[id, id]).unwrap();
        assert!(html.contains("A &amp; B") && html.contains("&lt;unsafe&gt;"));
        assert_eq!(html.matches("<article>").count(), 1);
        assert!(!html.contains("Page two"));
    }
}

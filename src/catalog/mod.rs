//! Fetch and navigate catalog representations within one cookie-backed HTTP session.
mod forms;
mod page;
mod structured;
mod tools;
pub use tools::PageTools;

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Method, Proxy,
    blocking::{Client, Response},
    header::CONTENT_TYPE,
    redirect::Policy,
};
use tracing::debug;
use url::Url;

use crate::{
    agent::Action,
    config::{Args, validate_http},
    diagnostics::address,
};
pub use page::Page;

pub struct Catalog {
    client: Client,
    origin: url::Origin,
}

impl Catalog {
    pub fn new(args: &Args) -> Result<Self> {
        let origin = args.url.origin();
        let scope = origin.clone();
        // Check every hop, including 307/308 redirects that would replay a login body.
        let policy = Policy::custom(move |attempt| {
            if attempt.url().origin() != scope || validate_http(attempt.url()).is_err() {
                attempt.error("catalog redirect left the configured origin")
            } else if attempt.previous().len() >= 10 {
                attempt.error("too many catalog redirects")
            } else {
                attempt.follow()
            }
        });
        let mut client = Client::builder()
            .cookie_store(true)
            .redirect(policy)
            .timeout(Duration::from_secs(60))
            .user_agent(concat!("DBSearcher/", env!("CARGO_PKG_VERSION")));
        if let Some(proxy) = &args.proxy {
            client = client.proxy(Proxy::all(proxy.as_str())?);
        }
        Ok(Self {
            client: client.build()?,
            origin,
        })
    }

    fn source_text(&self, url: &Url) -> Result<String> {
        let response = self.send(Method::GET, url.clone(), &[])?;
        let mime = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        ensure!(
            !mime.starts_with("text/html"),
            "source request returned an HTML page"
        );
        Ok(response.text().map_err(reqwest::Error::without_url)?)
    }

    pub fn visit(&self, url: &Url) -> Result<Page> {
        self.fetch(Method::GET, url.clone(), &[])
    }

    pub fn act(&self, action: &Action, page: &Page, args: &Args) -> Result<Page> {
        let submission = forms::submission(page, action, args)?;
        self.fetch(submission.method, submission.url, &submission.fields)
    }

    fn fetch(&self, method: Method, url: Url, fields: &[(String, String)]) -> Result<Page> {
        let response = self.send(method, url, fields)?;
        let media_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|s| s.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let mut url = response.url().clone();
        url.set_fragment(None);
        if media_type == "application/json" || media_type.ends_with("+json") {
            let json = response
                .json()
                .map_err(reqwest::Error::without_url)
                .context("reading catalog JSON")?;
            return Page::parse(url, &structured::html(&json));
        }
        if !matches!(
            media_type.as_str(),
            "" | "text/html" | "application/xhtml+xml"
        ) {
            bail!("unsupported catalog content type {media_type}");
        }
        Page::parse(url, &response.text().map_err(reqwest::Error::without_url)?)
    }

    fn send(&self, method: Method, mut url: Url, fields: &[(String, String)]) -> Result<Response> {
        validate_http(&url)?;
        ensure!(
            url.origin() == self.origin,
            "catalog action left the configured origin"
        );
        if method == Method::GET && !fields.is_empty() {
            url.query_pairs_mut().extend_pairs(fields);
        }
        let target = address(&url);
        debug!(%method, url = %target, "Sending catalog request");
        let start = Instant::now();
        let request = if method == Method::POST {
            self.client.post(url).form(fields)
        } else {
            self.client.get(url)
        };
        let response = request
            .send()
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("catalog {method} {target}"))?;
        debug!(%method, url = %address(response.url()), status = response.status().as_u16(),
            headers_ms = start.elapsed().as_millis(), "Received catalog headers");
        response
            .error_for_status()
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("catalog {method} {target}"))
    }
}

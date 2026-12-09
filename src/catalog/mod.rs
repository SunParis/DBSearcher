//! Fetch and navigate catalog representations within one cookie-backed HTTP session.
mod cookies;
pub use cookies::SessionCookie;
mod forms;
mod page;
mod structured;
mod tools;
pub use tools::PageTools;

use std::time::{Duration, Instant};
use std::{collections::HashSet, sync::Arc};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Method, Proxy,
    blocking::{Client, RequestBuilder, Response},
    header::CONTENT_TYPE,
    redirect::Policy,
};
use tracing::{debug, info, warn};
use url::Url;

use crate::{
    agent::Action,
    browser::Browser,
    config::{Args, validate_http},
    diagnostics::{address, capture, log_error_body},
};
pub use page::Page;

pub struct Catalog {
    client: Client,
    attachment_client: Option<Client>,
    cookies: Arc<reqwest_cookie_store::CookieStoreMutex>,
    browser: Option<Browser>,
    cookies_before_http: Option<Vec<serde_json::Value>>,
    origin: url::Origin,
    browser_unavailable: bool,
    http_only_pages: HashSet<Url>,
}

impl Catalog {
    pub fn new(args: &Args) -> Result<Self> {
        let origin = args.url.origin();
        let cookies = Arc::new(reqwest_cookie_store::CookieStoreMutex::default());
        let build_client = |scope: Option<url::Origin>| -> Result<Client> {
            // Catalog redirects can replay a login POST. Attachment requests only use GET.
            let send_referer = scope.is_some();
            let policy = Policy::custom(move |attempt| {
                if validate_http(attempt.url()).is_err() {
                    attempt.error("invalid HTTP redirect target")
                } else if scope
                    .as_ref()
                    .is_some_and(|origin| *origin != attempt.url().origin())
                {
                    attempt.error("catalog redirect left the configured origin")
                } else if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else {
                    attempt.follow()
                }
            });
            let mut client = Client::builder()
                .cookie_provider(cookies.clone())
                .redirect(policy)
                .referer(send_referer)
                .timeout(Duration::from_secs(60))
                .user_agent(concat!("DBSearcher/", env!("CARGO_PKG_VERSION")));
            if let Some(proxy) = &args.proxy {
                client = client.proxy(Proxy::all(proxy.as_str())?);
            }
            Ok(client.build()?)
        };
        let client = build_client(Some(origin.clone()))?;
        let attachment_client = args
            .expand_attachments
            .then(|| build_client(None))
            .transpose()?;
        let browser_unavailable = !Browser::available(&args.chromium);
        if browser_unavailable {
            info!(executable = %args.chromium.display(), "Chromium unavailable; using HTTP catalog tools");
        }
        Ok(Self {
            client,
            attachment_client,
            cookies,
            browser: None,
            cookies_before_http: None,
            origin,
            browser_unavailable,
            http_only_pages: HashSet::new(),
        })
    }

    fn source_text(&self, url: &Url) -> Result<String> {
        let response = self.send(Method::GET, url.clone(), &[])?;
        let returned_html = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|mime| mime.starts_with("text/html"));
        let text = response.text().map_err(reqwest::Error::without_url)?;
        capture("source", url, &text);
        ensure!(!returned_html, "source request returned an HTML page");
        Ok(text)
    }

    pub fn can_render(&self, url: &Url) -> bool {
        !self.browser_unavailable && !self.http_only_pages.contains(url)
    }

    pub fn cookies(&self, url: &Url) -> Result<Vec<serde_json::Value>> {
        cookies::export(&self.cookies, url)
    }

    fn rendered(
        &mut self,
        args: &Args,
        url: &Url,
        action: Option<(&Action, &Page)>,
    ) -> Result<Page> {
        let updates = if let Some(before) = self.cookies_before_http.take() {
            cookies::changes(before, self.cookies(&args.url)?)
        } else if self.browser.is_none() {
            self.cookies(&args.url)?
        } else {
            Vec::new()
        };
        let browser = match self.browser {
            Some(ref mut browser) => browser,
            None => self
                .browser
                .insert(Browser::launch(args).inspect_err(|error| {
                    self.browser_unavailable |= crate::config::missing_executable(error);
                })?),
        };
        browser.set_cookies(updates)?;
        let page = match action {
            Some((action, page)) => browser.act(action, page, args)?,
            None => browser.visit(url)?,
        };
        cookies::import(&self.cookies, &args.url, browser.cookies()?)?;
        Ok(page)
    }

    /// Revisit by GET on failure. A click, form submission or login is never replayed.
    pub fn browser_step(
        &mut self,
        args: &Args,
        url: &Url,
        action: Option<(&Action, &Page)>,
    ) -> Result<Page> {
        ensure!(
            self.can_render(url),
            "Chromium unavailable for this page; use HTTP tools"
        );
        match self.rendered(args, url, action) {
            Ok(page) => Ok(page),
            Err(error) => {
                self.http_only_pages.insert(url.clone());
                self.browser = None;
                warn!(url = %address(url), reason = %format_args!("{error:#}"), "Chromium failed; falling back to HTTP GET");
                let mut page = self
                    .data(url)
                    .context("HTTP fallback after Chromium failure")?;
                self.http_only_pages.insert(page.url.clone());
                page.http_fallback = true;
                Ok(page)
            }
        }
    }

    pub fn visit(&mut self, url: &Url, args: &Args, from_browser: bool) -> Result<Page> {
        if from_browser && self.can_render(url) {
            self.browser_step(args, url, None)
        } else {
            if self.browser.is_some() && self.cookies_before_http.is_none() {
                self.cookies_before_http = Some(self.cookies(&args.url)?);
            }
            let mut page = self.data(url)?;
            page.http_fallback = from_browser;
            Ok(page)
        }
    }

    pub fn data(&self, url: &Url) -> Result<Page> {
        self.fetch(Method::GET, url.clone(), &[])
    }

    pub fn attachment(&self, url: &Url) -> Result<Response> {
        validate_http(url)?;
        let client = self
            .attachment_client
            .as_ref()
            .context("attachment downloads are disabled")?;
        Self::execute(client.get(url.clone()), &Method::GET, url)
    }

    pub fn act(&self, action: &Action, page: &Page, args: &Args) -> Result<Page> {
        let submission = forms::submission(page, action, args)?;
        self.fetch(submission.method, submission.url, &submission.fields)
    }

    fn fetch(&self, method: Method, url: Url, fields: &[(String, String)]) -> Result<Page> {
        // The fragment identifies a client-side route and is absent from the HTTP request.
        let fragment = url.fragment().map(str::to_owned);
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
        if url.fragment().is_none() {
            url.set_fragment(fragment.as_deref());
        }
        if media_type == "application/json" || media_type.ends_with("+json") {
            let bytes = response.bytes().map_err(reqwest::Error::without_url)?;
            if tracing::enabled!(tracing::Level::DEBUG) {
                capture("http_json", &url, &String::from_utf8_lossy(&bytes));
            }
            let json = serde_json::from_slice(&bytes).context("reading catalog JSON")?;
            return Page::parse(url, &structured::html(&json));
        }
        if !matches!(
            media_type.as_str(),
            "" | "text/html" | "application/xhtml+xml"
        ) {
            bail!("unsupported catalog content type {media_type}");
        }
        let html = response.text().map_err(reqwest::Error::without_url)?;
        capture("http_html", &url, &html);
        Page::parse(url, &html)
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
        let request = if method == Method::POST {
            self.client.post(url.clone()).form(fields)
        } else {
            self.client.get(url.clone())
        };
        Self::execute(request, &method, &url)
    }

    fn execute(request: RequestBuilder, method: &Method, url: &Url) -> Result<Response> {
        let target = address(url);
        debug!(%method, url = %target, "Sending catalog request");
        let start = Instant::now();
        let response = request
            .send()
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("catalog {method} {target}"))?;
        debug!(%method, url = %address(response.url()), status = response.status().as_u16(),
            headers_ms = start.elapsed().as_millis(), "Received catalog headers");
        if let Err(error) = response.error_for_status_ref() {
            log_error_body(response);
            return Err(error.without_url()).with_context(|| format!("catalog {method} {target}"));
        }
        Ok(response)
    }
}

//! Render a catalog in one temporary Chromium profile and operate on observed elements.
mod cdp;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};
use url::Url;

use crate::{
    agent::Action,
    catalog::Page,
    config::{Args, validate_http},
};
use cdp::Tab;

pub struct Browser {
    tab: Tab,
    origin: String,
    world: i64,
    generation: u64,
}

impl Browser {
    pub fn launch(args: &Args, cookies: Vec<Value>) -> Result<Self> {
        let mut tab = Tab::launch(&args.chromium, args.url.origin(), args.proxy.as_ref())?;
        if !cookies.is_empty() {
            tab.call("Network.setCookies", json!({"cookies":cookies}))?;
        }
        Ok(Self {
            tab,
            origin: args.url.origin().ascii_serialization(),
            world: 0,
            generation: 0,
        })
    }

    pub fn visit(&mut self, url: &Url) -> Result<Page> {
        validate_http(url)?;
        ensure!(
            url.origin().ascii_serialization() == self.origin,
            "navigation left the configured origin"
        );
        let response = self.tab.call("Page.navigate", json!({"url":url}))?;
        if let Some(reason) = response["errorText"].as_str() {
            bail!("browser navigation failed: {reason}");
        }
        self.observe()
    }

    pub fn observe(&mut self) -> Result<Page> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let script = format!("({})({})", include_str!("snapshot.js"), json!(self.origin));
        let value = loop {
            let world = self.tab.world()?;
            match self.tab.evaluate(world, &script) {
                Ok(value) => {
                    self.world = world;
                    break value;
                }
                Err(error)
                    if Instant::now() < deadline
                        && (error.to_string().contains("context")
                            || error.to_string().contains("no body yet")) =>
                {
                    thread::sleep(Duration::from_millis(100));
                }
                Err(error) => return Err(error),
            }
        };
        #[derive(Deserialize)]
        struct Snapshot {
            url: Url,
            html: String,
        }
        let snapshot: Snapshot = serde_json::from_value(value)?;
        validate_http(&snapshot.url)?;
        ensure!(
            snapshot.url.origin().ascii_serialization() == self.origin,
            "browser left the configured origin"
        );
        self.generation += 1;
        Page::rendered(snapshot.url, &snapshot.html, self.generation)
    }

    pub fn act(&mut self, action: &Action, page: &Page, args: &Args) -> Result<Page> {
        ensure!(
            page.generation == Some(self.generation),
            "stale browser observation"
        );
        let mut call = json!(action);
        let mut credentials = Value::Null;
        for field in ["id", "username", "password", "submit"] {
            if let Some(id) = call[field].as_u64() {
                call[field] = json!(page.browser_ref(u32::try_from(id)?)?);
            }
        }
        match action {
            Action::Observe => return self.observe(),
            Action::Back => {
                let history = self.tab.call("Page.getNavigationHistory", json!({}))?;
                let current = history["currentIndex"]
                    .as_u64()
                    .context("missing browser history")? as usize;
                let entry = current
                    .checked_sub(1)
                    .and_then(|n| history["entries"].get(n))
                    .context("no previous catalog page")?;
                let url = Url::parse(entry["url"].as_str().context("invalid history URL")?)?;
                ensure!(
                    url.origin().ascii_serialization() == self.origin,
                    "no previous catalog page"
                );
                self.tab.call(
                    "Page.navigateToHistoryEntry",
                    json!({"entryId":entry["id"]}),
                )?;
                return self.observe();
            }
            Action::Login { .. } => {
                ensure!(
                    args.username.is_some() && args.password.is_some(),
                    "catalog credentials unavailable"
                );
                credentials = json!([args.username, args.password]);
            }
            _ => {}
        }
        let script = format!(
            "({})({call},{},{credentials})",
            include_str!("interact.js"),
            json!(page.url)
        );
        self.tab.evaluate(self.world, &script)?;
        self.observe()
    }

    /// Include path-scoped cookies even when they do not apply to the current URL.
    pub fn cookies(&mut self) -> Result<Vec<crate::catalog::SessionCookie>> {
        let reply = self.tab.call("Storage.getCookies", json!({}))?;
        Ok(serde_json::from_value(reply["cookies"].clone())?)
    }
}

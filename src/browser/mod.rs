//! Browser operations restricted to elements observed in the current page.
mod driver;

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::agent::Action;
use crate::config::Args;
use driver::Driver;

#[derive(Deserialize)]
pub struct Page {
    pub url: Url,
    pub title: String,
    pub outline: String,
    pub links: BTreeMap<u32, Url>,
}

pub struct Browser {
    driver: Driver,
}

impl Browser {
    pub fn launch(proxy: Option<&Url>) -> Result<Self> {
        Ok(Self {
            driver: Driver::start(proxy)?,
        })
    }

    pub fn visit(&self, url: &Url) -> Result<()> {
        self.driver.post("/url", json!({"url":url}))?;
        Ok(())
    }

    fn execute(&self, script: &str, args: Value) -> Result<Value> {
        self.driver
            .post("/execute/sync", json!({"script":script,"args":args}))
    }

    pub fn observe(&self, origin: &Url) -> Result<Page> {
        self.driver.post(
            "/execute/async",
            json!({"script":include_str!("settle.js"),"args":[]}),
        )?;
        let value = self.execute(
            include_str!("snapshot.js"),
            json!([origin.origin().ascii_serialization()]),
        )?;
        let page: Page = serde_json::from_value(value).context("decoding the catalog page")?;
        ensure!(
            page.url.origin() == origin.origin(),
            "the page left the catalog origin"
        );
        ensure!(
            page.links
                .values()
                .all(|url| url.origin() == origin.origin()
                    && url.username().is_empty()
                    && url.password().is_none()),
            "invalid catalog link in snapshot"
        );
        Ok(page)
    }

    pub fn extract(&self, ids: &[u32]) -> Result<String> {
        let value = self.execute(include_str!("extract.js"), json!([ids]))?;
        serde_json::from_value(value).context("reading record HTML")
    }

    pub fn act(&self, action: &Action, page: &Page, args: &Args) -> Result<()> {
        let credentials = if matches!(action, Action::Login { .. }) {
            ensure!(
                args.username.is_some() && args.password.is_some(),
                "the catalog requires a login; supply the username and password"
            );
            json!([args.username, args.password])
        } else {
            Value::Null
        };
        self.execute(
            include_str!("interact.js"),
            json!([action, page.url, credentials]),
        )?;
        Ok(())
    }
}

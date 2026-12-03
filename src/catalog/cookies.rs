//! Exchange catalog session cookies between HTTP, Chromium and SingleFile.
use anyhow::{Result, anyhow};
use reqwest_cookie_store::{CookieStore, CookieStoreMutex};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

pub fn export(store: &CookieStoreMutex, url: &Url) -> Result<Vec<Value>> {
    let jar = store
        .lock()
        .map_err(|_| anyhow!("cookie store unavailable"))?;
    Ok(jar.iter_unexpired().filter(|c| c.domain.matches(url)).map(|c| {
        let mut params = json!({"name":c.name(), "value":c.value(), "url":url.origin().ascii_serialization(),
            "path":&*c.path, "secure":c.secure().unwrap_or(false), "httpOnly":c.http_only().unwrap_or(false)});
        if let cookie_store::CookieDomain::Suffix(domain) = &c.domain { params["domain"] = format!(".{domain}").into(); }
        if let cookie_store::CookieExpiration::AtUtc(time) = c.expires { params["expires"] = time.unix_timestamp().into(); }
        if let Some(site) = c.same_site() { params["sameSite"] = site.to_string().into(); }
        params
    }).collect())
}

/// Replay HTTP changes when returning to a live browser. Expired entries remove cookies.
pub fn changes(before: Vec<Value>, after: Vec<Value>) -> Vec<Value> {
    let mut changes = Vec::new();
    for old in &before {
        if !after.iter().any(|new| {
            ["name", "domain", "path"]
                .iter()
                .all(|&key| old[key] == new[key])
        }) {
            let mut expired = old.clone();
            expired["expires"] = json!(1);
            changes.push(expired);
        }
    }
    changes.extend(after.into_iter().filter(|cookie| !before.contains(cookie)));
    changes
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: Option<String>,
    expires: f64,
}

pub fn import(store: &CookieStoreMutex, url: &Url, cookies: Vec<SessionCookie>) -> Result<()> {
    let mut jar = CookieStore::default();
    for c in cookies {
        let host = url.host_str().unwrap_or_default();
        let suffix = c.domain.strip_prefix('.');
        if host != c.domain
            && !suffix.is_some_and(|domain| host == domain || host.ends_with(&c.domain))
        {
            continue;
        }
        let mut header = format!("{}={}; Path={}", c.name, c.value, c.path);
        if suffix.is_some() {
            header.push_str(&format!("; Domain={}", c.domain));
        }
        if c.secure {
            header.push_str("; Secure");
        }
        if c.http_only {
            header.push_str("; HttpOnly");
        }
        if let Some(site) = c.same_site {
            header.push_str(&format!("; SameSite={site}"));
        }
        if c.expires >= 0.0 {
            header.push_str(&format!(
                "; Max-Age={}",
                c.expires as i64 - chrono::Utc::now().timestamp()
            ));
        }
        let _ = jar.parse(&header, url);
    }
    *store
        .lock()
        .map_err(|_| anyhow!("cookie store unavailable"))? = jar;
    Ok(())
}

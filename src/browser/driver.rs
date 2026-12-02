//! Ownership of one local ChromeDriver process and its temporary browser session.
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use url::Url;

pub struct Driver {
    process: Child,
    client: Client,
    session: String,
}

impl Driver {
    pub fn start(proxy: Option<&Url>) -> Result<Self> {
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(90))
            .build()?;
        let child = Command::new("chromedriver")
            .arg("--port=0")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("install chromedriver and a matching Chromium or Chrome browser on PATH")?;
        let mut driver = Self {
            process: child,
            client,
            session: String::new(),
        };
        let stdout = driver
            .process
            .stdout
            .take()
            .context("reading driver startup")?;
        let mut port = None;
        for line in BufReader::new(stdout).lines() {
            let line = line?;
            if let Some(value) = line.strip_prefix("ChromeDriver was started successfully on port ")
            {
                port = Some(value.trim_end_matches('.').parse::<u16>()?);
                break;
            }
        }
        let url = format!(
            "http://127.0.0.1:{}/session",
            port.context("ChromeDriver failed to start")?
        );
        let mut args = vec![
            "--headless".to_owned(),
            "--disable-background-networking".to_owned(),
            "--disable-dev-shm-usage".to_owned(),
            "--window-size=1440,1000".to_owned(),
        ];
        if let Some(proxy) = proxy {
            args.push(format!(
                "--proxy-server={}",
                proxy.as_str().trim_end_matches('/')
            ));
        }
        let capabilities = json!({"capabilities":{"alwaysMatch":{
            "browserName":"chrome",
            "goog:chromeOptions":{"args":args,"prefs":{
                "credentials_enable_service":false,"profile.password_manager_enabled":false,
                "download_restrictions":3
            }},
            "timeouts":{"pageLoad":60000,"script":15000}
        }}});
        let value = driver.call(Method::POST, &url, Some(capabilities))?;
        let id = value["sessionId"]
            .as_str()
            .context("missing browser session ID")?;
        driver.session = format!("{url}/{id}");
        Ok(driver)
    }

    pub fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.call(Method::POST, &format!("{}{path}", self.session), Some(body))
    }

    fn call(&self, method: Method, url: &str, body: Option<Value>) -> Result<Value> {
        let mut request = self.client.request(method, url);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().context("contacting local ChromeDriver")?;
        let status = response.status();
        let mut reply: Value = response.json().context("decoding ChromeDriver response")?;
        let value = reply["value"].take();
        if !status.is_success() {
            let kind = value["error"].as_str().unwrap_or("unknown error");
            let message = value["message"]
                .as_str()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("");
            bail!("ChromeDriver {kind}: {message}");
        }
        Ok(value)
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if !self.session.is_empty() {
            let _ = self
                .client
                .delete(&self.session)
                .timeout(Duration::from_secs(5))
                .send();
        }
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

//! OpenAI-compatible Chat Completions transport and retry policy.
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{StatusCode, blocking::Client, redirect::Policy};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tracing::{debug, info, info_span, warn};
use url::Url;

use crate::{config::validate_http, diagnostics::address};

const RETRIES: u32 = 10;

#[derive(Deserialize)]
struct Config {
    llm: Settings,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Settings {
    url: Url,
    api_key: String,
    model_name: String,
    effort: String,
}

pub struct Model {
    client: Client,
    settings: Settings,
}

impl Model {
    pub fn open(path: &Path) -> Result<Self> {
        let raw =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        // TOML parse errors can quote the original line, including an API key.
        let Config { mut llm } = toml::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("invalid model configuration; see examples/llm.toml"))?;
        validate_http(&llm.url)?;
        ensure!(
            [&llm.api_key, &llm.model_name, &llm.effort]
                .iter()
                .all(|s| !s.trim().is_empty()),
            "api-key, model-name and effort must be nonempty"
        );
        let path = llm.url.path().trim_end_matches('/');
        let endpoint = if path.is_empty() {
            "/v1/chat/completions".to_owned()
        } else if path.ends_with("/chat/completions") {
            path.to_owned()
        } else {
            format!("{path}/chat/completions")
        };
        llm.url.set_path(&endpoint);
        let client = Client::builder()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .build()?;
        debug!(model = %llm.model_name, endpoint = %address(&llm.url), effort = %llm.effort, "Model configured");
        Ok(Self {
            client,
            settings: llm,
        })
    }

    pub fn decide<T: DeserializeOwned>(
        &self,
        phase: &str,
        system: &str,
        input: &Value,
    ) -> Result<T> {
        let _phase = info_span!("model", phase).entered();
        info!("Waiting for model response");
        let mut messages = vec![
            json!({"role":"system", "content":system}),
            json!({"role":"user", "content":input.to_string()}),
        ];
        let raw = self.completion(&messages)?;
        match serde_json::from_str(&raw) {
            Ok(result) => Ok(result),
            Err(error) => {
                warn!(
                    line = error.line(),
                    column = error.column(),
                    "Model reply failed JSON validation; requesting correction"
                );
                messages.push(json!({"role":"assistant","content":raw}));
                messages.push(json!({"role":"user","content":format!("JSON validation failed: {error}. Return only the complete JSON object specified by the system instructions.")}));
                serde_json::from_str(&self.completion(&messages)?)
                    .context("invalid JSON after model feedback")
            }
        }
    }

    fn completion(&self, messages: &[Value]) -> Result<String> {
        let bytes = self.request(&json!({
            "model": self.settings.model_name, "reasoning_effort": self.settings.effort,
            "messages": messages
        }))?;
        let response: Value =
            serde_json::from_slice(&bytes).context("invalid API response JSON")?;
        let choice = &response["choices"][0];
        let content = choice["message"]["content"]
            .as_str()
            .context("missing model response text")?
            .trim();
        let json_text = content
            .strip_prefix("```json")
            .or_else(|| content.strip_prefix("```"))
            .and_then(|s| s.strip_suffix("```"))
            .unwrap_or(content);
        Ok(json_text.trim().to_owned())
    }

    fn request(&self, body: &Value) -> Result<Vec<u8>> {
        let mut retry = 0_u32;
        loop {
            let start = Instant::now();
            debug!(attempt = retry + 1, "Sending model request");
            let result = self
                .client
                .post(self.settings.url.clone())
                .bearer_auth(&self.settings.api_key)
                .json(body)
                .send();
            let mut delay = Duration::from_secs(1 << retry.min(4));
            let problem = match result {
                Ok(resp) if resp.status().is_success() => match resp.bytes() {
                    Ok(bytes) => {
                        debug!(
                            attempt = retry + 1,
                            elapsed_ms = start.elapsed().as_millis(),
                            bytes = bytes.len(),
                            "Received model response"
                        );
                        return Ok(bytes.to_vec());
                    }
                    Err(err) => anyhow::Error::from(err.without_url()),
                },
                Ok(resp) => {
                    let status = resp.status();
                    if !transient(status) {
                        bail!(
                            "model endpoint returned HTTP {status}; check the endpoint, key, model and effort"
                        );
                    }
                    if let Some(seconds) = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        delay = Duration::from_secs(seconds);
                    }
                    anyhow::anyhow!("HTTP {status}")
                }
                Err(err) if err.is_builder() => return Err(err.without_url().into()),
                Err(err) => anyhow::Error::from(err.without_url()),
            };
            ensure!(
                retry < RETRIES,
                "model connection failed after {RETRIES} retries ({problem:#})"
            );
            retry += 1;
            warn!(problem = %format_args!("{problem:#}"), retry, max_retries = RETRIES, delay_s = delay.as_secs(),
                elapsed_ms = start.elapsed().as_millis(), "Retrying model request");
            thread::sleep(delay);
        }
    }
}

fn transient(status: StatusCode) -> bool {
    status.is_server_error()
        || matches!(
            status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
        )
}

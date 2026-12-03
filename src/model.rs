//! OpenAI-compatible Chat Completions transport and retry policy.
use std::{
    cell::Cell,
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

use crate::{
    config::validate_http,
    diagnostics::{address, log_error_body, read_error_body},
};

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
    json_object: Cell<bool>,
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
            json_object: Cell::new(true),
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
        match parse_reply(&raw) {
            Ok(result) => Ok(result),
            Err(error) => {
                warn!(
                    kind = ?error.classify(),
                    reason = (!error.is_data()).then(|| error.to_string()),
                    line = error.line(),
                    column = error.column(),
                    "Model reply failed JSON validation; requesting correction"
                );
                messages.push(json!({"role":"assistant","content":raw}));
                messages.push(json!({"role":"user","content":format!("JSON validation failed: {error}. Return only the complete JSON object specified by the system instructions.")}));
                parse_reply(&self.completion(&messages)?)
                    .context("invalid JSON after model feedback")
            }
        }
    }

    fn completion(&self, messages: &[Value]) -> Result<String> {
        let bytes = self.request(json!({
            "model": self.settings.model_name, "reasoning_effort": self.settings.effort,
            "messages": messages
        }))?;
        let response: Value =
            serde_json::from_slice(&bytes).context("invalid API response JSON")?;
        let choice = &response["choices"][0];
        let content = choice["message"]["content"]
            .as_str()
            .context("missing model response text")?;
        Ok(content.to_owned())
    }

    fn request(&self, mut body: Value) -> Result<Vec<u8>> {
        if self.json_object.get() {
            body["response_format"] = json!({"type":"json_object"});
        }
        let mut retry = 0_u32;
        loop {
            let start = Instant::now();
            debug!(attempt = retry + 1, body = %body, "Sending model request");
            let result = self
                .client
                .post(self.settings.url.clone())
                .bearer_auth(&self.settings.api_key)
                .json(&body)
                .send();
            let mut delay = Duration::from_secs(1 << retry.min(4));
            let problem = match result {
                Ok(resp) if resp.status().is_success() => match resp.bytes() {
                    Ok(bytes) => {
                        debug!(
                            attempt = retry + 1,
                            elapsed_ms = start.elapsed().as_millis(),
                            bytes = bytes.len(),
                            body = %String::from_utf8_lossy(&bytes),
                            "Received model response"
                        );
                        return Ok(bytes.to_vec());
                    }
                    Err(err) => anyhow::Error::from(err.without_url()),
                },
                Ok(resp) => {
                    let status = resp.status();
                    if let Some(seconds) = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        delay = Duration::from_secs(seconds);
                    }
                    if self.json_object.get() && matches!(status.as_u16(), 400 | 422) {
                        if read_error_body(resp)
                            .as_deref()
                            .is_some_and(rejects_json_format)
                        {
                            self.json_object.set(false);
                            if let Some(object) = body.as_object_mut() {
                                object.remove("response_format");
                            }
                            info!("Model endpoint declined JSON mode; using text replies");
                            continue;
                        }
                    } else {
                        log_error_body(resp);
                    }
                    if !transient(status) {
                        bail!(
                            "model endpoint returned HTTP {status}; check the endpoint, key, model and effort"
                        );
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

/// Only negotiate the optional format when the endpoint identifies it in a client error.
fn rejects_json_format(body: &str) -> bool {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let message = match parsed.as_ref() {
        Some(payload) => {
            let error = payload.get("error").unwrap_or(payload);
            if error["param"].as_str() == Some("response_format") {
                return true;
            }
            if error["detail"].as_array().is_some_and(|details| {
                details.iter().any(|detail| {
                    detail["loc"]
                        .as_array()
                        .is_some_and(|path| path.iter().any(|key| key == "response_format"))
                })
            }) {
                return true;
            }
            error["message"]
                .as_str()
                .or_else(|| error["detail"].as_str())
                .or_else(|| error.as_str())
                .unwrap_or("")
        }
        None => body,
    };
    let message = message.to_ascii_lowercase();
    message.contains("response_format") || message.contains("json_object")
}

/// Some providers prepend a sentence to the requested decision. Parse the entire
/// suffix so a truncated decision or two competing decisions still get feedback.
fn parse_reply<T: DeserializeOwned>(raw: &str) -> serde_json::Result<T> {
    let text = raw.trim();
    let start = text.find(['{', '}', '[', ']']).unwrap_or(0);
    let (prefix, suffix) = text.split_at(start);
    let prefix = prefix.trim_end();
    let json = if prefix.ends_with("```json") || prefix.ends_with("```") {
        suffix.strip_suffix("```").unwrap_or(suffix)
    } else {
        suffix
    };
    let decision = serde_json::from_str(json)?;
    if !prefix.is_empty() {
        debug!(prefix_bytes = start, "Parsed JSON after model preamble");
    }
    Ok(decision)
}

fn transient(status: StatusCode) -> bool {
    status.is_server_error()
        || matches!(
            status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_format_errors_trigger_negotiation() {
        for error in [
            r#"{"error":{"param":"response_format"}}"#,
            r#"{"detail":[{"loc":["body","response_format"],"type":"extra_forbidden"}]}"#,
            "Unsupported format: json_object",
        ] {
            assert!(rejects_json_format(error));
        }
        assert!(!rejects_json_format(
            r#"{"error":{"message":"invalid model"},"input":{"response_format":"json_object"}}"#
        ));
    }

    #[test]
    fn accepts_narration_before_one_complete_decision() {
        let decision = json!({"action":{"type":"read_source"}, "context":"a } inside a string"});
        for raw in [
            decision.to_string(),
            format!("I’ll inspect the listing.{decision}"),
            format!("Here is the decision.\n```json\n{decision}\n```"),
        ] {
            assert_eq!(parse_reply::<Value>(&raw).unwrap(), decision);
        }
    }

    #[test]
    fn incomplete_or_competing_decisions_require_correction() {
        for raw in [
            "Checking. {\"action\":{",
            "Either {} or {}",
            "Done. {} More text.",
        ] {
            assert!(parse_reply::<Value>(raw).is_err(), "{raw}");
        }
    }
}

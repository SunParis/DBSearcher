//! A private Chromium process with a synchronous connection to one tab.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    net::TcpStream,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};
use url::{Origin, Url};

struct Process {
    child: Child,
    _profile: tempfile::TempDir,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Tab {
    socket: WebSocket<TcpStream>,
    seq: u64,
    origin: Origin,
    _process: Process,
}

impl Tab {
    pub fn launch(executable: &Path, origin: Origin, proxy: Option<&Url>) -> Result<Self> {
        let profile = tempfile::tempdir()?;
        let mut command = Command::new(executable);
        command
            .args([
                "--headless",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                "--disable-dev-shm-usage",
                "--disable-background-networking",
                "--no-first-run",
                "--no-default-browser-check",
            ])
            .arg(format!("--user-data-dir={}", profile.path().display()));
        if let Some(proxy) = proxy {
            command.arg(format!("--proxy-server={proxy}"));
        }
        let child = command
            .arg("about:blank")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting headless Chromium at {}", executable.display()))?;
        let port_file = profile.path().join("DevToolsActivePort");
        let mut process = Process {
            child,
            _profile: profile,
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        let port: u16 = loop {
            if let Ok(file) = fs::read_to_string(&port_file)
                && let Some(port) = file.lines().next().and_then(|s| s.parse().ok())
            {
                break port;
            }
            if let Some(status) = process.child.try_wait()? {
                bail!("Chromium exited during startup ({status})");
            }
            ensure!(Instant::now() < deadline, "timed out starting Chromium");
            thread::sleep(Duration::from_millis(50));
        };
        let targets: Vec<Value> = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()?
            .error_for_status()?
            .json()?;
        let target = targets
            .iter()
            .find(|target| target["type"] == "page")
            .context("Chromium has no page target")?;
        let endpoint = target["webSocketDebuggerUrl"]
            .as_str()
            .context("missing DevTools WebSocket")?;
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_read_timeout(Some(Duration::from_secs(65)))?;
        stream.set_write_timeout(Some(Duration::from_secs(15)))?;
        let (socket, _) = tungstenite::client(endpoint, stream)?;
        let mut tab = Self {
            socket,
            seq: 0,
            origin,
            _process: process,
        };
        tab.call("Page.enable", json!({}))?;
        tab.call(
            "Fetch.enable",
            json!({"patterns":[{"resourceType":"Document","requestStage":"Request"}]}),
        )?;
        Ok(tab)
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.seq += 1;
        let id = self.seq;
        self.send(id, method, params)?;
        let deadline = Instant::now() + Duration::from_secs(65);
        loop {
            ensure!(
                Instant::now() < deadline,
                "timed out waiting for Chromium {method}"
            );
            let message = self
                .socket
                .read()
                .with_context(|| format!("waiting for Chromium {method}"))?;
            let Message::Text(text) = message else {
                continue;
            };
            let event: Value = serde_json::from_str(&text)?;
            if event["id"].as_u64() == Some(id) {
                if let Some(error) = event.get("error") {
                    bail!("Chromium {method}: {}", error["message"]);
                }
                return Ok(event["result"].clone());
            }
            if event["method"] == "Fetch.requestPaused" {
                let req = &event["params"];
                let same_origin = req["request"]["url"]
                    .as_str()
                    .and_then(|s| Url::parse(s).ok())
                    .is_some_and(|url| {
                        url.origin() == self.origin && crate::config::validate_http(&url).is_ok()
                    });
                if same_origin {
                    self.send(
                        0,
                        "Fetch.continueRequest",
                        json!({"requestId":req["requestId"]}),
                    )?;
                } else {
                    self.send(
                        0,
                        "Fetch.failRequest",
                        json!({"requestId":req["requestId"],"errorReason":"BlockedByClient"}),
                    )?;
                }
            } else if event["method"] == "Page.javascriptDialogOpening" {
                self.send(0, "Page.handleJavaScriptDialog", json!({"accept":false}))?;
            }
        }
    }

    fn send(&mut self, id: u64, method: &str, params: Value) -> Result<()> {
        self.socket.send(Message::Text(
            json!({"id":id,"method":method,"params":params})
                .to_string()
                .into(),
        ))?;
        Ok(())
    }

    pub fn world(&mut self) -> Result<i64> {
        let tree = self.call("Page.getFrameTree", json!({}))?;
        self.call(
            "Page.createIsolatedWorld",
            json!({"frameId":tree["frameTree"]["frame"]["id"],"worldName":"DBSearcher"}),
        )?["executionContextId"]
            .as_i64()
            .context("missing browser execution context")
    }

    pub fn evaluate(&mut self, world: i64, expression: &str) -> Result<Value> {
        let result = self.call(
            "Runtime.evaluate",
            json!({"contextId":world,"expression":expression,
            "awaitPromise":true,"returnByValue":true,"userGesture":true}),
        )?;
        if let Some(error) = result.get("exceptionDetails") {
            let description = error
                .pointer("/exception/description")
                .and_then(Value::as_str)
                .and_then(|s| s.lines().next())
                .unwrap_or("browser script failed");
            bail!("{description}");
        }
        Ok(result["result"]["value"].clone())
    }
}

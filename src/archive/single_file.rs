//! Best-effort full-page captures after the selected record has been published.
use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use scraper::{ElementRef, Html, Node};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use tracing::{debug, warn};
use url::Url;

use crate::{catalog::Catalog, config::Args, diagnostics::address};

pub struct SingleFile<'a> {
    executable: Option<&'a Path>,
    args: &'a Args,
}

impl<'a> SingleFile<'a> {
    pub fn new(args: &'a Args) -> Self {
        Self {
            executable: args.single_file.as_deref(),
            args,
        }
    }

    /// Capture the observation once, then verify each pending archive separately.
    pub fn capture(&mut self, catalog: &Catalog, url: &Url, records: &[(PathBuf, &str)]) {
        let Some(executable) = self.executable else {
            return;
        };
        let mut pending = records
            .iter()
            .filter(|(dir, _)| !dir.join("page.html").is_file())
            .peekable();
        if pending.peek().is_none() {
            return;
        }
        let html = match self.run(executable, catalog, url) {
            Ok(html) => html,
            Err(error) => {
                warn!(url = %address(url), reason = %format_args!("{error:#}"), "SingleFile failed; keeping standard archive");
                return;
            }
        };
        crate::diagnostics::capture("single_file", url, &html);
        let text = visible_text(&Html::parse_document(&html)).join(" ");
        for (dir, fragment) in pending {
            match publish(dir, &html, &text, fragment) {
                Ok(()) => debug!(record = %dir.display(), "Published SingleFile snapshot"),
                Err(error) => {
                    warn!(record = %dir.display(), reason = %format_args!("{error:#}"), "SingleFile failed; keeping standard archive")
                }
            }
        }
    }

    fn run(&mut self, executable: &Path, catalog: &Catalog, url: &Url) -> Result<String> {
        let output = NamedTempFile::new()?;
        let mut cmd = Command::new(executable);
        cmd.arg("--dump-content")
            .arg("--browser-load-max-time=30000")
            .arg("--browser-capture-max-time=30000")
            .stdin(Stdio::null())
            .stdout(output.reopen()?)
            .stderr(Stdio::null())
            .process_group(0);
        // The CLI auto-discovers Chromium, but requires a path for an explicit override.
        if self.args.chromium != Path::new("chromium") {
            cmd.arg("--browser-executable-path")
                .arg(&self.args.chromium);
        }
        if let Some(proxy) = self.args.browser_proxy() {
            cmd.arg("--http-proxy-server").arg(proxy);
        }
        let cookies = catalog.cookies(url)?;
        let cookie_file = if cookies.is_empty() {
            None
        } else {
            let file = NamedTempFile::new()?;
            serde_json::to_writer(file.as_file(), &cookies)?;
            cmd.arg("--browser-cookies-file").arg(file.path());
            Some(file)
        };
        let mut child = cmd
            .arg(url.as_str())
            .spawn()
            .inspect_err(|e| {
                if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) {
                    self.executable = None;
                }
            })
            .with_context(|| format!("starting {}", executable.display()))?;
        let end = Instant::now() + Duration::from_secs(75);
        loop {
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "SingleFile exited with {status}");
                break;
            }
            if Instant::now() >= end {
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
                let _ = child.wait();
                bail!("SingleFile exceeded the 75 second deadline");
            }
            thread::sleep(Duration::from_millis(100));
        }
        drop(cookie_file);
        Ok(fs::read_to_string(output.path())?)
    }
}

/// A fresh browser may open a different client-side view at the same URL.
fn publish(dir: &Path, html: &str, text: &str, fragment: &str) -> Result<()> {
    let selected = visible_text(&Html::parse_fragment(fragment));
    ensure!(
        !selected.is_empty() && selected.iter().all(|part| text.contains(part)),
        "captured page lacks the selected record text"
    );
    let mut output = NamedTempFile::new_in(dir)?;
    output.write_all(html.as_bytes())?;
    match output.persist_noclobber(dir.join("page.html")) {
        Ok(_) => Ok(()),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn visible_text(html: &Html) -> Vec<String> {
    html.tree
        .nodes()
        .filter_map(|node| {
            let Node::Text(text) = node.value() else {
                return None;
            };
            if node.ancestors().filter_map(ElementRef::wrap).any(|p| {
                matches!(
                    p.value().name(),
                    "script" | "style" | "head" | "template" | "noscript"
                ) || p.attr("hidden").is_some()
            }) {
                return None;
            }
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then_some(text)
        })
        .collect()
}

//! Best-effort full-page captures after the selected record has been published.
use anyhow::{Context, Result, bail, ensure};
use rustix::process::{Pid, Signal, kill_process_group};
use scraper::{ElementRef, Html, Node};
use std::{
    fs,
    io::ErrorKind,
    os::unix::process::CommandExt,
    path::Path,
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

    pub fn capture(&mut self, catalog: &Catalog, url: &Url, record: &Path, fragment: &str) {
        let Some(executable) = self.executable else {
            return;
        };
        let destination = record.join("page.html");
        if destination.is_file() {
            return;
        }
        if let Err(error) = self.run(executable, catalog, url, &destination, fragment) {
            warn!(url = %address(url), reason = %format_args!("{error:#}"), "SingleFile failed; keeping standard archive");
        } else {
            debug!(url = %address(url), "Published SingleFile snapshot");
        }
    }

    fn run(
        &mut self,
        executable: &Path,
        catalog: &Catalog,
        url: &Url,
        destination: &Path,
        fragment: &str,
    ) -> Result<()> {
        let output =
            NamedTempFile::new_in(destination.parent().context("missing archive directory")?)?;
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
        if let Some(proxy) = &self.args.proxy {
            cmd.arg("--http-proxy-server").arg(proxy.as_str());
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
        let snapshot = fs::read_to_string(output.path())?;
        ensure!(
            contains_record(&snapshot, fragment),
            "captured page lacks the selected record text"
        );
        match output.persist_noclobber(destination) {
            Ok(_) => Ok(()),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e.into()),
        }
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

/// A fresh browser may open a login page or a different client-side view at the same URL.
fn contains_record(snapshot: &str, fragment: &str) -> bool {
    let text = visible_text(&Html::parse_document(snapshot)).join(" ");
    let selected = visible_text(&Html::parse_fragment(fragment));
    !selected.is_empty() && selected.iter().all(|part| text.contains(part))
}

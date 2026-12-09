//! Expand download links from the HTML selected for one record.
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use percent_encoding::percent_decode_str;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, HeaderMap};
use scraper::Html;
use tempfile::NamedTempFile;
use tracing::{debug, info, warn};
use url::Url;

use super::directory_name;
use crate::{catalog::Catalog, diagnostics::address};

const FORMATS: &[(&str, &str)] = &[
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("js", "text/javascript"),
    ("mjs", "text/javascript"),
    ("cjs", "text/javascript"),
];

pub fn expand<'a>(
    catalog: &Catalog,
    record: &Path,
    html: &str,
    selected: impl Iterator<Item = &'a Url>,
) {
    let selected: HashSet<_> = selected.collect();
    if selected.is_empty() {
        return;
    }
    let folder = record.join("attachments");
    let completed = match completed_links(&folder) {
        Ok(completed) => completed,
        Err(error) => {
            warn!(record = %record.display(), %error, "Could not open attachment directory");
            return;
        }
    };
    let fragment = Html::parse_fragment(html);
    let mut seen = HashSet::new();
    let anchors = fragment
        .root_element()
        .descendent_elements()
        .filter(|e| e.value().name() == "a" && e.attr("href").is_some());
    for (index, anchor) in anchors.enumerate() {
        let slot = index + 1;
        // Page capture has already resolved href against the document's base URL.
        let Ok(mut url) = Url::parse(anchor.attr("href").unwrap()) else {
            continue;
        };
        if !selected.contains(&url) {
            continue;
        }
        url.set_fragment(None);
        if !seen.insert(url.clone()) || completed.contains(&slot) {
            continue;
        }
        let label = anchor.text().collect::<String>();
        let hint = anchor
            .attr("download")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| extension(label.trim()).map(|_| label.trim()));
        match save(catalog, &folder, slot, &url, hint) {
            Ok(Some(path)) => info!(path = %path.display(), "Saved attachment"),
            Ok(None) => debug!(url = %address(&url), "Skipped unsupported attachment"),
            Err(error) => warn!(record = %record.display(), url = %address(&url),
                reason = %format_args!("{error:#}"), "Attachment download failed"),
        }
    }
}

/// Link positions in the immutable fragment distinguish equal remote filenames.
fn completed_links(folder: &Path) -> Result<HashSet<usize>> {
    match fs::symlink_metadata(folder) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(HashSet::new()),
        metadata => ensure!(
            metadata?.is_dir(),
            "expected a directory at {}",
            folder.display()
        ),
    }
    let mut slots = HashSet::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && let Some((prefix, _)) = entry.file_name().to_string_lossy().split_once('-')
            && let Ok(slot) = prefix.parse()
        {
            slots.insert(slot);
        }
    }
    Ok(slots)
}

fn extension(name: &str) -> Option<&str> {
    Path::new(name)
        .extension()?
        .to_str()
        .filter(|ext| !ext.is_empty() && ext.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

fn media_type(name: &str) -> Option<&'static str> {
    let ext = extension(name)?;
    FORMATS
        .iter()
        .find(|(e, _)| ext.eq_ignore_ascii_case(e))
        .map(|(_, mime)| *mime)
}

fn url_name(url: &Url) -> Option<String> {
    let name = percent_decode_str(url.path_segments()?.next_back()?)
        .decode_utf8()
        .ok()?;
    Some(name.into_owned())
}

fn disposition_name(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(CONTENT_DISPOSITION)?.to_str().ok()?;
    // Disposition and media-type parameters share the quoted-string grammar.
    let params: mime::Mime = format!("application/{value}").parse().ok()?;
    let extended = params.get_param("filename*").and_then(|encoded| {
        let mut parts = encoded.as_str().splitn(3, '\'');
        let charset = parts.next()?;
        let value = parts.nth(1)?;
        charset.eq_ignore_ascii_case("utf-8").then_some(())?;
        Some(percent_decode_str(value).decode_utf8().ok()?.into_owned())
    });
    extended.or_else(|| {
        params
            .get_param("filename")
            .map(|name| name.as_str().to_owned())
    })
}

fn response_filename(headers: &HeaderMap, hint: Option<&str>) -> Option<String> {
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.parse::<mime::Mime>().ok());
    let mime = content_type
        .as_ref()
        .map(mime::Mime::essence_str)
        .unwrap_or("");
    let mime = match mime {
        "application/javascript"
        | "application/x-javascript"
        | "application/ecmascript"
        | "text/ecmascript" => "text/javascript",
        other => other,
    };
    let filename = disposition_name(headers);
    if let Some(name) = filename.as_deref().or(hint) {
        let expected = media_type(name)?;
        if matches!(mime, "" | "application/octet-stream")
            || mime == expected
            || (mime == "text/plain" && expected == "text/javascript")
        {
            let basename = name.rsplit(['/', '\\']).next()?;
            let (stem, ext) = basename.rsplit_once('.')?;
            return Some(format!("{}.{}", directory_name(stem), ext));
        }
        return None;
    }
    let (ext, _) = FORMATS.iter().find(|(_, t)| *t == mime)?;
    Some(format!("attachment.{ext}"))
}

fn save(
    catalog: &Catalog,
    folder: &Path,
    slot: usize,
    url: &Url,
    hint: Option<&str>,
) -> Result<Option<PathBuf>> {
    let path_name = url_name(url);
    let hint = [hint, path_name.as_deref()]
        .into_iter()
        .flatten()
        .find(|name| extension(name).is_some());
    let mut response = catalog.attachment(url)?;
    let Some(name) = response_filename(response.headers(), hint) else {
        return Ok(None);
    };
    let path = folder.join(format!("{slot}-{name}"));
    fs::create_dir_all(folder)?;
    let mut file = NamedTempFile::new_in(folder)?;
    response
        .copy_to(&mut file)
        .map_err(reqwest::Error::without_url)
        .context("reading attachment body")?;
    match file.persist_noclobber(&path) {
        Ok(_) => Ok(Some(path)),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(Some(path)),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_download_names_follow_the_response_and_link() {
        let mut headers = HeaderMap::new();
        for (mime, hint, expected) in [
            ("text/javascript", None, Some("attachment.js")),
            (
                "application/javascript; charset=utf-8",
                Some("chart.mjs"),
                Some("chart.mjs"),
            ),
            ("text/plain", Some("chart.js"), Some("chart.js")),
            (
                "application/octet-stream",
                Some("chart.cjs"),
                Some("chart.cjs"),
            ),
            ("text/html", Some("chart.js"), None),
        ] {
            headers.insert(CONTENT_TYPE, mime.parse().unwrap());
            assert_eq!(response_filename(&headers, hint).as_deref(), expected);
        }
        headers.insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        headers.insert(
            CONTENT_DISPOSITION,
            "attachment; filename=chart.js".parse().unwrap(),
        );
        assert_eq!(
            response_filename(&headers, Some("file.php")).as_deref(),
            Some("chart.js")
        );
    }
}

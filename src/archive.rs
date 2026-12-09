//! Publish each record as one complete directory, including on concurrent runs.
pub mod attachments;
mod single_file;
pub use single_file::SingleFile;

use std::{
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::agent::Record;

pub struct Archive {
    root: PathBuf,
}

impl Archive {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root)
            .with_context(|| format!("creating output directory {}", root.display()))?;
        Ok(Self {
            root: root.to_owned(),
        })
    }

    pub fn save(&self, url: &Url, record: &Record, fragment: &str) -> Result<PathBuf> {
        let mut hash = Sha256::new();
        for field in [url.as_str(), record.title.as_str(), fragment] {
            hash.update(field.as_bytes());
            hash.update([0]);
        }
        let id = format!("{:x}", hash.finalize());
        let stem = directory_name(&record.title);
        // The OS releases this advisory lock if a writer exits unexpectedly.
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".dbsearcher.lock"))?;
        lock.lock()?;
        let mut suffix = 0;
        let path = loop {
            let name = match suffix {
                0 => stem.clone(),
                1 => format!("{stem} - {}", &id[..10]),
                n => format!("{stem} - {}-{n}", &id[..10]),
            };
            let path = self.root.join(name);
            match fs::symlink_metadata(&path) {
                Err(err) if err.kind() == ErrorKind::NotFound => break path,
                Err(err) => return Err(err.into()),
                Ok(meta) if meta.is_dir() && stored_id(&path).as_deref() == Some(&id) => {
                    tracing::debug!(record_id = &id[..10], "Reused archived record");
                    return Ok(path);
                }
                Ok(_) => suffix += 1,
            }
        };
        let stage = tempfile::Builder::new()
            .prefix(".dbsearcher-")
            .tempdir_in(&self.root)?;
        let title = record
            .title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let html = format!(
            "<!doctype html>\n<meta charset=\"utf-8\">\n<title>{title}</title>\n{fragment}\n"
        );
        fs::write(stage.path().join("content.html"), html)?;
        let metadata = json!({"id":id,"title":record.title,"source_url":url,"categories":record.categories,
            "timestamps":record.timestamps,"match_evidence":record.evidence});
        fs::write(
            stage.path().join("metadata.json"),
            serde_json::to_vec_pretty(&metadata)?,
        )?;
        fs::rename(stage.path(), &path).context("publishing record directory")?;
        tracing::debug!(
            record_id = &id[..10],
            html_bytes = fragment.len(),
            "Published record"
        );
        Ok(path)
    }
}

fn stored_id(path: &Path) -> Option<String> {
    let file = path.join("metadata.json");
    if !fs::symlink_metadata(&file).ok()?.is_file()
        || !fs::symlink_metadata(path.join("content.html"))
            .ok()?
            .is_file()
    {
        return None;
    }
    let metadata: Value = serde_json::from_reader(File::open(file).ok()?).ok()?;
    Some(metadata["id"].as_str()?.to_owned())
}

fn directory_name(title: &str) -> String {
    let mut name = String::new();
    for ch in title.trim().chars() {
        if name.len() + ch.len_utf8() > 180 {
            break;
        }
        name.push(if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) {
            '_'
        } else {
            ch
        });
    }
    let trimmed = name.trim_matches(['.', ' ']);
    if trimmed.is_empty() {
        return "Untitled".to_owned();
    }
    let prefix = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(prefix.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || prefix
            .strip_prefix("COM")
            .or_else(|| prefix.strip_prefix("LPT"))
            .is_some_and(|s| s.len() == 1 && matches!(s.as_bytes()[0], b'1'..=b'9'));
    if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn simultaneous_saves_reuse_one_complete_directory() {
        let root = tempfile::tempdir().unwrap();
        let archive = Archive::open(root.path()).unwrap();
        let record = Record {
            title: "../First: edition".into(),
            content: vec![2],
            attachment_links: None,
            categories: vec![],
            timestamps: vec![],
            evidence: "exact title".into(),
        };
        let url = Url::parse("https://example.test/items/1").unwrap();
        let save = || archive.save(&url, &record, "<p>First</p>").unwrap();
        let first = thread::scope(|scope| {
            let other = scope.spawn(save);
            let path = save();
            assert_eq!(path, other.join().unwrap());
            path
        });
        assert_eq!(first.parent(), Some(root.path()));
        assert!(first.join("metadata.json").is_file());
        let second = archive.save(&url, &record, "<p>Second</p>").unwrap();
        assert_ne!(first, second);
        assert!(
            fs::read_to_string(first.join("content.html"))
                .unwrap()
                .contains("<p>First</p>")
        );
    }

    #[test]
    fn names_keep_unicode_and_avoid_reserved_components() {
        assert_eq!(directory_name("LPT1.txt"), "_LPT1.txt");
        assert_eq!(directory_name("..."), "Untitled");
        assert_eq!(directory_name("Études / I"), "Études _ I");
        assert!(directory_name(&"é".repeat(250)).len() <= 180);
    }
}

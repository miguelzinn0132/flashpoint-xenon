//! Updates from the project's GitHub releases: the newest release's default.xex takes the place of the one running.

use crate::net::{self, Failure, Progress};
use std::fs;

/// Where the releases are, as owner/repository on GitHub.
pub const REPOSITORY: &str = "Miguelzinn0132/flashpoint-xenon";
/// This build's version, which a release's tag is compared with: tag v0.2.0 is version 0.2.0.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const XEX: &str = "/default.xex";
const NEW: &str = "/default.xex.new";
const OLD: &str = "/default.xex.old";

#[derive(Clone, Debug)]
pub struct Release {
    pub tag: String,
    url: String,
}

/// The newest release, if it's newer than this build and has a default.xex.
pub fn newer() -> Result<Option<Release>, String> {
    // The newest of all, pre-releases too, which /releases/latest leaves out.
    // For tests, FPX_UPDATE_REPO and FPX_UPDATE_FILE look at another repository's releases, for another file.
    let repository = std::env::var("FPX_UPDATE_REPO").unwrap_or_else(|_| REPOSITORY.into());
    let file = std::env::var("FPX_UPDATE_FILE").unwrap_or_else(|_| "default.xex".into());
    let url = format!("https://api.github.com/repos/{repository}/releases?per_page=1");
    let body = net::get(&url, None, &Progress::default()).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&body);
    let Some(tag) = string_after(&text, "\"tag_name\"") else { return Ok(None) };
    if !is_newer(&tag, VERSION) {
        return Ok(None);
    }
    // The release's files, by their addresses: the one named default.xex.
    let mut rest = &text[..];
    while let Some(at) = rest.find("\"browser_download_url\"") {
        rest = &rest[at..];
        if let Some(url) = string_after(rest, "\"browser_download_url\"")
            && url.rsplit('/').next().is_some_and(|name| name == file || (file.starts_with('*') && name.ends_with(&file[1..])))
        {
            return Ok(Some(Release { tag, url }));
        }
        rest = &rest[1..];
    }
    Ok(None)
}

/// Downloads a release's default.xex and puts it in the place of this one, which is kept as default.xex.old.
pub fn install(release: &Release, progress: &Progress) -> Result<(), String> {
    let _ = fs::remove_file(NEW);
    net::get(&release.url, Some(NEW), progress).map_err(|e| e.to_string())?;
    let file = fs::read(NEW).map_err(|e| format!("The download couldn't be read: {e}"))?;
    if file.len() < 1 << 20 || !file.starts_with(b"XEX2") {
        let _ = fs::remove_file(NEW);
        return Err("The download isn't a console program.".into());
    }
    drop(file);
    let _ = fs::remove_file(OLD);
    let had = fs::rename(XEX, OLD).is_ok();
    if let Err(e) = fs::rename(NEW, XEX) {
        if had {
            let _ = fs::rename(OLD, XEX);
        }
        let _ = fs::remove_file(NEW);
        return Err(Failure::Disk.to_string() + &format!(" ({e})"));
    }
    Ok(())
}

/// The JSON string that follows a name, as in "name": "value".
fn string_after(text: &str, name: &str) -> Option<String> {
    let rest = &text[text.find(name)? + name.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// Whether a tag such as v0.2.0 is a later version than `now`, by their numbers in order.
fn is_newer(tag: &str, now: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).filter_map(|n| n.parse().ok()).collect() };
    numbers(tag) > numbers(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert_eq!(string_after(r#"{"tag_name": "v1.2.3","x":1}"#, "\"tag_name\""), Some("v1.2.3".into()));
    }
}

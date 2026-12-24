//! Updates from the project's GitHub releases. The newest release's flashpoint-xenon.zip is downloaded and unpacked
//! over the program's own files (default.xex, cacert.pem, fonts/ and licenses/); games, saves and settings aren't in it.

use crate::net::{self, Progress};
use flate2::read::DeflateDecoder;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};

/// Where the releases are, as owner/repository on GitHub.
pub const REPOSITORY: &str = "Miguelzinn0132/flashpoint-xenon";
/// This build's version, which a release's tag is compared with: tag v0.2.0 is version 0.2.0.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The release's file, and the folder in it that the program's files are in.
const ZIP_NAME: &str = "flashpoint-xenon.zip";
const FOLDER: &str = "flashpoint-xenon/";
const ZIP: &str = "/update.zip";
const XEX: &str = "/default.xex";
/// The only files an update writes, by the start of their names in the program's folder.
const OURS: [&str; 4] = ["default.xex", "cacert.pem", "fonts/", "licenses/"];

#[derive(Clone, Debug)]
pub struct Release {
    pub tag: String,
    /// What's new in it: its release notes, as plain text.
    pub notes: String,
    /// Whether it's newer than this build: if not, only its notes are shown.
    pub is_newer: bool,
    url: String,
}

/// The newest release with the zip, newer than this build or not.
pub fn latest() -> Result<Option<Release>, String> {
    // The newest of all, pre-releases too, which /releases/latest leaves out.
    // For tests, FPX_UPDATE_REPO looks at another repository's releases, and FPX_UPDATE_VERSION acts as another version.
    let repository = std::env::var("FPX_UPDATE_REPO").unwrap_or_else(|_| REPOSITORY.into());
    let url = format!("https://api.github.com/repos/{repository}/releases?per_page=1");
    let body = net::get(&url, None, &Progress::default()).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&body);
    let Some(tag) = string_after(&text, "\"tag_name\"") else { return Ok(None) };
    let newer = is_newer(&tag, &std::env::var("FPX_UPDATE_VERSION").unwrap_or_else(|_| VERSION.into()));
    let mut rest = &text[..];
    while let Some(at) = rest.find("\"browser_download_url\"") {
        rest = &rest[at..];
        if let Some(url) = string_after(rest, "\"browser_download_url\"")
            && url.rsplit('/').next() == Some(ZIP_NAME)
        {
            let notes = string_after(&text, "\"body\"").map(|b| notes(&b)).unwrap_or_default();
            return Ok(Some(Release { tag, notes, is_newer: newer, url }));
        }
        rest = &rest[1..];
    }
    Ok(None)
}

/// Downloads a release's zip and puts its files in place of these. The old default.xex is kept as default.xex.old.
/// Every file is unpacked beside its old one first, so a broken download changes nothing.
pub fn install(release: &Release, progress: &Progress) -> Result<(), String> {
    let _ = fs::remove_file(ZIP);
    net::get(&release.url, Some(ZIP), progress).map_err(|e| e.to_string())?;
    let unpacked = unpack(ZIP);
    let _ = fs::remove_file(ZIP);
    let names = unpacked?;
    let xex = fs::read(format!("{XEX}.new")).unwrap_or_default();
    if xex.len() < 1 << 20 || !xex.starts_with(b"XEX2") {
        discard(&names);
        return Err("The update has no console program in it.".into());
    }
    drop(xex);
    // The program last, so that if it can't be replaced, the rest is still of a version that works with it.
    for name in names.iter().filter(|n| n.as_str() != "default.xex") {
        let path = format!("/{name}");
        let _ = fs::remove_file(&path);
        if let Err(e) = fs::rename(format!("{path}.new"), &path) {
            discard(&names);
            return Err(format!("The update couldn't be written: {e}"));
        }
    }
    let _ = fs::remove_file(format!("{XEX}.old"));
    let had = fs::rename(XEX, format!("{XEX}.old")).is_ok();
    if let Err(e) = fs::rename(format!("{XEX}.new"), XEX) {
        if had {
            let _ = fs::rename(format!("{XEX}.old"), XEX);
        }
        discard(&names);
        return Err(format!("The new program couldn't be put in place: {e}"));
    }
    Ok(())
}

fn discard(names: &[String]) {
    for name in names {
        let _ = fs::remove_file(format!("/{name}.new"));
    }
}

/// Unpacks the program's files from the zip, each as its name with .new after it. Gives their names.
fn unpack(zip: &str) -> Result<Vec<String>, String> {
    let broken = |what: &str| format!("The update's zip is broken: {what}.");
    let read = |e: io::Error| format!("The update couldn't be unpacked: {e}");
    let mut f = File::open(zip).map_err(read)?;
    let size = f.metadata().map_err(read)?.len();
    let tail = size.min(65557);
    f.seek(SeekFrom::Start(size - tail)).map_err(read)?;
    let mut end = vec![0; tail as usize];
    f.read_exact(&mut end).map_err(read)?;
    let at = end.windows(4).rposition(|w| w == b"PK\x05\x06").filter(|at| at + 22 <= end.len()).ok_or_else(|| broken("no directory"))?;
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (directory_size, directory_at) = (u32_at(&end, at + 12), u32_at(&end, at + 16));
    if u64::from(directory_at) + u64::from(directory_size) > size {
        return Err(broken("its directory is past its end"));
    }
    let mut directory = vec![0; directory_size as usize];
    f.seek(SeekFrom::Start(directory_at.into())).map_err(read)?;
    f.read_exact(&mut directory).map_err(read)?;

    let (mut names, mut p) = (Vec::new(), 0);
    let mut buffer = vec![0; 64 << 10];
    let done = (|| {
        while p + 46 <= directory.len() && directory[p..].starts_with(b"PK\x01\x02") {
            let d = &directory[p..];
            let (method, packed, start) = (u16_at(d, 10), u32_at(d, 20), u32_at(d, 42));
            let name_end = 46 + u16_at(d, 28);
            let name = String::from_utf8_lossy(d.get(46..name_end).ok_or_else(|| broken("a name is cut"))?).replace('\\', "/");
            p += name_end + u16_at(d, 30) + u16_at(d, 32);
            let Some(name) = name.strip_prefix(FOLDER).filter(|n| !n.is_empty() && !n.ends_with('/')) else { continue };
            // Only the program's own files, and none that climbs out of its folder.
            if !OURS.iter().any(|o| name == *o || (o.ends_with('/') && name.starts_with(o))) || name.split('/').any(|part| part == "..") {
                continue;
            }
            if let Some((folder, _)) = name.rsplit_once('/') {
                let _ = fs::create_dir_all(format!("/{folder}"));
            }
            let mut header = [0; 30];
            f.seek(SeekFrom::Start(start.into())).map_err(read)?;
            f.read_exact(&mut header).map_err(read)?;
            let skip = u16_at(&header, 26) + u16_at(&header, 28);
            f.seek(SeekFrom::Current(skip as i64)).map_err(read)?;
            names.push(name.to_string());
            let mut out = File::create(format!("/{name}.new")).map_err(read)?;
            let mut packed = BufReader::with_capacity(64 << 10, &f).take(packed.into());
            let mut inflated;
            let from: &mut dyn Read = match method {
                0 => &mut packed,
                8 => {
                    inflated = DeflateDecoder::new(packed);
                    &mut inflated
                }
                _ => return Err(broken(&format!("compression {method} isn't known"))),
            };
            loop {
                match from.read(&mut buffer).map_err(read)? {
                    0 => break,
                    n => out.write_all(&buffer[..n]).map_err(read)?,
                }
            }
        }
        if names.iter().any(|n| n == "default.xex") { Ok(()) } else { Err(broken("it has no default.xex")) }
    })();
    match done {
        Ok(()) => Ok(names),
        Err(e) => {
            discard(&names);
            Err(e)
        }
    }
}

/// The JSON string that follows a name, as in "name": "value".
/// The JSON string after a name, its escapes worked out.
fn string_after(text: &str, name: &str) -> Option<String> {
    let rest = &text[text.find(name)? + name.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let (mut out, mut chars) = (String::new(), rest.chars());
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push(' '),
                'r' | 'b' | 'f' => {}
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let mut code = u32::from_str_radix(&hex, 16).ok()?;
                    // A pair of halves for letters past the first 65536, such as emoji.
                    if (0xD800..0xDC00).contains(&code) && chars.as_str().starts_with("\\u") {
                        let low: String = chars.by_ref().skip(2).take(4).collect();
                        code = 0x10000 + ((code - 0xD800) << 10) + (u32::from_str_radix(&low, 16).ok()?.wrapping_sub(0xDC00) & 0x3FF);
                    }
                    out.extend(char::from_u32(code));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// Release notes in Markdown as plain text: from "What's new" on if they have it, with no marks, links or emoji.
fn notes(markdown: &str) -> String {
    let from = markdown.find("## What's new").map_or(markdown, |at| &markdown[at..]);
    let mut out: Vec<String> = Vec::new();
    for line in from.lines() {
        let line = line.trim_end();
        if line.contains("Generated with") {
            continue;
        }
        let (bullet, line) = match line.trim_start().strip_prefix("- ").or_else(|| line.trim_start().strip_prefix("* ")) {
            Some(rest) => (true, rest),
            None => (false, line.trim_start_matches('#').trim_start()),
        };
        // [text](address) as its text, and no ** or `.
        let mut plain = String::new();
        let mut rest = line;
        while let Some(open) = rest.find('[') {
            let Some(close) = rest[open..].find("](").map(|c| open + c) else { break };
            let Some(end) = rest[close..].find(')').map(|e| close + e) else { break };
            plain += &rest[..open];
            plain += &rest[open + 1..close];
            rest = &rest[end + 1..];
        }
        plain += rest;
        let plain: String = plain.replace("**", "").replace('`', "").chars().filter(|c| (*c as u32) < 0x2000 || "–—‘’“”…•".contains(*c)).collect();
        let plain = plain.trim();
        if plain.is_empty() {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
        } else if bullet {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            out.push(format!("● {plain}"));
        } else {
            out.push(plain.to_string());
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// Whether a tag such as v0.2.0 is a later version than `now`, by their numbers in order.
fn is_newer(tag: &str, now: &str) -> bool {
    let numbers = |v: &str| -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).filter_map(|n| n.parse().ok()).collect() };
    numbers(tag) > numbers(now)
}

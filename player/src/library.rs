//! Installed games. A GameZIP's files keep the web's names, which the console's drives can't (42 characters, few symbols),
//! so each goes to a numbered file, and `index.txt` says which address each one is.

use crate::catalog::{self, Details, Entry};
use crate::net::{self, Failure, Progress};
use flate2::read::DeflateDecoder;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

const GAMES: &str = "/games";

fn folder(id: &str) -> String {
    format!("{GAMES}/{}", id.replace('-', ""))
}
pub fn installed(id: &str) -> bool {
    fs::metadata(format!("{}/game.txt", folder(id))).is_ok()
}
pub fn remove(id: &str) -> io::Result<()> {
    // Its saves are in /saves, and stay.
    fs::remove_file(format!("{}/game.txt", folder(id)))?;
    fs::remove_dir_all(folder(id))
}
fn saves_folder(id: &str) -> String {
    format!("/saves/{}", id.replace('-', ""))
}
/// Whether a game has saved anything.
pub fn has_saves(id: &str) -> bool {
    fs::read_dir(saves_folder(id)).is_ok_and(|mut files| files.next().is_some())
}
/// Forgets what a game saved.
pub fn delete_saves(id: &str) -> io::Result<()> {
    for file in fs::read_dir(saves_folder(id))? {
        fs::remove_file(file?.path())?;
    }
    Ok(())
}
fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

/// Every installed game, by title.
pub fn list() -> Vec<Entry> {
    let mut all: Vec<Entry> = fs::read_dir(GAMES)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let text = fs::read_to_string(f.path().join("game.txt")).ok()?;
            let mut lines = text.lines().map(str::to_string);
            let (id, title, developer) = (lines.next()?, lines.next()?, lines.next()?);
            // After the launch command and the server's address.
            let entry = Entry { id, title, developer, extreme: lines.nth(2).is_some_and(|l| l == "18") };
            catalog::valid_id(&entry.id).then_some(entry)
        })
        .collect();
    all.sort_by_key(|e| e.title.to_lowercase());
    all
}

/// An installed game, ready to run.
pub struct Game {
    pub launch: String,
    pub legacy: String,
    pub files: Files,
}
pub fn open(id: &str) -> Option<Game> {
    let text = fs::read_to_string(format!("{}/game.txt", folder(id))).ok()?;
    let mut lines = text.lines().skip(3);
    Some(Game { launch: lines.next()?.to_string(), legacy: lines.next().unwrap_or("").to_string(), files: Files::load(&folder(id)) })
}

/// What's shown while a game is fetched: 0 is downloading, 1 unpacking.
#[derive(Default)]
pub struct Install {
    pub download: Progress,
    pub unpacking: Mutex<Option<f32>>,
}

/// Downloads and unpacks a game. game.txt is written last, so one cut short doesn't count as installed.
pub fn install(entry: &Entry, details: &Details, state: &Install) -> Result<(), String> {
    let folder = folder(&entry.id);
    let disk = |e: io::Error| format!("The game couldn't be written: {e}");
    let _ = fs::create_dir(GAMES);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder).map_err(disk)?;
    let done = (|| {
        if let Some(url) = &details.zip {
            let zip = format!("{folder}/download.zip");
            net::get(url, Some(&zip), &state.download).map_err(|e| e.to_string())?;
            *state.unpacking.lock().unwrap() = Some(0.0);
            let names = unpack(&zip, &folder, state)?;
            let mut index = String::new();
            for (name, file) in names {
                index += &format!("{file}\t{name}\n");
            }
            fs::write(format!("{folder}/index.txt"), index).map_err(disk)?;
            let _ = fs::remove_file(&zip);
        }
        let extreme = if entry.extreme || details.extreme { "18" } else { "" };
        let about = [&entry.id, &entry.title, &entry.developer, &details.launch, &details.legacy, extreme].map(one_line).join("\n");
        fs::write(format!("{folder}/game.txt"), about).map_err(disk)
    })();
    if done.is_err() {
        let _ = fs::remove_dir_all(&folder);
    }
    done
}

/// Unpacks a zip's files into numbered ones, and gives their names below content/ with the files' names.
fn unpack(zip: &str, folder: &str, state: &Install) -> Result<Vec<(String, String)>, String> {
    let broken = |what: &str| format!("The game's zip is broken: {what}.");
    let read = |e: io::Error| format!("The game couldn't be unpacked: {e}");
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
        return Err(broken("its directory is past its end, or it's a zip64"));
    }
    let mut directory = vec![0; directory_size as usize];
    f.seek(SeekFrom::Start(directory_at.into())).map_err(read)?;
    f.read_exact(&mut directory).map_err(read)?;

    let (mut names, mut p) = (Vec::new(), 0);
    let mut buffer = vec![0; 64 << 10];
    while p + 46 <= directory.len() && directory[p..].starts_with(b"PK\x01\x02") {
        if state.download.stopped() {
            return Err(Failure::Cancelled.to_string());
        }
        *state.unpacking.lock().unwrap() = Some(p as f32 / directory.len() as f32);
        let d = &directory[p..];
        let (method, packed, start) = (u16_at(d, 10), u32_at(d, 20), u32_at(d, 42));
        let name_end = 46 + u16_at(d, 28);
        let name = String::from_utf8_lossy(d.get(46..name_end).ok_or_else(|| broken("a name is cut"))?).replace('\\', "/");
        p += name_end + u16_at(d, 30) + u16_at(d, 32);
        let Some(name) = name.strip_prefix("content/").filter(|n| !n.is_empty() && !n.ends_with('/')) else { continue };
        if name.contains(['\n', '\t']) {
            continue;
        }
        let mut header = [0; 30];
        f.seek(SeekFrom::Start(start.into())).map_err(read)?;
        f.read_exact(&mut header).map_err(read)?;
        let skip = u16_at(&header, 26) + u16_at(&header, 28);
        f.seek(SeekFrom::Current(skip as i64)).map_err(read)?;
        let file = format!("{:05}.bin", names.len());
        let mut out = File::create(format!("{folder}/{file}")).map_err(read)?;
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
        names.push((name.to_string(), file));
    }
    if names.is_empty() { Err(broken("it has no files")) } else { Ok(names) }
}

/// A game's files by address: host, path, no query, any case.
#[derive(Clone)]
pub struct Files {
    folder: String,
    index: Arc<Mutex<HashMap<String, Option<String>>>>,
}
pub enum Lookup {
    Here(String),
    Missing,
    /// Not in the GameZIP, and not asked of the server yet.
    Unknown,
}
impl Files {
    fn load(folder: &str) -> Self {
        let text = fs::read_to_string(format!("{folder}/index.txt")).unwrap_or_default();
        let index = text.lines().filter_map(|l| l.split_once('\t')).map(|(file, name)| (Self::key(name), Some(file.to_string()))).collect();
        Self { folder: folder.to_string(), index: Arc::new(Mutex::new(index)) }
    }
    fn key(name: &str) -> String {
        let plain = percent_decode(name);
        plain.trim_start_matches('/').to_lowercase()
    }
    pub fn find(&self, name: &str) -> Lookup {
        match self.index.lock().unwrap().get(&Self::key(name)) {
            Some(Some(file)) => Lookup::Here(format!("{}/{file}", self.folder)),
            Some(None) => Lookup::Missing,
            None => Lookup::Unknown,
        }
    }
    /// Keeps a file the server had, so the game has it from now on.
    pub fn keep(&self, name: &str, body: &[u8]) {
        let mut index = self.index.lock().unwrap();
        let file = format!("x{:04}.bin", index.len());
        if name.contains(['\n', '\t']) || fs::write(format!("{}/{file}", self.folder), body).is_err() {
            return;
        }
        if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open(format!("{}/index.txt", self.folder)) {
            let _ = f.write_all(format!("{file}\t{name}\n").as_bytes());
        }
        index.insert(Self::key(name), Some(file));
    }
    pub fn missing(&self, name: &str) {
        self.index.lock().unwrap().insert(Self::key(name), None);
    }
}
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let code = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Shared objects, a file each: their names are addresses too, so a hash names the file and its first line says whose.
pub struct Saves(String);
impl Saves {
    pub fn new(id: &str) -> Self {
        let folder = saves_folder(id);
        let _ = fs::create_dir("/saves");
        let _ = fs::create_dir(&folder);
        *WRITTEN.lock().unwrap() = Written { folder: folder.clone(), ..Written::default() };
        Self(folder)
    }
    fn path(&self, name: &str) -> String {
        let hash = name.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
        format!("{}/{hash:016x}.sol", self.0)
    }
}
impl ruffle_core::backend::storage::StorageBackend for Saves {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        let path = self.path(name);
        let mut written = WRITTEN.lock().unwrap();
        let data = match written.waiting.get(&path).or(written.on_drive.get(&path)) {
            Some(data) => data.clone(),
            None => {
                let data = fs::read(&path).ok()?;
                written.on_drive.insert(path, data.clone());
                data
            }
        };
        let line = data.iter().position(|&b| b == b'\n')?;
        (data[..line] == *name.as_bytes()).then(|| data[line + 1..].to_vec())
    }
    fn put(&mut self, name: &str, value: &[u8]) -> bool {
        let data = [name.as_bytes(), b"\n", value].concat();
        let path = self.path(name);
        let mut written = WRITTEN.lock().unwrap();
        if written.on_drive.get(&path) == Some(&data) {
            written.waiting.remove(&path);
            return true;
        }
        written.waiting.insert(path, data);
        if written.due() {
            return written.write();
        }
        true
    }
    fn remove_key(&mut self, name: &str) {
        let path = self.path(name);
        let mut written = WRITTEN.lock().unwrap();
        written.waiting.remove(&path);
        written.on_drive.remove(&path);
        let _ = fs::remove_file(path);
    }
}
impl Drop for Saves {
    fn drop(&mut self) {
        WRITTEN.lock().unwrap().write();
    }
}

/// How often at most a game's saves are written to the drive, which is slow: some games save many times a second.
const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// The running game's saves: by file, those on the drive and those still to be written there.
#[derive(Default)]
struct Written {
    folder: String,
    on_drive: BTreeMap<String, Vec<u8>>,
    waiting: BTreeMap<String, Vec<u8>>,
    last: Option<std::time::Instant>,
}
static WRITTEN: Mutex<Written> = Mutex::new(Written { folder: String::new(), on_drive: BTreeMap::new(), waiting: BTreeMap::new(), last: None });
impl Written {
    fn due(&self) -> bool {
        self.last.is_none_or(|at| at.elapsed() >= SAVE_EVERY)
    }
    /// Writes those waiting, each beside its name first, so a console turned off midway leaves the last save whole.
    fn write(&mut self) -> bool {
        let mut all = true;
        for (path, data) in std::mem::take(&mut self.waiting) {
            let new = format!("{}/new.tmp", self.folder);
            let done = fs::write(&new, &data).is_ok() && {
                let _ = fs::remove_file(&path);
                fs::rename(&new, &path).is_ok()
            };
            if done {
                self.on_drive.insert(path, data);
            }
            all &= done;
        }
        self.last = Some(std::time::Instant::now());
        all
    }
}

/// Writes the running game's saves that have waited long enough.
pub fn write_saves() {
    let mut written = WRITTEN.lock().unwrap();
    if !written.waiting.is_empty() && written.due() {
        written.write();
    }
}

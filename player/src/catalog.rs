//! Flashpoint Archive's database, read from its own web pages: the search page for lists, and the web player's page of an
//! entry for its details, the address of its GameZIP and the command that starts it.

use crate::net::{self, Failure, Progress};
use std::sync::{Arc, OnceLock};

const SEARCH: &str = "https://flashpointarchive.org/search?advanced=true\
    &field=platforms&filter=exactWhitelist&value=Flash&field=library&filter=exactWhitelist&value=arcade";
const ENTRY: &str = "https://ooooooooo.ooo/?id=";
const IMAGES: &str = "https://infinity.unstable.life/images";
pub const PAGE: usize = 100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub developer: String,
    /// Flashpoint hides it unless asked for NSFW games.
    pub extreme: bool,
}
/// The tags Flashpoint hides by. Its list of games doesn't mark them, though a game's own page does (data-extreme-tags).
const EXTREME_TAGS: [&str; 14] = [
    "Adult", "Bestiality", "Gore", "Hentai", "Incest", "Porn", "Racism", "Scat", "Sex Simulator", "Sexual Content", "Sexual Violence",
    "Strong Language", "Strong Violence", "Vore",
];

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    DateAdded,
    Title,
    Developer,
    Publisher,
    ReleaseDate,
    DateModified,
}
impl Sort {
    pub const ALL: [Self; 6] = [Self::DateAdded, Self::Title, Self::Developer, Self::Publisher, Self::ReleaseDate, Self::DateModified];
    pub fn label(self) -> &'static str {
        match self {
            Self::DateAdded => "Date Added",
            Self::Title => "Title",
            Self::Developer => "Developer",
            Self::Publisher => "Publisher",
            Self::ReleaseDate => "Release Date",
            Self::DateModified => "Date Modified",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::DateAdded => "dateAdded",
            Self::Title => "title",
            Self::Developer => "developer",
            Self::Publisher => "publisher",
            Self::ReleaseDate => "releaseDate",
            Self::DateModified => "dateModified",
        }
    }
}

/// What a game's details can search by, as its tags can.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Field {
    Tag,
    Series,
    Publisher,
    PlayMode,
    Language,
}
impl Field {
    /// As the details page names it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Tag => "Tags",
            Self::Series => "Series",
            Self::Publisher => "Publisher",
            Self::PlayMode => "Play Mode",
            Self::Language => "Language",
        }
    }
    /// One of it, for the search box.
    pub fn one(self) -> &'static str {
        match self {
            Self::Tag => "Tag",
            Self::Series => "Series",
            Self::Publisher => "Publisher",
            Self::PlayMode => "Play mode",
            Self::Language => "Language",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Tag => "tags",
            Self::Series => "series",
            Self::Publisher => "publisher",
            Self::PlayMode => "playMode",
            Self::Language => "language",
        }
    }
}
/// The others than tags, in the order the details show them.
pub const LISTED: [Field; 4] = [Field::Series, Field::Publisher, Field::PlayMode, Field::Language];

/// A language's code, by which the search knows it, from the name a game's page gives.
pub fn language_code(name: &str) -> Option<&'static str> {
    const CODES: &[(&str, &str)] = &[
        ("English", "en"), ("Japanese", "ja"), ("Spanish", "es"), ("French", "fr"), ("German", "de"), ("Portuguese", "pt"),
        ("Russian", "ru"), ("Chinese", "zh"), ("Korean", "ko"), ("Italian", "it"), ("Dutch", "nl"), ("Polish", "pl"),
        ("Turkish", "tr"), ("Swedish", "sv"), ("Finnish", "fi"), ("Norwegian", "no"), ("Danish", "da"), ("Czech", "cs"),
        ("Hungarian", "hu"), ("Greek", "el"), ("Hebrew", "he"), ("Arabic", "ar"), ("Indonesian", "id"), ("Malay", "ms"),
        ("Thai", "th"), ("Vietnamese", "vi"), ("Romanian", "ro"), ("Ukrainian", "uk"), ("Bulgarian", "bg"), ("Croatian", "hr"),
        ("Serbian", "sr"), ("Slovak", "sk"), ("Slovenian", "sl"), ("Lithuanian", "lt"), ("Latvian", "lv"), ("Estonian", "et"),
        ("Catalan", "ca"), ("Persian", "fa"), ("Hindi", "hi"), ("Tagalog", "tl"), ("Filipino", "tl"), ("Icelandic", "is"),
        ("Esperanto", "eo"), ("Latin", "la"), ("Basque", "eu"), ("Galician", "gl"), ("Welsh", "cy"), ("Irish", "ga"),
    ];
    CODES.iter().find(|c| c.0.eq_ignore_ascii_case(name.trim())).map(|c| c.1)
}

#[derive(Clone, PartialEq)]
pub struct Query {
    pub text: String,
    /// Only games with this value of a field, if there is one.
    pub filter: Option<(Field, String)>,
    pub sort: Sort,
    pub descending: bool,
    pub nsfw: bool,
    /// Only these games, if given: a collection's or the favorites.
    pub ids: Option<Arc<[String]>>,
}

/// Flashpoint's playlists of Flash games (tools/playlists.py), each a title and its games' ids.
pub fn collections() -> &'static [(&'static str, Arc<[String]>)] {
    static LISTS: OnceLock<Vec<(&'static str, Arc<[String]>)>> = OnceLock::new();
    LISTS.get_or_init(|| {
        let mut lists: Vec<(&str, Vec<String>)> = Vec::new();
        for line in include_str!("collections.txt").lines() {
            if let Some(title) = line.strip_prefix("= ") {
                lists.push((title, Vec::new()));
            } else if valid_id(line)
                && let Some(last) = lists.last_mut()
            {
                last.1.push(line.to_string());
            }
        }
        lists.into_iter().map(|(t, ids)| (t, ids.into())).collect()
    })
}

pub struct Found {
    pub total: usize,
    pub entries: Vec<Entry>,
}

/// A page of results, counted from 0.
pub fn search(query: &Query, page: usize) -> Result<Found, Failure> {
    let mut url = String::from(SEARCH);
    let text = query.text.trim();
    if !text.is_empty() {
        url += "&field=title&filter=whitelist&value=";
        url.extend(url::form_urlencoded::byte_serialize(text.as_bytes()));
    }
    if let Some((field, value)) = &query.filter {
        let value = if *field == Field::Language { language_code(value).unwrap_or(value) } else { value };
        url += &format!("&field={}&filter=exactWhitelist&value=", field.key());
        url.extend(url::form_urlencoded::byte_serialize(value.as_bytes()));
    }
    if let Some(ids) = &query.ids {
        if ids.is_empty() {
            return Ok(Found { total: 0, entries: Vec::new() });
        }
        for id in ids.iter() {
            url += "&field=id&filter=exactWhitelist&value=";
            url += id;
        }
    }
    url += &format!("&sort={}&dir={}&page={}", query.sort.key(), if query.descending { "desc" } else { "asc" }, page + 1);
    if query.nsfw {
        url += "&nsfw=true";
    }
    let body = net::get(&url, None, &Progress::default())?;
    parse_search(&String::from_utf8_lossy(&body)).ok_or(Failure::Other)
}

fn parse_search(html: &str) -> Option<Found> {
    let total = between(html, "fp-search-total\">", "</div>")?;
    let total = between(total, "<b>", "</b>").map_or(0, |n| n.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0));
    let entries = html
        .split("class=\"fp-search-result\"")
        .skip(1)
        .filter_map(|part| {
            let id = between(part, "/view?id=", "\"")?;
            let title = between(between(part, "fp-search-result-title\"", "/a>")?, ">", "<")?;
            let developer = between(part, "fp-search-result-creator\">", "</span>").unwrap_or("");
            let developer = text_of(developer);
            let tags = text_of(between(part, "fp-search-result-tags\">", "</span>").unwrap_or(""));
            valid_id(id).then(|| Entry {
                id: id.to_string(),
                title: text_of(title),
                developer: developer.strip_prefix("by ").unwrap_or(&developer).to_string(),
                extreme: tags.split(" - ").any(|t| EXTREME_TAGS.contains(&t)),
            })
        })
        .collect();
    Some(Found { total, entries })
}

#[derive(Clone, Debug, Default)]
pub struct Details {
    /// Where the GameZIP is, if the entry has one.
    pub zip: Option<String>,
    /// Where files that aren't in a GameZIP are, by host and path.
    pub legacy: String,
    pub launch: String,
    pub size: String,
    pub extreme: bool,
    pub tags: Vec<String>,
    /// The values of LISTED's fields, which can be searched by as tags are.
    pub listed: Vec<(Field, Vec<String>)>,
    /// Names and values, as the page orders them.
    pub fields: Vec<(String, String)>,
}
impl Details {
    pub fn field(&self, name: &str) -> &str {
        self.fields.iter().find(|f| f.0 == name).map_or("", |f| &f.1)
    }
    pub fn listed(&self, field: Field) -> &[String] {
        self.listed.iter().find(|l| l.0 == field).map_or(&[], |l| &l.1)
    }
    /// What can be searched by, in the order the details show it: the tags, then LISTED's. A language only if the
    /// search knows its code.
    pub fn links(&self) -> Vec<(Field, String)> {
        let mut out: Vec<(Field, String)> = self.tags.iter().map(|t| (Field::Tag, t.clone())).collect();
        for field in LISTED {
            for value in self.listed(field) {
                if field != Field::Language || language_code(value).is_some() {
                    out.push((field, value.clone()));
                }
            }
        }
        out
    }
}

pub fn details(id: &str) -> Result<Details, Failure> {
    let body = net::get(&format!("{ENTRY}{id}"), None, &Progress::default())?;
    parse_details(&String::from_utf8_lossy(&body)).ok_or(Failure::Other)
}

fn parse_details(html: &str) -> Option<Details> {
    let attribute = |name: &str| between(html, &format!("{name}=\""), "\"").map(text_of).unwrap_or_default();
    let mut d = Details {
        zip: Some(attribute("data-game-zip")).filter(|z| z.starts_with("https://")),
        legacy: attribute("data-legacy-server"),
        launch: attribute("data-launch-command"),
        extreme: !attribute("data-extreme-tags").is_empty(),
        ..Default::default()
    };
    // The entry's own fields come first; the game data's after it has a date of its own. There may be several game data,
    // each with its date added and size, and the size is that of the one the zip is.
    let (mut added, mut sizes) = (String::new(), Vec::new());
    for part in html.split("class=\"field\">").skip(1) {
        let Some(name) = part.split_once("</div>").map(|p| text_of(p.0)) else { continue };
        let name = name.trim_end_matches(':').to_string();
        let Some(value) = between(part, "class=\"value\">", "</div>") else { continue };
        if name == "Tags" {
            d.tags = value.split("<li>").skip(1).filter_map(|t| t.split_once('<')).map(|t| text_of(t.0)).collect();
        } else if name == "Size" {
            sizes.push((std::mem::take(&mut added), text_of(value)));
        } else if name == "Date Added" && d.fields.iter().any(|f| f.0 == name) {
            added = text_of(value);
        } else if let Some(field) = LISTED.iter().find(|f| f.name() == name).filter(|f| !d.listed.iter().any(|l| l.0 == **f)) {
            let values: Vec<String> = if value.contains("<li>") {
                value.split("<li>").skip(1).filter_map(|t| t.split_once('<')).map(|t| text_of(t.0)).collect()
            } else {
                text_of(value).split(';').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()
            };
            d.listed.push((*field, values));
        } else if !d.fields.iter().any(|f| f.0 == name) {
            // Several values are a list's items.
            d.fields.push((name, text_of(&value.replace("</li><li>", ", "))));
        }
    }
    let zip_added = d.zip.as_deref().and_then(zip_added);
    d.size = sizes.iter().find(|s| zip_added.as_deref() == Some(s.0.as_str())).or(sizes.first()).map(|s| s.1.clone()).unwrap_or_default();
    (!d.launch.is_empty()).then_some(d)
}

/// When a GameZIP was added, as the page writes it, as in "4/17/2024, 8:45:21 PM": its name ends in that, in
/// milliseconds since 1970 (UTC, as the page's dates are).
fn zip_added(zip: &str) -> Option<String> {
    let ms: i64 = zip.strip_suffix(".zip")?.rsplit('-').next()?.parse().ok()?;
    let (days, second) = (ms.div_euclid(86_400_000), ms.div_euclid(1000).rem_euclid(86_400));
    // Days to a date, as in Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    let (h12, half) = (if hour % 12 == 0 { 12 } else { hour % 12 }, if hour < 12 { "AM" } else { "PM" });
    Some(format!("{month}/{day}/{year}, {h12}:{minute:02}:{second:02} {half}"))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}
pub fn logo(id: &str) -> String {
    format!("{IMAGES}/Logos/{}/{}/{id}.png?type=jpg", &id[..2], &id[2..4])
}
pub fn screenshot(id: &str) -> String {
    format!("{IMAGES}/Screenshots/{}/{}/{id}.png?type=jpg", &id[..2], &id[2..4])
}

pub fn between<'a>(text: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let start = text.find(before)? + before.len();
    let end = text[start..].find(after)?;
    Some(&text[start..start + end])
}

/// HTML's text: no tags, line breaks kept, and entities as their characters.
pub fn text_of(html: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(html.len()), html);
    while let Some(at) = rest.find(['<', '&']) {
        out += &rest[..at];
        rest = &rest[at..];
        if rest.starts_with('<') {
            let Some(end) = rest.find('>') else { break };
            if rest[..end].starts_with("<br") {
                out.push('\n');
            }
            rest = &rest[end + 1..];
            continue;
        }
        let known = rest.find(';').filter(|&end| end < 12).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let n = name.strip_prefix('#')?;
                    let code = n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok());
                    char::from_u32(code?)?
                }
            };
            Some((c, end))
        });
        match known {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out += rest;
    out.trim().to_string()
}

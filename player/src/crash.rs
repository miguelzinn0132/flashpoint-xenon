//! After the program failed: the end of its log, which the host wrote to crash.txt (host/crash.c), sent if the player
//! agrees to a receiver that posts it where the project's crashes are looked at. Its code and limits are kept apart
//! from the program; it takes only reports in this shape, a few an hour from one place.

use crate::host;

const FILE: &str = "/crash.txt";
const RECEIVER: &str = "https://fpx-logs.fpx-logs.workers.dev";
/// The receiver takes 100 KB at most; the host keeps 64 KB of the log.
const MOST_BYTES: usize = 96 * 1024;

#[derive(Clone, Debug)]
pub struct Report {
    /// What the host said as it failed, or the message of the game's panic.
    pub reason: String,
    /// The game being played, if one was.
    pub game: Option<String>,
    log: String,
}

/// The report the last run left, if it failed.
pub fn pending() -> Option<Report> {
    let text = std::fs::read_to_string(FILE).ok()?;
    let (head, log) = text.split_once("\n---\n")?;
    let mut reason = head.strip_prefix("reason: ")?.trim().to_string();
    let lines: Vec<&str> = log.lines().collect();
    // Rust prints where it panicked and then why; the why says more than "unreachable".
    if let Some(at) = lines.iter().rposition(|l| l.contains("panicked at "))
        && let Some(why) = lines.get(at + 1)
    {
        let place = lines[at].split("panicked at ").nth(1).unwrap_or("").trim_end_matches(':');
        let place = place.rsplit('/').next().unwrap_or(place);
        reason = format!("{}: {}", place, why.trim());
    }
    // Out of memory, Rust says how much was asked for.
    if let Some(line) = lines.iter().rev().find(|l| l.starts_with("memory allocation of ")) {
        reason = format!("out of memory: {}", line.trim());
    }
    // The last game started, unless the launcher came back after it.
    let started = lines.iter().rposition(|l| l.contains("playing: "));
    let ended = lines.iter().rposition(|l| l.contains("after the game: "));
    let game = match (started, ended) {
        (Some(s), e) if e.is_none_or(|e| e < s) => lines[s].split("playing: ").nth(1).map(|g| g.trim().to_string()),
        _ => None,
    };
    Some(Report { reason, game, log: log.to_string() })
}

/// Sends it; the file goes once it's sent.
pub fn send(report: &Report) -> Result<(), String> {
    let mut body = format!(
        "flashpoint-xenon crash report\nversion: {}\ngame: {}\nreason: {}\n---\n",
        crate::update::VERSION,
        report.game.as_deref().unwrap_or(""),
        report.reason.replace('\n', " "),
    );
    // The end of the log, from a whole line, if it's too long.
    let room = MOST_BYTES.saturating_sub(body.len());
    let mut log = &report.log[..];
    if log.len() > room {
        let mut cut = log.len() - room;
        while !log.is_char_boundary(cut) {
            cut += 1;
        }
        log = &log[cut..];
        log = log.split_once('\n').map_or(log, |(_, rest)| rest);
    }
    body.push_str(log);
    match host::post(RECEIVER, body.as_bytes()) {
        200 => {
            discard();
            Ok(())
        }
        429 => Err("Too many reports were sent from here lately. It'll be asked again at the next start.".into()),
        -3 => Err("The console isn't connected to the internet. It'll be asked again at the next start.".into()),
        s if s > 0 => Err(format!("The receiver answered {s}. It'll be asked again at the next start.")),
        _ => Err("It couldn't be sent. It'll be asked again at the next start.".into()),
    }
}

/// Forgets it, unsent.
pub fn discard() {
    let _ = std::fs::remove_file(FILE);
}

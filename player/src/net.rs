//! Downloads on threads of their own, each keeping its connections (host/net.c).

use crate::host;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const THREADS: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// The server's answer, when it isn't 200.
    Status(i32),
    Certificate,
    Offline,
    Cancelled,
    Disk,
    Other,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(404) => write!(f, "The server doesn't have this file."),
            Self::Status(s) => write!(f, "The server answered with error {s}."),
            Self::Certificate => write!(f, "The server's certificate couldn't be checked. Is the console's date right?"),
            Self::Offline => write!(f, "The server can't be reached. Is the console online?"),
            Self::Cancelled => write!(f, "Cancelled."),
            Self::Disk => write!(f, "The file couldn't be written. Is the drive full?"),
            Self::Other => write!(f, "The download failed."),
        }
    }
}

/// Bytes so far, bytes in all, and whether to stop.
#[derive(Default)]
pub struct Progress([AtomicU32; 3]);
impl Progress {
    pub fn bytes(&self) -> (u32, u32) {
        (self.0[0].load(Ordering::Relaxed), self.0[1].load(Ordering::Relaxed))
    }
    pub fn stop(&self) {
        self.0[2].store(1, Ordering::Relaxed);
    }
    pub fn stopped(&self) -> bool {
        self.0[2].load(Ordering::Relaxed) != 0
    }
}

pub fn get(url: &str, path: Option<&str>, progress: &Progress) -> Result<Vec<u8>, Failure> {
    if progress.stopped() {
        return Err(Failure::Cancelled);
    }
    match host::get(url, path, &progress.0) {
        (200, body) => Ok(body),
        (-2, _) => Err(Failure::Certificate),
        (-3, _) => Err(Failure::Offline),
        (-4, _) => Err(Failure::Cancelled),
        (-5, _) => Err(Failure::Disk),
        (s, _) if s > 0 => Err(Failure::Status(s)),
        _ => Err(Failure::Other),
    }
}

type Job = Box<dyn FnOnce() + Send>;
struct Queue {
    jobs: Mutex<Vec<Job>>,
    waiting: Condvar,
}
#[derive(Clone)]
pub struct Workers(Arc<Queue>);
impl Workers {
    pub fn new() -> Self {
        let queue = Arc::new(Queue { jobs: Mutex::new(Vec::new()), waiting: Condvar::new() });
        for n in 0..THREADS {
            let queue = queue.clone();
            let work = move || loop {
                let mut jobs = queue.jobs.lock().unwrap();
                let job = loop {
                    // The newest first: what the player is looking at now.
                    match jobs.pop() {
                        Some(job) => break job,
                        None => jobs = queue.waiting.wait(jobs).unwrap(),
                    }
                };
                drop(jobs);
                job();
            };
            if let Err(e) = std::thread::Builder::new().name(format!("net {n}")).stack_size(512 << 10).spawn(work) {
                eprintln!("a download thread: {e}");
            }
        }
        Self(queue)
    }
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        self.0.jobs.lock().unwrap().push(Box::new(job));
        self.0.waiting.notify_one();
    }
}

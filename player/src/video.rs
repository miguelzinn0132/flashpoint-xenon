//! Videos, decoded on a thread of their own. On the console a frame of VP6 takes longer than a frame of the game, and
//! Ruffle's own backend decodes on the game's thread, so a video slowed the whole game to a crawl. Here the game's
//! thread only hands the frames over and, once one is done, copies its colours to the picture; the decoding thread
//! also turns the frames into colours, natively. A frame shows up a little after Ruffle asks for it, as in Flash.

use crate::stamp::picture;
use ruffle_render::backend::RenderBackend;
use ruffle_render::bitmap::{Bitmap, BitmapFormat, BitmapHandle, BitmapInfo, PixelRegion};
use ruffle_video::VideoStreamHandle;
use ruffle_video::backend::VideoBackend;
use ruffle_video::error::Error;
use ruffle_video::frame::{EncodedFrame, FrameDependency};
use ruffle_video_software::decoder::{VideoDecoder, h263, screen, vp6};
use slotmap::SlotMap;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use swf::{VideoCodec, VideoDeblocking};

/// How many of a stream's frames may wait to be decoded before it skips ahead to the newest keyframe among them.
const BEHIND: usize = 12;

#[derive(Clone, Copy)]
struct Kind {
    codec: VideoCodec,
    size: (u16, u16),
    filter: VideoDeblocking,
}
fn decoder(kind: Kind) -> Option<Box<dyn VideoDecoder>> {
    Some(match kind.codec {
        VideoCodec::H263 => Box::new(h263::H263Decoder::new(kind.filter)),
        VideoCodec::Vp6 => Box::new(vp6::Vp6Decoder::new(false, kind.size)),
        VideoCodec::Vp6WithAlpha => Box::new(vp6::Vp6Decoder::new(true, kind.size)),
        VideoCodec::ScreenVideo => Box::new(screen::ScreenVideoDecoder::new()),
        _ => return None,
    })
}

struct Job {
    stream: u64,
    kind: Kind,
    id: u32,
    key: bool,
    data: Vec<u8>,
}
/// A frame decoded, in RGBA.
struct Done {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}
#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    /// Each stream's newest frame done and not yet shown.
    done: HashMap<u64, Done>,
    /// Each stream's frames handed over and not yet decoded, or dropped.
    waiting: HashMap<u64, usize>,
    /// Pixels shown already, to decode into again.
    spare: Vec<Vec<u8>>,
    started: bool,
    /// The game is over: the thread ends.
    ended: bool,
}
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn work(shared: Arc<Shared>) {
    let mut decoders: HashMap<u64, Option<Box<dyn VideoDecoder>>> = HashMap::new();
    loop {
        let (job, mut rgba) = {
            let mut s = shared.lock();
            while s.jobs.is_empty() && !s.ended {
                s = shared.changed.wait(s).unwrap_or_else(|e| e.into_inner());
            }
            if s.ended {
                return;
            }
            skip_ahead(&mut s);
            let job = s.jobs.pop_front().expect("a job");
            (job, s.spare.pop().unwrap_or_default())
        };
        let decoder = decoders.entry(job.stream).or_insert_with(|| decoder(job.kind));
        let mut size = None;
        if let Some(decoder) = decoder {
            let frame = EncodedFrame { codec: job.kind.codec, data: &job.data, frame_id: job.id };
            let decoded = decoder.decode_frame_dyn(frame, &mut |b: Bitmap<'_>| {
                let (w, h) = (b.width(), b.height());
                rgba.resize((w * h * 4) as usize, 0);
                if b.format() == BitmapFormat::Yuv420p {
                    crate::host::yuv_to_rgba(w, h, b.data(), &mut rgba);
                } else {
                    rgba.copy_from_slice(b.to_rgba().data());
                }
                size = Some((w, h));
            });
            if let Err(e) = decoded {
                tracing::warn!("video frame {}: {e}", job.id);
            }
        }
        let mut s = shared.lock();
        if let Some(n) = s.waiting.get_mut(&job.stream) {
            *n = n.saturating_sub(1);
        }
        match size {
            Some((w, h)) => {
                if let Some(old) = s.done.insert(job.stream, Done { w, h, rgba }) {
                    s.spare.push(old.rgba);
                }
            }
            None => s.spare.push(rgba),
        }
        s.spare.truncate(2);
        shared.changed.notify_all();
    }
}

/// The first stream with too many frames waiting is moved on to the newest keyframe among them.
fn skip_ahead(s: &mut State) {
    let Some((&stream, _)) = s.waiting.iter().find(|&(_, &n)| n > BEHIND) else { return };
    let Some(key) = s.jobs.iter().rposition(|j| j.stream == stream && j.key) else { return };
    let mut dropped = 0;
    let mut n = 0;
    s.jobs.retain(|j| {
        let keep = j.stream != stream || n >= key;
        n += 1;
        dropped += !keep as usize;
        keep
    });
    if let Some(w) = s.waiting.get_mut(&stream) {
        *w -= dropped;
    }
}

struct Stream {
    id: u64,
    kind: Kind,
    /// Tells keyframes apart, without decoding.
    inspector: Option<Box<dyn VideoDecoder>>,
    bitmap: Option<(BitmapHandle, u32, u32)>,
}
#[derive(Default)]
struct Inner {
    streams: SlotMap<VideoStreamHandle, Stream>,
    shared: Arc<Shared>,
    next: u64,
}
impl Inner {
    /// Copies a stream's newest frame done to its picture. With no renderer to make the picture, one that isn't
    /// there yet or has the wrong size waits for the next frame Ruffle asks for.
    fn show(&mut self, handle: VideoStreamHandle, renderer: Option<&mut dyn RenderBackend>) -> bool {
        let Some(stream) = self.streams.get_mut(handle) else { return false };
        let mut s = self.shared.lock();
        let Some(done) = s.done.remove(&stream.id) else { return false };
        let fits = stream.bitmap.as_ref().is_some_and(|&(_, w, h)| (w, h) == (done.w, done.h));
        if fits {
            let (bitmap, w, h) = stream.bitmap.as_ref().expect("a picture");
            if let Some(p) = picture(bitmap) {
                p.write(PixelRegion::for_whole_size(*w, *h), &done.rgba);
            }
        } else if let Some(renderer) = renderer {
            drop(s);
            match renderer.register_bitmap(Bitmap::new(done.w, done.h, BitmapFormat::Rgba, &done.rgba[..])) {
                Ok(bitmap) => stream.bitmap = Some((bitmap, done.w, done.h)),
                Err(e) => tracing::warn!("a video's picture: {e}"),
            }
            s = self.shared.lock();
        } else {
            s.done.insert(stream.id, done);
            return false;
        }
        s.spare.push(done.rgba);
        s.spare.truncate(2);
        true
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shared.lock().ended = true;
        self.shared.changed.notify_all();
    }
}

/// What the player is given as its video backend, and the game's loop keeps to show frames that finish between
/// Ruffle's asking.
#[derive(Clone, Default)]
pub struct Videos(Rc<RefCell<Inner>>);
impl Videos {
    /// Shows the frames done since; whether there were any.
    pub fn show(&self) -> bool {
        let mut inner = self.0.borrow_mut();
        let handles: Vec<_> = inner.streams.keys().collect();
        let mut any = false;
        for handle in handles {
            any |= inner.show(handle, None);
        }
        any
    }
}
impl VideoBackend for Videos {
    fn register_video_stream(&mut self, _num_frames: u32, size: (u16, u16), codec: VideoCodec, filter: VideoDeblocking) -> Result<VideoStreamHandle, Error> {
        let kind = Kind { codec, size, filter };
        let inspector = decoder(kind).ok_or(Error::UnsupportedCodec(codec))?;
        let mut inner = self.0.borrow_mut();
        let shared = inner.shared.clone();
        {
            let mut s = shared.lock();
            if !s.started {
                let worker = shared.clone();
                if let Err(e) = std::thread::Builder::new().name("video".into()).stack_size(1 << 20).spawn(move || work(worker)) {
                    eprintln!("no thread for videos: {e}");
                    return Err(Error::DecodingNotSupported);
                }
                s.started = true;
            }
        }
        inner.next += 1;
        let id = inner.next;
        Ok(inner.streams.insert(Stream { id, kind, inspector: Some(inspector), bitmap: None }))
    }
    fn preload_video_stream_frame(&mut self, stream: VideoStreamHandle, encoded_frame: EncodedFrame<'_>) -> Result<FrameDependency, Error> {
        let mut inner = self.0.borrow_mut();
        let stream = inner.streams.get_mut(stream).ok_or(Error::VideoStreamIsNotRegistered)?;
        stream.inspector.as_mut().ok_or(Error::DecodingNotSupported)?.preload_frame(encoded_frame)
    }
    fn configure_video_stream_decoder(&mut self, _stream: VideoStreamHandle, _configuration_data: &[u8]) -> Result<(), Error> {
        // None of the software decoders need it.
        Ok(())
    }
    fn decode_video_stream_frame(&mut self, handle: VideoStreamHandle, encoded_frame: EncodedFrame<'_>, renderer: &mut dyn RenderBackend) -> Result<BitmapInfo, Error> {
        let mut inner = self.0.borrow_mut();
        let shared = inner.shared.clone();
        let stream = inner.streams.get_mut(handle).ok_or(Error::VideoStreamIsNotRegistered)?;
        let key = stream.inspector.as_mut().and_then(|i| i.preload_frame(EncodedFrame { ..encoded_frame }).ok());
        let (id, first) = (stream.id, stream.bitmap.is_none());
        {
            let mut s = shared.lock();
            s.jobs.push_back(Job {
                stream: id,
                kind: stream.kind,
                id: encoded_frame.frame_id,
                key: matches!(key, Some(FrameDependency::None)),
                data: encoded_frame.data.to_vec(),
            });
            *s.waiting.entry(id).or_default() += 1;
            shared.changed.notify_all();
            // Ruffle wants a picture back: the first time, the frame has to be done for there to be one.
            while first && !s.done.contains_key(&id) && s.waiting.get(&id).is_some_and(|&n| n > 0) {
                s = shared.changed.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        }
        inner.show(handle, Some(renderer));
        let stream = inner.streams.get(handle).ok_or(Error::VideoStreamIsNotRegistered)?;
        let (bitmap, width, height) = stream.bitmap.as_ref().ok_or(Error::DecoderNoOutputFrame)?;
        Ok(BitmapInfo { handle: bitmap.clone(), width: *width, height: *height })
    }
}

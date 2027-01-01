//! The process that decodes on the GPU, and this one's side of it
//! (ADR-0082). The graphics driver ends a process whose work the kernel
//! refuses, for want of memory for instance: that must not be the
//! browser's. What dies with the helper is the decoders, and software goes
//! on with their videos.
//!
//! Requests and replies go over a socket, one at a time. A request is four
//! numbers (what, whose, an argument, the payload's length) and a payload;
//! a reply is three numbers (an error or 0, how far the stream reorders,
//! how many pictures) and the pictures, each with the two file descriptors
//! of its planes.

use crate::dmabuf::{DmaBuf, Plane};
use crate::vaapi;
use rustix::fs::{FlockOperation, MemfdFlags, flock, memfd_create};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Error, ErrorKind, IoSlice, IoSliceMut, Read, Result, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const OPEN: u64 = 1;
const DECODE: u64 = 2;
const FLUSH: u64 = 3;
/// Without a reply, as [`RELEASE`].
const CLOSE: u64 = 4;
const RELEASE: u64 = 5;
const READ: u64 = 6;

/// A picture in a reply: its time, size, memory (pool and surface), number,
/// modifier, and the planes' offsets and strides.
type Record = [u64; 11];

/// The render node, for the helper.
const NODE_VARIABLE: &str = "CHROMINOS_VIDEO_NODE";

fn send_numbers<const N: usize>(s: &mut UnixStream, n: [u64; N]) -> Result<()> {
    s.write_all(&n.map(u64::to_le_bytes).concat())
}

fn numbers<const N: usize>(s: &mut UnixStream) -> Result<[u64; N]> {
    let mut out = [0; N];
    for n in &mut out {
        let mut b = [0; 8];
        s.read_exact(&mut b)?;
        *n = u64::from_le_bytes(b);
    }
    Ok(out)
}

/// Sends `bytes` with file descriptors on the first of them.
fn send_with_fds(s: &mut UnixStream, bytes: &[u8], fds: &[BorrowedFd<'_>]) -> Result<()> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !control.push(SendAncillaryMessage::ScmRights(fds)) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let sent = sendmsg(&*s, &[IoSlice::new(bytes)], &mut control, SendFlags::NOSIGNAL)?;
    s.write_all(&bytes[sent..])
}

/// Fills `bytes`, whose first came with `fds` file descriptors.
fn receive_with_fds(s: &mut UnixStream, bytes: &mut [u8], fds: usize) -> Result<Vec<OwnedFd>> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let got = recvmsg(&*s, &mut [IoSliceMut::new(bytes)], &mut control, RecvFlags::CMSG_CLOEXEC)?.bytes;
    let mut out = Vec::new();
    for m in control.drain() {
        if let RecvAncillaryMessage::ScmRights(r) = m {
            out.extend(r);
        }
    }
    if got == 0 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    s.read_exact(&mut bytes[got..])?;
    if out.len() == fds { Ok(out) } else { Err(ErrorKind::InvalidData.into()) }
}

// ---- The helper's side.

/// Runs the helper if this process was started as one (see
/// [`Connection::start`]): returns once the browser is gone.
pub(crate) fn serve() {
    let Some(node) = std::env::var_os(NODE_VARIABLE) else { return };
    vaapi::use_node(Path::new(&node));
    let Ok(socket) = std::io::stdin().as_fd().try_clone_to_owned() else { return };
    let mut s = UnixStream::from(socket);
    let mut decoders: HashMap<u64, vaapi::Decoder> = HashMap::new();
    let mut frames: HashMap<u64, vaapi::GpuPicture> = HashMap::new();
    let mut next = 0;
    while let Ok(request) = numbers(&mut s) {
        if answer(&mut s, request, &mut decoders, &mut frames, &mut next).is_err() {
            break;
        }
    }
}

fn answer(
    s: &mut UnixStream,
    [what, id, argument, len]: [u64; 4],
    decoders: &mut HashMap<u64, vaapi::Decoder>,
    frames: &mut HashMap<u64, vaapi::GpuPicture>,
    next: &mut u64,
) -> Result<()> {
    let mut payload = vec![0; usize::try_from(len).map_err(Error::other)?];
    s.read_exact(&mut payload)?;
    let pictures = match what {
        OPEN => {
            let decoder = vaapi::Decoder::new(&payload, i32::try_from(argument).unwrap_or(0));
            let reply = decoder.as_ref().map_or([1, 0, 0], |d| [0, u64::from(d.reorder()), 0]);
            decoders.extend(decoder.map(|d| (id, d)));
            return send_numbers(s, reply);
        }
        DECODE => decoders.get_mut(&id).map(|d| d.decode(&payload, argument.cast_signed())),
        FLUSH => decoders.get_mut(&id).map(vaapi::Decoder::flush),
        CLOSE => {
            decoders.remove(&id);
            return Ok(());
        }
        RELEASE => {
            frames.remove(&id);
            return Ok(());
        }
        READ => {
            let Some(rgba) = frames.get(&id).and_then(vaapi::GpuPicture::to_rgba) else { return send_numbers(s, [1, 0, 0]) };
            let mut file = File::from(memfd_create("chrominos-picture", MemfdFlags::CLOEXEC)?);
            file.write_all(&rgba)?;
            send_numbers(s, [0, 0, 0])?;
            return send_with_fds(s, &[0], &[file.as_fd()]);
        }
        _ => return Err(ErrorKind::InvalidData.into()),
    };
    let pictures = pictures.unwrap_or(Err(-1)).and_then(|all| {
        let export = |(pts, p): (i64, vaapi::GpuPicture)| p.dmabuf().map(|d| (pts, p, d)).ok_or(-1);
        all.into_iter().map(export).collect::<std::result::Result<Vec<_>, i32>>()
    });
    let pictures = match pictures {
        Ok(p) => p,
        Err(e) => return send_numbers(s, [i64::from(e).cast_unsigned(), 0, 0]),
    };
    let reorder = decoders.get(&id).map_or(0, vaapi::Decoder::reorder);
    send_numbers(s, [0, u64::from(reorder), pictures.len() as u64])?;
    for (pts, picture, d) in pictures {
        *next += 1;
        let (size, memory, [a, b]) = (picture.size, picture.memory, &d.planes);
        let record: Record = [
            pts.cast_unsigned(),
            size.0.into(),
            size.1.into(),
            memory.0,
            memory.1.into(),
            *next,
            d.modifier,
            a.offset.into(),
            b.offset.into(),
            a.stride.into(),
            b.stride.into(),
        ];
        send_with_fds(s, &record.map(u64::to_le_bytes).concat(), &[a.fd.as_fd(), b.fd.as_fd()])?;
        frames.insert(*next, picture);
    }
    Ok(())
}

// ---- The browser's side.

/// How long the helper may take: the first request opens the driver.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Helpers lost before no more is started.
const MAX_LOST: usize = 3;

/// Decoders on the GPU at once; videos beyond them decode in software. A
/// FirePro D300 (UVD 3.1) runs ten, all programs together
/// (`h264::tests::decoders_at_once`).
const MAX_DECODERS: usize = 4;

/// As [`MAX_DECODERS`], which only the test that measures it changes.
pub(crate) static LIMIT: AtomicUsize = AtomicUsize::new(MAX_DECODERS);

/// The error of a decoder whose helper is gone.
pub(crate) const LOST: i32 = i32::MIN + 1;

static NODE: OnceLock<PathBuf> = OnceLock::new();
static OFF: AtomicBool = AtomicBool::new(false);

/// Decodes videos opened from here on with the GPU of this render node.
/// The first call decides.
pub(crate) fn use_node(node: &Path) {
    let _ = NODE.set(node.to_owned());
}

/// Decodes no more videos on the GPU.
pub(crate) fn stop() {
    OFF.store(true, Ordering::Relaxed);
}

/// The helper, as long as it runs.
struct Connection {
    socket: UnixStream,
    child: Child,
    /// Which helper it is: numbers of another mean nothing to it.
    epoch: u64,
}

impl Connection {
    fn start(epoch: u64) -> Option<Self> {
        let (socket, theirs) = UnixStream::pair().ok()?;
        socket.set_read_timeout(Some(TIMEOUT)).ok()?;
        socket.set_write_timeout(Some(TIMEOUT)).ok()?;
        let mut command = Command::new(std::env::current_exe().ok()?);
        #[cfg(not(test))]
        command.arg(crate::DECODER_ARGUMENT);
        #[cfg(test)]
        command.args(["h264::tests::helper", "--exact", "--ignored", "--nocapture"]);
        let child = command.env(NODE_VARIABLE, NODE.get()?).stdin(OwnedFd::from(theirs)).stdout(Stdio::null()).spawn().ok()?;
        Some(Self { socket, child, epoch })
    }

    fn send(&mut self, what: u64, id: u64, argument: u64, payload: &[u8]) -> Result<()> {
        send_numbers(&mut self.socket, [what, id, argument, payload.len() as u64])?;
        self.socket.write_all(payload)
    }

    /// A request's reply: how far the stream reorders, and the pictures.
    fn ask(&mut self, what: u64, id: u64, argument: u64, payload: &[u8]) -> Result<std::result::Result<Reply, i32>> {
        self.send(what, id, argument, payload)?;
        let [error, reorder, count] = numbers(&mut self.socket)?;
        if error != 0 {
            return Ok(Err(i32::try_from(error.cast_signed()).unwrap_or(-1)));
        }
        let mut pictures = Vec::new();
        for _ in 0..count {
            let mut bytes = [0; size_of::<Record>()];
            let fds = receive_with_fds(&mut self.socket, &mut bytes, 2)?;
            let mut n = bytes.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b));
            let mut number = || n.next().unwrap_or(0);
            let small = |v: u64| u32::try_from(v).map_err(Error::other);
            let pts = number().cast_signed();
            let size = (small(number())?, small(number())?);
            let memory = (self.epoch << 32 | number(), small(number())?);
            let (frame, modifier) = (number(), number());
            let (offsets, strides) = ([small(number())?, small(number())?], [small(number())?, small(number())?]);
            let mut fds = fds.into_iter().zip(offsets.into_iter().zip(strides)).map(|(fd, (offset, stride))| Plane { fd, offset, stride });
            let (Some(a), Some(b)) = (fds.next(), fds.next()) else { return Err(ErrorKind::InvalidData.into()) };
            let buffer = GpuPicture { size, memory, frame, epoch: self.epoch, dmabuf: DmaBuf { modifier, planes: [a, b] } };
            pictures.push(Picture { pts, buffer });
        }
        Ok(Ok(Reply { reorder: i32::try_from(reorder).unwrap_or(0), pictures }))
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Reply {
    reorder: i32,
    pictures: Vec<Picture>,
}

static HELPER: Mutex<Option<Connection>> = Mutex::new(None);
/// Helpers started so far: the last one's epoch.
static STARTED: AtomicU64 = AtomicU64::new(0);
/// Pictures let go of while the helper was busy, and their epoch.
static LET_GO: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Does `f` with the helper of this epoch (`None`: any, started if need
/// be). One that fails is given up.
fn with<R>(epoch: Option<u64>, f: impl FnOnce(&mut Connection) -> Result<R>) -> Option<R> {
    static LOST_SO_FAR: AtomicUsize = AtomicUsize::new(0);
    let mut helper = lock(&HELPER);
    if helper.is_none() && epoch.is_none() {
        *helper = Connection::start(STARTED.fetch_add(1, Ordering::Relaxed) + 1);
    }
    let c = helper.as_mut().filter(|c| epoch.is_none_or(|e| e == c.epoch))?;
    let result = let_go(c).and_then(|()| f(c)).and_then(|r| let_go(c).map(|()| r));
    match result {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("[media] the video decoder's process ended: {e}");
            *helper = None;
            if LOST_SO_FAR.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_LOST {
                stop();
            }
            None
        }
    }
}

fn let_go(c: &mut Connection) -> Result<()> {
    let gone = std::mem::take(&mut *lock(&LET_GO));
    let epoch = c.epoch;
    gone.into_iter().filter(|g| g.0 == epoch).try_for_each(|(_, frame)| c.send(RELEASE, frame, 0, &[]))
}

/// A decoded picture in GPU memory, which the decoder does not use again
/// while this is alive.
pub(crate) struct GpuPicture {
    /// Width and height in pixels.
    pub size: (u32, u32),
    /// The memory holding it: its pool and surface. The same pair is the
    /// same memory for as long as the process runs.
    pub memory: (u64, u32),
    /// That memory, to hand to the compositor.
    pub dmabuf: DmaBuf,
    frame: u64,
    epoch: u64,
}

impl GpuPicture {
    /// The picture copied out of GPU memory, as opaque RGBA rows.
    pub(crate) fn to_rgba(&self) -> Option<Vec<u8>> {
        let file = with(Some(self.epoch), |c| {
            c.send(READ, self.frame, 0, &[])?;
            let [error, ..] = numbers::<3>(&mut c.socket)?;
            if error == 0 { receive_with_fds(&mut c.socket, &mut [0], 1).map(Vec::into_iter) } else { Ok(Vec::new().into_iter()) }
        })?
        .next()?;
        let mut out = vec![0; self.size.0 as usize * self.size.1 as usize * 4];
        std::os::unix::fs::FileExt::read_exact_at(&File::from(file), &mut out, 0).ok()?;
        Some(out)
    }
}

impl Drop for GpuPicture {
    fn drop(&mut self) {
        // The window's thread lets go of pictures too, and must not wait
        // for one being decoded: then the next request takes this along.
        lock(&LET_GO).push((self.epoch, self.frame));
        if let Ok(mut helper) = HELPER.try_lock()
            && let Some(c) = helper.as_mut()
        {
            let _ = let_go(c); // a dead helper shows at the next request
        }
    }
}

/// A picture and its presentation time, in track units.
pub(crate) struct Picture {
    pub pts: i64,
    pub buffer: GpuPicture,
}

/// The decoders in use, and the lock on a file that keeps other Chrominos
/// processes off the GPU meanwhile: with two at once, pictures come late or
/// wrong.
static IN_USE: Mutex<(usize, Option<File>)> = Mutex::new((0, None));

/// One of the decoders allowed.
struct Slot;

impl Slot {
    fn take() -> Option<Self> {
        let mut s = lock(&IN_USE);
        if s.0 >= LIMIT.load(Ordering::Relaxed) {
            return None;
        }
        if s.0 == 0
            && let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR")
        {
            let file = File::options().create(true).append(true).open(PathBuf::from(dir).join("chrominos-video.lock")).ok();
            if file.as_ref().is_some_and(|f| flock(f, FlockOperation::NonBlockingLockExclusive).is_err()) {
                return None;
            }
            s.1 = file;
        }
        s.0 += 1;
        Some(Self)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut s = lock(&IN_USE);
        s.0 -= 1;
        if s.0 == 0 {
            s.1 = None; // closing the file unlocks it
        }
    }
}

pub(crate) struct Decoder {
    id: u64,
    epoch: u64,
    /// Presentation times of the samples given whose pictures are due.
    pending: BTreeSet<i64>,
    /// How many pictures it held for reordering at first, and holds now.
    reorder: (i32, i32),
    /// Given back once `drop` has closed the decoder.
    _slot: Slot,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        with(Some(self.epoch), |c| c.send(CLOSE, self.id, 0, &[]));
    }
}

impl Decoder {
    /// A decoder for the stream with these parameter sets (Annex B), where
    /// a GPU is in use and has room. `reorder`: what [`Decoder::learned`]
    /// said of it.
    pub fn new(headers: &[u8], reorder: i32) -> Option<Self> {
        NODE.get().filter(|_| !OFF.load(Ordering::Relaxed))?;
        let slot = Slot::take()?;
        let (id, epoch, reorder) = Self::open(headers, reorder, None)?;
        Some(Self { id, epoch, pending: BTreeSet::new(), reorder: (reorder, reorder), _slot: slot })
    }

    /// Starts over as a new decoder. Returns whether it could.
    pub fn restart(&mut self, headers: &[u8], reorder: i32) -> bool {
        with(Some(self.epoch), |c| c.send(CLOSE, self.id, 0, &[]));
        let Some((id, _, reorder)) = Self::open(headers, reorder, Some(self.epoch)) else { return false };
        self.id = id;
        self.pending.clear();
        self.reorder = (reorder, reorder);
        true
    }

    fn open(headers: &[u8], reorder: i32, epoch: Option<u64>) -> Option<(u64, u64, i32)> {
        static IDS: AtomicU64 = AtomicU64::new(0);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        let argument = u64::try_from(reorder).unwrap_or(0);
        let (epoch, reply) = with(epoch, |c| Ok((c.epoch, c.ask(OPEN, id, argument, headers)?)))?;
        Some((id, epoch, reply.ok()?.reorder))
    }

    /// Decodes one sample (Annex B) shown at `pts`, and returns the
    /// pictures completed. An error is final: this stream is not for the
    /// GPU, or is damaged.
    pub fn decode(&mut self, annex_b: &[u8], pts: i64) -> std::result::Result<Vec<Picture>, i32> {
        self.pending.insert(pts);
        self.ask(DECODE, pts.cast_unsigned(), annex_b)
    }

    /// The pictures still held for reordering, at the end of the stream.
    pub fn flush(&mut self) -> std::result::Result<Vec<Picture>, i32> {
        let pictures = self.ask(FLUSH, 0, &[]);
        self.pending.clear();
        pictures
    }

    fn ask(&mut self, what: u64, argument: u64, payload: &[u8]) -> std::result::Result<Vec<Picture>, i32> {
        let reply = with(Some(self.epoch), |c| c.ask(what, self.id, argument, payload)).unwrap_or(Err(LOST))?;
        self.reorder.1 = reply.reorder;
        for p in &reply.pictures {
            // In presentation order: one before it that did not come out
            // (damaged) never will, and must not be waited for.
            self.pending = self.pending.split_off(&(p.pts + 1));
        }
        Ok(reply.pictures)
    }

    /// The presentation time of the earliest picture given and not yet
    /// returned.
    pub fn earliest_held(&self) -> Option<i64> {
        self.pending.first().copied()
    }

    /// How far the stream reorders pictures, if that turned out to be
    /// further than it said: a picture was lost, and the samples are to be
    /// decoded again with a decoder that knows.
    pub fn learned(&self) -> Option<i32> {
        (self.reorder.1 > self.reorder.0).then_some(self.reorder.1)
    }
}

/// Ends the helper as the graphics driver does.
#[cfg(test)]
pub(crate) fn kill_helper() {
    if let Some(c) = lock(&HELPER).as_mut() {
        let _ = c.child.kill();
    }
}

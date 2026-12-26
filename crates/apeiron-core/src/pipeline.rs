//! Writes objects into packs in the background.
//!
//! Workers compress and encrypt several objects at once; one thread writes
//! them in the order they were given, so the packs are the same whatever the
//! speed of the workers, and an object is on the disk after those it refers
//! to.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use crate::crypto::Keys;
use crate::error::{Error, Result};
use crate::fsutil;
use crate::id::{ObjectId, ObjectType};
use crate::index;
use crate::pack::{self, FileHash, PackEntry, PackWriter, Packed, Packer};

/// Content waiting to be written; whoever adds more waits. One object may be
/// larger than this.
const MAX_WAITING: usize = 32 * 1024 * 1024;
/// More workers than this only wait for the disk.
const MAX_WORKERS: usize = 16;
/// Small objects are handed over in groups, as waking a thread for each
/// costs more than their compression.
const GROUP_BYTES: usize = 256 * 1024;
const GROUP_LEN: usize = 256;

/// What a worker makes ready for the pack.
pub(crate) enum Input {
    New {
        id: ObjectId,
        ty: ObjectType,
        raw: Vec<u8>,
    },
    /// Bytes as another pack, the one at `from`, stored them; they are
    /// checked to decode to the object.
    Stored {
        entry: PackEntry,
        stored: Vec<u8>,
        from: Arc<PathBuf>,
    },
}

impl Input {
    fn len(&self) -> usize {
        match self {
            Input::New { raw, .. } => raw.len(),
            Input::Stored { stored, .. } => stored.len(),
        }
    }
}

/// Packs without an index before one is written for them: 4 GiB of data.
#[cfg(not(test))]
const LIST_EVERY: usize = 128;
#[cfg(test)]
const LIST_EVERY: usize = 3;

/// The folders of the repository that are written to.
#[derive(Clone)]
pub(crate) struct Dirs {
    pub(crate) tmp: PathBuf,
    pub(crate) packs: PathBuf,
    pub(crate) index: PathBuf,
}

/// Packs that are durable.
#[derive(Default)]
pub(crate) struct Written {
    pub(crate) packs: Vec<(FileHash, Vec<PackEntry>)>,
    /// How many of them, from the first, the files in `indexes` list.
    pub(crate) listed: usize,
    pub(crate) indexes: Vec<PathBuf>,
}

struct State {
    /// Groups no worker has taken yet, with their place in the order.
    todo: VecDeque<(u64, Vec<Input>)>,
    /// Groups in the order they were given; `None` until a worker is done.
    /// The first is the one at place `written`.
    ready: VecDeque<Option<Result<Vec<Packed>>>>,
    written: u64,
    waiting: usize,
    sizes: VecDeque<usize>,
    /// No more groups come.
    closed: bool,
    /// The writer stopped, by an error or because the batch was dropped.
    stopped: bool,
}

struct Shared {
    state: Mutex<State>,
    /// Something in `todo`, or the end.
    work: Condvar,
    /// The first of `ready` is ready, or the end.
    packed: Condvar,
    /// Room for more content, or the end.
    room: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn wait<'a>(on: &Condvar, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
    on.wait(state).unwrap_or_else(PoisonError::into_inner)
}

/// Stops everything if a thread ends by a panic, so that no other waits for
/// it for ever.
struct StopOnPanic<'a>(&'a Shared);

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            stop(self.0);
        }
    }
}

fn stop(shared: &Shared) {
    let mut state = shared.lock();
    state.stopped = true;
    state.todo.clear();
    drop(state);
    shared.work.notify_all();
    shared.packed.notify_all();
    shared.room.notify_all();
}

/// Packs being written in the background.
pub(crate) struct PackPipeline {
    shared: Arc<Shared>,
    dirs: Dirs,
    keys: Keys,
    group: Vec<Input>,
    group_bytes: usize,
    workers: Vec<JoinHandle<()>>,
    max_workers: usize,
    writer: Option<JoinHandle<Result<Written>>>,
}

impl PackPipeline {
    pub(crate) fn new(dirs: Dirs, keys: Keys) -> Self {
        PackPipeline {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    todo: VecDeque::new(),
                    ready: VecDeque::new(),
                    written: 0,
                    waiting: 0,
                    sizes: VecDeque::new(),
                    closed: false,
                    stopped: false,
                }),
                work: Condvar::new(),
                packed: Condvar::new(),
                room: Condvar::new(),
            }),
            dirs,
            keys,
            group: Vec::new(),
            group_bytes: 0,
            workers: Vec::new(),
            max_workers: std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(MAX_WORKERS),
            writer: None,
        }
    }

    /// Adds an object. An error of an earlier one may surface here or in
    /// [`PackPipeline::finish`].
    pub(crate) fn add(&mut self, input: Input) -> Result<()> {
        self.group_bytes += input.len();
        self.group.push(input);
        if self.group_bytes >= GROUP_BYTES || self.group.len() >= GROUP_LEN {
            self.send_group()?;
        }
        Ok(())
    }

    fn send_group(&mut self) -> Result<()> {
        if self.group.is_empty() {
            return Ok(());
        }
        let group = std::mem::take(&mut self.group);
        let size = std::mem::take(&mut self.group_bytes);
        if self.writer.is_none() {
            let shared = self.shared.clone();
            let (dirs, keys) = (self.dirs.clone(), self.keys.clone());
            self.writer = Some(fsutil::spawn("pack-writer", move || {
                let _guard = StopOnPanic(&shared);
                let result = write_packs(&shared, &dirs, &keys);
                stop(&shared);
                result
            })?);
        }
        let mut state = self.shared.lock();
        while !state.stopped && state.waiting > 0 && state.waiting + size > MAX_WAITING {
            state = wait(&self.shared.room, state);
        }
        if state.stopped {
            drop(state);
            return Err(self.writer_error());
        }
        let place = state.written + state.ready.len() as u64;
        state.ready.push_back(None);
        state.sizes.push_back(size);
        state.waiting += size;
        state.todo.push_back((place, group));
        let busy = state.todo.len();
        drop(state);
        self.shared.work.notify_one();
        // Started only when the others do not keep up, so that a small batch
        // costs two threads.
        if self.workers.is_empty() || (busy > 1 && self.workers.len() < self.max_workers) {
            let shared = self.shared.clone();
            let keys = self.keys.clone();
            self.workers.push(fsutil::spawn("packer", move || {
                let _guard = StopOnPanic(&shared);
                pack_groups(&shared, &keys);
            })?);
        }
        Ok(())
    }

    /// Why the writer stopped.
    fn writer_error(&mut self) -> Error {
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(Err(e))) => e,
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            // The error was given before.
            Some(Ok(Ok(_))) | None => {
                Error::Output(std::io::Error::other("an earlier write failed"))
            }
        }
    }

    /// Writes what is left and returns the packs, which are then durable.
    pub(crate) fn finish(mut self) -> Result<Written> {
        self.send_group()?;
        self.shared.lock().closed = true;
        self.shared.work.notify_all();
        self.shared.packed.notify_all();
        match self.writer.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(panic)) => std::panic::resume_unwind(panic),
            // Nothing was added, or its error was given before.
            None if self.workers.is_empty() => Ok(Written::default()),
            None => Err(self.writer_error()),
        }
    }
}

impl Drop for PackPipeline {
    fn drop(&mut self) {
        stop(&self.shared);
        for thread in self.workers.drain(..) {
            let _ = thread.join();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// Makes groups ready until no more come.
fn pack_groups(shared: &Shared, keys: &Keys) {
    let mut packer = Packer::default();
    loop {
        let mut state = shared.lock();
        let (place, group) = loop {
            if state.stopped {
                return;
            }
            if let Some(next) = state.todo.pop_front() {
                break next;
            }
            if state.closed {
                return;
            }
            state = wait(&shared.work, state);
        };
        drop(state);
        let packed = group
            .into_iter()
            .map(|input| match input {
                Input::New { id, ty, raw } => packer.pack(keys, id, ty, raw),
                Input::Stored {
                    entry,
                    stored,
                    from,
                } => {
                    pack::decode_stored(&from, &entry, keys, &stored)?;
                    Ok(Packed { entry, stored })
                }
            })
            .collect();
        let mut state = shared.lock();
        let at = (place - state.written) as usize;
        if let Some(slot) = state.ready.get_mut(at) {
            *slot = Some(packed);
        }
        drop(state);
        if at == 0 {
            shared.packed.notify_one();
        }
    }
}

/// Writes the groups in order until no more come.
fn write_packs(shared: &Shared, dirs: &Dirs, keys: &Keys) -> Result<Written> {
    let mut out = Output {
        dirs,
        keys,
        chunks: None,
        rest: None,
        held: Vec::new(),
        held_bytes: 0,
        written: Written::default(),
    };
    loop {
        let mut state = shared.lock();
        let group = loop {
            if state.stopped {
                // The batch was dropped or a worker failed. This is never a
                // success: objects would be missing.
                return Err(Error::Output(std::io::Error::other(
                    "the batch was stopped",
                )));
            }
            if let Some(slot) = state.ready.front_mut() {
                if let Some(group) = slot.take() {
                    break Some(group);
                }
            } else if state.closed {
                break None;
            }
            state = wait(&shared.packed, state);
        };
        drop(state);
        let Some(group) = group else {
            return out.finish();
        };
        for object in group? {
            out.add(object)?;
        }
        let mut state = shared.lock();
        state.ready.pop_front();
        state.written += 1;
        let size = state.sizes.pop_front().unwrap_or_default();
        state.waiting -= size;
        drop(state);
        shared.room.notify_one();
    }
}

/// Puts objects into packs: chunks in some, and what describes them, blobs,
/// trees and snapshots, together in others. Garbage collection and every
/// walk read only the latter, which on a hard disk would otherwise be a
/// seek for each file (FORMAT.md §8.1).
struct Output<'a> {
    dirs: &'a Dirs,
    keys: &'a Keys,
    chunks: Option<PackWriter>,
    rest: Option<PackWriter>,
    /// Descriptions not yet worth a pack of their own; those of a small
    /// batch go to the end of its chunks.
    held: Vec<Packed>,
    held_bytes: u64,
    written: Written,
}

impl Output<'_> {
    fn add(&mut self, object: Packed) -> Result<()> {
        if object.entry.ty == ObjectType::Chunk {
            let pack = open(&mut self.chunks, self.dirs, self.keys)?;
            pack.add_packed(object)?;
            if pack.len() >= pack::TARGET_SIZE {
                self.finish_chunks()?;
            }
            return Ok(());
        }
        if self.rest.is_none() {
            self.held_bytes += u64::from(object.entry.stored_len);
            self.held.push(object);
            if self.held_bytes < pack::TARGET_SIZE / 8 {
                return Ok(());
            }
            let pack = open(&mut self.rest, self.dirs, self.keys)?;
            for object in self.held.drain(..) {
                pack.add_packed(object)?;
            }
            return Ok(());
        }
        let pack = open(&mut self.rest, self.dirs, self.keys)?;
        pack.add_packed(object)?;
        if pack.len() >= pack::TARGET_SIZE {
            self.finish_rest()?;
        }
        Ok(())
    }

    fn finish_chunks(&mut self) -> Result<()> {
        match self.chunks.take() {
            Some(pack) => self.finish_pack(pack),
            None => Ok(()),
        }
    }

    /// The chunks go first: what is on the disk must have everything it
    /// refers to there (FORMAT.md §15.5).
    fn finish_rest(&mut self) -> Result<()> {
        self.finish_chunks()?;
        match self.rest.take() {
            Some(pack) => self.finish_pack(pack),
            None => Ok(()),
        }
    }

    fn finish_pack(&mut self, pack: PackWriter) -> Result<()> {
        let written = &mut self.written;
        written.packs.push(pack.finish(&self.dirs.packs)?);
        // Packs that no index lists are read whole when the repository is
        // opened, so an interrupted large backup leaves only a few.
        let unlisted = &written.packs[written.listed..];
        if unlisted.len() >= LIST_EVERY {
            let path = index::write_index(&self.dirs.tmp, &self.dirs.index, unlisted, self.keys)?;
            written.listed = written.packs.len();
            written.indexes.push(path);
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Written> {
        if !self.held.is_empty() {
            let pack = open(&mut self.chunks, self.dirs, self.keys)?;
            for object in self.held.drain(..) {
                pack.add_packed(object)?;
            }
        }
        self.finish_rest()?;
        Ok(self.written)
    }
}

fn open<'p>(
    pack: &'p mut Option<PackWriter>,
    dirs: &Dirs,
    keys: &Keys,
) -> Result<&'p mut PackWriter> {
    Ok(match pack {
        Some(pack) => pack,
        None => pack.insert(PackWriter::new(&dirs.tmp, keys)?),
    })
}

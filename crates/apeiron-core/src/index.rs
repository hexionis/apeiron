//! Index files (FORMAT.md §8.2).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::crypto::Keys;
use crate::error::{Error, IoContext, Result};
use crate::fsutil;
use crate::id::{ID_LEN, ObjectId, ObjectType, parse_hex, to_hex};
use crate::pack::{Compression, ENTRY_TAIL_LEN, FileHash, PackEntry};

const MAGIC: &[u8; 8] = b"APRNINDX";
const VERSION: u16 = 1;
const HEADER_LEN: usize = 16;
const ENTRY_LEN: usize = ID_LEN + 4 + ENTRY_TAIL_LEN;
/// Header flag: everything after the header is one sealed box (FORMAT.md §14.4).
const FLAG_ENCRYPTED: u16 = 1;

/// Where an object is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Location {
    pub(crate) pack: FileHash,
    pub(crate) entry: PackEntry,
}

/// Where every object is, in about 60 bytes each: a repository of a million
/// files has two million objects.
#[derive(Clone, Debug, Default)]
pub(crate) struct Index {
    packs: Vec<FileHash>,
    /// Sorted by id. Shared by handles that loaded the same index files.
    loaded: Arc<Vec<Packed>>,
    /// Objects written since, which are few beside those.
    added: HashMap<ObjectId, Packed>,
}

/// An entry of [`Index`]: a [`Location`] with its pack as a number.
#[derive(Clone, Copy, Debug)]
struct Packed {
    id: ObjectId,
    offset: u64,
    stored_len: u32,
    raw_len: u32,
    pack: u32,
    ty: ObjectType,
    compression: Compression,
}

impl Index {
    /// Lists every object of `files` once; the first place given counts.
    pub(crate) fn new(files: Vec<IndexFile>) -> Self {
        let mut packs = Vec::new();
        let mut loaded = Vec::with_capacity(files.iter().map(|f| f.entries.len()).sum());
        for file in files {
            // Far fewer packs than fit in a u32 can exist: each has a file.
            let first = packs.len() as u32;
            packs.extend(file.packs);
            loaded.extend(file.entries.into_iter().map(|mut e| {
                e.pack += first;
                e
            }));
        }
        // Stable, and quick on lists that are sorted already.
        loaded.sort_by_key(|e| e.id);
        loaded.dedup_by_key(|e| e.id);
        Index {
            packs,
            loaded: Arc::new(loaded),
            added: HashMap::new(),
        }
    }

    fn find(&self, id: &ObjectId) -> Option<&Packed> {
        // Ids are hashes, so where one lies among them can be guessed.
        let list = &self.loaded[..];
        let guess = |id: &ObjectId| {
            let first = u64::from_be_bytes(*id.as_bytes().first_chunk().unwrap_or(&[0; 8]));
            ((u128::from(first) * list.len() as u128) >> 64) as usize
        };
        let (mut low, mut high) = (0, list.len());
        if high > SEARCH_WHOLE {
            let at = guess(id);
            let mut step = 32;
            low = at;
            while low > 0 && list[low].id > *id {
                low = low.saturating_sub(step);
                step *= 2;
            }
            step = 32;
            high = at;
            while high < list.len() && list[high].id <= *id {
                high = (high + step).min(list.len());
                step *= 2;
            }
        }
        match list[low..high].binary_search_by(|e| e.id.cmp(id)) {
            Ok(at) => Some(&list[low + at]),
            Err(_) => self.added.get(id),
        }
    }

    fn location(&self, e: &Packed) -> Location {
        Location {
            pack: self.packs[e.pack as usize],
            entry: PackEntry {
                id: e.id,
                ty: e.ty,
                compression: e.compression,
                offset: e.offset,
                stored_len: e.stored_len,
                raw_len: e.raw_len,
            },
        }
    }

    pub(crate) fn get(&self, id: &ObjectId) -> Option<Location> {
        self.find(id).map(|e| self.location(e))
    }

    pub(crate) fn contains(&self, id: &ObjectId) -> bool {
        self.find(id).is_some()
    }

    /// Every pack an object may lie in.
    pub(crate) fn packs(&self) -> &[FileHash] {
        &self.packs
    }

    pub(crate) fn len(&self) -> usize {
        self.loaded.len() + self.added.len()
    }

    /// Every object, those loaded in the order of their ids.
    pub(crate) fn iter(&self) -> impl Iterator<Item = Location> + '_ {
        self.loaded
            .iter()
            .chain(self.added.values())
            .map(|e| self.location(e))
    }

    /// Adds the objects of a new pack that are not listed yet.
    pub(crate) fn add_pack(&mut self, pack: FileHash, entries: &[PackEntry]) {
        let number = self.packs.len() as u32;
        self.packs.push(pack);
        for entry in entries {
            if !self.contains(&entry.id) {
                self.added.insert(entry.id, Packed::new(entry, number));
            }
        }
    }
}

/// Lists up to this long are searched without a guess.
const SEARCH_WHOLE: usize = 1024;

impl Packed {
    fn new(entry: &PackEntry, pack: u32) -> Self {
        Packed {
            id: entry.id,
            offset: entry.offset,
            stored_len: entry.stored_len,
            raw_len: entry.raw_len,
            pack,
            ty: entry.ty,
            compression: entry.compression,
        }
    }
}

/// The content of one index file.
#[derive(Debug, Default)]
pub(crate) struct IndexFile {
    /// Every pack it covers, also one whose objects are all listed elsewhere.
    pub(crate) packs: Vec<FileHash>,
    /// Sorted by id.
    entries: Vec<Packed>,
}

impl IndexFile {
    pub(crate) fn locations(self) -> Vec<Location> {
        let index = Index::new(vec![self]);
        index.iter().collect()
    }
}

/// Writes one index file covering `packs` and returns its path.
pub(crate) fn write_index(
    tmp_dir: &Path,
    index_dir: &Path,
    packs: &[(FileHash, Vec<PackEntry>)],
    keys: &Keys,
) -> Result<PathBuf> {
    let (name, bytes) = encode_index(packs, keys)?;
    let dest = index_dir.join(name);
    fsutil::write_durable_new(tmp_dir, &dest, &bytes)?;
    Ok(dest)
}

/// The file name and bytes of one index file covering `packs`.
pub(crate) fn encode_index(
    packs: &[(FileHash, Vec<PackEntry>)],
    keys: &Keys,
) -> Result<(String, Vec<u8>)> {
    let pack_count = u32::try_from(packs.len()).map_err(|_| Error::ObjectTooLarge(packs.len()))?;
    let mut entries: Vec<(u32, &PackEntry)> = Vec::new();
    for (pack_no, (_, pack_entries)) in (0u32..).zip(packs) {
        entries.extend(pack_entries.iter().map(|e| (pack_no, e)));
    }
    entries.sort_by_key(|(_, e)| e.id);
    entries.dedup_by_key(|(_, e)| e.id);

    let flags = if keys.data.is_some() {
        FLAG_ENCRYPTED
    } else {
        0
    };
    let mut out = Vec::with_capacity(HEADER_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&pack_count.to_le_bytes());
    let mut body = Vec::with_capacity(packs.len() * 32 + 8 + entries.len() * ENTRY_LEN);
    for (name, _) in packs {
        body.extend_from_slice(name);
    }
    body.extend_from_slice(&(entries.len() as u64).to_le_bytes());
    for (pack_no, entry) in entries {
        body.extend_from_slice(entry.id.as_bytes());
        body.extend_from_slice(&pack_no.to_le_bytes());
        entry.encode_tail(&mut body);
    }
    match &keys.data {
        Some(key) => {
            let sealed = key.seal(&out, &body)?;
            out.extend_from_slice(&sealed);
        }
        None => out.extend_from_slice(&body),
    }

    let name = to_hex(blake3::hash(&out).as_bytes());
    Ok((format!("{name}.idx"), out))
}

/// Parses the hash from an index or pack file name such as `<hex>.idx`.
pub(crate) fn hash_from_file_name(path: &Path, extension: &str) -> Option<FileHash> {
    let stem = path.file_name()?.to_str()?.strip_suffix(extension)?;
    parse_hex(stem)
}

/// Reads an index file, verifying its hash and structure. An encrypted
/// repository accepts only encrypted indexes and a plain one only plain ones.
pub(crate) fn read_index(path: &Path, keys: &Keys) -> Result<IndexFile> {
    decode_index(path, &fs::read(path).at(path)?, keys)
}

/// Checks and decodes the bytes of the index file at `path`.
pub(crate) fn decode_index(path: &Path, bytes: &[u8], keys: &Keys) -> Result<IndexFile> {
    let corrupt = |reason: &str| Error::corrupt(path, reason);

    let expected = hash_from_file_name(path, ".idx").ok_or_else(|| corrupt("bad file name"))?;
    if blake3::hash(bytes).as_bytes() != &expected {
        return Err(corrupt("file hash does not match its name"));
    }
    if bytes.len() < HEADER_LEN || &bytes[..8] != MAGIC {
        return Err(corrupt("bad index header"));
    }
    let version = u16::from_le_bytes([bytes[8], bytes[9]]);
    let flags = u16::from_le_bytes([bytes[10], bytes[11]]);
    if version != VERSION || flags & !FLAG_ENCRYPTED != 0 {
        return Err(Error::UnsupportedVersion {
            path: path.to_path_buf(),
            version: u32::from(version),
        });
    }
    let pack_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    let (header, body) = bytes.split_at(HEADER_LEN);
    let opened;
    let bytes = match (&keys.data, flags) {
        (Some(key), FLAG_ENCRYPTED) => {
            opened = key
                .open(header, body)
                .ok_or_else(|| corrupt("index fails authentication"))?;
            opened.as_slice()
        }
        (None, 0) => body,
        _ => return Err(corrupt("index encryption does not match the repository")),
    };

    let packs_end = pack_count * 32;
    let count_end = packs_end + 8;
    if bytes.len() < count_end {
        return Err(corrupt("index is too short"));
    }
    let packs: Vec<FileHash> = bytes[..packs_end].as_chunks::<32>().0.to_vec();
    let entry_count = u64::from_le_bytes(
        bytes[packs_end..count_end]
            .try_into()
            .map_err(|_| corrupt("bad entry count"))?,
    );
    if (bytes.len() - count_end) as u64 != entry_count.saturating_mul(ENTRY_LEN as u64) {
        return Err(corrupt("entry count does not match index size"));
    }

    let mut entries = Vec::with_capacity(entry_count as usize);
    let mut previous: Option<ObjectId> = None;
    for raw in bytes[count_end..].as_chunks::<ENTRY_LEN>().0 {
        let id = ObjectId::from_bytes(raw[..ID_LEN].try_into().map_err(|_| corrupt("bad id"))?);
        if previous.is_some_and(|p| p >= id) {
            return Err(corrupt("index entries are not sorted"));
        }
        previous = Some(id);
        let pack_no = u32::from_le_bytes(
            raw[ID_LEN..ID_LEN + 4]
                .try_into()
                .map_err(|_| corrupt("bad pack number"))?,
        );
        if pack_no as usize >= packs.len() {
            return Err(corrupt("pack number out of range"));
        }
        let tail = raw[ID_LEN + 4..]
            .try_into()
            .map_err(|_| corrupt("bad entry"))?;
        let entry = PackEntry::decode_tail(id, tail).ok_or_else(|| corrupt("bad entry"))?;
        entries.push(Packed::new(&entry, pack_no));
    }
    Ok(IndexFile { packs, entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::SecretKey;
    use crate::id::IdKey;

    fn keys(encrypted: bool) -> Keys {
        Keys {
            id: IdKey::from_bytes([1; 32]),
            data: encrypted.then(|| SecretKey::from_bytes([2; 32])),
        }
    }

    fn entry(id_byte: u8, offset: u64) -> PackEntry {
        PackEntry {
            id: ObjectId::from_bytes([id_byte; 32]),
            ty: ObjectType::Chunk,
            compression: Compression::None,
            offset,
            stored_len: 3,
            raw_len: 3,
        }
    }

    #[test]
    fn round_trip_sorted_across_packs() {
        for encrypted in [false, true] {
            round_trip(&keys(encrypted));
        }
    }

    fn round_trip(keys: &Keys) {
        let dir = tempfile::tempdir().unwrap();
        let packs = vec![
            ([1u8; 32], vec![entry(9, 16), entry(2, 19)]),
            ([2u8; 32], vec![entry(5, 16)]),
        ];
        let path = write_index(dir.path(), &dir.path().join("index"), &packs, keys).unwrap();
        let locations = read_index(&path, keys).unwrap().locations();
        let ids: Vec<u8> = locations.iter().map(|l| l.entry.id.as_bytes()[0]).collect();
        assert_eq!(ids, [2, 5, 9]);
        assert_eq!(locations[1].pack, [2u8; 32]);
        assert_eq!(locations[2].entry, entry(9, 16));
    }

    #[test]
    fn finds_every_object_of_many_files() {
        let id = |i: u32| *blake3::hash(&i.to_le_bytes()).as_bytes();
        let entry = |i: u32| PackEntry {
            id: ObjectId::from_bytes(id(i)),
            ..entry(0, u64::from(i))
        };
        let files = |ranges: &[std::ops::Range<u32>]| {
            let mut files = Vec::new();
            for (n, range) in ranges.iter().enumerate() {
                let mut entries: Vec<_> =
                    range.clone().map(|i| Packed::new(&entry(i), 1)).collect();
                entries.sort_by_key(|e| e.id);
                let packs = vec![[0xee; 32], [n as u8; 32]];
                files.push(IndexFile { packs, entries });
            }
            files
        };
        // Small and large lists, which are searched differently, and objects
        // that two files list.
        for (ranges, total) in [
            (&[0..10, 5..20][..], 20),
            (&[0..9000, 8000..30_000], 30_000),
        ] {
            let mut index = Index::new(files(ranges));
            assert_eq!(index.len(), total);
            for i in 0..total as u32 {
                let found = index.get(&ObjectId::from_bytes(id(i))).unwrap();
                assert_eq!(found.entry, entry(i));
                let first = ranges.iter().position(|r| r.contains(&i)).unwrap();
                assert_eq!(found.pack, [first as u8; 32]);
            }
            for i in 100_000..101_000 {
                assert!(!index.contains(&ObjectId::from_bytes(id(i))));
            }
            for edge in [[0; 32], [0xff; 32]] {
                assert!(!index.contains(&ObjectId::from_bytes(edge)));
            }
            index.add_pack([9; 32], &[entry(1), entry(200_000)]);
            assert_eq!(index.len(), total + 1);
            assert_eq!(index.get(&entry(200_000).id).unwrap().pack, [9; 32]);
            assert_eq!(index.get(&entry(1).id).unwrap().pack, [0; 32]);
            assert_eq!(index.iter().count(), total + 1);
        }
    }

    #[test]
    fn detects_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let packs = vec![([1u8; 32], vec![entry(1, 16)])];
        let path =
            write_index(dir.path(), &dir.path().join("index"), &packs, &keys(false)).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            read_index(&path, &keys(false)),
            Err(Error::Corrupt { .. })
        ));
    }

    #[test]
    fn encrypted_index_hides_ids_and_needs_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let packs = vec![([7u8; 32], vec![entry(1, 16)])];
        let path = write_index(dir.path(), &dir.path().join("index"), &packs, &keys(true)).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!bytes.windows(32).any(|w| w == [7u8; 32] || w == [1u8; 32]));
        assert!(matches!(
            read_index(&path, &keys(false)),
            Err(Error::Corrupt { .. })
        ));
        let other = Keys {
            data: Some(SecretKey::from_bytes([3; 32])),
            ..keys(true)
        };
        assert!(matches!(
            read_index(&path, &other),
            Err(Error::Corrupt { .. })
        ));
    }
}

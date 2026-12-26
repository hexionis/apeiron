//! Content-defined chunking (FORMAT.md §7).

use std::io::Read;

use fastcdc::v2020::{FastCDC, Normalization};

use crate::error::{Error, Result};

const MIN_AVG_SIZE: u32 = 64 * 1024;
const MAX_AVG_SIZE: u32 = 4 * 1024 * 1024;

/// FastCDC size parameters. Only the writer uses them; readers do not need them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkerParams {
    min_size: u32,
    avg_size: u32,
    max_size: u32,
}

impl ChunkerParams {
    /// Builds parameters from an average size: a power of two between 64 KiB and 4 MiB.
    /// The minimum is a quarter of it and the maximum four times it.
    pub fn new(avg_size: u32) -> Result<Self> {
        if !avg_size.is_power_of_two() || !(MIN_AVG_SIZE..=MAX_AVG_SIZE).contains(&avg_size) {
            return Err(Error::InvalidChunkerParams(format!(
                "average size {avg_size} must be a power of two between {MIN_AVG_SIZE} and {MAX_AVG_SIZE}"
            )));
        }
        Ok(ChunkerParams {
            min_size: avg_size / 4,
            avg_size,
            max_size: avg_size * 4,
        })
    }

    pub(crate) fn from_parts(min_size: u32, avg_size: u32, max_size: u32) -> Result<Self> {
        let params = ChunkerParams::new(avg_size)?;
        if params.min_size != min_size || params.max_size != max_size {
            return Err(Error::InvalidChunkerParams(format!(
                "min/max must be {}/{} for average {avg_size}",
                params.min_size, params.max_size
            )));
        }
        Ok(params)
    }

    pub fn min_size(&self) -> u32 {
        self.min_size
    }

    pub fn avg_size(&self) -> u32 {
        self.avg_size
    }

    pub fn max_size(&self) -> u32 {
        self.max_size
    }

    /// Splits `reader` into chunks. `buffer` is working memory that the next
    /// file can use again: about 12 MiB with the default sizes, but only as
    /// much as a small file needs.
    pub(crate) fn chunks<R: Read>(self, reader: R, buffer: &mut Vec<u8>) -> Chunks<'_, R> {
        buffer.clear();
        Chunks {
            params: self,
            reader,
            buffer,
            start: 0,
            eof: false,
        }
    }

    /// Where the first chunk of `data` ends. `data` holds the rest of the
    /// input or at least `max_size` bytes of it.
    fn cut(&self, data: &[u8]) -> usize {
        // Also saves small files setting up the search.
        if data.len() <= self.min_size as usize {
            return data.len();
        }
        FastCDC::with_level(
            data,
            self.min_size as usize,
            self.avg_size as usize,
            self.max_size as usize,
            Normalization::Level1,
        )
        .next()
        .map_or(data.len(), |chunk| chunk.length)
    }
}

impl Default for ChunkerParams {
    fn default() -> Self {
        ChunkerParams {
            min_size: 256 * 1024,
            avg_size: 1024 * 1024,
            max_size: 4 * 1024 * 1024,
        }
    }
}

/// How much is read at once at first; a file of up to this size, like most,
/// needs no larger buffer.
const FIRST_READ: usize = 256 * 1024;
/// Read beyond the largest chunk, so that the rest of the buffer is moved
/// once for several chunks.
const READ_AHEAD: usize = 8 * 1024 * 1024;

pub(crate) struct Chunks<'b, R: Read> {
    params: ChunkerParams,
    reader: R,
    /// Bytes read, of which those before `start` are already given out.
    buffer: &'b mut Vec<u8>,
    start: usize,
    eof: bool,
}

impl<R: Read> Chunks<'_, R> {
    /// Reads until a cut point can be found: `max_size` bytes, or the end.
    fn fill(&mut self) -> std::io::Result<()> {
        let max = self.params.max_size as usize;
        let first = self.buffer.is_empty();
        if self.eof || self.buffer.len() - self.start >= max {
            return Ok(());
        }
        self.buffer.drain(..self.start);
        self.start = 0;
        let mut want = if first { FIRST_READ } else { max + READ_AHEAD };
        while !self.eof && self.buffer.len() < max {
            (&mut self.reader)
                .take((want - self.buffer.len()) as u64)
                .read_to_end(self.buffer)?;
            self.eof = self.buffer.len() < want;
            want = max + READ_AHEAD;
        }
        Ok(())
    }
}

impl<R: Read> Iterator for Chunks<'_, R> {
    type Item = Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Err(e) = self.fill() {
            return Some(Err(Error::Input(e)));
        }
        let rest = &self.buffer[self.start..];
        if rest.is_empty() {
            return None;
        }
        let chunk = rest[..self.params.cut(rest)].to_vec();
        self.start += chunk.len();
        Some(Ok(chunk))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Deterministic pseudo-random bytes (xorshift64).
    pub(crate) fn noise(len: usize, seed: u64) -> Vec<u8> {
        let mut state = seed | 1;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect()
    }

    fn split(params: ChunkerParams, data: &[u8]) -> Vec<Vec<u8>> {
        params
            .chunks(data, &mut Vec::new())
            .collect::<Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn default_matches_spec() {
        let params = ChunkerParams::default();
        assert_eq!(params, ChunkerParams::new(1024 * 1024).unwrap());
        assert_eq!(params.min_size(), 262_144);
        assert_eq!(params.max_size(), 4_194_304);
    }

    #[test]
    fn rejects_out_of_range_sizes() {
        assert!(ChunkerParams::new(32 * 1024).is_err());
        assert!(ChunkerParams::new(8 * 1024 * 1024).is_err());
        assert!(ChunkerParams::new(100_000).is_err());
        assert!(ChunkerParams::from_parts(1, 1024 * 1024, 4 * 1024 * 1024).is_err());
    }

    #[test]
    fn chunks_reassemble_and_respect_bounds() {
        let params = ChunkerParams::new(64 * 1024).unwrap();
        let data = noise(3 * 1024 * 1024, 1);
        let chunks = split(params, &data);
        assert!(chunks.len() > 10);
        assert_eq!(chunks.concat(), data);
        let (last, rest) = chunks.split_last().unwrap();
        for c in rest {
            assert!(c.len() >= params.min_size() as usize);
            assert!(c.len() <= params.max_size() as usize);
        }
        assert!(!last.is_empty() && last.len() <= params.max_size() as usize);
    }

    /// Gives at most a few bytes at a time, as a pipe or socket may.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = buf.len().min(self.0.len()).min(70_001);
            let (now, later) = self.0.split_at(len);
            buf[..len].copy_from_slice(now);
            self.0 = later;
            Ok(len)
        }
    }

    /// Other cut points would store old content again (FORMAT.md §7).
    #[test]
    fn cuts_where_the_stream_of_the_library_does() {
        let mut buffer = Vec::new();
        for avg in [64 * 1024, 1024 * 1024] {
            let params = ChunkerParams::new(avg).unwrap();
            let (min, max) = (params.min_size() as usize, params.max_size() as usize);
            let zeros = vec![0; max * 2 + 5];
            let long = noise(max * 3 + READ_AHEAD * 2 + 17, 9);
            let sizes = [
                1,
                min - 1,
                min,
                min + 1,
                FIRST_READ,
                FIRST_READ + 1,
                max,
                long.len(),
            ];
            for data in sizes.iter().map(|n| &long[..*n]).chain([&zeros[..]]) {
                let expected: Vec<_> = fastcdc::v2020::StreamCDC::with_level(
                    data,
                    min,
                    avg as usize,
                    max,
                    Normalization::Level1,
                )
                .map(|c| c.unwrap().data)
                .collect();
                assert!(expected == split(params, data));
                // The buffer still holds the file before.
                let trickled: Result<Vec<_>> = params.chunks(Trickle(data), &mut buffer).collect();
                assert!(expected == trickled.unwrap());
            }
        }
    }

    #[test]
    fn insertion_only_changes_nearby_chunks() {
        let params = ChunkerParams::new(64 * 1024).unwrap();
        let data = noise(3 * 1024 * 1024, 2);
        let mut edited = b"inserted".to_vec();
        edited.extend_from_slice(&data);
        let before = split(params, &data);
        let after = split(params, &edited);
        let shared = after.iter().filter(|c| before.contains(c)).count();
        assert!(shared + 3 >= before.len(), "{shared} of {}", before.len());
    }

    #[test]
    fn empty_input_has_no_chunks() {
        assert!(split(ChunkerParams::default(), &[]).is_empty());
    }
}

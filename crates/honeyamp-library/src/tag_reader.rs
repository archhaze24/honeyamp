//! A buffered reader that lets tag parsers seek within data they just read.

use std::io::{self, BufReader, Read, Seek, SeekFrom};

pub(crate) struct TagReader<R> {
    reader: BufReader<R>,
    position: u64,
}

impl<R: Read> TagReader<R> {
    /// Wraps a source positioned at the start of the file.
    pub(crate) fn new(source: R) -> Self {
        // Larger buffers read extra audio data at the start of each file and slow cold scans.
        Self { reader: BufReader::with_capacity(8 * 1024, source), position: 0 }
    }
}

impl<R: Read> Read for TagReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buf)?;
        self.position += count as u64;
        Ok(count)
    }
}

impl<R: Read + Seek> Seek for TagReader<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(target) => Some(target),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(_) => None,
        };
        if let Some(target) = target
            && let Ok(delta) = i64::try_from(i128::from(target) - i128::from(self.position))
        {
            // BufReader::seek discards the buffer even when it already holds the target.
            self.reader.seek_relative(delta)?;
            self.position = target;
        } else {
            self.position = self.reader.seek(to)?;
        }
        Ok(self.position)
    }

    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn seek_and_read_match_an_unbuffered_source() {
        let data: Vec<u8> = (0..100_000).map(|pos| (pos % 251) as u8).collect();
        let mut reference = Cursor::new(&data);
        let mut reader = TagReader::new(Cursor::new(&data));
        for seek in [
            SeekFrom::Start(30_000),
            SeekFrom::Current(-500),
            SeekFrom::Current(11),
            SeekFrom::End(-2),
            SeekFrom::Start(500),
            SeekFrom::Start(20_000),
        ] {
            assert_eq!(reader.seek(seek).unwrap(), reference.seek(seek).unwrap());
            let mut observed = [0; 257];
            let mut expected = [0; 257];
            assert_eq!(reader.read(&mut observed).unwrap(), reference.read(&mut expected).unwrap());
            assert_eq!(observed, expected);
            assert_eq!(reader.stream_position().unwrap(), reference.position());
        }
    }

    #[test]
    fn seeking_inside_the_buffer_keeps_the_underlying_cursor_in_place() {
        let mut reader = TagReader::new(Cursor::new([0; 16 * 1024]));
        reader.read_exact(&mut [0; 32]).unwrap();
        let buffered_end = reader.reader.get_ref().position();
        assert_eq!(reader.seek(SeekFrom::Start(4)).unwrap(), 4);
        assert_eq!(reader.seek(SeekFrom::Current(92)).unwrap(), 96);
        assert_eq!(reader.stream_position().unwrap(), 96);
        assert_eq!(reader.reader.get_ref().position(), buffered_end);
    }
}

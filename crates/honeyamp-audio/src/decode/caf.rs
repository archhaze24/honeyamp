//! Presents two legal CAF chunk layouts in the form Symphonia 0.6.1 expects.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;

use symphonia::core::io::MediaSource;

/// A seekable view that supplies explicit chunk sizes and omits unused packet table bytes.
/// The audio data is read from the original file.
struct CafSource {
    file: File,
    position: u64,
    length: u64,
    /// File offsets before any adjustment.
    padding: Range<u64>,
    sizes: Vec<(u64, [u8; 8])>,
}

pub(super) fn media_source(mut file: File) -> io::Result<Box<dyn MediaSource>> {
    let metadata = file.metadata()?;
    let length = metadata.len();
    if !metadata.is_file() || length < 8 {
        return Ok(Box::new(file));
    }
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    if &header[..6] != b"caff\0\x01" {
        file.rewind()?;
        return Ok(Box::new(file));
    }

    let mut reader = BufReader::new(&mut file);
    let mut offset = 8;
    let mut sizes = Vec::new();
    let mut padding = 0..0;
    let mut entries_per_packet = 0;
    let mut seen_table = false;
    while offset < length {
        if length - offset < 12 {
            return Err(invalid("truncated chunk header"));
        }
        let body = offset + 12;
        let mut chunk = [0; 12];
        reader.read_exact(&mut chunk)?;
        let size = i64::from_be_bytes(chunk[4..].try_into().unwrap());
        let kind = &chunk[..4];
        if kind == b"data" && size == -1 {
            // This form of the data chunk is always last. Symphonia needs the explicit
            // size to find the end of the chunk and seek back to the start of the samples.
            let size = i64::try_from(length - body).map_err(|_| invalid("audio data is too large"))?;
            sizes.push((offset + 4, size.to_be_bytes()));
            break;
        }
        let size = u64::try_from(size).ok().filter(|&size| size <= length - body);
        let size = size.ok_or_else(|| invalid("chunk extends outside the file"))?;
        let end = body + size;

        match kind {
            b"desc" if size == 32 => {
                let mut description = [0; 32];
                reader.read_exact(&mut description)?;
                entries_per_packet =
                    u64::from(description[16..20] == [0; 4]) + u64::from(description[20..24] == [0; 4]);
            }
            b"pakt" if entries_per_packet > 0 => {
                if seen_table {
                    return Err(invalid("multiple packet tables"));
                }
                seen_table = true;
                let reserved = reserved_bytes(&mut reader, size, entries_per_packet)?;
                if reserved > 0 {
                    padding = (end - reserved)..end;
                    // The computed size is no greater than the original signed chunk size.
                    sizes.push((offset + 4, ((size - reserved) as i64).to_be_bytes()));
                }
            }
            _ => {}
        }
        offset = reader.seek(SeekFrom::Start(end))?;
    }

    file.rewind()?;
    if sizes.is_empty() {
        return Ok(Box::new(file));
    }
    let length = length - (padding.end - padding.start);
    Ok(Box::new(CafSource { file, position: 0, length, padding, sizes }))
}

fn reserved_bytes(reader: &mut impl Read, size: u64, entries_per_packet: u64) -> io::Result<u64> {
    // The packet table has a 24-byte fixed header, then one integer for each variable
    // property per packet. Anything past the last integer is reserved space.
    let mut table = reader.take(size);
    let mut header = [0; 24];
    table.read_exact(&mut header).map_err(|_| invalid("truncated packet table"))?;
    let packets = i64::from_be_bytes(header[..8].try_into().unwrap());
    let entries = u64::try_from(packets).ok().and_then(|packets| packets.checked_mul(entries_per_packet));
    let entries = entries.filter(|&entries| entries <= table.limit()).ok_or_else(|| invalid("invalid packet count"))?;
    for _ in 0..entries {
        let mut complete = false;
        let mut byte = [0];
        for _ in 0..9 {
            table.read_exact(&mut byte)?;
            if byte[0] & 0x80 == 0 {
                complete = true;
                break;
            }
        }
        if !complete {
            return Err(invalid("unterminated packet table integer"));
        }
    }
    Ok(table.limit())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("CAF: {message}"))
}

impl CafSource {
    fn file_offset(&self, position: u64) -> Option<u64> {
        if position < self.padding.start {
            Some(position)
        } else {
            position.checked_add(self.padding.end - self.padding.start)
        }
    }
}

impl Read for CafSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        let mut limit = self.length - self.position;
        if self.position < self.padding.start {
            limit = limit.min(self.padding.start - self.position);
        } else if self.position == self.padding.start && !self.padding.is_empty() {
            self.file.seek(SeekFrom::Start(self.padding.end))?;
        }
        let start = self.file_offset(self.position).expect("seekable file offset");
        let limit = out.len().min(usize::try_from(limit).unwrap_or(usize::MAX));
        let count = self.file.read(&mut out[..limit])?;
        let end = start + count as u64;
        for (at, size) in &self.sizes {
            let from = start.max(*at);
            let to = end.min(at + 8);
            if from < to {
                out[(from - start) as usize..(to - start) as usize]
                    .copy_from_slice(&size[(from - at) as usize..(to - at) as usize]);
            }
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for CafSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => self.length.checked_add_signed(delta),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        let offset = self.file_offset(position).ok_or(io::ErrorKind::InvalidInput)?;
        self.file.seek(SeekFrom::Start(offset))?;
        self.position = position;
        Ok(position)
    }
}

impl MediaSource for CafSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

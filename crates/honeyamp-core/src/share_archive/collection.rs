use super::*;

/// Incomplete archives stay in the caller's private temporary directory.
pub struct CollectionZip {
    zip: ZipWriter<File>,
    entries: Vec<String>,
}

impl CollectionZip {
    pub fn new(path: &Path) -> io::Result<Self> {
        Ok(Self { zip: ZipWriter::new(File::create_new(path)?), entries: Vec::new() })
    }

    pub fn add(&mut self, label: &str, write: impl FnOnce(&mut ZipWriter<File>) -> io::Result<()>) -> io::Result<()> {
        let name = format!("{:04}. {}", self.entries.len() + 1, portable_component(label, 240, "Track"));
        self.zip.start_file(
            &name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored).large_file(true),
        )?;
        write(&mut self.zip)?;
        self.entries.push(name);
        Ok(())
    }

    pub fn finish(mut self, playlist: bool) -> io::Result<()> {
        if self.entries.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if playlist {
            self.zip.start_file(
                "Playlist.m3u8",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )?;
            writeln!(self.zip, "#EXTM3U")?;
            for name in self.entries {
                writeln!(self.zip, "{name}")?;
            }
        }
        self.zip.finish()?.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playlist_preserves_occurrences_and_portable_paths() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mix.zip");
        let mut archive = CollectionZip::new(&path).unwrap();
        for title in ["a/b.mp3", "two.flac", "a/b.mp3"] {
            archive.add(title, |out| out.write_all(b"audio")).unwrap();
        }
        archive.finish(true).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        assert_eq!(zip.len(), 4);
        let mut list = String::new();
        zip.by_name("Playlist.m3u8").unwrap().read_to_string(&mut list).unwrap();
        assert_eq!(list, "#EXTM3U\n0001. a_b.mp3\n0002. two.flac\n0003. a_b.mp3\n");
    }
}

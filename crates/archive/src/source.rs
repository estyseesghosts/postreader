//! Bounded reads of raw message bytes from the source mailbox.
//!
//! Export and merge must never load a whole message to copy it: a single
//! message can be larger than the memory budget. This module opens the source
//! read-only, validates every byte range against the index fingerprint, and
//! hands out a [`Read`] over exactly one message. Callers that must parse a
//! message (plain-text or HTML conversion) ask for a bounded copy and get an
//! error instead of an unbounded allocation.

use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::path::Path;

use mboxshell::model::mail::MailEntry;

use crate::error::ArchiveError;
use crate::error::Result;

/// A read-only handle on the archive source.
#[derive(Debug)]
pub struct SourceReader {
    file: BufReader<File>,
    source_len: u64,
    path: std::path::PathBuf,
}

impl SourceReader {
    /// Open the source, verifying that its length still matches the index.
    pub fn open(path: &Path, source_len: u64) -> Result<Self> {
        let file = File::open(path).map_err(|error| ArchiveError::io(path, error))?;
        let metadata = file
            .metadata()
            .map_err(|error| ArchiveError::io(path, error))?;
        if metadata.len() != source_len {
            return Err(ArchiveError::SourceChanged {
                path: path.to_path_buf(),
            });
        }
        Ok(Self {
            file: BufReader::new(file),
            source_len,
            path: path.to_path_buf(),
        })
    }

    /// Seek to a message and return a reader over its exact byte range.
    ///
    /// The range is checked against the fingerprint length with checked
    /// arithmetic, so a corrupt index cannot make the reader run past the end
    /// of a replaced file.
    pub fn message(&mut self, entry: &MailEntry) -> Result<MessageReader<'_>> {
        let end = entry
            .offset
            .checked_add(entry.length)
            .ok_or_else(|| ArchiveError::Unsupported("message range overflows".to_string()))?;
        if end > self.source_len {
            return Err(ArchiveError::SourceChanged {
                path: self.path.clone(),
            });
        }
        self.file
            .seek(SeekFrom::Start(entry.offset))
            .map_err(|error| ArchiveError::io(&self.path, error))?;
        Ok(MessageReader {
            inner: (&mut self.file).take(entry.length),
        })
    }

    /// Read the whole message into memory, refusing anything over `limit`.
    ///
    /// Only conversion paths that must parse the message use this; raw copy,
    /// EML and Maildir stream instead.
    pub fn read_all(&mut self, entry: &MailEntry, limit: u64) -> Result<Vec<u8>> {
        if entry.length > limit {
            return Err(ArchiveError::Limit(format!(
                "message is {} MiB; converting it needs the whole message in memory",
                entry.length / (1024 * 1024)
            )));
        }
        let mut reader = self.message(entry)?;
        let mut bytes = Vec::with_capacity(usize::try_from(entry.length).unwrap_or(0));
        reader
            .read_to_end(&mut bytes)
            .map_err(|error| ArchiveError::io(&self.path, error))?;
        if bytes.len() as u64 != entry.length {
            return Err(ArchiveError::SourceChanged {
                path: self.path.clone(),
            });
        }
        Ok(bytes)
    }

    /// Read the first `limit` bytes of a message (the header block, in
    /// practice) without reading its body.
    pub fn read_prefix(&mut self, entry: &MailEntry, limit: u64) -> Result<Vec<u8>> {
        let mut reader = self.message(entry)?;
        let wanted = entry.length.min(limit);
        let mut bytes = Vec::with_capacity(usize::try_from(wanted).unwrap_or(0));
        (&mut reader)
            .take(wanted)
            .read_to_end(&mut bytes)
            .map_err(|error| ArchiveError::io(&self.path, error))?;
        Ok(bytes)
    }
}

/// A bounded reader over one message's raw bytes.
#[derive(Debug)]
pub struct MessageReader<'source> {
    inner: std::io::Take<&'source mut BufReader<File>>,
}

impl Read for MessageReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buffer)
    }
}

impl BufRead for MessageReader<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.inner.consume(amount);
    }
}

impl MessageReader<'_> {
    /// Bytes of this message not read yet.
    pub fn remaining(&self) -> u64 {
        self.inner.limit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(offset: u64, length: u64) -> MailEntry {
        MailEntry {
            offset,
            length,
            date: chrono::DateTime::<chrono::Utc>::UNIX_EPOCH,
            from: mboxshell::model::address::EmailAddress {
                display_name: String::new(),
                address: String::new(),
            },
            to: Vec::new(),
            cc: Vec::new(),
            subject: String::new(),
            message_id: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            has_attachments: false,
            content_type: String::new(),
            text_size: 0,
            labels: Vec::new(),
            thread_id: None,
            sequence: 0,
        }
    }

    #[test]
    fn a_message_reader_stops_at_its_own_length() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.mbox");
        let data = b"From a\nfirst\nFrom b\nsecond\n";
        std::fs::write(&path, data).expect("write");
        let mut source = SourceReader::open(&path, data.len() as u64).expect("open");
        let mut reader = source.message(&entry(0, 13)).expect("message");
        let mut bytes = String::new();
        reader.read_to_string(&mut bytes).expect("read");
        assert_eq!(bytes, "From a\nfirst\n");
    }

    #[test]
    fn an_out_of_range_entry_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.mbox");
        let data = b"From a\nfirst\n";
        std::fs::write(&path, data).expect("write");
        let mut source = SourceReader::open(&path, data.len() as u64).expect("open");
        let error = source.message(&entry(5, 100)).expect_err("must fail");
        assert!(matches!(error, ArchiveError::SourceChanged { .. }));
    }

    #[test]
    fn a_shrunk_source_is_refused_before_reading() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.mbox");
        std::fs::write(&path, b"From a\n").expect("write");
        let error = SourceReader::open(&path, 1_000).expect_err("must fail");
        assert!(matches!(error, ArchiveError::SourceChanged { .. }));
    }

    #[test]
    fn read_all_reports_the_limit_instead_of_truncating() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mail.mbox");
        let data = b"From a\nfirst\n";
        std::fs::write(&path, data).expect("write");
        let mut source = SourceReader::open(&path, data.len() as u64).expect("open");
        let error = source
            .read_all(&entry(0, data.len() as u64), 4)
            .expect_err("must fail");
        assert!(matches!(error, ArchiveError::Limit(_)));
    }
}

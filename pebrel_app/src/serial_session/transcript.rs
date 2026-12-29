//! A pane's device output spans connections and survives scrollback eviction.
//! Only workers touch the anonymous spool. No user keystrokes are intercepted.
use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

const CHUNK: usize = 64 * 1024;

#[derive(Clone, Default)]
pub(crate) struct Transcript(Arc<Mutex<Spool>>);

#[derive(Default)]
struct Spool {
    output: Option<BufWriter<File>>,
    error: Option<String>,
}

impl Spool {
    fn file(&mut self) -> io::Result<&mut BufWriter<File>> {
        if let Some(error) = &self.error {
            return Err(io::Error::other(error.clone()));
        }
        if self.output.is_none() {
            self.output = Some(BufWriter::with_capacity(CHUNK, tempfile::tempfile()?));
        }
        Ok(self.output.as_mut().unwrap())
    }
}

impl Transcript {
    pub(crate) fn append(&self, bytes: &[u8]) {
        let mut spool = self.0.lock().unwrap();
        if spool.error.is_none()
            && let Err(error) = spool.file().and_then(|file| file.write_all(bytes))
        {
            // Never break the live terminal, or present a partial file as complete.
            spool.error = Some(error.to_string());
        }
    }

    pub(super) fn mark(&self, message: &str) {
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z").to_string();
        // CAN terminates an incomplete escape sequence from a disconnected device.
        self.append(format!("\x18\r\n[{time}] {message}\r\n").as_bytes());
    }

    // Limit the snapshot to bytes present at export start. Restore the append
    // position before letting the reader log more data. Never hold the mutex
    // while parsing or writing to the user's chosen destination.
    fn read_chunk(&self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        let mut spool = self.0.lock().unwrap();
        let file = spool.file()?;
        file.flush()?;
        let file = file.get_mut();
        let result = file.seek(SeekFrom::Start(offset)).and_then(|_| file.read_exact(bytes));
        if let Err(error) = file.seek(SeekFrom::End(0)) {
            spool.error = Some(error.to_string());
            return Err(error);
        }
        result
    }

    pub(crate) fn export(&self, path: &Path) -> io::Result<()> {
        let length = self.0.lock().unwrap().file()?.seek(SeekFrom::End(0))?;
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        let mut parser = pebrel_terminal::vte::Parser::new();
        let mut text = PlainText(String::with_capacity(CHUNK));
        let mut buffer = vec![0; CHUNK];
        let mut offset = 0;
        while offset < length {
            let n = (length - offset).min(CHUNK as u64) as usize;
            self.read_chunk(offset, &mut buffer[..n])?;
            parser.advance(&mut text, &buffer[..n]);
            staged.write_all(text.0.as_bytes())?;
            text.0.clear();
            offset += n as u64;
        }
        staged.as_file().sync_all()?;
        staged.persist(path).map_err(|err| err.error)?;
        Ok(())
    }
}

// Preserve printed text, tabs and line boundaries. Escape sequences can
// straddle both device packets and export chunks, so keep one streaming parser.
struct PlainText(String);

impl pebrel_terminal::vte::Perform for PlainText {
    fn print(&mut self, c: char) {
        self.0.push(c);
    }

    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\t' | b'\r' | b'\n') {
            self.0.push(char::from(byte));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_export_keeps_long_output_unicode_and_reconnects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.txt");
        let log = Transcript::default();
        let prefix = "a".repeat(CHUNK - 1);
        log.append(prefix.as_bytes());
        log.append(b"\x1b[31");
        log.append("m设备\x1b[0m\r\n".as_bytes());
        log.export(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{prefix}设备\r\n"));
        log.mark("offline");
        log.mark("online");
        log.append(b"next\tline\r\n");
        log.export(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(&prefix));
        assert!(text.contains("offline") && text.contains("online"));
        assert!(text.ends_with("next\tline\r\n"));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn serial_capture_failure_does_not_replace_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.txt");
        std::fs::write(&path, "old").unwrap();
        let log = Transcript::default();
        log.0.lock().unwrap().error = Some("no space".into());
        assert!(log.export(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
    }
}

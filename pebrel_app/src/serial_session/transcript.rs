//! Retain the most recent logical lines of decoded serial output for one pane.
//! The pane survives reconnects. Keyboard input is never intercepted here.
use std::collections::VecDeque;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Transcript(Arc<Mutex<Capture>>);

struct Capture {
    parser: pebrel_terminal::vte::Parser,
    lines: Lines,
}

struct Lines {
    limit: usize,
    finished: VecDeque<Arc<str>>,
    current: String,
    after_cr: bool,
}

impl Transcript {
    pub(crate) fn new(limit: usize) -> Self {
        Self(Arc::new(Mutex::new(Capture {
            parser: pebrel_terminal::vte::Parser::new(),
            lines: Lines {
                limit,
                finished: VecDeque::new(),
                current: String::new(),
                after_cr: false,
            },
        })))
    }

    pub(crate) fn append(&self, bytes: &[u8]) {
        let mut capture = self.0.lock().unwrap();
        let Capture { parser, lines } = &mut *capture;
        parser.advance(lines, bytes);
    }

    pub(super) fn mark(&self, message: &str) {
        let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z").to_string();
        let mut capture = self.0.lock().unwrap();
        // A truncated escape sequence or partial UTF-8 input belongs to the old port.
        capture.parser = pebrel_terminal::vte::Parser::new();
        let lines = &mut capture.lines;
        if !lines.current.is_empty() {
            lines.finish();
        }
        lines.after_cr = false;
        lines.current = format!("[{time}] {message}");
        lines.finish();
    }

    pub(crate) fn export(&self, path: &Path) -> io::Result<()> {
        // Take a consistent snapshot without holding the reader lock for disk I/O.
        let (finished, current) = {
            let capture = self.0.lock().unwrap();
            (capture.lines.finished.clone(), capture.lines.current.clone())
        };
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let mut staged = tempfile::NamedTempFile::new_in(directory)?;
        {
            let mut output = BufWriter::new(&mut staged);
            for line in finished {
                output.write_all(line.as_bytes())?;
                output.write_all(b"\r\n")?;
            }
            output.write_all(current.as_bytes())?;
            output.flush()?;
        }
        staged.as_file().sync_all()?;
        staged.persist(path).map_err(|err| err.error)?;
        Ok(())
    }
}

impl Lines {
    fn reserve_line(&mut self) {
        if self.finished.len() == self.limit {
            self.finished.pop_front();
        }
    }

    fn finish(&mut self) {
        self.reserve_line();
        self.finished.push_back(Arc::from(self.current.as_str()));
        self.current.clear();
    }
}

// Preserve text, tabs and real blank lines. A split CRLF is one boundary.
// A partial last line occupies a slot as soon as its first character arrives.
impl pebrel_terminal::vte::Perform for Lines {
    fn print(&mut self, c: char) {
        self.after_cr = false;
        if self.current.is_empty() {
            self.reserve_line();
        }
        self.current.push(c);
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\t' => self.print('\t'),
            b'\r' => {
                self.finish();
                self.after_cr = true;
            },
            b'\n' => {
                if !self.after_cr {
                    self.finish();
                }
                self.after_cr = false;
            },
            _ => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export(log: &Transcript) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.txt");
        log.export(&path).unwrap();
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn serial_export_only_keeps_latest_5000_lines() {
        let log = Transcript::new(super::super::SerialConfig::DEFAULT_LINES);
        for i in 1..=6000 {
            log.append(format!("line {i}\r\n").as_bytes());
        }
        let text = export(&log);
        assert_eq!(text.lines().count(), 5000);
        assert!(text.starts_with("line 1001\r\n"));
        assert!(text.ends_with("line 6000\r\n"));
        log.append(b"6001");
        let text = export(&log);
        assert_eq!(text.lines().count(), 5000);
        assert!(text.starts_with("line 1002\r\n"));
        assert!(text.ends_with("6001"));
    }

    #[test]
    fn serial_export_counts_split_crlf_empty_lines_and_unfinished_unicode() {
        let log = Transcript::new(3);
        assert_eq!(export(&log), "");
        log.append(b"old\r");
        log.append(b"\n\x1b[31");
        log.append("m设备\x1b[0m\n".as_bytes());
        assert_eq!(export(&log), "old\r\n设备\r\n");
        log.append(b"\npart\tial");
        assert_eq!(export(&log), "设备\r\n\r\npart\tial");
        log.append(b"\r\n");
        assert_eq!(export(&log), "设备\r\n\r\npart\tial\r\n");
    }

    #[test]
    fn serial_export_counts_reconnect_markers_across_one_pane() {
        let log = Transcript::new(3);
        log.append(b"old");
        log.mark("offline");
        log.mark("online");
        log.append(b"new\n");
        let text = export(&log);
        assert_eq!(text.lines().count(), 3);
        assert!(!text.contains("old"));
        assert!(text.contains("offline") && text.contains("online"));
        assert!(text.ends_with("new\r\n"));
    }
}

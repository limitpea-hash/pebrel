//! Only explicit console profiles intercept keystrokes. Transfers on legacy
//! destinations, including binary pastes, retain their original byte buffers.

use std::borrow::Cow;

use encoding_rs::{Decoder, GBK};
use unicode_width::UnicodeWidthChar;

use super::config::ConsoleOptions;

const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(super) struct Receiver {
    decoder: Option<Decoder>,
    text: String,
}

impl Receiver {
    pub(super) fn set_gbk(&mut self, gbk: bool) {
        self.decoder = gbk.then(|| GBK.new_decoder_without_bom_handling());
    }

    pub(super) fn decode<'a>(&'a mut self, bytes: &'a [u8]) -> &'a [u8] {
        let Some(decoder) = &mut self.decoder else { return bytes };
        self.text.clear();
        // The reader passes at most 4096 bytes. Keep incomplete pairs until the next read.
        self.text.reserve(decoder.max_utf8_buffer_length(bytes.len()).unwrap());
        let (_, consumed, _) = decoder.decode_to_string(bytes, &mut self.text, false);
        debug_assert_eq!(consumed, bytes.len());
        self.text.as_bytes()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Send(Cow<'static, [u8]>),
    Wait,
    Encoding(bool),
    Echo(bool),
    Exit,
    InvalidText,
    LineFull,
}

pub(super) struct Console {
    options: ConsoleOptions,
    prefix: bool,
    after_cr: bool,
    line: String,
    pub(super) feedback: String,
}

impl Console {
    pub(super) fn new(options: ConsoleOptions) -> Self {
        Self {
            options,
            prefix: false,
            after_cr: false,
            line: String::new(),
            feedback: String::new(),
        }
    }

    pub(super) fn input(&mut self, mut bytes: Cow<'static, [u8]>) -> Action {
        self.feedback.clear();
        // Only individual key events count. Never interpret controls embedded in a paste.
        if self.prefix {
            self.prefix = false;
            match bytes.as_ref() {
                [3] => {
                    self.options.gbk = !self.options.gbk;
                    return Action::Encoding(self.options.gbk);
                },
                [5] => {
                    self.options.echo = !self.options.echo;
                    self.line.clear();
                    self.after_cr = false;
                    return Action::Echo(self.options.echo);
                },
                [24] => return Action::Exit,
                [1] => return Action::Send(bytes),
                _ => bytes.to_mut().insert(0, 1),
            }
        } else if self.options.keys && bytes.as_ref() == [1] {
            self.prefix = true;
            return Action::Wait;
        }

        if !self.options.echo && !self.options.gbk {
            return Action::Send(bytes);
        }
        let Ok(text) = std::str::from_utf8(&bytes) else { return Action::InvalidText };
        if self.options.echo {
            let mut completed = String::new();
            for ch in text.chars() {
                let previous_cr = std::mem::replace(&mut self.after_cr, ch == '\r');
                match ch {
                    '\n' if previous_cr => {},
                    '\r' | '\n' => {
                        completed.push_str(&self.line);
                        completed.push_str("\r\n");
                        self.line.clear();
                        self.feedback.push_str("\r\n");
                    },
                    '\u{8}' | '\u{7f}' => {
                        if let Some(last) = self.line.pop() {
                            for _ in 0..last.width().unwrap_or(0) {
                                self.feedback.push_str("\x08 \x08");
                            }
                        }
                    },
                    _ => {
                        if self.line.len() + ch.len_utf8() > MAX_LINE_BYTES {
                            self.line.clear();
                            return Action::LineFull;
                        }
                        self.line.push(ch);
                        if !ch.is_control() {
                            self.feedback.push(ch);
                        }
                    },
                }
            }
            if completed.is_empty() {
                return Action::Wait;
            }
            return self.encode(&completed);
        }
        self.encode(text)
    }

    fn encode(&self, text: &str) -> Action {
        if self.options.gbk {
            let (encoded, _, errors) = GBK.encode(text);
            if errors {
                return Action::InvalidText;
            }
            Action::Send(Cow::Owned(encoded.into_owned()))
        } else {
            Action::Send(Cow::Owned(text.as_bytes().to_vec()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &'static [u8]) -> Cow<'static, [u8]> {
        Cow::Borrowed(bytes)
    }

    #[test]
    fn raw_and_pasted_controls_stay_on_wire() {
        let mut console = Console::new(ConsoleOptions::default());
        for packet in [keys(&[1]), keys(&[24]), keys(&[255])] {
            assert_eq!(console.input(packet.clone()), Action::Send(packet));
        }
        console.options.keys = true;
        assert_eq!(console.input(keys(&[1, 24])), Action::Send(keys(&[1, 24])));
        assert_eq!(console.input(keys(&[1])), Action::Wait);
        assert_eq!(console.input(keys(&[1])), Action::Send(keys(&[1])));
        assert_eq!(console.input(keys(&[1])), Action::Wait);
        assert_eq!(console.input(keys(b"test")), Action::Send(keys(b"\x01test")));
    }

    #[test]
    fn line_echo_edits_unicode_and_coalesces_split_crlf() {
        let mut console = Console::new(ConsoleOptions { keys: true, ..Default::default() });
        assert_eq!(console.input(keys(&[1])), Action::Wait);
        assert_eq!(console.input(keys(&[5])), Action::Echo(true));
        assert_eq!(console.input(keys("A中".as_bytes())), Action::Wait);
        assert_eq!(console.feedback, "A中");
        assert_eq!(console.input(keys(b"\x7fB\r")), Action::Send(keys(b"AB\r\n")));
        assert_eq!(console.input(keys(b"\n")), Action::Wait);
        assert_eq!(console.input(keys(b"\nC\r\n")), Action::Send(keys(b"\r\nC\r\n")));
        assert_eq!(console.input(keys(&[1])), Action::Wait);
        assert_eq!(console.input(keys(&[24])), Action::Exit);
    }

    #[test]
    fn oversized_line_is_discarded_and_next_line_is_independent() {
        let mut console = Console::new(ConsoleOptions { echo: true, ..Default::default() });
        assert_eq!(console.input(Cow::Owned(vec![b'x'; MAX_LINE_BYTES + 1])), Action::LineFull);
        assert_eq!(console.input(keys(b"ok\r")), Action::Send(keys(b"ok\r\n")));
    }

    #[test]
    fn gbk_split_reads_and_keyboard_encoding() {
        let mut receiver = Receiver::default();
        receiver.set_gbk(true);
        assert!(receiver.decode(&[0xd6]).is_empty());
        assert_eq!(receiver.decode(&[0xd0]), "中".as_bytes());
        assert!(receiver.decode(&[0xd6]).is_empty());
        receiver.set_gbk(false);
        assert_eq!(receiver.decode(b"x"), b"x");
        let mut console = Console::new(ConsoleOptions { keys: true, ..Default::default() });
        assert_eq!(console.input(keys(&[1])), Action::Wait);
        assert_eq!(console.input(keys(&[3])), Action::Encoding(true));
        assert_eq!(console.input(keys("中".as_bytes())), Action::Send(keys(&[0xd6, 0xd0])));
        assert_eq!(console.input(keys("🐈".as_bytes())), Action::InvalidText);
    }
}

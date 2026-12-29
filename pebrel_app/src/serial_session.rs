//! 由本机串口直接驱动的终端会话。
//!
//! 与 SSH 窗格一样不创建伪终端：字节流经 `StreamProcessor` 进入 grid，
//! 输入、缩放和关闭沿用统一的 `Msg` 协议。

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pebrel_terminal::event::{Event as TerminalEvent, EventListener, WindowSize};
use pebrel_terminal::event_loop::{EventLoopSender, Msg, StreamProcessor};
use pebrel_terminal::sync::FairMutex;
use pebrel_terminal::term::Term;

use crate::i18n::Message;
use console::Action;

mod config;
mod console;
mod transcript;
pub(crate) use config::{Flow, Parity, SCHEME, SerialConfig, StopBits};
pub(crate) use transcript::Transcript;

/// 标签和提示里展示的端口名，不含参数。
pub(crate) fn display_name(destination: &str) -> &str {
    let rest = destination.strip_prefix(SCHEME).unwrap_or(destination);
    rest.split(',').next().unwrap_or(rest)
}

/// Device discovery and opening may block in a driver. Prepare the handles
/// off the UI thread, without letting either worker touch the grid yet.
pub(crate) struct PreparedPort {
    config: SerialConfig,
    reader: crate::platform::serial_port::Port,
    writer: crate::platform::serial_port::Port,
    language: crate::i18n::UiLanguage,
}

pub(crate) fn prepare(destination: &str) -> io::Result<PreparedPort> {
    let config: SerialConfig = destination.parse()?;
    let language =
        crate::i18n::LanguagePreference::from(pebrel_settings::RuntimeSettings::load().language)
            .resolved();
    let writer = crate::platform::serial_port::open(&config)?;
    let reader = writer.try_clone()?;
    Ok(PreparedPort { config, reader, writer, language })
}

pub(crate) fn spawn_session<H>(
    port: PreparedPort,
    terminal: Arc<FairMutex<Term<H>>>,
    event_proxy: H,
    transcript: Transcript,
) -> io::Result<EventLoopSender>
where
    H: EventListener + Clone + Send + Sync + 'static,
{
    let PreparedPort { config, reader, writer, language } = port;
    let (sender, receiver) = EventLoopSender::standalone()?;
    let stream = Arc::new(Mutex::new(StreamProcessor::default()));
    let stopped = Arc::new(AtomicBool::new(false));

    let writer_end = Arc::new(ConnectionEnd {
        transcript: transcript.clone(),
        disconnected_label: language.text(Message::SerialDisconnected),
        terminal: Arc::clone(&terminal),
        disconnected: AtomicBool::new(false),
    });
    let reader_end = Arc::clone(&writer_end);
    let mut codec = console::Receiver::default();
    codec.set_gbk(config.options.gbk);
    let decoder = Arc::new(Mutex::new(codec));
    let read_decoder = Arc::clone(&decoder);
    let mut console = console::Console::new(config.options);
    let read_terminal = Arc::clone(&terminal);
    let read_proxy = event_proxy.clone();
    let read_stream = Arc::clone(&stream);
    let read_stopped = Arc::clone(&stopped);
    std::thread::Builder::new().name("serial-read".into()).spawn(move || {
        // Drop the handle before releasing this worker's connection guard.
        let connection_end = reader_end;
        let mut reader = reader;
        transcript.mark(&format!("{} · {}", language.text(Message::SerialConnected), config));
        let mut buf = [0u8; 4096];
        while !read_stopped.load(Ordering::Acquire) {
            let result = crate::platform::serial_port::read(&mut reader, &mut buf);
            if read_stopped.load(Ordering::Acquire) {
                break;
            }
            match result {
                // 读超时：借机结束超时的同步更新，保持与 SSH 路径一致。
                Ok(0) => {
                    let mut stream = read_stream.lock().unwrap();
                    if stream.next_sync_timeout().is_some_and(|t| t <= std::time::Instant::now()) {
                        stream.stop_sync(&mut *read_terminal.lock());
                        read_proxy.send_event(TerminalEvent::Wakeup);
                    }
                },
                Ok(n) => {
                    let mut stream = read_stream.lock().unwrap();
                    let mut decoder = read_decoder.lock().unwrap();
                    let bytes = decoder.decode(&buf[..n]);
                    if bytes.is_empty() {
                        continue;
                    }
                    stream.feed(&mut *read_terminal.lock(), &read_proxy, bytes);
                    read_proxy.send_event(TerminalEvent::Wakeup);
                    drop(stream);
                    transcript.append(bytes);
                },
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {},
                Err(error) => {
                    if !read_stopped.swap(true, Ordering::AcqRel) {
                        let message = language.format(
                            crate::i18n::Message::TerminalSerialReadFailed,
                            &[("error", &error.to_string())],
                        );
                        render_error(&read_terminal, &read_proxy, &message);
                        connection_end.disconnected.store(true, Ordering::Release);
                    }
                    return;
                },
            }
        }
    })?;

    // Construct before spawning: failed thread creation also stops the reader.
    let stop_guard = StopOnDrop(Arc::clone(&stopped));
    std::thread::Builder::new().name("serial-write".into()).spawn(move || {
        let connection_end = writer_end;
        let mut writer = writer;
        let _stop_guard = stop_guard;
        let mut pending = VecDeque::new();
        let mut offset = 0;
        while !stopped.load(Ordering::Acquire) {
            let timeout =
                if pending.is_empty() { Duration::from_millis(100) } else { Duration::ZERO };
            let message = receiver.recv_timeout(timeout);
            if stopped.load(Ordering::Acquire) {
                break;
            }
            match message {
                Ok(Msg::Input(bytes)) if !bytes.is_empty() => {
                    let action = console.input(bytes);
                    if !console.feedback.is_empty() {
                        render_local(&terminal, &event_proxy, &console.feedback);
                    }
                    let notice = match action {
                        Action::Send(bytes) => {
                            pending.push_back(bytes);
                            None
                        },
                        Action::Wait => None,
                        Action::Exit => {
                            if !stopped.swap(true, Ordering::AcqRel) {
                                connection_end.disconnected.store(true, Ordering::Release);
                            }
                            break;
                        },
                        Action::Encoding(gbk) => {
                            decoder.lock().unwrap().set_gbk(gbk);
                            Some(if gbk { "GBK" } else { "UTF-8" })
                        },
                        Action::Echo(enabled) => Some(language.text(if enabled {
                            Message::SerialEchoOn
                        } else {
                            Message::SerialEchoOff
                        })),
                        Action::InvalidText => Some(language.text(Message::SerialInvalidText)),
                        Action::LineFull => Some(language.text(Message::SerialLineFull)),
                    };
                    if let Some(notice) = notice {
                        render_local(&terminal, &event_proxy, &format!("\r\n{notice}\r\n"));
                    }
                },
                Ok(Msg::Input(_)) => {},
                Ok(Msg::Resize(size) | Msg::ResizeGrid(size)) => {
                    resize(&terminal, &stream, &event_proxy, size);
                },
                // Serial ports have no pty to resize, but the stream still needs the
                // cell metrics to answer size queries from image protocols.
                Ok(Msg::CellMetrics(size)) => stream.lock().unwrap().resize(size),
                Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {},
            }
            let Some(bytes) = pending.front() else { continue };
            // Return to the command queue after every bounded write, including
            // partial progress or backpressure, so Shutdown cannot queue behind it.
            let end = (offset + 4096).min(bytes.len());
            match crate::platform::serial_port::write(&mut writer, &bytes[offset..end]) {
                Ok(n) => {
                    offset += n;
                    if offset == bytes.len() {
                        pending.pop_front();
                        offset = 0;
                    }
                },
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {},
                Err(error) => {
                    if !stopped.swap(true, Ordering::AcqRel) {
                        let message = language.format(
                            crate::i18n::Message::TerminalSerialWriteFailed,
                            &[("error", &error.to_string())],
                        );
                        render_error(&terminal, &event_proxy, &message);
                        connection_end.disconnected.store(true, Ordering::Release);
                    }
                    return;
                },
            }
        }
    })?;
    Ok(sender)
}

/// Publish a single disconnect after both workers have released their handles.
/// Otherwise an immediate retry can collide with our own exclusive COM handle.
struct ConnectionEnd<H: EventListener> {
    transcript: Transcript,
    disconnected_label: &'static str,
    terminal: Arc<FairMutex<Term<H>>>,
    disconnected: AtomicBool,
}

impl<H: EventListener> Drop for ConnectionEnd<H> {
    fn drop(&mut self) {
        if self.disconnected.load(Ordering::Acquire) {
            self.transcript.mark(self.disconnected_label);
            self.terminal.lock().exit();
        }
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn resize<H: EventListener>(
    terminal: &Arc<FairMutex<Term<H>>>,
    stream: &Mutex<StreamProcessor>,
    event_proxy: &H,
    size: WindowSize,
) {
    terminal.lock().resize(size);
    stream.lock().unwrap().resize(size);
    event_proxy.send_event(TerminalEvent::Wakeup);
}

fn render_error<H: EventListener>(
    terminal: &Arc<FairMutex<Term<H>>>,
    event_proxy: &H,
    message: &str,
) {
    let text = format!("\r\n\x1b[31m{message}\x1b[0m\r\n");
    render_local(terminal, event_proxy, &text);
}

fn render_local<H: EventListener>(terminal: &Arc<FairMutex<Term<H>>>, event_proxy: &H, text: &str) {
    StreamProcessor::default().feed(&mut *terminal.lock(), event_proxy, text.as_bytes());
    event_proxy.send_event(TerminalEvent::Wakeup);
}

#[cfg(test)]
mod tests;

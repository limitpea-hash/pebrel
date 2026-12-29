//! Independent overlapped reads and writes. Cloning a synchronous COM handle
//! alone can leave the writer waiting behind a pending read on the same file.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Devices::Communication::{
    COMMTIMEOUTS, DCB, GetCommState, SetCommState, SetCommTimeouts,
};
use windows_sys::Win32::Foundation::ERROR_IO_PENDING;
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OVERLAPPED, ReadFile, WriteFile};
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::CreateEventW;

use super::{Flow, Parity, SerialConfig, StopBits};

pub(crate) struct Port {
    file: File,
    event: OwnedHandle,
}

impl Port {
    fn open(path: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .open(path)?;
        Self::new(file)
    }

    fn new(file: File) -> io::Result<Self> {
        // SAFETY: unnamed manual-reset event, no security attributes or borrowed pointers.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateEventW returned a fresh, uniquely owned event.
        Ok(Self { file, event: unsafe { OwnedHandle::from_raw_handle(event) } })
    }

    pub(crate) fn try_clone(&self) -> io::Result<Self> {
        // Each direction must wait on its own event, never on the shared file.
        Self::new(self.file.try_clone()?)
    }

    fn transfer(&mut self, buffer: Buffer<'_>) -> io::Result<usize> {
        let handle = self.file.as_raw_handle();
        // SAFETY: all zeroes is the required initial state of OVERLAPPED.
        let mut op: OVERLAPPED = unsafe { std::mem::zeroed() };
        op.hEvent = self.event.as_raw_handle();
        let mut count = 0;
        // SAFETY: one request per event. ReadFile/WriteFile reset the event when
        // pending. Both slices and the stack frame stay live until completion,
        // including on timeout. The COM driver bounds the wait in both directions.
        unsafe {
            let started = match buffer {
                Buffer::Read(bytes) => {
                    ReadFile(handle, bytes.as_mut_ptr(), bytes.len() as u32, null_mut(), &mut op)
                },
                Buffer::Write(bytes) => {
                    WriteFile(handle, bytes.as_ptr(), bytes.len() as u32, null_mut(), &mut op)
                },
            };
            if started == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                    return Err(error);
                }
            }
            if GetOverlappedResult(handle, &op, &mut count, 1) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(count as usize)
    }
}

enum Buffer<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
}

pub(crate) fn read(port: &mut Port, bytes: &mut [u8]) -> io::Result<usize> {
    port.transfer(Buffer::Read(bytes))
}

pub(crate) fn write(port: &mut Port, bytes: &[u8]) -> io::Result<usize> {
    port.transfer(Buffer::Write(bytes))
}

fn serial_timeouts() -> COMMTIMEOUTS {
    // MAXDWORD/MAXDWORD/finite: return all available bytes immediately, or
    // wake on the first byte. The idle timeout still lets the reader shut down.
    COMMTIMEOUTS {
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: u32::MAX,
        ReadTotalTimeoutConstant: 20,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: 100,
    }
}

pub(crate) fn open(config: &SerialConfig) -> io::Result<Port> {
    // COM10 及以上必须使用 `\\.\` 设备命名空间前缀。
    let path = if config.port.starts_with(r"\\") {
        config.port.clone()
    } else {
        format!(r"\\.\{}", config.port)
    };
    let port = Port::open(&path)?;
    let handle = port.file.as_raw_handle();
    let check = |status: i32| if status != 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    let mut dcb: DCB = unsafe { std::mem::zeroed() };
    dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
    check(unsafe { GetCommState(handle, &mut dcb) })?;
    dcb.BaudRate = config.baud;
    dcb.ByteSize = config.data_bits;
    dcb.Parity = match config.parity {
        Parity::None => 0,
        Parity::Odd => 1,
        Parity::Even => 2,
    };
    dcb.StopBits = match config.stop_bits {
        StopBits::One => 0,
        StopBits::OneAndHalf => 1,
        StopBits::Two => 2,
    };
    // fBinary, fParity, DTR enabled. RTS must use HANDSHAKE for CTS flow control.
    dcb._bitfield = 1 | (u32::from(config.parity != Parity::None) << 1) | (1 << 4);
    dcb._bitfield |= match config.options.flow {
        Flow::None => 1 << 12,
        Flow::Hardware => (1 << 2) | (2 << 12),
        Flow::Software => {
            dcb.XonChar = 0x11;
            dcb.XoffChar = 0x13;
            (1 << 8) | (1 << 9) | (1 << 12)
        },
    };
    check(unsafe { SetCommState(handle, &dcb) })?;
    let timeouts = serial_timeouts();
    // SAFETY: the configured serial handle and the timeout structure are live.
    check(unsafe { SetCommTimeouts(handle, &timeouts) })?;
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};

    #[test]
    fn serial_read_wakes_on_first_byte_with_bounded_idle_wait() {
        let timeouts = serial_timeouts();
        assert_eq!(timeouts.ReadIntervalTimeout, u32::MAX);
        assert_eq!(timeouts.ReadTotalTimeoutMultiplier, u32::MAX);
        assert!((1..=20).contains(&timeouts.ReadTotalTimeoutConstant));
    }

    #[test]
    fn serial_write_can_complete_before_the_pending_read() {
        // A duplex pipe lets CI exercise the same overlapped Windows I/O without
        // a COM driver. The peer sends no reply until the key reaches it.
        let path = format!(r"\\.\pipe\pebrel-serial-test-{}", std::process::id());
        let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
        // SAFETY: wide is NUL-terminated and remains live during the call.
        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                null(),
            )
        };
        assert_ne!(raw, INVALID_HANDLE_VALUE, "{}", io::Error::last_os_error());
        // SAFETY: unique ownership of the server handle returned above.
        let mut peer = unsafe { File::from_raw_handle(raw) };
        let mut writer = Port::open(&path).unwrap();
        let mut reader = writer.try_clone().unwrap();
        assert_ne!(reader.event.as_raw_handle(), writer.event.as_raw_handle());
        let (ready, start) = mpsc::channel();
        let (reply, response) = mpsc::channel();
        let rx = std::thread::spawn(move || {
            for _ in 0..3 {
                let mut byte = [0];
                ready.send(()).unwrap();
                assert_eq!(read(&mut reader, &mut byte).unwrap(), 1);
                reply.send(byte[0]).unwrap();
            }
        });
        let (request, requests) = mpsc::channel();
        let (done, sent) = mpsc::channel();
        let tx = std::thread::spawn(move || {
            for key in requests {
                done.send(write(&mut writer, &[key])).unwrap();
            }
        });
        let limit = Duration::from_secs(3);
        for key in *b"abc" {
            start.recv_timeout(limit).unwrap();
            assert!(matches!(
                response.recv_timeout(Duration::from_millis(20)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            request.send(key).unwrap();
            assert_eq!(sent.recv_timeout(limit).unwrap().unwrap(), 1);
            let mut received = [0];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, [key]);
            peer.write_all(&[key]).unwrap();
            assert_eq!(response.recv_timeout(limit).unwrap(), key);
        }
        drop(request);
        tx.join().unwrap();
        rx.join().unwrap();
    }
}

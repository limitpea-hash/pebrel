//! Native serial configuration and bounded I/O. Unix handles remain nonblocking;
//! Windows drivers receive finite read/write timeouts so shutdown can be consumed.

use std::fs::{File, OpenOptions};
use std::io;

use crate::serial_session::{Flow, Parity, SerialConfig, StopBits};

pub(crate) const PORT_EXAMPLE: &str = if cfg!(windows) {
    "COM3"
} else if cfg!(target_os = "macos") {
    "/dev/cu.usbserial"
} else {
    "/dev/ttyUSB0"
};

/// Windows maps the long stop interval to 1.5 bits for a 5-bit word.
pub(crate) fn long_stop_bits(data_bits: u8) -> StopBits {
    if cfg!(windows) && data_bits == 5 { StopBits::OneAndHalf } else { StopBits::Two }
}

/// Discover devices without opening them (opening can toggle DTR and reset a board).
#[cfg(unix)]
pub(crate) fn available_ports() -> io::Result<Vec<String>> {
    let mut ports = Vec::new();
    for entry in std::fs::read_dir("/dev")? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        if ["cu.", "ttyUSB", "ttyACM", "ttyS", "ttyAMA", "ttyTHS", "ttyXRUSB", "rfcomm"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            ports.push(format!("/dev/{name}"));
        }
    }
    ports.sort_unstable();
    Ok(ports)
}

#[cfg(windows)]
pub(crate) fn available_ports() -> io::Result<Vec<String>> {
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    let mut names = vec![0u16; 4096];
    loop {
        let n =
            unsafe { QueryDosDeviceW(std::ptr::null(), names.as_mut_ptr(), names.len() as u32) };
        if n != 0 {
            let mut ports: Vec<_> = names[..n as usize]
                .split(|c| *c == 0)
                .map(String::from_utf16_lossy)
                .filter_map(|name| name.strip_prefix("COM")?.parse::<u32>().ok())
                .filter(|number| *number > 0)
                .collect();
            ports.sort_unstable();
            ports.dedup();
            return Ok(ports.into_iter().map(|n| format!("COM{n}")).collect());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error()
            != Some(windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER as i32)
            || names.len() >= 1024 * 1024
        {
            return Err(error);
        }
        names.resize(names.len() * 2, 0);
    }
}

#[cfg(unix)]
pub(crate) fn open(config: &SerialConfig) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    if config.stop_bits == StopBits::OneAndHalf {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "1.5 stop bits require Windows"));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
        .open(&config.port)?;
    let fd = file.as_raw_fd();
    let check = |status: libc::c_int| {
        if status == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    };
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    check(unsafe { libc::tcgetattr(fd, &mut termios) })?;
    unsafe { libc::cfmakeraw(&mut termios) };
    termios.c_cflag &= !(libc::CSIZE | libc::PARENB | libc::PARODD | libc::CSTOPB | libc::CRTSCTS);
    termios.c_cflag |= libc::CLOCAL
        | libc::CREAD
        | match config.data_bits {
            5 => libc::CS5,
            6 => libc::CS6,
            7 => libc::CS7,
            _ => libc::CS8,
        };
    match config.parity {
        Parity::None => {},
        Parity::Even => termios.c_cflag |= libc::PARENB,
        Parity::Odd => termios.c_cflag |= libc::PARENB | libc::PARODD,
    }
    if config.stop_bits == StopBits::Two {
        termios.c_cflag |= libc::CSTOPB;
    }
    termios.c_iflag &= !(libc::IXON | libc::IXOFF | libc::IXANY);
    match config.options.flow {
        Flow::None => {},
        Flow::Software => {
            termios.c_iflag |= libc::IXON | libc::IXOFF;
            termios.c_cc[libc::VSTART] = 0x11;
            termios.c_cc[libc::VSTOP] = 0x13;
        },
        Flow::Hardware => termios.c_cflag |= libc::CRTSCTS,
    }
    let speed = baud_constant(config.baud)?;
    check(unsafe { libc::cfsetispeed(&mut termios, speed) })?;
    check(unsafe { libc::cfsetospeed(&mut termios, speed) })?;
    termios.c_cc[libc::VMIN] = 0;
    termios.c_cc[libc::VTIME] = 1;
    check(unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) })?;
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn baud_presets() -> impl Iterator<Item = u32> {
    [
        50, 75, 100, 105, 110, 150, 300, 600, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200,
        128000, 230400, 256000, 460800, 921600,
    ]
    .into_iter()
}

#[cfg(unix)]
const SPEEDS: &[(u32, libc::speed_t)] = &[
    (50, libc::B50),
    (75, libc::B75),
    (110, libc::B110),
    (150, libc::B150),
    (300, libc::B300),
    (600, libc::B600),
    (1200, libc::B1200),
    (2400, libc::B2400),
    (4800, libc::B4800),
    (9600, libc::B9600),
    (19200, libc::B19200),
    (38400, libc::B38400),
    (57600, libc::B57600),
    (115200, libc::B115200),
    (230400, libc::B230400),
    #[cfg(target_os = "linux")]
    (460800, libc::B460800),
    #[cfg(target_os = "linux")]
    (921600, libc::B921600),
];

#[cfg(unix)]
pub(crate) fn baud_presets() -> impl Iterator<Item = u32> {
    SPEEDS.iter().map(|&(rate, _)| rate)
}

#[cfg(unix)]
fn baud_constant(baud: u32) -> io::Result<libc::speed_t> {
    SPEEDS.iter().find(|(rate, _)| *rate == baud).map(|(_, speed)| *speed).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("unsupported baud rate: {baud}"))
    })
}

#[cfg(windows)]
pub(crate) fn open(config: &SerialConfig) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Devices::Communication::{
        COMMTIMEOUTS, DCB, GetCommState, SetCommState, SetCommTimeouts,
    };

    // COM10 及以上必须使用 `\\.\` 设备命名空间前缀。
    let path = if config.port.starts_with(r"\\") {
        config.port.clone()
    } else {
        format!(r"\\.\{}", config.port)
    };
    let file = OpenOptions::new().read(true).write(true).share_mode(0).open(path)?;
    let handle = file.as_raw_handle();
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
    let timeouts = COMMTIMEOUTS {
        ReadIntervalTimeout: u32::MAX,
        ReadTotalTimeoutMultiplier: 0,
        ReadTotalTimeoutConstant: 20,
        WriteTotalTimeoutMultiplier: 0,
        WriteTotalTimeoutConstant: 100,
    };
    check(unsafe { SetCommTimeouts(handle, &timeouts) })?;
    Ok(file)
}

#[cfg(unix)]
fn ready(file: &File, events: libc::c_short) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let mut fd = libc::pollfd { fd: file.as_raw_fd(), events, revents: 0 };
    let status = unsafe { libc::poll(&mut fd, 1, 20) };
    if status < 0 {
        return Err(io::Error::last_os_error());
    }
    if fd.revents & events != 0 {
        return Ok(true);
    }
    if fd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "serial port disconnected"));
    }
    Ok(false)
}

#[cfg(unix)]
pub(crate) fn read(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    use std::io::Read;
    if !ready(file, libc::POLLIN)? {
        return Ok(0);
    }
    match file.read(buf) {
        Ok(0) => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "serial port disconnected")),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(0),
        result => result,
    }
}

#[cfg(windows)]
pub(crate) fn read(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    use std::io::Read;
    file.read(buf)
}

#[cfg(unix)]
pub(crate) fn write(file: &mut File, bytes: &[u8]) -> io::Result<usize> {
    use std::io::Write;
    if !ready(file, libc::POLLOUT)? {
        return Ok(0);
    }
    match file.write(bytes) {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(0),
        result => result,
    }
}

#[cfg(windows)]
pub(crate) fn write(file: &mut File, bytes: &[u8]) -> io::Result<usize> {
    use std::io::Write;
    file.write(bytes)
}

use std::io;
use std::str::FromStr;

pub(crate) const SCHEME: &str = "serial:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Parity {
    None,
    Even,
    Odd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Flow {
    #[default]
    None,
    Software,
    Hardware,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopBits {
    One,
    OneAndHalf,
    Two,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConsoleOptions {
    pub flow: Flow,
    pub gbk: bool,
    pub echo: bool,
    pub keys: bool,
}

/// `serial:<port>[,<baud>[,<data><parity><stop>]]`，如 `serial:COM3,115200,8N1`；缺省 115200 8N1。
/// 不含空白和 shell 元字符，因此可以直接作为 SSH 主机列表里的一个条目保存。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SerialConfig {
    pub port: String,
    pub baud: u32,
    pub max_lines: usize,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub options: ConsoleOptions,
}

impl SerialConfig {
    pub(crate) const DEFAULT_LINES: usize = 5000;

    pub(crate) fn parse_lines(value: &str) -> Option<usize> {
        value.trim().parse::<usize>().ok().filter(|n| (1..=100_000).contains(n))
    }

    pub(crate) fn new(port: String) -> Self {
        Self {
            port,
            baud: 115_200,
            max_lines: Self::DEFAULT_LINES,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: StopBits::One,
            options: ConsoleOptions::default(),
        }
    }
}

impl std::fmt::Display for SerialConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parity = match self.parity {
            Parity::None => "N",
            Parity::Even => "E",
            Parity::Odd => "O",
        };
        let stop = match self.stop_bits {
            StopBits::One => "1",
            StopBits::OneAndHalf => "1.5",
            StopBits::Two => "2",
        };
        write!(f, "{SCHEME}{},{},{}{parity}{stop}", self.port, self.baud, self.data_bits)?;
        match self.options.flow {
            Flow::None => {},
            Flow::Software => f.write_str(",xonxoff")?,
            Flow::Hardware => f.write_str(",rtscts")?,
        }
        for (enabled, flag) in
            [(self.options.gbk, ",gbk"), (self.options.echo, ",echo"), (self.options.keys, ",keys")]
        {
            if enabled {
                f.write_str(flag)?;
            }
        }
        if self.max_lines != Self::DEFAULT_LINES {
            write!(f, ",lines={}", self.max_lines)?;
        }
        Ok(())
    }
}

impl FromStr for SerialConfig {
    type Err = io::Error;

    fn from_str(destination: &str) -> io::Result<Self> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
        let rest = destination
            .strip_prefix(SCHEME)
            .ok_or_else(|| invalid(format!("not a serial destination: {destination}")))?;
        let mut parts = rest.split(',');
        let port = parts.next().unwrap_or_default();
        if port.is_empty()
            || port
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control() || ";&|<>\"'`@".contains(ch))
        {
            return Err(invalid("invalid serial port name".into()));
        }
        let mut config = Self::new(port.into());
        if let Some(baud) = parts.next() {
            config.baud = baud
                .parse()
                .ok()
                .filter(|baud| *baud > 0)
                .ok_or_else(|| invalid(format!("invalid baud rate: {baud}")))?;
        }
        if let Some(frame) = parts.next() {
            let bad = || invalid(format!("invalid frame format: {frame}"));
            let &[data, parity, ref stop @ ..] = frame.as_bytes() else { return Err(bad()) };
            config.data_bits = match data {
                b'5'..=b'8' => data - b'0',
                _ => return Err(bad()),
            };
            config.parity = match parity.to_ascii_uppercase() {
                b'N' => Parity::None,
                b'E' => Parity::Even,
                b'O' => Parity::Odd,
                _ => return Err(bad()),
            };
            config.stop_bits = match stop {
                b"1" => StopBits::One,
                b"1.5" if config.data_bits == 5 => StopBits::OneAndHalf,
                b"2" => StopBits::Two,
                _ => return Err(bad()),
            };
        }
        let options = &mut config.options;
        let mut lines_set = false;
        for part in parts {
            match part {
                "xonxoff" if options.flow == Flow::None => options.flow = Flow::Software,
                "rtscts" if options.flow == Flow::None => options.flow = Flow::Hardware,
                "gbk" if !options.gbk => options.gbk = true,
                "echo" if !options.echo => options.echo = true,
                "keys" if !options.keys => options.keys = true,
                _ if !lines_set && part.starts_with("lines=") => {
                    config.max_lines = Self::parse_lines(&part[6..])
                        .ok_or_else(|| invalid(format!("invalid scrollback limit: {part}")))?;
                    lines_set = true;
                },
                _ => return Err(invalid(format!("unexpected serial option: {part}"))),
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_profiles_round_trip() {
        for destination in [
            "serial:COM11,9600,5O1.5,xonxoff,gbk,echo,keys",
            "serial:/dev/cu.usb,115200,8N1,rtscts",
            "serial:COM12,115200,8N1,keys,lines=321",
        ] {
            assert_eq!(destination.parse::<SerialConfig>().unwrap().to_string(), destination);
        }
        assert_eq!(
            "serial:COM3".parse::<SerialConfig>().unwrap().options,
            ConsoleOptions::default()
        );
    }

    #[test]
    fn serial_history_limit_is_validated_and_old_addresses_keep_the_default() {
        assert_eq!("serial:COM3".parse::<SerialConfig>().unwrap().max_lines, 5000);
        for n in ["", "0", "-1", "100001", "5000,lines=4", "abc"] {
            assert!(format!("serial:COM3,9600,8N1,lines={n}").parse::<SerialConfig>().is_err());
        }
    }

    #[test]
    fn conflicting_or_malformed_options_fail() {
        for suffix in ["8N1.5", "8N1,gbk,gbk", "8N1,xonxoff,rtscts", "8N1,", "8N1,unknown"] {
            assert!(format!("serial:COM3,9600,{suffix}").parse::<SerialConfig>().is_err());
        }
    }
}

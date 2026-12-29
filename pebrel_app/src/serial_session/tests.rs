use super::*;

#[test]
fn bare_port_defaults_to_115200_8n1() {
    let config: SerialConfig = "serial:COM3".parse().unwrap();
    assert_eq!(
        config,
        SerialConfig {
            port: "COM3".into(),
            baud: 115_200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: StopBits::One,
            options: Default::default(),
            max_lines: 5000,
        }
    );
}

#[test]
fn baud_and_frame_override_defaults() {
    let config: SerialConfig = "serial:/dev/ttyUSB0,9600,7e2".parse().unwrap();
    assert_eq!(
        config,
        SerialConfig {
            port: "/dev/ttyUSB0".into(),
            baud: 9600,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: StopBits::Two,
            options: Default::default(),
            max_lines: 5000,
        }
    );
}

#[test]
fn invalid_destinations_are_rejected() {
    for destination in [
        "COM3",
        "serial:",
        "serial:COM3,fast",
        "serial:COM3,9600,9N1",
        "serial:COM3,9600,8M1",
        "serial:COM3,9600,8N1,x",
    ] {
        assert!(destination.parse::<SerialConfig>().is_err(), "{destination}");
    }
}

#[test]
fn display_name_drops_options() {
    assert_eq!(display_name("serial:COM3,9600"), "COM3");
}

#[test]
fn serial_validation_keeps_ssh_routes_separate() {
    use crate::ssh_profiles::{SshConnectionOptions, SshHostJumpMode};
    let options = SshConnectionOptions::default();
    assert!(options.validate("serial:COM3,115200,8N1").is_ok());
    assert!(options.validate("dev@example.com:2222").is_ok());
    assert!(options.validate("serial:COM3,0,8N1").is_err());
    assert!(options.validate("serial:/dev/tty\nUSB0").is_err());
    let jump = SshConnectionOptions {
        jump_mode: SshHostJumpMode::Host,
        jump_host: "serial:COM3".into(),
        ..options.clone()
    };
    assert!(jump.validate("example.com").is_err());
    assert!(jump.validate("serial:COM3").is_err());
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::time::Instant;

    #[derive(Clone)]
    struct Events;
    impl EventListener for Events {
        fn send_event(&self, _: TerminalEvent) {}
    }

    fn open() -> (File, EventLoopSender, Arc<FairMutex<Term<Events>>>) {
        open_with_options("")
    }

    fn open_with_options(options: &str) -> (File, EventLoopSender, Arc<FairMutex<Term<Events>>>) {
        let (master, sender, terminal, _) = open_named(options);
        (master, sender, terminal)
    }

    fn open_named(options: &str) -> (File, EventLoopSender, Arc<FairMutex<Term<Events>>>, String) {
        let (mut master, mut slave) = (0, 0);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        let master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut name = [0; 1024];
        assert_eq!(unsafe { libc::ttyname_r(slave.as_raw_fd(), name.as_mut_ptr(), name.len()) }, 0);
        let path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }.to_str().unwrap();
        let size = WindowSize { num_cols: 80, num_lines: 24, cell_width: 8, cell_height: 16 };
        let terminal = Arc::new(FairMutex::new(Term::new(Default::default(), &size, Events)));
        let address = format!("serial:{path}{options}");
        let sender = spawn_session(
            prepare(&address).unwrap(),
            Arc::clone(&terminal),
            Events,
            Transcript::new(SerialConfig::DEFAULT_LINES),
        )
        .unwrap();
        (master, sender, terminal, address)
    }

    #[test]
    fn serial_manual_disconnect_reopens_the_same_port_with_a_fresh_queue() {
        use std::io::Read;
        let (mut master, sender, terminal, address) = open_named(",115200,8N1,keys");
        sender.send(Msg::Input(vec![1].into())).unwrap();
        sender.send(Msg::Input(vec![24].into())).unwrap();
        wait_closed(&terminal);
        assert!(sender.send(Msg::Input(vec![b'x'].into())).is_err());
        let reopened = spawn_session(
            prepare(&address).unwrap(),
            Arc::clone(&terminal),
            Events,
            Transcript::new(SerialConfig::DEFAULT_LINES),
        )
        .unwrap();
        reopened.send(Msg::Input(vec![b'y'].into())).unwrap();
        let mut fd = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut fd, 1, 2000) }, 1);
        let mut byte = [0];
        master.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'y']);
        reopened.send(Msg::Shutdown).unwrap();
        wait_closed(&terminal);
    }

    fn wait_closed(terminal: &Arc<FairMutex<Term<Events>>>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Arc::strong_count(terminal) != 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(Arc::strong_count(terminal), 1, "both serial workers must release the session");
    }

    #[test]
    fn shutdown_and_sender_drop_cancel_serial_backpressure() {
        for explicit_shutdown in [true, false] {
            let (master, sender, terminal) = open();
            sender.send(Msg::Input(vec![b'x'; 1024 * 1024].into())).unwrap();
            // Wait for real progress, then leave the peer undrained. A blocking
            // write_all cannot finish the payload; shutdown must cancel it.
            let mut fd = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 2000) }, 1);
            if explicit_shutdown {
                sender.send(Msg::Shutdown).unwrap();
            }
            drop(sender);
            wait_closed(&terminal);
            drop(master);
        }
    }

    #[test]
    fn serial_partial_writes_preserve_all_bytes_in_order() {
        use std::io::Read;
        let (mut master, sender, terminal) = open();
        let expected: Vec<u8> = (0..96 * 1024).map(|n| (n % 251) as u8).collect();
        for part in expected.chunks(17000) {
            sender.send(Msg::Input(part.to_vec().into())).unwrap();
        }
        let mut received = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(4);
        while received.len() < expected.len() && Instant::now() < deadline {
            let mut fd = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut fd, 1, 100) } > 0 {
                let mut bytes = [0; 997];
                let n = master.read(&mut bytes).unwrap();
                received.extend_from_slice(&bytes[..n]);
            }
        }
        sender.send(Msg::Shutdown).unwrap();
        wait_closed(&terminal);
        assert_eq!(received, expected);
    }

    #[test]
    fn serial_unix_flow_modes_do_not_inherit_previous_driver_flags() {
        for (options, software) in [(",9600,8N1,xonxoff", true), (",9600,8N1", false)] {
            let (master, sender, terminal) = open_with_options(options);
            let mut state: libc::termios = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::tcgetattr(master.as_raw_fd(), &mut state) }, 0);
            let flags = libc::IXON | libc::IXOFF;
            assert_eq!(state.c_iflag & flags, if software { flags } else { 0 });
            assert_eq!(state.c_cflag & libc::CRTSCTS, 0);
            sender.send(Msg::Shutdown).unwrap();
            wait_closed(&terminal);
        }
    }

    #[test]
    fn serial_console_line_and_controls_use_only_local_feedback() {
        use std::io::Read;
        let (mut master, sender, terminal) = open_with_options(",9600,8N1,echo,keys");
        let send = |bytes: &[u8]| sender.send(Msg::Input(bytes.to_vec().into())).unwrap();
        send(&[1]);
        send(&[3]);
        send("中X".as_bytes());
        send(&[127]);
        send(b"\r");
        let mut expected = &[0xd6u8, 0xd0, 13, 10][..];
        while !expected.is_empty() {
            let mut fd = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 2000) }, 1);
            let mut buf = [0; 32];
            let n = master.read(&mut buf).unwrap();
            assert!(n > 0);
            expected = expected.strip_prefix(&buf[..n]).expect("unexpected serial bytes");
        }
        send(&[1]);
        send(&[24]);
        wait_closed(&terminal);
    }

    #[test]
    fn serial_peer_disconnect_releases_workers_without_shutdown() {
        let (master, _sender, terminal) = open();
        drop(master);
        wait_closed(&terminal);
    }
}

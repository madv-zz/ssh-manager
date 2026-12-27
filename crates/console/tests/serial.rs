//! A pseudo terminal pair stands in for a serial port and the device on it.

use console::serial;

#[test]
fn listing_ports_works() {
    serial::ports().unwrap();
}

#[cfg(target_os = "linux")]
mod pty {
    use std::io::ErrorKind;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use console::serial::{self, FlowControl, Settings, StopBits};

    /// The device end, and the path of the end that the app opens. The second
    /// handle keeps the pair alive until the app has opened it.
    fn pair() -> (serial2::SerialPort, serial2::SerialPort, PathBuf) {
        let (device, port) = serial2::SerialPort::pair().unwrap();
        let path = std::fs::read_link(format!("/proc/self/fd/{}", port.as_raw_fd())).unwrap();
        (device, port, path)
    }

    fn read_exactly(device: &serial2::SerialPort, length: usize) -> Vec<u8> {
        let mut buffer = vec![0; length];
        device.read_exact(&mut buffer).unwrap();
        buffer
    }

    #[tokio::test]
    async fn bytes_pass_unchanged_in_both_directions() {
        let (device, _port, path) = pair();
        let (mut reader, writer) = serial::open(&path, &Settings::default()).unwrap();
        // Control characters and high bytes: nothing may be translated.
        let bytes = [b'a', b'\r', b'\n', 0x03, 0x11, 0x13, 0x00, 0xff];
        writer.write(&bytes).await.unwrap();
        assert_eq!(read_exactly(&device, bytes.len()), bytes);
        device.write_all(&bytes).unwrap();
        let mut seen = Vec::new();
        while seen.len() < bytes.len() {
            seen.extend(reader.read().await.unwrap());
        }
        assert_eq!(seen, bytes);
    }

    #[tokio::test]
    async fn speed_stop_bits_and_flow_control_are_set_on_the_port() {
        let (device, _port, path) = pair();
        for (speed, stop_bits, flow_control) in [
            (115_200, StopBits::One, FlowControl::None),
            (38400, StopBits::Two, FlowControl::XonXoff),
            (1200, StopBits::One, FlowControl::RtsCts),
        ] {
            let settings = Settings {
                speed,
                stop_bits,
                flow_control,
                ..Settings::default()
            };
            let _halves = serial::open(&path, &settings).unwrap();
            // The device end reports the settings of the other end.
            let applied = device.get_configuration().unwrap();
            assert_eq!(applied.get_baud_rate().unwrap(), speed);
            assert_eq!(applied.get_stop_bits().unwrap(), stop_bits);
            assert_eq!(applied.get_flow_control().unwrap(), flow_control);
        }
    }

    // A pseudo terminal accepts a Break but does not pass it on, so only the
    // calls are checked here. The signal itself needs real hardware.
    #[tokio::test]
    async fn a_break_is_sent_and_the_port_stays_usable() {
        let (device, _port, path) = pair();
        let (_reader, writer) = serial::open(&path, &Settings::default()).unwrap();
        writer.send_break(serial::DEFAULT_BREAK).await.unwrap();
        let cancelled = tokio::time::timeout(
            Duration::from_millis(10),
            writer.send_break(Duration::from_secs(60)),
        )
        .await;
        assert!(cancelled.is_err());
        writer.write(b"ok").await.unwrap();
        assert_eq!(read_exactly(&device, 2), b"ok");
    }

    #[tokio::test]
    async fn the_reader_ends_when_the_port_goes_away() {
        let (device, port, path) = pair();
        let (mut reader, _writer) = serial::open(&path, &Settings::default()).unwrap();
        drop(port);
        drop(device);
        assert_eq!(reader.read().await, None);
    }

    #[tokio::test]
    async fn impossible_requests_are_errors() {
        let (_device, _port, path) = pair();
        for speed in [0, u32::MAX] {
            let settings = Settings {
                speed,
                ..Settings::default()
            };
            let error = serial::open(&path, &settings).err().unwrap();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
        }
        assert!(serial::open(Path::new("/nonexistent"), &Settings::default()).is_err());
        assert!(serial::open(Path::new("/dev/null"), &Settings::default()).is_err());
    }
}

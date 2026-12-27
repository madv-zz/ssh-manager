//! A serial port, split in a reading and a writing half.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serial2_tokio::SerialPort;
pub use serial2_tokio::{COMMON_BAUD_RATES, CharSize, FlowControl, Parity, StopBits};

/// Highest speed accepted; faster than any console cable.
const MAX_SPEED: u32 = 4_000_000;
/// Longest Break signal that can be asked for.
const MAX_BREAK: Duration = Duration::from_secs(5);
/// How long a Break lasts when the user does not choose.
pub const DEFAULT_BREAK: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// In bits per second.
    pub speed: u32,
    pub data_bits: CharSize,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

/// 9600 8N1 without flow control, the usual console of network equipment.
impl Default for Settings {
    fn default() -> Self {
        Self {
            speed: 9600,
            data_bits: CharSize::Bits8,
            parity: Parity::None,
            stop_bits: StopBits::One,
            flow_control: FlowControl::None,
        }
    }
}

impl Settings {
    /// Put these settings in the ones of the operating system, in raw mode.
    fn apply(&self, port: &mut serial2_tokio::Settings) -> io::Result<()> {
        port.set_raw();
        port.set_baud_rate(self.speed)?;
        port.set_char_size(self.data_bits);
        port.set_parity(self.parity);
        port.set_stop_bits(self.stop_bits);
        port.set_flow_control(self.flow_control);
        Ok(())
    }
}

/// The serial ports of this computer, such as `/dev/ttyUSB0` or `COM3`.
pub fn ports() -> io::Result<Vec<PathBuf>> {
    let mut ports = SerialPort::available_ports()?;
    ports.sort();
    Ok(ports)
}

/// Open a port. Fails when the port cannot do what the settings ask for.
pub fn open(port: &Path, settings: &Settings) -> io::Result<(SerialReader, SerialWriter)> {
    // Speed 0 means "hang up" to some systems.
    if settings.speed == 0 || settings.speed > MAX_SPEED {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "speed out of range",
        ));
    }
    let port = SerialPort::open(port, |mut port: serial2_tokio::Settings| {
        settings.apply(&mut port)?;
        Ok(port)
    })?;
    // Many console cables stay silent without these lines. Ports that do not
    // have them refuse, which is no reason to give up. With hardware flow
    // control the driver owns RTS.
    let _ = port.set_dtr(true);
    if settings.flow_control != FlowControl::RtsCts {
        let _ = port.set_rts(true);
    }
    let port = Arc::new(port);
    Ok((SerialReader(port.clone()), SerialWriter(port)))
}

/// The port closes when both halves are dropped.
pub struct SerialReader(Arc<SerialPort>);

impl SerialReader {
    /// The next piece of output, or `None` when the port is gone, for example
    /// because the cable was pulled out.
    pub async fn read(&mut self) -> Option<Vec<u8>> {
        let mut buffer = [0; 4096];
        match self.0.read(&mut buffer).await {
            Ok(0) | Err(_) => None,
            Ok(length) => Some(buffer[..length].to_vec()),
        }
    }
}

pub struct SerialWriter(Arc<SerialPort>);

impl SerialWriter {
    /// Waits for as long as flow control holds the data back.
    pub async fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes).await
    }

    /// Hold the line in the Break state, at most five seconds. The line is
    /// released also when this is cancelled.
    pub async fn send_break(&self, duration: Duration) -> io::Result<()> {
        struct Release<'a>(&'a SerialPort);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                let _ = self.0.set_break(false);
            }
        }
        self.0.set_break(true)?;
        let release = Release(&self.0);
        tokio::time::sleep(duration.min(MAX_BREAK)).await;
        std::mem::forget(release);
        self.0.set_break(false)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    // A pseudo terminal forces 8 data bits and no parity, so those are checked
    // on the settings handed to the system.
    #[test]
    fn every_setting_reaches_the_system_settings() {
        let (device, _other) = serial2::SerialPort::pair().unwrap();
        for data_bits in [
            CharSize::Bits5,
            CharSize::Bits6,
            CharSize::Bits7,
            CharSize::Bits8,
        ] {
            for parity in [Parity::None, Parity::Odd, Parity::Even] {
                for stop_bits in [StopBits::One, StopBits::Two] {
                    let wanted = Settings {
                        speed: 19200,
                        data_bits,
                        parity,
                        stop_bits,
                        flow_control: FlowControl::XonXoff,
                    };
                    let mut system = device.get_configuration().unwrap();
                    wanted.apply(&mut system).unwrap();
                    assert_eq!(system.get_baud_rate().unwrap(), 19200);
                    assert_eq!(system.get_char_size().unwrap(), data_bits);
                    assert_eq!(system.get_parity().unwrap(), parity);
                    assert_eq!(system.get_stop_bits().unwrap(), stop_bits);
                    assert_eq!(system.get_flow_control().unwrap(), FlowControl::XonXoff);
                }
            }
        }
    }
}

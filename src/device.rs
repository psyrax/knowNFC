use crate::{model::Capture, protocol::{encode_command, parse_capture, Command}};
use std::{fs::{self, OpenOptions}, io::{self, BufRead, BufReader, Read, Write}, path::Path, process::Command as Process, time::{Duration, Instant}};

pub fn ports() -> Vec<String> {
    let mut aliases: Vec<_> = fs::read_dir("/dev/serial/by-id")
        .into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    aliases.sort();
    let mut ports: Vec<_> = fs::read_dir("/dev").into_iter().flatten().flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.starts_with("ttyACM") || name.starts_with("ttyUSB")))
        .map(|entry| entry.path())
        .map(|path| {
            aliases.iter().find(|alias| fs::canonicalize(alias).ok().as_ref() == Some(&path))
                .unwrap_or(&path).display().to_string()
        }).collect();
    ports.sort();
    // A Proxmark is a serial port too, but it speaks its own language.
    ports.retain(|port| !crate::proxmark::is_device(Path::new(port)));
    let tagged: Vec<_> = ports.iter().filter(|port| {
        let Some(tty) = fs::canonicalize(port).ok().and_then(|path| path.file_name().map(|name| name.to_owned())) else {
            return false;
        };
        let Ok(usb_path) = fs::canonicalize(Path::new("/sys/class/tty").join(tty).join("device")) else {
            return false;
        };
        usb_path.ancestors().any(|device| {
            let (Ok(vid), Ok(pid)) = (fs::read_to_string(device.join("idVendor")), fs::read_to_string(device.join("idProduct"))) else {
                return false;
            };
            matches!((vid.trim(), pid.trim()), ("1209", "005e" | "805e" | "015e" | "025e") | ("2341", "005e"))
        })
    }).cloned().collect();
    let mut readers = if tagged.is_empty() { ports } else { tagged };
    readers.extend(crate::proxmark::devices());
    readers.extend(crate::xixei::devices());
    readers
}

/// What to call a reader listed by [`ports`], such as `BomberCat en ttyACM0`.
pub fn reader_name(port: &str) -> String {
    let path = fs::canonicalize(port).unwrap_or_else(|_| port.into());
    let node = path.file_name().map_or_else(|| port.to_owned(), |name| name.to_string_lossy().into_owned());
    let reader = if crate::xixei::is_device(&path) {
        "XIXEI X7"
    } else if crate::proxmark::is_device(&path) {
        "Proxmark3"
    } else {
        "BomberCat"
    };
    format!("{reader} en {node}")
}

pub struct Reading {
    pub capture: Capture,
    pub interruption: Option<String>,
}

pub fn read_card(path: &Path) -> io::Result<Reading> {
    if crate::xixei::is_device(path) {
        return crate::xixei::read_card(path);
    }
    if crate::proxmark::is_device(path) {
        return crate::proxmark::read_card(path);
    }
    let mut port = OpenOptions::new().read(true).write(true).open(path).map_err(|error| {
        io::Error::new(error.kind(), format!("No se pudo abrir {}: {error}", path.display()))
    })?;
    let status = Process::new("stty").arg("-F").arg(path)
        .args(["115200", "raw", "-echo", "min", "0", "time", "70"]).status()?;
    if !status.success() {
        return Err(io::Error::other("No se pudo configurar el puerto serie"));
    }
    read_card_from(&mut port)
}

/// Ask the BomberCat for a read that also lists every packet exchanged with its
/// NFC controller, and return the lines as they arrive.
pub fn trace(path: &Path) -> io::Result<Vec<String>> {
    let mut port = OpenOptions::new().read(true).write(true).open(path).map_err(|error| {
        io::Error::new(error.kind(), format!("No se pudo abrir {}: {error}", path.display()))
    })?;
    let status = Process::new("stty").arg("-F").arg(path)
        .args(["115200", "raw", "-echo", "min", "0", "time", "70"]).status()?;
    if !status.success() {
        return Err(io::Error::other("No se pudo configurar el puerto serie"));
    }
    port.write_all(b"TRACE 3\n")?;
    let mut lines = Vec::new();
    for line in BufReader::new(Deadline { inner: port, end: Instant::now() + Duration::from_secs(20) }).lines() {
        let line = line?;
        let done = line.starts_with("END ");
        lines.push(line.trim_end().to_owned());
        if done {
            return Ok(hide_payment_answers(lines));
        }
    }
    Err(io::Error::other("La placa no terminó la traza. ¿Tiene el firmware con TRACE?"))
}

/// A trace shows packets as exchanged, before any card number is truncated.
/// Once the payment directory has been asked for, the card's answers are left out.
pub fn hide_payment_answers(lines: Vec<String>) -> Vec<String> {
    const DIRECTORY: &str = "325041592E5359532E4444463031"; // 2PAY.SYS.DDF01
    let mut payment = false;
    lines.into_iter().map(|line| {
        let fields: Vec<&str> = line.split(' ').collect();
        match fields.as_slice() {
            ["NCI", _, "TX", packet] if packet.contains(DIRECTORY) => payment = true,
            ["NCI", id, "RX", packet] if payment => {
                return format!("NCI {id} RX (oculto: {} bytes de una tarjeta de pago)", packet.len() / 2);
            }
            ["DATA", id, kind, offset, hex] if crate::emv::is_region(kind) => {
                return format!("DATA {id} {kind} {offset} (oculto: {} bytes)", hex.len() / 2);
            }
            _ => {}
        }
        line
    }).collect()
}

pub fn read_card_from<T: Read + Write>(transport: T) -> io::Result<Reading> {
    let mut reader = BufReader::new(Deadline { inner: transport, end: Instant::now() + Duration::from_secs(20) });
    reader.get_mut().inner.write_all(encode_command(Command::Ping, 1).as_bytes())?;
    reader.get_mut().inner.flush()?;
    let mut pong = Vec::new();
    (&mut reader).take(513).read_until(b'\n', &mut pong)?;
    if pong != b"PONG 1 1 1.3\n" && pong != b"PONG 1 1 1.3\r\n" {
        return Err(io::Error::other("La placa no respondió con el protocolo knowNFC v1 para BomberCat 1.3"));
    }
    reader.get_mut().inner.write_all(encode_command(Command::Read, 2).as_bytes())?;
    reader.get_mut().inner.flush()?;
    match parse_capture(reader, 2) {
        Ok(mut capture) => {
            crate::emv::redact(&mut capture);
            Ok(Reading { capture, interruption: None })
        }
        Err(error) if !error.partial.meta.is_empty() || !error.partial.regions.is_empty() => {
            let interruption = Some(error.to_string());
            let mut capture = *error.partial;
            crate::emv::redact(&mut capture);
            capture.issues.push(crate::model::ReadIssue { code: "HOST_INTERRUPTED".into(), kind: "CAPTURE".into() });
            Ok(Reading { capture, interruption })
        }
        Err(error) => Err(io::Error::other(error)),
    }
}

struct Deadline<T> {
    inner: T,
    end: Instant,
}

impl<T: Read> Read for Deadline<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.end {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Tiempo de lectura agotado"));
        }
        self.inner.read(bytes)
    }
}

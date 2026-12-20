//! Proxmark3 with Iceman firmware, spoken to directly over its USB serial port.
//!
//! Every frame is `PM3a`, a 16-bit length with the top bit set, a 16-bit command
//! and the payload, closed by `a3`. Answers come back as `PM3b`, length, a signed
//! status, a reason byte, the command they answer and the payload, closed by `b3`.
//! Only reader commands are used: select a card, exchange with it, read a block.

use crate::{isodep, protocol::parse_capture, xixei::{self, Frames, WELL_KNOWN_KEYS}};
use std::{fs::{self, OpenOptions}, io::{self, Read, Write}, path::Path, process::Command as Process, time::{Duration, Instant}};

const USB_IDS: [(&str, &str); 2] = [("9ac4", "4b8f"), ("502d", "502d")];

const PING: u16 = 0x0109;
const VERSION: u16 = 0x0107;
const WAIT_EXTENSION: u16 = 0x0116;
const READER_14A: u16 = 0x0385;
const COMMAND_14B: u16 = 0x0305;
const DROP_FIELD: u16 = 0x0430;
const CLASSIC_READ_BLOCK: u16 = 0x0620;

// ISO 14443-A reader flags.
const A_CONNECT: u32 = 1 << 0;
const A_KEEP_FIELD: u32 = 1 << 1;
const A_APDU: u32 = 1 << 2;
const A_RAW: u32 = 1 << 3;
const A_APPEND_CRC: u32 = 1 << 5;
// ISO 14443-B command flags.
const B_CONNECT: u16 = 1 << 0;
const B_DISCONNECT: u16 = 1 << 1;
const B_APDU: u16 = 1 << 2;
const B_SELECT: u16 = 1 << 6;

/// More of the answer follows in another frame.
const CHAINING: u8 = 0x10;

/// The serial ports that belong to a Proxmark3.
pub fn devices() -> Vec<String> {
    let mut found: Vec<String> = fs::read_dir("/dev").into_iter().flatten().flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("ttyACM")))
        .filter(|path| is_device(path))
        .map(|path| path.display().to_string())
        .collect();
    found.sort();
    found
}

/// True when the USB device behind this serial port identifies as a Proxmark3.
pub fn is_device(path: &Path) -> bool {
    let Some(node) = fs::canonicalize(path).ok().and_then(|path| path.file_name().map(|name| name.to_owned())) else {
        return false;
    };
    let Ok(usb) = fs::canonicalize(Path::new("/sys/class/tty").join(node).join("device")) else {
        return false;
    };
    usb.ancestors().any(|device| {
        let id = |file: &str| fs::read_to_string(device.join(file)).map(|text| text.trim().to_lowercase());
        matches!((id("idVendor"), id("idProduct")), (Ok(vendor), Ok(product)) if USB_IDS.contains(&(vendor.as_str(), product.as_str())))
    })
}

pub fn encode_frame(command: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = b"PM3a".to_vec();
    frame.extend_from_slice(&(payload.len() as u16 | 0x8000).to_le_bytes());
    frame.extend_from_slice(&command.to_le_bytes());
    frame.extend_from_slice(payload);
    frame.extend_from_slice(b"a3");
    frame
}

/// One answer from the device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub command: u16,
    /// Zero on success, negative otherwise.
    pub status: i8,
    pub data: Vec<u8>,
}

pub struct Session<T> {
    port: T,
}

impl<T: Read + Write> Session<T> {
    pub fn new(port: T) -> Self {
        Session { port }
    }

    fn fill(&mut self, bytes: &mut [u8], until: Instant) -> io::Result<()> {
        let mut have = 0;
        while have < bytes.len() {
            if Instant::now() >= until {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "El Proxmark no respondió a tiempo"));
            }
            match self.port.read(&mut bytes[have..]) {
                Ok(count) => have += count, // zero while the port waits for more
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn receive(&mut self, until: Instant) -> io::Result<Reply> {
        // Resynchronize on the preamble: the device may have been mid-sentence.
        let mut magic = [0u8; 4];
        self.fill(&mut magic, until)?;
        while &magic != b"PM3b" {
            magic.rotate_left(1);
            self.fill(&mut magic[3..], until)?;
        }
        let mut head = [0u8; 6];
        self.fill(&mut head, until)?;
        let length = usize::from(u16::from_le_bytes([head[0], head[1]]) & 0x7FFF);
        let mut data = vec![0u8; length + 2];
        self.fill(&mut data, until)?;
        data.truncate(length);
        Ok(Reply { command: u16::from_le_bytes([head[4], head[5]]), status: head[2] as i8, data })
    }

    /// Send a command and wait for its own answer, skipping the device's log lines.
    pub fn command(&mut self, command: u16, payload: &[u8], timeout: Duration) -> io::Result<Reply> {
        self.port.write_all(&encode_frame(command, payload))?;
        self.port.flush()?;
        let mut until = Instant::now() + timeout;
        loop {
            let reply = self.receive(until)?;
            if reply.command == WAIT_EXTENSION {
                until += timeout; // the device asks for more time
            } else if reply.command == command {
                return Ok(reply);
            }
        }
    }

    pub fn ping(&mut self) -> io::Result<bool> {
        let sent = [0x6B, 0x4E, 0x46, 0x43];
        Ok(self.command(PING, &sent, Duration::from_secs(2))?.data == sent)
    }

    /// The firmware's own description, such as `Iceman/master/v4.20728`.
    pub fn firmware(&mut self) -> io::Result<String> {
        let reply = self.command(VERSION, &[], Duration::from_secs(2))?;
        let text = String::from_utf8_lossy(reply.data.get(12..).unwrap_or_default()).into_owned();
        let line = text.lines().find(|line| line.contains("OS....")).unwrap_or_default();
        Ok(line.split_whitespace().nth(1).unwrap_or("Proxmark3").to_owned())
    }

    fn reader_14a(&mut self, flags: u32, data: &[u8]) -> io::Result<(u8, Vec<u8>)> {
        let mut payload = Vec::with_capacity(16 + data.len());
        payload.extend_from_slice(&flags.to_le_bytes());
        payload.extend_from_slice(&[0; 8]); // timeout and wait, both left at their defaults
        payload.extend_from_slice(&(data.len() as u16).to_le_bytes());
        payload.extend_from_slice(&[0; 2]); // whole bytes only
        payload.extend_from_slice(data);
        let reply = self.command(READER_14A, &payload, Duration::from_secs(4))?;
        if reply.status != 0 || reply.data.len() < 4 {
            return Err(io::Error::other(format!("El Proxmark rechazó la orden (estado {})", reply.status)));
        }
        let length = usize::from(u16::from_le_bytes([reply.data[0], reply.data[1]]));
        Ok((reply.data[2], reply.data[4..].iter().copied().take(length).collect()))
    }

    /// Turn the field on and select the ISO 14443-A card on the antenna.
    pub fn select_a(&mut self) -> io::Result<Option<CardA>> {
        let (selected, card) = self.reader_14a(A_CONNECT | A_KEEP_FIELD, &[])?;
        if selected == 0 || card.len() < 15 {
            return Ok(None);
        }
        let uid = card[..usize::from(card[10]).min(10)].to_vec();
        let ats_length = usize::from(card[14]);
        // The answer to select starts with its own length; the CRC after it is not part of it.
        let ats = card.get(15..15 + ats_length).map(|ats| ats[..usize::from(ats.first().copied().unwrap_or(0)).min(ats.len())].to_vec())
            .unwrap_or_default();
        Ok(Some(CardA { uid, atqa: [card[11], card[12]], sak: card[13], ats }))
    }

    /// Exchange one frame with the selected card; the device adds and the card
    /// returns a CRC, which is dropped here.
    fn raw_a(&mut self, frame: &[u8]) -> io::Result<Vec<u8>> {
        let (_, mut answer) = self.reader_14a(A_RAW | A_APPEND_CRC | A_KEEP_FIELD, frame)?;
        if answer.len() >= 3 {
            answer.truncate(answer.len() - 2);
        }
        Ok(answer)
    }

    fn apdu_a(&mut self, command: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let mut whole = Vec::new();
        let mut part = command;
        loop {
            let (control, answer) = self.reader_14a(A_APDU | A_KEEP_FIELD, part)?;
            if answer.len() < 2 {
                return Ok(None);
            }
            whole.extend_from_slice(&answer[..answer.len() - 2]);
            if control & CHAINING == 0 || whole.len() > 4096 {
                return Ok(Some(whole));
            }
            part = &[]; // ask for the next piece
        }
    }

    fn command_14b(&mut self, flags: u16, data: &[u8]) -> io::Result<Reply> {
        let mut payload = Vec::with_capacity(8 + data.len());
        payload.extend_from_slice(&flags.to_le_bytes());
        payload.extend_from_slice(&[0; 4]);
        payload.extend_from_slice(&(data.len() as u16).to_le_bytes());
        payload.extend_from_slice(data);
        self.command(COMMAND_14B, &payload, Duration::from_secs(4))
    }

    /// Turn the field on and select the ISO 14443-B card on the antenna.
    pub fn select_b(&mut self) -> io::Result<Option<CardB>> {
        let reply = self.command_14b(B_CONNECT | B_SELECT, &[])?;
        if reply.status != 0 || reply.data.len() < 18 {
            return Ok(None);
        }
        let card = &reply.data;
        let uid = card[..usize::from(card[10]).min(10)].to_vec();
        let mut atqb = [0u8; 7];
        atqb.copy_from_slice(&card[11..18]);
        Ok(Some(CardB { uid, atqb }))
    }

    fn apdu_b(&mut self, command: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let mut whole = Vec::new();
        let mut part = command;
        loop {
            let reply = self.command_14b(B_APDU, part)?;
            if reply.status != 0 || reply.data.len() < 3 {
                return Ok(None);
            }
            let length = usize::from(u16::from_le_bytes([reply.data[1], reply.data[2]]));
            let answer: Vec<u8> = reply.data[3..].iter().copied().take(length).collect();
            if answer.len() < 2 {
                return Ok(None);
            }
            whole.extend_from_slice(&answer[..answer.len() - 2]);
            if reply.data[0] & CHAINING == 0 || whole.len() > 4096 {
                return Ok(Some(whole));
            }
            part = &[];
        }
    }

    /// Open a MIFARE Classic block with a key and read it, in one step.
    fn classic_block(&mut self, block: u8, key_b: bool, key: &[u8; 6]) -> io::Result<Option<Vec<u8>>> {
        let payload = [&[block, u8::from(key_b)][..], key].concat();
        let reply = self.command(CLASSIC_READ_BLOCK, &payload, Duration::from_secs(4))?;
        Ok((reply.status == 0 && reply.data.len() == 16).then_some(reply.data))
    }

    /// Turn the field off. The device does not answer this one.
    pub fn release(&mut self) -> io::Result<()> {
        self.port.write_all(&encode_frame(COMMAND_14B, &[&B_DISCONNECT.to_le_bytes()[..], &[0; 6]].concat()))?;
        self.port.write_all(&encode_frame(DROP_FIELD, &[]))?;
        self.port.flush()
    }
}

/// An ISO 14443-A card as it answered the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardA {
    pub uid: Vec<u8>,
    /// As sent by the card, least significant byte first.
    pub atqa: [u8; 2],
    pub sak: u8,
    /// Answer to select with its length byte, empty when the card has none.
    pub ats: Vec<u8>,
}

/// An ISO 14443-B card as it answered the selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardB {
    /// The four-byte identifier (PUPI).
    pub uid: Vec<u8>,
    /// Application data and protocol information.
    pub atqb: [u8; 7],
}

struct DepA<'a, T>(&'a mut Session<T>);
struct DepB<'a, T>(&'a mut Session<T>);

impl<T: Read + Write> isodep::Card for DepA<'_, T> {
    fn apdu(&mut self, command: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.0.apdu_a(command)
    }
}

impl<T: Read + Write> isodep::Card for DepB<'_, T> {
    fn apdu(&mut self, command: &[u8]) -> io::Result<Option<Vec<u8>>> {
        self.0.apdu_b(command)
    }
}

/// Sectors of a MIFARE Classic are opened only with [`WELL_KNOWN_KEYS`]. Each
/// read opens the block by itself, so a key is known to work once it has read one.
fn read_classic<T: Read + Write>(session: &mut Session<T>, sak: u8, frames: &mut Frames) -> io::Result<()> {
    let mut keys = WELL_KNOWN_KEYS.to_vec();
    let mut first = 0usize;
    for (sector, &blocks) in xixei::classic_sectors(sak).iter().enumerate() {
        let mut read = vec![false; usize::from(blocks)];
        for key_b in [false, true] {
            let Some(pending) = read.iter().position(|done| !done) else { break };
            let mut opened = None;
            for (index, key) in keys.iter().enumerate() {
                if let Some(bytes) = session.classic_block((first + pending) as u8, key_b, key)? {
                    opened = Some((index, bytes));
                    break;
                }
            }
            let Some((index, bytes)) = opened else { continue };
            let key = keys.remove(index);
            keys.insert(0, key); // cards tend to repeat their keys
            frames.data(if key_b { "MFC_KEY_B" } else { "MFC_KEY_A" }, sector, &key);
            frames.data("MFC_BLOCK", first + pending, &bytes);
            read[pending] = true;
            for offset in 0..usize::from(blocks) {
                if read[offset] {
                    continue;
                }
                if let Some(bytes) = session.classic_block((first + offset) as u8, key_b, &key)? {
                    frames.data("MFC_BLOCK", first + offset, &bytes);
                    read[offset] = true;
                }
            }
        }
        if read.contains(&false) {
            frames.issue("DENIED", &format!("MFC_SECTOR_{sector:02}"));
        }
        first += usize::from(blocks);
    }
    Ok(())
}

/// Read the card on the antenna into wire frames, in the grammar of [`crate::protocol`].
fn read_frames<T: Read + Write>(session: &mut Session<T>, firmware: &str) -> io::Result<String> {
    let mut frames = Frames::new();
    let reader = |frames: &mut Frames| {
        frames.meta("reader", "Proxmark3");
        frames.meta("reader_firmware", &firmware.split_whitespace().collect::<Vec<_>>().join("_"));
    };
    if let Some(card) = session.select_a()? {
        reader(&mut frames);
        let protocol = match card.sak {
            sak if sak & 0x08 != 0 => "MIFARE",
            sak if sak & 0x20 != 0 => "ISO_DEP",
            0x00 => "T2T",
            _ => "UNKNOWN",
        };
        frames.meta("technology", "NFC_A");
        frames.meta("protocol", protocol);
        frames.meta("uid", &xixei::hex(&card.uid));
        frames.meta("atqa", &xixei::hex(&card.atqa));
        frames.meta("sak", &xixei::hex(&[card.sak]));
        if !card.ats.is_empty() && card.ats.len() <= 32 {
            frames.meta("ats", &xixei::hex(&card.ats));
        }
        match protocol {
            "MIFARE" => read_classic(session, card.sak, &mut frames)?,
            "T2T" => xixei::read_type2(|page| {
                let answer = session.raw_a(&[0x30, page])?;
                Ok((answer.len() == 16).then_some(answer))
            }, &mut frames)?,
            "ISO_DEP" => isodep::read(&mut DepA(session), &mut frames)?,
            _ => frames.issue("UNSUPPORTED", "NDEF"),
        }
    } else if let Some(card) = session.select_b()? {
        reader(&mut frames);
        frames.meta("technology", "NFC_B");
        frames.meta("protocol", "ISO_DEP");
        frames.meta("uid", &xixei::hex(&card.uid));
        frames.meta("sensb", &xixei::hex(&[&card.uid[..], &card.atqb].concat()));
        isodep::read(&mut DepB(session), &mut frames)?;
    } else {
        frames.issue("NO_TAG", "NDEF");
    }
    Ok(frames.finish())
}

pub fn read_card(path: &Path) -> io::Result<crate::device::Reading> {
    let port = OpenOptions::new().read(true).write(true).open(path).map_err(|error| {
        io::Error::new(error.kind(), format!("No se pudo abrir {}: {error}", path.display()))
    })?;
    // Reads return at once with whatever has arrived, so the deadline is ours.
    let status = Process::new("stty").arg("-F").arg(path).args(["115200", "raw", "-echo", "min", "0", "time", "1"]).status()?;
    if !status.success() {
        return Err(io::Error::other("No se pudo configurar el puerto serie"));
    }
    read_card_from(port)
}

pub fn read_card_from<T: Read + Write>(port: T) -> io::Result<crate::device::Reading> {
    let mut session = Session::new(port);
    if !session.ping()? {
        return Err(io::Error::other("El Proxmark no respondió al saludo. ¿Tiene firmware Iceman?"));
    }
    let firmware = session.firmware()?;
    let frames = read_frames(&mut session, &firmware);
    let released = session.release(); // never leave the field on, even after an error
    let mut capture = parse_capture(frames?.as_bytes(), 1).map_err(io::Error::other)?;
    released?;
    capture.board_revision = "Proxmark3".into();
    crate::emv::redact(&mut capture);
    Ok(crate::device::Reading { capture, interruption: None })
}

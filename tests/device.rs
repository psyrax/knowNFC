use know_nfc::device::read_card_from;
use std::io::{self, Cursor, Read, Write};

struct Transport<'a> {
    response: Cursor<&'a [u8]>,
    commands: &'a mut Vec<u8>,
}

impl Read for Transport<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.response.read(bytes)
    }
}

impl Write for Transport<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.commands.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn interrupted_capture_preserves_valid_data_and_can_retry() {
    let mut commands = Vec::new();
    let reading = read_card_from(Transport {
        response: Cursor::new(b"PONG 1 1 1.3\r\nBEGIN 2 1\nDATA 2 T2_PAGE 4 ABCD\n"),
        commands: &mut commands,
    })
    .unwrap();
    assert_eq!(commands, b"PING 1\nREAD 2\n");
    assert!(!reading.capture.complete);
    assert_eq!(reading.capture.regions[0].bytes, [0xab, 0xcd]);
    assert!(reading.interruption.is_some());
    assert_eq!(reading.capture.issues[0].code, "HOST_INTERRUPTED");

    commands.clear();
    let reading = read_card_from(Transport {
        response: Cursor::new(b"PONG 1 1 1.3\nBEGIN 2 1\nDATA 2 T2_PAGE 4 ABCD\nEND 2 complete 2\n"),
        commands: &mut commands,
    })
    .unwrap();
    assert!(reading.capture.complete);
    assert!(reading.interruption.is_none());
}

#[test]
fn no_compatible_board_does_not_send_read() {
    let mut commands = Vec::new();
    let result = read_card_from(Transport {
        response: Cursor::new(b""),
        commands: &mut commands,
    });
    assert!(result.is_err());
    assert_eq!(commands, b"PING 1\n");
}

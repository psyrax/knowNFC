use know_nfc::ndef::{decode_ndef, DisplayContent};

#[test]
fn decodes_multirecord_utf8_text_and_expanded_uri() {
    let text = b"\x91\x01\x06T\x02en\xE2\x98\x83";
    let uri = b"\x51\x01\x0cU\x04example.org";
    let records = decode_ndef(&[text.as_slice(), uri.as_slice()].concat());

    assert_eq!(records.len(), 2);
    assert_eq!(records[0].raw, text);
    assert_eq!(records[1].raw, uri);
    assert_eq!(
        records[0].content,
        DisplayContent::Text {
            language: "en".to_owned(),
            text: "☃".to_owned(),
        }
    );
    assert_eq!(records[1].content, DisplayContent::Uri("https://example.org".to_owned()));
}

#[test]
fn decodes_utf16_text() {
    let records = decode_ndef(b"\xD1\x01\x07T\x82en\xFF\xFE\x3D\x26");
    assert_eq!(
        records[0].content,
        DisplayContent::Text {
            language: "en".to_owned(),
            text: "☽".to_owned(),
        }
    );
}

#[test]
fn decodes_mime_with_long_length_and_id_field() {
    let bytes = b"\xCA\x09\x00\x00\x00\x02\x01image/pngI\x00\xFF";
    let records = decode_ndef(bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].raw, bytes);
    assert_eq!(
        records[0].content,
        DisplayContent::Mime {
            media_type: "image/png".to_owned(),
            payload: vec![0, 255],
        }
    );
}

#[test]
fn decodes_text_payload_split_across_chunks() {
    let bytes = b"\xB1\x01\x04T\x02en\xE2\x56\x00\x02\x98\x83";
    let records = decode_ndef(bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].raw, bytes);
    assert_eq!(
        records[0].content,
        DisplayContent::Text {
            language: "en".to_owned(),
            text: "☃".to_owned(),
        }
    );
}

#[test]
fn retains_unknown_record_type_and_complete_original_bytes() {
    let bytes = b"\xD4\x03\x02x:y\x00\xFF";
    let records = decode_ndef(bytes);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].tnf, 4);
    assert_eq!(records[0].record_type, b"x:y");
    assert_eq!(records[0].raw, bytes);
    assert_eq!(records[0].content, DisplayContent::Raw);
}

#[test]
fn retains_truncated_payload_and_rejects_invalid_message_flags() {
    for (bytes, record_type) in [
        (b"\xD1\x01\x04T\x02en".as_slice(), b"T"),
        (b"\xC1\x01\xFF\xFF\xFF\xFFT".as_slice(), b"T"),
        (b"\x51\x01\x02U\x04a".as_slice(), b"U"),
    ] {
        let records = decode_ndef(bytes);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].record_type, record_type);
        assert_eq!(records[0].raw, bytes);
        assert_eq!(records[0].content, DisplayContent::Raw);
    }
}

#[test]
fn retains_invalid_utf8_without_replacing_bytes() {
    for bytes in [b"\xD1\x01\x04T\x02en\xFF".as_slice(), b"\xD1\x01\x02U\x04\xFF".as_slice()] {
        let records = decode_ndef(bytes);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].raw, bytes);
        assert_eq!(records[0].content, DisplayContent::Raw);
    }
}

#[test]
fn absolute_uri_record_preserves_invalid_uris_as_raw() {
    for uri in [
        "relative",
        "9scheme:path",
        "https://example.org/%",
        "https://example.org/%4Z",
        "https://[invalid]/",
        "https://example.org/#fragment",
    ] {
        let bytes = [&[0xd3, uri.len() as u8, 0], uri.as_bytes()].concat();
        let records = decode_ndef(&bytes);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].content, DisplayContent::Raw, "accepted {uri}");
        assert_eq!(records[0].record_type, uri.as_bytes());
        assert_eq!(records[0].raw, bytes);
    }
}

#[test]
fn decodes_absolute_uri_records_with_escaped_paths_and_opaque_schemes() {
    for uri in ["https://[::1]:443/a%20b?name=a%40b", "urn:example:item"] {
        let bytes = [&[0xd3, uri.len() as u8, 0], uri.as_bytes()].concat();
        let records = decode_ndef(&bytes);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].content, DisplayContent::Uri(uri.to_owned()));
        assert_eq!(records[0].raw, bytes);
    }
}

use know_nfc::backup::{load_capture, save_capture, BackupError};
use know_nfc::model::{Capture, Meta, ReadIssue, Region};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn create() -> Self {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("know-nfc-test-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                // Saved paths are canonical; on macOS the temporary directory is behind a symlink.
                Ok(()) => return Self(fs::canonicalize(&path).unwrap()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not create test directory: {error}"),
            }
        }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn same_uid_saves_create_distinct_files_with_safe_names() {
    let directory = TestDirectory::create();
    let mut capture = Capture {
        meta: vec![Meta { key: "uid".into(), value: "04A1/../Ｂ00".into() }],
        ..Capture::default()
    };
    let first = save_capture(&capture, &directory.0).unwrap();
    let first_bytes = fs::read(&first).unwrap();
    capture.complete = true;
    let second = save_capture(&capture, &directory.0).unwrap();

    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(directory.0.as_path()));
    assert_eq!(second.parent(), Some(directory.0.as_path()));
    assert!(first.file_name().unwrap().to_str().unwrap().contains("04A1"));
    assert_eq!(first.extension().unwrap(), "json");
    assert_eq!(fs::read(&first).unwrap(), first_bytes);
    assert!(load_capture(&second).unwrap().complete);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 2);
}

#[test]
fn backup_contains_hex_bytes_and_interpreted_ndef_across_regions() {
    let directory = TestDirectory::create();
    let capture = Capture {
        version: 1,
        board_revision: "1.3".into(),
        regions: vec![
            Region { kind: "NDEF".into(), offset: 4, bytes: b"\x04a".to_vec() },
            Region { kind: "NDEF".into(), offset: 0, bytes: b"\xD1\x01\x02U".to_vec() },
            Region { kind: "T2_PAGE".into(), offset: 0, bytes: vec![0, 255, 170, 0] },
        ],
        ..Capture::default()
    };
    let path = save_capture(&capture, &directory.0).unwrap();
    let json = fs::read_to_string(&path).unwrap();

    assert!(json.contains("\"00FFAA00\""));
    assert!(json.contains("\"https://a\""));
    assert_eq!(load_capture(&path).unwrap(), capture);
}

#[test]
fn partial_capture_keeps_protected_status_and_wire_events() {
    let directory = TestDirectory::create();
    let capture = Capture {
        version: 1,
        board_revision: "1.3".into(),
        meta: vec![Meta { key: "uid".into(), value: "000A".into() }],
        issues: vec![ReadIssue { code: "DENIED".into(), kind: "T4_FILE".into() }],
        raw_events: vec!["BEGIN 7 1\r".into(), "ERROR 7 DENIED T4_FILE\r".into()],
        ..Capture::default()
    };
    let path = save_capture(&capture, &directory.0).unwrap();

    assert_eq!(load_capture(&path).unwrap(), capture);
    assert!(!load_capture(&path).unwrap().complete);
}

#[test]
fn rejects_unsupported_schema_before_reading_capture_fields() {
    let directory = TestDirectory::create();
    let path = directory.0.join("future.json");
    fs::write(&path, r#"{"schema_version":99,"new_data":true}"#).unwrap();

    assert!(matches!(load_capture(&path), Err(BackupError::UnsupportedSchema(99))));
}

#[cfg(target_os = "linux")]
#[test]
fn backup_is_accessible_only_to_owner() {
    use std::os::unix::fs::PermissionsExt;

    let directory = TestDirectory::create();
    let path = save_capture(&Capture::default(), &directory.0).unwrap();
    assert_eq!(fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn json_round_trip_preserves_unicode_and_control_chars() {
    let directory = TestDirectory::create();
    let capture = Capture {
        board_revision: "1.3 \"😀\" \\ \0 \n \t \u{1f}".into(),
        raw_events: vec!["END 7 partial 0\r".into()],
        ..Capture::default()
    };
    let path = save_capture(&capture, &directory.0).unwrap();
    let json = fs::read_to_string(&path).unwrap();

    assert!(json.contains(r#"\"😀\" \\ \u0000 \n \t \u001F"#));
    fs::write(&path, json.replace('😀', r"\uD83D\uDE00")).unwrap();
    assert_eq!(load_capture(&path).unwrap(), capture);
}

#[test]
fn rejects_malformed_json_and_region_hex() {
    let directory = TestDirectory::create();
    let path = directory.0.join("broken.json");
    for value in [
        r#"{"schema_version":1,"schema_version":99}"#,
        r#"{"schema_version":1,"timestamp_unix_ms":0,"capture":{"version":1,"board_revision":"1.3","meta":[],"regions":[{"kind":"NDEF","offset":0,"bytes":"0Z"}],"issues":[],"complete":false,"raw_events":[]},"interpreted_ndef":[]}"#,
        r#"{"schema_version":1,"timestamp_unix_ms":0,"capture": {"board_revision": "\uDE00"}}"#,
        r#"{"schema_version":1,}"#,
    ] {
        fs::write(&path, value).unwrap();
        assert!(matches!(load_capture(&path), Err(BackupError::InvalidFormat(_))));
    }
}

#[test]
fn rejects_backup_in_repository() {
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let result = save_capture(&Capture::default(), &checkout.join("assets"));
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
}

#[cfg(target_os = "linux")]
#[test]
fn oversized_backup_stops_before_exceeding_file_limit() {
    use std::process::Command;

    const CHILD: &str = "KNOW_NFC_BACKUP_FILE_LIMIT_TEST";
    const TEST_NAME: &str = "oversized_backup_stops_before_exceeding_file_limit";
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new("bash")
            .args(["-c", r#"ulimit -f 16384 || exit; trap '' XFSZ; exec "$@""#, "bash"])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "test subprocess failed\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }

    let directory = TestDirectory::create();
    let capture = Capture {
        regions: vec![Region {
            kind: "T5_BLOCK".into(),
            offset: 0,
            bytes: vec![0xa5; 9 * 1024 * 1024],
        }],
        ..Capture::default()
    };
    let error = save_capture(&capture, &directory.0).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
}

#[test]
fn rejects_invalid_interpreted_records_in_an_otherwise_valid_backup() {
    let directory = TestDirectory::create();
    let capture = Capture::default();
    let path = save_capture(&capture, &directory.0).unwrap();
    assert_eq!(load_capture(&path).unwrap(), capture);
    let json = fs::read_to_string(&path).unwrap();
    let key = json.find(r#""interpreted_ndef""#).unwrap();
    let start = key + json[key..].find('[').unwrap();
    let end = start + json[start..].find(']').unwrap();
    assert!(json[start + 1..end].trim().is_empty());

    for record in [
        r#"false"#,
        r#"{"tnf":false,"record_type":"54","raw":"D10000","content":{"kind":"raw"}}"#,
        r#"{"tnf":8,"record_type":"54","raw":"D10000","content":{"kind":"raw"}}"#,
        r#"{"tnf":1,"record_type":"Z4","raw":"D10000","content":{"kind":"raw"}}"#,
        r#"{"tnf":1,"record_type":"54","raw":"D","content":{"kind":"raw"}}"#,
        r#"{"tnf":1,"record_type":"54","content":{"kind":"raw"}}"#,
        r#"{"tnf":1,"record_type":"54","raw":"D10000","content":{"kind":"unknown"}}"#,
        r#"{"tnf":1,"record_type":"54","raw":"D10000","content":{"kind":"text","language":"en"}}"#,
        r#"{"tnf":1,"record_type":"55","raw":"D10000","content":{"kind":"uri","uri":false}}"#,
        r#"{"tnf":2,"record_type":"00","raw":"D20000","content":{"kind":"mime","media_type":"application/json","payload":"XX"}}"#,
    ] {
        fs::write(&path, format!("{}{record}{}", &json[..start + 1], &json[end..])).unwrap();
        assert!(
            matches!(load_capture(&path), Err(BackupError::InvalidFormat(_))),
            "accepted malformed interpreted record {record}",
        );
    }
}

#[test]
fn felica_dump_from_nfcprobe_opens_as_a_capture() {
    let directory = TestDirectory::create();
    let path = directory.0.join("dump.json");
    let block = "160100022766E42CE427FC0100006200";
    fs::write(&path, format!(r#"{{"schema": 1, "idm": "0123456789abcdef", "ic_name": null, "incomplete": false,
        "systems": [{{"code": "0003", "nodes": [
            {{"kind": "area", "code": "0000", "end": "FFFE"}},
            {{"kind": "service", "code": "090F", "blocks": ["{block}", "{block}"]}}]}},
          {{"code": "FE00", "nodes": []}}]}}"#)).unwrap();
    let capture = load_capture(&path).unwrap();
    let meta = |key: &str| capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str());
    assert_eq!((meta("technology"), meta("uid"), meta("felica_systems")), (Some("NFC_F"), Some("0123456789ABCDEF"), Some("0003 FE00")));
    assert!(capture.complete);
    assert_eq!(capture.regions.iter().map(|region| (region.kind.as_str(), region.offset)).collect::<Vec<_>>(),
        [("FELICA_0003_090F", 0), ("FELICA_0003_090F", 1)]);
    assert_eq!(know_nfc::suica::report(&capture).unwrap().history.len(), 2);
}

#[test]
fn felica_dump_with_a_malformed_block_is_rejected() {
    let directory = TestDirectory::create();
    let path = directory.0.join("dump.json");
    fs::write(&path, r#"{"schema": 1, "systems": [{"code": "0003", "nodes": [{"kind": "service", "code": "090F", "blocks": ["1601"]}]}]}"#).unwrap();
    assert!(matches!(load_capture(&path), Err(BackupError::InvalidFormat(_))));
}

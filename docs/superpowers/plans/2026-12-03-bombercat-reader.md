# BomberCat Reader Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver a Linux desktop app in Rust and BomberCat v1.3 firmware that read and back up NFC data accessible without keys.

**Architecture:** The RP2040 reads through PN7150 and streams a versioned USB serial capture. Rust validates the stream into a lossless capture model, interprets known NDEF records, saves a local JSON backup, and renders the result in a responsive native window modeled on Pulso.

**Tech Stack:** Rust 2021, `eframe`/`egui`, `serialport`, `directories`; std-only versioned JSON capture handling because crates.io is unavailable in this execution environment; Arduino sketch for `electroniccats:mbed_rp2040:bombercat` using Electronic Cats PN7150.

**Spec:** `docs/superpowers/specs/2026-12-03-bombercat-reader-design.md` and `docs/features/README.md`.

## Global Constraints

- Target Linux and BomberCat v1.3; retain the C++ firmware because the RP2040 vendor SDK and PN7150 library are Arduino based.
- Read only: no keys, authentication attempts, writing, emulation or relay.
- Preserve all received bytes and mark partial captures; never call inaccessible content empty.
- Keep the Pulso layout, square corners, dark background, electric yellow, cyan and magenta; readable labels take priority over decoration.
- Save backups outside the repository with unique names and user-only permissions on Linux.
- Current workspace lacks functional Git metadata, `cargo`, `arduino-cli`, and visible USB device nodes. Do not claim local compile or hardware success without actual output; record blocked checks.

## Review Focus

1. A noisy serial stream with junk or truncated frames must fail safely and retain valid received regions (Task 1 test).
2. A card removed halfway through reading must yield a partial capture and a usable backup (Tasks 1 and 2 tests).
3. Malformed or unknown NDEF records must remain inspectable as raw bytes (Task 2 test).
4. A duplicate filename must not overwrite a previous backup (Task 2 test).
5. A disconnected board must leave the GUI responsive and permit retry (Task 4 test/manual check).

## File map

- `Cargo.toml`, `src/lib.rs`: crate setup and public module exports.
- `src/protocol.rs`, `src/model.rs`, `src/device.rs`: wire parser, capture types and serial worker.
- `src/ndef.rs`, `src/backup.rs`: human-readable NDEF values and durable JSON backup.
- `src/main.rs`, `src/ui.rs`: desktop entry point and Pulso interface.
- `firmware/know_nfc/know_nfc.ino`: v1.3 PN7150 reader and USB protocol.
- `tests/protocol.rs`, `tests/backup.rs`, `tests/ndef.rs`: host fixtures and edge cases.
- `README.md`, `.gitignore`: setup, flashing, use and backup exclusions.

## Shared wire contract, version 1

The host accepts an optional `\r` immediately before the terminating `\n` because Arduino `Serial.println` emits CRLF. The 512-byte cap includes terminators.

ASCII lines terminated by `\n`, maximum 512 bytes each. Request IDs are decimal `u32`. Host sends `PING <id>` or `READ <id>`; the board replies `PONG <id> 1 1.3`, or `BEGIN <id> 1`, zero or more `META <id> <key> <value>`, `DATA <id> <kind> <offset> <hex>`, `ERROR <id> <code> <kind>`, then `END <id> <complete|partial> <total_bytes>`. `META` keys are `technology`, `protocol`, `uid`, `atqa`, `sak`, and `ats`; byte values use uppercase hex, names use uppercase tokens. `DATA` kinds are `NDEF`, `T2_PAGE`, `T5_BLOCK`, `T4_FILE`; offset is decimal, hex is uppercase with at most 128 data bytes per line. `ERROR` codes include `NO_TAG`, `MULTIPLE_TAGS`, `REMOVED`, `DENIED`, `UNSUPPORTED`, `TIMEOUT`, `LIMIT`, `INTERNAL`. A request has one `BEGIN` and one `END`; `ERROR` does not erase earlier `DATA`. A complete capture means the firmware finished every supported public read it attempted, not that all protected data was acquired. Unknown keys and kinds remain in the raw event list for future decoders.

### Task 1: Capture model and protocol parser

**Files:** Create `Cargo.toml`, `src/lib.rs`, `src/model.rs`, `src/protocol.rs`, `tests/protocol.rs`.

**Interfaces:** Produce `Capture { version: u8, board_revision: String, meta: Vec<Meta>, regions: Vec<Region>, issues: Vec<ReadIssue>, complete: bool, raw_events: Vec<String> }`, with each `Region { kind: String, offset: u32, bytes: Vec<u8> }`. Produce `parse_capture<R: std::io::BufRead>(reader: R, id: u32) -> Result<Capture, ProtocolError>` and `encode_command(command: Command, id: u32) -> String`.

- [ ] **Step 1: Write failing parser tests.** Assert the sample `BEGIN/META/DATA/END` yields exact UID, bytes and complete state; a `REMOVED` error plus `END partial` retains bytes; malformed hex, overlong line and wrong ID return errors with the valid prefix available.
- [ ] **Step 2: Run `cargo test --test protocol`; expect missing module or failed assertions.**
- [ ] **Step 3: Implement the model, command encoder and bounded state-machine parser.** Preserve raw lines and the valid prefix in `ProtocolError`; reject out-of-order frames and invalid lengths.
- [ ] **Step 4: Run `cargo test --test protocol` and `cargo fmt --check`; expect both to pass.**

### Task 2: NDEF interpretation and backup files

**Files:** Create `src/ndef.rs`, `src/backup.rs`, `tests/ndef.rs`, `tests/backup.rs`; extend `src/lib.rs` and `src/model.rs` only if needed for the backup model. Keep the core dependency-free while crates.io is unreachable.

**Interfaces:** Consume `Capture` and `Region`. Produce `decode_ndef(bytes: &[u8]) -> Vec<DisplayRecord>` (text, URI, MIME, or raw fallback) and `save_capture(capture: &Capture, directory: &std::path::Path) -> std::io::Result<std::path::PathBuf>`; produce `load_capture(path: &Path) -> Result<Capture, BackupError>`.

- [ ] **Step 1: Write failing tests.** Assert UTF-8 text and URI decode, malformed/unknown records retain hex, partial capture round-trips through JSON, and two saves with the same UID create distinct files.
- [ ] **Step 2: Run `cargo test --test ndef --test backup`; expect failure.**
- [ ] **Step 3: Implement bounded NDEF decoding and versioned JSON with atomic rename.** Set owner-only file mode on Linux; use a safe UID filename and a collision suffix.
- [ ] **Step 4: Run `cargo test --test ndef --test backup` and `cargo fmt --check`; expect pass.**

### Task 3: BomberCat v1.3 reader firmware

**Files:** Create `firmware/know_nfc/know_nfc.ino`; add a protocol fixture under `firmware/know_nfc/fixtures/` if the host parser needs one.

**Interfaces:** Produce the exact version 1 wire contract above. Consume the vendor PN7150 API and v1.3 board pins from official `DetectTags.ino`: IRQ 11, VEN 13, I²C `0x28`.

- [ ] **Step 1: Add known-good transcript fixtures and parser assertions.** Include a Type 2 success and a protected/partial case; exact parsed bytes and status must match the fixture.
- [ ] **Step 2: Run `cargo test --test protocol`; expect both fixtures to parse.** This checks the agreed framing before writing firmware; compare real firmware output against the same fixtures after implementation.
- [ ] **Step 3: Implement `PING`, one-shot `READ`, detection metadata, supported public NDEF and Type 2/5 memory reads, and Type 4 public NDEF read.** Cap bytes and elapsed time; send `ERROR` and `END partial` for denied or unsupported regions; perform no authentication or writes.
- [ ] **Step 4: Build with `arduino-cli compile --fqbn electroniccats:mbed_rp2040:bombercat firmware/know_nfc` and run parser fixture tests.** Record any unavailable toolchain or hardware check instead of treating it as a pass.

### Task 4: Device worker and Pulso desktop window

**Files:** Create `src/device.rs`, `src/ui.rs`, `src/main.rs`; extend `Cargo.toml` and `src/lib.rs`.

**Interfaces:** Produce `read_card(port_name: &str) -> Result<Capture, DeviceError>` in a worker and UI messages `Connected`, `Reading`, `Captured(Capture)`, `Failed(DeviceError)`. Consume `decode_ndef`, `save_capture`, and `load_capture`.

- [ ] **Step 1: Write failing device tests with a fake serial stream.** Add a testable `read_card_from<T: Read + Write>(transport: T) -> Result<Capture, DeviceError>`; assert no-device and mid-read disconnect states are recoverable and a second request can start. Use a mock capture to verify displayed identity, interpreted records, raw table and partial status.
- [ ] **Step 2: Run `cargo test`; expect failure.**
- [ ] **Step 3: Implement serial discovery, background read, and the Pulso egui screen.** Show path after save, allow backup folder selection and opening a prior backup; provide keyboard focus and copy actions.
- [ ] **Step 4: Run `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo run`; verify controls manually if a display exists.**

### Task 5: Integration documentation and final checks

**Files:** Create `README.md`, `.gitignore`; update docs only where implementation differs from these specs.

- [ ] **Step 1: Document Rust and Arduino setup, firmware flashing for v1.3, serial permissions, run commands, supported card matrix, JSON schema and known limits.**
- [ ] **Step 2: Check backup paths are ignored and no card data is present in tracked samples.**
- [ ] **Step 3: Run all available test, format, lint and firmware compile commands; record exact outcomes and perform a real-card read only when the board is accessible.**

## Execution order

Complete Task 1 first. Tasks 2 and 3 can proceed independently after the contract is fixed. Task 4 can start with simulated captures and integrate both later. Task 5 closes the project. The workspace currently has empty `.git` metadata, so commits are deferred until a real repository is available.

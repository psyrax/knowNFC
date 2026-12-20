# Repository Guidelines

## Project Structure & Module Organization

- `src/`: Rust crate `know-nfc`. The library (`lib.rs`) holds the serial protocol (`protocol.rs`, `device.rs`), NDEF decoding (`ndef.rs`), JSON backups (`backup.rs`, `backup/json.rs`), the XIXEI X7 HID reader and writer (`xixei.rs`), the Proxmark3 reader (`proxmark.rs`) and the ISO-DEP reads any reader can run (`isodep.rs`), the CDMX transport card report (`movilidad.rs`), the payment card report (`emv.rs`), the field-by-field explanation of each part of a card (`explain.rs`) and presentation wording and table layouts (`view.rs`). The binary (`main.rs`) is the CLI entry point and opens the GTK4 window defined in `ui.rs` and styled by `pulso.css`.
- `tests/`: integration tests, one file per library module.
- `firmware/know_nfc/`: Arduino sketch for the BomberCat v1.3, with wire fixtures in `fixtures/`.
- `scripts/`: setup, launch and USB diagnostics. `docs/features/`: one page per feature. `assets/mockups/`: visual references.

Keep logic that can be tested without a display out of `ui.rs`. User-facing text is in Spanish.

## Build, Test, and Development Commands

Run from the repository root. `bash scripts/setup-linux.sh` installs the toolchain and GTK4 on Arch.

- `cargo test`: full test suite; no hardware or display needed.
- `cargo build --release`, then `./scripts/abrir.sh [respaldo.json]`: build and open the window, optionally on a saved backup.
- `./scripts/abrir.sh --debug [puerto]`: read one card and print the frames, without saving.
- `arduino-cli compile --fqbn electroniccats:mbed_rp2040:bombercat --output-dir build/firmware firmware/know_nfc`: build the firmware.

Tests never touch hardware. Writing to a physical card (`--escribir`, **Escribir en otra tarjeta…**) is irreversible: leave it to the user.

Before opening a pull request, run `cargo test` and report the result. For UI changes, open a backup and include a screenshot.

## Coding Style & Naming Conventions

Rust 2021 with default `rustfmt` conventions. Use descriptive names; keep file and directory naming consistent within each module. Avoid unrelated formatting changes in feature or fix commits.

## Testing Guidelines

Tests use the standard Rust harness. Add focused tests for new behavior and bug fixes, named after the behavior under test, with small deterministic fixtures. Presentation changes belong in `view.rs` or `movilidad.rs` with a test, not only in the window code.

## Commit & Pull Request Guidelines

There is no Git history available here from which to infer a commit message convention. Use short, imperative subjects (for example, `Add NFC tag parser`) and explain non-obvious decisions in the body. Pull requests should describe the change, explain how it was verified, and link any relevant issue. Include screenshots or sample output for user-visible changes, and call out configuration or migration steps when applicable.

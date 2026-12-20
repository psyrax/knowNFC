#!/usr/bin/env bash
set -euo pipefail

# Installs build tools for knowNFC on the current Arch/EndeavourOS machine.
# It never flashes the board.

BOARD_INDEX='https://raw.githubusercontent.com/ElectronicCats/Arduino_Boards_Index/master/package_electroniccats_index.json'
CORE='electroniccats:mbed_rp2040@2.0.0'
PN7150_LIB='Electronic Cats PN7150@3.1.1'
LOCAL_RUST_BIN="$HOME/.cargo/bin"

if [[ -x "$LOCAL_RUST_BIN/cargo" && -x "$LOCAL_RUST_BIN/rustc" ]]; then
  export PATH="$LOCAL_RUST_BIN:$PATH"
fi

if ! command -v curl >/dev/null 2>&1; then
  echo 'Falta curl. Instálalo con el gestor de paquetes y vuelve a ejecutar este script.' >&2
  exit 1
fi

if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists gtk4; then
  if command -v pacman >/dev/null 2>&1; then
    sudo pacman -S --needed base-devel gtk4
  else
    echo 'Instala GTK4, sus cabeceras y pkg-config con tu gestor de paquetes.' >&2
    exit 1
  fi
fi

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
  echo 'Instalando Rust (perfil mínimo) en la cuenta actual...'
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
fi

if command -v rustup >/dev/null 2>&1; then
  rustup component add rustfmt clippy
fi

if ! command -v arduino-cli >/dev/null 2>&1; then
  if command -v pacman >/dev/null 2>&1; then
    echo 'Instalando Arduino CLI con pacman...'
    sudo pacman -S --needed arduino-cli
  else
    echo 'Falta arduino-cli. Instálalo desde https://arduino.github.io/arduino-cli/ y vuelve a ejecutar este script.' >&2
    exit 1
  fi
fi

echo 'Configurando el índice de placas de Electronic Cats...'
if ! arduino-cli config dump 2>/dev/null | grep -Fq "$BOARD_INDEX"; then
  arduino-cli config add board_manager.additional_urls "$BOARD_INDEX"
fi
arduino-cli core update-index
arduino-cli core install "$CORE"
arduino-cli lib update-index
arduino-cli lib install "$PN7150_LIB"

echo 'Herramientas instaladas:'
cargo --version
rustc --version
arduino-cli version
arduino-cli core list
arduino-cli lib list

if [[ -f Cargo.toml ]]; then
  echo 'Descargando dependencias Rust del proyecto...'
  cargo fetch
fi

echo 'Configuración lista. El firmware aún no se ha cargado en BomberCat.'

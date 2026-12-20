#!/usr/bin/env bash
shopt -s nullglob
ports=(/dev/serial/by-id/* /dev/ttyACM* /dev/ttyUSB*)
if (( ${#ports[@]} == 0 )); then
  echo 'Linux no expone ningún puerto serie USB.'
else
  for port in "${ports[@]}"; do
    if [[ -r "$port" && -w "$port" ]]; then
      printf '%s · accesible\n' "$port"
    else
      printf '%s · sin permiso de lectura o escritura\n' "$port"
    fi
  done
fi
if command -v lsusb >/dev/null; then
  if usb=$(lsusb); then
    if [[ "$usb" == *2e8a:0003* ]]; then
      echo 'RP2040 en modo BOOTSEL. Carga know_nfc.uf2 en RPI-RP2 y espera a que reinicie.'
    fi
    printf '%s\n' "$usb"
  fi
fi

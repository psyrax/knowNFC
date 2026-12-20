#!/usr/bin/env bash
# Da acceso al lector XIXEI Smart Reader (USB 2518:6022) al usuario de la sesión.
# Uso: sudo bash scripts/permisos-xixei.sh
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
  echo "Ejecuta con sudo: sudo bash $0" >&2
  exit 1
fi

rule=/etc/udev/rules.d/70-knownfc-xixei.rules
cat > "$rule" <<'RULE'
# knowNFC: lector XIXEI Smart Reader. Acceso para quien tiene la sesión de escritorio.
KERNEL=="hidraw*", SUBSYSTEM=="hidraw", ATTRS{idVendor}=="2518", ATTRS{idProduct}=="6022", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="2518", ATTR{idProduct}=="6022", TAG+="uaccess"
RULE

udevadm control --reload
udevadm trigger --action=add --subsystem-match=hidraw --subsystem-match=usb
udevadm settle

echo "Regla instalada en $rule"
found=0
for node in /sys/class/hidraw/hidraw*; do
  if grep -q "HID_ID=0003:00002518:00006022" "$node/device/uevent" 2>/dev/null; then
    ls -l "/dev/$(basename "$node")"
    getfacl -p "/dev/$(basename "$node")" 2>/dev/null | grep '^user:' || true
    found=1
  fi
done
if [[ $found -eq 0 ]]; then
  echo "El lector no está conectado ahora; el permiso se aplicará al enchufarlo."
fi

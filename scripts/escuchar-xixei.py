#!/usr/bin/env python3
"""Muestra los paquetes que envía el lector XIXEI Smart Reader (USB 2518:6022).

Solo escucha: no envía nada al lector. Termina con Ctrl+C o tras los segundos indicados.
Uso: python3 scripts/escuchar-xixei.py [segundos]
"""
import glob, os, select, sys, time

def find():
    for node in glob.glob("/sys/class/hidraw/hidraw*"):
        try:
            if "HID_ID=0003:00002518:00006022" in open(node + "/device/uevent").read():
                return "/dev/" + os.path.basename(node)
        except OSError:
            pass

path = find()
if not path:
    sys.exit("No encuentro el lector XIXEI. Conéctalo por USB.")
try:
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
except PermissionError:
    sys.exit(f"Sin permiso sobre {path}. Ejecuta: sudo bash scripts/permisos-xixei.sh")

limit = float(sys.argv[1]) if len(sys.argv) > 1 else None
start = time.monotonic()
print(f"Escuchando {path}. Acerca una tarjeta al lector.", flush=True)
try:
    while limit is None or time.monotonic() - start < limit:
        if select.select([fd], [], [], 0.5)[0]:
            data = os.read(fd, 64)
            text = "".join(chr(b) if 32 <= b < 127 else "." for b in data)
            print(f"{time.monotonic() - start:8.3f}  {data.hex(' ')}  {text}", flush=True)
except KeyboardInterrupt:
    pass

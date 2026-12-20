#!/usr/bin/env python3
"""Consulta de solo lectura al lector XIXEI X7 (USB 2518:6022).

Pide la identificación del lector, la versión de su chip NFC y, si hay una
tarjeta ISO 14443-A sobre él, su ATQA, SAK y UID. No escribe en la tarjeta.
Uso: python3 scripts/xixei-probar.py
"""
import glob, os, select, sys

def find():
    for node in glob.glob("/sys/class/hidraw/hidraw*"):
        try:
            if "HID_ID=0003:00002518:00006022" in open(node + "/device/uevent").read():
                return "/dev/" + os.path.basename(node)
        except OSError:
            pass

def frame(seq, payload):
    """Paquete de 64 bytes: 01, largo, contador, datos, suma negada, FE."""
    body = bytes([0x01, len(payload) + 6, seq & 0xFF, seq >> 8]) + payload
    packet = body + bytes([~sum(body) & 0xFF, 0xFE])
    return packet.ljust(64, b"\0")

class Reader:
    def __init__(self, path):
        self.fd = os.open(path, os.O_RDWR)
        self.seq = 0
        while select.select([self.fd], [], [], 0.05)[0]:  # descarta restos
            os.read(self.fd, 64)

    def ask(self, payload, timeout=2.0):
        os.write(self.fd, b"\0" + frame(self.seq, payload))  # 00 = sin ID de informe
        self.seq = (self.seq + 2) & 0xFFFF
        if not select.select([self.fd], [], [], timeout)[0]:
            return None
        return os.read(self.fd, 64)

    def data(self, payload):
        """Los datos de la respuesta, sin cabecera ni cierre."""
        answer = self.ask(payload)
        if answer is None or answer[1] < 6:
            return answer, None
        return answer, answer[4:answer[1] - 2]

    def pn532(self, command):
        """Envía una orden al chip PN532 con el sobre FF 00 00 00 Lc D4."""
        return self.data(bytes([0xFF, 0, 0, 0, len(command) + 1, 0xD4]) + command)

def show(title, answer, data):
    if answer is None:
        print(f"{title}: sin respuesta")
        return
    text = "".join(chr(b) if 32 <= b < 127 else "." for b in (data or b""))
    print(f"{title}:\n  paquete  {answer[:max(answer[1], 8)].hex(' ')}\n  datos    {(data or b'').hex(' ')}  {text}")

if __name__ == "__main__":
    if sys.argv[1:] == ["--prueba"]:
        packet = frame(0, bytes([0xFF, 0x00, 0x68]))
        assert packet[:9].hex(" ") == "01 09 00 00 ff 00 68 8e fe", packet[:9].hex(" ")
        assert len(packet) == 64 and not any(packet[9:])
        print("formato de paquete correcto")
        sys.exit(0)
    path = find()
    if not path:
        sys.exit("No encuentro el lector XIXEI en modo lector. Conéctalo o sácalo del modo disco.")
    try:
        reader = Reader(path)
    except PermissionError:
        sys.exit(f"Sin permiso sobre {path}. Ejecuta: sudo bash scripts/permisos-xixei.sh")
    show("Identificación 1 (FF 00 68)", *reader.data(bytes([0xFF, 0x00, 0x68])))
    show("Identificación 2 (FF 00 69)", *reader.data(bytes([0xFF, 0x00, 0x69])))
    show("Versión del PN532 (D4 02)", *reader.pn532(bytes([0x02])))
    show("Tarjeta ISO 14443-A presente (D4 4A 01 00)", *reader.pn532(bytes([0x4A, 0x01, 0x00])))

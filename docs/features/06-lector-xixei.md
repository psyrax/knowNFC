# Feature 06: lector y escritor XIXEI X7

## Objetivo

Usar el XIXEI X7 (USB `2518:6022`) como segundo lector de Pulso, con los mismos respaldos que la BomberCat, y copiar los bloques de datos de un respaldo MIFARE Classic a otra tarjeta.

## El aparato

Al conectarlo puede aparecer como disco (`X7 USB DISK`, USB `0416:b058`); su botón alterna entre disco y lector. En modo lector es un HID genérico en `/dev/hidrawN`, accesible tras ejecutar `sudo bash scripts/permisos-xixei.sh`. Dentro lleva un PN532.

## Protocolo

Cada informe HID mide 64 bytes: sentido (`01` hacia el lector, `02` desde él), largo de la trama, contador en little-endian, datos, suma de los bytes anteriores invertida y cierre (`FE` hacia el lector, `FD` desde él). La respuesta lleva el contador de la orden más uno. Al escribir en hidraw se antepone un byte `00` de número de informe.

Los datos son pseudo-APDU al estilo ACR122U. `FF 00 68` devuelve el modelo y `FF 00 69` el número de serie. `FF 00 00 00 Lc D4 …` envía una orden al PN532 y la respuesta llega como `D5 … 90 00`; sin tarjeta, la respuesta termina en `63 00`. El formato se obtuvo del programa del fabricante (`nfcPro`) y se confirmó contra el lector. Ese programa tiene más órdenes propias que no se usan aquí.

## Lectura

`src/xixei.rs` convierte la lectura en las mismas tramas `BEGIN/META/DATA/ERROR/END` de la BomberCat, así que el respaldo y la pantalla no distinguen el lector salvo por los metadatos `reader` y `reader_serial`.

- MIFARE Classic: cada sector se abre con claves publicadas (fábrica, MAD, NDEF, ceros). Los bloques van como `MFC_BLOCK`, la clave que abrió cada sector como `MFC_KEY_A` o `MFC_KEY_B`, y un sector que no abre como `ERROR DENIED MFC_SECTOR_nn`.
- Tipo 2: páginas `T2_PAGE` y el mensaje `NDEF` si lo hay.
- Otras tarjetas ISO 14443-A: solo identidad.

## Escritura

**Escribir en otra tarjeta…** y `know-nfc --escribir respaldo.json [lector]` copian a la tarjeta que está sobre el X7 los bloques de datos del respaldo. Nunca escriben el bloque 0 ni los bloques de claves, piden confirmación mostrando el UID de destino, se niegan si la tarjeta cambió tras confirmar, y leen cada bloque de vuelta. El resultado dice cuántos bloques se escribieron, cuántos ya eran iguales y cuáles no se pudieron escribir.

## Diagnóstico

`python3 scripts/xixei-probar.py` hace consultas de solo lectura (modelo, serie, versión del PN532 y tarjeta presente). `python3 scripts/escuchar-xixei.py` solo escucha lo que el lector envía.

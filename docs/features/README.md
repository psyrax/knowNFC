# Especificaciones de funcionalidades

La [visión general](../superpowers/specs/2026-12-03-bombercat-reader-design.md) fija el alcance y el estilo aprobado para BomberCat v1.3 en Linux.

1. [Protocolo USB](02-protocolo-usb.md): contrato compartido que deben respetar firmware y cliente.
2. [Firmware BomberCat](01-firmware-bombercat.md): detección y lecturas públicas por tecnología.
3. [Contenido y respaldos](03-contenido-y-respaldos.md): decodificación, presentación de datos y JSON versionado.
4. [Interfaz Rust](04-interfaz-rust.md): ventana Pulso, control de lectura y navegación de capturas.
5. [Movilidad Integrada](05-movilidad-integrada.md): informe de la tarjeta de transporte de la CDMX.
6. [Lector XIXEI X7](06-lector-xixei.md): segundo lector por USB HID, lectura de MIFARE Classic y escritura de bloques de datos.
7. [Tarjetas de pago](07-tarjetas-de-pago.md): lectura EMV sin transacción, con el número recortado.
8. [Proxmark3](08-proxmark3.md): tercer lector, por su puerto serie y sin el cliente `pm3`.
9. [Suica y mapa de viajes](09-suica.md): saldo, historial y mapa de las tarjetas de transporte japonesas.

El protocolo debe quedar fijado primero. Después, firmware y modelo de datos pueden implementarse en paralelo; la interfaz puede avanzar con capturas simuladas y conectarse al cliente USB al final. La validación física se realiza con la BomberCat v1.3 cuando el entorno permita abrir su puerto serie.

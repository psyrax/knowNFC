# Lector Proxmark3

## Qué es

Un Proxmark3 con firmware Iceman aparece como puerto serie (`/dev/ttyACM*`, USB `9ac4:4b8f`). Pulso habla con él directamente, sin el cliente `pm3`: se elige en el selector de lector como «Proxmark3 en ttyACM0» y **Leer y respaldar** funciona igual que con los demás.

El usuario necesita permiso sobre el puerto serie (grupo `uucp` en Arch, `dialout` en Debian y derivados).

## Qué lee

| Tarjeta | Lectura |
|---|---|
| MIFARE Classic | Sectores que abren con las claves públicas conocidas, como en el XIXEI X7 |
| NFC Forum Tipo 2 | Páginas y mensaje NDEF |
| ISO-DEP sobre ISO 14443-A o -B | NDEF Tipo 4, Movilidad Integrada y tarjetas de pago, con las mismas regiones que entrega la BomberCat |

Primero busca una tarjeta ISO 14443-A y, si no hay, una ISO 14443-B. Todavía no lee 125 kHz, ISO 15693 ni FeliCa, aunque el Proxmark sí puede. No escribe tarjetas ni recupera claves: solo usa órdenes de lector.

## Cómo habla

Cada orden es `PM3a`, el tamaño con el bit alto encendido, el número de orden y los datos, cerrada con `a3`. La respuesta llega como `PM3b`, tamaño, estado con signo, un byte de motivo, la orden que contesta y los datos, cerrada con `b3`. Las líneas de registro que el aparato intercala se ignoran.

| Orden | Uso |
|---|---|
| `0109`, `0107` | Saludo y versión del firmware |
| `0385` | Lector ISO 14443-A: seleccionar, tramas sueltas y APDU |
| `0305` | ISO 14443-B: seleccionar y APDU |
| `0620` | Abrir y leer un bloque MIFARE Classic con una clave |
| `0430` | Apagar el campo; se envía siempre al terminar |

El formato se tomó del código fuente del firmware y se comprobó contra un Proxmark3 con Iceman v4.23346, que usa la forma nueva de la orden `0385` (antes iba con tres argumentos de 64 bits). Un firmware anterior a ese cambio rechaza la lectura con un error.

`src/proxmark.rs` contiene el protocolo y `src/isodep.rs` las lecturas ISO-DEP, que no dependen del lector. `tests/proxmark.rs` las prueba contra un Proxmark emulado.

## Estado de la verificación

Con el aparato real se comprobó el saludo, la versión y la respuesta «sin tarjeta». Las lecturas de tarjetas están probadas solo contra el emulador.

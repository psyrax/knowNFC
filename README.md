# knowNFC

Lector NFC de escritorio para Linux y BomberCat v1.3. Pulsa **Leer y respaldar** para consultar la identidad, los registros NDEF interpretados y los bytes disponibles. La aplicación guarda un JSON local e indica si la captura quedó parcial.

Para abrir la aplicación desde el repositorio, ejecuta `./scripts/abrir.sh`. Si el binario falta, el script lo compila.

La ventana Pulso muestra a la izquierda los respaldos guardados, del más reciente al más antiguo; elige uno para verlo. **Cambiar carpeta…** elige dónde se guardan y **Abrir archivo…** (Ctrl+O) abre un respaldo de otro lugar. También puedes abrir uno directamente con `./scripts/abrir.sh ruta/al/respaldo.json`. **Leer y respaldar** (Ctrl+R) se activa cuando hay un lector conectado; la aplicación lo detecta sola al enchufarlo.

Para esperar la siguiente tarjeta desde la terminal, ejecuta `./scripts/leer-tarjeta.sh`. Detecta el puerto si hay un solo candidato, lee una tarjeta, muestra el resultado y guarda el JSON en la carpeta de respaldos de Pulso. Puedes indicar el puerto con `./scripts/leer-tarjeta.sh /dev/ttyACM0` y cancelar la espera con Ctrl+C.

Para diagnosticar una lectura sin abrir la ventana, ejecuta `./scripts/abrir.sh --debug /dev/ttyACM0`. Muestra las tramas de respuesta y el resumen de la captura en la terminal. El modo de diagnóstico no guarda un respaldo. Si una tarjeta no se identifica, `./scripts/abrir.sh --traza` muestra además cada paquete que intercambia la BomberCat con su chip NFC.

Si Pulso no encuentra un puerto, ejecuta `bash scripts/diagnostico-usb.sh` en tu terminal de escritorio. En modo BOOTSEL la placa aparece como unidad `RPI-RP2`; copia ahí `build/firmware/know_nfc.uf2` y espera a que reinicie. Pulso detecta el puerto por sí solo en un par de segundos. Si Linux muestra un puerto sin permisos, comprueba el grupo propietario con `ls -l /dev/ttyACM0` (ajusta el nombre al puerto real).

## Lector Proxmark3

Un Proxmark3 con firmware Iceman se usa tal cual, sin instalar su cliente: conéctalo y elígelo en la barra superior. Lee MIFARE Classic, etiquetas Tipo 2 y tarjetas ISO-DEP (NDEF, Movilidad Integrada y de pago). Detalles en [docs/features/08-proxmark3.md](docs/features/08-proxmark3.md).

## Suica y otras tarjetas de transporte de Japón

Pulso abre los volcados FeliCa que produce `nfcprobe` (**Abrir archivo…**) y muestra el saldo, las últimas operaciones y un mapa de los viajes, con un botón por día. Para ver nombres de estación y el mapa, instala una vez la tabla de estaciones con `python3 scripts/estaciones.py ruta/a/felica_stations.db3`. Detalles en [docs/features/09-suica.md](docs/features/09-suica.md).

## Lector y escritor XIXEI X7

Pulso también lee con un XIXEI X7. Da acceso a tu usuario una sola vez con `sudo bash scripts/permisos-xixei.sh`. Si al conectarlo aparece como el disco `X7 USB DISK`, aprieta su botón para pasarlo a modo lector. Con dos lectores conectados, elige cuál usar en la barra superior.

Con el X7, una MIFARE Classic se lee sector por sector usando claves publicadas (fábrica, MAD, NDEF). Los sectores con claves propias quedan marcados como cerrados.

Para copiar un respaldo MIFARE Classic a otra tarjeta, ábrelo, coloca la tarjeta de destino sobre el X7 y pulsa **Escribir en otra tarjeta…**, o ejecuta `./scripts/abrir.sh --escribir respaldo.json`. Se copian solo los bloques de datos: el bloque 0 y los bloques de claves no se tocan. Pulso muestra el UID de destino y pide confirmación antes de escribir; la escritura no se puede deshacer.

`python3 scripts/xixei-probar.py` comprueba el lector sin escribir nada. El protocolo está descrito en `docs/features/06-lector-xixei.md`.

## Preparación

En EndeavourOS o Arch, instala las herramientas de compilación con `bash scripts/setup-linux.sh`. El firmware usa el core Electronic Cats Mbed OS RP2040 2.0.0 y la biblioteca PN7150 3.1.1.
La aplicación usa GTK4 mediante el crate `gtk4` (la primera compilación descarga sus dependencias) y `stty` para configurar el puerto serie.
Si la terminal no encuentra Cargo después de instalar Rust, ejecuta `source "$HOME/.cargo/env"` o abre otra terminal.

```bash
arduino-cli compile --fqbn electroniccats:mbed_rp2040:bombercat --output-dir build/firmware firmware/know_nfc
cargo test
cargo run --release
```

Para cargar el firmware, selecciona **Electronic Cats BomberCat** y el puerto de tu placa en Arduino IDE, abre `firmware/know_nfc/know_nfc.ino` y pulsa **Subir**. Comprueba que tu usuario tiene permiso de lectura y escritura sobre el puerto serie. Si hay más de un puerto candidato, elígelo en la barra superior de Pulso antes de acercar una tarjeta.

## Alcance de la captura

| Tarjeta | Datos que intenta leer |
| --- | --- |
| NFC Forum Tipo 2 | Identidad, páginas públicas y NDEF |
| Movilidad Integrada CDMX (Calypso) | Aplicación, directorio y registros públicos. En el monedero compatible se muestran las recargas y los cargos disponibles con su saldo posterior |
| Tarjeta de pago sin contacto (EMV) | Red, producto, vencimiento, país emisor y contadores, sin iniciar una transacción. El número se guarda recortado a sus primeros seis y últimos cuatro dígitos |
| NFC Forum Tipo 4 | Identidad y archivo NDEF público |
| ISO 15693 / Tipo 5 | Identidad, bloques públicos y NDEF |
| NFC Forum Tipos 1 y 3 | Identidad y NDEF público compatible |
| Suica, PASMO, ICOCA y similares (FeliCa) | Saldo, últimas operaciones y pasos por torniquete, a partir de un volcado de `nfcprobe`. Los lectores de Pulso todavía no leen estos servicios |
| Otras tecnologías detectadas | Identidad y parámetros disponibles. Las lecturas de contenido sin soporte se indican en el resultado |

La cobertura depende del protocolo y la tarjeta. El firmware usa operaciones públicas de lectura. El JSON de esquema 1 conserva metadatos, regiones en hexadecimal, registros interpretados, incidencias y tramas aceptadas. Los respaldos tienen permisos privados en Linux y requieren un destino local que admita enlaces duros.

## Licencia

knowNFC es software libre bajo la [GNU General Public License](LICENSE), versión 3 o posterior.

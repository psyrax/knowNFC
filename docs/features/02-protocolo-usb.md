# Feature 02: protocolo USB serie y cliente Rust

## Objetivo

Definir una comunicación estable entre firmware y aplicación que preserve bytes crudos y permita diagnosticar errores o desconexiones.

## Contrato

- Protocolo de texto ASCII versionado, una trama por línea: `PING <id>` y `READ <id>` desde el host; `BEGIN`, `META`, `DATA`, `ERROR` y `END` desde la placa. Cada trama lleva el mismo identificador de solicitud.
- Los datos binarios viajan en hexadecimal; cada línea tiene un máximo documentado y cada bloque incluye tipo, dirección y longitud. `END` declara si la captura fue completa o parcial y su total de bytes.
- El cliente abre un puerto elegido o detectado, verifica versión compatible con `PING`, aplica plazos de espera y rechaza tramas mal formadas, repetidas o fuera de secuencia.
- Una desconexión o lectura incompleta conserva los bloques válidos recibidos y muestra el motivo; nunca se interpreta como respaldo completo.

## Criterios de aceptación

Firmware y cliente interoperan con ejemplos de protocolo compartidos. Las pruebas automatizadas del parser cubren fragmentación de líneas, hex inválido, longitudes incorrectas, límites, desconexión y respuesta parcial. El trabajo de USB se ejecuta fuera del hilo de interfaz.

## Diagnóstico

`TRACE <id>` hace la misma lectura que `READ` y además intercala una línea `NCI <id> RX|TX <hex>` por cada paquete intercambiado con el controlador PN7150. Sirve para ver por qué una tarjeta no se identifica. El cliente la pide con `know-nfc --traza [puerto]` y muestra las líneas tal cual; esa salida no se guarda como respaldo.


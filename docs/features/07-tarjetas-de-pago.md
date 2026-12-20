# Lectura de tarjetas de pago sin contacto

## Qué se lee

En una tarjeta ISO-DEP sin NDEF ni aplicación de transporte, el firmware de la BomberCat pide el directorio de pagos (`2PAY.SYS.DDF01`), selecciona la primera aplicación que aparece y lee sus registros (archivos 1 a 10) y tres contadores opcionales: intentos de NIP restantes, transacciones iniciadas y el contador del último pago en línea.

No se envía `GET PROCESSING OPTIONS`. La tarjeta no abre una transacción, no calcula ningún criptograma y su contador de transacciones no cambia. Algunas tarjetas solo entregan el número dentro de una transacción; en ellas se muestra la red y el producto, sin número.

Las regiones se llaman `EMV_PPSE`, `EMV_FCI`, `EMV_SFI_<archivo>_R_<registro>` y `EMV_DATA_9F17`, `9F36` y `9F13`. El identificador de la aplicación llega en `META emv_aid`.

## Historial de transacciones

Algunas tarjetas guardan en el chip sus últimas transacciones. Si la ficha de la aplicación anuncia ese archivo (objeto `9F4D`), el firmware lee sus registros como `EMV_LOG_R_<n>` y pide su formato (`EMV_DATA_9F4F`). El registro 1 es el más reciente. Pulso muestra solo los campos que la tarjeta anota: fecha, hora, importe con moneda, tipo, respuesta del chip, país, comercio y contador.

La respuesta del chip no es la decisión del banco: una terminal puede cerrar el chip sin aprobación después de que el banco aceptó el pago. La mayoría de las tarjetas no guarda historial; en ellas se indica que no hay.

Probado con una Mastercard de crédito (10 registros de 44 bytes). Una Visa de crédito probada no tiene historial ni entrega el número fuera de una transacción.

## El número nunca queda completo

`emv::redact` se aplica al terminar de recibir la captura, antes de mostrarla, respaldarla o imprimirla con `--debug`. Conserva los primeros seis y los últimos cuatro dígitos del número en todos los lugares donde la tarjeta lo repite (objetos `5A`, `57`, `9F6B` y `56`) y pone en cero los datos de verificación de la banda magnética. Las tramas recibidas se reescriben con los mismos bytes. La fecha de vencimiento y el nombre que entregue la tarjeta sí se guardan.

Si al leer los objetos de un archivo algo no cuadra, el archivo entero se guarda en ceros: no se conserva nada que no se haya podido revisar hasta el último byte. También se borran los datos de verificación de pista sueltos (`9F1F`, `9F20`).

`--traza` muestra paquetes sin recortar, así que el firmware no lee datos de pago durante una traza y, por si la placa tiene un firmware anterior, la aplicación oculta las respuestas de la tarjeta desde que se pide el directorio de pagos.

## Qué se muestra

Red (por el identificador de aplicación), producto, número recortado, vencimiento, titular si la tarjeta lo entrega, país emisor y los contadores. `src/emv.rs` arma el informe; sus pruebas están en `tests/emv.rs`.

El lector XIXEI X7 todavía no lee tarjetas de pago.

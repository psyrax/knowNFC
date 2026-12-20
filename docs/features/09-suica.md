# Suica y mapa de viajes

## Qué muestra

Una Suica, PASMO, ICOCA u otra tarjeta de transporte japonesa del mismo sistema entrega sin llave su saldo, sus últimas operaciones (veinte en la tarjeta probada) y sus últimos pasos por torniquete. Pulso muestra el saldo, el periodo que cubren las operaciones, una tabla con fecha, hora, operación, estaciones, importe y saldo posterior, y un mapa de los viajes.

El mapa es esquemático: cada estación está en su posición real y cada viaje es una línea entre dos estaciones, no el trazo de las vías. No hay mapa de calles debajo, así que no se descarga nada de la red. Los botones de arriba eligen un día; el mapa se acerca a las estaciones de ese día y atenúa el resto.

## De dónde salen los datos

Los lectores de Pulso todavía no leen los servicios FeliCa. Por ahora la tarjeta se lee con `nfcprobe` (repositorio aparte) y su volcado JSON se abre con **Abrir archivo…**. Al abrirlo, cada bloque queda como una región `FELICA_<sistema>_<servicio>` cuyo desplazamiento es el número de bloque. Los servicios que se interpretan son los del sistema `0003`: `008B` (saldo), `090F` (historial) y `108F` (torniquetes).

El formato no lo publica el emisor; viene de documentación de la comunidad. Por eso se comprueba el saldo por dos caminos y, si no coinciden, se avisa. El importe de cada operación es la diferencia entre saldos consecutivos, así que la operación más antigua no tiene importe. La hora solo existe para las compras y para los viajes que coinciden con un paso por torniquete guardado.

## Tabla de estaciones

Los nombres y las coordenadas salen de la base de estaciones de [Metrodroid](https://github.com/metrodroid/metrodroid) (GPL-3.0), que no forma parte de este repositorio. Consigue su archivo `felica_stations.db3` y conviértelo una vez:

```bash
python3 scripts/estaciones.py ruta/a/felica_stations.db3
```

Eso escribe `stations.tsv` en la carpeta de datos de la aplicación (`~/.local/share/knownfc/`). Sin la tabla, Pulso muestra los códigos de línea y estación y no dibuja el mapa.

Los nombres en inglés de la base son romanizaciones automáticas y algunos fallan, así que la tabla de operaciones muestra también el japonés. `src/stations.rs` corrige los casos comprobados: la línea Jōban, la estación Aomi y los códigos de la línea Musashino, que JR East renumeró.

## Código

`src/suica.rs` decodifica, `src/stations.rs` lee la tabla, `src/tripmap.rs` coloca las estaciones y agrupa los viajes por día, y `src/view.rs` redacta las filas de la tabla. Los cuatro tienen pruebas con datos inventados. El dibujo está en `src/ui.rs`.

## Estado de la verificación

Comprobado con el volcado de una Suica real: saldo, veinte operaciones, dieciséis viajes en siete días y sus estaciones coinciden con lo que da `nfcprobe`. La ventana se revisó en macOS con todos los días a la vez; el cambio de día con los botones no se probó a mano.

# Feature 04: aplicación de escritorio Rust

## Objetivo

Una ventana Linux ligera y receptiva que permite leer y respaldar con un botón, inspeccionar resultados y entender las limitaciones de cada captura.

## Diseño y flujo

Fondo violeta-azulado casi negro, esquinas rectas y un solo acento de neón, el magenta, para el marco: la regla de la barra superior, los corchetes de esquina de la placa, los títulos de sección y la selección. El color queda para el significado: cian es lectura completa o dinero que entra, ámbar es lectura parcial o dinero que sale, y rojo solo aparece en errores. Las cifras no llevan brillo. `assets/mockups/pulso-cyberpunk.png` es el boceto original, con acento amarillo; la disposición sigue vigente, la paleta no. La prioridad es la lectura clara, con contraste suficiente y estados identificables también por texto. El usuario elige la BomberCat si hay más de un puerto, coloca una tarjeta y pulsa **Leer y respaldar**. Se muestra progreso, luego identidad, contenido interpretado y tabla de memoria. Un aviso indica respaldo completo o parcial y la ruta del archivo guardado.

## Estructura de la ventana

La barra superior lleva el estado del lector, el selector de puerto (solo si hay varios candidatos) y **Leer y respaldar**. La columna izquierda lista los respaldos de la carpeta elegida, cada uno con el nombre de la tarjeta, la fecha y el UID. El panel principal muestra la tarjeta como una placa con UID, tecnología y estado de la lectura, junto a sus parámetros; debajo, los avisos, el contenido interpretado (movimientos del monedero o registros NDEF con botón **Copiar**) y la memoria como volcado con dirección, bytes y texto. Cada parte de la memoria se pliega; cuando hay contenido interpretado arriba, empiezan cerradas. La barra inferior informa del último resultado.

La presentación vive en `src/ui.rs` y `src/pulso.css`; el texto y las tablas que muestra salen de `src/view.rs` y `src/movilidad.rs`, cubiertos por pruebas.

## Estados y controles

La ventana contempla lector desconectado, firmware incompatible, esperando tarjeta, lectura en curso, tarjeta retirada, datos parciales y error de guardado. El botón se deshabilita mientras la lectura está activa para evitar solicitudes simultáneas. La interfaz permite elegir carpeta de respaldo y abrir un archivo previo, sin modificar su contenido.

## Criterios de aceptación

La ventana no se congela durante una lectura o una desconexión. La misma captura produce la misma presentación y el mismo JSON, salvo fecha y nombre de archivo. Se puede navegar por teclado y copiar UID, enlaces y valores hexadecimales. Se comprueban estados con datos simulados antes de la prueba con la placa.

## Explicación de la memoria

Debajo de cada volcado hexadecimal de «Memoria leída» hay una tabla con tres columnas: dónde está el campo (bloque y bytes, página, o etiqueta del objeto), cómo se llama y qué dice su valor. `src/explain.rs` la arma a partir de las regiones; `tests/explain.rs` la prueba.

- MIFARE Classic: UID, verificación, SAK y ATQA del bloque 0; claves, permisos de cada bloque y byte libre del último bloque de cada sector; bloques vacíos, de valor o con datos.
- Etiquetas Tipo 2, 4 y 5: UID, candados y contenedor de capacidades.
- Movilidad Integrada: ficha, índice de archivos y los campos conocidos de recargas y cargos. El resto se marca «sin interpretar».
- Tarjetas de pago: cada objeto con su nombre y su lectura (fechas, país, moneda, métodos de verificación del titular, usos permitidos, certificados) y cada transacción del historial campo por campo.

Lo que no tiene formato público se dice tal cual en lugar de adivinarlo.

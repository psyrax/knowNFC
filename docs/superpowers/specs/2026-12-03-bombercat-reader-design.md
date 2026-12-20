# Lector y respaldo NFC con BomberCat

## Propósito

Crear una aplicación de escritorio en Rust para inspeccionar una tarjeta NFC colocada sobre BomberCat y guardar una copia de todos los datos que se puedan leer sin claves. La interfaz debe explicar el contenido de forma útil para una persona, sin ocultar los bytes originales ni presentar una copia parcial como completa.

## Enfoques considerados

- **Interfaz web local con backend Rust:** fácil de distribuir entre sistemas, pero requiere abrir un navegador. Se descartó por preferencia expresa del usuario.
- **Ventana nativa en Rust:** comunicación USB directa y un solo flujo de trabajo visible. Es el enfoque elegido, con una interfaz ligera inspirada en el boceto **Pulso**.
- **Usar únicamente `DetectTags` del fabricante:** reduce firmware propio, pero solo expone tecnología y UID; no cubre el respaldo del contenido.

## Experiencia de uso

La ventana usa paneles rectangulares, fondo casi negro y acentos amarillo eléctrico, cian y magenta. El boceto de referencia está en `assets/mockups/pulso-cyberpunk.png`. Muestra conexión de la placa, botón **Leer y respaldar**, progreso, identidad de la tarjeta, interpretación de los registros y tabla de memoria legible. Los datos se ordenan según el tipo: texto y enlaces NDEF como contenido formateado; páginas o bloques como tabla hexadecimal; metadatos como campos etiquetados. Solo se muestran gráficas cuando representen datos numéricos reales de la tarjeta. Errores, ausencia de tarjeta y lectura parcial tendrán estados explícitos.

## Arquitectura y datos

El firmware para RP2040, basado en la biblioteca PN7150 de Electronic Cats, detecta la tecnología y lee únicamente datos accesibles sin autenticación. Se comunica con la aplicación por USB serie mediante un protocolo versionado con comandos de lectura y respuestas delimitadas, longitudes y códigos de error. La aplicación usa un hilo de trabajo para no bloquear la ventana, interpreta la lectura según el protocolo y guarda un respaldo local con metadatos, bytes crudos, contenido interpretado y estado de cada zona intentada. El formato principal será JSON; los bytes binarios se codifican en hexadecimal. El nombre de archivo incluye fecha y UID si existe. Los respaldos quedan fuera del repositorio y nunca se sobrescriben automáticamente.

La lectura es de mejor esfuerzo y tiene una cobertura inicial concreta: identificación y parámetros de activación en cualquier tecnología detectada; NDEF estándar en etiquetas NFC Forum tipos 1 a 5 cuando la biblioteca lo permita; páginas públicas en Tipo 2; bloques públicos en ISO 15693/Tipo 5; y archivo NDEF público en Tipo 4 mediante comandos estándar sin autenticación. MIFARE Classic y aplicaciones propietarias sin interfaz pública se registran con su identidad y la causa de la lectura parcial. No se prueban claves, no se escribe en la tarjeta, no se emula ni se intenta eludir protecciones. Una tarjeta compatible con el hardware no garantiza acceso a todo su contenido.

La primera entrega se orienta a Linux y a BomberCat v1.3, confirmada por el usuario. El soporte para otros sistemas o revisiones se puede añadir después sin cambiar el formato del respaldo.

## Verificación y límites

Las pruebas automatizadas cubrirán el protocolo serie, la interpretación de registros y el guardado de respaldos parciales con datos simulados. La prueba real requiere acceso al puerto USB de la BomberCat v1.3 y tarjetas de muestra. En este entorno aún no se detecta el dispositivo ni hay `cargo` o `arduino-cli`; por tanto, compilación y validación física dependen de disponer de esas herramientas y acceso al hardware.

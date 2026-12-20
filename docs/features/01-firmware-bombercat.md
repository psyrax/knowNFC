# Feature 01: firmware de lectura BomberCat

## Objetivo

Un sketch para el RP2040 y el PN7150 de BomberCat v1.3 que atienda solicitudes USB serie desde la aplicación. El firmware solo lee y nunca autentica, escribe o emula.

## Comportamiento

- Inicializa el PN7150 y reporta versión, estado y revisión configurada al recibir `PING`.
- Ante `READ`, espera una sola tarjeta durante un plazo definido, rechaza múltiples tarjetas y reporta tecnología, protocolo, UID y parámetros de activación disponibles.
- Intenta NDEF estándar en tipos 1 a 5. En Tipo 2 recorre páginas públicas; en ISO 15693 recorre bloques públicos; en Tipo 4 intenta seleccionar y leer el archivo NDEF estándar sin autenticación.
- Emite cada región leída con dirección, bytes y estado. Distingue éxito, ausencia de tarjeta, tarjeta retirada, límite de memoria, comando no soportado y acceso denegado.
- Detiene el recorrido ante un límite seguro de bytes o tiempo y señala la captura como parcial. Ningún fallo de una región elimina los datos ya obtenidos.

## Criterios de aceptación

El firmware produce una respuesta completa o parcial delimitada para cada solicitud. No guarda contenido en la placa. En una etiqueta Tipo 2 de muestra devuelve UID, NDEF y páginas públicas; en una tarjeta que requiere autenticación devuelve metadatos y un estado explícito sin intentar claves.

## Dependencias y verificación

Usa el paquete de placa Electronic Cats y su biblioteca PN7150. El ejemplo oficial `DetectTags.ino` para BomberCat v1.3 define IRQ 11, VEN 13 y dirección I²C `0x28`; el firmware debe usar esos valores. Se incluyen instrucciones de compilación y carga, sin flasheo automático. La prueba física aún necesita acceso al puerto USB en este entorno.

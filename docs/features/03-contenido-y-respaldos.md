# Feature 03: interpretación y respaldos

## Objetivo

Convertir una lectura cruda en un informe fácil de entender sin perder la evidencia original.

## Presentación de contenido

- Mostrar tecnología, protocolo, UID, parámetros y cobertura de lectura como resumen.
- Decodificar registros NDEF conocidos: texto, URL y MIME; mostrar el tipo y los bytes crudos si el registro es desconocido o inválido.
- Presentar memoria de páginas y bloques en tabla con dirección, hex, representación de texto cuando sea imprimible y estado.
- Resumir los datos numéricos como tabla; usar una gráfica solo cuando exista una serie numérica real y la escala esté indicada.
- Diferenciar visualmente «leído», «no soportado», «protegido» y «no intentado» sin inferir que una zona inaccesible está vacía.

## Archivo de respaldo

Guardar un JSON versionado con fecha, lector, tecnología, UID, bloques y registros crudos, campos interpretados y resultados de cada intento. Usar nombres únicos y escritura atómica para evitar archivos truncados. El directorio predeterminado es una carpeta local de datos de usuario, seleccionable en la app; los archivos no entran al repositorio. En Linux, restringir los permisos del archivo al usuario actual.

## Criterios de aceptación

Una lectura parcial se guarda y vuelve a abrir conservando los estados de fallo. El JSON permite reconstruir exactamente los bytes recibidos. Las pruebas con fixtures cubren NDEF válido, contenido desconocido, UTF-8 inválido, zonas protegidas y colisiones de nombre.

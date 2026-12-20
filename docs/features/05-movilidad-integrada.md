# Lectura de Movilidad Integrada de CDMX

En Pulso, pulsa **Leer y respaldar** y acerca la tarjeta. Desde la terminal, `./scripts/leer-tarjeta.sh` espera una tarjeta y guarda un respaldo. Ambos caminos seleccionan el perfil automáticamente. Para ver las tramas USB, usa `./scripts/abrir.sh --debug`.

## Detección

El firmware consulta identificadores completos de aplicaciones MI en tarjetas ISO-DEP. Un identificador compartido con otra red se muestra como «red sin confirmar». Los respaldos antiguos que solo contienen la etiqueta genérica de Calypso carecen de evidencia para identificar la red. [Registro de identificadores](https://cardgroove.app/tools/aid-list/)

## Contenido público

La primera aplicación reconocida entrega una ficha. El lector solicita su directorio Calypso y lee los registros lineales y cíclicos con el tamaño y número anunciados por cada archivo. Un rechazo detiene la lectura de ese archivo. El JSON conserva las regiones recibidas y las incidencias. [Directorio de archivos en Eclipse Keyple](https://github.com/eclipse-keyple/keyple-card-calypso-java-lib/blob/main/src/main/java/org/eclipse/keyple/card/calypso/CommandGetDataEfList.java)

En la tarjeta física probada, la aplicación de monedero ofreció tres archivos, con una recarga y tres posiciones de cargos. Pulso muestra el número de operación, la fecha, la hora, el importe con signo y el saldo inmediatamente posterior. Los registros siguen el formato estándar del monedero Calypso: la fecha se cuenta en días desde el 1 de enero de 1997 y la hora en minutos desde la medianoche. Los importes se muestran en pesos tomando la unidad de la tarjeta como centavos; en la tarjeta probada, una recarga de $20.00 y cargos de $5.00 y $7.00 cuadran con el saldo. La hora es la del validador y la tarjeta no indica zona horaria. La estación no figura en estos registros. Cada tarjeta conserva una cantidad limitada de movimientos. [Archivos de monedero en Eclipse Keyple](https://github.com/eclipse-keyple/keyple-card-calypso-java-lib/blob/main/src/main/java/org/eclipse/keyple/card/calypso/CalypsoCardConstant.java)

# Auditoría de memoria de daX en Windows

18 de diciembre de 2026 · daX 0.9.0 · revisión `73e5970`

## Resultado de la implementación

Se implementaron las tres recomendaciones. Las mediciones siguientes comparan dos compilaciones release instrumentadas en Windows con el mismo recorrido. Se abrió PowerShell, se ejecutó un `pnpm dev` sintético, se pasó de una a cinco pestañas y de vuelta a una, se imprimieron dos tandas de 6.000 líneas y se abrió dos veces un documento Markdown.

| Medida | Original | Optimizada |
|---|---:|---:|
| Bytes vivos del asignador de Rust al segundo de arrancar | 9.243.100 | 6.280.892 |
| Capacidad de las celdas del historial lleno, en bytes | 10.800.000 | 2.400.000 |
| Bytes vivos de Rust con el historial lleno antes de abrir Markdown | 20.625.277 | 9.377.517 |
| Capacidad retenida tras vaciar una ráfaga aislada de 5 MiB en lecturas de 256 KiB | 5 MiB | 256 KiB |

El ahorro inicial de **2,83 MiB** dura hasta la primera apertura de Markdown. El ahorro de las celdas depende de la longitud y el formato de cada línea. Estas medidas se solapan y el asignador de Rust cubre solo parte de la memoria del proceso. Los procesos Node se midieron aparte.

El historial conserva 5.000 líneas. Se compactan las vacías y las que terminan en al menos 32 celdas predeterminadas que ocupan como mínimo un cuarto del ancho. Al desplazar la pantalla, se reutiliza el vector original para la nueva fila. En cinco repeticiones alternadas de 30.000 líneas cortas, la mediana pasó de 15,86 ms con compactación y reasignación a 14,54 ms con reutilización. Esta comparación mide dos variantes de la optimización en el mismo binario.

Al vaciarse, los búferes de la pseudoterminal con capacidad superior a 1 MiB se reducen a 256 KiB. Se verificaron ambas modalidades de lectura, el orden de los 5.242.880 bytes y la señal de repintado. La prueba de selección en egui mantuvo el ancho total resaltado de 2.253,51 píxeles lógicos y el mismo texto copiado en tres líneas con una fila vacía intermedia.

Pasaron 100 pruebas de Cargo, el formato, Clippy con avisos como errores, la compilación release en Windows y `cargo check --target x86_64-unknown-linux-gnu --all-targets`. El ejecutable de Windows respondió al abrir un Markdown desde la línea de comandos y salió con código 0. Las dos verificaciones independientes de selección y ráfagas se ejecutaron en una copia instrumentada. Los resultados locales están en `target/verify-memory`. Quedan fuera de esta comprobación la inspección visual manual, la ejecución en Linux y macOS y una sesión prolongada de Next.js.

## Auditoría inicial previa a los cambios

### Consumo del proceso

El ejecutable local de lanzamiento (`target/release/dax.exe`) con una pestaña terminó una observación de 70 segundos con **59,36 MiB residentes privados** y 89,59 MiB de memoria privada comprometida. Las dos métricas se solapan y se deben interpretar por separado. La primera describe la RAM privada residente en ese momento. La segunda incluye memoria privada que puede estar fuera de la RAM.

En las capturas del usuario, los tres procesos Node suman 463,7 MB de los 484,3 MB adicionales del grupo. El proceso daX aumenta 15,2 MB. Estos valores proceden de las capturas y se mantienen en las unidades de la interfaz.

## Sesiones y cierres

Se usaron copias instrumentadas en modo release con PowerShell, una ventana de 135 × 29 celdas, IPC desactivado y repintado periódico. Se tomaron muestras por PID aproximadamente cada 0,4 segundos. Las cifras siguientes son medianas de tres muestras por fase, omitiendo la última para evitar transiciones. Los niveles iniciales variaron entre ejecuciones. Las diferencias se calculan dentro de una misma ejecución.

| Fase de la versión de referencia | Privada residente (MiB) | Privada comprometida (MiB) |
|---|---:|---:|
| Una pestaña antes de iniciar Node | 69,24 | 110,06 |
| Una pestaña tras tres ciclos de Node | 79,46 | 100,27 |
| Cinco pestañas | 81,42 | 100,65 |
| Vuelta a una pestaña | 82,35 | 100,27 |
| Segunda pestaña antes de imprimir texto | 82,70 | 100,30 |
| Tras 6.000 líneas | 94,04 | 111,72 |
| Tras 24.000 líneas acumuladas | 94,78 | 111,72 |
| Tras borrar historial y pantalla con CSI 3J y 2J | 84,54 | 101,96 |
| Tras cerrar la segunda pestaña | 83,82 | 100,57 |
| Tras repetir aperturas, salida y cierres | 84,11 | 102,07 |

El proceso conservó parte de la RAM residente tras el calentamiento. La memoria comprometida se estabilizó al alcanzar el límite de historial. Al cerrar cuatro pestañas, los identificadores abiertos volvieron de 348 a 302 y los hilos de 26 a 18. No se observó crecimiento sostenido en estas pruebas cortas. Para descartar fugas lentas haría falta una sesión prolongada.

El proyecto sintético ejecutó `pnpm.cmd dev` con un programa Node que tocaba 96 MiB de memoria y terminaba al cabo de cinco segundos. Los dos procesos Node sumaron unos 154,5 MiB residentes privados durante la carga. Al final desaparecieron ambos. Se envió Ctrl+C al tercer segundo y en varias muestras siguieron presentes hasta cerca del vencimiento. Esta prueba no permite atribuir la salida a Ctrl+C. Tampoco reproduce las compilaciones de Next.js del proyecto original. Se descartó una primera ejecución con directorio de trabajo incorrecto.

## Optimizaciones por orden recomendado

### 1. Diferir las fuentes exclusivas de Markdown

En [configure_fonts](../src/ui/mod.rs), daX lee dos fuentes adicionales al arrancar. Solo [el visor Markdown](../src/ui/markdown_view.rs) utiliza esas familias. Un contador temporal de bytes vivos del asignador global de Rust registró 9.242.076 bytes en dos inicios normales y 6.278.829 y 6.277.749 bytes al omitir ambas fuentes. El ahorro potencial es **2,83 MiB por proceso** hasta abrir Markdown. El contador excluye las reservas nativas externas al asignador de Rust.

Al implementar la carga diferida, registrar ambas familias una vez y verificar el primer fotograma de un documento abierto directamente, los estilos y los cambios de pestaña.

### 2. Compactar solo las filas del historial que lo justifiquen

[TerminalCore::push_scrollback](../src/term/mod.rs) conserva hasta 5.000 filas. Cada [Cell](../src/types.rs) ocupó 16 bytes. Con 135 columnas y líneas de 30 caracteres, la capacidad de los vectores fue de 10.800.000 bytes. El prototipo quitó únicamente celdas finales iguales a la celda predeterminada y ajustó la capacidad a 2.400.000 bytes. **Ahorro de 8,01 MiB por historial lleno** en ese caso, excluyendo metadatos. La RAM privada residente aumentó 11,34 MiB al llenar por primera vez el historial de referencia y 3,06 MiB en el prototipo.

El exceso observado de 240 celdas de capacidad para algunas filas iniciales se debió al redimensionado desde 120 columnas. Una vez renovadas todas las filas, la capacidad media fue de 135.

| Longitud de línea | Tiempo original | Compactando cada fila | Ahorro en celdas |
|---|---:|---:|---:|
| 30 caracteres | 11,27 ms | 14,05 ms | 77,8 % |
| 130 caracteres | 25,42 ms | 29,71 ms | 3,7 % |

Medianas de cinco repeticiones por variante, alternadas en un mismo binario release. Cada repetición procesó 30.000 líneas ASCII con CRLF mediante `feed_bytes`, sin dibujar ni leer de la pseudoterminal. El coste de procesar todas las filas aumentó incluso cuando apenas se ahorraba memoria. Conviene evitar la reasignación para filas casi llenas y conservar el ancho lógico para que [la selección visual](../src/ui/terminal_view.rs) cubra los espacios finales. Comprobar también líneas vacías, fondos con color, redimensionado y copia de texto.

### 3. Liberar capacidad tras ráfagas excepcionales

El [lector de la pseudoterminal](../src/pty/mod.rs) limita los datos pendientes a 8 MiB. El vaciado conserva la capacidad del vector. En la prueba quedaron 256 KiB después de borrar el historial. Antes de añadir una política de reducción, medir una ráfaga grande seguida de inactividad. Evitar reducir el vector en cada lectura.

## Validación y alcance

- Compilaciones de prueba con Cargo en modo release, dependencias bloqueadas y sin conexión. Las modificaciones experimentales quedaron bajo `target/ram-audit`, fuera del código de producción.
- `cargo test --locked --offline --lib term::tests` pasó las 15 pruebas en la referencia y en la copia con compactación.
- `cargo clippy --locked --offline --all-targets -- -D warnings` pasó en el proyecto original. No se ejecutó la suite completa ni se verificó visualmente el prototipo.
- Las series locales `idle.csv`, `normal.csv` y `compact.csv`, los recuentos de celdas y las mediciones de fuentes y tiempos se guardaron bajo `target/ram-audit`. Son archivos temporales que puede eliminar una limpieza de Cargo.

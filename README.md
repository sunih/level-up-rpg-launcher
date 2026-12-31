# Level Up+ RPG

Launcher portátil de código abierto para Windows x64, desarrollado en Rust y Tauri 2.

**[Descargar LEVEL-UP-RPG.exe](https://github.com/sunih/level-up-rpg-launcher/releases/latest/download/LEVEL-UP-RPG.exe)** · [Código fuente de main (ZIP)](https://github.com/sunih/level-up-rpg-launcher/archive/refs/heads/main.zip) · [Versiones y cambios](https://github.com/sunih/level-up-rpg-launcher/releases)

## Primer inicio

1. Guarda el ejecutable en una carpeta con permiso de escritura, en la misma unidad que la instancia de Minecraft.
2. En **Ajustes** elige el launcher y comprueba la carpeta de juego. Para este pack se necesitan Minecraft 1.21.1, NeoForge 21.1.268 y Java 21. La interfaz utiliza WebView2 Runtime de Windows.
3. Para sincronizar, conecta tu cuenta de GitHub con acceso de lectura al repositorio privado del pack. Desde la versión 2.1.1, el launcher verifica el modpack al abrir y al conectar GitHub. Puedes desactivar esta revisión en **Ajustes**. Sin acceso al repositorio se comprueban los archivos locales. Cierra el juego y revisa la ruta antes de pulsar **Sincronizar**.
4. Pulsa **Jugar**. MultiMC, UltimMC, Prism Launcher y PolyMC admiten el inicio por instancia. Con SKlauncher o el launcher oficial puede ser necesario elegir el perfil y pulsar Jugar en su ventana.

La descarga del launcher es pública. El acceso al modpack requiere invitación. La descarga no incluye Minecraft, Java ni los mods.

## SKlauncher desde 2.2.1

**Jugar** abre el programa habitual sin enviar la carpeta de mods como `--workDir`. Así SKlauncher usa sus propios datos y gestiona el acceso a la cuenta. No se copian credenciales ni se fuerza el modo invitado. Si SKlauncher solicita iniciar sesión, sigue las opciones disponibles en su propia ventana.

1. En **Ajustes → Launcher**, selecciona **SKlauncher**. Si tienes varias versiones, elige el EXE o JAR que utilizas normalmente. Evita el instalador.
2. **4.0**. Abre la carpeta de la instancia desde la biblioteca de SKlauncher. En Level Up selecciona esa misma carpeta de juego, la que contiene `mods`. Si importas una instancia desde otro launcher, la nueva copia tiene su propia ruta. [Guía de migración y cuentas](https://docs.skmedix.pl/4.0/getting-started/migrating).
3. **3.2**. En el perfil de NeoForge configura **Game Directory** con la ruta de juego de Level Up. Solo si tu acceso directo ya usa `--workDir`, selecciona esa carpeta de datos existente en **Ajustes → SKlauncher → Carpeta de datos personalizada**. [Diferencia entre las dos carpetas](https://docs.skmedix.pl/faq/launcher-related).
4. Guarda y verifica antes de sincronizar. Usa Minecraft 1.21.1 y NeoForge 21.1.268. Si SKlauncher muestra su biblioteca, selecciona el perfil correspondiente y pulsa Jugar allí.

Si antes personalizaste los argumentos, revisa **Argumentos y vista previa**. Quita `--workDir` y `{instance}` si se usaban juntos. Level Up no cambia las cuentas ni elimina las carpetas de datos anteriores.

## Mods y almacenamiento

Abre la carpeta desde **Mods**. Al sincronizar, puedes conservar archivos adicionales o diferentes. Quedan seleccionados por defecto. Si eliges sustituirlos o retirarlos, se guardan en `.levelup-respaldo` dentro de la instancia. Evita mantener dos versiones del mismo mod.

Cada mod instalado tiene una papelera en **Mods**. Tras confirmar, el archivo pasa a `.levelup-respaldo` y en **Actividad** aparece la ruta. Para recuperarlo, cierra Minecraft y abre **Mods → Respaldos**. Elige la copia por fecha y pulsa **Restaurar**. Esta acción mueve el JAR a la carpeta de mods y nunca sobrescribe otro archivo. Si el nombre está ocupado, retira primero el instalado para guardarlo como un respaldo nuevo. Si pertenece al pack, una sincronización podrá instalarlo de nuevo.

**Almacenamiento** muestra el espacio por categoría, el espacio libre de la unidad y los cinco archivos más grandes. Puedes revisar y borrar registros comprimidos e informes de fallos de más de siete días.

## Novedades de 2.2.0

- **Mods** muestra primero las diferencias y los archivos ausentes. Filtra por estado u ordena por nombre y tamaño. El total de espacio del filtro solo incluye archivos locales.
- **Verificar** compara también el contenido de los JAR cuando sus tamaños coinciden. Después de sincronizar, se reutiliza la lista del pack si el commit y el manifiesto local siguen intactos. Los archivos instalados se vuelven a comprobar.
- **Sincronizar** comprueba el espacio disponible antes de extraer el ZIP. La preparación reutiliza los JAR extraídos para evitar duplicarlos.
- **Jugar** reconoce más carpetas portátiles, incluidas instalaciones en `bin` y versiones numeradas de SKlauncher en su carpeta.
- **Actividad** permite buscar mensajes, ver avisos y errores, y copiar solo los resultados filtrados.
- **Ajustes** avisa si hay cambios pendientes al cambiar de sección. Los diálogos y los cambios sin guardar pausan el reinicio automático.

| Atajo | Función |
| --- | --- |
| Ctrl + F | Buscar en Mods o en Actividad |
| Ctrl + , | Abrir Ajustes |
| Ctrl + S | Guardar en Ajustes |
| F5 | Verificar el pack, volver a medir Almacenamiento o recargar Respaldos según la vista |

## Actualizaciones

El launcher busca actualizaciones al abrirse. Verifica la firma del manifiesto y el SHA-256 del ejecutable. Desde 2.1.2, la flecha junto a GitHub permite buscar actualizaciones. Se pone verde al terminar la descarga. Púlsala para reiniciar ahora o espera seis segundos. El reinicio espera si hay tareas, diálogos o ajustes pendientes. Tras confirmar el arranque, se limpian la versión anterior, el auxiliar y la descarga. Para pasar desde 2.1.0 o 2.1.1, vuelve a abrir el launcher una vez después de la descarga. Si GitHub no responde, puedes seguir usando la versión instalada.

## Compilación

Usa Rust estable x86_64-pc-windows-msvc, Visual C++ Build Tools con el SDK de Windows y WebView2 Runtime. Desde esta carpeta ejecuta `cargo test --release --locked` y después `cargo build --release --locked`. Puedes renombrar `target/release/level-up-rpg.exe` a `LEVEL UP+ RPG.exe`. Si quieres mantener los archivos de trabajo en una unidad concreta, configura CARGO_HOME, RUSTUP_HOME, CARGO_TARGET_DIR, TEMP y TMP antes de compilar.

## Estructura

- `src/main.rs` crea la ventana, administra el perfil web temporal y enlaza cada acción con la interfaz.
- `src/portable.rs` resuelve carpetas portátiles, protege la sesión con DPAPI y delega el enlace de GitHub a Windows.
- `src/launch.rs` descubre instancias, prepara los argumentos y crea el proceso del launcher elegido.
- `src/pack.rs` contiene la verificación local, Git, la API de GitHub, Modrinth, la sincronización y el servidor de pruebas.
- `mods-manifest.json` es el manifiesto incluido en el ejecutable de origen.
- `web/levelup.webp` es la portada proporcionada para esta versión.

El test opcional `open_github_in_windows` abre la página de creación de tokens en el navegador del sistema y queda fuera de la ejecución automática. Las pruebas normales trabajan con datos de ejemplo.


### Prueba opcional de interfaz

Con Node.js, `playwright-core` y Chrome instalado, configura `CHROME_PATH` con la ruta del ejecutable y ejecuta `node tests/ui.cjs` desde este directorio. Usa datos simulados en un perfil temporal. No necesita tokens, juegos ni launchers externos. Las pruebas de Rust usan `cargo test --release --locked`.

## Cómo editar la app

1. Extrae el ZIP y abre la carpeta que contiene Cargo.toml en tu editor.
2. Cambia los textos y la estructura en web/index.html, los colores y tamaños en web/style.css y las acciones de los botones en web/app.js. Para cambiar la portada, sustituye web/levelup.webp por otra imagen WebP horizontal de proporción 16 a 9.
3. Abre PowerShell en esa carpeta y ejecuta `cargo run --locked` para probar la app. Cierra la ventana y repite el comando después de editar. La primera compilación necesita conexión a Internet para descargar las dependencias.
4. Para distribuir tus cambios, sigue los pasos de compilación de arriba y comparte el EXE de release. Conserva Cargo.lock junto con el código.

Puedes editar, compilar y probar la interfaz sin una cuenta de GitHub. La sincronización del pack privado requiere acceso individual al repositorio. Usa una instancia de prueba para evitar cambios en tu juego habitual. No compartas LevelUp.data, archivos de sesión ni tokens.


## Componentes y variantes

- `src/storage.rs` calcula los tamaños sin seguir enlaces. Limita la limpieza manual a registros antiguos revisados y vuelve a comprobar su tamaño y fecha.
- `src/update.rs` consulta la última versión pública en GitHub Releases, verifica el manifiesto ECDSA P-256 con `src/public.key` y comprueba el SHA-256 del EXE antes de reemplazarlo.
- La clave privada de publicación no forma parte del proyecto. Si vas a distribuir una variante, cambia el repositorio de publicación y la clave pública, o desactiva el actualizador y su consulta en la interfaz. De lo contrario, una versión superior del proyecto original podrá sustituir tu compilación.
- El repositorio de actualizaciones del launcher es independiente del repositorio privado del modpack. La única finalidad del token de usuario es leer el modpack.

## Cómo publicar una actualización oficial

Los cambios en `main` están disponibles para quienes descargan o clonan el código. El launcher instalado consulta la última **Release estable**. Solo acepta versiones superiores firmadas con la clave oficial.

1. Revisa los cambios y las pruebas. Actualiza la versión de Cargo.toml, Cargo.lock, tauri.conf.json y los textos de la interfaz. Usa tres números, por ejemplo `2.1.1`.
2. Compila desde el commit que vas a etiquetar. Ejecuta las pruebas y comprueba el EXE en una carpeta limpia. Renombra el binario a `LEVEL-UP-RPG.exe`.
3. En el equipo de firma, usa PowerShell 7 y el script de firma. Copia el script revisado a la carpeta privada de firma, fuera del repositorio, junto a `firma.dpapi`. La clave está vinculada al usuario de Windows que la creó. Comprueba que el número del EXE coincide.
4. Crea un borrador de Release con la etiqueta correspondiente, por ejemplo `v2.1.1`, sobre el commit compilado. Adjunta **LEVEL-UP-RPG.exe** y **update.json**. Verifica los dos adjuntos antes de publicar como última versión estable.
5. Comprueba desde una instalación anterior que se ofrece la actualización y que arranca la versión nueva. Para corregir un lanzamiento, publica una versión superior.

Ejemplo desde la carpeta que contiene el EXE y la carpeta privada de firma

```powershell
.\Firma-local\Firmar.ps1 -Exe '.\LEVEL-UP-RPG.exe' -Version 2.1.1 -Destino "$PWD\update.json"
```

El [script de firma](tools/Firmar.ps1) es público. Mantén en privado la clave, la carpeta LevelUp.data y tus credenciales. Para contribuir, crea un fork y envía un pull request con una descripción y los pasos de prueba.

## Licencia

El código del launcher y su documentación se distribuyen bajo la [licencia MIT](LICENSE). La portada, los recursos gráficos, el modpack y los componentes de terceros quedan fuera de esta licencia y conservan sus respectivos derechos.

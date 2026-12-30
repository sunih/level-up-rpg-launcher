# Level Up+ RPG

Launcher portátil para Windows x64, desarrollado en Rust y Tauri.

**[Descargar LEVEL-UP-RPG.exe](https://github.com/sunih/level-up-rpg-launcher/releases/latest/download/LEVEL-UP-RPG.exe)** · [Versiones y cambios](https://github.com/sunih/level-up-rpg-launcher/releases)

## Primer inicio

1. Guarda el ejecutable en una carpeta con permiso de escritura, en la misma unidad que la instancia de Minecraft.
2. En **Ajustes** elige el launcher y comprueba la carpeta de juego. Para este pack se necesitan Minecraft 1.21.1, NeoForge 21.1.268 y Java 21. La interfaz utiliza WebView2 Runtime de Windows.
3. Para sincronizar, conecta tu cuenta de GitHub con acceso de lectura al repositorio privado del pack. Cierra el juego y revisa la ruta antes de aplicar los cambios.
4. Pulsa **Jugar**. MultiMC, UltimMC, Prism Launcher y PolyMC admiten el inicio por instancia. Con SKlauncher o el launcher oficial puede ser necesario elegir el perfil y pulsar Jugar en su ventana.

La descarga del launcher es pública. El acceso al modpack requiere invitación. La descarga no incluye Minecraft, Java ni los mods.

## Mods y almacenamiento

Abre la carpeta desde **Mods**. Al sincronizar, puedes conservar archivos adicionales o diferentes. Quedan seleccionados por defecto. Si eliges sustituirlos o retirarlos, se guardan en `.levelup-respaldo` dentro de la instancia. Evita mantener dos versiones del mismo mod.

**Almacenamiento** muestra el espacio por categoría. Puedes revisar y borrar registros comprimidos e informes de fallos de más de siete días.

## Actualizaciones

El launcher busca actualizaciones al abrirse. Verifica la firma del manifiesto y el SHA-256 del ejecutable antes de instalarlo en el siguiente inicio. Si GitHub no responde, puedes seguir usando la versión instalada.

Comparte únicamente el enlace de descarga. La carpeta `LevelUp.data` contiene ajustes y datos de sesión personales.

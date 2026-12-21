# RemoteDesk

Escritorio remoto personal en Rust (Tauri 2), sin cuentas ni servidores propios.
macOS y Windows pueden **controlar y ser controlados**; Android **controla**.

## Instalación

Descarga el instalador de tu sistema en **[Releases](https://github.com/francGit/remotedesk/releases/latest)**. Se instala bajo tu responsabilidad: la app no está firmada por Apple ni por Microsoft.

### macOS 13.3 o más nuevo (Apple Silicon e Intel)

1. Descarga `RemoteDesk-macos-universal.zip` y descomprímelo con doble clic.
2. Arrastra **RemoteDesk** a la carpeta **Aplicaciones**.
3. Ábrela. macOS dirá que no pudo verificarla: pulsa **Listo** (no «Trasladar a la papelera»).
4. Ve a **Ajustes del Sistema › Privacidad y seguridad**, baja a **Seguridad** y pulsa **Abrir igualmente** junto a «Se bloqueó el uso de RemoteDesk». Confirma con tu contraseña o Touch ID. El botón solo aparece durante una hora después del paso 3.
5. En el aviso final pulsa **Abrir igualmente**. Desde ahora abre normal.
6. Para que te puedan controlar, en la tarjeta **Permisos de macOS** de la app pulsa **Activar** en **Grabación de pantalla** y en **Accesibilidad**, y enciende RemoteDesk en cada lista. Si solo vas a controlar otros equipos, sáltate este paso.

Si no aparece «Abrir igualmente», abre Terminal y ejecuta:

```sh
xattr -dr com.apple.quarantine /Applications/RemoteDesk.app
```

<details>
<summary>Guía con ilustraciones</summary>

![Guía de instalación en Mac](docs/img/instalar-mac.png)

</details>

### Windows 10/11 (x64)

1. Descarga y ejecuta `RemoteDesk-windows-x64-setup.exe`.
2. Si aparece **Windows protegió tu PC** (SmartScreen), pulsa **Más información › Ejecutar de todas formas**.
3. Abre RemoteDesk desde el menú Inicio. No necesita permisos extra.

**Sin instalar:** descarga `RemoteDesk-windows-x64-portable.exe` y ábrelo directamente (desde el escritorio o una USB). Funciona igual; solo no crea acceso en el menú Inicio. Usa el WebView2 que ya trae Windows 10/11.

### Android 7 o más nuevo

1. Descarga `RemoteDesk-android-arm64.apk` en el celular.
2. Ábrelo. Si Android lo pide, permite **Instalar apps desconocidas** para el navegador o el gestor de archivos que uses.
3. Pulsa **Instalar**. Si Play Protect avisa, elige **Instalar de todas formas**.
4. Para que te controlen desde un PC: en la app toca **Activar** junto a «Accesibilidad» y enciende **RemoteDesk: control remoto**.
   En cada conexión Android pregunta si quieres compartir la pantalla: toca **Empezar**. Mientras dure, verás la notificación «Compartiendo pantalla» con el botón **Terminar**.
   En Xiaomi/MIUI, pon la batería de RemoteDesk en **Sin restricciones** para que no la cierre.

### Si algo no funciona

- **El otro ve la pantalla negra o solo el fondo:** falta Grabación de pantalla en la Mac.
- **Ven la pantalla pero no pueden hacer clic:** falta Accesibilidad en la Mac.
- **Los permisos están encendidos pero la app dice que faltan:** son de una versión anterior. Quita RemoteDesk de las dos listas con «−», ábrela otra vez y dale los permisos de nuevo.

## Cómo conecta sin servidor

Cada equipo tiene una clave criptográfica propia: su **ID es esa clave**.
La conexión es QUIC punto a punto con [iroh](https://iroh.computer):

1. Intenta conexión **directa** (hole punching), también con datos móviles.
2. Si el operador móvil lo impide (CGNAT estricto), pasa por los **relays públicos
   gratuitos de n0**. El tráfico va cifrado de punta a punta; el relay no ve nada.

En la sesión, la etiqueta arriba a la izquierda dice `Directo` o `Relay` y la latencia.

## Uso

- En el equipo a controlar: abre RemoteDesk y lee el **ID de 9 números** y la **contraseña** (o «Copiar ID»).
- En el otro equipo o el celular: escribe el ID, escribe la contraseña y pulsa **Conectar**.
  Sin contraseña, el botón dice **Pedir acceso**: al otro equipo le aparece un aviso y entras solo si pulsa **Aceptar** (30 s para responder). Se puede desactivar en «Pedir acceso sin contraseña».
  Con «Guardar en Mis equipos», la próxima vez entras con un toque (acceso desatendido).
- La contraseña automática (10 caracteres al azar) se ve en pantalla; «Otra contraseña» genera una nueva.
- «Fijar contraseña» guarda una contraseña fija que funciona **junto** a la automática. No se muestra en pantalla ni se guarda en texto: solo su huella cifrada. «Quitar» la borra.
- Cerrar la ventana la oculta: sigue accesible desde el icono de la barra de menús / bandeja.

Celular, modo **Trackpad** (por defecto): deslizar un dedo mueve el puntero, tocar = clic,
dos toques = doble clic, dos toques y arrastrar = arrastrar, tocar con dos dedos = clic derecho,
deslizar dos dedos = scroll, pellizcar = zoom. El modo **Toque directo** hace clic donde tocas.
«Teclado» abre el teclado y teclas especiales.
Al hacer zoom, el equipo controlado envía solo la zona que miras a resolución completa: el texto se lee nítido sin gastar más datos. Cuando la pantalla se queda quieta, llega una imagen extra nítida.
Calidad «Datos» (auto-elegida con datos móviles) usa ~0,2–1,5 Mbit/s y no envía nada si la pantalla no cambia.

Al controlar un celular Android desde el PC: clic = toque, mantener pulsado = pulsación larga,
arrastrar = deslizar, rueda = scroll, clic derecho = Atrás. La barra añade **Atrás**, **Inicio** y **Recientes**.

### Permisos en macOS (equipo controlado)

Ajustes del Sistema › Privacidad y seguridad: **Grabación de pantalla** y **Accesibilidad**
para RemoteDesk. La app muestra botones que abren esas pantallas.

## Compilar

Requisitos: Rust (`brew install rustup`), Node 22, y para Android: SDK + NDK y JDK de Android Studio.

```sh
npm install
npx tauri build --bundles app,dmg                     # macOS
npx tauri android build --apk --target aarch64        # Android (luego firmar, ver abajo)
```

Windows: el workflow `.github/workflows/build.yml` genera el instalador `.exe`
(ejecútalo con «Run workflow» en GitHub, o en un PC con `npx tauri build`).

Firma del APK (clave local en `signing/`, no se sube a git):

```sh
BT=$(ls -d ~/Library/Android/sdk/build-tools/* | sort -V | tail -1)
$BT/zipalign -f -p 4 src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk dist/a.apk
$BT/apksigner sign --ks signing/release.jks --out dist/RemoteDesk-android-arm64.apk dist/a.apk
```

Prueba de red sin interfaz: `cargo run --release --example probe -- <config.json del host>`
(conecta, se autentica y mide el video recibido). `REMOTEDESK_DATA=<dir>` arranca
una segunda copia con otra identidad.

## Estructura

- `src-tauri/src/proto.rs` — protocolo (ALPN `remotedesk/1`, prueba de contraseña con BLAKE3 ligada al nonce y a ambos IDs).
- `mac_video.rs` — Mac: captura con ScreenCaptureKit y H.264 por hardware (VideoToolbox), con respaldo automático al camino por software.
- `host.rs` / `capture.rs` — captura (xcap), H.264 (OpenH264) con bitrate adaptativo, entrada (enigo), freno a fuerza bruta.
- `android.rs` + `gen/android/.../*.kt` — Android controlado: MediaProjection, H.264 por hardware (MediaCodec) y toques por Accesibilidad.
- `client.rs` — lado que controla; el video se decodifica en la página con WebCodecs.
- `peer.rs` — chat, portapapeles, archivos (se guardan en `Descargas/RemoteDesk`).
- `ui/` — interfaz (HTML/CSS/JS sin framework).

## Límites conocidos

- No hay audio ni control de la pantalla de inicio de sesión / UAC de Windows (necesitaría un servicio del sistema).
- La contraseña de los equipos guardados se guarda en texto plano en la carpeta de datos de la app (permisos 600). Ver [PRIVACIDAD.md](PRIVACIDAD.md).
- En Android no se puede controlar la pantalla de bloqueo ni escribir en campos de contraseña (lo impide Android).
- Los relays de n0 son gratuitos y públicos pero sin garantía de servicio.

## Seguridad y políticas

- [SECURITY.md](SECURITY.md): cómo reportar una vulnerabilidad en privado.
- [AVISO-LEGAL.md](AVISO-LEGAL.md): sin garantía y uso aceptable. Úsala solo en tus equipos o con permiso del dueño.
- [PRIVACIDAD.md](PRIVACIDAD.md): sin cuentas ni telemetría; qué se guarda y dónde.
- [CONTRIBUTING.md](CONTRIBUTING.md) y [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

**¿Por qué código abierto?** Cualquier programa que se instala se puede analizar (ingeniería inversa); ocultarlo no lo hace más seguro.
Aquí la seguridad no depende de esconder el código: no hay claves ni secretos dentro de la app, y cualquiera puede comprobar que no tiene puertas traseras.
Las versiones publicadas se compilan optimizadas y sin símbolos.

## Licencia

Código abierto bajo licencia [MIT](LICENSE). Puedes usarlo, modificarlo y redistribuirlo manteniendo el aviso de copyright.

---

Desarrollado por **[Francisco Muñetón](https://franmudev.netlify.app/)** · https://franmudev.netlify.app/

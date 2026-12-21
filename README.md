# RemoteDesk

Escritorio remoto personal en Rust (Tauri 2), sin cuentas ni servidores propios.
macOS y Windows pueden **controlar y ser controlados**; Android **controla**.

## Cómo conecta sin servidor

Cada equipo tiene una clave criptográfica propia: su **ID es esa clave**.
La conexión es QUIC punto a punto con [iroh](https://iroh.computer):

1. Intenta conexión **directa** (hole punching), también con datos móviles.
2. Si el operador móvil lo impide (CGNAT estricto), pasa por los **relays públicos
   gratuitos de n0**. El tráfico va cifrado de punta a punta; el relay no ve nada.

En la sesión, la etiqueta arriba a la izquierda dice `Directo` o `Relay` y la latencia.

## Uso

- En el equipo a controlar: abre RemoteDesk y lee **ID** y **contraseña** (o «Copiar ID» / QR).
- En el otro equipo o el celular: pega el ID, escribe la contraseña y pulsa **Conectar**.
  Con «Guardar en Mis equipos», la próxima vez entras con un toque (acceso desatendido).
- «Fijar» pone una contraseña fija; el botón de recargar genera otra al azar.
- Cerrar la ventana la oculta: sigue accesible desde el icono de la barra de menús / bandeja.

Celular: toque = clic, mantener = clic derecho, arrastrar = arrastrar,
dos dedos = desplazar, pellizcar = zoom. «Teclado» abre el teclado y teclas especiales.
Calidad «Datos» (auto-elegida con datos móviles) usa ~0,2–1,5 Mbit/s y no envía nada si la pantalla no cambia.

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
- `host.rs` / `capture.rs` — captura (xcap), H.264 (OpenH264) con bitrate adaptativo, entrada (enigo), freno a fuerza bruta.
- `client.rs` — lado que controla; el video se decodifica en la página con WebCodecs.
- `peer.rs` — chat, portapapeles, archivos (se guardan en `Descargas/RemoteDesk`).
- `ui/` — interfaz (HTML/CSS/JS sin framework).

## Límites conocidos

- No hay audio ni control de la pantalla de inicio de sesión / UAC de Windows (necesitaría un servicio del sistema).
- La contraseña de los equipos guardados se guarda en texto plano en la carpeta de datos de la app (permisos 600).
- Los relays de n0 son gratuitos y públicos pero sin garantía de servicio.

## Licencia

Código abierto bajo licencia [MIT](LICENSE). Puedes usarlo, modificarlo y redistribuirlo manteniendo el aviso de copyright.

---

Desarrollado por **[Francisco Muñetón](https://franmudev.netlify.app/)** · https://franmudev.netlify.app/

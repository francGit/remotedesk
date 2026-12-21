# Cómo colaborar

¡Gracias por querer ayudar! Reglas mínimas:

1. **Fallos de seguridad:** nunca en un issue público. Sigue [SECURITY.md](SECURITY.md).
2. **Issues:** di qué sistema usas (macOS, Windows, Android y versión), qué esperabas y qué pasó.
3. **Pull requests:**
   - Un cambio por PR, pequeño y con una descripción clara.
   - Debe compilar: `cd src-tauri && cargo check` (y `cargo clippy` sin avisos nuevos).
   - Nada de telemetría, analítica, anuncios ni servicios de pago.
   - Nada de claves, tokens ni contraseñas en el código.
   - No se aceptan funciones pensadas para ocultar la app o controlar equipos sin que su dueño lo sepa.
4. Al enviar código aceptas publicarlo bajo la [licencia MIT](LICENSE).
5. Respeta el [Código de conducta](CODE_OF_CONDUCT.md).

Para compilar, mira la sección «Compilar» del [README](README.md).

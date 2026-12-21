# Privacidad

RemoteDesk no tiene servidores propios ni cuentas de usuario.

## Qué NO recoge

- No hay registro, correo ni cuenta.
- No hay telemetría, analítica ni anuncios.
- El autor no recibe ni puede ver tus sesiones, pantallas, archivos, chats ni portapapeles.

## Qué pasa por internet

- **Sesiones:** van directas de equipo a equipo, cifradas de punta a punta (QUIC). Si no se puede conectar directo, pasan por los relays públicos de [n0](https://n0.computer). El relay reenvía datos cifrados y no puede leerlos, pero sí ve que dos direcciones IP se comunican.
- **ID de 9 números:** se publica en la DHT pública de BitTorrent (mainline) un registro firmado que solo dice qué clave pública corresponde a esos 9 números. No contiene tu nombre ni nada más.
- **Portapapeles:** entre dos equipos de escritorio se sincroniza solo, en los dos sentidos, mientras dura la sesión. No copies contraseñas mientras estás conectado a un equipo en el que no confías.

## Qué se guarda en tu equipo

En la carpeta de datos de la app, en `config.json`:

- La clave privada del equipo (de ella sale tu ID).
- Tu contraseña de acceso.
- Los equipos que guardaste en «Mis equipos», con su contraseña si elegiste guardarla.

El archivo solo lo puede leer tu usuario (permisos 600 en macOS/Linux; carpeta de usuario en Windows). **No está cifrado:** quien tenga acceso a tu usuario puede leerlo. Si no quieres eso, no guardes contraseñas en «Mis equipos».

Los archivos recibidos se guardan en `Descargas/RemoteDesk`.

## Borrar todo

Desinstala la app y borra su carpeta de datos:

- macOS: `~/Library/Application Support/com.franedv.remotedesk`
- Windows: `%APPDATA%\com.franedv.remotedesk`
- Android: Ajustes › Apps › RemoteDesk › Borrar datos.

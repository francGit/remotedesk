# Política de seguridad

RemoteDesk da acceso completo a un equipo. Tomamos en serio cualquier fallo de seguridad.

## Cómo reportar una vulnerabilidad

**No abras un issue público.** Usa el reporte privado de GitHub:

1. Ve a la pestaña **Security** del repositorio.
2. Pulsa **Report a vulnerability**.
3. Describe el problema, cómo reproducirlo y qué versión usas.

Solo tú y el mantenedor ven ese reporte.

## Plazos

- Confirmación de recibido: en 7 días.
- Evaluación inicial: en 14 días.
- Arreglo o plan de mitigación: según la gravedad, idealmente en 30 días.

Cuando haya arreglo, se publica una versión nueva y un aviso (GitHub Security Advisory). Si quieres, se te da crédito.

## Versiones con soporte

Solo la **última versión publicada** en [Releases](https://github.com/francGit/remotedesk/releases) recibe arreglos de seguridad.

## Qué entra

- Entrar a un equipo sin la contraseña o saltarse el límite de intentos.
- Que un equipo conectado lea o escriba archivos fuera de `Descargas/RemoteDesk`.
- Suplantar el ID de 9 números de otro equipo.
- Que el control remoto en Android actúe sin una sesión activa y sin la notificación visible.
- Fugas de la contraseña o de la clave privada del equipo.

## Qué no entra

- Quien ya tiene la contraseña puede controlar el equipo. Así funciona la app.
- Ataques que necesitan acceso físico o de administrador al equipo.
- Fallos de los relays públicos de n0 o de terceros (repórtalos a ellos).

## Cómo está protegido

- Conexión QUIC cifrada de punta a punta (iroh). El ID **es** la clave pública del equipo: nadie puede hacerse pasar por él.
- El ID de 9 números se publica en la DHT firmado y se verifica contra la clave real antes de conectar.
- La contraseña nunca viaja: se envía una prueba BLAKE3 ligada a un número aleatorio y a los dos IDs.
- Límite de intentos por equipo (espera creciente) y **global**: como máximo 20 intentos fallidos cada 10 minutos, de cualquier origen.
- Los archivos recibidos solo se guardan en `Descargas/RemoteDesk`, con nombre saneado y tamaño máximo.
- En Android, el control solo actúa mientras se comparte pantalla, con notificación fija y botón «Terminar».

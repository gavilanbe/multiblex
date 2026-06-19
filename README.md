# 🏎️ multiblex
Un kart-racer multijugador para la terminal, con cámara estilo **Modo 7 de la SNES** — como en el Super Mario Kart de toda la vida, pero corriendo dentro de tu terminal. 🏁

## ✨ Características
- 🕹️ **Multijugador online**: hasta 8 karts por sala (humanos + bots) sobre un servidor TCP con tick de 30 Hz.
- 🌄 **Renderizado Modo 7**: la pista plana se muestrea por scanline en perspectiva para que parezca 3D — con cielo, sol, sombras y karts como billboards.
- 🎨 **Pixel art a 24 bits** usando medios bloques (`▀`) para doble resolución vertical; el campo de juego escala al tamaño de tu terminal.
- 🔮 **Predicción del lado del cliente**: tu kart se simula a ~60 fps con la *misma* física del servidor y se reconcilia suavemente, así la dirección se siente instantánea.
- 💨 **Drift + mini-turbo**: derrapa para cargar boost (blanco → cian → naranja) y suéltalo para acelerar.
- 🎁 **Items, colisiones y caparazones** durante la carrera.
- 🏆 **Campeonato**: las posiciones dan puntos (10-8-6-5-4-3-2-1) que se acumulan en la sesión; récords de vuelta rápida por circuito que persisten en el servidor.
- 👻 **Modo contrarreloj offline**: corre contra el fantasma de tu mejor vuelta, guardado en `~/.multiblex/`.
- 🤖 **Bots con niveles de habilidad** (easy / normal / hard) que hacen *rubber-band* al humano líder para carreras siempre reñidas.
- 🚪 **Salas**: cada `Join` lleva un código de sala independiente; las salas vacías se limpian solas.
- ⌨️ **Protocolo de teclado Kitty**: si tu terminal lo soporta (kitty, WezTerm, foot, Ghostty, iTerm2 reciente), detecta pulsación y liberación reales de cada tecla. Si no, hace fallback elegante.

## 🚀 Cómo jugar / ejecutar

Necesitas **Rust 1.75+** y una terminal con color de 24 bits (mínimo 60 columnas × 18 filas).

Compila el workspace:

```sh
cargo build --release
```

Esto genera dos binarios en `target/release/`: `multiblex-server` (el host) y `multiblex` (el cliente).

En una terminal, arranca el servidor (por defecto `0.0.0.0:4321`):

```sh
cargo run --release -p multiblex-server
# bind personalizado + bots difíciles:
cargo run --release -p multiblex-server -- 0.0.0.0:9000 --bots hard
```

En otra terminal, conéctate como jugador:

```sh
cargo run --release -p multiblex-client -- --name Nahuel --server 127.0.0.1:4321
```

Modo contrarreloj offline (sin servidor), contra tu fantasma:

```sh
cargo run --release -p multiblex-client -- --practice --name Nahuel
```

También hay un `Makefile` para atajos: `make solo` (servidor en segundo plano + un cliente), `make easy`, `make practice`, `make build`.

Cuando **todos los humanos pulsan Listo**, el lobby rellena la parrilla con bots y empieza la cuenta atrás.

## 🎮 Controles

| tecla                | acción                                |
|----------------------|---------------------------------------|
| `↑` / `W`            | acelerar                              |
| `↓` / `S`            | frenar / marcha atrás                 |
| `←` / `→` / `A`/`D`  | girar                                 |
| `X` (mantener)       | **drift** — suelta para el mini-turbo |
| `SPACE`              | listo (lobby) / **usar item** (carrera) |
| `R`                  | reaparecer en pista (si te atascas)   |
| `[` / `]` / `Tab`    | elegir circuito (lobby)               |
| `Q` / `Esc`          | salir                                 |

Circuitos disponibles: **Stadium Loop** (3 vueltas), **Grand Prix Circuit** (5 vueltas) y **Colossus Speedway** (mundo de 240×120, 3 vueltas de curvas enormes).

## 🛠️ Tecnología
- 🦀 **Rust** (edición 2021), organizado como un workspace con 3 crates: `shared`, `server` y `client`.
- 🌐 **tokio** — servidor TCP asíncrono, tick de 30 Hz, salas, IA de bots e items.
- 🖥️ **ratatui** + **crossterm** — interfaz de terminal (TUI), renderizador Modo 7, HUD e input.
- 🔊 **rodio** — audio del cliente.
- 📦 **serde** / **serde_json** — protocolo JSON delimitado por líneas sobre TCP.
- 🎲 **rand**, **anyhow** — utilidades del servidor.

El crate `shared` contiene el protocolo, la geometría de las pistas y la **física del kart** (una única función `step_kart` que usan tanto el servidor como la predicción del cliente, para que todo concuerde).

## 📦 Parte de mi colección de juegos
Este es uno de mis juegos hobby. Forma parte de una colección de pequeños juegos que voy publicando por diversión. 🎮✨

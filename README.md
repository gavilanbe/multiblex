<div align="center">

# 🏎️ multiblex

```
   🏁  ╔═════════════════════════════╗
       ║   M U L T I B L E X         ║   🏎️💨   🏎️💨   🏎️💨
       ║   kart-racer · Modo 7 · TUI ║
   🏁  ╚═════════════════════════════╝
```

**Un kart-racer multijugador para la terminal, con cámara estilo Modo 7 de la SNES.**

![Rust](https://img.shields.io/badge/Rust-000000?style=flat-square&logo=rust&logoColor=white)
![Terminal](https://img.shields.io/badge/Terminal-1a1a1a?style=flat-square&logo=gnometerminal&logoColor=white)
![ratatui](https://img.shields.io/badge/ratatui-2b2b2b?style=flat-square)
![tokio](https://img.shields.io/badge/tokio-2b2b2b?style=flat-square)
![License](https://img.shields.io/badge/License-MIT-3da639?style=flat-square)

</div>

---

## Qué es esto

Un kart-racer multijugador online que corre dentro de tu terminal —como el Super Mario Kart de toda la vida, pero en texto—, escrito en Rust 🦀. Hasta 8 karts por sala (humanos + bots) compiten sobre un servidor TCP asíncrono con tick de 30 Hz, mientras el cliente renderiza la pista con una cámara **estilo Modo 7 de la SNES**: la pista plana se muestrea por scanline en perspectiva para que parezca 3D, con cielo, sol, sombras y karts como billboards, todo en pixel art de 24 bits usando medios bloques (`▀`). Incluye drift con mini-turbo, items, caparazones, campeonato por puntos, modo contrarreloj offline contra tu fantasma y predicción del lado del cliente para que la dirección se sienta instantánea.

## 🎮 Cómo se juega

Arranca el servidor en una terminal y conecta uno o más clientes desde otras. Cuando **todos los humanos pulsan Listo**, el lobby rellena la parrilla con bots y empieza la cuenta atrás. Derrapa para cargar boost (blanco → cian → naranja) y suéltalo para acelerar.

| Tecla                | Acción                                  |
|----------------------|-----------------------------------------|
| `↑` / `W`            | Acelerar                                |
| `↓` / `S`            | Frenar / marcha atrás                   |
| `←` `→` / `A` `D`    | Girar                                   |
| `X` (mantener)       | **Drift** — suelta para el mini-turbo   |
| `Espacio`            | Listo (lobby) / **usar item** (carrera) |
| `R`                  | Reaparecer en pista (si te atascas)     |
| `[` / `]` / `Tab`    | Elegir circuito (lobby)                 |
| `Q` / `Esc`          | Salir                                   |

Circuitos: **Stadium Loop** (3 vueltas), **Grand Prix Circuit** (5 vueltas) y **Colossus Speedway** (mundo de 240×120, 3 vueltas de curvas enormes).

## 🚀 Cómo ejecutar

Necesitas **Rust 1.75+** y una terminal con color de 24 bits (mínimo 60 columnas × 18 filas).

```bash
# Compilar el workspace — binarios en target/release/: multiblex-server y multiblex
cargo build --release

# 1) En una terminal: arranca el servidor (por defecto 0.0.0.0:4321)
cargo run --release -p multiblex-server
cargo run --release -p multiblex-server -- 0.0.0.0:9000 --bots hard   # bind + bots difíciles

# 2) En otra terminal: conéctate como jugador
cargo run --release -p multiblex-client -- --name Nahuel --server 127.0.0.1:4321

# Modo contrarreloj offline (sin servidor), contra tu fantasma
cargo run --release -p multiblex-client -- --practice --name Nahuel
```

También hay un `Makefile` con atajos: `make solo` (servidor en segundo plano + un cliente), `make easy`, `make practice`, `make build`.

## 🛠️ Bajo el capó

> **Nota:** multiblex es multijugador y necesita un servidor + uno o más clientes corriendo a la vez, así que no se captura bien en una sola terminal estática — por eso el hero de arriba es de texto. La gracia está en verlo en movimiento con dos terminales abiertas.

- 🦀 **Rust** (edición 2021), organizado como un workspace de 3 crates: `shared`, `server` y `client`.
- 🌐 [`tokio`](https://crates.io/crates/tokio) — servidor TCP asíncrono, tick de 30 Hz, salas, IA de bots e items.
- 🖥️ [`ratatui`](https://crates.io/crates/ratatui) + [`crossterm`](https://crates.io/crates/crossterm) — TUI, renderizador Modo 7, HUD e input (con protocolo de teclado Kitty cuando la terminal lo soporta).
- 🔊 [`rodio`](https://crates.io/crates/rodio) — audio del cliente.
- 📦 [`serde`](https://crates.io/crates/serde) / [`serde_json`](https://crates.io/crates/serde_json) — protocolo JSON delimitado por líneas sobre TCP.
- 🎲 [`rand`](https://crates.io/crates/rand), [`anyhow`](https://crates.io/crates/anyhow) — utilidades del servidor.

El crate `shared` contiene el protocolo, la geometría de las pistas y la **física del kart** (una única función `step_kart` usada tanto por el servidor como por la predicción del cliente, para que todo concuerde).

## 📦 Créditos

Hecho con cariño por [@gavilanbe](https://github.com/gavilanbe). Uno más de mi colección de pequeños juegos de terminal en Rust. 🏁

## 📄 Licencia

[MIT](LICENSE)

# multiblex

A multiplayer terminal kart-racer with a **SNES-style Mode 7 chase camera** —
the flat track is sampled per-scanline in perspective so it looks 3D, exactly
like Super Mario Kart on the SNES. Sky + sun + drop-shadowed kart billboards.
True-color half-block pixel art via [ratatui], tokio JSON-over-TCP server,
up to **4 racers** (humans + bots) on a stadium track.

```
                   🏁  multiblex racing  🏁
       ╭──────────────────────────────────────────────╮
       │      half-block pixel art · 30 Hz tick       │
       │       lap counter · live leaderboard         │
       │   bots fill empty slots · soft collisions    │
       ╰──────────────────────────────────────────────╯
```

## Requirements

- Rust 1.75+ (workspace was written against 1.93)
- A terminal that supports 24-bit color and at least **124 cols × 36 rows**.
  iTerm2, Alacritty, Kitty, WezTerm, modern Terminal.app and modern
  Windows Terminal all work.

## Build

```sh
cargo build --release
```

This produces two binaries in `target/release/`:

- `multiblex-server` — the game host
- `multiblex` — the player client (renamed from `multiblex-client`)

## Play

In one terminal, start the server (defaults to `0.0.0.0:4321`):

```sh
cargo run --release -p multiblex-server
# or with a custom bind:
cargo run --release -p multiblex-server -- 0.0.0.0:9000
```

In one or more other terminals, connect as a player:

```sh
cargo run --release -p multiblex-client -- --name Nahuel --server 127.0.0.1:4321
```

CLI flags:

| flag             | default            | meaning              |
|------------------|--------------------|----------------------|
| `--server / -s`  | `127.0.0.1:4321`   | host:port to connect |
| `--name / -n`    | `$USER`            | racer name (≤ 16ch)  |

Up to 4 humans can connect. When **all human players have pressed Ready**,
the lobby auto-fills the rest of the grid with bots and the countdown starts.

## Controls

| key                | action       |
|--------------------|--------------|
| `↑` / `W`          | throttle     |
| `↓` / `S`          | brake/reverse|
| `←` / `→` / `A`/`D`| steer        |
| `SPACE`            | ready (lobby)|
| `[` / `]` / `Tab`  | pick circuit (lobby)|
| `Q` / `Esc`        | quit         |

Drive on the gray asphalt — the green grass is much slower. In the lobby,
press `[` / `]` (or `Tab`) to pick the **circuit**:

- **Stadium Loop** — the original two-straights-and-two-corners oval, 3 laps.
- **Grand Prix Circuit** — a long, winding course of sweepers and esses on a
  narrower road, **5 laps** for real endurance.

Finish positions and lap times are shown at the end, then everyone goes back
to the lobby.

## Architecture

```
multiblex/
├── shared/   protocol types + track geometry (used by both server & client)
├── server/   tokio TCP host: 30 Hz tick, physics, bot AI, broadcasts state
└── client/   ratatui TUI: half-block renderer, HUD, input
```

- **Protocol**: line-delimited JSON over TCP.
  - `Client → Server`: `Join`, `Ready`, `Input`
  - `Server → Client`: `Welcome`, `Lobby`, `State`, `Finished`, `Bye`
- **Tick**: 30 Hz. Each tick the server simulates physics and broadcasts a
  full `State` snapshot — small (~1 KB per state with 4 karts), and trivial
  to keep clients in perfect sync.
- **Track**: each circuit is a *closed polyline centerline* (`Track`), built
  from a tiny `TrackId` that both binaries share — so geometry is never sent
  over the wire, only the id. `Track::info(pos) → (distance, along)` projects
  onto the loop; `point_at`/`forward_at`/`surface` derive everything else. The
  same `Track` powers server physics, bot AI and client rendering. Add a new
  circuit by writing one `Track::*()` constructor (see `Track::grand_prix`,
  a closed harmonic curve) and a `TrackId` variant.
- **Rendering**: each terminal cell uses the `▀` (upper-half block) glyph
  with foreground = top pixel, background = bottom pixel — giving 2× vertical
  resolution and a crisp 24-bit-color pixel look.
- **Mode 7 camera**: a chase camera floats `~4` world-units above the ground
  and `~5.5` units behind the player kart. For every screen row below the
  horizon, distance `z = h_cam · focal / (sy − horizon)` is computed once;
  each column then samples the top-down track texture at the world point
  reached by walking `z` forward + `xc` right of the camera. The world
  rotates with the player's heading, distance fog hides texture aliasing
  far away, and other karts are projected as scaled billboard sprites with
  drop-shadows and boost trails.

## Hacking

- Tweak the world in `shared/src/lib.rs` — track dimensions, road width,
  lap count, tick rate, player colors.
- Server physics constants live in `Game::simulate` (top of the function):
  `max_speed_road`, `accel`, `drag`, `brake_decel`, `turn_rate`.
- Want power-up boxes? Extend `Kart` with an item slot and add a
  `Boost`-style message — the `boost` field on `Kart` is already wired
  through to the speed cap and visual trail.

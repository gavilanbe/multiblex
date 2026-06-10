# multiblex

A multiplayer terminal kart-racer with a **SNES-style Mode 7 chase camera** —
the flat track is sampled per-scanline in perspective so it looks 3D, exactly
like Super Mario Kart on the SNES. Sky + sun + drop-shadowed kart billboards.
True-color half-block pixel art via [ratatui], tokio JSON-over-TCP server,
up to **8 racers** (humans + bots) per room.

```
                   🏁  multiblex racing  🏁
       ╭──────────────────────────────────────────────╮
       │   client-side prediction · 60 fps render     │
       │   drift + mini-turbo · items · ghost trials  │
       │   rooms · championship points · lap records  │
       ╰──────────────────────────────────────────────╯
```

## Requirements

- Rust 1.75+ (workspace was written against 1.93)
- A terminal with 24-bit color. The playfield now **scales to your terminal
  size** (minimum 60 cols × 18 rows; the bigger the window, the more pixels).
- For the best driving feel, a terminal that supports the **Kitty keyboard
  protocol** (kitty, WezTerm, foot, Ghostty, recent iTerm2): multiblex then
  gets real key press/release events instead of emulating "held" keys from
  key-repeat. It detects this automatically and falls back gracefully.

## Build

```sh
cargo build --release
```

This produces two binaries in `target/release/`:

- `multiblex-server` — the game host
- `multiblex` — the player client

## Play

In one terminal, start the server (defaults to `0.0.0.0:4321`):

```sh
cargo run --release -p multiblex-server
# custom bind + tougher bots:
cargo run --release -p multiblex-server -- 0.0.0.0:9000 --bots hard
```

In one or more other terminals, connect as a player:

```sh
cargo run --release -p multiblex-client -- --name Nahuel --server 127.0.0.1:4321
```

CLI flags (client):

| flag             | default            | meaning                          |
|------------------|--------------------|----------------------------------|
| `--server / -s`  | `127.0.0.1:4321`   | host:port to connect             |
| `--name / -n`    | `$USER`            | racer name (≤ 16ch)              |
| `--room / -r`    | main room          | room code — race only your group |
| `--practice / -p`| —                  | offline time trial vs your ghost |

Server flags: `[host:port]` and `--bots easy|normal|hard` (bot skill range).

Up to 8 humans can share a room. When **all humans have pressed Ready**, the
lobby auto-fills the grid with bots and the countdown starts. Bots have
individual skill levels and **rubber-band** to the leading human, so races
stay close at any level.

## Controls

| key                | action                              |
|--------------------|-------------------------------------|
| `↑` / `W`          | throttle                            |
| `↓` / `S`          | brake/reverse                       |
| `←` / `→` / `A`/`D`| steer                               |
| `X` (hold)         | **drift** — release for mini-turbo  |
| `SPACE`            | ready (lobby) / **use item** (race) |
| `R`                | respawn on the track (when stuck)   |
| `[` / `]` / `Tab`  | pick circuit (lobby)                |
| `Q` / `Esc`        | quit                                |

### Drifting

Hold `X` while steering to lock into a powerslide: the kart turns harder into
the corner while the velocity lags the nose (the classic outward slide).
Sparks at the rear wheels show the charge tier — **white → cyan → orange**.
Release to cash the mini-turbo: cyan ≈ 0.6 s of boost, orange ≈ 1.3 s.
Drop below ~11 speed and the drift scrubs off, cashing whatever you earned.

## Modes

- **Race** (online): items, collisions, 8 karts. Finishing positions award
  championship points (10-8-6-5-4-3-2-1) accumulated across races in the
  session and shown on the results screen, together with the race's fastest
  lap. All-time **best-lap records** per track (humans only) persist on the
  server in `multiblex-records.json` — beat one and the results say so.
- **Time trial** (`--practice`, offline): no server needed. Your best full
  run per circuit is saved as a **ghost** under `~/.multiblex/` and replayed
  as a white kart to race against. Per-lap splits on the results panel.

Circuits (pick with `[` / `]` in any lobby):

- **Stadium Loop** — two straights + two semicircles, 3 laps.
- **Grand Prix Circuit** — long winding course on a narrower road, 5 laps.
- **Colossus Speedway** — a 240×120 world (4× the classic map) with a
  434-unit lap of huge sweepers you can hold a drift through, 3 laps.

## Architecture

```
multiblex/
├── shared/   protocol + track geometry + KART PHYSICS (one step fn for both)
├── server/   tokio TCP host: 30 Hz tick, rooms, bot AI, items, records
└── client/   ratatui TUI: Mode 7 renderer, prediction, HUD, input, audio
```

- **Protocol**: line-delimited JSON over TCP.
  - `Client → Server`: `Join{name,room}`, `Ready`, `Input`, `UseItem`,
    `Respawn`, `SelectTrack`
  - `Server → Client`: `Welcome`, `Lobby`, `State`, `Finished`, `Bye`
- **Netcode**: the server ticks at 30 Hz, but the client renders at ~60 fps:
  - the **local kart is predicted** every frame with the *same* `step_kart`
    physics the server runs (it lives in `shared/`), then gently reconciled
    toward the authoritative state — steering feels instant;
  - **rivals interpolate** between the last two snapshots; shells extrapolate
    along their velocity.
- **Input**: with the Kitty keyboard protocol the client knows exactly when
  you press and release each key. Without it, a key counts as held for 140 ms
  after its last repeat event (the old behavior).
- **Rooms**: every `Join` carries a room code; each room is an independent
  `Game` (lobby, race, points). Empty rooms are pruned.
- **Track**: each circuit is a *closed polyline centerline* (`Track`) built
  from a tiny `TrackId` both binaries share — geometry never goes over the
  wire. Every track also defines its own **world size** (physics bounds,
  texture and minimap follow it), which is how Colossus gets a 240×120 map.
  `Track::info(pos) → (distance, along)` projects onto the loop;
  `point_at`/`forward_at`/`surface` derive everything else. Add a circuit by
  writing one `Track::*()` constructor and a `TrackId` variant — the geometry
  tests (`cargo test -p multiblex-shared`) check it stays in bounds and never
  self-overlaps.
- **Rendering**: each terminal cell uses the `▀` half-block glyph (fg = top
  pixel, bg = bottom pixel) for 2× vertical resolution. The pixel canvas is
  sized to the terminal (capped at 360×220) and the whole HUD scales with it.
  The top-down track texture is baked at **3× supersampling** and sampled
  bilinearly by the Mode 7 scanline loop, so kerbs stay crisp up close.
- **Mode 7 camera**: a chase camera floats ~4 units above and ~5.5 behind the
  kart (stretching slightly with speed), with the heading smoothed so corners
  swing naturally. For every screen row below the horizon, distance
  `z = h_cam · focal / (sy − horizon)` is computed once; each column samples
  the track texture at the world point `z` forward + `xc` right of the
  camera. Distance fog hides far-away aliasing; karts are scaled billboards
  with drop-shadows, lean skew, boost trails and drift sparks.

## Hacking

- World + physics constants live in `shared/src/lib.rs` (`MAX_SPEED_ROAD`,
  `TURN_RATE`, the `DRIFT_*` family…). Change them once and the server
  simulation, the client prediction and practice mode all agree.
- Bot behavior is in `server/src/main.rs` (`compute_bot_inputs` + the
  rubber-band block in `simulate`).
- Want a new item? Add a variant to `Item`, a case in `use_item`, an icon in
  the client, and odds in `pick_item`.

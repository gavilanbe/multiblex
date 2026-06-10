mod audio;

use anyhow::{anyhow, Result};
use audio::Audio;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use multiblex_shared::*;
use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Widget, Wrap},
    Frame, Terminal,
};
use std::collections::HashMap;
use std::io::{stdout, Stdout};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

const KEY_HOLD_MS: u64 = 140;

#[derive(Clone)]
struct AppState {
    you: Option<u32>,
    race_state: RaceState,
    countdown: f32,
    time: f32,
    karts: Vec<Kart>,
    item_boxes: Vec<ItemBox>,
    bananas: Vec<Banana>,
    shells: Vec<Shell>,
    lightning_flash: f32,
    lobby_names: Vec<String>,
    lobby_ready: Vec<bool>,
    track: TrackId,
    results: Option<Vec<RaceResult>>,
    server_msg: Option<String>,
    connected: bool,
}

impl AppState {
    fn new() -> Self {
        Self {
            you: None,
            race_state: RaceState::Waiting,
            countdown: 0.0,
            time: 0.0,
            karts: vec![],
            item_boxes: vec![],
            bananas: vec![],
            shells: vec![],
            lightning_flash: 0.0,
            lobby_names: vec![],
            lobby_ready: vec![],
            track: TrackId::default(),
            results: None,
            server_msg: None,
            connected: false,
        }
    }
    fn my_kart(&self) -> Option<&Kart> {
        let me = self.you?;
        self.karts.iter().find(|k| k.id == me)
    }
}

struct Input {
    last_throttle: Option<Instant>,
    last_brake: Option<Instant>,
    last_left: Option<Instant>,
    last_right: Option<Instant>,
}

impl Input {
    fn new() -> Self {
        Self {
            last_throttle: None,
            last_brake: None,
            last_left: None,
            last_right: None,
        }
    }
    fn mark(&mut self, key: KeyCode) {
        let now = Instant::now();
        match key {
            KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('W') => self.last_throttle = Some(now),
            KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('S') => self.last_brake = Some(now),
            KeyCode::Left | KeyCode::Char('a') | KeyCode::Char('A') => self.last_left = Some(now),
            KeyCode::Right | KeyCode::Char('d') | KeyCode::Char('D') => self.last_right = Some(now),
            _ => {}
        }
    }
    fn snapshot(&self) -> InputState {
        let now = Instant::now();
        let live = |t: Option<Instant>| match t {
            Some(t) => now.duration_since(t) < Duration::from_millis(KEY_HOLD_MS),
            None => false,
        };
        InputState {
            throttle: live(self.last_throttle),
            brake: live(self.last_brake),
            left: live(self.last_left),
            right: live(self.last_right),
        }
    }
}

// -------- Track pixel cache --------

#[derive(Clone, Copy)]
struct RGB(u8, u8, u8);

impl RGB {
    fn to_color(self) -> Color {
        Color::Rgb(self.0, self.1, self.2)
    }
    fn mix(self, o: RGB, t: f32) -> RGB {
        let lerp = |a: u8, b: u8| ((a as f32) * (1.0 - t) + (b as f32) * t).round() as u8;
        RGB(lerp(self.0, o.0), lerp(self.1, o.1), lerp(self.2, o.2))
    }
}

fn hash_noise(x: i32, y: i32) -> u32 {
    let mut h: u32 = (x as u32).wrapping_mul(0x9E3779B1);
    h ^= (y as u32).wrapping_mul(0x85EBCA77);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2AE3D);
    h ^ (h >> 16)
}

fn grass_color(x: i32, y: i32) -> RGB {
    let n = hash_noise(x, y) % 7;
    match n {
        0 => RGB(36, 116, 44),
        1 => RGB(28, 100, 36),
        2 => RGB(46, 130, 56),
        3 => RGB(58, 142, 64),
        4 => RGB(40, 122, 48),
        5 => RGB(32, 108, 40),
        _ => RGB(50, 138, 60),
    }
}

fn road_color(x: i32, y: i32, d: f32, along: f32) -> RGB {
    // Subtle gray with darker tire grooves and a dashed yellow center line.
    let base = RGB(78, 74, 84);
    let dark = RGB(62, 58, 68);
    let noise = (hash_noise(x, y) % 9) as f32 / 9.0;
    let mixed = base.mix(dark, noise * 0.4);
    // Yellow center dash near d ≈ 0, dashed by along.
    let dashed = ((along * 0.7).floor() as i32).rem_euclid(4) < 2;
    if d.abs() < 0.55 && dashed {
        return RGB(252, 220, 60);
    }
    mixed
}

fn edge_color(_x: i32, _y: i32, along: f32) -> RGB {
    // Red / white kerb stripes
    let stripe = ((along * 0.8).floor() as i32).rem_euclid(2);
    if stripe == 0 {
        RGB(220, 40, 50)
    } else {
        RGB(245, 245, 248)
    }
}

fn finish_color(d: f32, along: f32) -> RGB {
    // Checkered finish line — used only when along is within first ~1.5 units
    let a = (along * 1.6).floor() as i32;
    let b = (d * 1.4).floor() as i32;
    if (a + b).rem_euclid(2) == 0 {
        RGB(245, 245, 245)
    } else {
        RGB(20, 20, 25)
    }
}

fn build_track_pixels(track: &Track) -> Vec<RGB> {
    let w = GAME_W as usize;
    let h = GAME_H as usize;
    let mut buf = vec![RGB(0, 0, 0); w * h];
    let total = track.total_length();
    for y in 0..h {
        for x in 0..w {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let (d, along) = track.info(p);
            let surface = if d <= track.road_half {
                Surface::Road
            } else if d <= track.edge_half {
                Surface::Edge
            } else {
                Surface::Grass
            };
            let mut color = match surface {
                Surface::Grass => grass_color(x as i32, y as i32),
                Surface::Edge => edge_color(x as i32, y as i32, along),
                Surface::Road => road_color(x as i32, y as i32, d, along),
            };
            if surface == Surface::Road {
                let line_a = along.rem_euclid(total);
                if line_a < 1.6 {
                    color = finish_color(d, line_a);
                }
            }
            buf[y * w + x] = color;
        }
    }
    buf
}

// -------- Camera (Mode 7) --------
//
// Chase camera positioned `chase_dist` behind the player kart, at `height`
// world-units above the ground, looking forward along the kart's heading.
// The horizon sits at a fixed pixel row in the rendered screen; everything
// below it is the ground plane sampled in perspective; everything above is
// sky. This is the same technique SNES Mode 7 used per-scanline.

struct Camera {
    pos: Vec2,
    angle: f32,
    height: f32,
    focal: f32,
    horizon_y: f32,
    screen_w: i32,
    screen_h: i32,
}

impl Camera {
    fn for_kart(k: &Kart) -> Self {
        let chase = 5.5;
        let pos = Vec2::new(
            k.pos.x - chase * k.angle.cos(),
            k.pos.y - chase * k.angle.sin(),
        );
        Self {
            pos,
            angle: k.angle,
            height: 4.0,
            focal: 40.0,
            horizon_y: 20.0,
            screen_w: GAME_W as i32,
            screen_h: GAME_H as i32,
        }
    }
    fn lobby_default(track: &Track) -> Self {
        // Sit just behind the start line, looking down the track's forward heading.
        let chase = 5.5;
        let pos = Vec2::new(
            track.start.x - chase * track.start_angle.cos(),
            track.start.y - chase * track.start_angle.sin(),
        );
        Self {
            pos,
            angle: track.start_angle,
            height: 4.0,
            focal: 40.0,
            horizon_y: 20.0,
            screen_w: GAME_W as i32,
            screen_h: GAME_H as i32,
        }
    }
    fn project(&self, w: Vec2) -> Option<(f32, f32, f32)> {
        let dx = w.x - self.pos.x;
        let dy = w.y - self.pos.y;
        let c = self.angle.cos();
        let s = self.angle.sin();
        let z = dx * c + dy * s;
        if z <= 0.35 {
            return None;
        }
        let xc = -dx * s + dy * c;
        let sx = self.screen_w as f32 / 2.0 + xc * self.focal / z;
        let sy = self.horizon_y + self.height * self.focal / z;
        Some((sx, sy, z))
    }
}

fn sky_color(sx: i32, sy: i32, horizon_y: i32) -> RGB {
    let t = (sy as f32 / horizon_y.max(1) as f32).clamp(0.0, 1.0);
    let top = RGB(20, 38, 92);
    let mid = RGB(78, 132, 210);
    let horiz = RGB(225, 195, 165);
    let c = if t < 0.55 {
        top.mix(mid, t / 0.55)
    } else {
        mid.mix(horiz, ((t - 0.55) / 0.45).clamp(0.0, 1.0))
    };
    // Sparse, deterministic clouds (mid-altitude only).
    let n = hash_noise(sx, sy);
    if t > 0.18 && t < 0.55 && (n % 137) < 2 {
        return RGB(244, 246, 250);
    }
    // A single warm sun blob on the right side, only visible high up.
    if t < 0.4 {
        let sun_x = 92.0;
        let sun_y = 6.0;
        let dx = sx as f32 - sun_x;
        let dy = sy as f32 - sun_y;
        let r = (dx * dx + dy * dy).sqrt();
        if r < 3.5 {
            let glow = (1.0 - r / 3.5).clamp(0.0, 1.0);
            return c.mix(RGB(255, 230, 150), glow * 0.85);
        }
    }
    c
}

fn fog_color() -> RGB { RGB(195, 198, 215) }
fn off_map() -> RGB { RGB(18, 42, 22) }

// -------- Pixel font (5×7 chunky glyphs, like SNES HUD text) --------

const GLYPH_W: i32 = 5;
const GLYPH_H: i32 = 7;

fn glyph(ch: char) -> Option<[u8; 7]> {
    Some(match ch.to_ascii_uppercase() {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b11110, 0b00001, 0b00001, 0b00010, 0b01100, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10011, 0b10001, 0b10001, 0b01110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10001, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b01010],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '?' => [0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100],
        '/' => [0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100],
        ':' => [0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000],
        '-' => [0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000],
        ' ' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000],
        _ => return None,
    })
}

fn text_width(text: &str, scale: i32) -> i32 {
    let n = text.chars().count() as i32;
    if n == 0 {
        0
    } else {
        (GLYPH_W + 1) * scale * n - scale
    }
}

// -------- Item icons (7×7 pixel-art glyphs for the HUD slot) --------
//
// Each icon is a 7-row pattern of bytes. Color codes:
//   '.' transparent (no draw)
//   'R' bright red       'r' dark red
//   'W' bright white     'w' shaded white
//   'Y' bright yellow    'y' shaded yellow
//   'G' bright green     'g' dark green
//   'B' light blue
//   'K' near-black

type Icon = &'static [&'static [u8]];

const ICON_MUSHROOM: Icon = &[
    b"..RRR..",
    b".RRRRR.",
    b"RWRRRWR",
    b"RRRRRRR",
    b".WWWWW.",
    b".WWWWW.",
    b"..WWW..",
];

const ICON_BANANA: Icon = &[
    b".....YY",
    b"....YYy",
    b"...YYy.",
    b"..YYy..",
    b".YYy...",
    b"YYy....",
    b"yy.....",
];

const ICON_SHELL: Icon = &[
    b"..GGG..",
    b".GgGgG.",
    b"GGGGGGG",
    b"WWWWWWW",
    b"GGGgGGG",
    b".GGGGG.",
    b"..GGG..",
];

const ICON_STAR: Icon = &[
    b"...Y...",
    b"..YYY..",
    b"YYYYYYY",
    b".YYYYY.",
    b"..YYY..",
    b".YY.YY.",
    b".Y...Y.",
];

const ICON_LIGHTNING: Icon = &[
    b"...YYY.",
    b"..YYY..",
    b".YYY...",
    b"YYYYYY.",
    b"...YY..",
    b"..YY...",
    b".YY....",
];

fn icon_color(c: u8) -> Option<RGB> {
    Some(match c {
        b'R' => RGB(248, 70, 60),
        b'r' => RGB(170, 30, 25),
        b'W' => RGB(248, 248, 252),
        b'w' => RGB(190, 190, 200),
        b'Y' => RGB(252, 220, 60),
        b'y' => RGB(180, 140, 30),
        b'G' => RGB(82, 218, 92),
        b'g' => RGB(34, 130, 50),
        b'B' => RGB(120, 180, 250),
        b'K' => RGB(20, 20, 30),
        _ => return None,
    })
}

// -------- Pixel canvas widget (half-block renderer) --------

struct PixelCanvas {
    pixels: Vec<RGB>, // GAME_W * GAME_H, row-major
}

impl PixelCanvas {
    fn blank() -> Self {
        Self {
            pixels: vec![RGB(0, 0, 0); (GAME_W as usize) * (GAME_H as usize)],
        }
    }
    fn put(&mut self, x: i32, y: i32, c: RGB) {
        if x < 0 || y < 0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= GAME_W as usize || y >= GAME_H as usize {
            return;
        }
        self.pixels[y * GAME_W as usize + x] = c;
    }
    fn get(&self, x: i32, y: i32) -> RGB {
        if x < 0 || y < 0 || x >= GAME_W as i32 || y >= GAME_H as i32 {
            return RGB(0, 0, 0);
        }
        self.pixels[y as usize * GAME_W as usize + x as usize]
    }

    fn sample_track_bilinear(track: &[RGB], wx: f32, wy: f32) -> RGB {
        // Bilinear interpolation with edge clamping (preserves softer kerbs at distance).
        let max_x = (GAME_W as i32 - 1).max(0);
        let max_y = (GAME_H as i32 - 1).max(0);
        let ix = (wx.floor() as i32).clamp(0, max_x);
        let iy = (wy.floor() as i32).clamp(0, max_y);
        let ix1 = (ix + 1).min(max_x);
        let iy1 = (iy + 1).min(max_y);
        let fx = (wx - ix as f32).clamp(0.0, 1.0);
        let fy = (wy - iy as f32).clamp(0.0, 1.0);
        let w_usize = GAME_W as usize;
        let c00 = track[iy as usize * w_usize + ix as usize];
        let c10 = track[iy as usize * w_usize + ix1 as usize];
        let c01 = track[iy1 as usize * w_usize + ix as usize];
        let c11 = track[iy1 as usize * w_usize + ix1 as usize];
        let top = c00.mix(c10, fx);
        let bot = c01.mix(c11, fx);
        top.mix(bot, fy)
    }

    /// Render the ground plane in Mode 7 perspective + the sky above the horizon.
    fn render_mode7(&mut self, track: &[RGB], cam: &Camera) {
        let w = cam.screen_w;
        let h = cam.screen_h;
        let horizon = cam.horizon_y as i32;
        let c = cam.angle.cos();
        let s = cam.angle.sin();
        // Mountain ridge sits in the band [horizon-6, horizon] and pans with cam angle
        // for a cheap parallax effect.
        let mountain_band: i32 = 6;
        let pan = cam.angle * 80.0;
        for sy in 0..h {
            if sy < horizon {
                for sx in 0..w {
                    let mut col = sky_color(sx, sy, horizon);
                    // Mountain test: build a ridge height function of sx (offset by pan)
                    // and check whether this pixel is below it.
                    if sy >= horizon - mountain_band {
                        let u = sx as f32 + pan;
                        let ridge = ((u * 0.18).sin() * 1.8
                            + (u * 0.07).cos() * 2.4
                            + (u * 0.31).sin() * 0.9)
                            .max(0.0);
                        let ridge_top = horizon as f32 - 2.0 - ridge;
                        if (sy as f32) >= ridge_top {
                            let t = (sy as f32 - ridge_top) / (mountain_band as f32);
                            let near = RGB(52, 46, 92);
                            let far = RGB(110, 108, 158);
                            col = far.mix(near, t.clamp(0.0, 1.0));
                        }
                    }
                    self.put(sx, sy, col);
                }
                continue;
            }
            let py = sy as f32 - cam.horizon_y;
            if py <= 0.5 {
                for sx in 0..w {
                    self.put(sx, sy, sky_color(sx, sy, horizon));
                }
                continue;
            }
            let z = cam.height * cam.focal / py;
            let fog = (z / 65.0).clamp(0.0, 0.6);
            let inv_focal = z / cam.focal;
            let half_w = w as f32 / 2.0;
            for sx in 0..w {
                let xc = (sx as f32 - half_w) * inv_focal;
                let wx = cam.pos.x + z * c - xc * s;
                let wy = cam.pos.y + z * s + xc * c;
                let base = if wx < -0.5 || wy < -0.5 || wx >= GAME_W + 0.5 || wy >= GAME_H + 0.5 {
                    off_map()
                } else {
                    // Bilinear filter softens distance shimmer.
                    Self::sample_track_bilinear(track, wx, wy)
                };
                let lit = base.mix(fog_color(), fog);
                self.put(sx, sy, lit);
            }
        }
    }

    /// Floating item boxes (the `?` cubes from Mario Kart) — billboards that float
    /// slightly above the road, scaled by distance, only if active. The `?` glyph
    /// cycles through a rainbow palette at ~3 Hz like SMK's chromatic flash.
    fn render_item_boxes(&mut self, boxes: &[ItemBox], cam: &Camera, t: f32) {
        let mut proj: Vec<(usize, f32, f32, f32)> = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.active)
            .filter_map(|(i, b)| {
                let (sx, sy, z) = cam.project(b.pos)?;
                if z > 70.0 { return None; }
                Some((i, sx, sy, z))
            })
            .collect();
        proj.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        let rainbow: [RGB; 6] = [
            RGB(252, 220, 60),  // gold
            RGB(245, 90, 90),   // red
            RGB(120, 230, 110), // green
            RGB(120, 180, 250), // blue
            RGB(220, 130, 230), // magenta
            RGB(245, 245, 250), // white
        ];
        for (i, sx, sy, z) in proj {
            let id = boxes[i].id;
            let s = (cam.focal / z).clamp(0.5, 12.0);
            // Big and clamped so far-away boxes never shrink to a single dot.
            let half = ((2.3 * s).round() as i32).clamp(4, 9);
            let bob = (t * 2.2 + id as f32 * 0.5).sin() * (s * 0.18);
            let cx = sx.round() as i32;
            let cy = (sy + bob).round() as i32 - half - 2;
            let phase = (((t * 3.0) as i32) + id as i32) as usize % rainbow.len();
            let glyph_color = rainbow[phase];
            let pulse = (t * 4.0 + id as f32).sin() * 0.5 + 0.5;

            // Radar ring on the ground UNDER the box — a glowing circle that
            // says "pickup right here". Drawn first so the box covers the top.
            let ring_y = sy.round() as i32 + 1;
            let ring_r = ((half + 2) as f32 * 0.9).round() as i32;
            for ang_deg in (0..360).step_by(6) {
                let ang = (ang_deg as f32).to_radians();
                let rx = cx + (ang.cos() * ring_r as f32).round() as i32;
                let ry = ring_y + ((ang.sin() * 0.45) * ring_r as f32).round() as i32; // squashed
                let cur = self.get(rx, ry);
                self.put(rx, ry, cur.mix(glyph_color, 0.45 + 0.35 * pulse));
            }

            // Beam of light: tall column from very top of canvas down to the box.
            // 3 columns wide for the brightest pixels — almost impossible to miss.
            let beam_top = 2;
            let beam_bottom = cy - half;
            let span = (beam_bottom - beam_top).max(1) as f32;
            for y in beam_top..beam_bottom {
                let height_frac = (beam_bottom - y) as f32 / span;
                let alpha = 0.85 * (1.0 - height_frac * 0.5).max(0.0) * (0.55 + 0.45 * pulse);
                let cur = self.get(cx, y);
                self.put(cx, y, cur.mix(RGB(255, 245, 130), alpha));
                let side = alpha * 0.55;
                let curl = self.get(cx - 1, y);
                let curr = self.get(cx + 1, y);
                self.put(cx - 1, y, curl.mix(RGB(255, 245, 130), side));
                self.put(cx + 1, y, curr.mix(RGB(255, 245, 130), side));
                let edge = alpha * 0.25;
                let cur2l = self.get(cx - 2, y);
                let cur2r = self.get(cx + 2, y);
                self.put(cx - 2, y, cur2l.mix(RGB(255, 245, 130), edge));
                self.put(cx + 2, y, cur2r.mix(RGB(255, 245, 130), edge));
            }

            // High-contrast cube: jet-black outer ring + bright white body + gold
            // inner ring + the rainbow `?` glyph in the very center. Maximum pop.
            let outline = RGB(8, 8, 14);
            let body = RGB(248, 248, 252);
            let inner_ring = RGB(252, 220, 70);
            for dy in -half..=half {
                for dx in -half..=half {
                    let on_outer = dx.abs() == half || dy.abs() == half;
                    let on_inner = (dx.abs() == half - 1 || dy.abs() == half - 1) && half >= 3;
                    let c = if on_outer {
                        outline
                    } else if on_inner {
                        inner_ring
                    } else {
                        body
                    };
                    self.put(cx + dx, cy + dy, c);
                }
            }

            // Strongly pulsing halo ring just outside the box.
            let halo_r = half + 1;
            for dy in -halo_r..=halo_r {
                for dx in -halo_r..=halo_r {
                    let on_ring = dx.abs() == halo_r || dy.abs() == halo_r;
                    if on_ring {
                        let cur = self.get(cx + dx, cy + dy);
                        self.put(cx + dx, cy + dy, cur.mix(glyph_color, 0.55 * pulse));
                    }
                }
            }

            // Rainbow `?` in the middle (always visible since min half is 4).
            let qx = cx - text_width("?", 1) / 2;
            let qy = cy - 3;
            self.draw_text(qx, qy, "?", glyph_color, Some(RGB(70, 55, 0)), 1);

            // Drop-shadow ellipse on the ground beneath the box.
            let shadow_y = sy.round() as i32 + 2;
            for dx in -half..=half {
                let cur = self.get(cx + dx, shadow_y);
                self.put(cx + dx, shadow_y, cur.mix(RGB(0, 0, 0), 0.55));
            }
        }
    }

    /// Expanding rings + sparkles at recently-picked-up item-box positions.
    /// `bursts` is a list of (world_pos, started_game_time); duration ~0.6s.
    fn render_pickup_bursts(&mut self, bursts: &[(Vec2, f32)], cam: &Camera, time: f32) {
        for (pos, t_start) in bursts {
            let age = time - t_start;
            if age < 0.0 || age > 0.6 {
                continue;
            }
            let Some((sx, sy, z)) = cam.project(*pos) else { continue; };
            let s = (cam.focal / z).clamp(0.5, 12.0);
            let alpha = (1.0 - age / 0.6).clamp(0.0, 1.0);
            let cx = sx.round() as i32;
            // Anchor the burst at where the floating box lived (slightly above ground).
            let cy = sy.round() as i32 - (1.5 * s).round() as i32;
            // Two rings: bright inner + tinted outer, both expanding with age.
            let r_inner = ((age * 18.0) * (s * 0.18)).round().max(1.0) as i32;
            let r_outer = r_inner + 1;
            for ang_deg in (0..360).step_by(8) {
                let ang = (ang_deg as f32).to_radians();
                let cos = ang.cos();
                let sin = ang.sin();
                let ix = cx + (cos * r_inner as f32).round() as i32;
                let iy = cy + (sin * r_inner as f32).round() as i32;
                let ox = cx + (cos * r_outer as f32).round() as i32;
                let oy = cy + (sin * r_outer as f32).round() as i32;
                let cur_i = self.get(ix, iy);
                let cur_o = self.get(ox, oy);
                self.put(ix, iy, cur_i.mix(RGB(255, 255, 240), alpha));
                self.put(ox, oy, cur_o.mix(RGB(252, 220, 60), alpha * 0.65));
            }
            // Sparkle particles drifting outward.
            let sparkle_dist = age * 14.0 * s.max(1.0) * 0.18;
            for k in 0..6 {
                let ang = (k as f32 / 6.0) * std::f32::consts::TAU + age * 5.5;
                let px = cx + (ang.cos() * sparkle_dist).round() as i32;
                let py = cy + (ang.sin() * sparkle_dist).round() as i32;
                if alpha > 0.15 {
                    self.put(px, py, RGB(255, 240, 100));
                }
            }
        }
    }

    /// Green shells — round green sprites with a white highlight, bobbing slightly
    /// to feel like they're spinning.
    fn render_shells(&mut self, shells: &[Shell], cam: &Camera, t: f32) {
        let mut proj: Vec<(usize, f32, f32, f32)> = shells
            .iter()
            .enumerate()
            .filter_map(|(i, sh)| {
                let (sx, sy, z) = cam.project(sh.pos)?;
                if z > 70.0 {
                    return None;
                }
                Some((i, sx, sy, z))
            })
            .collect();
        proj.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        for (i, sx, sy, z) in proj {
            let sh = &shells[i];
            let s = (cam.focal / z).clamp(0.6, 10.0);
            let r = (0.55 * s).round().max(1.0) as i32;
            let cx = sx.round() as i32;
            let spin = (t * 9.0 + sh.id as f32 * 0.7).sin() * (s * 0.18);
            let cy = sy.round() as i32 - r - 1 + spin.round() as i32;
            let body = RGB(56, 192, 70);
            let dark = RGB(20, 110, 30);
            let light = RGB(160, 240, 150);
            for dy in -r..=r {
                for dx in -r..=r {
                    let rx = dx as f32 / r as f32;
                    let ry = dy as f32 / r as f32;
                    if rx * rx + ry * ry <= 1.0 {
                        let c = if dy < 0 && (rx * rx + ry * ry) < 0.45 {
                            light
                        } else if dy > r / 2 {
                            dark
                        } else {
                            body
                        };
                        self.put(cx + dx, cy + dy, c);
                    }
                }
            }
            // Equator stripe (shell band).
            for dx in -r..=r {
                let dist = (dx as f32 / r as f32).abs();
                if dist < 1.0 {
                    self.put(cx + dx, cy, RGB(245, 245, 250));
                }
            }
            // Shadow on the ground at the original sy.
            let shadow_y = sy.round() as i32 + 1;
            for dx in -r..=r {
                let cur = self.get(cx + dx, shadow_y);
                self.put(cx + dx, shadow_y, cur.mix(RGB(0, 0, 0), 0.4));
            }
        }
    }

    /// Bananas on the track — small yellow sprites laying on the road.
    fn render_bananas(&mut self, bananas: &[Banana], cam: &Camera) {
        let mut proj: Vec<(f32, f32, f32)> = bananas
            .iter()
            .filter_map(|b| {
                let (sx, sy, z) = cam.project(b.pos)?;
                if z > 70.0 { return None; }
                Some((sx, sy, z))
            })
            .collect();
        proj.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
        for (sx, sy, z) in proj {
            let s = (cam.focal / z).clamp(0.5, 9.0);
            let hw = (0.7 * s).round().max(1.0) as i32;
            let hh = (0.3 * s).round().max(1.0) as i32;
            let cx = sx.round() as i32;
            let cy = sy.round() as i32;
            let yellow = RGB(250, 215, 70);
            let dark = RGB(160, 120, 30);
            for dy in -hh..=hh {
                for dx in -hw..=hw {
                    let rx = dx as f32 / hw as f32;
                    let ry = dy as f32 / hh as f32;
                    if rx * rx + ry * ry <= 1.0 {
                        let c = if dy < 0 { yellow } else { yellow.mix(dark, 0.4) };
                        self.put(cx + dx, cy + dy, c);
                    }
                }
            }
        }
    }

    /// Project karts into screen space and draw them as scaled billboards.
    /// `lean_for` maps kart_id → angular velocity (rad/sec); used to skew sprites.
    fn render_sprites(
        &mut self,
        karts: &[Kart],
        cam: &Camera,
        you: Option<u32>,
        lean_for: &std::collections::HashMap<u32, f32>,
    ) {
        let mut proj: Vec<(usize, f32, f32, f32)> = karts
            .iter()
            .enumerate()
            .filter_map(|(i, k)| {
                let (sx, sy, z) = cam.project(k.pos)?;
                if z > 90.0 { return None; }
                Some((i, sx, sy, z))
            })
            .collect();
        // Painter's algorithm: far karts first, near karts on top.
        proj.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));

        for (i, sx, sy, z) in proj {
            let k = &karts[i];
            let omega = lean_for.get(&k.id).copied().unwrap_or(0.0).clamp(-1.4, 1.4);
            let s = (cam.focal / z).clamp(0.6, 14.0);
            // Star buff: cycle the kart through the palette ~10 times/sec.
            let starred = k.star > 0.0;
            let star_phase = (k.star * 10.0) as u8;
            let color_idx_eff = if starred {
                (k.color_idx.wrapping_add(star_phase)) % 8
            } else {
                k.color_idx
            };
            let (r, g, b) = color_for(color_idx_eff);
            let body = RGB(r, g, b);
            let dark = RGB(
                (r as u16 * 55 / 100) as u8,
                (g as u16 * 55 / 100) as u8,
                (b as u16 * 55 / 100) as u8,
            );
            let bright = RGB(
                r.saturating_add(45),
                g.saturating_add(45),
                b.saturating_add(45),
            );
            // Kart silhouette: a rounded rectangle body + two wheels + a tiny driver head.
            let body_hw = ((1.1 * s).round() as i32).max(1);
            let body_hh = ((0.55 * s).round() as i32).max(1);
            let wheel_w = ((0.35 * s).round() as i32).max(1);
            let wheel_h = ((0.40 * s).round() as i32).max(1);
            let head_hw = ((0.45 * s).round() as i32).max(1);
            let head_hh = ((0.25 * s).round() as i32).max(1);
            let cx = sx.round() as i32;
            let cy = sy.round() as i32;

            // Drop-shadow ellipse on the ground (slightly wider than the kart).
            let sw = body_hw + wheel_w;
            let sh = (body_hh / 2).max(1);
            let sy_shadow = cy + body_hh + 1;
            for dy in -sh..=sh {
                for dx in -sw..=sw {
                    let rx = dx as f32 / sw as f32;
                    let ry = dy as f32 / sh.max(1) as f32;
                    if rx * rx + ry * ry <= 1.0 {
                        let g = self.get(cx + dx, sy_shadow + dy);
                        self.put(cx + dx, sy_shadow + dy, g.mix(RGB(6, 14, 10), 0.55));
                    }
                }
            }

            // Wheels (always black) — drawn FIRST so the body slightly overlaps them.
            for dy in -wheel_h..=wheel_h {
                for dx in 0..wheel_w {
                    self.put(cx - body_hw - dx, cy + dy, RGB(14, 14, 22));
                    self.put(cx + body_hw + dx, cy + dy, RGB(14, 14, 22));
                }
            }

            // Body: rounded rectangle with vertical shading + lean skew.
            let max_skew = (s * 0.4).round() as i32;
            for dy in -body_hh..=body_hh {
                let t = (dy as f32 / body_hh as f32 + 1.0) * 0.5; // 0 top → 1 bottom
                let skew = (-omega * (1.0 - t) * 2.0 * (max_skew as f32)).round() as i32;
                for dx in -body_hw..=body_hw {
                    // Corner rounding: drop the 4 corner pixels if the kart is big enough.
                    let corner = dx.abs() == body_hw && dy.abs() == body_hh && s > 2.0;
                    if corner {
                        continue;
                    }
                    let c = if t < 0.4 {
                        body.mix(bright, (0.4 - t) * 1.2)
                    } else {
                        body.mix(dark, ((t - 0.4) / 0.6) * 0.55)
                    };
                    self.put(cx + dx + skew, cy + dy, c);
                }
            }

            // Tail lights — small red dots at the bottom corners (visible from behind).
            if s > 2.4 {
                let red = RGB(245, 70, 50);
                self.put(cx - body_hw + 1, cy + body_hh, red);
                self.put(cx + body_hw - 1, cy + body_hh, red);
            }
            // Spoiler bar — single-row dark band just above the body, between wheels.
            if s > 2.0 {
                let sp_y = cy - body_hh - 1;
                let half = body_hw - 1;
                for dx in -half..=half {
                    self.put(cx + dx, sp_y, dark);
                }
            }

            // Driver head — small lighter bump on top of the body.
            if s > 1.6 {
                let head_skew = (-omega * 1.8 * (max_skew as f32)).round() as i32;
                let head_top = cy - body_hh - head_hh * 2 + 1;
                for dy in 0..head_hh * 2 {
                    for dx in -head_hw..=head_hw {
                        let rx = dx as f32 / head_hw as f32;
                        let ry = (dy as f32 - head_hh as f32) / head_hh as f32;
                        if rx * rx + ry * ry <= 1.0 {
                            self.put(cx + dx + head_skew, head_top + dy, bright);
                        }
                    }
                }
                // Tiny visor (dark pixel at center of head)
                if s > 3.0 {
                    self.put(cx + head_skew, head_top + head_hh, RGB(20, 20, 30));
                }
            }

            // Boost trail (when carrying speed or active mushroom).
            if (k.boost > 0.0 || k.speed > 22.0) && s > 0.8 {
                for d in 1..=3 {
                    let trail_y = cy + body_hh + 1 + d;
                    let alpha = 0.6 / d as f32;
                    let cur = self.get(cx, trail_y);
                    self.put(cx, trail_y, cur.mix(RGB(255, 180, 70), alpha));
                    if s > 3.0 {
                        let cur = self.get(cx - 1, trail_y);
                        self.put(cx - 1, trail_y, cur.mix(RGB(255, 180, 70), alpha * 0.7));
                        let cur = self.get(cx + 1, trail_y);
                        self.put(cx + 1, trail_y, cur.mix(RGB(255, 180, 70), alpha * 0.7));
                    }
                }
            }

            // "You" chevron above the player's kart.
            if Some(k.id) == you && s > 0.9 {
                let ay = cy - body_hh - head_hh * 2 - 2;
                let marker = RGB(255, 220, 60);
                self.put(cx, ay, marker);
                self.put(cx - 1, ay + 1, marker);
                self.put(cx + 1, ay + 1, marker);
            }
        }
    }

    // ---- Pixel-font text ----

    fn draw_text(&mut self, x: i32, y: i32, text: &str, color: RGB, shadow: Option<RGB>, scale: i32) {
        if let Some(sc) = shadow {
            self.draw_text_solid(x + scale, y + scale, text, sc, scale);
        }
        self.draw_text_solid(x, y, text, color, scale);
    }

    fn draw_text_solid(&mut self, mut x: i32, y: i32, text: &str, color: RGB, scale: i32) {
        for ch in text.chars() {
            if let Some(g) = glyph(ch) {
                for row in 0..GLYPH_H {
                    let bits = g[row as usize];
                    for col in 0..GLYPH_W {
                        if (bits >> (GLYPH_W - 1 - col)) & 1 != 0 {
                            for dy in 0..scale {
                                for dx in 0..scale {
                                    self.put(x + col * scale + dx, y + row * scale + dy, color);
                                }
                            }
                        }
                    }
                }
            }
            x += (GLYPH_W + 1) * scale;
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: RGB) {
        for dy in 0..h {
            for dx in 0..w {
                self.put(x + dx, y + dy, color);
            }
        }
    }

    fn frame_rect(&mut self, x: i32, y: i32, w: i32, h: i32, border: RGB) {
        for dx in 0..w {
            self.put(x + dx, y, border);
            self.put(x + dx, y + h - 1, border);
        }
        for dy in 0..h {
            self.put(x, y + dy, border);
            self.put(x + w - 1, y + dy, border);
        }
    }

    fn drop_shadow(&mut self, x: i32, y: i32, w: i32, h: i32) {
        for dx in 0..w {
            let nx = x + dx + 1;
            let ny = y + h;
            let cur = self.get(nx, ny);
            self.put(nx, ny, cur.mix(RGB(0, 0, 0), 0.55));
        }
        for dy in 0..h {
            let nx = x + w;
            let ny = y + dy + 1;
            let cur = self.get(nx, ny);
            self.put(nx, ny, cur.mix(RGB(0, 0, 0), 0.55));
        }
    }

    fn panel(&mut self, x: i32, y: i32, w: i32, h: i32, bg: RGB, border: RGB) {
        self.drop_shadow(x, y, w, h);
        self.fill_rect(x, y, w, h, bg);
        self.frame_rect(x, y, w, h, border);
    }

    // ---- HUD overlays (compact SNES-style row) ----

    /// Draw a tiny pill-like POS chip at the top-left: just "1ST" colored by the player.
    fn draw_pos_banner(&mut self, place: u32, kart_color: RGB) {
        let (x, y, w, h) = (2, 2, 18, 9);
        let dark = RGB(20, 22, 48);
        let gold = RGB(252, 220, 60);
        self.panel(x, y, w, h, dark, gold);
        let suffix = match place {
            1 => "ST",
            2 => "ND",
            3 => "RD",
            _ => "TH",
        };
        let txt = format!("{}{}", place, suffix);
        let tx = x + (w - text_width(&txt, 1)) / 2;
        let ty = y + 1;
        self.draw_text(tx, ty, &txt, kart_color, Some(RGB(8, 8, 18)), 1);
    }

    fn draw_lap_banner(&mut self, lap: u32, total: u32) {
        let (w, h) = (18, 9);
        let x = (GAME_W as i32) - w - 2;
        let y = 2;
        let dark = RGB(20, 22, 48);
        let gold = RGB(252, 220, 60);
        self.panel(x, y, w, h, dark, gold);
        let txt = format!("L{}/{}", lap, total);
        let tx = x + (w - text_width(&txt, 1)) / 2;
        let ty = y + 1;
        self.draw_text(tx, ty, &txt, gold, Some(RGB(8, 8, 18)), 1);
    }

    /// Plain pixel text time at top-center — no panel, less heavy.
    fn draw_time_banner(&mut self, seconds: f32) {
        let m = (seconds / 60.0) as u32;
        let s = seconds - (m as f32 * 60.0);
        let txt = format!("{:02}:{:05.2}", m, s);
        let tw = text_width(&txt, 1);
        let x = ((GAME_W as i32) - tw) / 2;
        let y = 3;
        self.draw_text(x, y, &txt, RGB(245, 245, 250), Some(RGB(10, 10, 30)), 1);
    }

    /// Render a 7×7 pixel-art icon centered at (cx, cy).
    fn draw_icon(&mut self, cx: i32, cy: i32, icon: Icon) {
        let h = icon.len() as i32;
        let w = icon.first().map(|r| r.len()).unwrap_or(0) as i32;
        let half_w = w / 2;
        let half_h = h / 2;
        for (row, line) in icon.iter().enumerate() {
            for (col, &ch) in line.iter().enumerate() {
                if let Some(color) = icon_color(ch) {
                    self.put(cx + col as i32 - half_w, cy + row as i32 - half_h, color);
                }
            }
        }
    }

    /// Item slot — top-center small box, only drawn when the player has an item.
    /// Renders the 7×7 pixel-art icon for the carried item (no letters).
    fn draw_item_slot(&mut self, icon: Icon) {
        let (w, h) = (13, 13);
        let x = ((GAME_W as i32) - w) / 2;
        let y = 12;
        let dark = RGB(20, 22, 48);
        let border = RGB(245, 245, 248);
        self.panel(x, y, w, h, dark, border);
        let cx = x + w / 2;
        let cy = y + h / 2;
        self.draw_icon(cx, cy, icon);
    }

    /// Thin horizontal speed bar at the very bottom of the playfield.
    /// Color goes green → yellow → red as speed approaches max.
    fn draw_speed_bar(&mut self, speed: f32, max_speed: f32) {
        let bar_w = 46;
        let x = 2;
        let y = (GAME_H as i32) - 3;
        // Backing
        for dx in -1..=bar_w {
            self.put(x + dx, y - 1, RGB(245, 245, 250));
            self.put(x + dx, y + 2, RGB(245, 245, 250));
        }
        for dx in 0..bar_w {
            self.put(x + dx, y, RGB(30, 32, 56));
            self.put(x + dx, y + 1, RGB(20, 22, 38));
        }
        let t = (speed / max_speed).clamp(0.0, 1.0);
        let fill = (t * bar_w as f32).round() as i32;
        for dx in 0..fill {
            let f = dx as f32 / bar_w as f32;
            let c = if f < 0.55 {
                RGB(80, 220, 90)
            } else if f < 0.85 {
                RGB(252, 220, 60)
            } else {
                RGB(240, 80, 60)
            };
            self.put(x + dx, y, c);
            self.put(x + dx, y + 1, c.mix(RGB(0, 0, 0), 0.35));
        }
        // Tiny "KM/H" label to the right of the bar
        let label_x = x + bar_w + 3;
        self.draw_text(label_x, y - 2, "KMH", RGB(180, 200, 230), Some(RGB(10, 10, 20)), 1);
    }

    fn draw_minimap(&mut self, track: &Track, karts: &[Kart], you: Option<u32>, boxes: &[ItemBox], time: f32) {
        let mm_w = 30;
        let mm_h = 14;
        let mm_x = (GAME_W as i32) - mm_w - 2;
        let mm_y = (GAME_H as i32) - mm_h - 5;
        let dark = RGB(16, 24, 48);
        let border = RGB(245, 245, 248);
        self.panel(mm_x, mm_y, mm_w, mm_h, dark, border);
        let inner_x = mm_x + 1;
        let inner_y = mm_y + 1;
        let inner_w = mm_w - 2;
        let inner_h = mm_h - 2;
        let sx_scale = GAME_W / inner_w as f32;
        let sy_scale = GAME_H / inner_h as f32;
        for my in 0..inner_h {
            for mx in 0..inner_w {
                let wx = (mx as f32 + 0.5) * sx_scale;
                let wy = (my as f32 + 0.5) * sy_scale;
                let p = Vec2::new(wx, wy);
                let (d, _) = track.info(p);
                if d <= track.road_half {
                    self.put(inner_x + mx, inner_y + my, RGB(190, 175, 140));
                } else if d <= track.edge_half {
                    self.put(inner_x + mx, inner_y + my, RGB(225, 90, 90));
                }
            }
        }
        // Active item boxes — pulsing yellow dots so the player can see at a
        // glance where pickups are around the loop.
        let pulse = ((time * 4.0).sin() * 0.5 + 0.5) * 0.6 + 0.4;
        let box_color = RGB(
            (255.0 * pulse) as u8,
            (235.0 * pulse) as u8,
            (60.0 * pulse) as u8,
        );
        for ib in boxes {
            if !ib.active {
                continue;
            }
            let mx = (ib.pos.x / sx_scale).round() as i32;
            let my = (ib.pos.y / sy_scale).round() as i32;
            if mx < 0 || mx >= inner_w || my < 0 || my >= inner_h {
                continue;
            }
            self.put(inner_x + mx, inner_y + my, box_color);
        }

        // Karts as 1-pixel dots, "you" with a halo.
        for k in karts {
            let mx = (k.pos.x / sx_scale).round() as i32;
            let my = (k.pos.y / sy_scale).round() as i32;
            if mx < 0 || mx >= inner_w || my < 0 || my >= inner_h {
                continue;
            }
            let (r, g, b) = color_for(k.color_idx);
            let nx = inner_x + mx;
            let ny = inner_y + my;
            if Some(k.id) == you {
                // halo
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let hx = nx + dx;
                    let hy = ny + dy;
                    if hx >= inner_x && hx < inner_x + inner_w && hy >= inner_y && hy < inner_y + inner_h {
                        let cur = self.get(hx, hy);
                        self.put(hx, hy, cur.mix(RGB(255, 240, 100), 0.7));
                    }
                }
            }
            self.put(nx, ny, RGB(r, g, b));
        }
    }

    // ---- Big-text overlays for race state ----

    /// F1-style 3-bulb starting light. `lights_on` ∈ 0..=3 is how many red bulbs
    /// are illuminated. When `all_green` is true the whole row flashes green.
    fn draw_traffic_light(&mut self, lights_on: u32, all_green: bool, time_in_state: f32) {
        let r = 4;
        let spacing = 12;
        let cy = 18;
        let cx_center = (GAME_W as i32) / 2;
        let cx_left = cx_center - spacing;
        let cx_right = cx_center + spacing;
        let centers = [cx_left, cx_center, cx_right];

        // Housing background — a thick navy plate behind the three bulbs.
        let pad_x = 5;
        let pad_y = 4;
        let h_x = cx_left - r - pad_x;
        let h_y = cy - r - pad_y;
        let h_w = (cx_right + r + pad_x) - h_x + 1;
        let h_h = (r * 2) + pad_y * 2 + 1;
        self.panel(h_x, h_y, h_w, h_h, RGB(18, 20, 36), RGB(220, 220, 230));

        // "READY" text above the bulbs, only during the first half of the
        // countdown. Disappears so it doesn't compete with the lights.
        if !all_green && lights_on == 0 {
            let label = "READY";
            let tw = text_width(label, 1);
            let lx = (GAME_W as i32 - tw) / 2;
            self.draw_text(lx, h_y - 9, label, RGB(252, 220, 60), Some(RGB(10, 10, 20)), 1);
        }

        // Pulsing GO state: brighten in waves.
        let go_pulse = if all_green {
            (time_in_state * 11.0).sin() * 0.25 + 0.75
        } else {
            1.0
        };
        let lit_red = RGB(248, 60, 60);
        let dim_red = RGB(60, 22, 22);
        let lit_green = RGB(
            (90.0 * go_pulse) as u8,
            (240.0 * go_pulse) as u8,
            (110.0 * go_pulse) as u8,
        );
        let edge = RGB(14, 14, 22);
        let highlight = RGB(255, 255, 240);

        for (i, &cx) in centers.iter().enumerate() {
            let lit = (i as u32) < lights_on || all_green;
            let fill = if all_green {
                lit_green
            } else if lit {
                lit_red
            } else {
                dim_red
            };
            // Filled circle with anti-edge.
            for dy in -r..=r {
                for dx in -r..=r {
                    let r2 = dx * dx + dy * dy;
                    if r2 <= r * r {
                        let on_edge = r2 > (r - 1) * (r - 1);
                        let c = if on_edge { edge } else { fill };
                        self.put(cx + dx, cy + dy, c);
                    }
                }
            }
            // Tiny specular highlight on lit bulbs.
            if lit {
                self.put(cx - 1, cy - 2, highlight);
                self.put(cx, cy - 2, highlight);
            }
        }
    }

    /// Full-screen white flash that fades out — triggered by Lightning use.
    /// `intensity` is in seconds remaining; 0 means no flash.
    fn flash_overlay(&mut self, intensity: f32) {
        if intensity <= 0.001 {
            return;
        }
        let alpha = (intensity / LIGHTNING_FLASH_SECS).clamp(0.0, 1.0) * 0.78;
        let white = RGB(255, 255, 255);
        for px in &mut self.pixels {
            *px = px.mix(white, alpha);
        }
    }

    fn draw_title_logo(&mut self) {
        // "MULTIBLEX" at scale 2: text_width = 9 chars * 6 * 2 - 2 = 106px (fits in 120w).
        let text = "MULTIBLEX";
        let scale = 2;
        let tw = text_width(text, scale);
        let x = ((GAME_W as i32) - tw) / 2;
        let y = 8;
        let chars: Vec<char> = text.chars().collect();
        for (i, ch) in chars.iter().enumerate() {
            let (r, g, b) = color_for(i as u8);
            let cx = x + i as i32 * (GLYPH_W + 1) * scale;
            self.draw_text(cx, y, &ch.to_string(), RGB(r, g, b), Some(RGB(10, 10, 20)), scale);
        }
        let sub = "KART RACING";
        let sscale = 1;
        let sw = text_width(sub, sscale);
        let sx = ((GAME_W as i32) - sw) / 2;
        self.draw_text(
            sx,
            y + GLYPH_H * scale + 3,
            sub,
            RGB(252, 220, 60),
            Some(RGB(10, 10, 20)),
            sscale,
        );
    }
}

impl Widget for &PixelCanvas {
    fn render(self, area: Rect, buf: &mut Buffer) {
        // Center the playfield inside the given area. Use half-block rendering:
        // each terminal row = 2 pixel rows.
        let pix_w = GAME_W as usize;
        let pix_h = GAME_H as usize;
        let need_cols = pix_w as u16;
        let need_rows = (pix_h as u16 + 1) / 2;
        let x0 = area.x + area.width.saturating_sub(need_cols) / 2;
        let y0 = area.y + area.height.saturating_sub(need_rows) / 2;
        for ry in 0..need_rows {
            let py_top = ry as usize * 2;
            let py_bot = py_top + 1;
            for cx in 0..need_cols {
                let top = self.pixels[py_top * pix_w + cx as usize];
                let bot = if py_bot < pix_h {
                    self.pixels[py_bot * pix_w + cx as usize]
                } else {
                    RGB(0, 0, 0)
                };
                let cell = &mut buf[(x0 + cx, y0 + ry)];
                cell.set_symbol("▀");
                cell.set_fg(top.to_color());
                cell.set_bg(bot.to_color());
            }
        }
    }
}

// -------- Networking --------

#[derive(Debug)]
enum NetEvent {
    Server(ServerMsg),
    Disconnected(String),
}

async fn net_task(
    addr: String,
    name: String,
    mut input_rx: mpsc::UnboundedReceiver<ClientMsg>,
    out_tx: mpsc::UnboundedSender<NetEvent>,
) -> Result<()> {
    let stream = match TcpStream::connect(&addr).await {
        Ok(s) => s,
        Err(e) => {
            let _ = out_tx.send(NetEvent::Disconnected(format!(
                "could not connect to {addr}: {e}"
            )));
            return Ok(());
        }
    };
    stream.set_nodelay(true).ok();
    let (read, mut write) = stream.into_split();

    // Send Join immediately.
    let join = ClientMsg::Join { name };
    let s = serde_json::to_string(&join)?;
    if let Err(e) = write.write_all(s.as_bytes()).await {
        let _ = out_tx.send(NetEvent::Disconnected(format!("send Join failed: {e}")));
        return Ok(());
    }
    if let Err(e) = write.write_all(b"\n").await {
        let _ = out_tx.send(NetEvent::Disconnected(format!("send Join failed: {e}")));
        return Ok(());
    }

    // Reader task
    let reader_out = out_tx.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    match serde_json::from_str::<ServerMsg>(&line) {
                        Ok(msg) => {
                            if reader_out.send(NetEvent::Server(msg)).is_err() {
                                return;
                            }
                        }
                        Err(_) => continue,
                    }
                }
                Ok(None) => {
                    let _ = reader_out.send(NetEvent::Disconnected("server closed".into()));
                    return;
                }
                Err(e) => {
                    let _ = reader_out.send(NetEvent::Disconnected(format!("read error: {e}")));
                    return;
                }
            }
        }
    });

    // Writer loop
    while let Some(msg) = input_rx.recv().await {
        let s = serde_json::to_string(&msg)?;
        if write.write_all(s.as_bytes()).await.is_err() {
            break;
        }
        if write.write_all(b"\n").await.is_err() {
            break;
        }
    }
    Ok(())
}

// -------- UI --------

fn place_label(p: u32) -> String {
    match p {
        1 => "1st".into(),
        2 => "2nd".into(),
        3 => "3rd".into(),
        4 => "4th".into(),
        n => format!("{n}th"),
    }
}

fn fmt_time(t: f32) -> String {
    let m = (t / 60.0) as u32;
    let s = t - m as f32 * 60.0;
    format!("{:02}:{:05.2}", m, s)
}

/// How many red lights should be illuminated for a given countdown remaining.
/// COUNTDOWN_SECS == 3.5 → 0 lights for 3.5..2.5, then 1 / 2 / 3 each second.
fn traffic_lights_for(countdown_remaining: f32) -> u32 {
    if countdown_remaining > 2.5 {
        0
    } else if countdown_remaining > 1.5 {
        1
    } else if countdown_remaining > 0.5 {
        2
    } else {
        3
    }
}

/// Slot-machine animation state for the LOCAL player after a fresh pickup.
/// Drives both the cycling visual in the item slot and the timed audio events.
struct SlotAnim {
    started_at: f32,    // game time when pickup happened
    ticks_played: u32,  // count of slot_tick SFX already played
    settled: bool,      // whether settle chime already played
}

const SLOT_DURATION: f32 = 1.05;
const SLOT_TICK_TIMES: &[f32] = &[0.0, 0.15, 0.30, 0.45, 0.60, 0.78];
const SLOT_SETTLE_AT: f32 = 0.95;

/// During the slot reel, swap between item icons at decelerating speed —
/// looks like a slot machine spinning down to the prize.
fn cycling_item_icon(elapsed: f32) -> Icon {
    let cycle: [Icon; 5] = [ICON_MUSHROOM, ICON_BANANA, ICON_SHELL, ICON_STAR, ICON_LIGHTNING];
    let speed = 12.0 - (elapsed / SLOT_DURATION).clamp(0.0, 1.0) * 8.0;
    let idx = (elapsed * speed) as usize;
    cycle[idx % cycle.len()]
}

/// Pixel-art icon for the carried item, or None if the kart has no item.
fn item_icon_for(k: &Kart) -> Option<Icon> {
    match k.item {
        Some(Item::Mushroom) => Some(ICON_MUSHROOM),
        Some(Item::Banana) => Some(ICON_BANANA),
        Some(Item::GreenShell) => Some(ICON_SHELL),
        Some(Item::Star) => Some(ICON_STAR),
        Some(Item::Lightning) => Some(ICON_LIGHTNING),
        None => None,
    }
}

fn draw_hud(frame: &mut Frame, area: Rect, state: &AppState) {
    // Slim title-bar only — gameplay data is rendered as pixel-art overlays on the canvas.
    let me = state.my_kart();
    let title = match state.race_state {
        RaceState::Waiting => " M U L T I B L E X   R A C I N G  —  LOBBY ".to_string(),
        RaceState::Countdown => " M U L T I B L E X   R A C I N G  —  GET READY ".to_string(),
        RaceState::Racing => " M U L T I B L E X   R A C I N G ".to_string(),
        RaceState::Finished => " M U L T I B L E X   R A C I N G  —  RESULTS ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title.bold())
        .border_style(Style::default().fg(Color::Rgb(252, 220, 60)));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut spans: Vec<Span> = Vec::new();
    if let Some(k) = me {
        let (r, g, b) = color_for(k.color_idx);
        spans.push(Span::styled(
            format!(" ◆ {} ", k.name),
            Style::default().fg(Color::Rgb(r, g, b)).add_modifier(Modifier::BOLD),
        ));
    }
    let n_humans = state.karts.iter().filter(|k| !k.is_bot).count();
    let n_bots = state.karts.iter().filter(|k| k.is_bot).count();
    if n_humans + n_bots > 0 {
        spans.push(Span::raw(format!("  {n_humans} 󿀀 + {n_bots} bot")));
    }
    spans.push(Span::raw("                ↑ throttle  ↓ brake  ←/→ steer  Q quit").gray());
    let para = Paragraph::new(Line::from(spans));
    frame.render_widget(para, inner);
}

fn draw_lobby_overlay(frame: &mut Frame, area: Rect, state: &AppState) {
    // Center a panel
    let w = 60.min(area.width.saturating_sub(4));
    let h = (state.lobby_names.len() as u16 + 12).min(area.height.saturating_sub(4));
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    let r = Rect { x, y, width: w, height: h };
    frame.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" L O B B Y ".bold())
        .border_style(Style::default().fg(Color::Rgb(120, 220, 255)));
    let inner = block.inner(r);
    frame.render_widget(block, r);

    let laps = state.track.laps();
    let mut lines = vec![
        Line::from(vec![
            Span::styled("  Circuit:  ", Style::default().fg(Color::Rgb(150, 150, 160))),
            Span::styled(
                format!("◄ {} ►", state.track.display_name()),
                Style::default()
                    .fg(Color::Rgb(120, 220, 255))
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("   {laps} laps"),
                Style::default().fg(Color::Rgb(252, 220, 60)),
            ),
        ]),
        Line::from("  [ / ]  change circuit".gray()),
        Line::from(""),
        Line::from(" Press SPACE when you're ready. Race starts when all humans ready.".gray()),
        Line::from(""),
    ];
    for (i, name) in state.lobby_names.iter().enumerate() {
        let ready = state.lobby_ready.get(i).copied().unwrap_or(false);
        let mark = if ready { "✓" } else { "·" };
        let style = if ready {
            Style::default().fg(Color::Rgb(120, 255, 130)).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Rgb(220, 220, 220))
        };
        lines.push(Line::from(Span::styled(format!("  {mark}  {name}"), style)));
    }
    if state.lobby_names.is_empty() {
        lines.push(Line::from(" waiting for players…".gray()));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(" ↑/W throttle    ↓/S brake    ←/→ steer".gray()));
    lines.push(Line::from(" Q/Esc quit".gray()));

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_results_overlay(frame: &mut Frame, area: Rect, results: &[RaceResult]) {
    let w = 60.min(area.width.saturating_sub(4));
    let h = (results.len() as u16 + 6).min(area.height.saturating_sub(4));
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    let r = Rect { x, y, width: w, height: h };
    frame.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" F I N A L   R E S U L T S ".bold())
        .border_style(Style::default().fg(Color::Rgb(255, 220, 80)));
    let inner = block.inner(r);
    frame.render_widget(block, r);

    let mut lines = vec![Line::from("")];
    for res in results {
        let medal = match res.place {
            1 => "🥇",
            2 => "🥈",
            3 => "🥉",
            _ => "  ",
        };
        let time_str = match res.finish_time {
            Some(t) => fmt_time(t),
            None => "DNF      ".into(),
        };
        let bot_tag = if res.is_bot { " [bot]" } else { "" };
        lines.push(Line::from(format!(
            " {} {}  {:<18}{:>10}",
            medal,
            place_label(res.place),
            format!("{}{}", res.name, bot_tag),
            time_str
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(" Returning to lobby in a few seconds…".gray()));
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_disconnected(frame: &mut Frame, area: Rect, reason: &str) {
    let w = 50.min(area.width.saturating_sub(4));
    let h = 5;
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    let r = Rect { x, y, width: w, height: h };
    frame.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" disconnected ".bold())
        .border_style(Style::default().fg(Color::Rgb(255, 90, 90)));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(format!(" {reason}")),
            Line::from(" press Q or Esc to quit".gray()),
        ]),
        inner,
    );
}

fn draw_too_small(frame: &mut Frame, area: Rect) {
    let needed = format!(
        "terminal too small — need at least {} cols × {} rows",
        GAME_W as u16 + 4,
        (GAME_H as u16 / 2) + 8
    );
    let para = Paragraph::new(vec![
        Line::from(needed),
        Line::from("(resize your window and the game will appear)".gray()),
    ])
    .alignment(Alignment::Center);
    frame.render_widget(para, area);
}

// -------- Main app --------

async fn run_app(
    mut terminal: Terminal<ratatui::backend::CrosstermBackend<Stdout>>,
    server: String,
    name: String,
) -> Result<()> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<ClientMsg>();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<NetEvent>();

    let net_addr = server.clone();
    let net_name = name.clone();
    let net_handle = tokio::spawn(async move {
        if let Err(e) = net_task(net_addr, net_name, cmd_rx, ev_tx).await {
            eprintln!("net task error: {e}");
        }
    });

    let state = Arc::new(Mutex::new(AppState::new()));
    // The active circuit + its baked pixel texture. Rebuilt whenever the server
    // tells us a different track is selected (lobby picker or a new race).
    let mut current_track = TrackId::default();
    let mut track = Track::from_id(current_track);
    let mut track_pixels = build_track_pixels(&track);
    let mut input = Input::new();

    let mut last_input_send = Instant::now();
    let mut last_sent_input = InputState::default();

    // Per-kart angular velocity tracker (for sprite lean).
    let mut prev_angles: HashMap<u32, f32> = HashMap::new();
    let mut prev_state_time: f32 = 0.0;
    let mut lean_for: HashMap<u32, f32> = HashMap::new();

    // Audio (graceful no-op if no output device available).
    let audio = Audio::try_new();
    let mut prev_my_kart: Option<Kart> = None;
    let mut prev_race_state: Option<RaceState> = None;
    let mut prev_lights_on: u32 = 0;

    // Item-pickup polish state:
    //   - Slot reel for the LOCAL player: cycles items in the HUD for ~1s,
    //     plays 6 reel-tick SFX, then a settle chime.
    //   - Pickup bursts for ALL players: expanding white rings drawn at the
    //     world position of any item box that just went inactive.
    let mut local_slot: Option<SlotAnim> = None;
    let mut prev_box_active: HashMap<u32, bool> = HashMap::new();
    let mut pickup_bursts: Vec<(Vec2, f32)> = Vec::new();

    loop {
        // Drain net events
        while let Ok(ev) = ev_rx.try_recv() {
            let mut s = state.lock().unwrap();
            match ev {
                NetEvent::Server(msg) => match msg {
                    ServerMsg::Welcome { you, .. } => {
                        s.you = Some(you);
                        s.connected = true;
                    }
                    ServerMsg::Lobby { names, ready, track } => {
                        s.lobby_names = names;
                        s.lobby_ready = ready;
                        s.track = track;
                    }
                    ServerMsg::State {
                        time,
                        race_state,
                        countdown,
                        track,
                        karts,
                        item_boxes,
                        bananas,
                        shells,
                        lightning_flash,
                    } => {
                        s.time = time;
                        s.race_state = race_state;
                        s.countdown = countdown;
                        s.track = track;
                        s.karts = karts;
                        s.item_boxes = item_boxes;
                        s.bananas = bananas;
                        s.shells = shells;
                        s.lightning_flash = lightning_flash;
                        if race_state != RaceState::Finished {
                            s.results = None;
                        }
                    }
                    ServerMsg::Finished { results } => {
                        s.results = Some(results);
                    }
                    ServerMsg::Bye { reason } => {
                        s.server_msg = Some(reason);
                        s.connected = false;
                    }
                },
                NetEvent::Disconnected(reason) => {
                    s.server_msg = Some(reason);
                    s.connected = false;
                }
            }
        }

        // Input
        if event::poll(Duration::from_millis(16))? {
            match event::read()? {
                Event::Key(key) => {
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Esc => break,
                            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                            KeyCode::Char(' ') => {
                                let s = state.lock().unwrap();
                                match s.race_state {
                                    RaceState::Waiting => {
                                        let _ = cmd_tx.send(ClientMsg::Ready);
                                    }
                                    RaceState::Racing => {
                                        let _ = cmd_tx.send(ClientMsg::UseItem);
                                    }
                                    _ => {}
                                }
                            }
                            // Map picker — cycle circuits while in the lobby.
                            KeyCode::Char('[') | KeyCode::Char(']') | KeyCode::Tab => {
                                let s = state.lock().unwrap();
                                if s.race_state == RaceState::Waiting {
                                    let pick = if matches!(key.code, KeyCode::Char('[')) {
                                        s.track.prev()
                                    } else {
                                        s.track.next()
                                    };
                                    let _ = cmd_tx.send(ClientMsg::SelectTrack(pick));
                                }
                            }
                            other => input.mark(other),
                        }
                    }
                }
                Event::Resize(_, _) => {
                    terminal.clear()?;
                }
                _ => {}
            }
        }

        // Periodic input send
        if last_input_send.elapsed() >= Duration::from_millis(40) {
            let snap = input.snapshot();
            if snap.throttle != last_sent_input.throttle
                || snap.brake != last_sent_input.brake
                || snap.left != last_sent_input.left
                || snap.right != last_sent_input.right
                || last_input_send.elapsed() >= Duration::from_millis(120)
            {
                let _ = cmd_tx.send(ClientMsg::Input(snap));
                last_sent_input = snap;
                last_input_send = Instant::now();
            }
        }

        let snap = state.lock().unwrap().clone();

        // Rebuild the circuit geometry + texture if the server switched tracks.
        if snap.track != current_track {
            current_track = snap.track;
            track = Track::from_id(current_track);
            track_pixels = build_track_pixels(&track);
        }

        // --- Audio events: diff snapshots, emit one-shots, set drone freq. ---
        if let Some(a) = &audio {
            // Race-state transitions
            let cur_state = snap.race_state;
            if prev_race_state != Some(cur_state) {
                match cur_state {
                    RaceState::Racing => {
                        // The "lights out" horn fires when red bulbs go green.
                        a.traffic_go();
                        a.music(true);
                    }
                    RaceState::Waiting => {
                        a.music(true);
                    }
                    _ => {}
                }
                prev_race_state = Some(cur_state);
            }
            // Countdown: each red bulb that lights up gets a "click".
            if cur_state == RaceState::Countdown {
                let lights_on = traffic_lights_for(snap.countdown);
                if lights_on > prev_lights_on {
                    a.traffic_click();
                    prev_lights_on = lights_on;
                }
            } else {
                prev_lights_on = 0;
            }
            // Local-player events: pickup (slot reel), item use, banana hit, finish.
            let me_now = snap.my_kart().cloned();
            if let (Some(prev), Some(now)) = (prev_my_kart.as_ref(), me_now.as_ref()) {
                match (prev.item, now.item) {
                    (None, Some(_)) => {
                        // Start the slot reel animation. The first tick fires
                        // immediately; the rest are scheduled below as time advances.
                        a.slot_tick(0);
                        local_slot = Some(SlotAnim {
                            started_at: snap.time,
                            ticks_played: 1,
                            settled: false,
                        });
                    }
                    (Some(Item::Mushroom), None) => a.boost(),
                    (Some(Item::Banana), None) => a.banana(),
                    (Some(Item::GreenShell), None) => a.boost(),
                    (Some(Item::Star), None) => a.pickup(),
                    (Some(Item::Lightning), None) => a.boost(),
                    _ => {}
                }
                if prev.spin == 0.0 && now.spin > 0.0 {
                    a.crash();
                }
                if !prev.finished && now.finished {
                    if now.place == 1 {
                        a.victory_fanfare();
                    } else {
                        a.finish_sting();
                    }
                }
            }
            // Drive the slot reel: schedule remaining ticks + settle chime, then clear.
            if let Some(slot) = local_slot.as_mut() {
                let elapsed = snap.time - slot.started_at;
                while (slot.ticks_played as usize) < SLOT_TICK_TIMES.len() {
                    let next_t = SLOT_TICK_TIMES[slot.ticks_played as usize];
                    if elapsed >= next_t {
                        a.slot_tick(slot.ticks_played);
                        slot.ticks_played += 1;
                    } else {
                        break;
                    }
                }
                if !slot.settled && elapsed >= SLOT_SETTLE_AT {
                    a.slot_settle();
                    slot.settled = true;
                }
                if elapsed > SLOT_DURATION + 0.4 {
                    local_slot = None;
                }
            }
            // Engine + tire screech + grass scrape — all controlled by atomics.
            let (eng_speed, eng_on, screech, grass) = match me_now.as_ref() {
                Some(k) => {
                    let racing = cur_state == RaceState::Racing && !k.finished;
                    let omega = lean_for.get(&k.id).copied().unwrap_or(0.0).abs();
                    // Screech kicks in when turning hard at speed (lateral g-force feel).
                    let screech_target = if racing && k.speed.abs() > 14.0 {
                        ((omega - 0.9) * 0.55).clamp(0.0, 0.9)
                    } else {
                        0.0
                    };
                    // Grass: was the local kart on grass last tick?
                    let on_grass = track.surface(k.pos) == Surface::Grass;
                    let grass_target = if racing && on_grass && k.speed.abs() > 4.0 {
                        ((k.speed.abs() - 4.0) / 12.0).clamp(0.0, 0.85)
                    } else {
                        0.0
                    };
                    (k.speed.abs(), racing, screech_target, grass_target)
                }
                None => (0.0, false, 0.0, 0.0),
            };
            a.set_engine(eng_speed, eng_on);
            a.set_screech(screech);
            a.set_grass(grass);
            prev_my_kart = me_now;
        }

        // Detect any item-box that just got picked up (active → inactive). Push a
        // visual burst at its world position; everyone sees these (not just the
        // local player). Older bursts get garbage-collected below.
        for ib in &snap.item_boxes {
            let was_active = prev_box_active.get(&ib.id).copied().unwrap_or(true);
            if was_active && !ib.active {
                pickup_bursts.push((ib.pos, snap.time));
            }
            prev_box_active.insert(ib.id, ib.active);
        }
        pickup_bursts.retain(|(_, t)| snap.time - t < 0.6);

        // Compute per-kart angular velocity (radians/sec) for sprite lean.
        {
            let dt = (snap.time - prev_state_time).abs().max(1e-3);
            for k in &snap.karts {
                let prev = prev_angles.get(&k.id).copied().unwrap_or(k.angle);
                let mut delta = k.angle - prev;
                while delta > std::f32::consts::PI { delta -= std::f32::consts::TAU; }
                while delta < -std::f32::consts::PI { delta += std::f32::consts::TAU; }
                let omega = delta / dt;
                // Smooth a bit so it doesn't jitter from network ticks.
                let prev_omega = lean_for.get(&k.id).copied().unwrap_or(0.0);
                let smoothed = prev_omega * 0.55 + omega * 0.45;
                lean_for.insert(k.id, smoothed);
                prev_angles.insert(k.id, k.angle);
            }
            prev_state_time = snap.time;
        }

        // Render
        terminal.draw(|frame| {
            let area = frame.area();
            let need_cols = GAME_W as u16;
            let need_rows = (GAME_H as u16 / 2) + 4;
            if area.width < need_cols || area.height < need_rows {
                draw_too_small(frame, area);
                return;
            }
            let chunks = Layout::default()
                .direction(ratatui::layout::Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(0),
                ])
                .split(area);

            draw_hud(frame, chunks[0], &snap);

            // Build per-frame pixel canvas using Mode 7 perspective.
            let cam = match snap.my_kart() {
                Some(k) => Camera::for_kart(k),
                None => Camera::lobby_default(&track),
            };
            let mut canvas = PixelCanvas::blank();
            canvas.render_mode7(&track_pixels, &cam);
            canvas.render_item_boxes(&snap.item_boxes, &cam, snap.time);
            canvas.render_bananas(&snap.bananas, &cam);
            canvas.render_shells(&snap.shells, &cam, snap.time);
            canvas.render_pickup_bursts(&pickup_bursts, &cam, snap.time);
            canvas.render_sprites(&snap.karts, &cam, snap.you, &lean_for);
            // Lightning strike: bright white flash that fades over LIGHTNING_FLASH_SECS.
            // Drawn AFTER sprites but BEFORE HUD so the HUD stays readable.
            canvas.flash_overlay(snap.lightning_flash);

            // SNES-style HUD overlays: only during racing-related states.
            let show_hud_overlays = matches!(
                snap.race_state,
                RaceState::Racing | RaceState::Countdown | RaceState::Finished
            );
            if show_hud_overlays {
                if let Some(me) = snap.my_kart() {
                    let (r, g, b) = color_for(me.color_idx);
                    canvas.draw_pos_banner(me.place.max(1), RGB(r, g, b));
                    let lap_display = (me.lap + 1).min(track.laps);
                    canvas.draw_lap_banner(lap_display, track.laps);
                    canvas.draw_time_banner(snap.time);
                    // Slot reel takes priority over the actual item icon so the
                    // visual feedback feels SMK-style (cycling for ~1s before settling).
                    let slot_icon = if let Some(slot) = local_slot.as_ref() {
                        let elapsed = snap.time - slot.started_at;
                        if elapsed < SLOT_DURATION {
                            Some(cycling_item_icon(elapsed))
                        } else {
                            item_icon_for(me)
                        }
                    } else {
                        item_icon_for(me)
                    };
                    if let Some(icon) = slot_icon {
                        canvas.draw_item_slot(icon);
                    }
                    canvas.draw_speed_bar(me.speed.abs(), 32.0);
                }
                canvas.draw_minimap(&track, &snap.karts, snap.you, &snap.item_boxes, snap.time);
            }

            // Race-state visuals drawn into the canvas (above everything else).
            match snap.race_state {
                RaceState::Countdown => {
                    let lights = traffic_lights_for(snap.countdown);
                    canvas.draw_traffic_light(lights, false, 0.0);
                }
                RaceState::Racing => {
                    if snap.time < 0.7 {
                        // All-green flash for the first 0.7 s after lights out.
                        canvas.draw_traffic_light(3, true, snap.time);
                    }
                }
                RaceState::Waiting => canvas.draw_title_logo(),
                RaceState::Finished => {}
            }

            frame.render_widget(&canvas, chunks[1]);

            // Text-heavy overlays still use ratatui (Clear + panel).
            match snap.race_state {
                RaceState::Waiting => draw_lobby_overlay(frame, chunks[1], &snap),
                RaceState::Finished => {
                    if let Some(results) = &snap.results {
                        draw_results_overlay(frame, chunks[1], results);
                    }
                }
                _ => {}
            }

            if !snap.connected {
                let reason = snap.server_msg.as_deref().unwrap_or("not connected");
                draw_disconnected(frame, area, reason);
            }
        })?;
    }

    drop(cmd_tx);
    net_handle.abort();
    Ok(())
}

fn setup_terminal() -> Result<Terminal<ratatui::backend::CrosstermBackend<Stdout>>> {
    crossterm::terminal::enable_raw_mode()?;
    let mut out = stdout();
    crossterm::execute!(
        out,
        crossterm::terminal::EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::cursor::Hide
    )?;
    let backend = ratatui::backend::CrosstermBackend::new(out);
    Terminal::new(backend).map_err(|e| anyhow!(e))
}

fn restore_terminal() -> Result<()> {
    crossterm::terminal::disable_raw_mode()?;
    let mut out = stdout();
    crossterm::execute!(
        out,
        crossterm::event::DisableMouseCapture,
        crossterm::terminal::LeaveAlternateScreen,
        crossterm::cursor::Show
    )?;
    Ok(())
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Best-effort restore — ignore errors so we still print the panic.
        let _ = restore_terminal();
        default_hook(info);
    }));
}

fn parse_args() -> (String, String) {
    let mut args = std::env::args().skip(1);
    let mut server = "127.0.0.1:4321".to_string();
    let mut name = whoami_short();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--server" | "-s" => {
                if let Some(v) = args.next() {
                    server = v;
                }
            }
            "--name" | "-n" => {
                if let Some(v) = args.next() {
                    name = v;
                }
            }
            "--help" | "-h" => {
                eprintln!("multiblex — terminal kart racing");
                eprintln!("usage: multiblex [--server host:port] [--name racer]");
                std::process::exit(0);
            }
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
    }
    (server, name)
}

fn whoami_short() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "Racer".to_string())
        .chars()
        .take(12)
        .collect()
}

#[tokio::main]
async fn main() -> Result<()> {
    let (server, name) = parse_args();
    install_panic_hook();
    let terminal = setup_terminal()?;
    let result = run_app(terminal, server, name).await;
    restore_terminal()?;
    if let Err(e) = &result {
        eprintln!("error: {e:#}");
    }
    let _ = HashMap::<u8, u8>::new(); // keep std::collections used (harmless)
    result
}

// Stash some items kept for future use.
#[allow(dead_code)]
fn _used() {
    let _ = (color_for(0), TICK_DT, COUNTDOWN_SECS);
}

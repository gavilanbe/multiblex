use serde::{Deserialize, Serialize};

// ---------- World constants ----------

pub const GAME_W: f32 = 120.0;
pub const GAME_H: f32 = 60.0;
pub const TICK_HZ: u32 = 30;
pub const TICK_DT: f32 = 1.0 / TICK_HZ as f32;
pub const MAX_PLAYERS: usize = 8;
pub const TOTAL_LAPS: u32 = 3;

// Stadium centerline geometry. Two straights joined by two semicircles.
pub const TRACK_CY: f32 = 30.0;
pub const STRAIGHT_TOP_Y: f32 = 12.0;
pub const STRAIGHT_BOT_Y: f32 = 48.0;
pub const STRAIGHT_X_MIN: f32 = 20.0;
pub const STRAIGHT_X_MAX: f32 = 100.0;
pub const ARC_RADIUS: f32 = 18.0; // = (STRAIGHT_BOT_Y - STRAIGHT_TOP_Y) / 2
pub const ROAD_HALF: f32 = 7.0;
pub const EDGE_HALF: f32 = 8.0;

pub const COUNTDOWN_SECS: f32 = 3.5;

// ---------- Protocol ----------

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    pub fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
    pub fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
    pub fn scale(self, s: f32) -> Vec2 {
        Vec2::new(self.x * s, self.y * s)
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InputState {
    pub throttle: bool,
    pub brake: bool,
    pub left: bool,
    pub right: bool,
    /// Hold to powerslide; release to cash the mini-turbo.
    #[serde(default)]
    pub drift: bool,
}

/// Which circuit the lobby/race is using. Tiny enough to ship in every
/// message; both server and client rebuild the full `Track` geometry from it
/// (see `Track::from_id`), so we never serialize the polyline itself.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TrackId {
    /// The original stadium: two straights + two semicircles, 3 laps.
    Stadium,
    /// A long, winding grand-prix circuit with chicanes and hairpins, 5 laps.
    GrandPrix,
    /// A colossal 240×120 world — twice the map in each direction, huge
    /// sweepers and a back-straight you can flat-out drift across. 3 laps.
    Colossus,
}

impl Default for TrackId {
    fn default() -> Self {
        TrackId::Stadium
    }
}

pub const ALL_TRACKS: [TrackId; 3] = [TrackId::Stadium, TrackId::GrandPrix, TrackId::Colossus];

impl TrackId {
    pub fn display_name(self) -> &'static str {
        match self {
            TrackId::Stadium => "Stadium Loop",
            TrackId::GrandPrix => "Grand Prix Circuit",
            TrackId::Colossus => "Colossus Speedway",
        }
    }
    /// How many laps this circuit is raced over.
    pub fn laps(self) -> u32 {
        match self {
            TrackId::Stadium => 3,
            TrackId::GrandPrix => 5,
            TrackId::Colossus => 3,
        }
    }
    /// Next track in the picker carousel (wraps around).
    pub fn next(self) -> TrackId {
        let i = ALL_TRACKS.iter().position(|t| *t == self).unwrap_or(0);
        ALL_TRACKS[(i + 1) % ALL_TRACKS.len()]
    }
    /// Previous track in the picker carousel (wraps around).
    pub fn prev(self) -> TrackId {
        let i = ALL_TRACKS.iter().position(|t| *t == self).unwrap_or(0);
        ALL_TRACKS[(i + ALL_TRACKS.len() - 1) % ALL_TRACKS.len()]
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Item {
    Mushroom,    // instant boost
    Banana,      // drop on ground; collide → spin out
    GreenShell,  // straight-flying projectile, bounces off walls
    Star,        // 3s invulnerability + speed buff
    Lightning,   // shocks every other kart instantly
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemBox {
    pub id: u32,
    pub pos: Vec2,
    pub active: bool,
    pub respawn_in: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Banana {
    pub id: u32,
    pub pos: Vec2,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shell {
    pub id: u32,
    pub pos: Vec2,
    pub vel: Vec2,
    pub owner: u32,
    pub bounces_left: u8,
    pub age: f32,
}

pub const ITEM_BOX_RESPAWN_SECS: f32 = 4.0;
pub const ITEM_BOX_PICKUP_RADIUS: f32 = 2.5;
pub const BANANA_HIT_RADIUS: f32 = 1.6;
pub const SHELL_HIT_RADIUS: f32 = 1.8;
pub const SHELL_SPEED: f32 = 60.0;
pub const SHELL_MAX_AGE: f32 = 5.0;
pub const SHELL_MAX_BOUNCES: u8 = 3;
pub const MUSHROOM_BOOST_SECS: f32 = 1.8;
pub const STAR_DURATION_SECS: f32 = 3.0;
pub const STAR_SPEED_MULT: f32 = 1.4;
pub const LIGHTNING_FLASH_SECS: f32 = 0.45;
pub const LIGHTNING_VICTIM_SPIN: f32 = 1.4;
pub const SPIN_DURATION_SECS: f32 = 1.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Kart {
    pub id: u32,
    pub name: String,
    pub color_idx: u8,
    pub pos: Vec2,
    pub angle: f32,
    pub speed: f32,
    pub lap: u32,
    pub progress: f32, // cumulative angular progress around the loop
    pub finished: bool,
    pub place: u32,
    pub is_bot: bool,
    pub boost: f32,
    pub finish_time: Option<f32>,
    #[serde(default)]
    pub item: Option<Item>,
    #[serde(default)]
    pub spin: f32, // remaining spin-out time after banana hit
    #[serde(default)]
    pub star: f32, // remaining Star (invuln + speed) time
    /// Drift state: -1 sliding left, +1 sliding right, 0 not drifting.
    #[serde(default)]
    pub drift_dir: i8,
    /// Seconds of accumulated drift charge (mini-turbo meter).
    #[serde(default)]
    pub drift_charge: f32,
    /// Completed lap times, in race seconds.
    #[serde(default)]
    pub lap_times: Vec<f32>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum RaceState {
    Waiting,
    Countdown,
    Racing,
    Finished,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ServerMsg {
    Welcome {
        you: u32,
        max_players: usize,
        total_laps: u32,
    },
    Lobby {
        names: Vec<String>,
        ready: Vec<bool>,
        #[serde(default)]
        track: TrackId,
    },
    State {
        time: f32,
        race_state: RaceState,
        countdown: f32,
        #[serde(default)]
        track: TrackId,
        karts: Vec<Kart>,
        #[serde(default)]
        item_boxes: Vec<ItemBox>,
        #[serde(default)]
        bananas: Vec<Banana>,
        #[serde(default)]
        shells: Vec<Shell>,
        #[serde(default)]
        lightning_flash: f32,
    },
    Finished {
        results: Vec<RaceResult>,
        /// Fastest single lap of the race, if anyone completed one.
        #[serde(default)]
        best_lap: Option<BestLap>,
    },
    Bye {
        reason: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BestLap {
    pub name: String,
    pub time: f32,
    /// True when this lap also beat the all-time track record.
    pub track_record: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RaceResult {
    pub name: String,
    pub place: u32,
    pub finish_time: Option<f32>,
    pub is_bot: bool,
    /// Championship points accumulated this session (across races).
    #[serde(default)]
    pub points: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ClientMsg {
    Join {
        name: String,
        /// Room code — players in different rooms never see each other.
        #[serde(default)]
        room: String,
    },
    Ready,
    Input(InputState),
    UseItem,
    /// Reset the kart onto the centerline at its current progress (when stuck).
    Respawn,
    /// Pick a circuit in the lobby. Ignored unless the race is `Waiting`.
    SelectTrack(TrackId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Road,
    Edge,
    Grass,
}

// ---------- Track model (shared so client renders + server simulates the same world) ----------
//
// A circuit is a *closed polyline* centerline. Straights and arcs are sampled
// into points by `PathBuilder`; from the polyline we derive everything the
// game needs:
//   • `info(p)`        → (perpendicular distance to centerline, arc-length along)
//   • `point_at(s)`    → centerline position at arc-length `s`
//   • `forward_at(s)`  → tangent heading (radians, y-down screen coords) at `s`
//   • `surface(p)`     → Road / Edge / Grass from the distance bands
//
// Because both binaries build the identical `Track` from a tiny `TrackId`, the
// server's physics and the client's renderer always agree without shipping any
// geometry over the wire.

/// Turtle-graphics builder: walk forward (`straight`) and curve (`arc`),
/// emitting a dense run of centerline points along the way.
struct PathBuilder {
    pts: Vec<Vec2>,
    pos: Vec2,
    heading: f32,
}

impl PathBuilder {
    fn new(start: Vec2, heading: f32) -> Self {
        Self { pts: vec![start], pos: start, heading }
    }

    fn straight(&mut self, len: f32) {
        let steps = (len / 1.0).ceil().max(1.0) as usize;
        let step = len / steps as f32;
        let (c, s) = (self.heading.cos(), self.heading.sin());
        for _ in 0..steps {
            self.pos = Vec2::new(self.pos.x + c * step, self.pos.y + s * step);
            self.pts.push(self.pos);
        }
    }

    /// Curve along a circle of `radius`, turning the heading by `sweep` radians.
    /// Positive `sweep` increases the heading (clockwise on a y-down screen).
    fn arc(&mut self, radius: f32, sweep: f32) {
        let sign = if sweep >= 0.0 { 1.0 } else { -1.0 };
        // Centre of the turning circle sits perpendicular to the heading.
        let cx = self.pos.x + radius * (self.heading + sign * std::f32::consts::FRAC_PI_2).cos();
        let cy = self.pos.y + radius * (self.heading + sign * std::f32::consts::FRAC_PI_2).sin();
        let a0 = (self.pos.y - cy).atan2(self.pos.x - cx);
        let steps = ((radius * sweep.abs()) / 0.8).ceil().max(1.0) as usize;
        for i in 1..=steps {
            let a = a0 + sweep * (i as f32 / steps as f32);
            self.pos = Vec2::new(cx + radius * a.cos(), cy + radius * a.sin());
            self.pts.push(self.pos);
        }
        self.heading += sweep;
    }

    fn build(self) -> Vec<Vec2> {
        self.pts
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: TrackId,
    pub name: &'static str,
    pub laps: u32,
    /// World dimensions for this circuit. The classic tracks live in the
    /// original 120×60; bigger circuits get a bigger world (physics bounds,
    /// textures and minimaps all follow these).
    pub world_w: f32,
    pub world_h: f32,
    pub road_half: f32,
    pub edge_half: f32,
    /// Closed centerline: segment `i` runs from `pts[i]` to `pts[(i+1) % n]`.
    pub pts: Vec<Vec2>,
    /// Cumulative arc length; `cum[i]` is the distance to the start of segment
    /// `i`, with `cum[n] == total`.
    pub cum: Vec<f32>,
    pub total: f32,
    pub item_boxes: Vec<Vec2>,
    pub start: Vec2,
    pub start_angle: f32,
}

impl Track {
    pub fn from_id(id: TrackId) -> Track {
        match id {
            TrackId::Stadium => Track::stadium(),
            TrackId::GrandPrix => Track::grand_prix(),
            TrackId::Colossus => Track::colossus(),
        }
    }

    fn from_polyline(
        id: TrackId,
        name: &'static str,
        laps: u32,
        road_half: f32,
        edge_half: f32,
        mut pts: Vec<Vec2>,
        item_boxes: Vec<Vec2>,
    ) -> Track {
        // Drop a near-duplicate closing point so the loop wraps cleanly.
        if pts.len() > 2 {
            let a = pts[0];
            let b = *pts.last().unwrap();
            if (a.x - b.x).hypot(a.y - b.y) < 0.6 {
                pts.pop();
            }
        }
        let n = pts.len();
        let mut cum = Vec::with_capacity(n + 1);
        let mut acc = 0.0f32;
        cum.push(0.0);
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            acc += (b.x - a.x).hypot(b.y - a.y);
            cum.push(acc);
        }
        let total = acc;
        let start = pts[0];
        let nxt = pts[1 % n];
        let start_angle = (nxt.y - start.y).atan2(nxt.x - start.x);
        Track {
            id,
            name,
            laps,
            world_w: GAME_W,
            world_h: GAME_H,
            road_half,
            edge_half,
            pts,
            cum,
            total,
            item_boxes,
            start,
            start_angle,
        }
    }

    /// The classic stadium: two 80-unit straights joined by two semicircles.
    pub fn stadium() -> Track {
        let mut b = PathBuilder::new(
            Vec2::new(STRAIGHT_X_MAX, STRAIGHT_TOP_Y),
            std::f32::consts::PI,
        );
        let top_len = STRAIGHT_X_MAX - STRAIGHT_X_MIN;
        b.straight(top_len);
        b.arc(ARC_RADIUS, -std::f32::consts::PI); // left semicircle, top → bottom
        b.straight(top_len);
        b.arc(ARC_RADIUS, -std::f32::consts::PI); // right semicircle, bottom → top
        let item_boxes = vec![
            Vec2::new(82.0, 8.0),
            Vec2::new(82.0, 12.0),
            Vec2::new(82.0, 16.0),
            Vec2::new(38.0, 44.0),
            Vec2::new(38.0, 48.0),
            Vec2::new(38.0, 52.0),
        ];
        Track::from_polyline(
            TrackId::Stadium,
            TrackId::Stadium.display_name(),
            TrackId::Stadium.laps(),
            ROAD_HALF,
            EDGE_HALF,
            b.build(),
            item_boxes,
        )
    }

    /// A long, winding grand-prix circuit. Built as a closed harmonic curve
    /// (radial perturbations on integer harmonics, so it joins up perfectly)
    /// centred in the world — it flows through a series of sweepers, esses and
    /// a couple of tight pinches that the stadium's two corners never had.
    /// Narrower road than the stadium so the corners actually bite, and 5 laps
    /// for real endurance.
    pub fn grand_prix() -> Track {
        use std::f32::consts::TAU;
        let road_half = 5.5;
        let edge_half = 6.5;
        let cx = 60.0f32;
        let cy = 30.0f32;
        // Base ellipse half-axes, sized so even the bulges keep the road inside
        // the 120×60 world with a margin for `edge_half`.
        let rx = 44.0f32;
        let ry = 21.0f32;
        let n = 420usize;
        // Integer-harmonic radial perturbation → the curve closes exactly at TAU.
        // A handful of harmonics gives an interesting, non-symmetric racing line
        // (sweepers + esses) without ever pinching the road into itself.
        let perturb = |th: f32| -> f32 {
            1.0 + 0.13 * (3.0 * th).sin() + 0.07 * (2.0 * th).cos() - 0.05 * (5.0 * th + 0.6).sin()
        };
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let th = TAU * i as f32 / n as f32;
            let pr = perturb(th);
            pts.push(Vec2::new(cx + rx * pr * th.cos(), cy + ry * pr * th.sin()));
        }
        let mut t = Track::from_polyline(
            TrackId::GrandPrix,
            TrackId::GrandPrix.display_name(),
            TrackId::GrandPrix.laps(),
            road_half,
            edge_half,
            pts,
            Vec::new(),
        );
        // Place item-box lines at two points around the loop, each spanning a
        // couple of lanes across the road. Computed from the centerline so they
        // always sit on the asphalt regardless of the curve's wiggle.
        let mut boxes = Vec::new();
        for frac in [0.10f32, 0.55] {
            let s = frac * t.total;
            let c = t.point_at(s);
            let fwd = t.forward_at(s);
            let nx = (fwd + std::f32::consts::FRAC_PI_2).cos();
            let ny = (fwd + std::f32::consts::FRAC_PI_2).sin();
            for off in [-2.2f32, 2.2] {
                boxes.push(Vec2::new(c.x + nx * off, c.y + ny * off));
            }
        }
        t.item_boxes = boxes;
        t
    }

    /// A colossal speedway in a 240×120 world — 4× the area of the classic
    /// map. Same harmonic-perturbation construction as the Grand Prix (so it
    /// closes perfectly and never self-intersects), but with low harmonics at
    /// big amplitude: enormous sweepers you can hold a drift through, a long
    /// pinched back section, and a wide road because speeds stay high.
    pub fn colossus() -> Track {
        use std::f32::consts::TAU;
        let world_w = 240.0f32;
        let world_h = 120.0f32;
        let road_half = 6.5;
        let edge_half = 7.5;
        let cx = world_w / 2.0;
        let cy = world_h / 2.0;
        let rx = 84.0f32;
        let ry = 40.0f32;
        let n = 700usize;
        let perturb = |th: f32| -> f32 {
            1.0 + 0.13 * (2.0 * th + 0.7).sin() + 0.08 * (3.0 * th).cos()
                - 0.04 * (5.0 * th + 1.9).sin()
                + 0.03 * (7.0 * th).sin()
        };
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let th = TAU * i as f32 / n as f32;
            let pr = perturb(th);
            pts.push(Vec2::new(cx + rx * pr * th.cos(), cy + ry * pr * th.sin()));
        }
        let mut t = Track::from_polyline(
            TrackId::Colossus,
            TrackId::Colossus.display_name(),
            TrackId::Colossus.laps(),
            road_half,
            edge_half,
            pts,
            Vec::new(),
        );
        t.world_w = world_w;
        t.world_h = world_h;
        // Three item-box lines spread around the long lap, three lanes wide.
        let mut boxes = Vec::new();
        for frac in [0.08f32, 0.40, 0.72] {
            let s = frac * t.total;
            let c = t.point_at(s);
            let fwd = t.forward_at(s);
            let nx = (fwd + std::f32::consts::FRAC_PI_2).cos();
            let ny = (fwd + std::f32::consts::FRAC_PI_2).sin();
            for off in [-2.8f32, 0.0, 2.8] {
                boxes.push(Vec2::new(c.x + nx * off, c.y + ny * off));
            }
        }
        t.item_boxes = boxes;
        t
    }

    pub fn total_length(&self) -> f32 {
        self.total
    }

    /// Nearest-point projection onto the closed centerline.
    /// Returns `(perpendicular distance, arc-length along the loop)`.
    pub fn info(&self, p: Vec2) -> (f32, f32) {
        let n = self.pts.len();
        let mut best_d2 = f32::MAX;
        let mut best_along = 0.0f32;
        for i in 0..n {
            let a = self.pts[i];
            let b = self.pts[(i + 1) % n];
            let abx = b.x - a.x;
            let aby = b.y - a.y;
            let seg2 = abx * abx + aby * aby;
            let t = if seg2 > 1e-6 {
                (((p.x - a.x) * abx) + ((p.y - a.y) * aby)) / seg2
            } else {
                0.0
            }
            .clamp(0.0, 1.0);
            let projx = a.x + abx * t;
            let projy = a.y + aby * t;
            let d2 = (p.x - projx) * (p.x - projx) + (p.y - projy) * (p.y - projy);
            if d2 < best_d2 {
                best_d2 = d2;
                best_along = self.cum[i] + t * (self.cum[i + 1] - self.cum[i]);
            }
        }
        (best_d2.sqrt(), best_along)
    }

    pub fn surface(&self, p: Vec2) -> Surface {
        let (d, _) = self.info(p);
        if d <= self.road_half {
            Surface::Road
        } else if d <= self.edge_half {
            Surface::Edge
        } else {
            Surface::Grass
        }
    }

    /// Centerline position at arc-length `s` (wraps around the loop).
    pub fn point_at(&self, s: f32) -> Vec2 {
        let s = s.rem_euclid(self.total);
        let (i, t) = self.locate(s);
        let n = self.pts.len();
        let a = self.pts[i];
        let b = self.pts[(i + 1) % n];
        Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
    }

    /// Forward tangent heading (radians, y-down) at arc-length `s`.
    pub fn forward_at(&self, s: f32) -> f32 {
        let s = s.rem_euclid(self.total);
        let (i, _) = self.locate(s);
        let n = self.pts.len();
        let a = self.pts[i];
        let b = self.pts[(i + 1) % n];
        (b.y - a.y).atan2(b.x - a.x)
    }

    /// Map arc-length `s` ∈ [0,total) to (segment index, fraction within segment).
    fn locate(&self, s: f32) -> (usize, f32) {
        let n = self.pts.len();
        // Linear scan is fine: tracks are a few hundred segments and this is
        // called a handful of times per tick, not per pixel.
        for i in 0..n {
            if s < self.cum[i + 1] || i + 1 == n {
                let seg = self.cum[i + 1] - self.cum[i];
                let t = if seg > 1e-6 { (s - self.cum[i]) / seg } else { 0.0 };
                return (i, t.clamp(0.0, 1.0));
            }
        }
        (n - 1, 1.0)
    }
}

// ---------- Kart physics ----------
//
// One step function shared by the server simulation and the client's local
// prediction, so the predicted kart and the authoritative kart run the exact
// same code and only ever diverge by network latency.

pub const MAX_SPEED_ROAD: f32 = 30.0;
pub const MAX_SPEED_GRASS: f32 = 11.0;
pub const ACCEL_ROAD: f32 = 38.0;
pub const ACCEL_GRASS: f32 = 13.0;
pub const DRAG: f32 = 6.5;
pub const BRAKE_DECEL: f32 = 60.0;
pub const TURN_RATE: f32 = 2.7;
pub const BOOST_ACCEL: f32 = 50.0;
pub const BOOST_CAP_BONUS: f32 = 12.0;

pub const DRIFT_MIN_SPEED: f32 = 14.0;
pub const DRIFT_SLIP: f32 = 0.30; // rad the velocity lags behind the nose while sliding
pub const DRIFT_TURN_IN: f32 = 1.55; // steering multiplier into the drift
pub const DRIFT_TURN_OUT: f32 = 0.45; // steering multiplier against the drift
pub const DRIFT_MINI_CHARGE: f32 = 0.9; // secs of charge for the small mini-turbo
pub const DRIFT_SUPER_CHARGE: f32 = 1.9; // secs of charge for the big one
pub const DRIFT_MINI_BOOST: f32 = 0.6; // boost seconds granted on release
pub const DRIFT_SUPER_BOOST: f32 = 1.3;

pub fn wrap_pi(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}

pub struct StepCtx<'a> {
    pub track: &'a Track,
    pub dt: f32,
    pub race_started: bool,
    /// Bots rotate `angle` directly before the step; skip player steering for them.
    pub external_steering: bool,
}

/// Advance one kart by `dt`: throttle/brake/drag, steering, drift + mini-turbo,
/// spin-out, boost/star timers and position integration with world-bounds clamp.
/// Does NOT touch lap counting — see `update_progress`.
pub fn step_kart(k: &mut Kart, input: &InputState, ctx: &StepCtx) {
    use std::f32::consts::TAU;
    let dt = ctx.dt;
    let on_grass = ctx.track.surface(k.pos) == Surface::Grass;
    let starred = k.star > 0.0;
    let max_speed = if starred {
        MAX_SPEED_ROAD * STAR_SPEED_MULT
    } else if on_grass {
        MAX_SPEED_GRASS
    } else {
        MAX_SPEED_ROAD
    };
    let accel = if on_grass && !starred { ACCEL_GRASS } else { ACCEL_ROAD };

    if !ctx.race_started {
        k.speed *= (1.0 - 4.0 * dt).max(0.0);
    } else {
        if input.throttle {
            k.speed += accel * dt;
        }
        if input.brake {
            k.speed -= BRAKE_DECEL * dt;
        }
        k.speed -= DRAG * dt;
        if k.boost > 0.0 {
            k.boost = (k.boost - dt).max(0.0);
            k.speed += BOOST_ACCEL * dt;
        }
    }

    let cap = max_speed + if k.boost > 0.0 { BOOST_CAP_BONUS } else { 0.0 };
    if k.speed > cap {
        k.speed = cap;
    }
    if k.speed < -8.0 {
        k.speed = -8.0;
    }
    if k.speed.abs() < 0.3 && !input.throttle && !input.brake {
        k.speed = 0.0;
    }

    if k.star > 0.0 {
        k.star = (k.star - dt).max(0.0);
    }

    if k.spin > 0.0 {
        // Spinning out: controls locked, kart pirouettes and bleeds speed.
        k.spin = (k.spin - dt).max(0.0);
        k.angle += (TAU / SPIN_DURATION_SECS) * dt;
        k.speed *= (1.0 - 3.0 * dt).max(0.0);
        k.drift_dir = 0;
        k.drift_charge = 0.0;
    } else if !ctx.external_steering && ctx.race_started {
        let steer = (input.right as i8 - input.left as i8) as f32;
        let speed_factor = (k.speed.abs() / 6.0).clamp(0.0, 1.0);
        let drifting = input.drift && k.speed > DRIFT_MIN_SPEED;

        if drifting && k.drift_dir == 0 && steer != 0.0 {
            // Drift direction locks on initiation, like SMK's hop-slide.
            k.drift_dir = steer as i8;
        }
        if (!drifting || k.speed <= DRIFT_MIN_SPEED * 0.8) && k.drift_dir != 0 {
            // Released (or scrubbed off too much speed): cash the mini-turbo.
            if k.drift_charge >= DRIFT_SUPER_CHARGE {
                k.boost = (k.boost + DRIFT_SUPER_BOOST).min(3.0);
            } else if k.drift_charge >= DRIFT_MINI_CHARGE {
                k.boost = (k.boost + DRIFT_MINI_BOOST).min(3.0);
            }
            k.drift_dir = 0;
            k.drift_charge = 0.0;
        }

        if k.drift_dir != 0 {
            let dir = k.drift_dir as f32;
            // Asymmetric steering while sliding: sharp into the corner, shallow
            // against it — counter-steering shapes the arc but can't exit the drift.
            let mult = if steer == 0.0 {
                0.9
            } else if steer == dir {
                DRIFT_TURN_IN
            } else {
                DRIFT_TURN_OUT
            };
            k.angle += dir * TURN_RATE * mult * speed_factor * dt;
            k.drift_charge += if steer == dir { dt } else { dt * 0.4 };
        } else {
            k.angle += steer * TURN_RATE * speed_factor * dt;
        }
    }

    // Velocity lags the nose while drifting — the visible outward slide.
    let move_angle = k.angle - (k.drift_dir as f32) * DRIFT_SLIP;
    k.pos.x += move_angle.cos() * k.speed * dt;
    k.pos.y += move_angle.sin() * k.speed * dt;
    if k.pos.x < 1.0 {
        k.pos.x = 1.0;
        k.speed *= 0.5;
    }
    if k.pos.x > ctx.track.world_w - 1.0 {
        k.pos.x = ctx.track.world_w - 1.0;
        k.speed *= 0.5;
    }
    if k.pos.y < 1.0 {
        k.pos.y = 1.0;
        k.speed *= 0.5;
    }
    if k.pos.y > ctx.track.world_h - 1.0 {
        k.pos.y = ctx.track.world_h - 1.0;
        k.speed *= 0.5;
    }
}

/// Cumulative progress for a kart placed at `pos` before the race: karts on
/// the starting grid sit just *behind* the line, which projects to an
/// arc-length near `total`. Mapping that to a small negative progress means
/// the first start-line crossing does NOT count as a completed lap.
pub fn initial_progress(track: &Track, pos: Vec2) -> f32 {
    let (_, along) = track.info(pos);
    if along > track.total_length() / 2.0 {
        along - track.total_length()
    } else {
        along
    }
}

/// Re-project the kart onto the centerline and advance cumulative progress.
/// Returns `Some(lap)` when a start-line crossing bumped the lap counter.
/// The per-tick jump limit stops infield shortcuts from teleporting progress.
pub fn update_progress(k: &mut Kart, track: &Track) -> Option<u32> {
    let (_, along) = track.info(k.pos);
    let total = track.total_length();
    let lap_base = (k.progress / total).floor() * total;
    let candidates = [
        lap_base + along - total,
        lap_base + along,
        lap_base + along + total,
    ];
    let mut best = k.progress;
    let mut best_d = f32::MAX;
    for c in candidates {
        let d = (c - k.progress).abs();
        if d < best_d {
            best = c;
            best_d = d;
        }
    }
    if (best - k.progress).abs() < 6.0 {
        k.progress = best;
    }
    let new_lap_i = (k.progress / total).floor() as i32;
    if new_lap_i > k.lap as i32 {
        k.lap = new_lap_i.max(0) as u32;
        return Some(k.lap);
    }
    None
}

pub const PLAYER_COLORS: [(u8, u8, u8); 8] = [
    (235, 64, 52),    // red
    (52, 119, 235),   // blue
    (250, 200, 38),   // yellow
    (60, 200, 80),    // green
    (220, 90, 200),   // magenta
    (90, 220, 220),   // cyan
    (250, 140, 50),   // orange
    (200, 200, 230),  // ghost white
];

pub fn color_for(idx: u8) -> (u8, u8, u8) {
    PLAYER_COLORS[(idx as usize) % PLAYER_COLORS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Report the geometry of a track so we can eyeball closure / bounds / fit.
    fn report(t: &Track) {
        let n = t.pts.len();
        let a = t.pts[0];
        let b = t.pts[n - 1];
        let gap = (a.x - b.x).hypot(a.y - b.y);
        let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in &t.pts {
            minx = minx.min(p.x);
            miny = miny.min(p.y);
            maxx = maxx.max(p.x);
            maxy = maxy.max(p.y);
        }
        // Closest approach between bits of track that are FAR apart in
        // arc-length but might be near in space — if this drops below
        // ~2*edge_half the two bits of road fuse into one ambiguous blob.
        let mut min_self = f32::MAX;
        for i in 0..n {
            let ai = t.pts[i];
            for j in 0..n {
                let mut along = (t.cum[i] - t.cum[j]).abs();
                along = along.min(t.total - along);
                if along < 3.0 * t.edge_half {
                    continue; // same stretch of road
                }
                let aj = t.pts[j];
                let d = (ai.x - aj.x).hypot(ai.y - aj.y);
                if d < min_self {
                    min_self = d;
                }
            }
        }
        println!(
            "[{}] pts={} total={:.1} laps={} closure_gap={:.2} bbox=({:.1},{:.1})-({:.1},{:.1}) min_self={:.2} edge_half={}",
            t.name, n, t.total, t.laps, gap, minx, miny, maxx, maxy, min_self, t.edge_half
        );
    }

    #[test]
    fn track_geometry_report() {
        report(&Track::stadium());
        report(&Track::grand_prix());
        report(&Track::colossus());
    }

    #[test]
    fn tracks_stay_in_bounds() {
        for id in ALL_TRACKS {
            let t = Track::from_id(id);
            for p in &t.pts {
                assert!(
                    p.x >= 0.0 && p.x <= t.world_w && p.y >= 0.0 && p.y <= t.world_h,
                    "{} centerline point {:?} out of [0,{}]x[0,{}]",
                    t.name,
                    p,
                    t.world_w,
                    t.world_h
                );
            }
        }
    }

    /// Far-apart stretches of the same circuit must never come closer than the
    /// road's full width, or the two would fuse and `info` could shortcut.
    #[test]
    fn tracks_do_not_self_overlap() {
        for id in ALL_TRACKS {
            let t = Track::from_id(id);
            let n = t.pts.len();
            for i in 0..n {
                for j in 0..n {
                    let mut along = (t.cum[i] - t.cum[j]).abs();
                    along = along.min(t.total - along);
                    if along < 3.0 * t.edge_half {
                        continue;
                    }
                    let d = (t.pts[i].x - t.pts[j].x).hypot(t.pts[i].y - t.pts[j].y);
                    assert!(
                        d > 2.0 * t.edge_half,
                        "{}: road self-overlap, points {} & {} only {:.2} apart",
                        t.name,
                        i,
                        j,
                        d
                    );
                }
            }
        }
    }

    /// `info`/`point_at` should round-trip: the point at arc-length `s` must
    /// report essentially distance 0 and arc-length `s` back.
    #[test]
    fn projection_roundtrips() {
        for id in ALL_TRACKS {
            let t = Track::from_id(id);
            let mut s = 0.0;
            while s < t.total {
                let p = t.point_at(s);
                let (d, along) = t.info(p);
                assert!(d < 0.6, "{}: point_at({}) off-centerline by {}", t.name, s, d);
                let mut da = (along - s).abs();
                da = da.min((t.total - da).abs());
                assert!(da < 1.5, "{}: arc-length mismatch at {} -> {}", t.name, s, along);
                s += 3.0;
            }
        }
    }
}

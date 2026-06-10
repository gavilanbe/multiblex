use anyhow::Result;
use multiblex_shared::*;
use rand::Rng;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Mutex};
use tokio::time::{interval, Instant};

const BOT_NAMES: &[&str] = &["Kong", "Lumi", "Vega", "Otto", "Rune", "Pippa", "Zoltan", "Bonk"];

type PlayerId = u32;

#[derive(Debug, Clone, Copy)]
enum JoinReject {
    Full,
    RaceInProgress,
}

impl JoinReject {
    fn reason(&self) -> &'static str {
        match self {
            JoinReject::Full => "server is full — try again later",
            JoinReject::RaceInProgress => "race in progress — try again in a moment",
        }
    }
}

struct PlayerSlot {
    name: String,
    tx: Option<mpsc::UnboundedSender<ServerMsg>>,
    ready: bool,
    is_bot: bool,
    input: InputState,
    kart: Kart,
    bot_lane_offset: f32,
}

struct Game {
    state: RaceState,
    countdown: f32,
    elapsed: f32,
    players: HashMap<PlayerId, PlayerSlot>,
    next_id: PlayerId,
    finish_count: u32,
    track_id: TrackId,
    track: Track,
    item_boxes: Vec<ItemBox>,
    bananas: Vec<Banana>,
    next_banana_id: u32,
    shells: Vec<Shell>,
    next_shell_id: u32,
    lightning_flash: f32,
}

fn wrap_pi(mut a: f32) -> f32 {
    while a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    while a < -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}

/// Pick an item from a box. Drop probabilities are mildly position-aware:
/// karts in the back get slightly luckier (more Stars/Lightning) — classic Mario Kart rubber-banding.
fn pick_item(rng: &mut impl Rng, place: u32) -> Item {
    // Bias: places 1-2 lean toward Banana/Mushroom; 3-4 get more strategic items.
    let back = place >= 3;
    let r: f32 = rng.gen_range(0.0..1.0);
    if back {
        if r < 0.30 { Item::Mushroom }
        else if r < 0.45 { Item::Banana }
        else if r < 0.70 { Item::GreenShell }
        else if r < 0.92 { Item::Star }
        else { Item::Lightning }
    } else {
        if r < 0.40 { Item::Mushroom }
        else if r < 0.65 { Item::Banana }
        else if r < 0.85 { Item::GreenShell }
        else if r < 0.97 { Item::Star }
        else { Item::Lightning }
    }
}

fn make_kart(id: u32, color_idx: u8, slot_idx: u32, name: String, is_bot: bool, track: &Track) -> Kart {
    // Starting grid: rows of two, lined up just behind the start line and
    // facing the track's forward heading. Works for any circuit shape.
    let row = slot_idx / 2;
    let col = slot_idx % 2;
    let back = track.start_angle + std::f32::consts::PI;
    let perp = track.start_angle + std::f32::consts::FRAC_PI_2;
    let depth = 2.0 + (row as f32) * 4.5;
    let side = if col == 0 { -2.5 } else { 2.5 };
    let pos = Vec2::new(
        track.start.x + back.cos() * depth + perp.cos() * side,
        track.start.y + back.sin() * depth + perp.sin() * side,
    );
    let (_, along) = track.info(pos);
    Kart {
        id,
        name,
        color_idx,
        pos,
        angle: track.start_angle,
        speed: 0.0,
        lap: 0,
        progress: along,
        finished: false,
        place: 0,
        is_bot,
        boost: 0.0,
        finish_time: None,
        item: None,
        spin: 0.0,
        star: 0.0,
    }
}

/// Fresh item-box list for a track, taken from its baked-in pickup positions.
fn item_boxes_for(track: &Track) -> Vec<ItemBox> {
    track
        .item_boxes
        .iter()
        .enumerate()
        .map(|(i, p)| ItemBox {
            id: i as u32 + 1,
            pos: *p,
            active: true,
            respawn_in: 0.0,
        })
        .collect()
}

impl Game {
    fn new() -> Self {
        let track_id = TrackId::default();
        let track = Track::from_id(track_id);
        let item_boxes = item_boxes_for(&track);
        Self {
            state: RaceState::Waiting,
            countdown: 0.0,
            elapsed: 0.0,
            players: HashMap::new(),
            next_id: 1,
            finish_count: 0,
            track_id,
            track,
            item_boxes,
            bananas: Vec::new(),
            next_banana_id: 1,
            shells: Vec::new(),
            next_shell_id: 1,
            lightning_flash: 0.0,
        }
    }

    fn lobby(&self) -> (Vec<String>, Vec<bool>) {
        let mut entries: Vec<_> = self.players.iter().collect();
        entries.sort_by_key(|(id, _)| **id);
        let names = entries
            .iter()
            .map(|(_, p)| {
                if p.is_bot {
                    format!("{} [bot]", p.name)
                } else {
                    p.name.clone()
                }
            })
            .collect();
        let ready = entries.iter().map(|(_, p)| p.ready).collect();
        (names, ready)
    }

    fn broadcast(&self, msg: &ServerMsg) {
        for p in self.players.values() {
            if let Some(tx) = &p.tx {
                let _ = tx.send(msg.clone());
            }
        }
    }

    fn rebuild_grid(&mut self) {
        let mut ids: Vec<_> = self.players.keys().copied().collect();
        ids.sort();
        for (slot_idx, id) in ids.into_iter().enumerate() {
            let (name, is_bot) = {
                let p = &self.players[&id];
                (p.name.clone(), p.is_bot)
            };
            let kart = make_kart(id, slot_idx as u8, slot_idx as u32, name, is_bot, &self.track);
            self.players.get_mut(&id).unwrap().kart = kart;
        }
    }

    /// Switch the active circuit (lobby only) and re-lay the grid + item boxes.
    fn set_track(&mut self, id: TrackId) {
        if self.state != RaceState::Waiting || id == self.track_id {
            return;
        }
        self.track_id = id;
        self.track = Track::from_id(id);
        self.item_boxes = item_boxes_for(&self.track);
        self.bananas.clear();
        self.shells.clear();
        self.rebuild_grid();
    }

    fn add_human(
        &mut self,
        name: String,
        tx: mpsc::UnboundedSender<ServerMsg>,
    ) -> Result<PlayerId, JoinReject> {
        // Mid-race / countdown / results: don't accept new humans. Rebuilding the
        // grid would teleport every kart back to the starting line.
        if self.state != RaceState::Waiting {
            return Err(JoinReject::RaceInProgress);
        }
        let human_count = self.players.values().filter(|p| !p.is_bot).count();
        if human_count >= MAX_PLAYERS {
            return Err(JoinReject::Full);
        }
        // Make room by evicting newest bot.
        if self.players.len() >= MAX_PLAYERS {
            if let Some(bot_id) = self
                .players
                .iter()
                .filter(|(_, p)| p.is_bot)
                .max_by_key(|(id, _)| **id)
                .map(|(id, _)| *id)
            {
                self.players.remove(&bot_id);
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let slot_idx = self.players.len() as u32;
        let kart = make_kart(id, slot_idx as u8, slot_idx, name.clone(), false, &self.track);
        self.players.insert(
            id,
            PlayerSlot {
                name,
                tx: Some(tx),
                ready: false,
                is_bot: false,
                input: InputState::default(),
                kart,
                bot_lane_offset: 0.0,
            },
        );
        self.rebuild_grid();
        Ok(id)
    }

    fn fill_with_bots(&mut self) {
        let mut rng = rand::thread_rng();
        while self.players.len() < MAX_PLAYERS {
            let used: Vec<String> = self.players.values().map(|p| p.name.clone()).collect();
            let name = BOT_NAMES
                .iter()
                .find(|n| !used.iter().any(|u| u == **n))
                .copied()
                .unwrap_or("Bot")
                .to_string();
            let id = self.next_id;
            self.next_id += 1;
            let slot_idx = self.players.len() as u32;
            let kart = make_kart(id, slot_idx as u8, slot_idx, name.clone(), true, &self.track);
            self.players.insert(
                id,
                PlayerSlot {
                    name,
                    tx: None,
                    ready: true,
                    is_bot: true,
                    input: InputState::default(),
                    kart,
                    bot_lane_offset: rng.gen_range(-2.5..2.5),
                },
            );
        }
        self.rebuild_grid();
    }

    fn maybe_start(&mut self) {
        if self.state != RaceState::Waiting {
            return;
        }
        let humans: Vec<&PlayerSlot> = self.players.values().filter(|p| !p.is_bot).collect();
        if humans.is_empty() || !humans.iter().all(|p| p.ready) {
            return;
        }
        self.fill_with_bots();
        self.state = RaceState::Countdown;
        self.countdown = COUNTDOWN_SECS;
        self.elapsed = 0.0;
        self.finish_count = 0;
    }

    fn tick(&mut self, dt: f32) {
        match self.state {
            RaceState::Waiting => {}
            RaceState::Countdown => {
                self.countdown -= dt;
                if self.countdown <= 0.0 {
                    self.state = RaceState::Racing;
                    self.countdown = 0.0;
                    self.elapsed = 0.0;
                }
            }
            RaceState::Racing => {
                self.elapsed += dt;
                self.simulate(dt);
                self.update_places();
                let total = self.players.len() as u32;
                let any_humans = self.players.values().any(|p| !p.is_bot);
                let humans_done = self
                    .players
                    .values()
                    .filter(|p| !p.is_bot)
                    .all(|p| p.kart.finished);
                if (any_humans && humans_done && self.finish_count > 0)
                    || (total > 0 && self.finish_count >= total)
                {
                    self.state = RaceState::Finished;
                    self.countdown = 8.0;
                    self.send_results();
                }
            }
            RaceState::Finished => {
                self.countdown -= dt;
                if self.countdown <= 0.0 {
                    self.state = RaceState::Waiting;
                    self.countdown = 0.0;
                    self.elapsed = 0.0;
                    self.finish_count = 0;
                    let bots: Vec<_> = self
                        .players
                        .iter()
                        .filter(|(_, p)| p.is_bot)
                        .map(|(id, _)| *id)
                        .collect();
                    for id in bots {
                        self.players.remove(&id);
                    }
                    for p in self.players.values_mut() {
                        p.ready = false;
                        p.input = InputState::default();
                    }
                    // Reset world items so the next race starts clean.
                    for ib in &mut self.item_boxes {
                        ib.active = true;
                        ib.respawn_in = 0.0;
                    }
                    self.bananas.clear();
                    self.shells.clear();
                    self.lightning_flash = 0.0;
                    self.rebuild_grid();
                }
            }
        }
    }

    fn tick_items(&mut self, dt: f32) {
        // Tick the lightning-flash bookkeeping (cosmetic — used by clients only).
        if self.lightning_flash > 0.0 {
            self.lightning_flash = (self.lightning_flash - dt).max(0.0);
        }

        // Respawn timer for empty item boxes.
        for ib in &mut self.item_boxes {
            if !ib.active {
                ib.respawn_in -= dt;
                if ib.respawn_in <= 0.0 {
                    ib.active = true;
                    ib.respawn_in = 0.0;
                }
            }
        }

        // Pickup: any kart inside an active box's radius (and without an item) picks it up.
        let ids: Vec<PlayerId> = self.players.keys().copied().collect();
        let mut rng = rand::thread_rng();
        for id in &ids {
            let (has_item, finished, pos, place) = {
                let p = &self.players[id];
                (p.kart.item.is_some(), p.kart.finished, p.kart.pos, p.kart.place)
            };
            if has_item || finished {
                continue;
            }
            for ib in &mut self.item_boxes {
                if !ib.active {
                    continue;
                }
                let dx = pos.x - ib.pos.x;
                let dy = pos.y - ib.pos.y;
                if dx * dx + dy * dy <= ITEM_BOX_PICKUP_RADIUS * ITEM_BOX_PICKUP_RADIUS {
                    ib.active = false;
                    ib.respawn_in = ITEM_BOX_RESPAWN_SECS;
                    let item = pick_item(&mut rng, place);
                    if let Some(p) = self.players.get_mut(id) {
                        p.kart.item = Some(item);
                    }
                    break;
                }
            }
        }

        // Banana hits.
        let kart_data: Vec<(PlayerId, Vec2, bool, f32)> = self
            .players
            .iter()
            .map(|(id, p)| (*id, p.kart.pos, p.kart.finished, p.kart.star))
            .collect();
        self.bananas.retain(|b| {
            for (id, pos, finished, star) in &kart_data {
                if *finished || *star > 0.0 {
                    continue;
                }
                let dx = pos.x - b.pos.x;
                let dy = pos.y - b.pos.y;
                if dx * dx + dy * dy <= BANANA_HIT_RADIUS * BANANA_HIT_RADIUS {
                    if let Some(p) = self.players.get_mut(id) {
                        if p.kart.spin <= 0.0 {
                            p.kart.spin = SPIN_DURATION_SECS;
                            p.kart.speed *= 0.3;
                        }
                    }
                    return false;
                }
            }
            true
        });

        // Shell physics: move, bounce off road edges, despawn on age/bounce-out.
        let mut hit_pairs: Vec<(u32, PlayerId)> = Vec::new(); // (shell_id, victim_id)
        let karts_pos: Vec<(PlayerId, Vec2, bool, f32, u32)> = self
            .players
            .iter()
            .map(|(id, p)| (*id, p.kart.pos, p.kart.finished, p.kart.star, p.kart.id))
            .collect();
        let track = &self.track;
        self.shells.retain_mut(|sh| {
            sh.pos.x += sh.vel.x * dt;
            sh.pos.y += sh.vel.y * dt;
            sh.age += dt;
            if sh.age > SHELL_MAX_AGE {
                return false;
            }
            // World bounds: if shell leaves world, drop it.
            if sh.pos.x < 0.0 || sh.pos.x >= GAME_W || sh.pos.y < 0.0 || sh.pos.y >= GAME_H {
                return false;
            }
            // Bounce off road edges.
            let (d, along) = track.info(sh.pos);
            if d > track.edge_half {
                if sh.bounces_left == 0 {
                    return false;
                }
                let center = track.point_at(along);
                let nx_raw = sh.pos.x - center.x;
                let ny_raw = sh.pos.y - center.y;
                let len = (nx_raw * nx_raw + ny_raw * ny_raw).sqrt().max(0.001);
                let nx = nx_raw / len;
                let ny = ny_raw / len;
                let dot = sh.vel.x * nx + sh.vel.y * ny;
                sh.vel.x -= 2.0 * dot * nx;
                sh.vel.y -= 2.0 * dot * ny;
                let pushback = d - EDGE_HALF + 0.5;
                sh.pos.x -= nx * pushback;
                sh.pos.y -= ny * pushback;
                sh.bounces_left -= 1;
            }
            // Kart hits — skip the owner for the first ~0.2 s so it doesn't hit itself.
            for (id, pos, finished, star, kart_id) in &karts_pos {
                if *finished || *star > 0.0 {
                    continue;
                }
                if *kart_id == sh.owner && sh.age < 0.25 {
                    continue;
                }
                let dx = pos.x - sh.pos.x;
                let dy = pos.y - sh.pos.y;
                if dx * dx + dy * dy <= SHELL_HIT_RADIUS * SHELL_HIT_RADIUS {
                    hit_pairs.push((sh.id, *id));
                    return false;
                }
            }
            true
        });
        for (_shell_id, victim_id) in hit_pairs {
            if let Some(p) = self.players.get_mut(&victim_id) {
                if p.kart.spin <= 0.0 {
                    p.kart.spin = SPIN_DURATION_SECS;
                    p.kart.speed *= 0.3;
                }
            }
        }

        // Tick per-kart timers (spin, star).
        for p in self.players.values_mut() {
            if p.kart.spin > 0.0 {
                p.kart.spin = (p.kart.spin - dt).max(0.0);
            }
            if p.kart.star > 0.0 {
                p.kart.star = (p.kart.star - dt).max(0.0);
            }
        }
    }

    fn use_item(&mut self, id: PlayerId) {
        let (item, pos, angle) = {
            let p = match self.players.get_mut(&id) {
                Some(p) => p,
                None => return,
            };
            let Some(it) = p.kart.item.take() else { return; };
            (it, p.kart.pos, p.kart.angle)
        };
        match item {
            Item::Mushroom => {
                if let Some(p) = self.players.get_mut(&id) {
                    p.kart.boost = (p.kart.boost + MUSHROOM_BOOST_SECS).min(3.0);
                }
            }
            Item::Banana => {
                let drop_dist = 2.2;
                let bx = pos.x - drop_dist * angle.cos();
                let by = pos.y - drop_dist * angle.sin();
                let bid = self.next_banana_id;
                self.next_banana_id += 1;
                self.bananas.push(Banana {
                    id: bid,
                    pos: Vec2::new(bx, by),
                });
                if self.bananas.len() > 32 {
                    let drop = self.bananas.len() - 32;
                    self.bananas.drain(0..drop);
                }
            }
            Item::GreenShell => {
                // Spawn shell 1.5 wu in front of the kart, traveling forward.
                let spawn_x = pos.x + 1.5 * angle.cos();
                let spawn_y = pos.y + 1.5 * angle.sin();
                let sid = self.next_shell_id;
                self.next_shell_id += 1;
                self.shells.push(Shell {
                    id: sid,
                    pos: Vec2::new(spawn_x, spawn_y),
                    vel: Vec2::new(angle.cos() * SHELL_SPEED, angle.sin() * SHELL_SPEED),
                    owner: id,
                    bounces_left: SHELL_MAX_BOUNCES,
                    age: 0.0,
                });
                if self.shells.len() > 24 {
                    let drop = self.shells.len() - 24;
                    self.shells.drain(0..drop);
                }
            }
            Item::Star => {
                if let Some(p) = self.players.get_mut(&id) {
                    p.kart.star = STAR_DURATION_SECS;
                }
            }
            Item::Lightning => {
                // Strike everyone else (regardless of star — lightning bypasses star).
                let other_ids: Vec<PlayerId> = self
                    .players
                    .keys()
                    .copied()
                    .filter(|i| *i != id)
                    .collect();
                for other in other_ids {
                    if let Some(p) = self.players.get_mut(&other) {
                        if p.kart.finished {
                            continue;
                        }
                        p.kart.spin = LIGHTNING_VICTIM_SPIN;
                        p.kart.speed *= 0.25;
                        p.kart.star = 0.0; // wipe star too — lightning is the great equalizer
                    }
                }
                self.lightning_flash = LIGHTNING_FLASH_SECS;
            }
        }
    }

    fn compute_bot_inputs(&mut self, dt: f32) {
        // Bots auto-use any item they're carrying (Mushroom = boost, Banana = drop behind).
        let bot_ids_with_item: Vec<PlayerId> = self
            .players
            .iter()
            .filter(|(_, p)| p.is_bot && p.kart.item.is_some() && !p.kart.finished)
            .map(|(id, _)| *id)
            .collect();
        for id in bot_ids_with_item {
            self.use_item(id);
        }

        let ids: Vec<PlayerId> = self.players.keys().copied().collect();
        for id in ids {
            let (is_bot, finished, pos, angle, progress, lane) = {
                let p = &self.players[&id];
                (p.is_bot, p.kart.finished, p.kart.pos, p.kart.angle, p.kart.progress, p.bot_lane_offset)
            };
            if !is_bot || finished {
                continue;
            }
            let look = 9.0;
            let target_pt = self.track.point_at(progress + look);
            let fwd = self.track.forward_at(progress + look);
            let normal = fwd + std::f32::consts::FRAC_PI_2;
            let target = target_pt.add(Vec2::new(normal.cos(), normal.sin()).scale(lane));
            let dx = target.x - pos.x;
            let dy = target.y - pos.y;
            let want = dy.atan2(dx);
            let da = wrap_pi(want - angle);
            let max_turn = 2.8 * dt;
            let clamped = da.clamp(-max_turn, max_turn);

            let p = self.players.get_mut(&id).unwrap();
            p.input = InputState {
                throttle: true,
                brake: da.abs() > 1.2,
                left: clamped < -0.05,
                right: clamped > 0.05,
            };
            p.kart.angle += clamped; // bots get magical steering
        }
    }

    fn simulate(&mut self, dt: f32) {
        self.compute_bot_inputs(dt);
        self.tick_items(dt);

        let race_started = matches!(self.state, RaceState::Racing);
        let ids: Vec<PlayerId> = self.players.keys().copied().collect();

        for id in &ids {
            let p = self.players.get_mut(id).unwrap();
            if p.kart.finished {
                continue;
            }
            let on_grass = self.track.surface(p.kart.pos) == Surface::Grass;
            let starred = p.kart.star > 0.0;
            // Star bypasses grass slow-down.
            let max_speed_road = if starred { 30.0 * STAR_SPEED_MULT } else { 30.0 };
            let max_speed_grass = if starred { 30.0 * STAR_SPEED_MULT } else { 11.0 };
            let max_speed = if on_grass && !starred { max_speed_grass } else { max_speed_road };
            let accel = if on_grass && !starred { 13.0 } else { 38.0 };
            let drag = 6.5;
            let brake_decel = 60.0;

            if !race_started {
                p.kart.speed *= (1.0 - 4.0 * dt).max(0.0);
            } else {
                if p.input.throttle {
                    p.kart.speed += accel * dt;
                }
                if p.input.brake {
                    p.kart.speed -= brake_decel * dt;
                }
                p.kart.speed -= drag * dt;
                if p.kart.boost > 0.0 {
                    p.kart.boost -= dt;
                    p.kart.speed += 50.0 * dt;
                }
            }

            let cap = max_speed + if p.kart.boost > 0.0 { 12.0 } else { 0.0 };
            if p.kart.speed > cap {
                p.kart.speed = cap;
            }
            if p.kart.speed < -8.0 {
                p.kart.speed = -8.0;
            }
            if p.kart.speed.abs() < 0.3 && !p.input.throttle && !p.input.brake {
                p.kart.speed = 0.0;
            }

            // Spinning out: kart loses control + drops speed. No steering input
            // is honored, and the visual angle rotates 2π over SPIN_DURATION_SECS.
            if p.kart.spin > 0.0 {
                p.kart.angle += (std::f32::consts::TAU / SPIN_DURATION_SECS) * dt;
                p.kart.speed *= (1.0 - 3.0 * dt).max(0.0);
            } else if !p.is_bot && race_started {
                let speed_factor = (p.kart.speed.abs() / 6.0).clamp(0.0, 1.0);
                let turn_rate = 2.7 * speed_factor;
                if p.input.left {
                    p.kart.angle -= turn_rate * dt;
                }
                if p.input.right {
                    p.kart.angle += turn_rate * dt;
                }
            }

            let dx = p.kart.angle.cos() * p.kart.speed * dt;
            let dy = p.kart.angle.sin() * p.kart.speed * dt;
            let mut new_pos = Vec2::new(p.kart.pos.x + dx, p.kart.pos.y + dy);
            if new_pos.x < 1.0 {
                new_pos.x = 1.0;
                p.kart.speed *= 0.5;
            }
            if new_pos.x > GAME_W - 1.0 {
                new_pos.x = GAME_W - 1.0;
                p.kart.speed *= 0.5;
            }
            if new_pos.y < 1.0 {
                new_pos.y = 1.0;
                p.kart.speed *= 0.5;
            }
            if new_pos.y > GAME_H - 1.0 {
                new_pos.y = GAME_H - 1.0;
                p.kart.speed *= 0.5;
            }

            let (_, along) = self.track.info(new_pos);
            let total = self.track.total_length();
            let lap_base = (p.kart.progress / total).floor() * total;
            let candidates = [
                lap_base + along - total,
                lap_base + along,
                lap_base + along + total,
            ];
            let mut best = p.kart.progress;
            let mut best_d = f32::MAX;
            for c in candidates {
                let d = (c - p.kart.progress).abs();
                if d < best_d {
                    best = c;
                    best_d = d;
                }
            }
            // Limit per-tick progress jump.
            if (best - p.kart.progress).abs() < 6.0 {
                p.kart.progress = best;
            }
            let new_lap_i = (p.kart.progress / total).floor() as i32;
            if new_lap_i > p.kart.lap as i32 {
                p.kart.lap = new_lap_i.max(0) as u32;
                if p.kart.lap >= self.track.laps {
                    p.kart.finished = true;
                    p.kart.finish_time = Some(self.elapsed);
                    self.finish_count += 1;
                }
            }
            p.kart.pos = new_pos;
        }

        // Pairwise soft collisions.
        for i in 0..ids.len() {
            for j in (i + 1)..ids.len() {
                let (ai, bi) = (ids[i], ids[j]);
                let (apos, bpos) = {
                    let a = &self.players[&ai].kart;
                    let b = &self.players[&bi].kart;
                    (a.pos, b.pos)
                };
                let dx = bpos.x - apos.x;
                let dy = bpos.y - apos.y;
                let d2 = dx * dx + dy * dy;
                let min_d = 2.4;
                if d2 < min_d * min_d && d2 > 0.0001 {
                    let d = d2.sqrt();
                    let push = (min_d - d) * 0.5;
                    let nx = dx / d;
                    let ny = dy / d;
                    {
                        let a = &mut self.players.get_mut(&ai).unwrap().kart;
                        a.pos.x -= nx * push;
                        a.pos.y -= ny * push;
                        a.speed *= 0.85;
                    }
                    {
                        let b = &mut self.players.get_mut(&bi).unwrap().kart;
                        b.pos.x += nx * push;
                        b.pos.y += ny * push;
                        b.speed *= 0.85;
                    }
                }
            }
        }
    }

    fn update_places(&mut self) {
        let mut order: Vec<_> = self
            .players
            .iter()
            .map(|(id, p)| (*id, p.kart.finish_time, p.kart.progress))
            .collect();
        order.sort_by(|a, b| match (a.1, b.1) {
            (Some(ta), Some(tb)) => ta.partial_cmp(&tb).unwrap_or(std::cmp::Ordering::Equal),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal),
        });
        for (place, (id, _, _)) in order.into_iter().enumerate() {
            if let Some(p) = self.players.get_mut(&id) {
                p.kart.place = (place + 1) as u32;
            }
        }
    }

    fn send_results(&self) {
        let mut karts: Vec<&Kart> = self.players.values().map(|p| &p.kart).collect();
        karts.sort_by_key(|k| k.place);
        let results: Vec<RaceResult> = karts
            .into_iter()
            .map(|k| RaceResult {
                name: k.name.clone(),
                place: k.place,
                finish_time: k.finish_time,
                is_bot: k.is_bot,
            })
            .collect();
        self.broadcast(&ServerMsg::Finished { results });
    }

    fn state_msg(&self) -> ServerMsg {
        let mut karts: Vec<Kart> = self.players.values().map(|p| p.kart.clone()).collect();
        karts.sort_by_key(|k| k.id);
        ServerMsg::State {
            time: self.elapsed,
            race_state: self.state,
            countdown: self.countdown,
            track: self.track_id,
            karts,
            item_boxes: self.item_boxes.clone(),
            bananas: self.bananas.clone(),
            shells: self.shells.clone(),
            lightning_flash: self.lightning_flash,
        }
    }
}

async fn run_connection(stream: TcpStream, game: Arc<Mutex<Game>>) -> Result<()> {
    stream.set_nodelay(true).ok();
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read).lines();
    // Bound the time we'll wait for a Join. Stops idle TCP clients from
    // holding tokio tasks open forever.
    let first = match tokio::time::timeout(Duration::from_secs(5), reader.next_line()).await {
        Ok(Ok(Some(l))) => l,
        _ => return Ok(()),
    };
    let join: ClientMsg = match serde_json::from_str(&first) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    let name = match join {
        ClientMsg::Join { name } => {
            let t: String = name.trim().chars().take(16).collect();
            if t.is_empty() { "Racer".into() } else { t }
        }
        _ => return Ok(()),
    };

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<ServerMsg>();

    let my_id = {
        let mut g = game.lock().await;
        match g.add_human(name.clone(), out_tx.clone()) {
            Ok(id) => id,
            Err(reject) => {
                let _ = out_tx.send(ServerMsg::Bye { reason: reject.reason().into() });
                drop(out_tx);
                while let Some(msg) = out_rx.recv().await {
                    let s = serde_json::to_string(&msg)?;
                    let _ = write.write_all(s.as_bytes()).await;
                    let _ = write.write_all(b"\n").await;
                }
                return Ok(());
            }
        }
    };

    {
        let g = game.lock().await;
        let _ = out_tx.send(ServerMsg::Welcome {
            you: my_id,
            max_players: MAX_PLAYERS,
            total_laps: g.track.laps,
        });
        let (names, ready) = g.lobby();
        g.broadcast(&ServerMsg::Lobby { names, ready, track: g.track_id });
    }

    let writer_handle = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            let s = match serde_json::to_string(&msg) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if write.write_all(s.as_bytes()).await.is_err() {
                break;
            }
            if write.write_all(b"\n").await.is_err() {
                break;
            }
        }
    });

    while let Some(line) = reader.next_line().await? {
        let msg: ClientMsg = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(_) => continue,
        };
        match msg {
            ClientMsg::Join { .. } => {}
            ClientMsg::Ready => {
                let mut g = game.lock().await;
                if let Some(p) = g.players.get_mut(&my_id) {
                    p.ready = true;
                }
                let (names, ready) = g.lobby();
                g.broadcast(&ServerMsg::Lobby { names, ready, track: g.track_id });
                g.maybe_start();
            }
            ClientMsg::Input(s) => {
                let mut g = game.lock().await;
                if let Some(p) = g.players.get_mut(&my_id) {
                    if !p.is_bot {
                        p.input = s;
                    }
                }
            }
            ClientMsg::UseItem => {
                let mut g = game.lock().await;
                if g.state == RaceState::Racing {
                    g.use_item(my_id);
                }
            }
            ClientMsg::SelectTrack(track) => {
                let mut g = game.lock().await;
                g.set_track(track);
                let (names, ready) = g.lobby();
                g.broadcast(&ServerMsg::Lobby { names, ready, track: g.track_id });
            }
        }
    }

    {
        let mut g = game.lock().await;
        g.players.remove(&my_id);
        // Only re-pack the grid while we're back in the lobby — during
        // Countdown / Racing / Finished, remaining karts must keep their
        // in-flight positions or they'd get teleported back to the start.
        if g.state == RaceState::Waiting {
            g.rebuild_grid();
        }
        let (names, ready) = g.lobby();
        g.broadcast(&ServerMsg::Lobby { names, ready, track: g.track_id });
        // If the last human left and only bots remain, drop the race entirely.
        if g.state != RaceState::Waiting && g.players.values().all(|p| p.is_bot) {
            g.state = RaceState::Waiting;
            g.countdown = 0.0;
            g.elapsed = 0.0;
            g.finish_count = 0;
            g.players.clear();
        }
    }
    drop(out_tx);
    let _ = writer_handle.await;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "0.0.0.0:4321".into());
    let listener = TcpListener::bind(&addr).await?;
    let local = listener.local_addr()?;
    println!("🏁 multiblex-server listening on {local}");
    println!("   max players: {MAX_PLAYERS}  |  laps: {TOTAL_LAPS}  |  tick: {TICK_HZ} Hz");

    let game = Arc::new(Mutex::new(Game::new()));

    let tick_game = game.clone();
    tokio::spawn(async move {
        let mut iv = interval(Duration::from_millis(1000 / TICK_HZ as u64));
        let mut last = Instant::now();
        loop {
            iv.tick().await;
            let now = Instant::now();
            let dt = (now - last).as_secs_f32().min(0.1);
            last = now;
            let snapshot = {
                let mut g = tick_game.lock().await;
                g.tick(dt);
                g.state_msg()
            };
            let g = tick_game.lock().await;
            g.broadcast(&snapshot);
        }
    });

    loop {
        let (sock, peer) = listener.accept().await?;
        println!("→ connection from {peer}");
        let game = game.clone();
        tokio::spawn(async move {
            if let Err(e) = run_connection(sock, game).await {
                eprintln!("connection error from {peer}: {e}");
            } else {
                println!("← connection from {peer} closed");
            }
        });
    }
}

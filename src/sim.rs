//! A self-contained ecosystem simulation on a **bounded** grid.
//!
//! Two kinds of creatures share an arena that is fully enclosed by solid walls:
//!   * **Prey** (green→yellow arrows) — forage for food pellets, flee from predators.
//!   * **Predators** (cyan→blue chevrons) — hunt prey, gaining energy by consuming them.
//!
//! Energy recycles in a closed loop: `predator → poop → food → prey → predator`. Every
//! creature burns energy each tick (metabolism) and reproduces when well-fed. Predators
//! excrete waste (poop), which decomposes into food pellets over time — the only source of
//! new food. The mouse can also drop extra food or inject creatures to nudge the balance.
//!
//! **Containment is a hard invariant:** the grid is `[0, w) × [0, h)` with solid walls at
//! every edge. Creatures *reflect* off the walls (their heading bounces) and can never
//! leave the arena — there is no wrap-around / torus anywhere in this module.

use crate::color::hsv_to_rgb;
use crate::config::Config;
use crate::rng::{Rng, seed_from_time};
use ratatui::buffer::Buffer;
use ratatui::style::Color;

/// Which kind of creature an entity is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Prey,
    Predator,
}

/// A single creature living on the bounded grid.
struct Creature {
    /// Grid column in `[0, w)`.
    x: u16,
    /// Grid row in `[0, h)`.
    y: u16,
    /// Heading, one of 8 compass points (`dx`, `dy` ∈ {-1, 0, 1}, not both zero).
    dx: i8,
    dy: i8,
    /// Current energy level.
    energy: u32,
    kind: Kind,
    /// Ticks until this predator excretes a poop pellet (0 for prey).
    poop_timer: u32,
}

/// The 8 compass directions (cardinals first, then diagonals).
const DIRECTIONS: [(i8, i8); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (-1, 1),
    (1, -1),
    (-1, -1),
];

/// Pick a random heading.
fn random_heading(rng: &mut Rng) -> (i8, i8) {
    DIRECTIONS[rng.below(8) as usize]
}

/// Squared Euclidean distance between two grid cells (plain, non-wrapping).
fn dist2(ax: u16, ay: u16, bx: u16, by: u16) -> i32 {
    let dx = ax as i32 - bx as i32;
    let dy = ay as i32 - by as i32;
    dx * dx + dy * dy
}

/// Advance a coordinate by `vel * speed`, **reflecting** off the `[0, size)` bounds.
///
/// Returns the new (in-bounds) position and the possibly-reflected velocity component.
/// This is what makes creatures bounce off the walls instead of escaping them.
fn step_bounded(pos: u16, vel: i8, speed: i32, size: u16) -> (u16, i8) {
    let hi = size as i32 - 1;
    let mut p = pos as i32 + vel as i32 * speed;
    let mut v = vel as i32;
    if p < 0 {
        p = 0;
        v = -v;
    } else if p > hi {
        p = hi;
        v = -v;
    }
    (p as u16, v as i8)
}

// ── Glyphs & colours ─────────────────────────────────────────────────────────

/// Map a heading to a prey directional arrow glyph.
fn prey_char(dx: i8, dy: i8) -> char {
    match (dx, dy) {
        (1, 0) => '→',
        (-1, 0) => '←',
        (0, 1) => '↓',
        (0, -1) => '↑',
        (1, 1) => '↘',
        (-1, 1) => '↙',
        (1, -1) => '↗',
        (-1, -1) => '↖',
        _ => '•',
    }
}

/// Map a heading to a predator chevron glyph (visually distinct from prey arrows).
fn predator_char(dx: i8, dy: i8) -> char {
    match (dx, dy) {
        (1, 0) => '>',
        (-1, 0) => '<',
        (0, 1) => 'v',
        (0, -1) => '^',
        (1, 1) => '⋱',
        (-1, 1) => '⋳',
        (1, -1) => '⋰',
        (-1, -1) => '⋴',
        _ => '·',
    }
}

/// Prey colour: dim green (starving) → bright yellow-green (well-fed).
fn prey_color(energy: u32, threshold: u32) -> (u8, u8, u8) {
    let t = (energy as f64 / threshold.max(1) as f64).min(1.0);
    let hue = 120.0 - t * 60.0; // green → yellow
    let sat = 0.8 - t * 0.1;
    let val = 0.35 + t * 0.65;
    hsv_to_rgb(hue, sat, val)
}

/// Predator colour: dim cyan (starving) → bright blue (well-fed).
/// Stays in the 180°–240° hue range so it never overlaps with prey (green/yellow).
fn predator_color(energy: u32, threshold: u32) -> (u8, u8, u8) {
    let t = (energy as f64 / threshold.max(1) as f64).min(1.0);
    let hue = 180.0 + t * 60.0; // cyan (180°) → blue (240°)
    hsv_to_rgb(hue, 0.9, 0.4 + t * 0.6)
}

/// Poop colour: dark brown (fresh) → greenish (about to decompose into food).
fn poop_color(remaining: u8, total: u32) -> (u8, u8, u8) {
    let t = (1.0 - remaining as f64 / total.max(1) as f64).clamp(0.0, 1.0);
    let hue = 30.0 + t * 90.0; // brown (30°) → green (120°)
    hsv_to_rgb(hue, 0.55, 0.35 + t * 0.35)
}

/// Poop glyph: **grows** from a small dot (fresh) into a big circle (ripe, about to
/// decompose into food). This reverses the old "big circle → dots" look so a pellet
/// visibly *grows* over its lifetime before it bursts into a cluster of food.
fn poop_glyph(remaining: u8, total: u32) -> char {
    let t = (1.0 - remaining as f64 / total.max(1) as f64).clamp(0.0, 1.0);
    if t < 0.34 {
        '·' // fresh: small dot
    } else if t < 0.67 {
        '•' // mid-life: medium dot
    } else {
        '●' // ripe: big circle, about to decompose into food
    }
}

// ── Simulation ───────────────────────────────────────────────────────────────

/// A bounded, fully-contained ecosystem.
pub(crate) struct Sim {
    /// Interior grid width (playable columns). Creatures live in `[0, w)`.
    w: u16,
    /// Interior grid height (playable rows). Creatures live in `[0, h)`.
    h: u16,
    /// All living creatures.
    creatures: Vec<Creature>,
    /// Food occupancy, one bool per cell, indexed `y * w + x`.
    food: Vec<bool>,
    /// Poop occupancy, one decay countdown (u8) per cell, indexed `y * w + x`.
    /// 0 = empty; >0 = ticks remaining before it decomposes into food.
    poop: Vec<u8>,
    /// Deterministic PRNG for all simulation randomness.
    rng: Rng,
    /// Tunable parameters (copied from [`Config`]).
    cfg: Config,
    /// Last known cursor position (interior coords); used as the injection/drop target.
    cursor: Option<(u16, u16)>,
}

impl Sim {
    /// Create a new ecosystem of `w × h` interior cells and pre-populate it.
    pub(crate) fn new(w: u16, h: u16, config: &Config) -> Self {
        Self::new_with_seed(w, h, config, seed_from_time())
    }

    /// Create a new ecosystem with a deterministic PRNG seed (used by tests).
    pub(crate) fn new_with_seed(w: u16, h: u16, config: &Config, seed: u64) -> Self {
        let w = w.max(1);
        let h = h.max(1);

        let mut sim = Self {
            w,
            h,
            creatures: Vec::new(),
            food: vec![false; (w as usize) * (h as usize)],
            poop: vec![0; (w as usize) * (h as usize)],
            rng: Rng::new(seed),
            cfg: config.clone(),
            cursor: None,
        };

        for _ in 0..config.initial_prey {
            sim.spawn_random(Kind::Prey, config.initial_energy);
        }
        for _ in 0..config.initial_predators {
            sim.spawn_random(Kind::Predator, config.predator_initial_energy);
        }
        for _ in 0..config.initial_food {
            sim.place_random_food();
        }

        // Pre-run so the scene is populated and creatures have started moving.
        for _ in 0..10 {
            sim.tick();
        }

        sim
    }

    /// Resize the arena, keeping existing creatures (clamped into the new bounds).
    pub(crate) fn resize(&mut self, w: u16, h: u16) {
        let w = w.max(1);
        let h = h.max(1);
        if w == self.w && h == self.h {
            return;
        }
        self.w = w;
        self.h = h;

        // Keep every creature inside the new bounds.
        for c in &mut self.creatures {
            c.x = c.x.min(w - 1);
            c.y = c.y.min(h - 1);
        }

        // Re-seed food for the new area (old layout no longer maps cleanly).
        self.food = vec![false; (w as usize) * (h as usize)];
        self.poop = vec![0; (w as usize) * (h as usize)];
        for _ in 0..self.cfg.initial_food {
            self.place_random_food();
        }
    }

    /// Record the cursor position (interior coords) as the injection/drop target.
    pub(crate) fn set_cursor(&mut self, x: u16, y: u16) {
        let cx = x.min(self.w.saturating_sub(1));
        let cy = y.min(self.h.saturating_sub(1));
        self.cursor = Some((cx, cy));
    }

    /// Plant a plus-shaped cluster of food at the cursor (or arena centre if unset).
    pub(crate) fn drop_food(&mut self) {
        let (cx, cy) = self.cursor.unwrap_or((self.w / 2, self.h / 2));
        const OFFSETS: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
        for (dx, dy) in OFFSETS {
            let x = (cx as i32 + dx).clamp(0, self.w as i32 - 1) as u16;
            let y = (cy as i32 + dy).clamp(0, self.h as i32 - 1) as u16;
            self.food[y as usize * self.w as usize + x as usize] = true;
        }
    }

    /// Inject `count` prey at the cursor (or arena centre if the mouse hasn't moved).
    pub(crate) fn inject_prey(&mut self, count: usize) {
        self.inject(Kind::Prey, count);
    }

    /// Inject `count` predators at the cursor (or arena centre if the mouse hasn't moved).
    pub(crate) fn inject_predator(&mut self, count: usize) {
        self.inject(Kind::Predator, count);
    }

    /// Spawn `count` creatures of `kind` clustered around the injection target.
    fn inject(&mut self, kind: Kind, count: usize) {
        let (cx, cy) = self.cursor.unwrap_or((self.w / 2, self.h / 2));
        for _ in 0..count {
            // Small random scatter around the target, clamped into the arena.
            let ox =
                (self.rng.below(3) as i32 - 1).clamp(-(cx as i32), self.w as i32 - 1 - cx as i32);
            let oy =
                (self.rng.below(3) as i32 - 1).clamp(-(cy as i32), self.h as i32 - 1 - cy as i32);
            let x = (cx as i32 + ox) as u16;
            let y = (cy as i32 + oy) as u16;
            let (dx, dy) = random_heading(&mut self.rng);
            let energy = match kind {
                Kind::Prey => self.cfg.initial_energy,
                Kind::Predator => self.cfg.predator_initial_energy,
            };
            let poop_timer = if kind == Kind::Predator {
                1 + self.rng.below(self.cfg.predator_poop_interval.max(1))
            } else {
                0
            };
            self.creatures.push(Creature {
                x,
                y,
                dx,
                dy,
                energy,
                kind,
                poop_timer,
            });
        }
    }

    /// Advance the ecosystem by one tick.
    pub(crate) fn tick(&mut self) {
        self.sense_and_steer();
        self.move_creatures();
        self.eat();
        self.poop_system();
        self.decay_poop();
        self.metabolise();
        self.reproduce();
    }

    // ── Population queries (for the HUD) ─────────────────────────────────────

    pub(crate) fn prey_count(&self) -> usize {
        self.creatures
            .iter()
            .filter(|c| c.kind == Kind::Prey)
            .count()
    }

    pub(crate) fn predator_count(&self) -> usize {
        self.creatures
            .iter()
            .filter(|c| c.kind == Kind::Predator)
            .count()
    }

    pub(crate) fn food_count(&self) -> usize {
        self.food.iter().filter(|&&b| b).count()
    }

    pub(crate) fn poop_count(&self) -> usize {
        self.poop.iter().filter(|&&b| b > 0).count()
    }

    // ── Spawning helpers ─────────────────────────────────────────────────────

    fn spawn_random(&mut self, kind: Kind, energy: u32) {
        let x = self.rng.below(self.w as u32) as u16;
        let y = self.rng.below(self.h as u32) as u16;
        let (dx, dy) = random_heading(&mut self.rng);
        let poop_timer = if kind == Kind::Predator {
            1 + self.rng.below(self.cfg.predator_poop_interval.max(1))
        } else {
            0
        };
        self.creatures.push(Creature {
            x,
            y,
            dx,
            dy,
            energy,
            kind,
            poop_timer,
        });
    }

    fn place_random_food(&mut self) {
        let x = self.rng.below(self.w as u32) as u16;
        let y = self.rng.below(self.h as u32) as u16;
        self.food[y as usize * self.w as usize + x as usize] = true;
    }

    /// Each predator excretes a poop pellet on its own cell once its timer expires.
    ///
    /// This is the entry point of the recycling loop: predators turn what they eat into
    /// waste, and that waste is what eventually becomes food for the prey.
    fn poop_system(&mut self) {
        let interval = self.cfg.predator_poop_interval.max(1);
        for c in &mut self.creatures {
            if c.kind != Kind::Predator {
                continue;
            }
            if c.poop_timer > 0 {
                c.poop_timer -= 1;
            }
            if c.poop_timer == 0 {
                let idx = c.y as usize * self.w as usize + c.x as usize;
                self.poop[idx] = self.cfg.poop_decay_ticks.max(1) as u8;
                // Desync: reset to a random phase in [1, interval].
                c.poop_timer = 1 + self.rng.below(interval);
            }
        }
    }

    /// Age every poop pellet; when one fully decomposes it becomes a small cluster of food.
    fn decay_poop(&mut self) {
        const OFFSETS: [(i32, i32); 9] = [
            (0, 0),
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (-1, 1),
            (1, -1),
            (-1, -1),
        ];
        let yield_n = self.cfg.poop_food_yield.min(OFFSETS.len());
        for i in 0..self.poop.len() {
            if self.poop[i] > 0 {
                self.poop[i] -= 1;
                if self.poop[i] == 0 {
                    // Fully decomposed: release a cluster of food around this cell.
                    let cx = (i % self.w as usize) as i32;
                    let cy = (i / self.w as usize) as i32;
                    for &(dx, dy) in OFFSETS.iter().take(yield_n) {
                        let x = (cx + dx).clamp(0, self.w as i32 - 1) as u16;
                        let y = (cy + dy).clamp(0, self.h as i32 - 1) as u16;
                        self.food[y as usize * self.w as usize + x as usize] = true;
                    }
                }
            }
        }
    }

    // ── Behaviour systems ────────────────────────────────────────────────────

    /// Update each creature's heading:
    ///   * **Prey** — flee the nearest predator (priority), else seek food, else wander.
    ///   * **Predator** — seek the nearest prey, else wander with inertia.
    fn sense_and_steer(&mut self) {
        let cfg = &self.cfg;

        // Snapshot positions up front so we can borrow `creatures` mutably afterwards.
        let predators: Vec<(u16, u16)> = self
            .creatures
            .iter()
            .filter(|c| c.kind == Kind::Predator)
            .map(|c| (c.x, c.y))
            .collect();
        let prey: Vec<(u16, u16)> = self
            .creatures
            .iter()
            .filter(|c| c.kind == Kind::Prey)
            .map(|c| (c.x, c.y))
            .collect();
        let foods: Vec<(u16, u16)> = (0..self.food.len())
            .filter(|&i| self.food[i])
            .map(|i| (i as u16 % self.w, i as u16 / self.w))
            .collect();

        for c in &mut self.creatures {
            let (ndx, ndy) = match c.kind {
                Kind::Prey => {
                    // ── Flee the nearest predator within range (priority). ──
                    let flee_sq = cfg.prey_flee_radius.pow(2) as i32;
                    let mut threat: Option<(u16, u16)> = None;
                    let mut threat_d = i32::MAX;
                    for &(px, py) in &predators {
                        let d = dist2(c.x, c.y, px, py);
                        if d <= flee_sq && d < threat_d {
                            threat_d = d;
                            threat = Some((px, py));
                        }
                    }

                    if let Some((px, py)) = threat {
                        // Steer AWAY from the predator.
                        let ax = (c.x as i32 - px as i32).signum() as i8;
                        let ay = (c.y as i32 - py as i32).signum() as i8;
                        if ax == 0 && ay == 0 {
                            random_heading(&mut self.rng)
                        } else {
                            (ax, ay)
                        }
                    } else {
                        // ── Seek the nearest food within range, else wander. ──
                        let radius_sq = cfg.prey_sense_radius.pow(2) as i32;
                        let mut best: Option<(u16, u16)> = None;
                        let mut best_d = i32::MAX;
                        for &(fx, fy) in &foods {
                            let d = dist2(c.x, c.y, fx, fy);
                            if d <= radius_sq && d < best_d {
                                best_d = d;
                                best = Some((fx, fy));
                            }
                        }

                        match best {
                            Some((fx, fy)) => {
                                let ax = (fx as i32 - c.x as i32).signum() as i8;
                                let ay = (fy as i32 - c.y as i32).signum() as i8;
                                if ax == 0 && ay == 0 {
                                    (c.dx, c.dy)
                                } else {
                                    (ax, ay)
                                }
                            }
                            None => Self::wander(&mut self.rng, c.dx, c.dy),
                        }
                    }
                }

                Kind::Predator => {
                    // ── Seek the nearest prey within range, else wander. ──
                    let radius_sq = cfg.predator_sense_radius.pow(2) as i32;
                    let mut best: Option<(u16, u16)> = None;
                    let mut best_d = i32::MAX;
                    for &(px, py) in &prey {
                        let d = dist2(c.x, c.y, px, py);
                        if d <= radius_sq && d < best_d {
                            best_d = d;
                            best = Some((px, py));
                        }
                    }

                    match best {
                        Some((px, py)) => {
                            let ax = (px as i32 - c.x as i32).signum() as i8;
                            let ay = (py as i32 - c.y as i32).signum() as i8;
                            if ax == 0 && ay == 0 {
                                (c.dx, c.dy)
                            } else {
                                (ax, ay)
                            }
                        }
                        None => Self::wander(&mut self.rng, c.dx, c.dy),
                    }
                }
            };

            c.dx = ndx;
            c.dy = ndy;
        }
    }

    /// Keep the current heading most of the time; occasionally turn randomly.
    fn wander(rng: &mut Rng, cur_dx: i8, cur_dy: i8) -> (i8, i8) {
        if rng.below(10) < 7 {
            (cur_dx, cur_dy)
        } else {
            random_heading(rng)
        }
    }

    /// Advance each creature along its heading, reflecting off the walls.
    /// Predators move 2 cells per tick; prey move 1 cell per tick.
    fn move_creatures(&mut self) {
        for c in &mut self.creatures {
            let speed = match c.kind {
                Kind::Predator => 2,
                Kind::Prey => 1,
            };
            // Reflect each axis independently so diagonal motion bounces off corners.
            let (nx, ndx) = step_bounded(c.x, c.dx, speed, self.w);
            let (ny, ndy) = step_bounded(c.y, c.dy, speed, self.h);

            // If a heading component was zero it stays zero; the other is always non-zero,
            // so the resulting heading is never (0, 0). Guard just in case.
            if ndx == 0 && ndy == 0 {
                let (rx, ry) = random_heading(&mut self.rng);
                c.dx = rx;
                c.dy = ry;
            } else {
                c.dx = ndx;
                c.dy = ndy;
            }

            c.x = nx;
            c.y = ny;
        }
    }

    /// Prey eat the food pellet on their own cell; predators eat one nearby prey.
    fn eat(&mut self) {
        // ── 1. Prey consume food at their position. ──
        for c in &mut self.creatures {
            if c.kind == Kind::Prey {
                let idx = c.y as usize * self.w as usize + c.x as usize;
                if self.food[idx] {
                    self.food[idx] = false;
                    c.energy += self.cfg.prey_food_energy;
                }
            }
        }

        // ── 2. Predators consume the nearest prey within Chebyshev distance ≤ 1. ──
        let mut eaten_prey: Vec<usize> = Vec::new();
        let mut gains: Vec<(usize, u32)> = Vec::new(); // (predator index, energy gained)
        let catch_pct = (self.cfg.predator_catch_chance * 100.0) as u32;

        for (pi, p) in self.creatures.iter().enumerate() {
            if p.kind != Kind::Predator {
                continue;
            }
            for (qi, q) in self.creatures.iter().enumerate() {
                if q.kind != Kind::Prey || eaten_prey.contains(&qi) {
                    continue;
                }
                let dx = (p.x as i32 - q.x as i32).abs();
                let dy = (p.y as i32 - q.y as i32).abs();
                if dx <= 1 && dy <= 1 {
                    // The catch is not guaranteed — prey can slip away even when cornered.
                    if self.rng.below(100) < catch_pct {
                        let gain = (q.energy as f64 * self.cfg.predator_prey_energy_gain) as u32;
                        gains.push((pi, gain));
                        eaten_prey.push(qi);
                    }
                    break; // one prey per predator per tick, caught or not
                }
            }
        }

        for (pi, gain) in gains {
            self.creatures[pi].energy += gain;
        }
        if !eaten_prey.is_empty() {
            // Remove from the back first so earlier indices stay valid.
            eaten_prey.sort_unstable();
            eaten_prey.dedup();
            for &i in eaten_prey.iter().rev() {
                self.creatures.remove(i);
            }
        }
    }

    /// Drain energy from every creature (per-type cost); starved creatures die.
    fn metabolise(&mut self) {
        let mut alive = Vec::with_capacity(self.creatures.len());
        for c in self.creatures.drain(..) {
            let cost = match c.kind {
                Kind::Prey => self.cfg.prey_metabolism_cost,
                Kind::Predator => self.cfg.predator_metabolism_cost,
            };
            if c.energy > cost {
                alive.push(Creature {
                    energy: c.energy - cost,
                    ..c
                });
            }
        }
        self.creatures = alive;
    }

    /// Well-fed creatures reproduce, capped per type.
    ///
    /// Reproduction uses a **fixed cost** rather than splitting the parent's energy in
    /// half. The parent pays `*_repro_cost` (kept below the reproduce threshold so it
    /// never starves immediately after splitting) and the child starts fresh at its
    /// type's initial energy. This removes the "death spiral" where a barely-fed parent
    /// produced a weak child and both were left too weak to survive — the main reason
    /// predator populations used to collapse.
    fn reproduce(&mut self) {
        let prey_cap = self.capacity(Kind::Prey);
        let pred_cap = self.capacity(Kind::Predator);
        let mut prey_left = prey_cap.saturating_sub(self.prey_count());
        let mut pred_left = pred_cap.saturating_sub(self.predator_count());

        let mut babies: Vec<Creature> = Vec::new();
        for c in &mut self.creatures {
            match c.kind {
                Kind::Prey => {
                    if prey_left > 0
                        && c.energy >= self.cfg.prey_reproduce_threshold
                        && c.energy >= self.cfg.prey_repro_cost
                    {
                        c.energy -= self.cfg.prey_repro_cost;
                        babies.push(Self::make_baby(
                            &mut self.rng,
                            c,
                            Kind::Prey,
                            self.cfg.initial_energy,
                            self.w,
                            self.h,
                            self.cfg.predator_poop_interval,
                        ));
                        prey_left -= 1;
                    }
                }
                Kind::Predator => {
                    if pred_left > 0
                        && c.energy >= self.cfg.predator_reproduce_threshold
                        && c.energy >= self.cfg.predator_repro_cost
                    {
                        c.energy -= self.cfg.predator_repro_cost;
                        babies.push(Self::make_baby(
                            &mut self.rng,
                            c,
                            Kind::Predator,
                            self.cfg.predator_initial_energy,
                            self.w,
                            self.h,
                            self.cfg.predator_poop_interval,
                        ));
                        pred_left -= 1;
                    }
                }
            }
        }
        self.creatures.extend(babies);
    }

    /// Population cap for a creature type, scaled to the arena size.
    fn capacity(&self, kind: Kind) -> usize {
        let cells = (self.w as usize) * (self.h as usize);
        match kind {
            Kind::Prey => cells / 4,
            Kind::Predator => cells / 16,
        }
    }

    /// Spawn a child one cell ahead of its parent (clamped into bounds), with a mutated heading.
    fn make_baby(
        rng: &mut Rng,
        parent: &Creature,
        kind: Kind,
        energy: u32,
        w: u16,
        h: u16,
        poop_interval: u32,
    ) -> Creature {
        let (dx, dy) = if rng.below(10) < 3 {
            random_heading(rng)
        } else {
            (parent.dx, parent.dy)
        };
        let x = (parent.x as i32 + parent.dx as i32).clamp(0, w as i32 - 1) as u16;
        let y = (parent.y as i32 + parent.dy as i32).clamp(0, h as i32 - 1) as u16;
        let poop_timer = if kind == Kind::Predator {
            1 + rng.below(poop_interval.max(1))
        } else {
            0
        };
        Creature {
            x,
            y,
            dx,
            dy,
            energy,
            kind,
            poop_timer,
        }
    }

    // ── Rendering ────────────────────────────────────────────────────────────

    /// Draw food and creatures into the buffer at interior origin `(ox, oy)`.
    ///
    /// The caller is responsible for clearing the area and drawing the walls/HUD.
    pub(crate) fn render(&self, buf: &mut Buffer, ox: u16, oy: u16) {
        // Poop first (bottom layer), then food, then creatures on top.
        for y in 0..self.h {
            for x in 0..self.w {
                let idx = y as usize * self.w as usize + x as usize;
                if self.poop[idx] > 0 {
                    let cell = &mut buf[(ox + x, oy + y)];
                    cell.set_char(poop_glyph(self.poop[idx], self.cfg.poop_decay_ticks));
                    let (r, g, b) = poop_color(self.poop[idx], self.cfg.poop_decay_ticks);
                    cell.set_fg(Color::Rgb(r, g, b));
                }
            }
        }

        // Food (creatures overwrite on top).
        for y in 0..self.h {
            for x in 0..self.w {
                if self.food[y as usize * self.w as usize + x as usize] {
                    let cell = &mut buf[(ox + x, oy + y)];
                    cell.set_char('·').set_fg(Color::Rgb(0, 200, 80));
                }
            }
        }

        // Creatures on top, coloured by energy.
        for c in &self.creatures {
            let cell = &mut buf[(ox + c.x, oy + c.y)];
            match c.kind {
                Kind::Prey => {
                    cell.set_char(prey_char(c.dx, c.dy));
                    let (r, g, b) = prey_color(c.energy, self.cfg.prey_reproduce_threshold);
                    cell.set_fg(Color::Rgb(r, g, b));
                }
                Kind::Predator => {
                    cell.set_char(predator_char(c.dx, c.dy));
                    let (r, g, b) = predator_color(c.energy, self.cfg.predator_reproduce_threshold);
                    cell.set_fg(Color::Rgb(r, g, b));
                }
            }
        }
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> Config {
        Config::defaults()
    }

    /// Assert the **containment invariant**: every creature is strictly inside `[0,w)×[0,h)`.
    fn assert_contained(sim: &Sim) {
        for c in &sim.creatures {
            assert!(c.x < sim.w, "creature x={} escaped width {}", c.x, sim.w);
            assert!(c.y < sim.h, "creature y={} escaped height {}", c.y, sim.h);
        }
    }

    #[test]
    fn creatures_never_escape_the_arena() {
        let cfg = test_config();
        let mut sim = Sim::new(40, 20, &cfg);
        for _ in 0..500 {
            sim.tick();
            assert_contained(&sim);
        }
    }

    #[test]
    fn creatures_stay_in_on_tiny_arena() {
        let cfg = test_config();
        let mut sim = Sim::new(3, 3, &cfg);
        for _ in 0..200 {
            sim.tick();
            assert_contained(&sim);
        }
    }

    #[test]
    fn step_bounded_reflects_off_walls() {
        // Moving right into the right wall reflects back left.
        let (p, v) = step_bounded(9, 1, 1, 10);
        assert_eq!(p, 9);
        assert_eq!(v, -1);

        // Moving left into the left wall reflects back right.
        let (p, v) = step_bounded(0, -1, 1, 10);
        assert_eq!(p, 0);
        assert_eq!(v, 1);

        // A fast predator overshooting the wall clamps to it and bounces.
        let (p, v) = step_bounded(8, 2, 2, 10);
        assert_eq!(p, 9);
        assert_eq!(v, -2);

        // Interior motion is unaffected.
        let (p, v) = step_bounded(4, 1, 1, 10);
        assert_eq!((p, v), (5, 1));
    }

    #[test]
    fn prey_eats_food_on_own_cell() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food.clear();
        sim.food = vec![false; 20 * 10];

        let prey = Creature {
            x: 5,
            y: 5,
            dx: 1,
            dy: 0,
            energy: 10,
            kind: Kind::Prey,
            poop_timer: 0,
        };
        sim.creatures.push(prey);
        sim.food[5 * 20 + 5] = true;

        sim.eat();

        assert_eq!(sim.creatures[0].energy, 10 + cfg.prey_food_energy);
        assert!(!sim.food[5 * 20 + 5], "food should be consumed");
    }

    #[test]
    fn predator_eats_adjacent_prey() {
        let mut cfg = test_config();
        cfg.predator_catch_chance = 1.0; // make the catch deterministic for this test
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food = vec![false; 20 * 10];

        let prey_energy = 30u32;
        sim.creatures.push(Creature {
            x: 5,
            y: 5,
            dx: 1,
            dy: 0,
            energy: prey_energy,
            kind: Kind::Prey,
            poop_timer: 0,
        });
        sim.creatures.push(Creature {
            x: 6,
            y: 5,
            dx: -1,
            dy: 0,
            energy: 10,
            kind: Kind::Predator,
            poop_timer: 0,
        });

        let pred_before = 10u32;
        sim.eat();

        // Prey gone, predator gained a fraction of the prey's energy.
        assert_eq!(sim.creatures.len(), 1);
        assert_eq!(sim.creatures[0].kind, Kind::Predator);
        let expected_gain = (prey_energy as f64 * cfg.predator_prey_energy_gain) as u32;
        assert_eq!(sim.creatures[0].energy, pred_before + expected_gain);
    }

    #[test]
    fn starved_creatures_die() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        let cost = cfg.prey_metabolism_cost;

        sim.creatures.push(Creature {
            x: 1,
            y: 1,
            dx: 1,
            dy: 0,
            energy: cost,
            kind: Kind::Prey,
            poop_timer: 0,
        }); // starved
        sim.creatures.push(Creature {
            x: 2,
            y: 2,
            dx: 1,
            dy: 0,
            energy: 10,
            kind: Kind::Prey,
            poop_timer: 0,
        }); // healthy

        sim.metabolise();

        assert_eq!(sim.creatures.len(), 1);
        assert_eq!(sim.creatures[0].energy, 10 - cost);
    }

    #[test]
    fn well_fed_creature_reproduces() {
        let cfg = test_config();
        let mut sim = Sim::new(40, 20, &cfg);
        sim.creatures.clear();
        let threshold = cfg.prey_reproduce_threshold;

        sim.creatures.push(Creature {
            x: 10,
            y: 10,
            dx: 1,
            dy: 0,
            energy: threshold + 20,
            kind: Kind::Prey,
            poop_timer: 0,
        });

        let before = sim.prey_count();
        sim.reproduce();

        assert_eq!(sim.prey_count(), before + 1, "should spawn one child");
        // Parent should have less energy after splitting.
        assert!(sim.creatures.iter().any(|c| c.energy < threshold + 20));
    }

    #[test]
    fn prey_steers_toward_food() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food = vec![false; 20 * 10];

        sim.creatures.push(Creature {
            x: 5,
            y: 5,
            dx: -1,
            dy: 0,
            energy: 20,
            kind: Kind::Prey,
            poop_timer: 0,
        });
        sim.food[5 * 20 + 8] = true; // food to the right

        sim.sense_and_steer();

        assert_eq!(sim.creatures[0].dx, 1, "should steer right toward food");
        assert_eq!(sim.creatures[0].dy, 0);
    }

    #[test]
    fn prey_flees_predator() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food = vec![false; 20 * 10];

        sim.creatures.push(Creature {
            x: 5,
            y: 5,
            dx: 1,
            dy: 0,
            energy: 20,
            kind: Kind::Prey,
            poop_timer: 0,
        });
        sim.creatures.push(Creature {
            x: 8,
            y: 5,
            dx: -1,
            dy: 0,
            energy: 20,
            kind: Kind::Predator,
            poop_timer: 0,
        });

        sim.sense_and_steer();

        assert_eq!(
            sim.creatures[0].dx, -1,
            "prey should steer away from predator (left)"
        );
        assert_eq!(sim.creatures[0].dy, 0);
    }

    #[test]
    fn predator_seeks_prey() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food = vec![false; 20 * 10];

        sim.creatures.push(Creature {
            x: 5,
            y: 5,
            dx: -1,
            dy: 0,
            energy: 20,
            kind: Kind::Predator,
            poop_timer: 0,
        });
        sim.creatures.push(Creature {
            x: 8,
            y: 5,
            dx: 1,
            dy: 0,
            energy: 20,
            kind: Kind::Prey,
            poop_timer: 0,
        });

        sim.sense_and_steer();

        assert_eq!(
            sim.creatures[0].dx, 1,
            "predator should steer toward prey (right)"
        );
        assert_eq!(sim.creatures[0].dy, 0);
    }

    #[test]
    fn resize_keeps_creatures_inside() {
        let cfg = test_config();
        let mut sim = Sim::new(40, 20, &cfg);
        // Shrink the arena; every creature must be clamped inside.
        sim.resize(5, 5);
        assert_contained(&sim);
        for _ in 0..50 {
            sim.tick();
            assert_contained(&sim);
        }
    }

    #[test]
    fn drop_food_plants_cluster_at_cursor() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.food = vec![false; 20 * 10];

        let before = sim.food_count();
        sim.set_cursor(5, 5);
        sim.drop_food();

        assert!(sim.food_count() > before, "should plant a food cluster");
    }

    #[test]
    fn inject_adds_creatures_at_cursor() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        let prey_before = sim.prey_count();
        let pred_before = sim.predator_count();

        sim.set_cursor(5, 5);
        sim.inject_prey(6);
        sim.inject_predator(3);

        assert_eq!(sim.prey_count(), prey_before + 6);
        assert_eq!(sim.predator_count(), pred_before + 3);
        assert_contained(&sim);
    }

    #[test]
    fn prey_color_gradient_brightens_with_energy() {
        let threshold = 40u32;
        let starving = prey_color(0, threshold);
        let well_fed = prey_color(threshold, threshold);
        let starving_max = starving.0.max(starving.1).max(starving.2);
        let wellfed_max = well_fed.0.max(well_fed.1).max(well_fed.2);
        assert!(
            wellfed_max > starving_max,
            "well-fed prey should be brighter"
        );
    }

    #[test]
    fn predator_color_gradient_brightens_with_energy() {
        let threshold = 60u32;
        let starving = predator_color(0, threshold);
        let well_fed = predator_color(threshold, threshold);
        let starving_max = starving.0.max(starving.1).max(starving.2);
        let wellfed_max = well_fed.0.max(well_fed.1).max(well_fed.2);
        assert!(
            wellfed_max > starving_max,
            "well-fed predators should be brighter"
        );
    }

    #[test]
    fn prey_and_predator_glyphs_are_distinct() {
        for (dx, dy) in [(1i8, 0), (-1, 0), (0, 1), (0, -1)] {
            assert_ne!(prey_char(dx, dy), predator_char(dx, dy));
        }
    }

    #[test]
    fn all_directions_have_glyphs() {
        for (dx, dy) in DIRECTIONS {
            assert_ne!(prey_char(dx, dy), '•');
            assert_ne!(predator_char(dx, dy), '·');
        }
    }

    #[test]
    fn predators_produce_poop() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.poop = vec![0; 20 * 10];

        sim.creatures.push(Creature {
            x: 5,
            y: 5,
            dx: 1,
            dy: 0,
            energy: 50,
            kind: Kind::Predator,
            poop_timer: 1,
        });

        let before = sim.poop_count();
        sim.poop_system();
        assert!(
            sim.poop_count() > before,
            "predator should drop a poop pellet"
        );
    }

    #[test]
    fn poop_decays_into_food() {
        let cfg = test_config();
        let mut sim = Sim::new(20, 10, &cfg);
        sim.creatures.clear();
        sim.food = vec![false; 20 * 10];
        sim.poop = vec![0; 20 * 10];

        // Place one fresh poop pellet.
        let idx = 5 * 20 + 5;
        sim.poop[idx] = cfg.poop_decay_ticks as u8;

        let food_before = sim.food_count();
        for _ in 0..cfg.poop_decay_ticks {
            sim.decay_poop();
        }
        assert!(
            sim.food_count() > food_before,
            "poop should decompose into food"
        );
        assert_eq!(sim.poop[idx], 0, "the poop pellet should be consumed");
    }

    #[test]
    fn poop_glyph_grows_with_age() {
        let total = 20u32;
        // Fresh (full remaining) is the smallest dot.
        assert_eq!(poop_glyph(total as u8, total), '·');
        // Mid-life is the medium dot.
        assert_eq!(poop_glyph((total / 2) as u8, total), '•');
        // Ripe (about to decompose) is the big circle.
        assert_eq!(poop_glyph(1, total), '●');
    }

    #[test]
    fn ecosystem_sustains_without_autospawn() {
        let cfg = test_config();
        // Check robustness across several deterministic seeds: with no automatic food
        // spawning, the closed predator → poop → food → prey loop must keep both
        // populations alive (no extinction) for a long simulation.
        const SEEDS: u64 = 8;
        let mut survivors = 0u32;
        for seed in 1..=SEEDS {
            let mut sim = Sim::new_with_seed(60, 30, &cfg, seed);
            for _ in 0..800 {
                sim.tick();
            }
            if sim.prey_count() > 0 && sim.predator_count() > 0 {
                survivors += 1;
            } else {
                eprintln!(
                    "seed {} collapsed: prey={} pred={}",
                    seed,
                    sim.prey_count(),
                    sim.predator_count()
                );
            }
        }
        assert!(
            survivors == SEEDS as u32,
            "ecosystem should sustain across all seeds (survived {}/{})",
            survivors,
            SEEDS
        );
    }
}

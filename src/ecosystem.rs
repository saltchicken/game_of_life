//! Ecosystem simulation driven by **Bevy's ECS** (`bevy_ecs`).
//!
//! Creatures wander a toroidal grid, seek and eat food that spawns over time,
//! lose energy each tick (metabolism), reproduce when well-fed, and die when
//! they starve. Rendered with directional arrows coloured by energy level.
//!
//! Systems (run in order each tick):
//!   * `drop_food_at_cursor` — plants a small food cluster where the mouse moves.
//!   * `spawn_food`          — continuously spawns fresh food so the ecosystem never starves.
//!   * `sense_and_steer`     — creatures scan for nearby food and turn toward it; otherwise random-walk.
//!   * `move_creatures`      — advance each creature one cell along its heading (toroidal).
//!   * `eat`                 — creatures consume food at their position, gaining energy.
//!   * `metabolise`          — drain energy; starved creatures die.
//!   * `reproduce`           — well-fed creatures split into two, capping population.

use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::resource::Resource;
use bevy_ecs::schedule::{IntoScheduleConfigs, Schedule};
use bevy_ecs::world::World;
use ratatui::style::Color;

use crate::color::hsv_to_rgb;
use crate::config::Config;
use crate::rng::{Rng, seed_from_time};



// ── Components ───────────────────────────────────────────────────────────────

/// Grid position (shared by creatures and food).
#[derive(Component, Clone, Copy)]
struct Position {
    x: u16,
    y: u16,
}

/// Movement direction — one of 8 compass points (dx, dy ∈ {-1, 0, 1}, not both zero).
#[derive(Component, Clone, Copy)]
struct Heading {
    dx: i8,
    dy: i8,
}

/// Current energy level.
#[derive(Component, Clone, Copy)]
struct Energy(u32);

/// Marker: this entity is a creature.
#[derive(Component)]
struct Creature;

/// Marker: this entity is food.
#[derive(Component)]
struct Food;

// ── Resources ────────────────────────────────────────────────────────────────

/// Grid dimensions.
#[derive(Resource)]
struct Grid {
    width: u16,
    height: u16,
}

/// Wraps the project's dependency-free [`Rng`] so it can be stored as a Bevy resource.
#[derive(Resource)]
struct SeedRng(Rng);

/// Last mouse-cursor position (grid coordinates).
#[derive(Resource)]
struct Cursor {
    x: u16,
    y: u16,
}

/// Set to `true` by `set_cursor`, consumed by [`drop_food_at_cursor`] so food is only planted
/// when the cursor actually moves.
#[derive(Resource)]
struct CursorActive(bool);

/// Simulation tuning parameters (loaded from `config.toml`).
#[derive(Resource, Clone)]
struct SimConfig {
    /// Energy gained from eating one food pellet.
    food_energy: u32,
    /// Energy lost per tick (metabolism).
    metabolism_cost: u32,
    /// Energy threshold above which a creature can reproduce.
    reproduce_threshold: u32,
    /// How far (in cells, Euclidean) a creature can sense food.
    sense_radius: usize,
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// The 8 compass directions.
const DIRECTIONS: [(i8, i8); 8] = [
    (1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1),
];

/// Pick a random heading using the world's RNG.
fn random_heading(world: &mut World) -> (i8, i8) {
    let idx = world.resource_mut::<SeedRng>().0.below(8) as usize;
    DIRECTIONS[idx]
}

/// Shortest signed delta from `from` to `to` on a torus of `size`.
fn toroidal_delta(from: u16, to: u16, size: usize) -> i32 {
    let d = (to as i32 - from as i32).rem_euclid(size as i32);
    if d > size as i32 / 2 {
        d - size as i32
    } else {
        d
    }
}

/// Shortest unsigned distance between two positions on a torus of `size`.
fn toroidal_dist(from: u16, to: u16, size: usize) -> i32 {
    let d = (to as i32 - from as i32).rem_euclid(size as i32);
    d.min(size as i32 - d)
}

/// Map a heading to a directional arrow glyph.
fn heading_to_char(dx: i8, dy: i8) -> char {
    match (dx, dy) {
        (1, 0) => '→',
        (-1, 0) => '←',
        (0, 1) => '↓',
        (0, -1) => '↑',
        (1, 1) => '↘',
        (-1, 1) => '↙',
        (1, -1) => '↗',
        (-1, -1) => '↖',
        _ => '•', // fallback (shouldn't happen with valid headings)
    }
}

/// Colour for a given energy level: starving creatures are dim red/orange,
/// healthy ones are yellow-green, and well-fed (reproduction-ready) ones glow cyan.
fn color_for_energy(energy: u32, threshold: u32) -> (u8, u8, u8) {
    let t = (energy as f64 / threshold as f64).min(1.0);
    let hue = 10.0 + t * 170.0; // orange → cyan
    let sat = 0.9 - t * 0.2;
    let val = 0.35 + t * 0.65; // dim → bright
    hsv_to_rgb(hue, sat, val)
}

// ── Systems ──────────────────────────────────────────────────────────────────

/// Plant a small "plus" of food around the cursor whenever it moves.
fn drop_food_at_cursor(world: &mut World) {
    if !world.resource::<CursorActive>().0 {
        return;
    }
    let (cx, cy) = {
        let c = world.resource::<Cursor>();
        (c.x as usize, c.y as usize)
    };
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;

    const OFFSETS: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
    for (dx, dy) in OFFSETS {
        let nx = (cx as i32 + dx).rem_euclid(w as i32) as u16;
        let ny = (cy as i32 + dy).rem_euclid(h as i32) as u16;
        world.spawn((Food, Position { x: nx, y: ny }));
    }

    world.resource_mut::<CursorActive>().0 = false;
}

/// Spawn 1–3 food pellets at random positions each tick (up to a cap).
fn spawn_food(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;
    let max_food = (w * h) / 8;

    let food_count = world.query::<(Entity, &Food)>().iter(world).count();
    if food_count >= max_food {
        return;
    }

    // Pick random positions while holding the RNG, then release it before spawning.
    let mut positions: Vec<(u16, u16)> = Vec::new();
    {
        let count = (1 + world.resource_mut::<SeedRng>().0.below(3) as usize)
            .min(max_food - food_count);
        for _ in 0..count {
            let x = world.resource_mut::<SeedRng>().0.below(w as u32) as u16;
            let y = world.resource_mut::<SeedRng>().0.below(h as u32) as u16;
            positions.push((x, y));
        }
    }

    for (x, y) in positions {
        world.spawn((Food, Position { x, y }));
    }
}

/// For each creature, scan a small radius for the nearest food and steer toward it.
/// If no food is in range, random-walk with inertia (70 % keep heading, 30 % turn).
fn sense_and_steer(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;

    // Collect food positions.
    let foods: Vec<(u16, u16)> = world
        .query::<(Entity, &Food, &Position)>()
        .iter(world)
        .map(|(_, _, pos)| (pos.x, pos.y))
        .collect();

    // Collect creatures with their current headings.
    let creatures: Vec<(Entity, u16, u16, i8, i8)> = world
        .query::<(Entity, &Creature, &Position, &Heading)>()
        .iter(world)
        .map(|(e, _, pos, hd)| (e, pos.x, pos.y, hd.dx, hd.dy))
        .collect();

    let radius_sq = (world.resource::<SimConfig>().sense_radius.pow(2)) as i32;

    for (entity, cx, cy, old_dx, old_dy) in creatures {
        // Find the nearest food within SENSE_RADIUS.
        let mut best: Option<(u16, u16)> = None;
        let mut best_dist = i32::MAX;

        for &(fx, fy) in &foods {
            let dx = toroidal_dist(cx, fx, w);
            let dy = toroidal_dist(cy, fy, h);
            let dist_sq = dx * dx + dy * dy;
            if dist_sq <= radius_sq && dist_sq < best_dist {
                best_dist = dist_sq;
                best = Some((fx, fy));
            }
        }

        let (new_dx, new_dy) = match best {
            Some((fx, fy)) => {
                // Steer toward the food using the shortest toroidal direction.
                let ndx = toroidal_delta(cx, fx, w).signum() as i8;
                let ndy = toroidal_delta(cy, fy, h).signum() as i8;
                if ndx == 0 && ndy == 0 {
                    (old_dx, old_dy) // food is on top of us; keep heading
                } else {
                    (ndx, ndy)
                }
            }
            None => {
                // Random walk with inertia.
                if world.resource_mut::<SeedRng>().0.below(10) < 7 {
                    (old_dx, old_dy)
                } else {
                    random_heading(world)
                }
            }
        };

        world.entity_mut(entity).insert(Heading {
            dx: new_dx,
            dy: new_dy,
        });
    }
}

/// Advance each creature one cell along its heading (toroidal wrap).
fn move_creatures(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;

    let creatures: Vec<(Entity, u16, u16, i8, i8)> = world
        .query::<(Entity, &Creature, &Position, &Heading)>()
        .iter(world)
        .map(|(e, _, pos, hd)| (e, pos.x, pos.y, hd.dx, hd.dy))
        .collect();

    for (entity, x, y, dx, dy) in creatures {
        let nx = ((x as i32 + dx as i32).rem_euclid(w as i32)) as u16;
        let ny = ((y as i32 + dy as i32).rem_euclid(h as i32)) as u16;
        world.entity_mut(entity).insert(Position { x: nx, y: ny });
    }
}

/// Creatures consume food at their position, gaining energy.
fn eat(world: &mut World) {
    // Build a list of food (position → entity).
    let mut food_list: Vec<(u16, u16, Entity)> = world
        .query::<(Entity, &Food, &Position)>()
        .iter(world)
        .map(|(e, _, pos)| (pos.x, pos.y, e))
        .collect();

    // Collect creature positions.
    let creatures: Vec<(Entity, u16, u16)> = world
        .query::<(Entity, &Creature, &Position)>()
        .iter(world)
        .map(|(e, _, pos)| (e, pos.x, pos.y))
        .collect();

    let mut eaten: Vec<Entity> = Vec::new();
    for (creature, cx, cy) in &creatures {
        if let Some(idx) = food_list.iter().position(|(fx, fy, _)| *fx == *cx && *fy == *cy) {
            eaten.push(food_list[idx].2);
            food_list.swap_remove(idx); // one creature eats this pellet

            let current = world.entity(*creature).get::<Energy>().map(|e| e.0).unwrap_or(0);
            let food_energy = world.resource::<SimConfig>().food_energy;
            world.entity_mut(*creature).insert(Energy(current + food_energy));
        }
    }

    for e in eaten {
        world.despawn(e);
    }
}

/// Drain energy from every creature; starved creatures die.
fn metabolise(world: &mut World) {
    let metabolism_cost = world.resource::<SimConfig>().metabolism_cost;

    let creatures: Vec<(Entity, u32)> = world
        .query::<(Entity, &Creature, &Energy)>()
        .iter(world)
        .map(|(e, _, en)| (e, en.0))
        .collect();

    let mut to_remove: Vec<Entity> = Vec::new();
    for (entity, energy) in creatures {
        if energy <= metabolism_cost {
            to_remove.push(entity);
        } else {
            world.entity_mut(entity).insert(Energy(energy - metabolism_cost));
        }
    }

    for e in to_remove {
        world.despawn(e);
    }
}

/// Well-fed creatures split into two, capping total population.
fn reproduce(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;
    let max_pop = (w * h) / 4;
    let threshold = world.resource::<SimConfig>().reproduce_threshold;

    let creature_count = world.query::<(Entity, &Creature)>().iter(world).count();
    if creature_count >= max_pop {
        return;
    }

    // Find creatures that can reproduce.
    let mut reproducers: Vec<(Entity, u16, u16, i8, i8)> = Vec::new();
    {
        let mut query = world.query::<(Entity, &Creature, &Position, &Heading, &Energy)>();
        for (e, _, pos, heading, energy) in query.iter(world) {
            if energy.0 > threshold {
                reproducers.push((e, pos.x, pos.y, heading.dx, heading.dy));
            }
        }
    }

    let mut remaining = max_pop - creature_count;
    for (entity, x, y, dx, dy) in reproducers {
        if remaining == 0 {
            break;
        }

        // Split energy: parent keeps the remainder, child gets half.
        let current = world.entity(entity).get::<Energy>().map(|e| e.0).unwrap_or(0);
        let child_energy = current / 2;
        world.entity_mut(entity).insert(Energy(current - child_energy));

        // Child spawns one cell ahead of the parent, with a slightly mutated heading.
        let (ndx, ndy) = if world.resource_mut::<SeedRng>().0.below(10) < 3 {
            random_heading(world)
        } else {
            (dx, dy)
        };

        let cx = ((x as i32 + dx as i32).rem_euclid(w as i32)) as u16;
        let cy = ((y as i32 + dy as i32).rem_euclid(h as i32)) as u16;

        world.spawn((
            Creature,
            Position { x: cx, y: cy },
            Heading { dx: ndx, dy: ndy },
            Energy(child_energy),
        ));

        remaining -= 1;
    }
}

// ── Effect ───────────────────────────────────────────────────────────────────

/// Bevy-ECS ecosystem: creatures forage, eat, reproduce, and die on a toroidal grid,
/// rendered with directional arrows coloured by energy level.
pub(crate) struct Ecosystem {
    width: u16,
    height: u16,
    world: World,
    schedule: Schedule,
    /// Precomputed energy → colour palette (index 0..255 maps to energy 0..REPRODUCE_THRESHOLD).
    palette: [Color; 256],
}

impl Ecosystem {
    pub(crate) fn new(width: u16, height: u16, config: &Config) -> Self {
        let width = width.max(1);
        let height = height.max(1);

        let mut world = World::new();
        world.insert_resource(Grid { width, height });
        world.insert_resource(Cursor {
            x: width / 2,
            y: height / 2,
        });
        world.insert_resource(CursorActive(false));
        world.insert_resource(SeedRng(Rng::new(seed_from_time())));
        world.insert_resource(SimConfig {
            food_energy: config.food_energy,
            metabolism_cost: config.metabolism_cost,
            reproduce_threshold: config.reproduce_threshold,
            sense_radius: config.sense_radius,
        });

        // Spawn initial creatures at random positions with random headings.
        for _ in 0..config.initial_creatures {
            let x = world.resource_mut::<SeedRng>().0.below(width as u32) as u16;
            let y = world.resource_mut::<SeedRng>().0.below(height as u32) as u16;
            let (dx, dy) = random_heading(&mut world);
            world.spawn((
                Creature,
                Position { x, y },
                Heading { dx, dy },
                Energy(config.initial_energy),
            ));
        }

        // Scatter initial food so creatures have something to eat right away.
        for _ in 0..config.initial_food {
            let x = world.resource_mut::<SeedRng>().0.below(width as u32) as u16;
            let y = world.resource_mut::<SeedRng>().0.below(height as u32) as u16;
            world.spawn((Food, Position { x, y }));
        }

        let mut schedule = Schedule::default();
        schedule.add_systems(
            (
                drop_food_at_cursor,
                spawn_food,
                sense_and_steer,
                move_creatures,
                eat,
                metabolise,
                reproduce,
            )
                .chain(),
        );

        // Pre-run so the scene is populated and creatures have started moving.
        for _ in 0..30 {
            schedule.run(&mut world);
        }

        Self {
            width,
            height,
            world,
            schedule,
            palette: core::array::from_fn(|i| {
                let energy = (i as f64 / 255.0 * config.reproduce_threshold as f64) as u32;
                let (r, g, b) = color_for_energy(energy, config.reproduce_threshold);
                Color::Rgb(r, g, b)
            }),
        }
    }

    pub(crate) fn resize(&mut self, width: u16, height: u16, config: &Config) {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return;
        }
        *self = Self::new(width, height, config);
    }

    pub(crate) fn tick(&mut self) {
        self.schedule.run(&mut self.world);
    }

    /// Update the cursor target (drops food via `drop_food_at_cursor` on the next tick).
    pub(crate) fn set_cursor(&mut self, x: u16, y: u16) {
        let w = self.world.resource::<Grid>().width;
        let h = self.world.resource::<Grid>().height;
        let cx = if x >= w { w - 1 } else { x };
        let cy = if y >= h { h - 1 } else { y };
        self.world.insert_resource(Cursor { x: cx, y: cy });
        self.world.insert_resource(CursorActive(true));
    }

    /// Draw the current ecosystem into the frame buffer.
    pub(crate) fn render(&mut self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        let buf = frame.buffer_mut();
        let ox = area.x;
        let oy = area.y;

        let w = self.world.resource::<Grid>().width as usize;
        let h = self.world.resource::<Grid>().height as usize;
        let max_x = w.min(area.width as usize);
        let max_y = h.min(area.height as usize);

        // Clear the visible area.
        for y in 0..max_y {
            for x in 0..max_x {
                let cell = &mut buf[(ox + x as u16, oy + y as u16)];
                cell.set_char(' ');
                cell.set_fg(Color::Reset);
                cell.set_bg(Color::Reset);
            }
        }

        // Draw food first (creatures will overwrite on top).
        let foods: Vec<(u16, u16)> = self
            .world
            .query::<(Entity, &Food, &Position)>()
            .iter(&self.world)
            .map(|(_, _, pos)| (pos.x, pos.y))
            .collect();

        for (fx, fy) in foods {
            if (fx as usize) < max_x && (fy as usize) < max_y {
                let cell = &mut buf[(ox + fx as u16, oy + fy as u16)];
                cell.set_char('·');
                cell.set_fg(Color::Rgb(0, 200, 80));
            }
        }

        // Draw creatures on top with directional arrows and energy-based colour.
        let creatures: Vec<(u16, u16, i8, i8, u32)> = self
            .world
            .query::<(Entity, &Creature, &Position, &Heading, &Energy)>()
            .iter(&self.world)
            .map(|(_, _, pos, hd, en)| (pos.x, pos.y, hd.dx, hd.dy, en.0))
            .collect();

        for (cx, cy, dx, dy, energy) in creatures {
            if (cx as usize) < max_x && (cy as usize) < max_y {
                let cell = &mut buf[(ox + cx as u16, oy + cy as u16)];
                cell.set_char(heading_to_char(dx, dy));
                let idx = ((energy as f64 / self.world.resource::<SimConfig>().reproduce_threshold as f64).min(1.0) * 255.0) as usize;
                cell.set_fg(self.palette[idx]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A default config for tests.
    fn test_config() -> Config {
        Config::defaults()
    }

    /// Set up a minimal world with the required resources for system-level tests.
    fn setup_world(width: u16, height: u16) -> World {
        let mut world = World::new();
        world.insert_resource(Grid { width, height });
        world.insert_resource(SeedRng(Rng::new(42)));
        world.insert_resource(SimConfig {
            food_energy: 10,
            metabolism_cost: 1,
            reproduce_threshold: 40,
            sense_radius: 6,
        });
        world
    }

    /// Count entities carrying the [`Creature`] component.
    fn creature_count(world: &mut World) -> usize {
        world.query::<(Entity, &Creature)>().iter(world).count()
    }

    /// Count entities carrying the [`Food`] component.
    fn food_count(world: &mut World) -> usize {
        world.query::<(Entity, &Food)>().iter(world).count()
    }

    #[test]
    fn ecosystem_ticks_and_changes() {
        let cfg = test_config();
        let mut eco = Ecosystem::new(80, 24, &cfg);
        let before_creatures = creature_count(&mut eco.world);
        let before_food = food_count(&mut eco.world);
        for _ in 0..50 {
            eco.tick();
        }
        let after_creatures = creature_count(&mut eco.world);
        let after_food = food_count(&mut eco.world);
        assert_ne!(
            (before_creatures, before_food),
            (after_creatures, after_food),
            "ecosystem state should change after 50 ticks"
        );
    }

    #[test]
    fn ecosystem_resizes() {
        let cfg = test_config();
        let mut eco = Ecosystem::new(80, 24, &cfg);
        for (w, h) in [(1u16, 1), (200, 50), (3, 7), (100, 30)] {
            eco.resize(w, h, &cfg);
            assert_eq!(eco.width, w.max(1));
            assert_eq!(eco.height, h.max(1));
            for _ in 0..20 {
                eco.tick();
            }
        }
    }

    #[test]
    fn ecosystem_degenerate_one_by_one() {
        let cfg = test_config();
        let mut eco = Ecosystem::new(1, 1, &cfg);
        for _ in 0..50 {
            eco.tick();
        }
        // The important guarantee is that nothing panics on a 1×1 grid.
    }

    #[test]
    fn ecosystem_spawns_food_over_time() {
        let cfg = test_config();
        let mut eco = Ecosystem::new(40, 20, &cfg);
        let initial = food_count(&mut eco.world);
        for _ in 0..20 {
            spawn_food(&mut eco.world);
        }
        assert!(
            food_count(&mut eco.world) >= initial,
            "food count should not decrease from spawning"
        );
    }

    #[test]
    fn ecosystem_creatures_eat_food() {
        let mut world = setup_world(20, 10);

        // Place a creature and food at the same position.
        let creature = world.spawn((
            Creature,
            Position { x: 5, y: 5 },
            Heading { dx: 1, dy: 0 },
            Energy(10),
        )).id();
        let _food = world.spawn((Food, Position { x: 5, y: 5 }));

        eat(&mut world);

        let food_energy = world.resource::<SimConfig>().food_energy;
        assert_eq!(
            world.entity(creature).get::<Energy>().unwrap().0,
            10 + food_energy,
            "creature should gain energy from eating"
        );
        assert_eq!(food_count(&mut world), 0, "food should be consumed");
    }

    #[test]
    fn ecosystem_metabolism_kills_starved() {
        let mut world = setup_world(20, 10);
        let cost = world.resource::<SimConfig>().metabolism_cost;

        // Creature with energy at or below metabolism cost should die.
        let _starved = world.spawn((Creature, Energy(cost))).id();
        // Creature with more energy should survive.
        let healthy = world.spawn((Creature, Energy(10))).id();

        let before = creature_count(&mut world);
        metabolise(&mut world);
        let after = creature_count(&mut world);

        assert_eq!(after, before - 1, "starved creature should be removed");
        assert_eq!(
            world.entity(healthy).get::<Energy>().unwrap().0,
            10 - cost,
            "healthy creature should lose exactly the metabolism cost"
        );
    }

    #[test]
    fn ecosystem_reproduction_splits_energy() {
        let mut world = setup_world(40, 20);
        let threshold = world.resource::<SimConfig>().reproduce_threshold;

        // Creature well above the reproduction threshold.
        let parent = world.spawn((
            Creature,
            Position { x: 10, y: 10 },
            Heading { dx: 1, dy: 0 },
            Energy(threshold + 20),
        )).id();

        let before = creature_count(&mut world);
        reproduce(&mut world);
        let after = creature_count(&mut world);

        assert_eq!(after, before + 1, "should spawn one child");
        // Parent should have lost energy to the child.
        let parent_energy = world.entity(parent).get::<Energy>().unwrap().0;
        assert!(
            parent_energy < threshold + 20,
            "parent should have less energy after reproduction"
        );
    }

    #[test]
    fn ecosystem_drop_food_at_cursor() {
        let mut world = setup_world(20, 10);
        world.insert_resource(Cursor { x: 5, y: 5 });
        world.insert_resource(CursorActive(true));

        let before = food_count(&mut world);
        drop_food_at_cursor(&mut world);

        assert_eq!(
            food_count(&mut world),
            before + 5,
            "should plant a plus-shaped cluster of 5 food pellets"
        );
        assert!(
            !world.resource::<CursorActive>().0,
            "cursor flag should be consumed"
        );
    }

    #[test]
    fn ecosystem_sense_and_steer_toward_food() {
        let mut world = setup_world(20, 10);

        // Creature at (5,5) heading left; food at (8,5) — should steer right.
        let creature = world.spawn((
            Creature,
            Position { x: 5, y: 5 },
            Heading { dx: -1, dy: 0 }, // heading left initially
            Energy(20),
        )).id();
        world.spawn((Food, Position { x: 8, y: 5 }));

        sense_and_steer(&mut world);

        let heading = world.entity(creature).get::<Heading>().unwrap();
        assert_eq!(heading.dx, 1, "should steer right toward food");
        assert_eq!(heading.dy, 0, "should stay on the same row");
    }

    #[test]
    fn color_for_energy_gradient() {
        let threshold = 40u32;
        let starving = color_for_energy(0, threshold);
        let healthy = color_for_energy(threshold / 2, threshold);
        let well_fed = color_for_energy(threshold, threshold);

        // Well-fed should be brighter (higher value channel) than starving.
        assert!(
            well_fed.1 > starving.1 || well_fed.2 > starving.2,
            "well-fed creatures should be brighter than starving ones"
        );
        // Starving should start dim.
        let max_channel = starving.0.max(starving.1).max(starving.2);
        assert!(max_channel < 180, "starving creatures should start dim");
        // Healthy should be between the two in brightness.
        let healthy_max = healthy.0.max(healthy.1).max(healthy.2);
        assert!(healthy_max > starving.0.max(starving.1).max(starving.2));
    }

    #[test]
    fn toroidal_delta_wraps_correctly() {
        // On a grid of width 10:
        assert_eq!(toroidal_delta(5, 7, 10), 2); // simple forward
        assert_eq!(toroidal_delta(7, 5, 10), -2); // simple backward
        assert_eq!(toroidal_delta(8, 2, 10), 4); // forward wrap (4 steps < 6 steps)
        assert_eq!(toroidal_delta(2, 8, 10), -4); // backward wrap (4 steps < 6 steps)
        assert_eq!(toroidal_delta(5, 5, 10), 0); // same position
    }

    #[test]
    fn toroidal_dist_is_symmetric() {
        assert_eq!(toroidal_dist(2, 8, 10), toroidal_dist(8, 2, 10));
        assert_eq!(toroidal_dist(0, 3, 10), 3);
        assert_eq!(toroidal_dist(9, 1, 10), 2); // wraps around
    }

    #[test]
    fn heading_to_char_covers_all_directions() {
        for (dx, dy) in DIRECTIONS {
            let ch = heading_to_char(dx, dy);
            assert_ne!(ch, '•', "all valid directions should map to an arrow");
        }
    }
}

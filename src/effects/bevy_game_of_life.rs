//! An upgraded Conway's Game of Life driven by **Bevy's ECS** (`bevy_ecs`).
//!
//! Unlike the classic [`game_of_life`](super::game_of_life) effect (a flat `Vec<bool>`),
//! this version models every cell as a **Bevy entity** carrying components, keeps global
//! state in **resources**, and advances the automaton through a **Bevy schedule of systems**:
//!
//!   * `paint_system`  — plants young cells where the mouse cursor moves.
//!   * `step_system`   — one B3/S23 generation; cells also die of old age (`MAX_AGE`).
//!   * `seed_system`   — continuously plants fresh cells so it never goes static or extinct.
//!
//! Cells render as dim `o` glyphs that "grow in" (brighten) over their first generations like
//! food accumulating, then mature toward cyan/blue as they age. The mouse can be used to "draw"
//! new life onto the grid. Two mechanisms keep it **perpetually evolving**: cells die of old age
//! (so no still-life persists forever) and a few fresh cells are seeded each generation (so the
//! colony never dies out).

use bevy_ecs::component::Component;
use bevy_ecs::entity::Entity;
use bevy_ecs::resource::Resource;
use bevy_ecs::schedule::{IntoScheduleConfigs, Schedule};
use bevy_ecs::world::World;
use ratatui::style::Color;

use super::color::hsv_to_rgb;
use super::rng::{Rng, seed_from_time};

/// Cells die of old age after this many generations, so no pattern (even a still-life) can
/// persist forever — the colony is always evolving.
const MAX_AGE: u32 = 48;

// ── Components (per-cell state) ───────────────────────────────────────────────

/// Present iff the cell is alive; value = generations it has been alive.
#[derive(Component)]
struct Age(u32);

// ── Resources (global state) ──────────────────────────────────────────────────

/// Grid dimensions.
#[derive(Resource)]
struct Grid {
    width: u16,
    height: u16,
}

/// Flat `[y * width + x]` → cell entity. Every position always has exactly one entity;
/// liveness is determined by the presence of the [`Age`] component.
#[derive(Resource)]
struct CellIndex(Vec<Entity>);

/// Last mouse-cursor position (grid coordinates).
#[derive(Resource)]
struct Cursor {
    x: u16,
    y: u16,
}

/// Set to `true` by `set_cursor`, consumed by [`paint_system`] so life is only planted when
/// the cursor actually moves.
#[derive(Resource)]
struct CursorActive(bool);

/// Wraps the project's dependency-free [`Rng`] so it can be stored as a Bevy resource.
#[derive(Resource)]
struct SeedRng(Rng);

// ── Systems ───────────────────────────────────────────────────────────────────

/// Plant a small "plus" of young cells around the cursor whenever it moves.
fn paint_system(world: &mut World) {
    if !world.resource::<CursorActive>().0 {
        return;
    }
    let (cx, cy) = {
        let c = world.resource::<Cursor>();
        (c.x as usize, c.y as usize)
    };
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;
    let index = world.resource::<CellIndex>().0.clone();

    const OFFSETS: [(i32, i32); 5] = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)];
    for (dx, dy) in OFFSETS {
        let nx = (cx as i32 + dx).rem_euclid(w as i32) as usize;
        let ny = (cy as i32 + dy).rem_euclid(h as i32) as usize;
        world.entity_mut(index[ny * w + nx]).insert(Age(0));
    }

    world.resource_mut::<CursorActive>().0 = false;
}

/// Advance one generation (B3/S23, toroidal) and track per-cell age.
fn step_system(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;
    let index = world.resource::<CellIndex>().0.clone();

    // Snapshot current ages (None = dead).
    let mut cur: Vec<Option<u32>> = Vec::with_capacity(w * h);
    for e in index.iter() {
        cur.push(world.entity(*e).get::<Age>().map(|a| a.0));
    }

    // Compute the next generation from the snapshot (toroidal B3/S23).
    let mut next: Vec<bool> = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut neighbours = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = (x as i32 + dx).rem_euclid(w as i32) as usize;
                    let ny = (y as i32 + dy).rem_euclid(h as i32) as usize;
                    if cur[ny * w + nx].is_some() {
                        neighbours += 1;
                    }
                }
            }
            next[i] = match cur[i] {
                Some(_) => neighbours == 2 || neighbours == 3,
                None => neighbours == 3,
            };
        }
    }

    // Apply the result: insert / bump / remove the Age component. Survivors that reach MAX_AGE
    // die of old age, so no pattern (even a still-life) can persist forever.
    for (i, e) in index.iter().enumerate() {
        let was_alive = cur[i].is_some();
        if next[i] && !was_alive {
            world.entity_mut(*e).insert(Age(0));
        } else if next[i] && was_alive {
            let new_age = cur[i].unwrap() + 1;
            if new_age >= MAX_AGE {
                world.entity_mut(*e).remove::<Age>(); // died of old age
            } else {
                world.entity_mut(*e).insert(Age(new_age));
            }
        } else if !next[i] && was_alive {
            world.entity_mut(*e).remove::<Age>();
        }
    }
}

/// Continuously plant a small number of fresh cells so the colony never settles into a static
/// still-life or dies out entirely — it is always evolving.
fn seed_system(world: &mut World) {
    let w = world.resource::<Grid>().width as usize;
    let h = world.resource::<Grid>().height as usize;
    let total = (w * h).max(1);
    let index = world.resource::<CellIndex>().0.clone();

    // Sparse rate that scales with grid area (at least one fresh cell per generation) — new
    // life should appear slowly, like food growing in, not as a constant rain.
    let count = (total / 1024).max(1);

    // Pick random target cells while holding the RNG, then release it before mutating.
    let mut targets: Vec<usize> = Vec::with_capacity(count);
    {
        let mut rng = world.resource_mut::<SeedRng>();
        for _ in 0..count {
            targets.push(rng.0.below(total as u32) as usize);
        }
    }
    // Only plant into dead cells so we never reset an existing cell's age.
    for &i in targets.iter() {
        let e = index[i];
        if !world.entity(e).contains::<Age>() {
            world.entity_mut(e).insert(Age(0));
        }
    }
}

// ── Effect ────────────────────────────────────────────────────────────────────

/// Bevy-ECS Game of Life: entities + components + a schedule of systems, rendered with an
/// age-based colour gradient and mouse painting.
pub(crate) struct BevyGameOfLife {
    width: u16,
    height: u16,
    world: World,
    schedule: Schedule,
}

impl BevyGameOfLife {
    pub(crate) fn new(width: u16, height: u16) -> Self {
        let width = width.max(1);
        let height = height.max(1);
        let w = width as usize;
        let h = height as usize;

        let mut world = World::new();
        world.insert_resource(Grid { width, height });
        world.insert_resource(Cursor {
            x: width / 2,
            y: height / 2,
        });
        world.insert_resource(CursorActive(false));
        world.insert_resource(SeedRng(Rng::new(seed_from_time())));

        // One (empty) entity per grid cell; liveness is the presence of an Age component.
        let mut index = Vec::with_capacity(w * h);
        for _ in 0..(w * h) {
            index.push(world.spawn_empty().id());
        }
        world.insert_resource(CellIndex(index.clone()));

        // Seed ~25 % of cells alive.
        let mut to_seed: Vec<Entity> = Vec::new();
        {
            let mut rng = world.resource_mut::<SeedRng>();
            for e in index.iter() {
                if rng.0.below(4) == 0 {
                    to_seed.push(*e);
                }
            }
        }
        for e in to_seed.iter() {
            world.entity_mut(*e).insert(Age(0));
        }

        let mut schedule = Schedule::default();
        schedule.add_systems((paint_system, step_system, seed_system).chain());

        // Pre-run so patterns are visible immediately.
        for _ in 0..80 {
            schedule.run(&mut world);
        }

        Self {
            width,
            height,
            world,
            schedule,
        }
    }

    pub(crate) fn resize(&mut self, width: u16, height: u16) {
        let width = width.max(1);
        let height = height.max(1);
        if width == self.width && height == self.height {
            return;
        }
        *self = Self::new(width, height);
    }

    pub(crate) fn tick(&mut self) {
        self.schedule.run(&mut self.world);
    }

    /// Update the cursor target (plants life via `paint_system` on the next tick).
    pub(crate) fn set_cursor(&mut self, x: u16, y: u16) {
        let w = self.world.resource::<Grid>().width;
        let h = self.world.resource::<Grid>().height;
        let cx = if x >= w { w - 1 } else { x };
        let cy = if y >= h { h - 1 } else { y };
        self.world.insert_resource(Cursor { x: cx, y: cy });
        self.world.insert_resource(CursorActive(true));
    }

    /// Draw the current grid into the frame buffer with an age-based colour gradient.
    pub(crate) fn render(&self, frame: &mut ratatui::Frame) {
        let area = frame.area();
        let buf = frame.buffer_mut();
        let ox = area.x;
        let oy = area.y;

        let w = self.world.resource::<Grid>().width as usize;
        let h = self.world.resource::<Grid>().height as usize;
        let index = self.world.resource::<CellIndex>().0.clone();

        for y in 0..h.min(area.height as usize) {
            for x in 0..w.min(area.width as usize) {
                let cell = &mut buf[(ox + x as u16, oy + y as u16)];
                let age = self
                    .world
                    .entity(index[y * w + x])
                    .get::<Age>()
                    .map(|a| a.0);
                match age {
                    None => {
                        cell.set_char(' ');
                        cell.set_fg(Color::Reset);
                        cell.set_bg(Color::Reset);
                    }
                    Some(age) => {
                        let age = age.min(255) as u8;
                        let (r, g, b) = color_for_age(age);
                        cell.set_char('o');
                        cell.set_fg(Color::Rgb(r, g, b));
                        cell.set_bg(Color::Reset);
                    }
                }
            }
        }
    }
}

/// Colour for a given age: newborns are dim and "grow in" (brighten) over the first dozen or so
/// generations like food accumulating, then mature toward cyan/blue as they age.
fn color_for_age(age: u8) -> (u8, u8, u8) {
    let grow = (age as f64 / 16.0).min(1.0); // fade-in over ~16 generations
    let value = 0.3 + grow * 0.7; // dim → full brightness
    let t = (age as f64 / 32.0).min(1.0); // hue shift green → blue
    let hue = 120.0 + t * 80.0;
    let sat = 1.0 - t * 0.15;
    hsv_to_rgb(hue, sat, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Number of alive cells (entities carrying an [`Age`] component).
    fn alive_count(world: &mut World) -> usize {
        let index = world.resource::<CellIndex>().0.clone();
        let mut count = 0;
        for e in index.iter() {
            if world.entity(*e).contains::<Age>() {
                count += 1;
            }
        }
        count
    }

    /// Ages of every cell in grid order (None = dead), for change detection.
    fn ages_of(world: &mut World, index: &[Entity]) -> Vec<Option<u32>> {
        index
            .iter()
            .map(|e| world.entity(*e).get::<Age>().map(|a| a.0))
            .collect()
    }

    #[test]
    fn bevy_gol_ticks_and_changes() {
        let mut gol = BevyGameOfLife::new(80, 24);
        let index = gol.world.resource::<CellIndex>().0.clone();
        let snapshot = ages_of(&mut gol.world, &index);
        for _ in 0..50 {
            gol.tick();
        }
        let after = ages_of(&mut gol.world, &index);
        assert_ne!(snapshot, after, "grid should change after 50 generations");
    }

    #[test]
    fn bevy_gol_resizes() {
        let mut gol = BevyGameOfLife::new(80, 24);
        for (w, h) in [(1u16, 1), (200, 50), (3, 7), (100, 30)] {
            gol.resize(w, h);
            assert_eq!(gol.width, w.max(1));
            assert_eq!(gol.height, h.max(1));
            for _ in 0..20 {
                gol.tick();
            }
        }
    }

    #[test]
    fn bevy_gol_degenerate_one_by_one() {
        let mut gol = BevyGameOfLife::new(1, 1);
        for _ in 0..50 {
            gol.tick();
        }
        // A lone cell has no neighbours and dies under B3/S23; reseed may revive it.
        // The important guarantee is that nothing panics on a 1×1 grid.
    }

    #[test]
    fn bevy_gol_seeds_continuously() {
        let mut gol = BevyGameOfLife::new(20, 10);
        // Kill every cell, then confirm the seed system always plants fresh life.
        let index = gol.world.resource::<CellIndex>().0.clone();
        for e in index.iter() {
            gol.world.entity_mut(*e).remove::<Age>();
        }
        seed_system(&mut gol.world);
        assert!(
            alive_count(&mut gol.world) > 0,
            "seed system should always add life"
        );
    }

    #[test]
    fn bevy_gol_still_life_ages_out() {
        let mut gol = BevyGameOfLife::new(10, 10);
        let index = gol.world.resource::<CellIndex>().0.clone();
        for e in index.iter() {
            gol.world.entity_mut(*e).remove::<Age>();
        }
        // Place a 2×2 block — a B3/S23 still-life that would otherwise persist forever.
        let w = 10usize;
        for &(x, y) in &[(4u16, 4), (5, 4), (4, 5), (5, 5)] {
            gol.world
                .entity_mut(index[y as usize * w + x as usize])
                .insert(Age(0));
        }
        // Advance past MAX_AGE; age-based mortality must break the still-life.
        for _ in 0..=MAX_AGE {
            step_system(&mut gol.world);
        }
        assert!(
            index
                .iter()
                .all(|e| !gol.world.entity(*e).contains::<Age>()),
            "still-life should die of old age (no permanent static patterns)"
        );
    }

    #[test]
    fn bevy_gol_paints_at_cursor() {
        let mut gol = BevyGameOfLife::new(20, 10);
        // Activate the cursor at a known position and run only the paint system.
        gol.world.insert_resource(Cursor { x: 5, y: 5 });
        gol.world.insert_resource(CursorActive(true));
        paint_system(&mut gol.world);

        let index = gol.world.resource::<CellIndex>().0.clone();
        let w = 20usize;
        assert!(
            gol.world.entity(index[5 * w + 5]).contains::<Age>(),
            "cursor cell alive"
        );
        assert!(
            gol.world.entity(index[5 * w + 6]).contains::<Age>(),
            "right neighbour alive"
        );
        assert!(
            gol.world.entity(index[4 * w + 5]).contains::<Age>(),
            "up neighbour alive"
        );
        assert!(
            gol.world.entity(index[6 * w + 5]).contains::<Age>(),
            "down neighbour alive"
        );
        // The active flag should be consumed by the paint system.
        assert!(
            !gol.world.resource::<CursorActive>().0,
            "cursor flag consumed"
        );
    }

    #[test]
    fn bevy_gol_newborns_are_dim_and_grow_in() {
        // Newborns are dim (faint green) and brighten as they "grow in" like food.
        let newborn = color_for_age(0);
        let grown = color_for_age(16);
        assert!(grown.1 > newborn.1, "cells should brighten as they grow in");
        assert!(newborn.1 < 128, "newborns should start dim");
    }
}

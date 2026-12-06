//! Terminal visual effect: Conway's Game of Life driven by **Bevy's ECS**.
//!
//! This project contains a single effect. Every cell is a Bevy entity carrying
//! components, global state lives in resources, and the automaton advances through
//! a Bevy schedule of systems. Cells render as dim glyphs that "grow in" over their
//! first generations, then mature toward cyan/blue as they age; the mouse can be used
//! to paint new life onto the grid.

mod bevy_game_of_life;
mod color;
mod rng;

pub(crate) use bevy_game_of_life::BevyGameOfLife;

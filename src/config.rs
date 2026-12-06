//! Configuration loaded from `config.toml` at the project root.

use serde::Deserialize;
use std::fs;

/// All tunable parameters for the ecosystem simulation and renderer.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Starting energy for newly spawned creatures (both types).
    pub initial_energy: u32,

    // ── Prey ──────────────────────────────────────────────
    /// Energy gained from eating one food pellet.
    pub prey_food_energy: u32,
    /// Energy lost per tick (metabolism).
    pub prey_metabolism_cost: u32,
    /// Energy threshold above which a prey can reproduce.
    pub prey_reproduce_threshold: u32,
    /// Energy the parent spends when it reproduces (the child starts fresh at
    /// `initial_energy`). Kept below the threshold so a parent never starves
    /// immediately after splitting.
    #[serde(default = "Config::default_prey_repro_cost")]
    pub prey_repro_cost: u32,
    /// How far (in cells, Euclidean) a prey can sense food.
    pub prey_sense_radius: usize,
    /// How far (in cells, Euclidean) a prey senses and flees from predators.
    pub prey_flee_radius: usize,

    // ── Predator ──────────────────────────────────────────
    /// Starting energy for predators (bigger animals start with more).
    pub predator_initial_energy: u32,
    /// Fraction of the prey's energy transferred to the predator on kill.
    pub predator_prey_energy_gain: f64,
    /// Chance (0.0–1.0) that an adjacent predator actually catches its prey; the rest slip away.
    #[serde(default = "Config::default_predator_catch_chance")]
    pub predator_catch_chance: f64,
    /// Energy lost per tick (bigger animal, burns more).
    pub predator_metabolism_cost: u32,
    /// Energy threshold above which a predator can reproduce.
    pub predator_reproduce_threshold: u32,
    /// Energy the parent spends when it reproduces (the child starts fresh at
    /// `predator_initial_energy`). Kept below the threshold so a parent survives.
    #[serde(default = "Config::default_predator_repro_cost")]
    pub predator_repro_cost: u32,
    /// How far (in cells, Euclidean) a predator can sense prey.
    pub predator_sense_radius: usize,

    // ── Waste & recycling ─────────────────────────────────
    /// How many ticks a poop pellet persists before decaying into food.
    #[serde(default = "Config::default_poop_decay_ticks")]
    pub poop_decay_ticks: u32,
    /// How many food pellets one decayed poop pellet becomes (a small cluster).
    #[serde(default = "Config::default_poop_food_yield")]
    pub poop_food_yield: usize,
    /// Ticks between poops for each predator (lower = more waste = more food).
    #[serde(default = "Config::default_predator_poop_interval")]
    pub predator_poop_interval: u32,

    // ── Population ────────────────────────────────────────
    /// Number of prey to spawn initially.
    pub initial_prey: usize,
    /// Number of predators to spawn initially.
    pub initial_predators: usize,
    /// Initial food pellets to scatter.
    pub initial_food: usize,

    // ── Rendering ─────────────────────────────────────────
    /// Target frame interval in milliseconds.
    pub frame_interval_ms: u64,
}

impl Config {
    /// Load configuration from a TOML file at the given path.
    pub fn load(path: &str) -> Result<Self, String> {
        let contents = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config file '{}': {}", path, e))?;
        toml::from_str(&contents).map_err(|e| format!("failed to parse config: {}", e))
    }

    /// Sensible defaults (used when no config file is present and in tests).
    pub fn defaults() -> Self {
        Self {
            initial_energy: 25,
            prey_food_energy: 15,
            prey_metabolism_cost: 1,
            prey_reproduce_threshold: 30,
            prey_repro_cost: 20,
            prey_sense_radius: 6,
            prey_flee_radius: 5,
            predator_initial_energy: 50,
            predator_prey_energy_gain: 1.0,
            predator_catch_chance: 0.25,
            predator_metabolism_cost: 1,
            predator_reproduce_threshold: 150,
            predator_repro_cost: 30,
            predator_sense_radius: 8,
            poop_decay_ticks: 20,
            poop_food_yield: 9,
            predator_poop_interval: 6,
            initial_prey: 120,
            initial_predators: 5,
            initial_food: 60,
            frame_interval_ms: 33,
        }
    }

    /// Serde default for `prey_repro_cost` (keeps old config files loading).
    fn default_prey_repro_cost() -> u32 {
        20
    }

    /// Serde default for `predator_repro_cost` (keeps old config files loading).
    fn default_predator_repro_cost() -> u32 {
        30
    }

    /// Serde default for `predator_catch_chance` (keeps old config files loading).
    fn default_predator_catch_chance() -> f64 {
        0.6
    }

    /// Serde default for `poop_decay_ticks` (keeps old config files loading).
    fn default_poop_decay_ticks() -> u32 {
        20
    }

    /// Serde default for `poop_food_yield` (keeps old config files loading).
    fn default_poop_food_yield() -> usize {
        8
    }

    /// Serde default for `predator_poop_interval` (keeps old config files loading).
    fn default_predator_poop_interval() -> u32 {
        10
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::defaults()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let cfg = Config::defaults();
        assert!(cfg.initial_energy > 0);
        assert!(cfg.prey_food_energy > 0);
        assert!(cfg.prey_metabolism_cost > 0);
        assert!(cfg.prey_reproduce_threshold > cfg.initial_energy);
        assert!(
            cfg.prey_repro_cost < cfg.prey_reproduce_threshold,
            "repro cost must leave the parent alive"
        );
        assert!(cfg.prey_sense_radius > 0);
        assert!(cfg.prey_flee_radius > 0);
        assert!(cfg.predator_initial_energy > 0);
        assert!((0.0..=1.0).contains(&cfg.predator_prey_energy_gain));
        assert!((0.0..=1.0).contains(&cfg.predator_catch_chance));
        assert!(cfg.predator_metabolism_cost > 0);
        assert!(cfg.predator_reproduce_threshold > cfg.initial_energy);
        assert!(
            cfg.predator_repro_cost < cfg.predator_reproduce_threshold,
            "repro cost must leave the parent alive"
        );
        assert!(cfg.predator_sense_radius > 0);
        assert!(cfg.poop_decay_ticks > 0);
        assert!(cfg.poop_food_yield > 0);
        assert!(cfg.predator_poop_interval > 0);
        assert!(cfg.initial_prey > 0);
        assert!(cfg.initial_predators > 0);
        assert!(cfg.initial_food > 0);
        assert!(cfg.frame_interval_ms > 0);
    }

    #[test]
    fn load_from_project_root() {
        let cfg = Config::load("config.toml").expect("should load config.toml from project root");
        assert!(cfg.prey_food_energy > 0);
        assert!(cfg.predator_prey_energy_gain > 0.0);
        assert!(cfg.frame_interval_ms > 0);
    }

    #[test]
    fn deserialize_from_toml_string() {
        let toml_str = r#"
            initial_energy = 30
            prey_food_energy = 15
            prey_metabolism_cost = 2
            prey_reproduce_threshold = 50
            prey_sense_radius = 8
            prey_flee_radius = 6
            predator_initial_energy = 60
            predator_prey_energy_gain = 0.7
            predator_metabolism_cost = 3
            predator_reproduce_threshold = 70
            predator_sense_radius = 10
            initial_prey = 12
            initial_predators = 4
            initial_food = 25
            frame_interval_ms = 50
        "#;
        let cfg: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.prey_food_energy, 15);
        assert!((cfg.predator_prey_energy_gain - 0.7).abs() < f64::EPSILON);
        assert_eq!(cfg.initial_predators, 4);
        assert_eq!(cfg.frame_interval_ms, 50);
    }
}

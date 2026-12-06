//! Configuration loaded from `config.toml` at the project root.

use serde::Deserialize;
use std::fs;

/// All tunable parameters for the ecosystem simulation and renderer.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Energy gained from eating one food pellet.
    pub food_energy: u32,
    /// Energy lost per tick (metabolism).
    pub metabolism_cost: u32,
    /// Energy threshold above which a creature can reproduce.
    pub reproduce_threshold: u32,
    /// Starting energy for newly spawned creatures.
    pub initial_energy: u32,
    /// How far (in cells, Euclidean) a creature can sense food.
    pub sense_radius: usize,
    /// Number of creatures to spawn initially.
    pub initial_creatures: usize,
    /// Initial food pellets to scatter.
    pub initial_food: usize,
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
            food_energy: 10,
            metabolism_cost: 1,
            reproduce_threshold: 40,
            initial_energy: 25,
            sense_radius: 6,
            initial_creatures: 8,
            initial_food: 20,
            frame_interval_ms: 33,
        }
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
        assert!(cfg.food_energy > 0);
        assert!(cfg.metabolism_cost > 0);
        assert!(cfg.reproduce_threshold > cfg.initial_energy);
        assert!(cfg.sense_radius > 0);
        assert!(cfg.initial_creatures > 0);
        assert!(cfg.initial_food > 0);
        assert!(cfg.frame_interval_ms > 0);
    }

    #[test]
    fn load_from_project_root() {
        // The config.toml lives at the project root (parent of src/).
        let cfg = Config::load("config.toml").expect("should load config.toml from project root");
        assert!(cfg.food_energy > 0);
        assert!(cfg.frame_interval_ms > 0);
    }

    #[test]
    fn deserialize_from_toml_string() {
        let toml_str = r#"
            food_energy = 15
            metabolism_cost = 2
            reproduce_threshold = 50
            initial_energy = 30
            sense_radius = 8
            initial_creatures = 12
            initial_food = 25
            frame_interval_ms = 50
        "#;
        let cfg: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.food_energy, 15);
        assert_eq!(cfg.metabolism_cost, 2);
        assert_eq!(cfg.reproduce_threshold, 50);
        assert_eq!(cfg.sense_radius, 8);
        assert_eq!(cfg.frame_interval_ms, 50);
    }
}

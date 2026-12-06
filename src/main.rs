//! Ecosystem simulation driven by **Bevy's ECS**, rendered in the terminal with ratatui.
//!
//! Creatures wander a toroidal grid, seek and eat food that spawns over time, lose energy
//! each tick (metabolism), reproduce when well-fed, and die when they starve. Creatures
//! render as directional arrows coloured by energy level; food appears as green dots.
//! The mouse can be used to drop food onto the grid.
//!
//! Controls:
//!   * `q` or `Esc` — quit
//!   * `p` or `Space` — pause / resume
//!   * Mouse movement — drops food onto the grid

mod color;
mod config;
mod ecosystem;
mod rng;

use std::io;
use std::thread;
use std::time::Duration;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, MouseEvent};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::style::Color;

use config::Config;
use ecosystem::Ecosystem;

// ── main loop ─────────────────────────────────────────────────────────────────

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>,>,
    config: &Config,
) -> io::Result<()> {
    let frame_interval = Duration::from_millis(config.frame_interval_ms);
    let size = terminal.size()?;
    let mut eco = Ecosystem::new(size.width, size.height, config);

    let mut paused = false;

    loop {
        // Drain any queued events without blocking.
        while event::poll(Duration::ZERO)? {
            match event::read()? {
                Event::Key(key) if key.code == KeyCode::Char('q') || key.code == KeyCode::Esc => {
                    return Ok(());
                }
                Event::Key(key)
                    if key.code == KeyCode::Char('p') || key.code == KeyCode::Char(' ') =>
                {
                    paused = !paused;
                }
                Event::Mouse(MouseEvent { column, row, .. }) => {
                    eco.set_cursor(column, row);
                }
                Event::Resize(w, h) => eco.resize(w, h, config),
                _ => {}
            }
        }

        if !paused {
            eco.tick();
        }

        terminal.draw(|frame| {
            eco.render(frame);

            // Draw the effect name in the top-right corner.
            let name = "Ecosystem (Bevy)";
            let area = frame.area();
            let buf = frame.buffer_mut();
            for (i, ch) in name.chars().rev().enumerate() {
                let x = area.x + area.width.saturating_sub(1 + i as u16);
                if x >= area.x {
                    buf[(x, area.y)].set_char(ch).set_fg(Color::DarkGray);
                }
            }
        })?;

        thread::sleep(frame_interval);
    }
}

fn main() -> io::Result<()> {
    // Load configuration (falls back to defaults if config.toml is missing).
    let config = Config::load("config.toml").unwrap_or_else(|e| {
        eprintln!("warning: {} — using defaults", e);
        Config::defaults()
    });

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;

    let result = run(&mut terminal, &config);

    disable_raw_mode()?;
    execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    result
}

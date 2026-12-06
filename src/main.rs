//! A living terminal **terrarium**: prey forage & flee, predators hunt, all inside a
//! hard-walled arena that fully contains the simulation.
//!
//!   * **Prey** (green→yellow arrows `→←↓↑`) — eat food pellets, flee predators.
//!   * **Predators** (cyan→blue chevrons `><v^`) — hunt prey, gain energy by eating them.
//!   * **Poop** (brown→green, grows `·` → `•` → `❋`) — predators excrete waste that grows over
//!     time, then decomposes into a food pellet.
//!   * **Food** (green flower `✿`) — grows from decomposed poop; press `f` to drop an extra pellet.
//!
//! The arena is enclosed by a visible border (the walls). Creatures bounce off the walls
//! and can never leave the window.
//!
//! Controls:
//!   * `q` / `Esc` — quit
//!   * `p` / `Space` — pause / resume
//!   * `+` / `-` — speed up / slow down (1×–8×)
//!   * `r` / `t` — inject prey / predators at the cursor
//!   * `f` — drop a cluster of food at the cursor

mod color;
mod config;
mod rng;
mod sim;

use std::io::{self, Write};
use std::thread;
use std::time::Duration;

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseEvent,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;

use config::Config;
use sim::Sim;

/// Minimum terminal size needed to draw the arena (walls + at least a 2×2 interior).
const MIN_WIDTH: u16 = 4;
const MIN_HEIGHT: u16 = 5;

/// RAII guard that restores the terminal even if the app panics.
struct TermGuard;

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen);
    }
}

/// Compute the interior (playable) grid size from the terminal size.
///
/// Layout: 1 column of wall on each side, 1 row of wall on top and bottom of the arena,
/// plus 1 reserved row at the very bottom for the HUD.
fn interior_dims(width: u16, height: u16) -> Option<(u16, u16)> {
    if width < MIN_WIDTH || height < MIN_HEIGHT {
        return None;
    }
    let iw = width - 2; // left + right walls
    let ih = height - 3; // top wall + bottom wall + HUD row
    Some((iw.max(1), ih.max(1)))
}

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>, config: &Config) -> io::Result<()> {
    let frame_interval = Duration::from_millis(config.frame_interval_ms);
    let size = terminal.size()?;
    let (iw, ih) = interior_dims(size.width, size.height).unwrap_or((1, 1));
    let mut sim = Sim::new(iw, ih, config);

    let mut paused = false;
    let mut speed: u32 = 1; // simulation ticks per rendered frame

    loop {
        // Drain queued events without blocking.
        while event::poll(Duration::ZERO)? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('p') | KeyCode::Char(' ') => paused = !paused,
                    KeyCode::Char('+') | KeyCode::Char('=') => speed = (speed + 1).min(8),
                    KeyCode::Char('-') | KeyCode::Char('_') => {
                        speed = speed.saturating_sub(1).max(1)
                    }
                    // Inject creatures at the cursor (or arena centre) to rebalance.
                    KeyCode::Char('r') => sim.inject_prey(6),
                    KeyCode::Char('t') => sim.inject_predator(3),
                    // Drop a cluster of food at the cursor (or arena centre).
                    KeyCode::Char('f') => sim.drop_food(),
                    _ => {}
                },
                Event::Mouse(MouseEvent { column, row, .. }) => {
                    // Track the cursor (interior coords) as the injection/drop target.
                    sim.set_cursor(column.saturating_sub(1), row.saturating_sub(1));
                }
                Event::Resize(w, h) => {
                    let (iw, ih) = interior_dims(w, h).unwrap_or((1, 1));
                    sim.resize(iw, ih);
                }
                _ => {}
            }
        }

        if !paused {
            for _ in 0..speed {
                sim.tick();
            }
        }

        terminal.draw(|frame| draw(frame, &sim, paused, speed))?;
        thread::sleep(frame_interval);
    }
}

/// Render one frame: clear, draw the walls, the arena contents, and the HUD.
fn draw(frame: &mut ratatui::Frame, sim: &Sim, paused: bool, speed: u32) {
    let area = frame.area();
    let width = area.width;
    let height = area.height;
    let buf = frame.buffer_mut();

    // Clear the whole visible area.
    for y in 0..height {
        for x in 0..width {
            buf[(x, y)]
                .set_char(' ')
                .set_fg(Color::Reset)
                .set_bg(Color::Reset);
        }
    }

    if width < MIN_WIDTH || height < MIN_HEIGHT {
        let msg = "terminal too small";
        for (i, ch) in msg.chars().enumerate() {
            if (i as u16) < width {
                buf[(i as u16, 0)].set_char(ch).set_fg(Color::Yellow);
            }
        }
        return;
    }

    let ox = 1u16; // interior origin (just inside the left/top walls)
    let oy = 1u16;
    let bottom_wall_y = height - 2;
    let hud_y = height - 1;

    draw_walls(buf, width, bottom_wall_y);
    sim.render(buf, ox, oy);
    draw_hud(buf, width, hud_y, sim, paused, speed);
}

/// Draw the enclosing border (the walls) using box-drawing characters.
fn draw_walls(buf: &mut Buffer, width: u16, bottom_wall_y: u16) {
    let wall = Color::Rgb(74, 74, 96);

    for x in 0..width {
        buf[(x, 0)].set_char('─').set_fg(wall);
        buf[(x, bottom_wall_y)].set_char('─').set_fg(wall);
    }
    for y in 0..=bottom_wall_y {
        buf[(0, y)].set_char('│').set_fg(wall);
        buf[(width - 1, y)].set_char('│').set_fg(wall);
    }

    // Corners.
    buf[(0, 0)].set_char('┌');
    buf[(width - 1, 0)].set_char('┐');
    buf[(0, bottom_wall_y)].set_char('└');
    buf[(width - 1, bottom_wall_y)].set_char('┘');
}

/// Draw the status HUD on the bottom row.
fn draw_hud(buf: &mut Buffer, width: u16, y: u16, sim: &Sim, paused: bool, speed: u32) {
    let mut x = 1u16;

    macro_rules! seg {
        ($text:expr, $color:expr) => {{
            for ch in $text.chars() {
                if x < width {
                    buf[(x, y)].set_char(ch).set_fg($color);
                    x += 1;
                }
            }
        }};
    }

    let prey_c = Color::Rgb(120, 220, 80);
    let pred_c = Color::Rgb(90, 160, 240);
    let food_c = Color::Rgb(0, 200, 80);
    let poop_c = Color::Rgb(150, 110, 60);

    seg!(" terrarium ", Color::Rgb(130, 130, 150));
    seg!("→ prey ", prey_c);
    seg!(&sim.prey_count().to_string(), prey_c);
    seg!("   ^ pred ", pred_c);
    seg!(&sim.predator_count().to_string(), pred_c);
    seg!("   ✿ food ", food_c);
    seg!(&sim.food_count().to_string(), food_c);
    seg!("   · poop ", poop_c);
    seg!(&sim.poop_count().to_string(), poop_c);

    if paused {
        seg!("   ⏸ PAUSED", Color::Yellow);
    } else {
        seg!(&format!("   ▶ {}×", speed), Color::DarkGray);
    }

    seg!(
        "   q quit · p pause · +/- speed · r prey · t predator · f food",
        Color::DarkGray
    );
}

fn main() -> io::Result<()> {
    // Load configuration (falls back to defaults if config.toml is missing/invalid).
    let config = Config::load("config.toml").unwrap_or_else(|e| {
        eprintln!("warning: {} — using defaults", e);
        Config::defaults()
    });

    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
    let _guard = TermGuard; // restores the terminal on any exit path (including panic)

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;

    let result = run(&mut terminal, &config);

    terminal.show_cursor()?;
    io::stdout().flush()?;
    result
}

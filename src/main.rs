//! Conway's Game of Life driven by **Bevy's ECS**, rendered in the terminal with ratatui.
//!
//! Every cell is a Bevy entity carrying components, global state lives in resources, and
//! the automaton advances through a Bevy schedule of systems. Cells render as dim glyphs
//! that "grow in" over their first generations, then mature toward cyan/blue as they age.
//! The mouse can be used to paint new life onto the grid.
//!
//! Controls:
//!   * `q` or `Esc` — quit
//!   * `p` or `Space` — pause / resume
//!   * Mouse movement — paints new life onto the grid

mod color;
mod game_of_life;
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

use game_of_life::BevyGameOfLife;

/// Target frame interval (~30 FPS).
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

// ── main loop ─────────────────────────────────────────────────────────────────

fn run(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    let size = terminal.size()?;
    let mut gol = BevyGameOfLife::new(size.width, size.height);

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
                    gol.set_cursor(column, row);
                }
                Event::Resize(w, h) => gol.resize(w, h),
                _ => {}
            }
        }

        if !paused {
            gol.tick();
        }

        terminal.draw(|frame| {
            gol.render(frame);

            // Draw the effect name in the top-right corner.
            let name = "Game of Life (Bevy)";
            let area = frame.area();
            let buf = frame.buffer_mut();
            for (i, ch) in name.chars().rev().enumerate() {
                let x = area.x + area.width.saturating_sub(1 + i as u16);
                if x >= area.x {
                    buf[(x, area.y)].set_char(ch).set_fg(Color::DarkGray);
                }
            }
        })?;

        thread::sleep(FRAME_INTERVAL);
    }
}

fn main() -> io::Result<()> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;

    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.hide_cursor()?;

    let result = run(&mut terminal);

    disable_raw_mode()?;
    execute!(io::stdout(), DisableMouseCapture, LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    result
}

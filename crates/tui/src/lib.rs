use anyhow::Result;
use camora_client::Client;
use camora_core::Change;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Print, SetAttribute},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    io::{self, Write},
    time::Duration,
};

struct Terminal;
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

fn safe(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

pub fn run(client: &Client) -> Result<()> {
    terminal::enable_raw_mode()?;
    let _terminal = Terminal;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, Hide)?;
    let mut selected = 0usize;
    let mut message = String::new();
    loop {
        let status = client.status()?;
        let config = client.config()?;
        let routes: Vec<_> = config.routes.iter().collect();
        selected = selected.min(routes.len().saturating_sub(1));
        let (width, height) = terminal::size()?;
        let rows = usize::from(height.saturating_sub(7));
        let offset = selected.saturating_sub(rows.saturating_sub(1));
        queue!(
            out,
            MoveTo(0, 0),
            Clear(ClearType::All),
            SetAttribute(Attribute::Bold),
            Print("CAMORA  /  Routing\r\n"),
            SetAttribute(Attribute::Reset),
            Print(format!(
                "{} sources  ·  {} outputs  ·  {} cameras\r\n\r\n",
                status.sources, status.outputs, status.cameras
            ))
        )?;
        for (i, (id, route)) in routes.iter().enumerate().skip(offset).take(rows) {
            let state = status
                .workers
                .get(&format!("route/{id}"))
                .map(|worker| worker.state.as_str())
                .unwrap_or(if route.enabled { "starting" } else { "paused" });
            let line = format!(
                "{} {id}  {} → {}  [{state}]",
                if i == selected { ">" } else { " " },
                route.source,
                route.output
            );
            queue!(
                out,
                Print(
                    line.chars()
                        .take(usize::from(width.saturating_sub(1)))
                        .collect::<String>()
                ),
                Print("\r\n")
            )?;
        }
        if routes.is_empty() {
            queue!(out, Print("No routes configured.\r\n"))?;
        }
        queue!(
            out,
            Print("\r\n↑/↓ Select   Space Toggle   Q Quit\r\n"),
            Print(
                safe(&message)
                    .chars()
                    .take(usize::from(width.saturating_sub(1)))
                    .collect::<String>()
            )
        )?;
        out.flush()?;
        if !event::poll(Duration::from_secs(1))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Up => selected = selected.saturating_sub(1),
            KeyCode::Down => selected = (selected + 1).min(routes.len().saturating_sub(1)),
            KeyCode::Char(' ') => {
                if let Some((id, route)) = routes.get(selected) {
                    message = match client.change(Change::SetRouteEnabled {
                        id: (*id).clone(),
                        enabled: !route.enabled,
                    }) {
                        Ok(()) => format!("Updated {id}"),
                        Err(error) => error.to_string(),
                    };
                }
            }
            _ => {}
        }
    }
    Ok(())
}

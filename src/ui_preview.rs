//! Experimental visual-only workspace. No network or file operations.
use std::io::{self, Write};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};

struct Screen;
impl Drop for Screen {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), ResetColor, Show, LeaveAlternateScreen);
    }
}

fn clipped(s: &str, width: usize) -> String { s.chars().take(width).collect() }
fn paint(out: &mut io::Stdout, x: u16, y: u16, s: &str, width: usize, fg: Color, bg: Color) -> io::Result<()> {
    queue!(out, MoveTo(x, y), SetForegroundColor(fg), SetBackgroundColor(bg), Print(clipped(s, width)), ResetColor)
}

pub fn run() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let guard = Screen;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, Hide)?;
    let mut input = String::new();
    let mut messages = vec![
        "low:~$ Изучи проект и предложи план.".to_owned(),
        "[ ... ] думаю".to_owned(),
        "[ tool ] list_dir".to_owned(),
        "agent > Это демонстрация интерфейса; API не вызывается.".to_owned(),
    ];
    let commands = ["/model", "/mode plan", "/mode act", "/mode auto", "/effort low", "/effort med", "/effort high", "/perms", "/compact", "/clear", "/open-router-free-model-helper", "/help", "/exit"];
    let mut menu = false;
    let mut mode = "ACT";
    let mut effort = "MED";
    loop {
        let (w, h) = terminal::size()?;
        let width = w as usize;
        queue!(out, SetBackgroundColor(Color::Rgb { r: 16, g: 22, b: 19 }), Clear(ClearType::All))?;
        if w < 32 || h < 9 {
            paint(&mut out, 0, 0, "Увеличьте окно терминала (минимум 32x9).", width, Color::White, Color::Black)?;
            paint(&mut out, 0, 1, "Esc — выход", width, Color::White, Color::Black)?;
        } else {
            let top_bg = Color::Rgb { r: 37, g: 51, b: 42 };
            let bg = Color::Rgb { r: 16, g: 22, b: 19 };
            let dim = Color::Rgb { r: 139, g: 165, b: 145 };
            let accent = Color::Rgb { r: 185, g: 215, b: 173 };
            let text = Color::Rgb { r: 224, g: 227, b: 210 };
            paint(&mut out, 0, 0, &" ".repeat(width), width, text, top_bg)?;
            paint(&mut out, 1, 0, "LOW / WORKSPACE    [ПРЕДПРОСМОТР]", width.saturating_sub(2), accent, top_bg)?;
            let sidebar = if w >= 78 { 21u16 } else { 0 };
            if sidebar > 0 {
                for y in 1..h.saturating_sub(1) { paint(&mut out, sidebar - 1, y, "│", 1, dim, bg)?; }
                for (line, value) in ["   /\\_/\\", "  ( o.o )", "   > ^ < ~o", "", "WORKSPACE", "> conversation", "  project", "  skills", "  tools", "", "CONNECTED", "  preview"].iter().enumerate() {
                    let y = line as u16 + 2;
                    if y < h.saturating_sub(3) { paint(&mut out, 1, y, value, sidebar as usize - 2, accent, bg)?; }
                }
            }
            let left = sidebar + 2;
            let available = w.saturating_sub(left + 1) as usize;
            paint(&mut out, left, 2, "01 / CONVERSATION - LOW-CLI-AGENT", available, dim, bg)?;
            let rows = h.saturating_sub(7) as usize;
            let start = messages.len().saturating_sub(rows);
            for (i, line) in messages.iter().skip(start).take(rows).enumerate() {
                let fg = if line.starts_with("[ tool ]") { Color::Rgb { r: 223, g: 185, b: 131 } } else if line.starts_with("low:~$") || line.starts_with("agent >") { accent } else { text };
                paint(&mut out, left, 4 + i as u16, line, available, fg, bg)?;
            }
            if menu {
                let matches: Vec<_> = commands.iter().filter(|c| input.is_empty() || c.starts_with(&input)).take(5).collect();
                let y_start = h.saturating_sub(4 + matches.len() as u16);
                for (i, command) in matches.iter().enumerate() {
                    paint(&mut out, left, y_start + i as u16, command, available, accent, top_bg)?;
                }
            }
            let prompt = format!("low:~$ {input}");
            paint(&mut out, left, h - 2, &prompt, available, accent, bg)?;
            let status_bg = Color::Rgb { r: 182, g: 203, b: 165 };
            paint(&mut out, 0, h - 1, &" ".repeat(width), width, Color::Black, status_bg)?;
            let status = format!(" MODE {mode} | EFFORT {effort} | PERMS SAFE | TOKENS -- | CONTEXT -- ");
            paint(&mut out, 0, h - 1, &status, width, Color::Black, status_bg)?;
        }
        out.flush()?;
        let key = match event::read()? { Event::Key(k) if k.kind != KeyEventKind::Release => k, _ => continue };
        if key.code == KeyCode::Esc || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')) { break; }
        match key.code {
            KeyCode::Tab => menu = !menu,
            KeyCode::Backspace => { input.pop(); },
            KeyCode::Enter => {
                let command = input.trim().to_string(); input.clear(); menu = false;
                if command.is_empty() { continue; }
                if command == "/exit" { break; }
                if command == "/clear" { messages.clear(); continue; }
                messages.push(format!("low:~$ {command}"));
                match command.as_str() {
                    "/mode plan" => mode = "PLAN", "/mode act" => mode = "ACT", "/mode auto" => mode = "AUTO",
                    "/effort low" => effort = "LOW", "/effort med" => effort = "MED", "/effort high" => effort = "HIGH", _ => (),
                }
                messages.push("[ demo ] Это только макет. Реальный запрос не выполнялся.".to_string());
                if messages.len() > 200 { messages.drain(..100); }
            }
            KeyCode::Char(c) if !c.is_control() && !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                if input.chars().count() < 200 { input.push(c); }
            }
            _ => (),
        }
    }
    drop(guard);
    Ok(())
}

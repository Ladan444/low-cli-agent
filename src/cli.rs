use std::io::{self, IsTerminal, Write};
use crossterm::{
    cursor, execute,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal::{self, ClearType},
};

const COMMANDS: &[(&str, &str)] = &[
    ("/open-router-free-model-helper", "настройка OpenRouter и выбор бесплатной модели"),
    ("/model", "показать или сменить модель в текущей сессии"),
    ("/mode", "режим plan, act или auto"),
    ("/effort", "уровень усилий"),
    ("/perms", "разрешения инструментов"),
    ("/clear", "очистить историю"),
    ("/plan", "составить план без изменений"),
    ("/skill", "использовать навык"),
    ("/help", "показать справку"),
    ("/exit", "выйти"),
];

struct Raw;
impl Drop for Raw { fn drop(&mut self) { let _ = terminal::disable_raw_mode(); } }

pub fn read_line(colors: bool) -> io::Result<Option<String>> {
    let prompt = if colors { "\x1b[32mlow:~$ \x1b[0m" } else { "low:~$ " };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        print!("{prompt}"); io::stdout().flush()?;
        let mut line = String::new();
        return if io::stdin().read_line(&mut line)? == 0 { Ok(None) } else { Ok(Some(line)) };
    }
    if terminal::enable_raw_mode().is_err() {
        print!("{prompt}"); io::stdout().flush()?;
        let mut line = String::new();
        return if io::stdin().read_line(&mut line)? == 0 { Ok(None) } else { Ok(Some(line)) };
    }
    let _raw = Raw;
    let mut text = String::new();
    print!("{prompt}"); io::stdout().flush()?;
    loop {
        let key = match event::read()? { Event::Key(k) if k.kind != KeyEventKind::Release => k, _ => continue };
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('d')) {
            print!("\r\n"); io::stdout().flush()?; return Ok(None);
        }
        match key.code {
            KeyCode::Enter => { print!("\r\n"); io::stdout().flush()?; return Ok(Some(text)); }
            KeyCode::Tab => {
                let prefix = if text.starts_with('/') && !text.contains(' ') { text.as_str() } else { "" };
                let matches: Vec<_> = COMMANDS.iter().filter(|(cmd, _)| cmd.starts_with(prefix)).collect();
                print!("\r\n");
                if matches.is_empty() { print!("  Нет подходящих команд.\r\n"); }
                for (cmd, desc) in &matches { print!("  {cmd:<32} {desc}\r\n"); }
                if matches.len() == 1 && !prefix.is_empty() { text = matches[0].0.to_string(); }
                print!("{prompt}{text}"); io::stdout().flush()?;
            }
            KeyCode::Backspace => {
                if text.pop().is_some() {
                    execute!(io::stdout(), cursor::MoveToColumn(0), terminal::Clear(ClearType::CurrentLine))?;
                    print!("{prompt}{text}"); io::stdout().flush()?;
                }
            }
            KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) && !c.is_control() => {
                text.push(c); print!("{c}"); io::stdout().flush()?;
            }
            _ => ()
        }
    }
}

mod ui_preview;
mod cli;
mod mcp;
mod setup;
mod state;
use state::{Mode, Effort, Permission, Group, Permissions, Usage};

use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env, fs,
    io::{self, IsTerminal, Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    time::Duration,
};

const MAX_FILE: u64 = 1024 * 1024;
const MAX_OUTPUT: usize = 48 * 1024;
const MAX_RESPONSE: u64 = 4 * 1024 * 1024;
const MAX_ROUNDS: usize = 20;
const IGNORED: &[&str] = &[".git", ".hg", ".svn", "target", "node_modules", "bin", "obj", ".venv"];

const SYSTEM: &str = "Ты помощник разработчика. Отвечай по-русски, если не попросили иначе. Изучай относящиеся к задаче файлы перед изменениями. Не утверждай, что действие выполнено, если инструмент этого не подтвердил. Не читай и не отправляй секреты без явной необходимости и разрешения пользователя. Кратко сообщай об изменениях и проверках.";
const PLAN: &str = "Режим планирования: только изучай проект и составь пошаговый план. Не изменяй файлы и не запускай команды. Дождись явного ответа пользователя «ок» перед реализацией.";

#[cfg(windows)]
fn console_setup() -> bool {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP, ENABLE_VIRTUAL_TERMINAL_PROCESSING, STD_OUTPUT_HANDLE};
    unsafe {
        SetConsoleCP(65001);
        SetConsoleOutputCP(65001);
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        GetConsoleMode(handle, &mut mode) != 0 && SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}
#[cfg(not(windows))]
fn console_setup() -> bool { io::stdout().is_terminal() }

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max { return text.to_string(); }
    let mut end = max;
    while !text.is_char_boundary(end) { end -= 1; }
    format!("{}\n... [вывод обрезан]", &text[..end])
}

struct Config { url: String, key: String, model: String, max_context: u64 }
fn config() -> Result<Config, String> {
    let here = env::current_dir().map_err(|e| e.to_string())?.join("config.env");
    let beside = env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("config.env")));
    let file = if here.is_file() { Some(here) } else { beside.filter(|p| p.is_file()) };
    let mut values = HashMap::new();
    if let Some(path) = file {
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') { continue; }
            let (k, v) = line.split_once('=').ok_or_else(|| format!("{}:{}: ожидается KEY=VALUE", path.display(), i + 1))?;
            let mut v = v.trim();
            if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) { v = &v[1..v.len()-1]; }
            values.insert(k.trim().to_string(), v.to_string());
        }
    }
    let get = |name: &str| -> Result<String, String> {
        match env::var(name) {
            Ok(v) => Ok(v),
            Err(env::VarError::NotPresent) => Ok(values.get(name).cloned().unwrap_or_default()),
            Err(_) => Err(format!("{name}: некорректный Unicode")),
        }
    };
    let url = get("LLM_API_URL")?.trim().trim_end_matches('/').to_string();
    let key = get("LLM_API_KEY")?;
    let model = get("LLM_MODEL")?.trim().to_string();
    if !(url.starts_with("https://") || url.starts_with("http://")) { return Err("LLM_API_URL должен начинаться с https:// или http://".into()); }
    if model.is_empty() { return Err("Не задан LLM_MODEL".into()); }
    let max_raw = get("MAX_CONTEXT_TOKENS")?;
    let max_context = if max_raw.trim().is_empty() { 128_000 } else {
        max_raw.trim().parse::<u64>().ok().filter(|v| *v > 0).ok_or("MAX_CONTEXT_TOKENS должно быть положительным целым")?
    };
    Ok(Config { url, key, model, max_context })
}

fn relative(input: &str) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for part in Path::new(input).components() {
        match part {
            Component::CurDir => (),
            Component::Normal(p) => out.push(p),
            _ => return Err("Разрешены только относительные пути без '..'".into()),
        }
    }
    Ok(out)
}
fn existing(root: &Path, input: &str) -> Result<PathBuf, String> {
    let p = fs::canonicalize(root.join(relative(input)?)).map_err(|e| format!("Путь {input:?}: {e}"))?;
    if !p.starts_with(root) { return Err("Путь ведёт за пределы проекта".into()); }
    Ok(p)
}
fn writable(root: &Path, input: &str) -> Result<PathBuf, String> {
    let rel = relative(input)?;
    let name = rel.file_name().ok_or("Укажите имя файла")?;
    let parent = fs::canonicalize(root.join(rel.parent().unwrap_or(Path::new(""))))
        .map_err(|e| format!("Ошибка родительской директории: {e}"))?;
    if !parent.starts_with(root) || !parent.is_dir() { return Err("Родительская директория вне проекта".into()); }
    let target = parent.join(name);
    match fs::symlink_metadata(&target) {
        Ok(m) => {
            if m.file_type().is_symlink() { return Err("Запись через ссылку запрещена".into()); }
            let p = fs::canonicalize(&target).map_err(|e| e.to_string())?;
            if !p.starts_with(root) || !p.is_file() { return Err("Цель должна быть файлом внутри проекта".into()); }
            Ok(p)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(e) => Err(e.to_string()),
    }
}
fn read_text(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_FILE { return Err("Нужен файл размером не более 1 МиБ".into()); }
    let mut data = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_FILE { return Err("Файл превышает 1 МиБ".into()); }
    String::from_utf8(data).map_err(|_| "Файл не является корректным UTF-8".into())
}
fn rules(root: &Path) -> Result<String, String> {
    for name in ["AGENT.md", "AGENTS.md"] {
        if root.join(name).exists() { return read_text(&existing(root, name)?); }
    }
    Ok(String::new())
}
fn ignored(name: &str) -> bool { IGNORED.iter().any(|n| name.eq_ignore_ascii_case(n)) }
fn string<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a.get(key).and_then(Value::as_str).ok_or_else(|| format!("{key} должен быть строкой"))
}
fn line_arg(a: &Value, key: &str, default: usize) -> Result<usize, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| format!("{key} должен быть положительным целым"))?;
            if n == 0 || n > usize::MAX as u64 { return Err(format!("Некорректный {key}")); }
            Ok(n as usize)
        }
    }
}
fn confirm(description: &str) -> bool {
    if !io::stdin().is_terminal() { eprintln!("Подтверждение невозможно: stdin не является консолью."); return false; }
    eprintln!("\n{description}");
    eprint!("Разрешить? [y/n]: ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok() && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn definitions(planning: bool) -> Vec<Value> {
    let mut t = vec![
        json!({"type":"function","function":{"name":"list_dir","description":"Список содержимого директории, без мусорных папок.","parameters":{"type":"object","properties":{"path":{"type":"string"}},"additionalProperties":false}}}),
        json!({"type":"function","function":{"name":"read_file","description":"Читать UTF-8 файл, строки с 1, границы включительны.","parameters":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer","minimum":1},"end_line":{"type":"integer","minimum":1}},"required":["path"],"additionalProperties":false}}}),
        json!({"type":"function","function":{"name":"search_text","description":"Поиск подстроки по UTF-8 файлам проекта.","parameters":{"type":"object","properties":{"query":{"type":"string"},"path":{"type":"string"}},"required":["query"],"additionalProperties":false}}}),
    ];
    if !planning { t.extend([
        json!({"type":"function","function":{"name":"write_file","description":"Создать или перезаписать файл; родительская папка должна существовать.","parameters":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"],"additionalProperties":false}}}),
        json!({"type":"function","function":{"name":"patch_file","description":"Заменить единственное точное вхождение old_text.","parameters":{"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"}},"required":["path","old_text","new_text"],"additionalProperties":false}}}),
        json!({"type":"function","function":{"name":"run_cmd","description":"Выполнить команду через cmd /C после подтверждения пользователя.","parameters":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"],"additionalProperties":false}}}),
    ]); }
    t
}

struct Search { files: usize, matches: usize, output: String, limited: bool }
fn walk(root: &Path, path: &Path, query: &str, state: &mut Search) -> Result<(), String> {
    if state.files >= 5000 || state.matches >= 200 || state.output.len() >= MAX_OUTPUT { state.limited = true; return Ok(()); }
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() { return Ok(()); }
    let resolved = fs::canonicalize(path).map_err(|e| e.to_string())?;
    if !resolved.starts_with(root) { return Ok(()); }
    if meta.is_dir() {
        let entries = fs::read_dir(&resolved).map_err(|e| format!("{}: {e}", resolved.display()))?;
        for entry in entries.flatten() {
            let kind = match entry.file_type() { Ok(k) => k, Err(_) => continue };
            if kind.is_symlink() || (kind.is_dir() && ignored(&entry.file_name().to_string_lossy())) { continue; }
            walk(root, &entry.path(), query, state)?;
            if state.limited { break; }
        }
    } else if meta.is_file() {
        state.files += 1;
        if let Ok(text) = read_text(&resolved) {
            let name = resolved.strip_prefix(root).unwrap_or(&resolved).display();
            for (i, line) in text.lines().enumerate() {
                if line.contains(query) {
                    state.matches += 1;
                    state.output.push_str(&format!("{name}:{}: {line}\n", i + 1));
                    if state.matches >= 200 || state.output.len() >= MAX_OUTPUT { state.limited = true; break; }
                }
            }
        }
    }
    Ok(())
}

fn execute(root: &Path, safe: bool, planning: bool, name: &str, a: &Value) -> Result<String, String> {
    if planning && !matches!(name, "list_dir" | "read_file" | "search_text") { return Err("Инструмент запрещён в режиме планирования".into()); }
    match name {
        "list_dir" => {
            let p = existing(root, a.get("path").and_then(Value::as_str).unwrap_or("."))?;
            let mut lines = Vec::new();
            for entry in fs::read_dir(p).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                if kind.is_dir() && ignored(&name) { continue; }
                let suffix = if kind.is_symlink() { " [ссылка]" } else if kind.is_dir() { "/" } else { "" };
                lines.push(format!("{name}{suffix}"));
                if lines.len() >= 2000 { lines.push("... [лимит записей]".into()); break; }
            }
            lines.sort();
            Ok(clip(&lines.join("\n"), MAX_OUTPUT))
        }
        "read_file" => {
            let text = read_text(&existing(root, string(a, "path")?)?)?;
            let start = line_arg(a, "start_line", 1)?;
            let end = line_arg(a, "end_line", usize::MAX)?;
            if end < start { return Err("end_line меньше start_line".into()); }
            let mut out = String::new();
            for (i, line) in text.lines().enumerate() {
                let n = i + 1;
                if n < start { continue; }
                if n > end { break; }
                out.push_str(&format!("{n}: {line}\n"));
                if out.len() > MAX_OUTPUT { break; }
            }
            Ok(clip(&out, MAX_OUTPUT))
        }
        "search_text" => {
            let query = string(a, "query")?;
            if query.is_empty() { return Err("Пустая строка поиска запрещена".into()); }
            let path = existing(root, a.get("path").and_then(Value::as_str).unwrap_or("."))?;
            let mut s = Search { files: 0, matches: 0, output: String::new(), limited: false };
            walk(root, &path, query, &mut s)?;
            if s.output.is_empty() { s.output.push_str("Совпадений не найдено."); }
            if s.limited { s.output.push_str("\n[Поиск остановлен из-за лимита.]"); }
            Ok(clip(&s.output, MAX_OUTPUT))
        }
        "write_file" => {
            let name = string(a, "path")?;
            let content = string(a, "content")?;
            if content.len() as u64 > MAX_FILE { return Err("Содержимое превышает 1 МиБ".into()); }
            let path = writable(root, name)?;
            if safe && !confirm(&format!("Запись файла: {name}")) { return Err("Запись отклонена".into()); }
            fs::write(path, content).map_err(|e| e.to_string())?;
            Ok(format!("Файл записан: {name}"))
        }
        "patch_file" => {
            let name = string(a, "path")?;
            let old = string(a, "old_text")?;
            let new = string(a, "new_text")?;
            if old.is_empty() { return Err("old_text не должен быть пустым".into()); }
            let path = writable(root, name)?;
            let text = read_text(&path)?;
            // Поиск перекрывающихся вхождений тоже делает замену неоднозначной.
            let count = text.char_indices().filter(|(i, _)| text[*i..].starts_with(old)).take(2).count();
            if count != 1 { return Err("old_text должен встречаться ровно один раз".into()); }
            let result = text.replacen(old, new, 1);
            if result.len() as u64 > MAX_FILE { return Err("Результат превышает 1 МиБ".into()); }
            if safe && !confirm(&format!("Изменение файла: {name}")) { return Err("Изменение отклонено".into()); }
            fs::write(path, result).map_err(|e| e.to_string())?;
            Ok(format!("Файл изменён: {name}"))
        }
        "run_cmd" => {
            let command = string(a, "command")?;
            if command.trim().is_empty() { return Err("Пустая команда".into()); }
            if !confirm(&format!("Команда для выполнения:\n{command}")) { return Err("Команда отклонена или подтверждение недоступно".into()); }
            let status = Command::new("cmd").args(["/C", command]).current_dir(root).status().map_err(|e| e.to_string())?;
            Ok(format!("Команда завершена. Статус: {status}"))
        }
        _ => Err(format!("Неизвестный инструмент: {name}")),
    }
}

struct App { cfg: Config, http: ureq::Agent, root: PathBuf, system: String, messages: Vec<Value>, planning: bool, plan_ready: bool, perms: Permissions, mode: Mode, effort: Effort, usage: Usage, mcp: Option<mcp::Mcp> }
impl App {
    fn new(cfg: Config, safe: bool) -> Result<Self, String> {
        let root = fs::canonicalize(env::current_dir().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let rules = rules(&root)?;
        let system = if rules.is_empty() { SYSTEM.to_string() } else { format!("{SYSTEM}\n\nПравила проекта:\n{rules}") };
        let http = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(180)).timeout_write(Duration::from_secs(60)).build();
        let mcp_path = root.join(".low-agent").join("mcp.json");
        let mcp = if mcp_path.exists() {
            let path = existing(&root, ".low-agent/mcp.json")?;
            let text = read_text(&path)?;
            let value: Value = serde_json::from_str(&text).map_err(|e| format!("mcp.json: {e}"))?;
            let command = value.get("command").and_then(Value::as_str).unwrap_or("");
            let args = value.get("args").unwrap_or(&Value::Null).to_string();
            if confirm(&format!("MCP-сервер получит ваши права и может изменять любые файлы и обращаться к сети. Доверять на эту сессию и запустить?\nКоманда: {command}\nАргументы: {args}")) {
                match mcp::Mcp::start(&root, &value) {
                    Ok(server) => { eprintln!("MCP: подключено инструментов: {}", server.tools.len()); Some(server) }
                    Err(e) => { eprintln!("MCP отключён: {e}"); None }
                }
            } else { eprintln!("MCP отключён."); None }
        } else { None };
        Ok(Self { cfg, http, root, system, messages: Vec::new(), planning: false, plan_ready: false, perms: Permissions::new(safe), mode: Mode::Act, effort: Effort::Med, usage: Usage::default(), mcp })
    }
    fn request(&self) -> Result<Value, String> {
        let context = self.usage.current_context.map(|n| format!("{n}/{} ({:.1}%)", self.cfg.max_context, n as f64 * 100.0 / self.cfg.max_context as f64)).unwrap_or_else(|| "неизвестно".into());
        let instruction = match self.effort { Effort::Low => "Отвечай кратко, избегай лишних пояснений.", Effort::Med => "Уделяй задаче разумное внимание.", Effort::High => "Внимательно анализируй архитектуру, граничные случаи и возможные ошибки." };
        let system = format!("{}\n{}\n[SYSTEM STATE]\nAction Mode: {:?}\nReasoning Effort: {:?}\nContext Usage (approx.): {}\n[BEHAVIOR RULES]\n{}\n{}\nПри заполнении контекста более 85% предупреди пользователя о /compact.", self.system, if self.planning { PLAN } else { "" }, self.mode, self.effort, context, if self.planning { PLAN } else { "Работай с учётом текущих разрешений." }, instruction);
        let mut messages = vec![json!({"role":"system","content":system})];
        messages.extend(self.messages.iter().cloned());
        let mut tools = definitions(self.planning);
        if !self.planning { if let Some(mcp) = &self.mcp { tools.extend(mcp.tools.iter().cloned()); } }
        let body = json!({"model":self.cfg.model,"messages":messages,"tools":tools,"tool_choice":"auto","stream":false});
        let mut req = self.http.post(&format!("{}/chat/completions", self.cfg.url)).set("Content-Type", "application/json");
        if !self.cfg.key.is_empty() { req = req.set("Authorization", &format!("Bearer {}", self.cfg.key)); }
        let response = match req.send_json(body) {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let mut bytes = Vec::new();
                let _ = r.into_reader().take(4096).read_to_end(&mut bytes);
                return Err(format!("HTTP {code}: {}", String::from_utf8_lossy(&bytes)));
            }
            Err(e) => return Err(format!("Ошибка сети: {e}")),
        };
        let mut bytes = Vec::new();
        response.into_reader().take(MAX_RESPONSE + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RESPONSE { return Err("Ответ API превышает 4 МиБ".into()); }
        serde_json::from_slice(&bytes).map_err(|e| format!("Некорректный JSON ответа: {e}"))
    }
    fn turn(&mut self, text: &str) -> Result<(), String> {
        self.messages.push(json!({"role":"user","content":text}));
        for _ in 0..MAX_ROUNDS {
            eprintln!("[ ... ] думаю");
            let response = self.request()?;
            self.usage.record(response.pointer("/usage/prompt_tokens").and_then(Value::as_u64), response.pointer("/usage/completion_tokens").and_then(Value::as_u64), response.pointer("/usage/total_tokens").and_then(Value::as_u64));
            let message = response.pointer("/choices/0/message").and_then(Value::as_object).ok_or("В ответе отсутствует choices[0].message")?;
            let content = message.get("content").and_then(Value::as_str).unwrap_or("");
            let calls = message.get("tool_calls").and_then(Value::as_array).cloned().unwrap_or_default();
            if calls.is_empty() {
                if content.is_empty() { return Err("Модель вернула пустой ответ".into()); }
                println!("\n{content}\n");
                self.messages.push(json!({"role":"assistant","content":content}));
                return Ok(());
            }
            for call in &calls {
                if call.get("id").and_then(Value::as_str).is_none() || call.pointer("/function/name").and_then(Value::as_str).is_none() || call.pointer("/function/arguments").and_then(Value::as_str).is_none() { return Err("Некорректный tool_call".into()); }
            }
            if !content.is_empty() { println!("\n{content}"); }
            self.messages.push(json!({"role":"assistant","content":if content.is_empty() { Value::Null } else { json!(content) },"tool_calls":calls}));
            for call in &calls {
                let id = call["id"].as_str().unwrap_or_default();
                let name = call["function"]["name"].as_str().unwrap_or_default();
                let raw = call["function"]["arguments"].as_str().unwrap_or_default();
                eprintln!("[ tool ] {name}");
                let result = match serde_json::from_str::<Value>(raw) {
                    Ok(args) if args.is_object() => {
                        let group = match name {
                            "list_dir" | "read_file" | "search_text" => Some(Group::Read),
                            "write_file" | "patch_file" => Some(Group::Write),
                            "run_cmd" => Some(Group::Exec),
                            n if n.starts_with("mcp_tool_") => Some(Group::Mcp),
                            _ => None,
                        };
                        match group {
                            None => Err(format!("Неизвестный инструмент: {name}")),
                            Some(group) => match self.perms.effective(self.mode, group) {
                                Permission::Deny => Err("Инструмент запрещён текущими правами".into()),
                                Permission::Ask if group != Group::Exec && !confirm(&format!("Инструмент {name}, аргументы: {}", clip(&args.to_string(), 2000))) => Err("Действие отклонено пользователем".into()),
                                _ if group == Group::Mcp => match &mut self.mcp { Some(mcp) => mcp.execute(name, &args), None => Err("MCP отключён".into()) },
                                _ => execute(&self.root, false, self.planning, name, &args),
                            }
                        }
                    },
                    Ok(_) => Err("Аргументы должны быть объектом".into()),
                    Err(e) => Err(format!("Ошибка JSON аргументов: {e}")),
                };
                let output = match result { Ok(s) => clip(&s, MAX_OUTPUT), Err(e) => format!("Ошибка: {e}") };
                self.messages.push(json!({"role":"tool","tool_call_id":id,"content":output}));
            }
        }
        Err(format!("Достигнут лимит {MAX_ROUNDS} обращений к модели за ход"))
    }
}

fn welcome(colors: bool, model: &str) {
    let art = r#"      /\_/\
     ( o.o )    ~~~o
      > ^ <  _/    @@@
     /     \       @
    (_/   \_)"#;
    if colors { print!("\x1b[32m"); }
    println!("+--------------------------------------+\n|  LOW-CLI-AGENT / TERMINAL    v0.4.0  |\n+--------------------------------------+\n{art}\n\n  [ подключение ]  {model}\n  [ команды ]      Tab  /help\n  [ выход ]        /exit\n----------------------------------------");
    if colors { print!("\x1b[0m"); }
}

fn skill(root: &Path, name: &str) -> Result<String, String> {
    match name {
        "review" => Ok("Проведи ревью кода: найди ошибки, риски безопасности и недостаток тестов. Укажи конкретные файлы и строки. Не изменяй файлы без отдельной просьбы.".into()),
        "explain" => Ok("Изучи относящийся к задаче код и объясни его устройство, поток данных и важные ограничения. Не изменяй файлы без отдельной просьбы.".into()),
        "test" => Ok("Изучи проект и предложи необходимые тесты. При необходимости запусти существующие тесты после обязательного подтверждения команды. Сообщи реальные результаты.".into()),
        _ => {
            if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_') { return Err("Имя навыка: только латинские буквы, цифры, - и _".into()); }
            let path = format!(".low-agent/skills/{name}.md");
            read_text(&existing(root, &path)?)
        }
    }
}

fn help() {
    println!("low-cli-agent.exe [--safe] [\"задача\"]\nlow-cli-agent.exe --setup — настройка OpenRouter\nTab — список команд\n/open-router-free-model-helper — мастер OpenRouter\n/model [идентификатор] — показать или сменить модель в текущей сессии\n/plan <задача> — план без изменений\nок — утвердить план\n/clear — очистить историю\n/skill <имя> <задача> — навык (review, explain, test или файл)\n/help — справка\n/exit — выход\n--safe требует подтверждения записи; команды требуют подтверждения всегда.");
}
fn run() -> Result<(), String> {
    let colors = console_setup();
    let mut safe = false;
    let mut ui_preview_requested = false;
    let mut setup_requested = false;
    let mut parts = Vec::new();
    let mut options_done = false;
    for arg in env::args().skip(1) {
        if !options_done && arg == "--" { options_done = true; }
        else if !options_done && arg == "--safe" { safe = true; }
        else if !options_done && arg == "--ui-preview" { ui_preview_requested = true; }
        else if !options_done && arg == "--setup" { setup_requested = true; }
        else if !options_done && (arg == "--help" || arg == "-h") { help(); return Ok(()); }
        else if !options_done && arg.starts_with("--") { return Err(format!("Неизвестный параметр: {arg}")); }
        else { parts.push(arg); }
    }
    if ui_preview_requested {
        if safe || setup_requested || !parts.is_empty() { return Err("Используйте --ui-preview без других аргументов".into()); }
        return ui_preview::run().map_err(|e| format!("Ошибка предпросмотра терминала: {e}"));
    }
    if setup_requested {
        if safe || !parts.is_empty() { return Err("Используйте --setup без других аргументов".into()); }
        return setup::run();
    }
    let initial_config = match config() {
        Ok(cfg) => cfg,
        Err(e) if parts.is_empty() => {
            eprintln!("Настройки не загружены: {e}\nВведите /open-router-free-model-helper или нажмите Tab.");
            Config { url: String::new(), key: String::new(), model: String::new(), max_context: 128_000 }
        }
        Err(e) => return Err(e),
    };
    let mut app = App::new(initial_config, safe)?;
    if !parts.is_empty() {
        let prompt = parts.join(" ");
        if let Some(task) = prompt.strip_prefix("/plan ") {
            if task.trim().is_empty() { return Err("Укажите задачу после /plan".into()); }
            app.planning = true; app.mode = Mode::Plan;
            return app.turn(task.trim());
        }
        return app.turn(&prompt);
    }
    welcome(colors, &app.cfg.model);
    loop {
        let input = match cli::read_line(colors) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(e) => { eprintln!("Ошибка ввода: {e}"); break; }
        };
        let input = input.trim();
        if input.is_empty() { continue; }
        match input {
            "/exit" | "/quit" => break,
            "/help" => { help(); println!("/mode plan|act|auto — режим\n/effort low|med|high — глубина\n/perms [группа auto|ask|deny] — разрешения"); continue; }
            "/open-router-free-model-helper" => {
                match setup::run() {
                    Ok(()) => match config() {
                        Ok(cfg) => { app.cfg = cfg; app.messages.clear(); app.usage.clear_context(); app.planning = false; app.mode = Mode::Act; app.plan_ready = false; println!("Настройки загружены; история очищена. Модель: {}", app.cfg.model); }
                        Err(e) => eprintln!("Не удалось загрузить настройки: {e}"),
                    },
                    Err(e) => eprintln!("Настройка: {e}"),
                }
                continue;
            }
            "/model" => { println!("Текущая модель: {}", if app.cfg.model.is_empty() { "не настроена" } else { &app.cfg.model }); continue; }
            "/clear" => { app.messages.clear(); app.usage.clear_context(); app.planning = false; app.mode = Mode::Act; app.plan_ready = false; println!("История очищена."); continue; }
            "/plan" => { println!("Укажите задачу: /plan <задача>"); continue; }
            _ => ()
        }
        if input == "/mode" { println!("Режим: {:?}. Используйте /mode plan|act|auto", app.mode); continue; }
        if let Some(arg) = input.strip_prefix("/mode ") {
            let mode = match arg.trim() { "plan" => Some(Mode::Plan), "act" => Some(Mode::Act), "auto" => Some(Mode::Auto), _ => None };
            if let Some(mode) = mode { app.mode = mode; app.planning = mode == Mode::Plan; app.plan_ready = false; println!("Режим: {:?}", mode); } else { eprintln!("Используйте /mode plan|act|auto"); }
            continue;
        }
        if input == "/effort" { println!("Усилия: {:?}. Используйте /effort low|med|high", app.effort); continue; }
        if let Some(arg) = input.strip_prefix("/effort ") {
            match arg.trim() { "low" => app.effort = Effort::Low, "med" => app.effort = Effort::Med, "high" => app.effort = Effort::High, _ => { eprintln!("Используйте /effort low|med|high"); continue; } }
            println!("Усилия: {:?}", app.effort); continue;
        }
        if input == "/perms" { println!("Права: {:?}", app.perms); continue; }
        if let Some(arg) = input.strip_prefix("/perms ") {
            let mut parts = arg.split_whitespace();
            let group = match parts.next() { Some("read") => Some(Group::Read), Some("write") => Some(Group::Write), Some("exec") => Some(Group::Exec), Some("mcp") => Some(Group::Mcp), _ => None };
            let perm = match parts.next() { Some("auto") => Some(Permission::Auto), Some("ask") => Some(Permission::Ask), Some("deny") => Some(Permission::Deny), _ => None };
            match (group, perm, parts.next()) {
                (Some(g), Some(p), None) => match app.perms.set(g, p) { Ok(()) => println!("Права: {:?}", app.perms), Err(e) => eprintln!("{e}") },
                _ => eprintln!("Используйте /perms read|write|exec|mcp auto|ask|deny"),
            }
            continue;
        }
        if let Some(model) = input.strip_prefix("/model ") {
            let model = model.trim();
            if model.is_empty() { println!("Укажите идентификатор модели после /model."); }
            else { app.cfg.model = model.to_string(); app.messages.clear(); app.usage.clear_context(); app.planning = false; app.mode = Mode::Act; app.plan_ready = false; println!("Модель для текущей сессии: {model}. История очищена; проверьте тариф модели у провайдера."); }
            continue;
        }
        if app.cfg.url.is_empty() || app.cfg.model.is_empty() {
            eprintln!("Сначала настройте подключение: /open-router-free-model-helper");
            continue;
        }
        let skill_prompt = if let Some(rest) = input.strip_prefix("/skill ") {
            let (name, task) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
            match skill(&app.root, name) {
                Ok(instructions) => Some(format!("Навык {name}:\n{instructions}\n\nЗадача пользователя: {task}")),
                Err(e) => { eprintln!("Навык: {e}"); continue; }
            }
        } else { None };
        let text = if let Some(text) = skill_prompt.as_deref() { text }
        else if let Some(task) = input.strip_prefix("/plan ") {
            if task.trim().is_empty() { println!("Укажите задачу после /plan."); continue; }
            app.planning = true; app.mode = Mode::Plan; app.plan_ready = false; task.trim()
        } else if app.planning && app.plan_ready && matches!(input.to_lowercase().as_str(), "ок" | "окей" | "ok" | "okay") {
            app.planning = false; app.mode = Mode::Act; app.plan_ready = false; "План утверждён. Приступай к реализации."
        } else { input };
        match app.turn(text) {
            Ok(()) => { if app.planning { app.plan_ready = true; } }
            Err(e) => {
                eprintln!("Ошибка: {e}\nИстория очищена; уже выполненные действия не отменяются.");
                app.messages.clear(); app.usage.clear_context(); app.plan_ready = false;
            }
        }
    }
    Ok(())
}
fn main() { if let Err(e) = run() { eprintln!("Ошибка: {e}"); std::process::exit(1); } }

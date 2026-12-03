//! Интерактивная настройка OpenRouter без почтовых паролей.
use serde_json::Value;
use std::{env, fs, io::{self, IsTerminal, Read, Write}, path::PathBuf, time::Duration};

const BASE: &str = "https://openrouter.ai/api/v1";
const MAX_CATALOG: u64 = 16 * 1024 * 1024;

fn prompt(label: &str) -> Result<String, String> {
    print!("{label}");
    io::stdout().flush().map_err(|e| e.to_string())?;
    let mut s = String::new();
    if io::stdin().read_line(&mut s).map_err(|e| e.to_string())? == 0 { return Err("Ввод прерван".into()); }
    Ok(s.trim().to_string())
}

#[cfg(windows)]
fn secret() -> Result<String, String> {
    use windows_sys::Win32::System::Console::{GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE};
    if !io::stdin().is_terminal() { return Err("Для ввода ключа нужна интерактивная консоль".into()); }
    let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut mode = 0;
    if unsafe { GetConsoleMode(h, &mut mode) } == 0 { return Err("Не удалось получить режим консоли".into()); }
    if unsafe { SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) } == 0 { return Err("Не удалось отключить отображение ключа".into()); }
    let result = prompt("API-ключ (ввод скрыт): ");
    let restored = unsafe { SetConsoleMode(h, mode) } != 0;
    println!();
    if !restored { return Err("Не удалось восстановить режим ввода консоли".into()); }
    result
}
#[cfg(not(windows))]
fn secret() -> Result<String, String> { Err("Мастер скрытого ввода поддерживается только в Windows".into()) }

fn fetch_json(agent: &ureq::Agent, path: &str, key: &str, limit: u64) -> Result<Value, String> {
    let response = agent.get(&format!("{BASE}{path}"))
        .set("Authorization", &format!("Bearer {key}"))
        .call().map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("OpenRouter вернул HTTP {code}; проверьте ключ, доступ и лимиты"),
            _ => format!("Не удалось связаться с OpenRouter: {e}"),
        })?;
    let mut bytes = Vec::new();
    response.into_reader().take(limit + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit { return Err("Ответ OpenRouter слишком велик".into()); }
    serde_json::from_slice(&bytes).map_err(|e| format!("Ошибка JSON OpenRouter: {e}"))
}

fn is_zero(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str).and_then(|s| s.parse::<f64>().ok()).map(|n| n == 0.0).unwrap_or(false)
}

pub fn run() -> Result<(), String> {
    if !io::stdin().is_terminal() { return Err("Мастер настройки требует интерактивную консоль".into()); }
    println!("\nLOW-CLI-AGENT / НАСТРОЙКА OPENROUTER\n");
    println!("1. Откройте https://openrouter.ai/keys и самостоятельно войдите или зарегистрируйтесь.");
    println!("2. Создайте API-ключ. Пароли от почты и резервные коды агенту не нужны.");
    println!("3. Вставьте ключ в консоль. Он будет показан только точке назначения OpenRouter.");
    let key = secret()?;
    if key.is_empty() || key.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("Ключ пустой или содержит недопустимые пробельные символы".into());
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60)).timeout_write(Duration::from_secs(30)).redirects(0).build();
    println!("Проверяем ключ...");
    let _ = fetch_json(&agent, "/key", &key, 1024 * 1024)?;
    println!("Ключ принят. Получаем каталог моделей...");
    let catalog = fetch_json(&agent, "/models", &key, MAX_CATALOG)?;
    let models = catalog.get("data").and_then(Value::as_array).ok_or("В ответе отсутствует каталог моделей")?;
    let mut found = Vec::new();
    for m in models {
        let id = match m.get("id").and_then(Value::as_str) { Some(id) => id, None => continue };
        if !id.ends_with(":free") || !is_zero(m.pointer("/pricing/prompt")) || !is_zero(m.pointer("/pricing/completion")) { continue; }
        let tools = m.get("supported_parameters").and_then(Value::as_array)
            .map(|p| p.iter().any(|v| v.as_str() == Some("tools"))).unwrap_or(false);
        if !tools { continue; }
        if let Some(endpoints) = m.get("endpoints").and_then(Value::as_array) {
            if !endpoints.iter().any(|v| v.as_str() == Some("/api/v1/chat/completions")) { continue; }
        }
        let context = m.get("context_length").and_then(Value::as_u64).unwrap_or(0);
        found.push((id.to_string(), context));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    if found.is_empty() { return Err("Не найдено бесплатных моделей с заявленной поддержкой tools. Попробуйте позже или настройте модель вручную.".into()); }
    println!("\nБесплатные варианты с поддержкой tools (каталог может измениться):");
    for (i, (id, context)) in found.iter().enumerate() {
        println!("  {:>2}. {}  [контекст: {}]", i + 1, id, context);
    }
    println!("\nОграничения, доступность и цены могут меняться. Возможны лимиты и недоступность.\nСтоимость дополнительных функций проверяйте у OpenRouter; платный резерв автоматически не выбирается.");
    let choice = prompt("Номер модели (Enter — отмена): ")?;
    if choice.is_empty() { return Err("Настройка отменена".into()); }
    let index = choice.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|&i| i < found.len()).ok_or("Некорректный номер модели")?;
    let model = &found[index].0;
    if model.contains('\n') || model.contains('\r') { return Err("Некорректное имя модели".into()); }
    let path: PathBuf = env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("Не найдена папка программы")?.join("config.env");
    println!("\nВНИМАНИЕ: ключ будет записан в открытом виде в {}.", path.display());
    println!("Не размещайте файл в Git и не передавайте его другим. Программы с доступом к файлу смогут прочитать ключ.");
    if path.exists() { println!("Существующий config.env будет полностью заменён."); }
    let answer = prompt("Сохранить настройки? [y/n]: ")?;
    if !matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes") { return Err("Настройка отменена; файл не изменён".into()); }
    let config = format!("LLM_API_URL={BASE}\nLLM_API_KEY={key}\nLLM_MODEL={model}\n");
    fs::write(&path, config).map_err(|e| format!("Не удалось сохранить {}: {e}", path.display()))?;
    println!("Настройки сохранены. Переменные окружения LLM_* и config.env в рабочем каталоге могут иметь приоритет.");
    println!("Запустите low-cli-agent из папки своего проекта.");
    Ok(())
}

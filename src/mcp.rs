//! Минимальный клиент MCP stdio: один локальный сервер за сессию.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub struct Mcp {
    child: Child,
    input: ChildStdin,
    messages: Receiver<Result<Value, String>>,
    next_id: u64,
    pub tools: Vec<Value>,
    names: Vec<String>,
}

impl Mcp {
    pub fn start(root: &Path, cfg: &Value) -> Result<Self, String> {
        let command = cfg.get("command").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("mcp.json: нужен command")?;
        let args = cfg.get("args").and_then(Value::as_array).ok_or("mcp.json: args должен быть массивом")?;
        let args: Vec<&str> = args.iter().map(|v| v.as_str().ok_or("mcp.json: args должен содержать строки")).collect::<Result<_, _>>()?;
        let mut child = Command::new(command).args(args).current_dir(root)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().map_err(|e| format!("Запуск MCP: {e}"))?;
        let input = child.stdin.take().ok_or("Нет stdin MCP")?;
        let stdout = child.stdout.take().ok_or("Нет stdout MCP")?;
        let (tx, messages) = mpsc::sync_channel(32);
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut bytes = Vec::new();
                let result = match (&mut reader).take(1024 * 1024 + 1).read_until(b'\n', &mut bytes) {
                    Ok(0) => break,
                    Ok(_) if bytes.len() > 1024 * 1024 => Err("Ответ MCP превышает 1 МиБ".into()),
                    Ok(_) => serde_json::from_slice(&bytes).map_err(|e| format!("MCP JSON: {e}")),
                    Err(e) => Err(format!("Ошибка чтения MCP: {e}")),
                };
                let failed = result.is_err();
                if tx.send(result).is_err() || failed { break; }
            }
        });
        let mut mcp = Self { child, input, messages, next_id: 1, tools: Vec::new(), names: Vec::new() };
        mcp.call("initialize", json!({"protocolVersion":"2024-11-05", "capabilities":{}, "clientInfo":{"name":"low-cli-agent","version":"0.2.0"}}))?;
        mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor { Some(c) => json!({"cursor": c}), None => json!({}) };
            let result = mcp.call("tools/list", params)?;
            let list = result.get("tools").and_then(Value::as_array).ok_or("MCP: отсутствует tools")?;
            for tool in list {
                if mcp.names.len() >= 128 { return Err("MCP: более 128 инструментов".into()); }
                let name = tool.get("name").and_then(Value::as_str).ok_or("MCP: отсутствует имя инструмента")?;
                let schema = tool.get("inputSchema").cloned().unwrap_or(json!({"type":"object","properties":{}}));
                let description = tool.get("description").and_then(Value::as_str).unwrap_or("MCP инструмент");
                let alias = format!("mcp_tool_{}", mcp.names.len());
                mcp.tools.push(json!({"type":"function","function":{"name":alias,"description":format!("MCP {name}: {description}"),"parameters":schema}}));
                mcp.names.push(name.to_string());
            }
            cursor = result.get("nextCursor").and_then(Value::as_str).map(str::to_owned);
            if cursor.is_none() { return Ok(mcp); }
        }
        Err("MCP: слишком много страниц tools/list".into())
    }
    fn send(&mut self, msg: Value) -> Result<(), String> {
        serde_json::to_writer(&mut self.input, &msg).map_err(|e| e.to_string())?;
        self.input.write_all(b"\n").and_then(|_| self.input.flush()).map_err(|e| format!("Запись MCP: {e}"))
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err(format!("Тайм-аут MCP: {method}")); }
            let msg = self.messages.recv_timeout(remaining).map_err(|e| format!("Ошибка ожидания MCP: {e}"))??;
            if msg.get("method").is_some() && msg.get("id").is_some() {
                self.send(json!({"jsonrpc":"2.0","id":msg["id"],"error":{"code":-32601,"message":"Client method not supported"}}))?;
                continue;
            }
            if msg.get("id").and_then(Value::as_u64) != Some(id) { continue; }
            if let Some(e) = msg.get("error") { return Err(format!("MCP: {e}")); }
            return msg.get("result").cloned().ok_or_else(|| "MCP: отсутствует result".to_string());
        }
    }
    pub fn execute(&mut self, alias: &str, args: &Value) -> Result<String, String> {
        let index = alias.strip_prefix("mcp_tool_").and_then(|s| s.parse::<usize>().ok()).ok_or("Некорректное имя MCP инструмента")?;
        let name = self.names.get(index).ok_or("Неизвестный MCP инструмент")?.clone();
        let result = self.call("tools/call", json!({"name":name,"arguments":args}))?;
        Ok(result.to_string())
    }
}
impl Drop for Mcp {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

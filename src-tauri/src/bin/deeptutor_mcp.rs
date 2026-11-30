use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use url::Url;

const BRIDGE_VERSION: &str = env!("CARGO_PKG_VERSION");
const PROTOCOL_VERSION: &str = "2025-11-25";
const EXPECTED_TOOL_COUNT: usize = 12;

#[derive(Clone, Debug, Deserialize)]
struct Discovery {
    pid: u32,
    port: u16,
    url: String,
    #[serde(alias = "tokenFile")]
    token_file: String,
    #[serde(default, alias = "startedAt")]
    started_at: f64,
    #[serde(default)]
    version: String,
}

#[derive(Serialize)]
struct JsonRpcError<'a> {
    jsonrpc: &'static str,
    id: Value,
    error: JsonRpcErrorBody<'a>,
}

#[derive(Serialize)]
struct JsonRpcErrorBody<'a> {
    code: i64,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

struct Bridge {
    client: Client,
    root: PathBuf,
    discovery: Discovery,
    token: String,
    session_id: Option<String>,
    protocol_version: String,
}

impl Bridge {
    async fn connect(root: PathBuf) -> Result<Self, String> {
        let (discovery, token) = load_discovery(&root)?;
        let client = Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|error| format!("无法初始化阅读 MCP 桥接客户端：{error}"))?;
        Ok(Self {
            client,
            root,
            discovery,
            token,
            session_id: None,
            protocol_version: PROTOCOL_VERSION.into(),
        })
    }

    fn reload(&mut self) -> Result<(), String> {
        let (discovery, token) = load_discovery(&self.root)?;
        self.discovery = discovery;
        self.token = token;
        self.session_id = None;
        self.protocol_version = PROTOCOL_VERSION.into();
        Ok(())
    }

    fn mcp_url(&self) -> &str {
        &self.discovery.url
    }

    fn health_url(&self) -> String {
        let mut url = self.discovery.url.clone();
        if let Some(index) = url.rfind("/mcp") {
            url.truncate(index);
        }
        format!("{url}/health")
    }

    async fn health(&self) -> Result<Value, String> {
        let response = self
            .client
            .get(self.health_url())
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .send()
            .await
            .map_err(|error| format!("无法连接阅读 MCP 服务：{error}"))?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!("阅读 MCP 健康检查失败（HTTP {status}）：{body}"));
        }
        serde_json::from_str(&body).map_err(|error| format!("健康检查响应格式错误：{error}"))
    }

    async fn post_once(
        &mut self,
        payload: &Value,
    ) -> Result<Vec<Value>, (Option<reqwest::StatusCode>, String)> {
        let mut request = self
            .client
            .post(self.mcp_url())
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", &self.protocol_version)
            .json(payload);
        if let Some(session_id) = &self.session_id {
            request = request.header("Mcp-Session-Id", session_id);
        }
        let response = request
            .send()
            .await
            .map_err(|error| (None, format!("无法发送阅读 MCP 请求：{error}")))?;
        if let Some(value) = response
            .headers()
            .get("Mcp-Session-Id")
            .and_then(|value| value.to_str().ok())
        {
            self.session_id = Some(value.to_string());
        }
        if let Some(value) = response
            .headers()
            .get("MCP-Protocol-Version")
            .and_then(|value| value.to_str().ok())
        {
            self.protocol_version = value.to_string();
        }
        let status = response.status();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body = response
            .text()
            .await
            .map_err(|error| (None, format!("无法读取阅读 MCP 响应：{error}")))?;
        if !status.is_success() {
            return Err((Some(status), format!("阅读 MCP 返回 HTTP {status}：{body}")));
        }
        if body.trim().is_empty() {
            return Ok(Vec::new());
        }
        if content_type.contains("text/event-stream") || body.trim_start().starts_with("event:") {
            parse_sse(&body).map_err(|error| (None, error))
        } else if let Ok(value) = serde_json::from_str::<Value>(&body) {
            Ok(vec![value])
        } else {
            body.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .collect::<Vec<_>>()
                .pipe(Ok)
        }
    }

    async fn post(&mut self, payload: &Value) -> Result<Vec<Value>, String> {
        match self.post_once(payload).await {
            Ok(responses) => Ok(responses),
            Err((Some(status), message)) if status == reqwest::StatusCode::UNAUTHORIZED => {
                self.write_log("令牌失效，重新读取发现文件和令牌");
                self.reload().map_err(|error| {
                    format!("{message}；重新读取阅读 MCP 发现文件失败：{error}")
                })?;
                self.post_once(payload).await.map_err(|(_, error)| error)
            }
            Err((None, message)) => {
                let refresh = self.reload();
                Err(match refresh {
                    Ok(()) => {
                        self.write_log("连接失败，已重新读取发现文件");
                        format!("{message}；已重新读取阅读 MCP 发现文件，请重试")
                    }
                    Err(error) => format!("{message}；重新读取阅读 MCP 发现文件失败：{error}"),
                })
            }
            Err((Some(_), message)) => Err(message),
        }
    }

    fn write_log(&self, message: &str) {
        let path = self.root.join("logs/mcp-bridge.log");
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(
                file,
                "{} pid={} port={} {}",
                chrono::Local::now().to_rfc3339(),
                self.discovery.pid,
                self.discovery.port,
                message
            );
        }
    }
}

fn load_discovery(root: &Path) -> Result<(Discovery, String), String> {
    let discovery_path = root.join("data/runtime/reading-mcp.json");
    let raw = fs::read_to_string(&discovery_path).map_err(|error| {
        format!(
            "找不到 DeepTutor 阅读 MCP 发现文件 {}：{error}。请先启动 DeepTutor 并打开沉浸式阅读。",
            discovery_path.display()
        )
    })?;
    let discovery: Discovery = serde_json::from_str(&raw)
        .map_err(|error| format!("阅读 MCP 发现文件格式错误：{error}"))?;
    let url =
        Url::parse(&discovery.url).map_err(|error| format!("阅读 MCP 发现地址无效：{error}"))?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port() != Some(discovery.port)
        || url.path() != "/mcp"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("阅读 MCP 发现地址必须是本机 http://127.0.0.1:<端口>/mcp。".into());
    }
    if discovery.pid == 0 || discovery.port == 0 {
        return Err("阅读 MCP 发现文件缺少有效的进程或端口信息。".into());
    }
    let relative = Path::new(&discovery.token_file);
    if relative.as_os_str().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("阅读 MCP 令牌路径必须位于 DeepTutor 安装目录内。".into());
    }
    let token_path = root.join(relative);
    let token = fs::read_to_string(&token_path)
        .map_err(|error| format!("无法读取阅读 MCP 令牌：{error}"))?
        .trim()
        .to_string();
    if token.len() < 32 {
        return Err("阅读 MCP 令牌无效。".into());
    }
    Ok((discovery, token))
}

trait Pipe: Sized {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}

impl<T> Pipe for T {}

fn parse_sse(body: &str) -> Result<Vec<Value>, String> {
    let normalized = body.replace("\r\n", "\n");
    let mut messages = Vec::new();
    for block in normalized.split("\n\n") {
        let mut data = Vec::new();
        for line in block.lines() {
            let Some(value) = line.strip_prefix("data:") else {
                continue;
            };
            data.push(value.trim_start());
        }
        if data.is_empty() {
            continue;
        }
        let text = data.join("\n");
        if text.trim().is_empty() || text.trim() == "[DONE]" {
            continue;
        }
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("阅读 MCP SSE 响应不是 JSON-RPC：{error}"))?;
        messages.push(value);
    }
    Ok(messages)
}

fn find_root() -> Result<PathBuf, String> {
    if let Ok(value) = std::env::var("DEEPTUTOR_PORTABLE_ROOT") {
        let path = PathBuf::from(value);
        if path.is_dir() {
            return Ok(path);
        }
    }
    let executable = std::env::current_exe()
        .map_err(|error| format!("无法定位 DeepTutorMCP 可执行文件：{error}"))?;
    let mut candidates = Vec::new();
    if let Some(parent) = executable.parent() {
        candidates.push(parent.to_path_buf());
    }
    if let Ok(current) = std::env::current_dir() {
        candidates.push(current);
    }
    candidates
        .into_iter()
        .find(|path| path.join("data/runtime/reading-mcp.json").is_file())
        .ok_or_else(|| {
            "找不到 DeepTutor 便携目录。请将 DeepTutorMCP.exe 放在 DeepTutor 安装目录，或设置 DEEPTUTOR_PORTABLE_ROOT。"
                .into()
        })
}

fn error_for(id: Value, code: i64, message: &str) -> Value {
    serde_json::to_value(JsonRpcError {
        jsonrpc: "2.0",
        id,
        error: JsonRpcErrorBody {
            code,
            message,
            data: Some(json!({"error": "deep_tutor_unavailable"})),
        },
    })
    .unwrap_or_else(
        |_| json!({"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"桥接序列化失败"}}),
    )
}

async fn check(root: PathBuf) -> Result<(), String> {
    let mut bridge = Bridge::connect(root).await?;
    let health = bridge.health().await?;
    bridge.write_log("健康检查通过");
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": "check-init",
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "DeepTutorMCP --check", "version": BRIDGE_VERSION}
        }
    });
    let initialized = bridge.post(&initialize).await?;
    if initialized.is_empty() {
        return Err("初始化没有返回任何 JSON-RPC 响应。".into());
    }
    let notification = json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}});
    let _ = bridge.post(&notification).await?;
    let tools = json!({
        "jsonrpc": "2.0",
        "id": "check-tools",
        "method": "tools/list",
        "params": {}
    });
    let responses = bridge.post(&tools).await?;
    let count = responses
        .iter()
        .find_map(|value| value.pointer("/result/tools").and_then(Value::as_array))
        .map(Vec::len)
        .ok_or_else(|| "tools/list 没有返回工具列表。".to_string())?;
    if count != EXPECTED_TOOL_COUNT {
        return Err(format!(
            "tools/list 返回 {count} 个工具，预期 {EXPECTED_TOOL_COUNT} 个。"
        ));
    }
    let context_request = json!({
        "jsonrpc": "2.0",
        "id": "check-context",
        "method": "tools/call",
        "params": {
            "name": "deeptutor_reading_get_context",
            "arguments": {}
        }
    });
    let context_responses = bridge.post(&context_request).await?;
    let context_value = context_responses
        .iter()
        .find_map(|value| value.get("result"))
        .cloned()
        .unwrap_or(Value::Null);
    let context_active = context_value.get("isError").and_then(Value::as_bool) != Some(true);
    let context_code = context_value
        .pointer("/structuredContent/error/code")
        .and_then(Value::as_str)
        .map(str::to_string);
    println!(
        "{}",
        serde_json::to_string(&json!({
            "ok": true,
            "service": "deeptutor-reading-mcp",
            "health": health,
            "tool_count": count,
            "context_active": context_active,
            "context_error": context_code,
            "root": bridge.root,
            "url": bridge.discovery.url,
            "server_started_at": bridge.discovery.started_at,
            "server_version": bridge.discovery.version,
            "version": BRIDGE_VERSION
        }))
        .unwrap_or_else(|_| "{\"ok\":true}".into())
    );
    Ok(())
}

async fn stdio_loop(root: PathBuf) -> Result<(), String> {
    let mut bridge = Bridge::connect(root).await?;
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|error| format!("读取 stdin 失败：{error}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                let response = error_for(Value::Null, -32700, &format!("无效 JSON：{error}"));
                writeln!(stdout, "{}", response).map_err(|error| error.to_string())?;
                stdout.flush().map_err(|error| error.to_string())?;
                continue;
            }
        };
        let id = request.get("id").cloned();
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        if let Some(params) = request.get("params") {
            if method == "initialize" {
                if let Some(version) = params.get("protocolVersion").and_then(Value::as_str) {
                    bridge.protocol_version = version.to_string();
                }
            }
        }
        match bridge.post(&request).await {
            Ok(responses) => {
                for response in responses {
                    writeln!(stdout, "{}", response).map_err(|error| error.to_string())?;
                }
                stdout.flush().map_err(|error| error.to_string())?;
            }
            Err(error) => {
                bridge.write_log(&format!("method={method} error={error}"));
                if let Some(id) = id {
                    let response =
                        error_for(id, -32001, &format!("deep_tutor_unavailable: {error}"));
                    writeln!(stdout, "{}", response).map_err(|error| error.to_string())?;
                    stdout.flush().map_err(|error| error.to_string())?;
                }
            }
        }
    }
    Ok(())
}

fn usage() -> ! {
    eprintln!("用法：DeepTutorMCP.exe --stdio | --check");
    std::process::exit(2);
}

#[tokio::main]
async fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let root = match find_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let result = match args.as_slice() {
        [flag] if flag == "--stdio" => stdio_loop(root).await,
        [flag] if flag == "--check" => check(root).await,
        [] => {
            usage();
        }
        _ => {
            usage();
        }
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

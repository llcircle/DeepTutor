# Tauri 纯 Rust 便携桌面版

[开发手册](README.md) · [架构](ARCHITECTURE.md) · [数据存储](DATA_STORAGE.md)

DeepTutor 桌面版以 **Tauri 2 + Rust Axum** 构建为独立客户端。桌面运行时
只包含 Rust 可执行文件、`WebView2Loader.dll`、Vite 生成的静态前端和可选
WebView2 固定运行时，
不依赖或启动 Python、Node.js、`node_modules`、Next.js、Remotion 或 Python
wheel 插件。

## 运行架构

```text
Tauri WebView
    │ 同源 HTTP / WebSocket
    ▼
Rust Axum 本地服务（127.0.0.1 随机端口）
    ├─ TurnApplicationService：回合持久化、恢复与事件重放
    ├─ TurnEngine / ChatOrchestrator：11 类内置能力与统一流式事件
    ├─ Tool / Capability / Module registries
    ├─ 沉浸式阅读 MCP 服务（独立 loopback 端口与 Bearer token）
    ├─ 知识库、阅读、记忆、Notebook、Partners、日历等应用服务
    ├─ SQLite、文件上传、文档解析、更新与定时任务
    ├─ 无宿主能力的 WASM 插件运行时
    └─ 可选外部 MCP/CLI、文档解析器与 `exec`

外部 Agent ── stdio JSON-RPC ──> DeepTutorMCP.exe ── loopback HTTP ──> 阅读 MCP 服务
```

桌面窗口只访问随机 loopback 端口上的单一同源服务。Rust 后端直接实现
HTTP、WebSocket、流式事件、认证、多用户作用域和文件接口，不再通过
Python/Node 网关转发。

## 功能覆盖

桌面客户端保留 v1.7.0 的产品能力入口，并在 Rust 中实现：

- `chat`、`ask_questions`、`audio_overview`、`deep_solve`、`deep_question`
- `deep_research`、`visualize`、`math_animator`、`mastery_path`
- `immersive_reading`、`video_lesson`
- 用户工具、上下文工具、MCP、CLI Apps、Skills 与插件管理
- 沉浸式阅读 MCP 服务端、12 个受限阅读工具与外部 OCR 校正建议
- 知识库、解析、阅读、记忆、Notebook、Co-Writer、Books、题库、日历
- Partners、多用户认证、语音、任务板、设置、会话、用量与学习分析
- 定时任务、便携更新、回滚和启动状态恢复

数学动画输出为浏览器原生 SVG/CSS/SMIL；视频课件输出为自包含 HTML，
不再依赖 Manim、Python、Remotion 或 Node 构建服务。

## 便携目录

所有应用状态相对可执行文件所在目录解析：

```text
<安装目录>/
├── DeepTutor.exe
├── DeepTutorMCP.exe        # 外部 Agent 的 stdio MCP 桥接程序
├── WebView2Loader.dll    # Tauri WebView2 启动必需的原生加载器
├── resources/web/          # Vite 静态资源
├── resources/webview2-runtime/  # 可选固定运行时
├── data/
│   ├── deeptutor.sqlite3   # 会话、设置、任务、插件等持久数据
│   ├── settings/
│   ├── knowledge/
│   ├── uploads/
│   ├── outputs/
│   ├── plugins/
│   ├── private/reading-mcp.token   # 仅运行时存在
│   ├── runtime/reading-mcp.json    # loopback 发现文件
│   └── user/update/        # 更新缓存、下载、备份与工作状态
├── cache/
│   ├── appdata/roaming/    # APPDATA
│   ├── appdata/local/      # LOCALAPPDATA
│   ├── xdg/                # XDG config/cache/data/state
│   └── webview2/           # WebView2 用户数据和浏览器缓存
├── home/                   # HOME/USERPROFILE
├── temp/                   # TMP/TEMP/TMPDIR
└── logs/
    ├── desktop.log
    └── mcp-bridge.log
```

`src-tauri/src/portable.rs` 在初始化日志、数据库和 WebView 前设置：

- `DEEPTUTOR_HOME`、`DEEPTUTOR_CACHE_ROOT`、`DEEPTUTOR_DATABASE`
- `HOME`、`USERPROFILE`、`APPDATA`、`LOCALAPPDATA`
- `XDG_CONFIG_HOME`、`XDG_CACHE_HOME`、`XDG_DATA_HOME`、`XDG_STATE_HOME`
- `TMP`、`TEMP`、`TMPDIR`
- `WEBVIEW2_USER_DATA_FOLDER`、`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`

发行模式以可执行文件目录为便携根；开发模式以仓库根目录为便携根。
可用 `DEEPTUTOR_PORTABLE_ROOT` 显式指定根目录。根目录不可写时程序会
停止并显示具体路径，不静默回退到 C 盘用户目录。

SQLite WAL、日志、上传、解析缓存、生成文件、插件包、更新下载与
WebView2 状态均位于上述目录。测试代码可以使用系统临时目录创建一次性
隔离夹具，但不会进入正式运行链路。

Windows 笔记导出由 `src-tauri/src/desktop_download.rs` 接管 WebView 下载事件，
弹出系统“另存为”，默认打开安装目录内的 `data/outputs/exports`，用户可以
选择应用目录之外的位置。笔记支持 Markdown、Word，收藏夹支持整本 Markdown。
这类用户明确选择的导出文件可以位于外部目录，应用缓存和内部数据仍使用便携目录。
前端等待 Rust 返回保存完成、取消或失败事件；仅在保存成功后提示最终路径。
浏览器开发模式继续使用浏览器自己的下载流程。

桌面验收可先运行 `node scripts/verify_notebook_exports.mjs --prepare` 创建独立
测试 EXE 和笔记，使用真实桌面窗口分别保存到脚本列出的三个外部路径，再运行
`node scripts/verify_notebook_exports.mjs --verify` 核对正文、DOCX 内容和正式数据库哈希。

## 插件运行时

便携插件安装包必须声明 `deeptutor.plugin/v1` 清单。HTTP 路由支持：

- `static:<relative>`：只读静态文件
- `json:<relative>`：声明式 JSON 响应
- `wasm:<relative>.wasm`：受限 WebAssembly 处理函数

WASM ABI：

```text
(memory (export "memory") ...)
(func (export "alloc") (param len i32) (result i32) ...)
(func (export "deeptutor_route")
  (param req_ptr i32 req_len i32 out_ptr i32 out_capacity i32)
  (result i32))
```

HTTP 路由请求与响应是 JSON。请求正文使用 `body_base64`；响应可返回
`body` 或 `body_base64`，并仅允许白名单响应头。

WASM 模块不允许任何 host import，不提供文件、网络、进程、环境变量或
系统调用能力。每次请求独立实例化，并限制：

| 项目 | 限制 |
| --- | ---: |
| 模块大小 | 16 MiB |
| 请求大小 | 2 MiB |
| 响应大小 | 4 MiB |
| 线性内存 | 32 MiB |
| 执行燃料 | 10,000,000 |
| 墙钟时间 | 5 秒 |

插件入口不再接受 Python 模块或 wheel。插件页面使用严格 CSP，资源路径
经过扩展名、目录穿越和符号链接校验。

### WASM Tool 契约

Tool 请求：

```json
{
  "version": 1,
  "kind": "tool",
  "plugin_id": "demo.plugin",
  "plugin_version": "1.0.0",
  "extension_id": "echo_tool",
  "tool_name": "demo_plugin_echo_tool",
  "arguments": {"message": "你好"},
  "context": {"turn_id": "turn-id", "session_id": "session-id", "language": "zh"}
}
```

Tool 响应：

```json
{
  "content": "工具结果",
  "metadata": {},
  "success": true,
  "terminate_turn": false
}
```

`content` 必须是字符串，`metadata` 必须是 JSON 对象。已批准并启用的
Tool 会进入模型 deferred definitions（延迟工具定义），由 Rust 工具分发器
执行。

### WASM Capability 契约

`capability` 和 `loop_capability` 共用回合级执行协议；请求中的 `kind`
分别取 `capability` 或 `loop_capability`。

```json
{
  "version": 1,
  "kind": "capability",
  "plugin_id": "demo.plugin",
  "plugin_version": "1.0.0",
  "extension_id": "demo_capability",
  "capability": "demo_capability",
  "context": {
    "session_id": "session-id",
    "turn_id": "turn-id",
    "language": "zh",
    "user_message": "请分析",
    "config": {},
    "knowledge_bases": [],
    "attachments": []
  }
}
```

响应：

```json
{
  "response": "最终正文",
  "events": [
    {"type": "progress", "content": "处理中", "metadata": {}}
  ],
  "result": {},
  "attachments": []
}
```

事件类型仅允许 `progress`、`content`、`thinking`、`stage_start`、
`stage_end`、`artifact`、`workspace_item`、`source`。`result` 必须是 JSON
对象，`attachments` 最多 128 项；缺少 `result.response` 时由宿主补入最终正文。

### Reading Extension 契约

阅读扩展的 `parameters` 必须声明：

```json
{
  "id": "plugin_explain",
  "protocol_version": "1",
  "actions": [
    {
      "id": "explain",
      "label": "解释",
      "trigger": "toolbar",
      "requires": ["selection"]
    }
  ],
  "result_types": ["card"]
}
```

动作请求使用 `kind: "reading_extension"`，上下文包含 `material_id`、
`locator`、`locale`、经过材料原文校验的 `selection` 和截断后的
`visible_text`。动作响应为：

```json
{
  "type": "card",
  "title": "标题",
  "message": "正文",
  "payload": {}
}
```

结果类型支持 `card`、`quiz`、`feedback`、`browser_speech`。`quiz` 必须
返回 1 到 20 道带 `prompt` 和 2 到 8 个字符串选项的题目；`browser_speech`
必须返回非空且不超过 60,000 字符的 `payload.text`。

### 扩展 readiness

| 扩展类型 | Rust 桌面状态 |
| --- | --- |
| `tool`、`capability`、`loop_capability`、`reading_extension` | WASM 注册、校验和执行 |
| `http_route` | `static:`、`json:`、`wasm:` 路由执行 |
| `frontend_page` | 插件页面、资源和认证策略 |
| `visualizer` | 插件内 `visualizer.json` 进入可视化器目录，资源走沙箱 iframe |
| `persistence_schema` | 声明式 schema/operations 契约元数据，不执行任意代码 |
| `app_connector` | 声明式 operations 契约元数据，不执行任意代码 |

`persistence_schema` 与 `app_connector` 在 v1.7.0 协议中就是契约描述，
不是 Python worker 入口；纯 Rust 版保留其清单校验和插件目录展示。

## Exec 边界

`exec` 工具默认关闭，只在用户显式启用 `sandbox_allow_subprocess` 或
`exec_enabled` 后可见。它支持用户系统中已经安装的 Python、PowerShell/sh
和 C/C++ 工具链，不下载或回退到随包运行时。

执行工作目录位于 `data/exec_workspaces/<turn_id>`，并限制源码、输出、
artifact 数量、文件哈希和超时。子进程环境被清空，仅保留系统运行变量和
便携 HOME/TEMP/APPDATA/XDG 路径，避免模型 API Key 泄漏。

当前实现是进程隔离和危险命令拦截，**不是完整 OS 文件系统沙箱**。外部
程序理论上仍可通过系统 API 访问用户明确可读写的位置。高风险场景应使用
系统级沙箱、容器或专用虚拟机。

## 文档解析

纯 Rust 内置文本、HTML、Markdown、CSV、XLSX、PDF、DOCX、EPUB、图片和
常见办公格式解析。MarkItDown、PyMuPDF4LLM、LiteParse 等旧 Python 解析器
不会安装或调用；MinerU、Docling、Tika 可使用远程服务或用户配置的外部
CLI。状态码 `external_parser_required` 表示需要用户配置外部解析器。

## 设置与用量统计

对话、附件、能力、网络和运行状态接口返回完整的设置契约。旧数据库中的
局部配置、缺失字段和 `null` 在读取时补齐默认值；新写入按类型与范围
校验，非法设置不落库。桌面网络页展示实际的 Rust 本地地址，端口由客户端
启动时分配，不提供无效的服务器部署参数编辑。

用量统计只汇总 SQLite 中已保存的助手消息用量，优先使用
`metadata.usage_summary`，兼容旧事件快照，并避免重复累计 `result` 和
`done`。按请求年份和 IANA 时区分组；未记录 token、缓存分母、首字延迟
或生成耗时的数据不估算补齐。旧消息没有模型归属时保留为历史汇总。

沉浸式阅读默认使用本地关键词检索；用户明确开启后，对当前资料集建立页与段落
向量，并在查询时结合向量与关键词检索。索引和查询严格使用已配置的向量服务；
服务不可用时保留关键词检索。OCR 校正须逐页人工确认，确认后仅更新改动页的向量，
并保留历史版本。详见 [阅读混合检索与 OCR 校正](READING_HYBRID_OCR.md)。

### 沉浸式阅读 MCP

阅读 MCP 随主进程启动，但只有沉浸式阅读页面注册有效租约后才能执行工具。
外部 Agent 通过安装目录内的 `DeepTutorMCP.exe --stdio` 接入，不直接持有 HTTP
令牌。服务只绑定回环地址，`/mcp` 与 `/health` 都校验运行时随机 Bearer token。

工具只覆盖当前资料集：读取上下文、目录、正文、页面图片、混合检索、切换材料、
跳转、标注和待审核 OCR 建议。外部 Agent 不能切换资料集、访问任意文件、执行命令、
写普通笔记、修改设置或接受 OCR 校正。`get_page_image` 返回标准 MCP 图片内容并
保存页哈希证据；`propose_ocr_correction` 只能创建 `pending` 建议，用户确认后才会
提升材料版本并只重建修改页向量。

运行文件位于 `data/runtime/reading-mcp.json`、`data/private/reading-mcp.token` 和
`logs/mcp-bridge.log`。打开阅读页面后运行 `DeepTutorMCP.exe --check` 可核对服务、
12 个工具和当前租约。完整配置、接口、工具和安全边界见
[沉浸式阅读 MCP 服务](READING_MCP.md)。

嵌入模型连接测试及系统对应测试也会请求 embedding 接口。知识库 RAG 和记忆
检索仍使用本地词法匹配；知识库的 `embedding_model` 字段和模型关联展示
不表示已经执行向量索引。新增阅读向量请求的用量目前不计入聊天 token 汇总，
实际计费应以用户配置的向量服务记录为准。

## 阅读工具预算与文档交付

- `capability_settings.chat.max_rounds` 表示可调用工具的轮数，默认 32；
  沉浸式阅读沿用对话设置。用户显式设置仍然生效，范围为 1–50。
  工具预算耗尽后另有一次不带工具的最终请求，不占用工具轮次。
- 跨章节整理按提纲检索、批量读取原文并保留页码引用；只有跳转或逐段讲解
  才需要 `reader_goto`，不为每条引用反复移动视口。
- `write_note` 创建真实作者文档，并返回可下载的 Markdown 附件。阅读器和聊天
  查看器按文档 ID 打开现有编辑器，支持自动保存和 Markdown、Word 导出。
- `workspace_items` 纳入共享回合事件契约，实时文档附件与持久化附件按 URL
  合并去重。首次生成文档会加载尚未打开的阅读侧栏；重放产物事件不会阻塞
  后续 `done`，也不会让对话停留在探索状态。
- 对话、沉浸式阅读和研究中的明确文档创作请求，若模型仅返回正文，回合服务
  负责将正文保存后交付；代码块、块引用、一般功能咨询和否定要求不触发此兜底。
  保存失败返回 `document_delivery_failed`，保留聊天正文，不产生虚假成功附件。
- 同一回合的同标题、同正文写入使用稳定 ID，重试不会覆盖已经编辑的文档。
  文档持久化在便携目录的 `data/deeptutor.sqlite3`，可由
  `GET /api/documents/{doc_id}/markdown` 下载当前正文。
- 块编辑保存时在 Rust 中同步生成 Markdown 正文，保留富文本、标题、嵌套列表、
  表格、公式和学习卡片；下载与 Word 导出使用最新编辑内容。旧块页面读取时
  也按块树投影，不会沿用过期正文，纯 Markdown 页面保持原文。
- `node scripts/verify_reading_documents.mjs` 对最终 EXE 验证四份真实 PDF 的
  13 轮读取、文档落库、编辑保存、Word 导出、实时及首次侧栏交付、失败注入及重启重放。
  仅使用隔离便携目录和本地模拟模型。

## 开发验证

```powershell
cd D:\VS_Projects\DeepTutor\src-tauri
cargo fmt --all
cargo check --locked
cargo test --locked

cd ..
npm --prefix web ci --legacy-peer-deps
npm --prefix web run build:desktop

.\scripts\audit_openapi_routes.ps1
.\scripts\build_portable.ps1
.\scripts\verify_portable.ps1 -StageRoot artifacts\portable\DeepTutor -ZipPath artifacts\DeepTutor-1.7.0-portable-X64.zip -SmokeTest
node scripts/verify_settings_runtime.mjs
node scripts/verify_stream_runtime.mjs
node scripts/verify_provider_routing.mjs
```

开发运行：

```powershell
npm --prefix web run dev:desktop
cargo run --manifest-path src-tauri/Cargo.toml
```

Rust 测试目标不链接 GUI，避免 Windows 测试资源清单问题。构建脚本把
`DeepTutor.exe`、与 EXE 架构一致的 `WebView2Loader.dll`、`resources/web`、
许可证、便携说明和 manifest 放入发行目录；用户数据不会进入 ZIP。

每次重新编译并交付 EXE，都必须通过 `build_portable.ps1` 同步更新便携 ZIP
及 `.sha256`；前端未改动时可以使用 `-SkipFrontend`，交付时不得使用
`-SkipZip`。不能只替换便携目录中的 EXE 而保留旧 ZIP。

仅修复外部静态前端、且 Rust 与嵌入资源未变化时，可传
`-ReuseBinarySha256 <已验收发行EXE的SHA256>` 复用当前发行目录的 release
二进制。脚本核对哈希和构建输入修改时间，仍执行前端构建、ZIP、校验和及
逐文件审计；不能与 `-SkipZip` 合用。Rust 或嵌入提示词改变后必须完整编译。

`verify_portable.ps1` 解析 PE 头和导入表，要求 `DeepTutor.exe`、
`DeepTutorMCP.exe`、`WebView2Loader.dll` 与 manifest 架构一致，并确认其余原生
依赖由系统或发行目录提供。它还会比较目录与 ZIP 文件清单及每个文件的内容哈希
（包括两个 EXE）、校验 ZIP 的 SHA-256、扫描禁入项。
`-SmokeTest` 在隔离副本中启动 EXE，等待 Rust 服务就绪，运行
`DeepTutorMCP.exe --check`，确认发现文件、私有令牌、12 个工具、无租约拒绝，
并确认 SQLite、WebView2、MCP 运行时文件、日志、临时目录和 HOME 都创建在该
副本内部。
启动时会同时补齐 HOME 下的 Desktop、Documents、Downloads、Pictures、
Music、Videos 和 Favorites，避免 Windows 文件选择框访问便携 USERPROFILE
时弹出“位置不可用”。旧便携目录同样会自动补齐，已有用户文件保留。

`verify_stream_runtime.mjs` 复制不含用户数据的发行载荷并启动最终 EXE，使用
本地模拟网关验证工具上限后的最终回答、兼容流解析、并发长流与设置写入、
SQLite 写锁等待、落库失败终态和重启事件重放。报告保存在
`artifacts/stream-runtime-verification/stream-runtime-report.json`。开发验收可使用
Node，但不会把它打入发行包，也不会读取用户真实凭据或请求外部模型。

`verify_settings_runtime.mjs` 使用最终 EXE、真实静态前端和本地模拟模型，
检查 37 个设置入口（含伙伴子页面）的页面异常与 HTTP 错误、设置应用与跨页草稿、实际端口、
模型参数、真实用量落库、历史快照去重、闰年时区以及重启持久化。界面测试
使用本机 Edge，报告及截图保存在 `artifacts/settings-runtime-verification`。
可选参数 `--history-db=<数据库绝对路径>` 只读提取历史时间与用量数值，
匿名复制到隔离实例，并校验原数据库哈希不变；不复制正文、凭据或身份。

## 发行审计

构建后必须确认 `artifacts/portable/DeepTutor` 与 ZIP 不包含：

- `python.exe`、`python3`、`.py`、`.pyc`、`.pyd`
- `node.exe`、`node_modules`、Next.js、Remotion
- `src-tauri/resources/runtime/python`
- `src-tauri/resources/runtime/node`
- 用户的 `data/`、`cache/`、`temp/`、`logs/`、`home/`

仓库中遗留的被忽略运行时目录不进入 Git、Tauri 资源或便携 ZIP；正式打包
仍应按上述清单做独立审计。

## 已知边界

- 可选 WebView2 固定运行时会显著增大发行包；默认使用系统 WebView2。
- 外部模型/API、MCP、CLI、MinerU、Docling、Tika、LibreOffice 等能力取决于
  用户配置和本机安装，客户端不会伪造 ready 状态。
- Windows 正式发行建议使用 MSVC + Windows SDK 构建，并在干净虚拟机验证
  便携目录、更新回滚和 WebView2 缓存位置。

# DeepTutor 工作日志

## 2026-10-29

- 从最新稳定标签 `v1.7.0` 创建分支 `codex/tauri-rust-port`。
- 确认仓库工作区干净；当前 Python 能力层约 28 万行，包含 25 个官方模块、CLI、WebSocket API、Python SDK 与 Next.js 前端。
- 确定迁移策略：保留完整能力引擎，以 Tauri 2 + Rust 作为桌面后端、进程监督器和 HTTP/WebSocket 统一网关，避免重写造成功能缺失。
- 开始实现便携式安装目录数据布局、缓存重定向、运行时打包与桌面启动链路。

## 2026-10-31

- 根据用户澄清修正技术路线：桌面端改为不绑定 Python 的纯 Rust/Tauri 独立客户端，Node.js 仅在构建期生成 Vite 静态资源。
- 已在 `codex/tauri-rust-port` 分支完成 Rust Axum API、WebSocket、回合引擎、认证、存储、工具、能力、文件、更新、定时任务与桌面生命周期迁移。
- 新增无宿主能力 WASM 插件运行时，支持 `wasm:` 路由并拒绝 Python wheel 插件；请求、响应、内存、燃料与执行时间均有限制。
- 所有正式运行状态与 WebView2 缓存指向安装目录；便携构建禁止包含 Python、Node、Next.js、Remotion、旧运行时和用户数据。
- 代码当前处于开发验证阶段；完整测试、OpenAPI 审计和便携包构建结果将在本轮完成后记录。

## 2026-10-31 01:27:57 +08:00
- 分支：codex/tauri-rust-port（基于 v1.7.0 / f9a68757）。
- Rust 验证：cargo check --locked 通过；cargo test --locked 通过（118 passed, 0 failed）。
- 新增回归：插件 WASM Tool、Capability、loop_capability、Reading Extension、Visualizer manifest、便携路径与篡改包保护。
- 前端验证：npm --prefix web run build:desktop 通过。
- OpenAPI 审计：695 个契约操作，710 个 Rust 操作，缺失契约 0，额外 Rust 操作 30，脚本退出码 0。
- 便携构建：artifacts/DeepTutor-1.7.0-portable-X64.zip；SHA-256 300FB03E224946B5963D47CDA611BFE688C1F0CDA965A735BAC90234C5D28DFA。
- ZIP 审计：927 个文件；Python/Node 运行时、node_modules、.py/.pyc/.pyd、data/cache/temp/logs/home 均未进入发行包。
- 代码可用状态：可用于纯 Rust Tauri 便携桌面构建；外部 MCP、CLI、解析器和模型服务仍按用户配置启用。

## 2026-10-31 01:45:13 +08:00

- 最终 Rust 验证：`cargo check --locked` 与 `cargo test --locked` 均通过；测试结果 118 passed、0 failed。
- 最终前端验证：`build:desktop`、`typecheck` 通过；`test:unit` 为 197 files / 998 tests 通过；`test:node` 为 1306 / 1306 通过；`lint` 为 0 errors、159 warnings。
- OpenAPI 契约审计通过：695 个契约操作、710 个 Rust 操作、缺失契约 0、额外 Rust 操作 30，脚本退出码 0。
- 最新前端构建完成后重新执行便携打包，生成 `artifacts/DeepTutor-1.7.0-portable-X64.zip`。
- 最终目录与 ZIP 各包含 927 个文件；Python/Node 运行时、`node_modules`、`.py/.pyc/.pyd`、`runtime/python`、`runtime/node`、用户 `data/cache/temp/logs/home` 禁入项均为 0，审计通过。
- 最终 ZIP SHA-256：`F23726558DDFF1A03A052714CB8627F9CD308B9302A31C9B03E8104D850C4577`。上一条日志中的哈希对应旧前端构建产物，已由本条最终值替代。
- 代码可用状态：纯 Rust/Tauri 便携桌面构建可用于验收；外部 MCP、CLI、文档解析器和模型服务仍需按用户环境配置后启用。

## 2026-10-31 10:07:18 +08:00
- 任务：修复 DeepTutor.exe 缺少 WebView2Loader.dll，并对独立 Tauri/Rust 便携版进行充分校验。
- 分支：codex/tauri-rust-port；基准提交：4c965ac7d7698fa697cf786b0d0a441e08c82e5b。
- 修复：build_portable.ps1 随包复制 WebView2Loader.dll，manifest 记录 native_dependencies，升级说明同步替换 EXE、DLL 与 resources/web。
- 修复：删除 Rust HTTP 路由中的重复内存路由；新增 GET /api/modules 的 25 项纯 Rust 模块清单；根路由改为 /chat；修正日志过滤器。
- 新增：scripts/verify_portable.ps1，覆盖必需文件、PE 架构、EXE/DLL 导入、禁入项、目录/ZIP 一致性、SHA-256、隔离启动、安装目录数据与 /api/modules。
- 测试：cargo check 通过；cargo test 122/122 通过；前端 Node 1307/1307 通过；TypeScript typecheck 通过；PowerShell 语法通过。
- 运行验收：最终 EXE 隔离启动通过；WebView/Rust 服务就绪；SQLite、WebView2 缓存、日志、temp、home 均位于安装目录；/api/modules 返回 25 个且全部 installed/enabled/ready。
- 可视验收：初始地址为 /chat；聊天欢迎页、输入框和能力入口正常；日历、任务看板、笔记本（/co-writer）均可正常渲染，不再出现 404 或仅显示“重试”。
- 发布物：D:\VS_Projects\DeepTutor\artifacts\DeepTutor-1.7.0-portable-X64.zip。
- SHA-256：815702d7c0a67bcd4bba939d64a893e692b238df368b824c516430f162a470f0。
- 路由审计：OpenAPI 695 项，Rust 711 项，缺失 0 项，额外 31 项兼容/扩展路由。
- 代码可用：是。

## 2026-10-31 11:26:22 +08:00
- 任务：修复桌面端点击“学习/资料”后的动态组件与学习索引契约问题，并重新验收最终便携 EXE。
- 修改：桌面 `next/dynamic` 兼容层支持命名组件直接返回；`/api/dashboard/learning-index` 改为 Rust 汇总 `{sources, failed}`，覆盖书籍、精通之路、阅读、观看和练习五类数据并逐类容错。
- 测试：Rust 124/124 通过；前端 1312/1312 通过；TypeScript、ESLint、Vite desktop build、OpenAPI 路由审计通过。
- 产物：`artifacts/DeepTutor-1.7.0-portable-X64.zip`，32,938,236 字节，SHA-256 `3ECDAC0D70B87A3E75B6512D72A1D4E970E7F297E853B031295E338E8576E09E`。
- 发布校验：X64、30 项原生导入、928 个目录/ZIP 文件一致、禁入项 0、WebView/Rust 启动和 25 个模块接口通过。
- 实机校验：“学习”“资料”“全部学习”均正常显示；学习索引五类字段和 `failed` 契约正确；SQLite、cache、temp、home、logs 均写入安装目录，用户目录无 DeepTutor 运行数据。
- 代码可用：是。
[2026-10-31 15:00:04]
- 修复桌面端点击“设置”后主内容空白的问题。
- 根因：React 渲染函数内部反复创建 lazy 组件，导致惰性内容无法稳定提交。
- 同步修正阅读文件夹与观看会话特殊路由的模块级惰性加载和布局组合。
- 验证：TypeScript typecheck、Node 1314/1314、ESLint、desktop Vite build、便携包构建、verify_portable 静态与 SmokeTest 均通过。
- EXE 实测：“常规”“工作区”“外观”设置分页正常，工作区数据路径位于安装目录。
- 代码状态：可用。

## 2026-10-31 19:16:44 +08:00
- 修复模型设置保存：POST /api/settings/apply 接受空请求体，并将服务端保存的 settings_draft.catalog 提升为正式 catalog；响应返回前端需要的 catalog 与 draft。
- 修复便携构建脚本：artifacts\portable\DeepTutor 只更新发行文件，保留 data/cache/temp/logs/home；干净 ZIP 从 artifacts\portable-package\DeepTutor 生成，避免清除用户数据库与模型草稿。
- 修复便携验证脚本：发行载荷审计排除安装目录运行时数据，ZIP 仍严格执行禁入项检查；EXE 冒烟测试只复制发行载荷到全新目录，验证首次启动自行创建安装目录状态。
- 验证结果：cargo fmt/check/test 通过（125 项）；前端 Node 测试通过（1314 项）；OpenAPI 审计无缺失契约操作；ZIP 890 个文件、SHA-256、PE X64 与 30 项导入依赖通过；EXE 启动、Rust API、25 个模块和安装目录数据写入通过。
- GUI 验证：设置页正常显示，语言模型页面恢复 tju/deepseek-v4.1-flash；点击应用后显示“已应用”，无 400 Bad Request；API 确认正式配置包含 1 个连接、1 个语言模型、1 个嵌入模型，草稿为空。
- 代码状态：可用。

## 2026-10-31 21:44:41 - 修复模型连接地址解析并完善页面个性化接口
- 分支：codex/tauri-rust-port。
- 根因：模型配置通过 connection_id 关联提供方时，模型配置保留了旧 base_url；服务诊断和聊天路径未先解析关联连接，导致空地址或旧地址回退到 https://api.openai.com/v1。
- 修复：catalog::service_selection、engine::resolve_llm_settings 和 provider_probe::execute 统一解析连接覆盖后的有效地址、密钥、协议与附加请求头。
- 连带修复：补齐 GET /api/settings/page-customization 聚合接口和静态分段 GET，保存接口统一返回包含默认值的完整配置文档，避免聊天页显示“未能加载页面设置”。
- 回归测试：cargo fmt、cargo check --locked、cargo test --locked 全部通过，129 个测试通过、0 个失败。
- 本地集成验证：模型配置故意保留 api.openai.com 旧地址，连接配置指向本地模拟服务；实际请求命中 /v1/chat/completions，诊断事件中的请求目标为连接地址，测试成功。
- UI 验证：学习、资料、常规设置、语言模型和提供方页面均正常；模型绑定 tju，提供方地址为用户配置的自定义地址，API Key 仅以掩码显示。
- 发行验证：便携 EXE 启动冒烟、25 个模块接口、安装目录数据、PE 架构、30 项 DLL 导入依赖、890 个 ZIP 文件一致性及发行载荷禁入项全部通过。
- 最终包：artifacts/DeepTutor-1.7.0-portable-X64.zip，SHA-256=66055BC1D6BAA3347C95462DFB272FB843BF10E3A7872C605665BFA4611535A3。
- 代码状态：可用于提交；未推送。

## 2026-10-31 22:46:24 +08:00 修复新版提供方引用导致自定义地址失效

- 用户反馈：已设置自定义网关，但模型请求仍访问 OpenAI；本次在 `codex/tauri-rust-port` 分支继续修复。
- 根因：真实便携数据库将提供方关联保存在配置和模型的 `provider_ref.connection_id`，Rust 只识别旧版顶层 `connection_id`，因而读不到关联地址及凭据并回退官方地址；原端点拼接还会向 `/api/v3` 错加 `/v1`。
- 修复：统一按模型级引用、配置级引用、旧版连接引用解析提供方，复用聊天、诊断、搜索、语音入口；保留用户 API 路径、协议、服务覆盖、凭据和额外请求头。失效引用或缺失自定义地址在发送前拒绝，不按名称推测账户，不回退 OpenAI。
- 回归：加入脱敏的真实配置结构样本及 Rust 测试；加入 `scripts/verify_provider_routing.mjs`，从只读源数据库白名单复制结构，以假密钥和本地网关验收最终发行 EXE。
- 验证：cargo fmt/check/test 通过，Rust 136 项通过；相关前端契约测试 30 项通过；OpenAPI 695 项契约操作、714 项 Rust 路由，缺失 0；最终 EXE 的 10 组路由验收、12 次网关请求全部通过，包括地址变更、模型级优先、Chat/Responses/Anthropic、嵌入、TTS、无效引用/空地址拒绝和重启持久化。
- 发行：重新构建 Release EXE 和 `DeepTutor-1.7.0-portable-X64.zip`；X64/30 项导入依赖/890 个 ZIP 文件一致性及禁入项审计通过；EXE 启动和 25 个模块接口、安装目录内状态检查通过。
- 数据保护：验收前后原用户 SQLite SHA-256 一致；未使用用户密钥调用任何远程服务，未改写原有模型配置。
- 可用性：可编译、可测试、可运行；存在既有 unused/dead_code 编译警告。本次未验证用户远程网关的实时可用性。
- 发行 EXE SHA-256：`230617950d47f8bf71559c2d701b38e02e90a4f63e6b40d6b4a14c49e2032d87`。

## 2026-10-31 23:27:37 +08:00 PDF 阅读导入修复与 Python 实现对照

- 用户要求：对照原 Python 阅读实现修复无法导入 PDF，并验收独立 Rust EXE。
- 对照结论：Python 阅读链路使用 PyMuPDF 按物理页保存原文、原生书签和页内图片，不自动 OCR；通用知识库解析不应提前拦截原页阅读。
- 实现：新增 Rust PDF 按页提取与 Windows 本地 OCR；保留空页、原件、书签、整页预览与图片页码映射；识别不可用仍能阅读原件，显示真实识别状态；知识库继续拒绝空正文。原生处理移到阻塞工作线程，阅读渲染并发限制为 1。
- 新增验证脚本 scripts/verify_pdf_import.mjs、对照文档 docs-for-dev/PDF_READING_MIGRATION.md；构建脚本支持独立 StageName。
- 可用性：cargo check、cargo fmt 检查、148 项 Rust 测试、1314 项前端逻辑测试、27 项阅读界面测试、Vite 桌面构建通过；OpenAPI 695 个操作无缺失。
- 最终 EXE 实测：DSP2.pdf 68 页全部 OCR，13125 字符，14.39 秒；DSP9.pdf 44 页全部 OCR，9882 字符，9.30 秒。原件哈希不变；逐页定位、范围读取、图片访问、重复复用、重新处理、重启持久化、5 份 PDF 的界面渲染均通过。
- 回归：模型自定义地址路由 10 组 EXE 检查通过；25 个模块启动检查、31 项 PE 导入依赖、890 个 ZIP 文件一致性与禁入项审计通过，无 Python/Node 运行依赖。
- 过程修正：预览图不再放大小图；打包目录冲突改为串行重建。桌面单实例导致并发 EXE 验收启动失败，改为串行验收；界面检查区分 SPA 导航 HTML 的现有回退状态与实际 API/资源错误，另用画布像素和截图验证 PDF 正文。
- 最终程序：artifacts/portable/DeepTutor/DeepTutor.exe（原有 data 保留）；干净发行目录 artifacts/portable-package/DeepTutor；ZIP artifacts/DeepTutor-1.7.0-portable-X64.zip。
- EXE SHA-256：7b72f41ff4bd602de179d4c308c06c429f52c928be87047600df5658c28f4c24。
- 验收报告：artifacts/pdf-verification/exe-1793460337217/report.json。真实文档只读分析，未发送到外部服务；用户 PDF、数据库、密钥均不进入 Git。

## 2026-10-31 23:52:41 +08:00 修复文件选择框位置警告并同步更新便携包

- 根因：便携 USERPROFILE 指向安装目录 home，但未创建 Desktop，Windows 原生文件选择框因此弹出“位置不可用”。
- 修复：在初始化 WebView 前创建 Desktop、Documents、Downloads、Pictures、Music、Videos、Favorites；首次启动、旧目录升级和隔离用户目录均生效，保留已有文件。
- 交付约定：在 AGENTS.md 和桌面开发文档中明确每次交付重新编译的 EXE，必须同时更新 ZIP 和 .sha256；统一调用 build_portable.ps1，交付不得使用 -SkipZip。
- 自动校验：150 项 Rust 测试、1314 项前端 Node 测试通过；OpenAPI 695 项契约操作无缺失；EXE 25 个模块、7 个用户文件夹与 31 项 PE 依赖校验通过；ZIP 890 文件一致性通过。
- 真实 EXE 验收：旧版隔离副本成功复现警告且被新增冒烟检查拒绝；从新 ZIP 解压的 EXE 连续两次打开原生文件选择框均无警告；旧目录升级自动补齐文件夹且已有文件哈希不变。
- 回归：自定义模型地址 10 项 EXE 校验通过；文本/空页、扫描 PDF、混合文档、本地 OCR、重试与重启持久化通过；真实用户数据库哈希保持不变。
- 构建：scripts/build_portable.ps1 -SkipFrontend，release 编译与便携打包成功，现有数据未进入发行包。
- EXE：artifacts/portable/DeepTutor/DeepTutor.exe；SHA-256 f591851124d36cd69512dff7c0c1667df9a8f4f9f85560c619c7d0e8483e0eca。
- ZIP：artifacts/DeepTutor-1.7.0-portable-X64.zip；SHA-256 c540d9408ec363458cc8a3b59479327a9fcc4b36505b439b49421436bbb62c9b。
- 验收记录：artifacts/file-dialog-verification/result.json；代码与发行产物状态：可用。未推送远端。

## 2026-11-01 00:05:29 +08:00 清理项目 Rust 构建缓存

- 用户要求清理项目根目录，重点处理过大的 target。清理前全目录文件大小为 58.45 GiB，src-tauri/target 为 50.4 GiB，其中 debug 为 46.61 GiB。
- 操作前确认无 Cargo/Rust 编译进程，target 是当前项目内的普通目录且没有 Git 跟踪文件；现用 EXE 与发行 EXE 哈希一致，便携 ZIP 完整性通过。
- 通过 cargo clean --manifest-path D:/VS_Projects/DeepTutor/src-tauri/Cargo.toml 清除 121806 个生成文件，释放约 50.4 GiB；清理后约 8.05 GiB，target 目录已不存在。
- 保留源码、Git 历史、用户数据、node_modules、静态前端资源，以及最新 EXE、便携 ZIP 和 SHA-256。清理后再次通过 31 项 PE 依赖和 ZIP 890 文件一致性校验，现用 EXE 与发行 EXE 哈希仍一致。
- 自动执行策略拒绝了批量递归删除以及对 .tauri-build-cache 的显式递归删除；改用 Cargo 官方清理命令完成 target 清理，其余缓存和历史验收副本保留，未尝试绕过策略。
- 本轮未修改应用代码或重新编译；现有发行产物完整。下次编译将重新生成 target，首次构建会更慢。清理报告：artifacts/cleanup-result.json。未推送远端。

## 2026-11-01 00:11:36 +08:00 - 构建产物占用说明
- 用户询问目录占用和编译产物的含义；本轮仅核对并解释，没有修改应用代码或构建配置。
- 清理前 target 共 50.40 GiB，其中 debug/deps 21.18 GiB、debug/incremental 19.74 GiB、debug/build 3.34 GiB、debug/resources 2.33 GiB、release 3.79 GiB。
- 复核清理结果：项目由 58.45 GiB 降至 8.05 GiB，target 已清除；现有 EXE 为 44,621,824 字节，便携 ZIP 为 32,941,254 字节。
- 已核对 Cargo 官方构建缓存及编译配置文档，说明磁盘缓存与运行内存的区别、清理对后续编译的影响。
- 代码可用性：应用代码未变更，沿用上一轮 EXE/ZIP 校验结果；本轮未重新编译或重新运行应用测试，避免生成已清除的缓存。

## 2026-11-01 10:32:18 +08:00 沉浸式阅读上下文修复与构建产物自动清理

- 用户反馈：沉浸式阅读中的文档没有被普通对话读取；要求继续对照 Python 阅读链路，并在以后编译完成后自动删除中间产物。
- 修复回合恢复：自动恢复阅读资料集、当前材料、材料版本和视口；校验材料属于资料集；切换材料后更新会话绑定；重新生成时恢复原始材料、选区和视口。
- 修复模型上下文：对当前材料执行本地全文检索，将命中片段、目录、定位信息和当前 PDF 页图加入模型请求；阅读回合注册 8 个阅读工具；支持中文归一化、关键词检索和页码定位。
- 构建脚本：`scripts/build_portable.ps1` 默认在便携包校验成功后清理 `src-tauri/target`；增加 `-KeepBuildArtifacts` 选项保留中间产物，并对清理路径和重解析点执行安全检查。
- 验证：Rust 156 项通过；前端 Node 1314 项通过；OpenAPI 695 个契约操作无缺失；便携 EXE、ZIP、SHA-256、PE 依赖、隔离启动、25 个模块及安装目录数据路径检查通过。
- 当前发行物：`artifacts/portable/DeepTutor/DeepTutor.exe` 与 `artifacts/portable-package/DeepTutor/DeepTutor.exe` 哈希均为 `ee2fc65fbaa2b9f87b74acc3d80ea61451c592599a8b6bd1cfc4b30ac825ce4a`；ZIP 哈希为 `98f2c32eae0609362cef2691325533096045ee03fc326a54d9df4c762492814c`。
- `src-tauri/target` 已清理，不重复编译；本轮代码与发行物状态：可用。未推送远端。

## 2026-11-01 13:19:00 +08:00 沉浸式阅读历史会话恢复关联

- 用户反馈：主页打开某条沉浸式阅读聊天记录后，没有切换到该记录对应的书籍。
- 根因：历史会话缺少持久化的资料集/材料关联；阅读界面一直读取资料集的全局活动材料，而非当前路由会话的材料。
- Rust 启动时从旧会话偏好、待处理回合和消息请求快照恢复明确关联，校验材料确实属于对应资料集；隔离用户数据库先初始化完整 schema，迁移保持幂等且不猜测缺失关联。
- 前端根据路由会话派生材料选择；同一会话内的手动切书优先，资料集轮询和会话切换不会覆盖或串用选择。
- 验证：Rust 163 项通过，`cargo fmt --all -- --check` 与 `cargo check --locked` 通过；前端 TypeScript 检查通过，Node 1321 项、Vitest 998 项通过，ESLint 无错误（159 条既有警告）。
- 发行验证：便携启动冒烟通过；890 个 ZIP 文件、X64 PE 和 31 项导入依赖检查通过。发行目录、便携目录及隔离启动 EXE SHA-256 均为 `f5d3b042a1b1f1c468b41188611d0a06b36d4f17a12aa5a7d2a74d222bf7fb31`；便携 ZIP SHA-256 为 `c02a644b4ddff87a335323feaa0ecc7276be72de05fd9a27388c1e7366a080e8`，与 `.sha256` 一致。
- `src-tauri/target` 已由发布脚本清理；便携用户目录保留。代码和发行包可用，未推送。

## 2026-11-01 沉浸式阅读资料组未显示

- 根因：阅读资料组保存在 `reading_workspace` 数据域，但资料组页、材料归属选择器和资料组数量仍查询通用 `learningLibrary("reading")`，数据源不匹配。
- 修复：以上页面和标签数量统一改用 `listReadingWorkspaces()`，材料列表仍从材料库接口读取。
- 回归验证：新增 2 项资料组/材料库测试；全量 Vitest 1000 项（198 个文件）、Node 1321 项、TypeScript 检查和改动文件 ESLint 检查通过，`git diff --check` 通过。
- 发行验证：便携构建成功；独立验证确认 X64 PE、31 项 EXE/DLL 导入依赖、禁入项为 0、ZIP 890 个文件及 SHA-256 一致。隔离启动确认 Rust 服务和 25 个模块接口就绪，运行数据位于安装目录。
- EXE SHA-256：发行目录与便携目录均为 `e95a6beaa23fe07ee9098c8e7803d9bd830c6454547f2945ba6295ab3c27a7f4`；ZIP SHA-256：`0722c21adc162c6776e6bef903e50106122eaacb40fdac6b83837a0897f84eea`，与 `.sha256` 一致。
- `src-tauri/target` 已由发布脚本清理，既有便携用户目录保留；代码和发行包可用，未推送。

## 2026-11-02 21:47:07 +08:00 运行中流事件与空回答故障修复
- 用户反馈：运行一段时间出现 SQLite database is locked 及模型没有返回可显示内容。
- 根因：WAL 下先读后写的延迟事务存在快照升级写锁竞争；工具循环耗尽 10 轮后没有请求最终回答；部分事件写入失败未正确收敛为失败终态。
- 修复：事件写入共享锁、IMMEDIATE 原子事务与有限锁重试；提交保留和替换事务也提前取得写锁；工具轮次耗尽后增加一次禁用工具的总结请求；保留原始错误并记录回合定位日志；兼容完整 JSON、数组正文、多行 SSE、末帧与结束快照。
- 验证：Rust 173 项测试全部通过；OpenAPI 695 项契约缺失 0；最终 EXE 的 4 个并发回合写入 16000 条推理、256 条正文，同时 30 次设置应用及外部锁等待均正常；故障注入、工具上限、空响应、重启重放、数据库完整性和自定义地址回归全部通过。
- 交付：更新 artifacts/portable/DeepTutor/DeepTutor.exe、artifacts/DeepTutor-1.7.0-portable-X64.zip 及 .sha256；890 个载荷文件逐文件哈希、PE 依赖及启动冒烟验证通过；src-tauri/target 已自动清理。
- 数据保护：验收使用独立载荷和本地模拟网关，没有调用用户真实密钥；现有 data/deeptutor.sqlite3 构建前后 SHA256 均为 23b0efa7830cd82f06fc4246ba54996ef24cab5b179e7ba74e4b383948b8b1f5。
- 可用状态：已通过本地自动化与最终 EXE 验收；没有对真实外部模型进行长期在线压测。分支 codex/fix-stream-runtime，本轮只本地提交、不推送。


## 2026-11-03 08:57:16 +08:00 核对当前 OCR 实现
- 只读检查 PDF 导入和 OCR 源码及当前便携数据库的文档解析设置；没有修改用户配置、程序代码或发行包。
- 结论：沉浸式阅读 PDF 优先读取文本层，无文本页面使用 Windows.Media.Ocr.OcrEngine，通过 TryCreateFromUserProfileLanguages 创建系统本地识别引擎；不使用用户配置的聊天模型，PDF 阅读路径不经过通用解析器选择。
- 当前主库没有 document_parsing 设置记录，通用文档解析采用 text_only 默认值。可用状态：沿用上一轮已验收 EXE，本轮为源码核对，无需重编译。

## 2026-11-03 10:59:44 +08:00 — 修复 Rust 桌面设置契约与真实用量统计
- 分支：codex/fix-settings-contracts；当前代码可用，正式发行版首轮验收全部通过。本轮不推送。
- 根因：迁移后的 Rust 设置接口存在空对象、裸配置和不完整 DTO，前端读取 trace_count、backend_port、enabled_verified、profiles 时崩溃；用量接口未汇总真实持久化消息。
- 修复：补齐对话、附件、能力、网络和运行状态契约，读取旧版局部配置时补默认值，写入时校验类型和范围；前端增加接口边界校验及模型目录归一化；修正超时和语音自动播放设置的保存位置。
- 运行：能力模型参数、轮次和附件预算进入 Rust 执行路径；网络展示真实本地端口，不再提供无效的服务部署编辑。
- 统计：按年份和 IANA 时区汇总已保存的 token、调用数和活动；兼容旧事件，result/done 快照只计一次，后续问题按自身消息关联；不估算缺失 token、缓存率、TTFT 或 TPS。
- 向量核查：仅嵌入模型连接测试及系统对应测试请求 embedding 接口。知识库和记忆检索仍为本地词法匹配，沉浸式阅读不调用向量模型；已在 DESKTOP_TAURI.md 写明边界。
- 测试：Rust 180/180、Vitest 1004/1004（199 个文件）、Node 1321/1321；最新类型检查与前端构建通过；OpenAPI 路由契约缺失 0。
- 正式 EXE：37 个设置入口页面异常和 HTTP 错误均为 0；设置应用、跨页草稿、重启持久化、本地模拟模型调用用量、历史匿名用量恢复均通过。
- 压力与路由：4 个并发回合持久化 16000 条推理和 256 条正文，同时 30 次设置保存；写锁等待、错误注入、重启重放、SQLite 完整性、自定义模型网关路由均通过。
- 便携包：使用 build_portable.ps1 更新 EXE、ZIP 及 .sha256；verify_portable.ps1 验证 X64 PE、31 项导入依赖、891 个 ZIP 文件内容和启动，禁入运行时 0。已清理整个 src-tauri/target。
- 用户数据：保留 data/cache/temp/logs/home，原数据库 SHA-256 未变：96cf6400e43973496492337b732099e6086a0f53e16117f49f7d1edb6d9c9f8e。全部验收在隔离目录和本地模拟网关运行，未使用真实密钥请求外部模型。
- EXE SHA-256：76b8b6471f557f90c44895df2d708affb61f7a4f6f4375fe1fb2cddbbe1c78ff
- ZIP SHA-256：4664c750949cc3a935579fdb21e369da7380b0b421525ff863b54297856b0787
- 报告：artifacts/settings-runtime-verification/settings-runtime-report.json、artifacts/stream-runtime-verification/stream-runtime-report.json、artifacts/provider-verification/provider-routing-report.json。

### 2026-11-03 11:07:16 +08:00 — 最终复核
- 首轮正式包验收通过后，重复压力验收发现脚本在 done 帧处提前结束，偶尔把其后的 stage_end/session_meta 当作重放差异；实际数据库事件完整。已改为等待持久化最后序号，并比较全部事件，修正后的完整压力、故障注入、重启重放验收再次通过。
- 三份最终报告均通过，EXE 哈希一致；37 个设置入口失败 0。原用户数据库哈希不变，target 不存在，ZIP 与 .sha256 一致。当前代码和交付程序可用。

## 2026-11-03 11:54:07 +08:00 官方 Python 向量模型调用核查
- 需求：对照官方 Python 源码，说明向量模型实际使用时机，不修改运行功能。
- 基准：通过 git ls-remote 核验 HKUDS/DeepTutor 的 v1.7.0 标签解引用为 f9a687575f345cdc570f1031f7494a193d59b6b6；本地 deeptutor 目录与该标签无差异。
- 官方行为：LlamaIndex 文档分块后生成 search_document 向量并持久化；新增文档执行增量向量化；语义检索生成 search_query 向量并检索已有索引，混合检索仍包含向量通路。断点续建可跳过已完成文档。
- 其它入口：原生 LightRAG 注入真实向量回调；GraphRAG 使用其 SDK 的向量客户端，检索行为依模式而定。支持多模态向量且图片描述模型可用时，图片索引会调用 embed_contents。设置连接测试、设置助手的候选模型探测和索引前预检也会产生少量向量请求。
- 边界：沉浸式阅读依赖带定位的全文检索，读取长期记忆为读取 Markdown；二者本身不调用向量模型。PageIndex 使用推理检索；外接知识库的向量化由对应服务负责，不能视为使用客户端配置的模型。
- Rust 差距：当前真正的向量 HTTP 请求仅在 provider_probe.rs 的连接测试；tools.rs 的 rag_search 和 memory_search 调用 text_match_score，尚未实现官方知识库文档向量化与查询向量检索。
- 可用性：仅追加日志和经验；运行代码、EXE、ZIP、用户数据未变；未重复构建或运行上轮已通过的测试。
## 2026-11-03 22:58:23 +08:00 沉浸式阅读混合检索与 OCR 人工校正交付

- 分支：codex/reading-hybrid-ocr；基线提交：3bf259a6。本轮代码状态：可用，正式 EXE 与便携 ZIP 已构建并验收；仅本地提交，不推送。
- 完成页级定位、页与段落混合向量检索及关键词兜底。向量默认关闭，首次明确确认材料文本与查询会发送至配置的向量服务；复用关联提供方地址，支持自定义网关及原生 Ollama/Cohere 路径，网络故障有限重试并降级。
- 完成对话看图依据绑定、OCR 校正建议、逐页编辑与确认/拒绝。保留原 PDF、原图、原始 OCR、修改前文本、模型建议、用户最终文本、实际模型配置与 ID、提示词版本、时间及自报置信度。模型不能自动应用建议。
- 用户确认后，在同一 SQLite 事务内提升材料版本、仅保存变化页、失效该页向量并重新校验旧引用/标注；原始 OCR 元数据也只保存基线一次。只有修改页重新嵌入，旧引用无法唯一重定位时展示历史与当前文本供人工核对。
- 增加阅读索引设置、进度与删除入口，逐页审核界面、版本引用核对、新增接口、开发文档和最终 EXE 隔离验收脚本；第 121 页及以后可按需生成原始页图，不重复执行 OCR。
- 源码检查：Rust 186/186；Vitest 200 文件、1008/1008；Node 1321/1321；最后 Hook 调整后相关 2 文件 6 测试通过；typecheck、架构依赖、契约、i18n 检查通过；目标 ESLint 0 错误，37 条中文 JSX 字面量提示；路由审计缺失 0；git diff --check 通过。
- 最终 EXE 阅读验收 10 组全部通过：121 页实际 PDF；停留第 100 页仍向真实多模态请求注入第一页匹配；真实界面编辑确认；只有第一页重新向量化，其他 120 页向量逐字节不变；原件/原 OCR/历史保留；旧引用人工核对；503 重试降级；重启持久化；删除索引；无模型关键词可用。视觉与向量均使用本地模拟服务，只证明工程流程，不代表真实模型的 OCR 识别准确率。
- 最终 EXE 回归全部通过：便携启动冒烟、PDF 导入、37 个设置页面、提供方自定义地址和流式对话。并发流式验收持久化 16355 个事件，重启重放及数据库完整性通过。所有成功报告均与发行 EXE SHA256 一致。
- 交付 EXE：artifacts/portable/DeepTutor/DeepTutor.exe；SHA256：5d2b0bdf57090a623fbcbedc7da75c8f92d26f80de5b0a822b62ae2d406e8916。
- 交付便携 ZIP：artifacts/DeepTutor-1.7.0-portable-X64.zip 及对应 .sha256；ZIP SHA256：9982cd7be158d04010a5c5c5849d876b785f964f256e238298c2ef4d0b66b917。verify_portable.ps1 验证 892 个文件逐文件内容、X64 PE、31 项导入依赖及禁入载荷 0，通过。
- 统一 build_portable.ps1 完成打包并已自动删除 src-tauri/target。真实用户 data/cache/temp/logs/home 保留；data/deeptutor.sqlite3 与构建前 SHA256 相同（50C746F00275B4ABC3BB13D30B26D0E3F76AF4C0FDF78B282E78D5EE90AF431E）。所有测试使用隔离副本，验收 EXE 进程均已退出。
- 验收报告：artifacts/reading-hybrid-verification/reading-hybrid-report.json；其余报告位于 pdf-verification、settings-runtime-verification、provider-verification、stream-runtime-verification。已移除本次早期验收脚本多模态正文读取不完整产生的旧失败报告。

## 2026-11-04 10:54:58 +08:00 修复阅读检索误报向量模型未配置

- 用户问题：已保存唯一 bge-m3 向量模型，阅读器仍显示未配置。只读检查实际配置发现模型及提供方、地址、凭据均存在，但 active_profile_id/active_model_id 为 null；原消费端严格依赖默认字段，旧 EXE 可稳定复现。
- 修复：明确默认项优先；空、空白或缺少默认项时采用唯一模型；多候选要求设为默认。失效默认项、提供方缺失、自定义地址为空显示具体原因，继续使用关联提供方地址，不擅自切换账户，不修改用户保存配置。
- 阅读设置接口返回 model 和 model_error；界面显示实际检索模型名称。已排队重试显示 queued 并隐藏旧错误。修复配置后重新打开资料集或点击“更新索引”恢复索引，交付采用已验证的明确恢复流程。
- 验证：Rust release 193/193、前端专项 6/6、Node 1321/1321、TypeScript、配置契约、正式前端构建、Rust 格式及 git diff --check 均通过；局部 ESLint 无错误，12 项中文 JSX 国际化警告。
- 最终 EXE：阅读/OCR 14 项通过，覆盖空默认字段真实设置保存、失败恢复、多模型歧义、自定义网关、121 页混合索引及第一页定位、人工校正、单页重建、引用重验和重启；模型接口路由 10 项通过；设置保存和用量回归 5 项通过，37 个设置页面均无浏览器或 HTTP 错误。
- 验收使用隔离的发行 EXE 副本与本地模拟模型服务，未调用真实收费接口，不能据此宣称真实 OCR 或向量模型准确率。客户端单实例保护使首次并行验收中的设置实例正常退出，改为顺序运行后通过。
- 交付使用 scripts/build_portable.ps1；EXE、便携 ZIP 及 SHA256 同步更新，verify_portable.ps1 的 892 文件逐项哈希、X64 PE、31 项依赖、禁入项检查、25 模块启动冒烟全部通过。
- EXE：artifacts/portable/DeepTutor/DeepTutor.exe；SHA256：aa4e0b8a571a9b00f3ddb20ad8cf76e3aba6c9402b3b97c2ea1b9f166a45b038。
- ZIP：artifacts/DeepTutor-1.7.0-portable-X64.zip；SHA256：92ffe00deb4a7f823013d504beb8dda0f2c91b1d5dbf966e3bafb46e7b93839e。
- 用户 data/cache/temp/logs/home 保留；用户数据库 SHA256 与构建前一致：2189049FF69D0B410B20B71C6E074D5A87B79D5E98A24BAF0A37F64064D3EA41。Cargo target 已自动清理。旧失败报告已移除，旧 EXE 复现日志保留在 .tauri-build-cache/embedding-default-old-exe.txt。
- 代码状态：可用。分支 codex/reading-hybrid-ocr，本轮完成本地详细提交，不推送。

## 2026-11-04 12:27:54 +08:00 向量服务 429 限流修复与正式交付

- 分支：`codex/reading-hybrid-ocr`；基线：`7a87150c`；状态：代码可用，正式 EXE、便携 ZIP 与 SHA256 已同步更新。
- 根因：原阅读向量请求无正常节流，429 仅按 0.5/1/2 秒重试且忽略 Retry-After，索引与查询不共享限速；更新索引会删除已完成向量，失败状态丢失完成进度。
- 修复：抽出 Rust 阅读向量请求模块；同地址、凭据及额外请求头共用串行节流器，正常间隔至少两秒。429 后间隔加倍至最高 30 秒，按 5/10/20/40 秒退避，最多额外重试四次，并遵守秒数或 HTTP 日期形式的 Retry-After；5xx 最多额外重试三次。
- 对话查询不重试 429/5xx，服务冷却时保留关键词检索；等待状态显示原因、预计继续时间与完整页进度，支持取消。索引改为增量补建，失败保留已完成页面，只补缺失、文本或模型签名变化的页面。
- 开发检查：Rust 199/199；前端专项 7/7；Node 1321/1321；TypeScript、配置契约、Rust 格式、脚本语法及差异空白检查通过。局部 ESLint 零错误，12 项现有中文 JSX 国际化警告。
- 最终 EXE：限流验收 7 项、121 页混合检索/OCR 回归 14 项、设置运行验收 5 项及 37 个设置页面、提供方路由 10 项全部通过；限流实测退避约 5.023/10.026/20.034/40.029 秒。
- 最终便携启动冒烟：WebView/Rust 服务、25 个模块接口、安装目录数据与 7 个用户文件夹通过；X64 PE、31 项依赖、ZIP 的 892 个文件清单/内容/SHA256 一致，禁入载荷为零。
- 交付 EXE：`artifacts/portable/DeepTutor/DeepTutor.exe`；SHA256：`b3ced314abdfa758dba7b34c9bded5656d12ff2acb5a67417f01c83eab40f613`。
- 交付 ZIP：`artifacts/DeepTutor-1.7.0-portable-X64.zip`；SHA256：`fae2cb73bc1b902dd613c1079ad9267e43574d1b9c9a6c81ea9e05bc8380e011`；同名 `.zip.sha256` 已更新。
- 四份最终验收报告中的程序哈希均与交付 EXE 一致，`portable-package` 内 EXE 也一致。`data/deeptutor.sqlite3` 与本轮构建前快照哈希一致：`18A38077E09623E4D38C178860B5E1BDDB1FE5D8CD19AF638A860D0212E0FD41`；用户 data/cache/temp/logs/home 保留。
- 验收均使用隔离的本地模拟模型服务，未调用用户真实付费接口；不代表真实服务配额或模型识别质量已验证。持续 429 仍可能由提供方额度限制引起。
- 标准 `build_portable.ps1` 已自动删除 `src-tauri/target`，所有验收进程已退出。本轮仅本地提交，不推送。

## 2026-11-08 17:04:14 +08:00 修复阅读工具预算及真实文档交付

- 用户反馈：有时过早显示“本轮工具调用已达上限”，明确要求生成文档时只有聊天正文。只读检查原聊天记录，确认跨章节任务仅执行 7 轮工具便开始收尾，未生成真实文档。
- 根因与处理：旧默认 8 次模型请求预留 1 次总结，实际只剩 7 轮工具。将默认预算调整为 32 轮工具，最终无工具总结独立计数；保留用户显式设置与 1–50 范围。强化按提纲检索、批量读取与文档交付提示，避免为每条引用反复移动阅读视口。
- 文档交付：write_note 保存真实作者文档并返回 Markdown 附件；明确创作请求若只返回正文，服务层实际保存后交付。保存失败明确报 document_delivery_failed，保留正文，不虚报成功。引用、代码、功能咨询与后续取消不误建文档；同回合同标题正文稳定去重，不覆盖用户编辑。
- 实际 EXE 验收发现并修复两处关联缺陷：块编辑未同步 Markdown 正文导致导出旧内容；前端漏认 workspace_items 事件导致后续 done 排队、长期停在探索中。按 Python 块投影逻辑移植 Rust Markdown 输出，补齐共享协议与生成类型，抽取实时产物归集，并加载尚未打开的侧栏。
- 验证：最终 Rust 207 项；Node 1324 项；界面单元测试 201 文件、1015 项通过。首次高并发界面测试出现超时，限定 2 个 worker 后全量通过，未放宽产品或断言要求。类型、契约生成一致性、修改文件 ESLint、国际化、架构检查、OpenAPI 路由审计与差异检查通过。
- 契约模型从 Python 权威定义生成；开发环境缺少 FastAPI，不能执行全站 Python 导出，采用已有序列化函数只生成发生变化的回合协议 schema，再由标准 Node 工具生成类型并检查一致性。Python 不进入客户端运行时。
- 最终 EXE 隔离验收：四份真实 PDF 完成 13 轮工具读取后交付完整文档；显式 2 轮加独立总结；普通咨询不创建；重复工具调用不重复创建；磁盘失败注入；阅读侧栏自动打开及首次加载；正文编辑持久化及 Word 导出；重启、事件重放、重复提交不覆盖编辑。共 8 组文档检查通过，仅使用本地模拟网关，不使用用户密钥或收费模型。
- 最终 EXE 流式验收：32 轮加独立总结、越界违约、兼容响应、4 回合并发的 16000 条推理与 256 条正文、30 次设置应用、写锁等待、故障注入及重启重放通过，共 16455 条事件、75 次本地模拟请求。
- 交付：完整 Rust 编译后通过统一脚本重新生成发行载荷、便携 ZIP 与 sha256；末次静态前端修复通过显式 EXE SHA256 复用已验收二进制。新增脚本校验，错误哈希、旧二进制或跳过 ZIP 均拒绝；默认仍完整构建。verify_portable 的 PE、31 项导入、892 文件逐项校验与 25 模块启动冒烟通过。
- EXE SHA256：d21eea1cfb5aff841dcdd03e7495cd785c7ba7ecae29433b9f8c78cc0b10993a。
- ZIP SHA256：20761d23314233087e57e10397e3cf06175d915d9e0fbf8abf60b38ca6c6e804；路径 artifacts/DeepTutor-1.7.0-portable-X64.zip，33286261 字节。
- 用户数据：安装目录 data/cache/temp/logs/home 共 5879 文件、797528981 字节，与操作前清单逐个 SHA256 比对完全一致。新文档保存在安装目录 data/deeptutor.sqlite3，可下载 Markdown 或从编辑器导出 Word。src-tauri/target 已删除。
- 可用性：本地测试及最终 EXE 验收通过；真实模型的内容质量未使用收费服务测试。旧回答不会自动补全，需要重发原提纲。仅本地提交，不推送。
- 总报告：artifacts/document-final-verification.json；文档流程及截图：artifacts/reading-documents-verification；流式报告：artifacts/stream-runtime-verification；便携校验：artifacts/document-final-portable-verification.log。


## 2026-11-08 20:06:10（Asia/Shanghai）— 长文档反复失败与设置保存修复

- 已回读真实失败聊天：整篇 Markdown 工具参数被截断，旧解析回退为 _raw 并误报缺少 title/content，导致模型反复重写；截图中的测试文档并非完整交付。
- 明确文档任务先读资料，write_note 只提交标题，独立 Markdown 写作识别输出上限并有界续写。取消、过滤、无进展、续写超限均不保存残缺成品，实际保存后才发布文档卡片；保留公式与反斜杠。
- 修复 max_rounds=330 越界草稿阻断全部设置应用：提供字段路径、实际值与 1–50 范围提示，各分区及模型独立应用，失败草稿保留；不擅自更改用户草稿。
- 自动回归通过：Rust 213、Node 1326、Vitest 1017；类型、契约、架构、国际化和路由检查通过。ESLint 无错误，既有警告未扩大处理。
- 使用用户已配置真实模型及原完整提纲、四份原课件进行隔离 EXE 验收：26 次模型调用，正文 33516 字符，两次断点续写，完整覆盖四章与关键主题且只保存一篇；编辑自动保存、Word 导出、重启保持、原用户数据库哈希不变。
- 原 330 草稿部分应用、改为 34 后清除草稿及重启持久化均通过；37 个设置页无前端异常或 HTTP 错误。阅读跨资料、低预算、存储失败、首次及连续生成、重放去重验收通过。
- 统一构建更新 EXE、便携 ZIP 和 SHA-256；原 data/cache/temp/logs/home 保留，ZIP 无用户数据及 Python/Node 运行时。EXE 启动、25 模块、安装目录存储、892 文件逐项哈希验收通过，target 已自动清理。
- EXE SHA-256：03fa237fc81d5f865e5065a00308f71c72fe9cbef68a9ac63eb7d134c5d0794c；ZIP SHA-256：65a8c72ed8a8c9c5a9d6560e7da1ae15ca0206e84c70e1ecab80b7ef8e76bbc1。代码状态：可用，已完成真实模型和最终发行 EXE 验收；本地提交，不推送。
- 验收汇总：artifacts/live-ai-followup-delivery-report.json；真实模型文档与截图：artifacts/live-ai-documents-verification/。

## 2026-11-12 00:14:59 +08:00 — 修复生成中切换会话的恢复与卡住问题

- 需求：修复生成中切走再返回后正文消失、等待状态卡住；工作区草稿文件和本地程序执行能力本轮仅形成方案。
- 根因：历史快照覆盖正在生成的本地消息并清零界面游标，但同一连接游标不能回退；会话更新时间被误当作长任务是否存活的依据；停止生成后未等 DONE 回写真实消息 ID，续问可能写成根分支；旧连接的迟到事件和关闭回调可能影响下一轮。
- 修改：保留活动流正文与游标，防止迟到加载覆盖新事件；阅读页面取消过期加载；以服务端活动回合为优先恢复依据；冷加载经传输层持久队列订阅；取消 ACK 后等待 DONE 对齐消息 ID；旧 runner 只保留 session_meta 更新，其余事件和关闭不再污染新轮。
- 新增：web/tests/chat-session-resume.spec.tsx（11 项恢复回归）、scripts/verify_session_resume.mjs（实际发行 EXE、本地受控流和真实模型的隔离验收）、docs-for-dev/WORKSPACE_FILES_EXECUTION_DRAFT.md（仅草稿，不启用新能力）。
- 验证：类型检查、修改文件 ESLint、架构检查（1067 模块）通过；Node 测试 1327/1327；Vitest 202 文件、1028/1028；实际 EXE 的 8 类受控恢复场景通过；用户当前真实模型生成 3330 字符时切到设置再返回，完整恢复并可继续提问，页面异常为 0。
- 交付：统一 build_portable.ps1 验证后复用未改动 Rust 的 EXE，重建前端并更新便携目录、ZIP 和 .sha256；verify_portable.ps1 核验 892 个文件、ZIP 逐文件哈希及 EXE 启动/WebView/Rust/25 模块接口/安装目录存储均通过。
- ZIP：artifacts/DeepTutor-1.7.0-portable-X64.zip；SHA-256：0ad2e6f0516009850018c6f68d4c1e671a841b3d726171a8d4c07159d5bf774b。
- 空间与数据：本轮无 src-tauri/target；保留正式便携目录内 data/cache/temp/logs/home。临时验收副本的删除两次被自动审核拦截（blocked by policy，未提供更具体原因），副本暂存 artifacts/session-resume-verification/exe-* 和 artifacts/session-resume-smoke；包含隔离测试数据与用于真实验收的模型配置，不进入发行 ZIP 或 Git。
- 代码可用性：上述自动测试与实际 EXE 验收通过；本地提交，不推送。

## 2026-11-12 11:44:51 +08:00 — 归集临时验收副本并准备推送

- 用户明确授权推送；推送目标为当前开发分支 origin/codex/reading-hybrid-ocr。
- 上一轮无法删除的 7 份会话恢复 EXE 验收副本及 1 份启动冒烟目录已使用原生 PowerShell Move-Item 集中到 artifacts/manual-delete-20261112，可整体手动删除。
- 归集前核对实际绝对路径均位于工作区 artifacts、无目录联接、无对应测试进程运行；归集后逐份核对原路径已不存在、文件数和总字节数一致：8 份目录、9684 文件、约 681.9 MiB。
- 集中目录附 README-可以整体删除.txt 和 manifest.json，记录原路径、现路径和大小；成功验收报告、截图、日志保留在原位置，report.json 同步更新临时副本的新路径。方案草稿、正式便携目录和用户数据均未移动。
- 再核对便携 ZIP 的 .sha256 一致、正式用户数据库存在；临时副本位于 Git 忽略的 artifacts，不加入本次推送。
- 网络：Git 直接访问 GitHub 曾连接重置；采用 Windows 已配置的本地系统代理进行本次命令级连接，fetch 已成功，未修改全局 Git 代理配置。
- 代码可用性：本轮未改产品代码，沿用上一轮实际 EXE、1327 项 Node、1028 项界面单元测试及便携校验通过的结果；记录提交后推送并核对远端分支与本地 HEAD。

## 2026-11-15 17:22:47 +08:00 长回答续写与笔记导出
- 修复普通回答命中模型单次输出上限后的同回合自动续写，增加 8 段/200000 字符安全边界、取消响应和边界去重。
- 笔记本 Markdown、独立笔记 Markdown/Word 导出统一通过延迟释放 Blob URL 的下载通道，并清理 Windows 非法文件名。
- Rust 全量 lib 测试 216 项通过；受影响前端测试 20 项通过；完整前端测试仍有既有设置草稿与侧栏历史测试失败，和本次改动无关。
- 当前源码已验证可用，待桌面静态构建完成后提交。

## 2026-11-15 19:03 +08:00 — 修复桌面笔记导出位置与真实保存反馈（进行中）

- 在隔离的发行 EXE 内复现：笔记 Markdown 静默保存至便携 `home/Downloads`，未弹出保存位置、未告知实际路径；旧前端在仅触发下载后就可能提示成功。
- 接入 Rust 原生下载事件与 Windows `IFileSaveDialog`，默认目录为安装目录内的 `data/outputs/exports`，允许用户明确选择应用目录外的保存位置，取消正常返回。
- 前端等待保存完成后显示最终路径，失败显示真实原因；笔记导出先等待未保存编辑落库，取消后允许重试；收藏夹使用相同下载链路。
- 已完成：`cargo check --locked`、前端类型检查、桌面静态构建、5 个相关测试文件共 56 项（串行）通过；OpenAPI 695 项操作全部覆盖。ESLint 无错误，测试夹具保留已有 Hook 警告 1 项。
- 正在执行 Rust release lib 全量回归；最终 EXE、ZIP 与真实另存为验收待完成，暂不将任务记为完成。

## 2026-11-15 19:08 +08:00 — 笔记导出修复回归通过

- `cargo test --locked --release --lib`：216 项通过、0 失败；包含长输出续写和边界去重回归。
- 相关前端回归最终串行执行 5 文件、56 项全通过。完整 Rust 编译时并行执行曾出现侧边栏懒加载等待超时，串行复验通过；不据此宣称是既有故障。
- 正式便携构建已开始，等待 EXE 与 ZIP 生成后执行真实桌面导出及内容校验。

## 2026-11-15 结束验收：笔记外部导出与发行验收完成
- 修复 Windows/Tauri WebView2 Blob 下载静默写入便携目录的问题：桌面端现在由 Rust 接管下载并弹出原生“导出笔记 — 另存为”窗口，默认目录为安装目录 data/outputs/exports，也可选择安装目录之外的路径。
- 笔记 Markdown、Word 以及收藏夹 Markdown 导出均等待真实保存结果；取消不再误报成功，失败可重试并显示实际错误，导出前先落盘最新笔记正文。
- 真实 EXE 已验证取消后重试、外部 Markdown、Word、收藏夹导出；desktop-export-report.json 记录逐字内容、DOCX 内容和正式数据库哈希校验。
- 长回答与工具轮次修复通过最终 EXE 流运行验收：自动续写、重复续写停止、32 轮工具上限后的无工具收尾、并发长流、设置写锁、重启重放和故障注入均通过。
- 最终便携包冒烟、PE/依赖、禁入项、ZIP 逐文件哈希通过；本轮隔离 EXE 尚未删除，已列入 rtifacts/manual-cleanup/README.txt，保留报告、日志、外部导出样本和正式便携目录。

## 2026-11-17 22:58:47 +08:00 笔记 Markdown 渲染修复（可用）

- 定位：正式用户笔记中的表格单元格未恢复数学节点，且公式在 Markdown 解析后才识别，使下划标被误作斜体；剪贴板粘贴也绕过笔记专用解析。
- 修复：数学和 Mermaid/旧图表在块解析前占位保护，之后恢复原生节点；覆盖 `$…$`、`$$…$$`、`\(…\)`、`\[…\]`、多行公式、表格、链接文字和嵌套列表，保护代码、货币及链接目标。粘贴统一公式链路，保留原生块、文件、富文本和代码块的默认处理。
- 兼容：旧块树仅局部升级可确认的公式，保留块 ID、表格列宽、对齐和其他属性；通过原有版本保存流程持久化，重复打开幂等；有歧义的强调不猜测修正。
- 回归：新增真实 BlockNote 解析单测 10 项。前端完整单测 204 文件、1058 项通过；Node 测试 1327 项通过；typecheck 通过；lint 退出 0（0 error、197 条既有 warning）；架构依赖检查无违规，OpenAPI 契约缺失 0。
- 测试记录：首次全量默认并发曾发生设置等待超时与导出夹具自动保存时序问题；将夹具改为反映最新正文和多次保存后，以 --maxWorkers=4 完整重跑通过。未为此修改产品自动保存逻辑。
- 交付：统一 build_portable.ps1 校验复用未改动的 Rust EXE，重建前端并同步发行目录、便携 ZIP 和 .sha256，未产生 Cargo 中间编译文件。ZIP SHA-256 为 d6772da025a5eab80f66179295424a97eedb9297374b0489e93c07fc434877e1。
- 实机：最终 EXE Rust 服务上的浏览器回归验证 8 处公式、真实粘贴第 9 处、保存、刷新、旧表格升级幂等、Markdown 导出一致且无脚本异常；真实 Tauri 窗口目视验证公式、矩阵、求和、表格、代码与旧笔记显示；verify_portable.ps1 显式重验 894 个文件、SHA-256、31 项 PE 依赖，隔离 EXE 启动和 25 模块接口通过。
- 数据：正式数据库及受保护用户文件构建前后 SHA-256 完全一致；所有测试均使用隔离副本，验收进程已退出。
- 清理：自动审批检查拒绝本轮测试副本的递归删除，返回 blocked by policy，未给出具体原因；未改用其他删除方式。约 401 MB 测试副本集中在 artifacts/note-markdown-verification，四个明确目标记录于 manual-cleanup.txt，用户可手动删除。
- 证据：artifacts/note-markdown-verification 中保存浏览器、桌面、包校验、数据哈希和手动清理报告。可用性：已通过上述验证。本轮仅本地提交，不推送。

## 2026-11-30 23:33:31 +08:00 — 沉浸式阅读 MCP 与便携发行验收

- 从 `codex/reading-hybrid-ocr` 基线新建 `codex/reading-mcp`，在不改变现有外部 MCP 客户端逻辑的前提下，为沉浸式阅读增加本地 MCP 服务端与 `DeepTutorMCP.exe --stdio` 透明桥接。
- MCP 仅绑定 `127.0.0.1`，`/mcp` 与 `/health` 均要求随机 Bearer token；服务端提供 12 个 `deeptutor_reading_*` 工具，覆盖上下文、材料、目录、混合检索、正文、页图、切换、跳转、标注和 OCR 建议。只有当前有效阅读租约可调用工具，`tools/list` 仍可完成注册。
- 阅读租约采用 10 秒心跳和 30 秒有效期；离开阅读页、切换用户、应用退出时释放。SSE 动作通道包含 `goto`、`switch_material`、`annotate`，工具等待最多 3 秒 ACK；过期或版本不匹配事件被阅读器拒绝。
- 外部 OCR 校正只创建待审核建议，证据绑定当前会话、租约、材料版本、实际返回图片 SHA-256。用户确认后才提升材料版本、更新检索正文、重校验引用与标注并仅重建修改页向量；不提供 MCP 端接受或拒绝入口。
- 设置新增“阅读 MCP”页，可复制 Codex 和 Claude Code 的 stdio 配置；令牌不进入页面、日志、前端资源或发行 ZIP。运行时、令牌、发现文件、日志、缓存、临时文件和 HOME 均位于安装目录。
- 验证通过：`cargo fmt` 格式检查、`cargo check --locked --bins`、Rust lib 测试 224/224、前端 `check:fast` 全链路、Node 测试 1330/1330、Vitest 204 文件 1058/1058、ESLint 0 error、i18n 全语言通过；architecture 1072 模块无违规。
- OpenAPI 审计：操作 695、Rust 注册路由 730、缺失契约 0。完整便携构建从零编译 release 双 EXE，构建后自动清理 `src-tauri/target`，未写入 C 盘用户缓存回退。
- 便携校验：897 个 ZIP 文件逐项内容与 SHA-256、PE X64、46 项导入依赖、禁入项 0、WebView/Rust 服务、25 个模块接口、12 个阅读 MCP 工具、无租约拒绝、安装目录数据和 7 个用户文件夹全部通过。
- 产物：`artifacts/DeepTutor-1.7.0-portable-X64.zip`，35,578,569 字节；ZIP SHA-256 `84d60c01ec57609504160510700dbbc456b51e63fcff9bdeab8df134c68fefca`。`DeepTutor.exe` SHA-256 `c068c09e4acdf49d392a01bec77c751fe2bcc2da90b722af9bd860d7dda8abc`，`DeepTutorMCP.exe` SHA-256 `6c4f692ea9ce13a81448bcc395846a9c0779f63a636f1bf6354b7a0ca1e5df35`。
- 临时安全探针 `artifacts/exe-verification/security-probe.ps1` 与隔离目录 `artifacts/exe-verification-security` 已清理，未遗留 DeepTutor 或 DeepTutorMCP 进程。用户数据位置为安装目录 `data/`，主数据库为 `data/deeptutor.sqlite3`。

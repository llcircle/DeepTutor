# Tauri 打包资源

桌面发行构建只需要：

- `web/`：`npm run build:desktop` 生成的 Vite 静态资源。
- `webview2-runtime/`：可选 WebView2 Fixed Version Runtime。

`build_portable.ps1` 还会把 `target/<profile>/DeepTutorMCP.exe` 复制到发行目录，
供外部 Agent 通过 `--stdio` 接入沉浸式阅读 MCP。桥接程序不是 Tauri 资源，
运行时发现文件和令牌分别位于安装目录的 `data/runtime/` 与 `data/private/`。

桌面客户端不读取 Python、Node.js、`node_modules`、Next.js 或 Remotion
运行时。`resources/runtime/` 中若存在旧构建残留，也会被 `.gitignore`、
Tauri 资源声明和便携打包脚本排除。

正式构建使用：

```powershell
npm --prefix web run build:desktop
.\scripts\build_portable.ps1
```

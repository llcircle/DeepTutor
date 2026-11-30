[CmdletBinding()]
param(
    [ValidateSet("release", "debug")]
    [string]$Configuration = "release",
    [ValidatePattern('^[A-Za-z0-9][A-Za-z0-9._-]*$')]
    [string]$StageName = "DeepTutor",
    [switch]$SkipFrontend,
    [switch]$SkipZip,
    [switch]$KeepBuildArtifacts,
    [ValidatePattern('^$|^[A-Fa-f0-9]{64}$')]
    [string]$ReuseBinarySha256 = "",
    [ValidatePattern('^$|^[A-Fa-f0-9]{64}$')]
    [string]$ReuseMcpBinarySha256 = "",
    [string]$WebView2RuntimeDir = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$projectRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..")).Path
$tauriRoot = Join-Path $projectRoot "src-tauri"
$webRoot = Join-Path $projectRoot "web"
$webOutput = Join-Path $tauriRoot "resources\web"
$artifactRoot = Join-Path $projectRoot "artifacts\portable"
$archiveRoot = Join-Path $projectRoot "artifacts"
$stageRoot = Join-Path $artifactRoot $StageName
$packageArtifactRoot = Join-Path $archiveRoot "portable-package"
$packageRoot = Join-Path $packageArtifactRoot "DeepTutor"
$isWindowsHost = [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
    [System.Runtime.InteropServices.OSPlatform]::Windows
)

function Assert-ChildPath {
    param(
        [Parameter(Mandatory = $true)][string]$Parent,
        [Parameter(Mandatory = $true)][string]$Child
    )

    $parentFull = [System.IO.Path]::GetFullPath($Parent).TrimEnd('\', '/')
    $childFull = [System.IO.Path]::GetFullPath($Child)
    if (-not $childFull.StartsWith(
        $parentFull + [System.IO.Path]::DirectorySeparatorChar,
        [System.StringComparison]::OrdinalIgnoreCase
    )) {
        throw "拒绝操作构建目录之外的路径：$childFull"
    }
}

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$Command,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory
    )

    Write-Host "> $Command $($Arguments -join ' ')"
    Push-Location $WorkingDirectory
    try {
        & $Command @Arguments
        if ($LASTEXITCODE -ne 0) {
            throw "命令失败（退出码 $LASTEXITCODE）：$Command"
        }
    }
    finally {
        Pop-Location
    }
}

if (-not $SkipFrontend) {
    if (-not (Test-Path -LiteralPath (Join-Path $webRoot "node_modules"))) {
        Invoke-Checked -Command "npm" -Arguments @("ci", "--legacy-peer-deps") -WorkingDirectory $webRoot
    }
    Invoke-Checked -Command "npm" -Arguments @("run", "build:desktop") -WorkingDirectory $webRoot
}

if (-not (Test-Path -LiteralPath (Join-Path $webOutput "index.html"))) {
    throw "缺少桌面前端资源。请先运行 npm run build:desktop。"
}

$targetRoot = Join-Path $tauriRoot "target"
$profileDirectory = if ($Configuration -eq "release") { "release" } else { "debug" }
$portableExecutable = if ($isWindowsHost) {
    Join-Path $stageRoot "DeepTutor.exe"
}
else {
    Join-Path $stageRoot "DeepTutor"
}
$mcpExecutableName = if ($isWindowsHost) {
    "DeepTutorMCP.exe"
}
else {
    "DeepTutorMCP"
}
$mcpPortableExecutable = Join-Path $stageRoot $mcpExecutableName
if ($ReuseBinarySha256) {
    if ($Configuration -ne "release" -or $SkipZip) {
        throw "复用已验证二进制仅支持 release，并且必须同时更新便携 ZIP。"
    }
    if (-not $ReuseMcpBinarySha256) {
        throw "复用已有发行文件时还必须通过 ReuseMcpBinarySha256 提供 DeepTutorMCP 的 SHA-256。"
    }
    if (-not (Test-Path -LiteralPath $portableExecutable -PathType Leaf) -or
        (Get-FileHash -LiteralPath $portableExecutable -Algorithm SHA256).Hash -ne $ReuseBinarySha256) {
        throw "现有发行 EXE 与指定 SHA-256 不一致，拒绝复用。"
    }
    if (-not (Test-Path -LiteralPath $mcpPortableExecutable -PathType Leaf) -or
        (Get-FileHash -LiteralPath $mcpPortableExecutable -Algorithm SHA256).Hash -ne $ReuseMcpBinarySha256) {
        throw "现有 DeepTutorMCP 与指定 SHA-256 不一致，拒绝复用。"
    }
    # 前端通过本地服务读取外部资源。Rust 或编译嵌入资源变更后必须重新编译。
    $mainBinaryTime = (Get-Item -LiteralPath $portableExecutable).LastWriteTimeUtc
    $mcpBinaryTime = (Get-Item -LiteralPath $mcpPortableExecutable).LastWriteTimeUtc
    $binaryTime = if ($mainBinaryTime -lt $mcpBinaryTime) {
        $mainBinaryTime
    }
    else {
        $mcpBinaryTime
    }
    $inputs = @(Get-ChildItem -LiteralPath $tauriRoot -Recurse -File | Where-Object {
        -not $_.FullName.StartsWith($targetRoot + [System.IO.Path]::DirectorySeparatorChar) -and
        -not $_.FullName.StartsWith($webOutput + [System.IO.Path]::DirectorySeparatorChar)
    })
    $inputs += @(Get-ChildItem -LiteralPath (Join-Path $projectRoot "deeptutor") -Recurse -File |
        Where-Object { $_.Extension -in @(".yaml", ".json", ".md") })
    $cargoConfig = Join-Path $projectRoot ".cargo"
    if (Test-Path -LiteralPath $cargoConfig) {
        $inputs += @(Get-ChildItem -LiteralPath $cargoConfig -Recurse -File)
    }
    if (@($inputs | Where-Object { $_.LastWriteTimeUtc -gt $binaryTime }).Count) {
        throw "Rust 构建输入晚于现有 EXE，必须运行完整构建，不能复用二进制。"
    }
    $executable = $portableExecutable
    $mcpExecutable = $mcpPortableExecutable
    Write-Host "已核对发行 EXE 与 DeepTutorMCP 的 SHA-256，复用二进制并更新前端及便携包。"
}
else {
    Invoke-Checked -Command "cargo" -Arguments @(
        "build",
        "--manifest-path",
        (Join-Path $tauriRoot "Cargo.toml"),
        "--locked",
        "--bins",
        "--$Configuration"
    ) -WorkingDirectory $projectRoot
    $executable = if ($isWindowsHost) {
        Join-Path $targetRoot "$profileDirectory\deeptutor-desktop.exe"
    }
    else {
        Join-Path $targetRoot "$profileDirectory/deeptutor-desktop"
    }
    $mcpExecutable = if ($isWindowsHost) {
        Join-Path $targetRoot "$profileDirectory\DeepTutorMCP.exe"
    }
    else {
        Join-Path $targetRoot "$profileDirectory/DeepTutorMCP"
    }
}
if (-not (Test-Path -LiteralPath $executable)) {
    throw "未找到 Rust 可执行文件：$executable"
}
if (-not (Test-Path -LiteralPath $mcpExecutable)) {
    throw "未找到阅读 MCP 桥接程序：$mcpExecutable"
}

New-Item -ItemType Directory -Path $artifactRoot -Force | Out-Null
New-Item -ItemType Directory -Path $stageRoot -Force | Out-Null

if (-not $ReuseBinarySha256) {
    Copy-Item -LiteralPath $executable -Destination $portableExecutable
    Copy-Item -LiteralPath $mcpExecutable -Destination $mcpPortableExecutable
}

$nativeDependencies = @()
if ($isWindowsHost) {
    $webview2Loader = if ($ReuseBinarySha256) {
        Join-Path $stageRoot "WebView2Loader.dll"
    } else {
        Join-Path $targetRoot "$profileDirectory\WebView2Loader.dll"
    }
    if (-not (Test-Path -LiteralPath $webview2Loader -PathType Leaf)) {
        throw "构建输出缺少 DeepTutor.exe 必需的 WebView2Loader.dll：$webview2Loader"
    }
    if (-not $ReuseBinarySha256) {
        Copy-Item -LiteralPath $webview2Loader -Destination $stageRoot
    }
    $nativeDependencies += "WebView2Loader.dll"
}

$resourcesTarget = Join-Path $stageRoot "resources"
New-Item -ItemType Directory -Path $resourcesTarget -Force | Out-Null
$resourcesWebTarget = Join-Path $resourcesTarget "web"
if (Test-Path -LiteralPath $resourcesWebTarget) {
    Assert-ChildPath -Parent $resourcesTarget -Child $resourcesWebTarget
    Remove-Item -LiteralPath $resourcesWebTarget -Recurse -Force
}
Copy-Item -LiteralPath $webOutput -Destination $resourcesTarget -Recurse -Force

if ($WebView2RuntimeDir) {
    $runtimeSource = (Resolve-Path -LiteralPath $WebView2RuntimeDir).Path
    if (-not (Test-Path -LiteralPath (Join-Path $runtimeSource "msedgewebview2.exe"))) {
        throw "WebView2 固定运行时目录缺少 msedgewebview2.exe：$runtimeSource"
    }
    Copy-Item -LiteralPath $runtimeSource `
        -Destination (Join-Path $resourcesTarget "webview2-runtime") `
        -Recurse -Force
}

foreach ($relative in @("LICENSE", "THIRD_PARTY_NOTICES.md")) {
    $source = Join-Path $projectRoot $relative
    if (Test-Path -LiteralPath $source) {
        Copy-Item -LiteralPath $source -Destination $stageRoot
    }
}

$versionText = Get-Content -LiteralPath (Join-Path $tauriRoot "Cargo.toml") -Raw
$versionMatch = [regex]::Match($versionText, '(?m)^version\s*=\s*"([^"]+)"')
if (-not $versionMatch.Success) {
    throw "无法读取 Cargo.toml 中的应用版本。"
}
$version = $versionMatch.Groups[1].Value

$portableReadme = @"
DeepTutor 纯 Rust 便携桌面版 $version
====================================

1. 双击 DeepTutor.exe 启动。
2. 首次启动会在当前目录创建 data、cache、temp、logs 和 home。
3. 迁移到其他目录或电脑时，复制整个 DeepTutor 文件夹即可。
4. 程序不依赖 Python、Node.js 或 node_modules，也不会把应用数据写入 C 盘用户目录。
5. 升级时替换 DeepTutor.exe、WebView2Loader.dll 和 resources\web，保留 data、cache、temp、logs、home。
6. 如果系统没有 WebView2，可在构建时使用 -WebView2RuntimeDir 打入固定版本运行时。
7. 外部 Agent 通过 DeepTutorMCP.exe --stdio 接入沉浸式阅读；必须先启动 DeepTutor 并打开阅读页面。
8. 阅读 MCP 令牌位于 data\private，发现文件位于 data\runtime，二者只在 DeepTutor 运行期间有效。

诊断日志：logs\desktop.log
"@
Set-Content -LiteralPath (Join-Path $stageRoot "PORTABLE-README.txt") `
    -Value $portableReadme -Encoding utf8

$manifest = [ordered]@{
    product = "DeepTutor"
    version = $version
    runtime = "rust"
    architecture = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    built_at = (Get-Date).ToUniversalTime().ToString("o")
    portable = $true
    python_required = $false
    node_required = $false
    webview2_fixed_runtime = [bool]$WebView2RuntimeDir
    native_dependencies = $nativeDependencies
    data_layout = @("data", "cache", "temp", "logs", "home")
    reading_mcp = [ordered]@{
        executable = $mcpExecutableName
        stdio_argument = "--stdio"
        discovery_file = "data/runtime/reading-mcp.json"
        token_file = "data/private/reading-mcp.token"
        requires_active_reading_context = $true
        external_ocr_requires_user_confirmation = $true
    }
}
$manifest | ConvertTo-Json -Depth 4 |
    Set-Content -LiteralPath (Join-Path $stageRoot "portable-manifest.json") -Encoding utf8

# 打包目录只包含发行文件。开发机的 data/cache/temp/logs/home 留在
# $stageRoot 中，既不进入 ZIP，也不会在重新构建时被删除。
Assert-ChildPath -Parent $archiveRoot -Child $packageArtifactRoot
if (Test-Path -LiteralPath $packageArtifactRoot) {
    Remove-Item -LiteralPath $packageArtifactRoot -Recurse -Force
}
New-Item -ItemType Directory -Path $packageRoot -Force | Out-Null
$packageItems = @(
    [System.IO.Path]::GetFileName($portableExecutable),
    $mcpExecutableName,
    "resources",
    "PORTABLE-README.txt",
    "portable-manifest.json"
) + $nativeDependencies
foreach ($relative in @("LICENSE", "THIRD_PARTY_NOTICES.md")) {
    if (Test-Path -LiteralPath (Join-Path $stageRoot $relative)) {
        $packageItems += $relative
    }
}
foreach ($relative in $packageItems) {
    $source = Join-Path $stageRoot $relative
    if (-not (Test-Path -LiteralPath $source)) {
        throw "便携包缺少发行文件：$source"
    }
    Copy-Item -LiteralPath $source -Destination $packageRoot -Recurse -Force
}

$forbiddenRuntimeNames = @(
    "node.exe",
    "python.exe",
    "python3",
    "node_modules",
    "next",
    "remotion"
)
$forbiddenExtensions = @(".py", ".pyc", ".pyd")
$forbiddenPathPatterns = @(
    '(^|/)(runtime/(python|node|remotion))(^|/|$)',
    '(^|/)web/\.next(/|$)',
    '(^|/)(data|cache|temp|logs|home)(/|$)'
)
$forbidden = Get-ChildItem -LiteralPath $packageRoot -Recurse -Force | Where-Object {
    $relative = $_.FullName.Substring($packageRoot.Length).Replace('\', '/')
    $_.Name -in $forbiddenRuntimeNames -or
    $_.Extension -in $forbiddenExtensions -or
    @($forbiddenPathPatterns | Where-Object { $relative -match $_ }).Count -gt 0
}
if ($forbidden) {
    $paths = ($forbidden | ForEach-Object FullName) -join [Environment]::NewLine
    throw "便携包包含被禁止的运行时或用户数据：$([Environment]::NewLine)$paths"
}

if (-not $SkipZip) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zipPath = Join-Path $archiveRoot "DeepTutor-$version-portable-$($manifest.architecture).zip"
    if (Test-Path -LiteralPath $zipPath) {
        Remove-Item -LiteralPath $zipPath -Force
    }
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $packageArtifactRoot,
        $zipPath,
        [System.IO.Compression.CompressionLevel]::Optimal,
        $true
    )
    $hash = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -LiteralPath "$zipPath.sha256" -Value "$hash  $(Split-Path $zipPath -Leaf)" -Encoding ascii
    Write-Host "便携包：$zipPath"
}

$verifyScript = Join-Path $PSScriptRoot "verify_portable.ps1"
$verifyArguments = @{
    StageRoot = $packageRoot
}
if (-not $SkipZip) {
    $verifyArguments.ZipPath = $zipPath
}
& $verifyScript @verifyArguments

if (-not $KeepBuildArtifacts -and (Test-Path -LiteralPath $targetRoot -PathType Container)) {
    Assert-ChildPath -Parent $tauriRoot -Child $targetRoot
    $targetItem = Get-Item -LiteralPath $targetRoot -Force
    if (($targetItem.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "拒绝自动清理作为重解析点的 Cargo 构建目录：$targetRoot"
    }
    $resolvedTargetRoot = (Resolve-Path -LiteralPath $targetRoot).Path
    Assert-ChildPath -Parent $tauriRoot -Child $resolvedTargetRoot
    Remove-Item -LiteralPath $resolvedTargetRoot -Recurse -Force
    Write-Host "已清理 Cargo 编译中间产物：$resolvedTargetRoot"
}
elseif ($KeepBuildArtifacts) {
    Write-Host "已保留 Cargo 编译中间产物：$targetRoot"
}

Write-Host "便携目录：$stageRoot"
Write-Host "发行包目录：$packageRoot"

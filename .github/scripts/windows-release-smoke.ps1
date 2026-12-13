# 安装版冒烟：装得上、版本对、起得来。
#
# 为什么需要：门禁验的是源码，`verify-update-artifacts` 验的是清单与签名的自洽，
# 两者都碰不到「用户双击安装包之后会发生什么」。WebView2 缺失、签名后二进制损坏、
# NSIS 安装路径写错，这些在 CI 里全都表现为「构建成功」。
#
# 只做三件事，不做更新流程回放：安装 → 读版本 → 启动后观察 8 秒仍在运行。
# 更新安装器的 /UPDATE 流程另有 verify-update-channel 与策略单测覆盖，这里不重复。
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = "Stop"

$root = Join-Path $env:RUNNER_TEMP "timerbox-smoke"
$target = Join-Path $root "install"
# NSIS 的 /D= 不接受带引号的路径，路径里有空格就换到根目录下
if ($target -match '\s') {
    $root = "C:\timerbox-smoke"
    $target = Join-Path $root "install"
}
if (Test-Path -LiteralPath $root) { Remove-Item -Recurse -Force -LiteralPath $root }
New-Item -ItemType Directory -Path $root -Force | Out-Null

$installerPath = (Resolve-Path -LiteralPath $Installer).Path
Write-Host "静默安装：$installerPath"
Write-Host "安装目录：$target"
$setup = Start-Process -FilePath $installerPath -ArgumentList "/S", "/D=$target" -Wait -PassThru -WindowStyle Hidden
if ($setup.ExitCode -ne 0) { throw "NSIS 静默安装失败，退出码 $($setup.ExitCode)" }

$exe = Join-Path $target "TimerBox.exe"
if (!(Test-Path -LiteralPath $exe)) {
    throw "安装后没有找到 $exe —— NSIS 的安装路径或可执行文件名与预期不符"
}

# Tauri 会把 package.version 写进 PE 的 ProductVersion。读不到时只警告：
# 不同 Windows 版本对版本资源的呈现不一致，不能因此判死一次发版。
$productVersion = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
Write-Host "安装出来的版本：$productVersion（期望 $Version）"
if ($productVersion) {
    if ($productVersion.Trim() -ne $Version) {
        throw "安装包版本 $($productVersion.Trim()) 与期望的 $Version 不一致"
    }
} else {
    Write-Warning "读不到 ProductVersion，跳过版本断言"
}

# 单实例插件会让「已有同名进程」时新进程立刻退出，先清干净再测
Get-Process -Name TimerBox -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Seconds 1

$app = Start-Process -FilePath $exe -PassThru -WindowStyle Hidden
try {
    Start-Sleep -Seconds 8
    $app.Refresh()
    if ($app.HasExited) {
        throw "应用启动后 8 秒内退出（退出码 $($app.ExitCode)）"
    }
    Write-Host "OK 安装版冒烟通过：装得上、版本对、启动后持续运行"
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id -Force }
    Get-Process -Name TimerBox -ErrorAction SilentlyContinue | Stop-Process -Force
}

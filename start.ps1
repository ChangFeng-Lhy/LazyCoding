$ErrorActionPreference = 'Stop'

try {
  [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
  $OutputEncoding = [System.Text.Encoding]::UTF8
} catch {}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$backendProcess = $null
$frontendProcess = $null
$exitCode = 0
$httpEnabled = @('1', 'true', 'yes', 'on') -contains "$($env:MYSERVER_HTTP)".ToLowerInvariant()
$httpsEnabled = @('1', 'true', 'yes', 'on') -contains "$($env:MYSERVER_HTTPS)".ToLowerInvariant()
$scheme = if ($httpsEnabled -and -not $httpEnabled) { 'https' } else { 'http' }

function Test-PortInUse {
  param([int]$Port)
  $listener = $null
  try {
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, $Port)
    $listener.Start()
    return $false
  } catch {
    return $true
  } finally {
    if ($null -ne $listener) {
      try { $listener.Stop() } catch {}
    }
  }
}

function Require-Command {
  param([string]$Name)
  if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
    throw "缺少命令：$Name"
  }
}

function Parse-Port {
  param([string]$Value, [string]$Label)
  $port = 0
  if (-not [int]::TryParse($Value, [ref]$port) -or $port -lt 1 -or $port -gt 65535) {
    throw "$Label 不是有效端口：$Value"
  }
  return $port
}

try {
  Require-Command 'cargo'
  Require-Command 'node'
  Require-Command 'npm'

  $appPort = if ($env:MYSERVER_APP_PORT) {
    Parse-Port $env:MYSERVER_APP_PORT 'MYSERVER_APP_PORT'
  } else {
    8888
  }
  if (Test-PortInUse $appPort) {
    throw "前端端口 $appPort 已被占用，请先关闭占用该端口的进程。"
  }

  if ($env:MYSERVER_BACKEND_PORT) {
    $backendPort = Parse-Port $env:MYSERVER_BACKEND_PORT 'MYSERVER_BACKEND_PORT'
    if (Test-PortInUse $backendPort) {
      throw "后端端口 $backendPort 已被占用。"
    }
  } else {
    $backendPort = $null
    foreach ($candidate in 3000..3099) {
      if (-not (Test-PortInUse $candidate)) {
        $backendPort = $candidate
        break
      }
    }
    if ($null -eq $backendPort) {
      throw '找不到可用的后端端口（3000-3099）。'
    }
  }

  $frontendDir = Join-Path $root 'frontend'
  $viteScript = Join-Path $frontendDir 'node_modules\vite\bin\vite.js'
  if (-not (Test-Path $viteScript)) {
    Write-Host '首次启动：安装前端依赖...'
    Push-Location $frontendDir
    try {
      & npm install
      if ($LASTEXITCODE -ne 0) { throw '前端依赖安装失败。' }
    } finally {
      Pop-Location
    }
  }

  $env:MYSERVER_BACKEND_PORT = "$backendPort"
  $env:MYSERVER_APP_PORT = "$appPort"

  Write-Host '正在编译 Rust 服务...'
  & cargo build --bins
  if ($LASTEXITCODE -ne 0) { throw 'Rust 服务编译失败。' }

  $backendExe = Join-Path $root 'target\debug\myserver.exe'
  $ptyHostExe = Join-Path $root 'target\debug\myserver-pty-host.exe'
  if (-not (Test-Path $backendExe -PathType Leaf)) { throw "缺少后端产物：$backendExe" }
  if (-not (Test-Path $ptyHostExe -PathType Leaf)) { throw "缺少 PTY host 产物：$ptyHostExe" }
  $backendProcess = Start-Process -FilePath $backendExe `
    -ArgumentList @('--listen', "127.0.0.1:$backendPort", '--web-root', 'frontend\dist') `
    -WorkingDirectory $root -PassThru -NoNewWindow

  $backendReady = $false
  for ($i = 0; $i -lt 100; $i++) {
    if ($backendProcess.HasExited) { throw 'Rust 服务启动失败。' }
    if (Test-PortInUse $backendPort) { $backendReady = $true; break }
    Start-Sleep -Milliseconds 100
  }
  if (-not $backendReady) { throw '等待 Rust 服务启动超时。' }

  $nodeExe = (Get-Command 'node').Path
  $frontendProcess = Start-Process -FilePath $nodeExe `
    -ArgumentList @("`"$viteScript`"", '--host', '127.0.0.1', '--port', "$appPort", '--strictPort') `
    -WorkingDirectory $frontendDir -PassThru -NoNewWindow

  $frontendReady = $false
  for ($i = 0; $i -lt 100; $i++) {
    if ($frontendProcess.HasExited) { throw '前端服务启动失败。' }
    if (Test-PortInUse $appPort) { $frontendReady = $true; break }
    Start-Sleep -Milliseconds 100
  }
  if (-not $frontendReady) { throw '等待前端服务启动超时。' }

  Write-Host ''
  Write-Host "一键启动完成：${scheme}://127.0.0.1:$appPort"
  Write-Host "内部后端：${scheme}://127.0.0.1:$backendPort"
  Write-Host '按 Ctrl+C 同时停止前后端。'
  Write-Host ''

  while ($true) {
    Start-Sleep -Milliseconds 500
    if ($backendProcess.HasExited) { throw 'Rust 服务已退出。' }
    if ($frontendProcess.HasExited) { throw '前端服务已退出。' }
  }
} catch {
  Write-Host "启动失败：$($_.Exception.Message)" -ForegroundColor Red
  $exitCode = 1
} finally {
  if ($null -ne $backendProcess -and -not $backendProcess.HasExited) {
    $previousCertificateCallback = [System.Net.ServicePointManager]::ServerCertificateValidationCallback
    try {
      if ($scheme -eq 'https') {
        [System.Net.ServicePointManager]::ServerCertificateValidationCallback = {
          param($sender, $certificate, $chain, $errors)
          return $sender.RequestUri.IsLoopback
        }
      }
      $localSession = Invoke-RestMethod `
        -Method Post `
        -Uri "${scheme}://127.0.0.1:$backendPort/api/local/session" `
        -TimeoutSec 2
      if ($localSession.token) {
        Invoke-RestMethod `
          -Method Post `
          -Uri "${scheme}://127.0.0.1:$backendPort/api/local/shutdown" `
          -Headers @{ Authorization = "Bearer $($localSession.token)" } `
          -TimeoutSec 2 | Out-Null
      }
    } catch {
      Write-Host "无法请求后端有序关闭：$($_.Exception.Message)" -ForegroundColor Yellow
    } finally {
      [System.Net.ServicePointManager]::ServerCertificateValidationCallback = $previousCertificateCallback
    }
    try { $backendProcess.WaitForExit(6000) | Out-Null } catch {}
  }

  if ($null -ne $frontendProcess -and -not $frontendProcess.HasExited) {
    & taskkill.exe /PID $frontendProcess.Id /T /F 2>$null | Out-Null
    try { $frontendProcess.WaitForExit(2000) | Out-Null } catch {}
  }

  if ($null -ne $backendProcess -and -not $backendProcess.HasExited) {
    & taskkill.exe /PID $backendProcess.Id /T /F 2>$null | Out-Null
    try { $backendProcess.WaitForExit(2000) | Out-Null } catch {}
  }
}

if ($exitCode -ne 0) { exit $exitCode }

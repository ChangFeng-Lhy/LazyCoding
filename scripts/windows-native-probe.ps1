param(
  [int]$Port = 3327,
  [string]$ProjectRoot,
  [switch]$SkipBuild,
  [switch]$InteractivePicker,
  [switch]$TrustCa
)

$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
  throw 'Native-real probe must run on Windows.'
}
if ($PSVersionTable.PSVersion -lt [version]'5.1') {
  throw 'The native probe requires Windows PowerShell 5.1 or newer.'
}

$root = Split-Path -Parent $PSScriptRoot
$rustVersion = (& rustc -Vv | Out-String)
if ($LASTEXITCODE -ne 0 -or $rustVersion -notmatch 'Host: x86_64-pc-windows-msvc') {
  throw 'Native-real probe requires the x86_64-pc-windows-msvc Rust host toolchain.'
}

$git = Get-Command 'git.exe' -ErrorAction SilentlyContinue
if ($null -eq $git) {
  throw 'Runner environment dependency missing: install Git for Windows or MinGit and add git.exe to PATH.'
}

if (-not $SkipBuild) {
  Push-Location $root
  try {
    & cargo fmt --all --check
    if ($LASTEXITCODE -ne 0) { throw 'cargo fmt failed.' }
    & cargo clippy --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw 'cargo clippy failed.' }
    & cargo build --bins
    if ($LASTEXITCODE -ne 0) { throw 'cargo build --bins failed.' }
    & cargo test --all-targets
    if ($LASTEXITCODE -ne 0) { throw 'cargo test failed.' }
    Push-Location (Join-Path $root 'frontend')
    try {
      & npm ci
      if ($LASTEXITCODE -ne 0) { throw 'npm ci failed.' }
      & npm test
      if ($LASTEXITCODE -ne 0) { throw 'npm test failed.' }
      & npm run build
      if ($LASTEXITCODE -ne 0) { throw 'npm run build failed.' }
    } finally {
      Pop-Location
    }
  } finally {
    Pop-Location
  }
}

$targetDir = $env:CARGO_TARGET_DIR
if ([string]::IsNullOrWhiteSpace($targetDir)) {
  $targetDir = Join-Path $root 'target'
} elseif (-not [System.IO.Path]::IsPathRooted($targetDir)) {
  $targetDir = Join-Path $root $targetDir
}
$backend = Join-Path $targetDir 'debug\myserver.exe'
$ptyHost = Join-Path $targetDir 'debug\myserver-pty-host.exe'
if (-not (Test-Path $backend -PathType Leaf)) { throw "Missing native backend artifact $backend" }
if (-not (Test-Path $ptyHost -PathType Leaf)) { throw "Missing native PTY host artifact $ptyHost" }
if (-not (Test-Path (Join-Path $root 'frontend\dist\index.html') -PathType Leaf)) {
  throw 'Missing frontend/dist/index.html. Build the frontend before running this probe.'
}

$configDir = Join-Path $env:TEMP ("myserver-native-probe-" + [guid]::NewGuid().ToString('N'))
$previousConfigDir = $env:MYSERVER_CONFIG_DIR
$previousHttp = $env:MYSERVER_HTTP
$previousHttps = $env:MYSERVER_HTTPS
$previousCertificateCallback = [System.Net.ServicePointManager]::ServerCertificateValidationCallback
$previousSecurityProtocol = [System.Net.ServicePointManager]::SecurityProtocol
$requestOptions = @{ UseBasicParsing = $true }
if ($PSVersionTable.PSVersion.Major -ge 7) {
  $requestOptions.SkipCertificateCheck = $true
} elseif (-not ('MyserverProbe.LoopbackCertificate' -as [type])) {
  Add-Type -TypeDefinition @'
namespace MyserverProbe {
  public static class LoopbackCertificate {
    public static readonly System.Net.Security.RemoteCertificateValidationCallback Validate =
      (sender, certificate, chain, errors) => {
        var request = sender as System.Net.HttpWebRequest;
        return request != null && request.RequestUri.IsLoopback;
      };
  }
}
'@
}
$env:MYSERVER_CONFIG_DIR = $configDir
$env:MYSERVER_HTTP = '0'
$env:MYSERVER_HTTPS = '1'
$server = $null

try {
  if ($PSVersionTable.PSVersion.Major -lt 7) {
    [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12
    [System.Net.ServicePointManager]::ServerCertificateValidationCallback = [MyserverProbe.LoopbackCertificate]::Validate
  }
  $server = Start-Process -FilePath $backend `
    -ArgumentList @('--https', '--listen', "127.0.0.1:$Port", '--web-root', 'frontend\dist') `
    -WorkingDirectory $root -PassThru -NoNewWindow

  $base = "https://127.0.0.1:$Port"
  $ready = $false
  $startupError = $null
  for ($attempt = 0; $attempt -lt 100; $attempt++) {
    if ($server.HasExited) { throw "Backend exited with code $($server.ExitCode)." }
    try {
      $null = Invoke-RestMethod @requestOptions -Uri "$base/api/pair/info" -TimeoutSec 1
      $ready = $true
      break
    } catch {
      $startupError = $_.Exception.Message
      Start-Sleep -Milliseconds 100
    }
  }
  if (-not $ready) { throw "Native HTTPS service did not become ready: $startupError" }

  $localSession = Invoke-RestMethod @requestOptions -Method Post -Uri "$base/api/local/session" -TimeoutSec 3
  $headers = @{ Authorization = "Bearer $($localSession.token)" }
  $shellInfo = Invoke-RestMethod @requestOptions -Uri "$base/api/local/shells" -Headers $headers -TimeoutSec 3
  foreach ($requiredDialect in @('cmd', 'windows-powershell', 'git-bash')) {
    if (-not ($shellInfo.shells | Where-Object { $_.dialect -eq $requiredDialect })) {
      throw "Required shell is missing from the native resolver: $requiredDialect"
    }
  }

  $manualPath = Invoke-RestMethod @requestOptions `
    -Method Post `
    -Uri "$base/api/local/project-path/resolve" `
    -Headers $headers `
    -ContentType 'application/json' `
    -Body (@{ path = '%USERPROFILE%' } | ConvertTo-Json -Compress) `
    -TimeoutSec 3
  if (-not $manualPath.authorized) { throw 'The default USERPROFILE root must be authorized.' }

  $projectRootResult = 'not-requested'
  if (-not [string]::IsNullOrWhiteSpace($ProjectRoot)) {
    $authorizedRoot = Invoke-RestMethod @requestOptions `
      -Method Post `
      -Uri "$base/api/local/project-roots" `
      -Headers $headers `
      -ContentType 'application/json' `
      -Body (@{ path = $ProjectRoot } | ConvertTo-Json -Compress) `
      -TimeoutSec 3
    if (-not $authorizedRoot.authorized) { throw "Project root authorization failed: $ProjectRoot" }
    $resolvedRoot = Invoke-RestMethod @requestOptions `
      -Method Post `
      -Uri "$base/api/local/project-path/resolve" `
      -Headers $headers `
      -ContentType 'application/json' `
      -Body (@{ path = $ProjectRoot } | ConvertTo-Json -Compress) `
      -TimeoutSec 3
    if (-not $resolvedRoot.authorized) { throw "Project path was not authorized after adding root: $ProjectRoot" }
    $projectRootResult = [string]$resolvedRoot.path
  }

  $pickerResult = 'not-requested'
  if ($InteractivePicker) {
    Write-Host 'A native Windows folder picker will open. Select a folder or press Cancel.'
    $pickerResponse = Invoke-WebRequest @requestOptions `
      -Method Post `
      -Uri "$base/api/pick-folder" `
      -Headers $headers `
      -ContentType 'application/json' `
      -Body (@{ path = $env:USERPROFILE } | ConvertTo-Json -Compress) `
      -TimeoutSec 60
    if ($pickerResponse.StatusCode -eq 204) {
      $pickerResult = 'cancelled-204'
    } elseif ($pickerResponse.StatusCode -eq 200) {
      $pickerResult = 'selected-200'
    } else {
      throw "Unexpected native picker status $($pickerResponse.StatusCode)."
    }
  }

  $trustResult = 'not-requested'
  if ($TrustCa) {
    $trusted = Invoke-RestMethod @requestOptions `
      -Method Post `
      -Uri "$base/api/local/ca/trust" `
      -Headers $headers `
      -TimeoutSec 10
    if (-not $trusted.trusted) { throw 'Current-user CA trust probe did not confirm installation.' }
    $trustResult = 'current-user-root'
  }

  $null = Invoke-RestMethod @requestOptions `
    -Method Post `
    -Uri "$base/api/local/shutdown" `
    -Headers $headers `
    -TimeoutSec 3
  if (-not $server.WaitForExit(7000)) {
    throw 'Backend did not finish ordered PTY shutdown within 7 seconds.'
  }

  [pscustomobject]@{
    status = 'Native-real probe passed'
    osBuild = [System.Environment]::OSVersion.Version.Build
    rustHost = (($rustVersion -split "`n" | Where-Object { $_ -like 'host:*' }) -join '').Trim()
    git = (& $git.Source --version | Select-Object -First 1)
    ptyHost = $ptyHost
    shellDialects = @($shellInfo.shells | ForEach-Object { $_.dialect })
    projectRoot = $projectRootResult
    picker = $pickerResult
    caTrust = $trustResult
  } | ConvertTo-Json -Depth 4
} finally {
  if ($null -ne $server -and -not $server.HasExited) {
    Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue
    try { $server.WaitForExit(2000) | Out-Null } catch {}
  }
  if ($null -eq $previousConfigDir) { Remove-Item Env:MYSERVER_CONFIG_DIR -ErrorAction SilentlyContinue }
  else { $env:MYSERVER_CONFIG_DIR = $previousConfigDir }
  if ($null -eq $previousHttp) { Remove-Item Env:MYSERVER_HTTP -ErrorAction SilentlyContinue }
  else { $env:MYSERVER_HTTP = $previousHttp }
  if ($null -eq $previousHttps) { Remove-Item Env:MYSERVER_HTTPS -ErrorAction SilentlyContinue }
  else { $env:MYSERVER_HTTPS = $previousHttps }
  [System.Net.ServicePointManager]::SecurityProtocol = $previousSecurityProtocol
  [System.Net.ServicePointManager]::ServerCertificateValidationCallback = $previousCertificateCallback
  Remove-Item -Recurse -Force $configDir -ErrorAction SilentlyContinue
}

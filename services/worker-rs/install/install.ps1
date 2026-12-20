# Mint worker installer. Usage: $env:MINT_INVITE='<code>'; irm {{SERVER}}/install.ps1 | iex
$ErrorActionPreference = 'Stop'
$Server = '{{SERVER}}'
$Dir = Join-Path $env:LOCALAPPDATA 'MintWorker'
$Exe = Join-Path $Dir 'mint-worker.exe'

if (-not $env:MINT_INVITE) { throw 'Set $env:MINT_INVITE to the invite code from your Mint admin first.' }
if (-not [Environment]::Is64BitOperatingSystem) { throw 'A 64-bit version of Windows is required.' }

New-Item -ItemType Directory -Force -Path $Dir | Out-Null
Write-Host 'Downloading Mint worker...'
$Part = Join-Path $Dir 'mint-worker.part'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Invoke-WebRequest -UseBasicParsing -Uri "$Server/api/agent/v1/download/windows-x86_64.exe" -OutFile $Part

# The other programs of that name keep the plugins. They end those and themselves once the worker is gone.
Get-CimInstance Win32_Process -Filter "Name='mint-worker.exe'" | Where-Object { $_.CommandLine -notlike '*__keep-plugin*' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
for ($i = 0; $i -lt 20 -and (Get-Process -Name 'mint-worker' -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 500 }
Move-Item -Force $Part $Exe

& $Exe join $env:MINT_INVITE
if ($LASTEXITCODE -ne 0) { throw 'Could not save the invite code.' }
& $Exe install-service
if ($LASTEXITCODE -ne 0) { throw 'Could not set up autostart.' }
Write-Host 'All set! The worker is running and will start when you log in.'
Write-Host 'To help with songs too, choose a plugin for it:'
Write-Host "  & '$Exe' plugins add <address of a source>"
Write-Host "  & '$Exe' plugins"

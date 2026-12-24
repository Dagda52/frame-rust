# Installs the MSI, updates it the way the update button does, and checks the result.
# It installs frame-rust for the current user, so it only runs on a throw-away CI machine.
param([string]$Program = "target/release/frame-ui.exe")

$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'this installs software: run it only in CI' }

$work = Join-Path $env:RUNNER_TEMP 'update-test'
$stage = Join-Path $work 'stage'
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'bin') | Out-Null
Copy-Item $Program (Join-Path $stage 'frame-rust.exe')
Copy-Item LICENSE, THIRD_PARTY_NOTICES.txt $stage
# The worker and the video library are never started here; any file will do.
Copy-Item $Program (Join-Path $stage 'bin\frame-tools.exe')
Copy-Item LICENSE (Join-Path $stage 'bin\libmpv-2.dll')

function New-Msi([string]$version) {
    $out = Join-Path $work "frame-rust-v$version-win64-setup.msi"
    wix build installer/frame-rust.wxs -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
        -d "Version=$version" -d "StageDir=$stage" -d "IconPath=crates/ui/assets/app.ico" `
        -arch x64 -o $out | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "wix build $version failed" }
    $out
}

function Get-InstalledVersion {
    Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
        Where-Object { $_.DisplayName -eq 'frame-rust' } | ForEach-Object { $_.DisplayVersion }
}

$old = New-Msi '0.0.1'
$new = New-Msi '0.0.2'
$installed = Join-Path $env:LOCALAPPDATA 'Programs\frame-rust\frame-rust.exe'
$log = Join-Path $env:LOCALAPPDATA 'frame-rust\logs\update.log'

$setup = Start-Process msiexec.exe -ArgumentList "/i `"$old`" /qn /norestart" -Wait -PassThru
if ($setup.ExitCode -ne 0) { throw "installing 0.0.1 failed: $($setup.ExitCode)" }
if ((Get-InstalledVersion) -ne '0.0.1' -or -not (Test-Path $installed)) { throw '0.0.1 is not installed' }

# Where the app downloads an update to.
$updates = Join-Path $env:TEMP 'frame-rust-updates'
New-Item -ItemType Directory -Force -Path $updates | Out-Null
$download = Join-Path $updates (Split-Path $new -Leaf)
Copy-Item $new $download

# Not -Wait: that would also wait for the helper and the program it starts.
$app = Start-Process $installed -ArgumentList '--install-update', "`"$download`"" -PassThru
if (-not $app.WaitForExit(30000)) { throw 'the program did not exit after starting the updater' }

$deadline = (Get-Date).AddMinutes(3)
while (-not ((Test-Path $log) -and (Select-String -Path $log -Pattern 'Relaunching' -Quiet))) {
    if ((Get-Date) -gt $deadline) {
        if (Test-Path $log) { Get-Content $log }
        throw 'the updater did not finish'
    }
    Start-Sleep -Seconds 2
}
Get-Content $log

if (-not (Select-String -Path $log -Pattern 'msiexec exited with code 0' -Quiet)) { throw 'msiexec failed' }
$version = Get-InstalledVersion
if ($version -ne '0.0.2') { throw "expected 0.0.2 after the update, found '$version'" }
if (Test-Path $download) { throw 'the downloaded installer was not removed' }

Start-Sleep -Seconds 10
$running = Get-Process frame-rust -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $installed }
if (-not $running) { throw 'the updated program was not started again' }
$running | Stop-Process -Force
Write-Host "updated 0.0.1 -> 0.0.2 and started again"

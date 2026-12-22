param(
    [string]$Tag = "v1.0.0",
    [string]$TargetDir = "target",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$ver = ($Tag.TrimStart("v") -split "-")[0]

if (-not $SkipBuild) {
    $env:RUSTFLAGS = "-C target-feature=+crt-static"
    cargo build --release --locked --target-dir $TargetDir -p frame-ui -p frame-tools
    if ($LASTEXITCODE -ne 0) { throw "cargo release build failed" }
}

$stage = "dist\stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path "$stage\bin" | Out-Null

$mpvTag = "2026-12-19-af46702b05"
$mpvAsset = "mpv-dev-lgpl-x86_64-20261219-git-af46702b05.7z"
$expectedArchiveSha256 = "af91fbd64da407caa519c5df7ac045e7306bba08fe71e839b154d835d08012c3"
$expectedDllSha256 = "cf0c240d16cb0c0761c700e9f1ba0a93f0722b77e2241b6521c1cd625665d069"

$mpvDll = "third_party\mpv\libmpv-2.dll"
$needsFetch = -not (Test-Path $mpvDll)
if (-not $needsFetch) {
    $cachedSha256 = (Get-FileHash $mpvDll -Algorithm SHA256).Hash.ToLower()
    if ($cachedSha256 -ne $expectedDllSha256) {
        Write-Host "Cached libmpv-2.dll hash does not match pinned release ($mpvTag); re-fetching..."
        $needsFetch = $true
    }
}
if ($needsFetch) {
    Write-Host "Fetching pinned LGPL-2.1 libmpv-2.dll ($mpvTag) from zhongfly/mpv-winbuild..."
    $url = "https://github.com/zhongfly/mpv-winbuild/releases/download/$mpvTag/$mpvAsset"
    New-Item -ItemType Directory -Force -Path "third_party\mpv" | Out-Null
    $archive = "third_party\mpv\$mpvAsset"
    Invoke-WebRequest -Uri $url -OutFile $archive
    $actualArchiveSha256 = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
    if ($actualArchiveSha256 -ne $expectedArchiveSha256) {
        Remove-Item -Force $archive
        throw "libmpv archive SHA-256 mismatch: expected $expectedArchiveSha256, got $actualArchiveSha256"
    }
    tar -xf $archive -C "third_party\mpv" "libmpv-2.dll"
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $mpvDll)) {
        7z e $archive "libmpv-2.dll" -o"third_party\mpv" -y | Out-Null
    }
    Remove-Item -Force $archive
    if (-not (Test-Path $mpvDll)) { throw "Failed to extract libmpv-2.dll from $archive" }
    $actualDllSha256 = (Get-FileHash $mpvDll -Algorithm SHA256).Hash.ToLower()
    if ($actualDllSha256 -ne $expectedDllSha256) {
        Remove-Item -Force $mpvDll
        throw "libmpv-2.dll SHA-256 mismatch: expected $expectedDllSha256, got $actualDllSha256"
    }
}

Copy-Item "$TargetDir\release\frame-ui.exe" "$stage\frame-rust.exe"
Copy-Item "$TargetDir\release\frame-tools.exe" "$stage\bin\frame-tools.exe"
Copy-Item $mpvDll "$stage\bin\libmpv-2.dll"
Copy-Item "LICENSE" "$stage\LICENSE"
Copy-Item "THIRD_PARTY_NOTICES.txt" "$stage\THIRD_PARTY_NOTICES.txt"

$env:PATH = "$env:USERPROFILE\.dotnet\tools;$env:PATH"
$msiOut = "dist\frame-rust-$Tag-win64-setup.msi"
$zipOut = "dist\frame-rust-$Tag-win64-portable.zip"
if (Test-Path $msiOut) { Remove-Item -Force $msiOut }
if (Test-Path $zipOut) { Remove-Item -Force $zipOut }

wix build "installer\frame-rust.wxs" `
    -ext WixToolset.UI.wixext `
    -ext WixToolset.Util.wixext `
    -d Version="$ver" `
    -d StageDir="$stage" `
    -d IconPath="crates\ui\assets\app.ico" `
    -arch x64 `
    -o "$msiOut"
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }

Compress-Archive -Path "$stage\*" -DestinationPath "$zipOut" -Force

$hashes = @(
    "$((Get-FileHash $msiOut -Algorithm SHA256).Hash.ToLower())  $(Split-Path $msiOut -Leaf)",
    "$((Get-FileHash $zipOut -Algorithm SHA256).Hash.ToLower())  $(Split-Path $zipOut -Leaf)"
)
Set-Content -Path "dist\SHA256SUMS.txt" -Value $hashes -Encoding UTF8

Write-Host "Built release artifacts:"
Get-Item $msiOut, $zipOut, "dist\SHA256SUMS.txt" | Select-Object Name, Length

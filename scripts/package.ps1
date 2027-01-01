# Builds TMPlayer and puts what it needs to run in .\dist\TMPlayer.
#   -InstallTo <folder>   also copies it there, with a Start menu entry
#   -Release              also puts what a release is made of in .\dist\release, signed
param([string]$InstallTo, [switch]$Release)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not (Test-Path "$root\natives\libmpv-2.dll")) { & "$PSScriptRoot\fetch-natives.ps1" }

# The build is taken as it is when it is being signed, so what was tested is what goes out.
if (-not ($Release -and (Test-Path "$root\dist\TMPlayer\TMPlayer.exe") -and $env:CI)) {
    cargo build --release --locked --manifest-path "$root\Cargo.toml"
    if ($LASTEXITCODE) { throw 'the build failed' }
    if (Test-Path "$root\dist\TMPlayer") { Remove-Item -Recurse -Force "$root\dist\TMPlayer" }
    $fresh = $true
}

function Copy-App([string]$To) {
    New-Item -ItemType Directory -Force "$To\natives" | Out-Null
    Copy-Item "$root\target\release\tmplayer.exe" "$To\TMPlayer.exe" -Force
    Copy-Item "$root\natives\*.dll" "$To\natives" -Force
    Copy-Item "$root\LICENSE" $To -Force
}

if ($fresh) { Copy-App "$root\dist\TMPlayer" }
"Packaged in $root\dist\TMPlayer"
if ($Release) {
    $version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
    $out = "$root\dist\release"
    if (Test-Path $out) { Remove-Item -Recurse -Force $out }
    New-Item -ItemType Directory $out | Out-Null
    $zip = "$out\TMPlayer-$version-windows-x64.zip"
    Compress-Archive "$root\dist\TMPlayer" $zip
    Copy-Item "$root\dist\TMPlayer\TMPlayer.exe" $out
    Push-Location $root
    try { cargo run --release --locked --quiet --example sign -- dist\TMPlayer $zip $version "$out\update.json" } finally { Pop-Location }
    if ($LASTEXITCODE) { throw 'the release could not be signed' }
}
if ($InstallTo) {
    $exe = Join-Path $InstallTo 'TMPlayer.exe'
    if (Get-Process TMPlayer -ErrorAction SilentlyContinue | Where-Object Path -eq $exe) { throw 'Close TMPlayer first.' }
    Copy-App $InstallTo
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut("$env:APPDATA\Microsoft\Windows\Start Menu\Programs\TMPlayer (Rust).lnk")
    $link.TargetPath = $exe
    $link.WorkingDirectory = $InstallTo
    $link.Save()
    "Installed in $InstallTo"
}

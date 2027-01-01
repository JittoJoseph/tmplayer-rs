# Builds TMPlayer and puts what it needs to run in .\dist\TMPlayer.
#   -InstallTo <folder>   also copies it there, with a Start menu entry
param([string]$InstallTo)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not (Test-Path "$root\natives\libmpv-2.dll")) { & "$PSScriptRoot\fetch-natives.ps1" }

cargo build --release --manifest-path "$root\Cargo.toml"
if ($LASTEXITCODE) { throw 'the build failed' }

function Copy-App([string]$To) {
    New-Item -ItemType Directory -Force "$To\natives" | Out-Null
    Copy-Item "$root\target\release\tmplayer.exe" "$To\TMPlayer.exe" -Force
    Copy-Item "$root\natives\*.dll" "$To\natives" -Force
    Copy-Item "$root\LICENSE" $To -Force
}

Copy-App "$root\dist\TMPlayer"
"Packaged in $root\dist\TMPlayer"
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

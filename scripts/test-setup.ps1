# Puts the setup file through what people do with it: install, open, install over an open TMPlayer,
# uninstall. For a machine that is thrown away afterwards: it would take a real TMPlayer with it.
#   .\scripts\test-setup.ps1 <folder for pictures>
param([Parameter(Mandatory)][string]$Shots)
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This removes TMPlayer from the computer. It is for GitHub only.' }
$root = Split-Path $PSScriptRoot
$version = [regex]::Match((Get-Content "$root\Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value
$setup = "$root\dist\release\TMPlayer-$version-windows-x64-setup.exe"
$app = "$env:LOCALAPPDATA\Programs\TMPlayer"
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7B0D2C57-5A0E-4C0B-9B1E-2F6C41D7A3E8}_is1'
$link = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\TMPlayer.lnk"
New-Item -ItemType Directory -Force $Shots | Out-Null

function Confirm-That([bool]$Is, [string]$What) { if (-not $Is) { throw "NOT: $What" }; "ok: $What" }
function Start-Setup([string]$Exe) {
    $p = Start-Process $Exe -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
    if (-not $p.WaitForExit(120000)) { throw "$Exe did not end" }
    $p.ExitCode
}
function Save-Screen([string]$Name) {
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $i = [System.Drawing.Bitmap]::new($b.Width, $b.Height)
    [System.Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
    $i.Save("$Shots\$Name.png")
}
function Open-App([int]$Seconds) {
    $p = Start-Process "$app\TMPlayer.exe" -PassThru -ArgumentList '--offline', '--home', "$env:TEMP\tmplayer-home", '--updates', "$env:TEMP\tmplayer-none"
    Start-Sleep $Seconds
    if ($p.HasExited) { Get-Content "$env:TEMP\tmplayer-home\tmplayer.log" -ErrorAction SilentlyContinue; throw "TMPlayer ended by itself: $($p.ExitCode)" }
    $p
}
New-Item -ItemType Directory -Force "$env:TEMP\tmplayer-none" | Out-Null

# The pages people see.
$p = Start-Process $setup -PassThru
Start-Sleep 3
Save-Screen 'setup'
Get-Process | Where-Object { $_.Path -like '*TMPlayer*setup*' } | Stop-Process -Force
Start-Sleep 1

$details = (Get-Item $setup).VersionInfo
Confirm-That ($details.ProductName.Trim() -eq 'TMPlayer' -and $details.FileVersion.Trim() -like "$version*") "the setup file says what it is ($($details.FileVersion.Trim()))"
Confirm-That ((Start-Setup $setup) -eq 0) 'it installs'
Confirm-That ((Test-Path "$app\TMPlayer.exe") -and (Test-Path "$app\natives\libmpv-2.dll") -and (Test-Path "$app\THIRD-PARTY.txt")) 'the files are there'
Confirm-That (Test-Path $link) 'it is in the Start menu'
$e = Get-ItemProperty $entry
Confirm-That ($e.DisplayName -eq 'TMPlayer' -and $e.DisplayVersion -eq $version -and $e.Publisher -eq 'TMPlayer' -and $e.EstimatedSize -gt 50000) 'Windows lists it, with its version, maker and size'

Set-ItemProperty $entry DisplayVersion '0.0.1'
# After eight seconds a version counts as one that works.
$p = Open-App 11
Save-Screen 'app'
Confirm-That ((Get-ItemProperty $entry).DisplayVersion -eq $version) 'the app keeps the version in that list right after an update of its own'

Set-Content "$app\natives\left-behind.dll" 'old'
Confirm-That ((Start-Setup $setup) -eq 0) 'it installs over an open TMPlayer'
Confirm-That $p.WaitForExit(5000) 'which was closed for it'
Confirm-That (-not (Test-Path "$app\natives\left-behind.dll")) 'nothing old is left'
$p = Open-App 4
$p.CloseMainWindow() | Out-Null
Confirm-That $p.WaitForExit(10000) 'and it opens and closes'

$data = "$env:LOCALAPPDATA\TMPlayer-rs"
New-Item -ItemType Directory -Force $data | Out-Null
Set-Content "$data\kept.txt" 'mine'
Confirm-That ((Start-Setup "$app\unins000.exe") -eq 0) 'it uninstalls'
# The uninstaller goes on for a moment as a copy of itself.
for ($i = 0; (Test-Path $app) -and $i -lt 20; $i++) { Start-Sleep 1 }
Confirm-That (-not (Test-Path $app) -and -not (Test-Path $entry) -and -not (Test-Path $link)) 'nothing of the program is left'
Confirm-That (Test-Path "$data\kept.txt") 'what belongs to the person stays, unless asked'

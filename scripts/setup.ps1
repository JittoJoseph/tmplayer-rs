# Makes the Windows setup file out of a packaged TMPlayer.
#   .\scripts\setup.ps1 1.2.3 .\dist\TMPlayer .\dist\release
# Inno Setup is fetched once, at a pinned version, into .\tools, and nothing is installed.
param([Parameter(Mandatory)][string]$Version, [Parameter(Mandatory)][string]$Source, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# A download that breaks off is tried again, where PowerShell knows how.
$again = if ($PSVersionTable.PSVersion.Major -ge 7) { @{ MaximumRetryCount = 3; RetryIntervalSec = 3 } } else { @{} }
$root = Split-Path $PSScriptRoot
$url = 'https://github.com/jrsoftware/issrc/releases/download/is-6_7_4/innosetup-6.7.4.exe'
$sha256 = 'A549929319F9120716677C685535CA4671E4B937B5FDC87E2585F32D8EB30E8C'

$inno = "$root\tools\inno-6.7.4"
if (-not (Test-Path "$inno\ISCC.exe")) {
    New-Item -ItemType Directory -Force "$root\tools" | Out-Null
    $setup = "$root\tools\inno.exe"
    Invoke-WebRequest $url -OutFile $setup @again
    if ((Get-FileHash $setup -Algorithm SHA256).Hash -ne $sha256) { Remove-Item $setup; throw 'Inno Setup: the download does not match its pinned hash' }
    # Portable: its own folder, no entry in the system.
    Start-Process $setup -Wait -ArgumentList '/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$inno`""
    Remove-Item $setup
    if (-not (Test-Path "$inno\ISCC.exe")) { throw 'Inno Setup could not be unpacked' }
}
& "$inno\ISCC.exe" /Qp "/DVersion=$Version" "/DSource=$((Resolve-Path $Source).Path)" "/O$Out" "$root\packaging\windows\setup.iss"
if ($LASTEXITCODE) { throw 'the setup file could not be made' }

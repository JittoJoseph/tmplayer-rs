# Makes a new version: tests, sets the number, commits, tags and pushes. GitHub does the rest.
#   .\scripts\release.ps1 0.5.1
param([Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
function Invoke-Step([scriptblock]$Do) { & $Do; if ($LASTEXITCODE) { throw "stopped at: $Do" } }

if (git status --porcelain) { throw 'Commit your changes first.' }
if ((git branch --show-current) -ne 'main') { throw 'Releases are made from main.' }
$text = Get-Content Cargo.toml -Raw
$now = [regex]::Match($text, '(?m)^version = "(.+?)"').Groups[1].Value
if ([version]$Version -lt [version]$now) { throw "This is $now already." }
if ($Version -ne $now) {
    [regex]::new('(?m)^version = ".+?"').Replace($text, "version = `"$Version`"", 1) | Set-Content Cargo.toml -NoNewline
}
Invoke-Step { cargo test }
if (git status --porcelain) { Invoke-Step { git commit -qam "Version $Version" } }
Invoke-Step { git tag -a "v$Version" -m "TMPlayer $Version" }
Invoke-Step { git push --atomic origin main "v$Version" }
"Version $Version is on its way: https://github.com/JittoJoseph/tmplayer-rs/actions"

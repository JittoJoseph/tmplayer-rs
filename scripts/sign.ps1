# Signs the lists that installed copies update themselves by, for the packages in ./dist/release.
# The key comes from UPDATE_KEY, or from the git-ignored release.key.
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$out = "$root/dist/release"
$version = [regex]::Match((Get-Content "$root/Cargo.toml" -Raw), '(?m)^version = "(.+?)"').Groups[1].Value

function Write-List { cargo run --locked --quiet --manifest-path packaging/sign/Cargo.toml -- @args; if ($LASTEXITCODE) { throw 'the release could not be signed' } }

Push-Location $root
try {
    $zip = "$out/TMPlayer-$version-windows-x64.zip"
    if (Test-Path $zip) {
        # What is listed is what is in the package.
        $tmp = Join-Path ([IO.Path]::GetTempPath()) ("tmplayer-sign-" + [guid]::NewGuid())
        try {
            Expand-Archive $zip $tmp
            if ((Get-FileHash "$tmp/TMPlayer/TMPlayer.exe").Hash -ne (Get-FileHash "$out/TMPlayer.exe").Hash) { throw 'TMPlayer.exe is not the one in the package' }
            Write-List "$tmp/TMPlayer" $zip $version "$out/update.json"
        } finally { Remove-Item -Recurse -Force $tmp }
    }
    $zip = "$out/TMPlayer-$version-macos-arm64.zip"
    if (Test-Path $zip) { Write-List app $zip $version "$out/update-macos-arm64.json" }
} finally { Pop-Location }

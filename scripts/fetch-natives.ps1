# Downloads the two native libraries TMPlayer loads at run time into .\natives.
# Both come from public registries at a pinned version and are refused if the hash differs.
#   libmpv 0.41   Maven Central, org.openani.mediamp:mediamp-mpv-runtime-windows-x64
#   TDLib 1.8.70  npm, @prebuilt-tdlib/win32-x64 (built by github.com/eilvelia/tdl)
param([string]$Out = (Join-Path $PSScriptRoot '..\natives'))
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# A download that breaks off is tried again, where PowerShell knows how.
$again = if ($PSVersionTable.PSVersion.Major -ge 7) { @{ MaximumRetryCount = 3; RetryIntervalSec = 3 } } else { @{} }
Add-Type -AssemblyName System.IO.Compression.FileSystem

$mpvUrl = 'https://repo1.maven.org/maven2/org/openani/mediamp/mediamp-mpv-runtime-windows-x64/0.5.2/mediamp-mpv-runtime-windows-x64-0.5.2.jar'
$mpvSha256 = '017E22A38014B2AFF44DA36AD0C44993A444E4ED83E38F18E98B8FB86C4DDA22'
$tdUrl = 'https://registry.npmjs.org/@prebuilt-tdlib/win32-x64/-/win32-x64-0.1008070.0.tgz'
$tdSha512 = 'BFC64B0821FC12C8B547350E5D76AC0A88A4813C87D5E1AC0A540CF104A776A9DDE18F1AD7CCB40C2EAF4E19B23D0C9E2DF4DC5B4085D8CBB23686AB1D7CC603'

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("tmplayer-natives-" + [guid]::NewGuid())
New-Item -ItemType Directory $tmp | Out-Null
try {
    $jar = Join-Path $tmp 'mpv.zip'
    Invoke-WebRequest $mpvUrl -OutFile $jar @again
    if ((Get-FileHash $jar -Algorithm SHA256).Hash -ne $mpvSha256) { throw 'libmpv: the download does not match its pinned hash' }
    $zip = [IO.Compression.ZipFile]::OpenRead($jar)
    try {
        foreach ($e in $zip.Entries) {
            # mediampv.dll is the Java bridge; nothing here needs it.
            if ($e.Name -like '*.dll' -and $e.Name -ne 'mediampv.dll') {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($e, (Join-Path $Out $e.Name), $true)
            }
        }
    } finally { $zip.Dispose() }

    $tgz = Join-Path $tmp 'td.tgz'
    Invoke-WebRequest $tdUrl -OutFile $tgz @again
    $hash = (Get-FileHash $tgz -Algorithm SHA512).Hash
    if ($hash -ne $tdSha512) { throw "TDLib: the download does not match its pinned hash ($hash)" }
    & "$env:SystemRoot\System32\tar.exe" -xzf $tgz -C $tmp
    Get-ChildItem (Join-Path $tmp 'package') -Recurse -Filter *.dll | Copy-Item -Destination $Out -Force
} finally { Remove-Item -Recurse -Force $tmp }
"{0} libraries in {1}" -f (Get-ChildItem $Out -Filter *.dll).Count, $Out

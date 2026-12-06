param(
    [string]$Archive
)

$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 does not load the zip types on its own; PowerShell 7 does.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$app = Join-Path $PSScriptRoot '../app'
$filename = 'platform-tools_r36.0.2-win.zip'
$expectedSha256 = 'b024d4f319d6ad3004de1ba7b96a5c7c5f3512e8b14126308d598b4ab93dcead'

if (-not $Archive) {
    $cache = Join-Path $app 'target/adb-download'
    [void][IO.Directory]::CreateDirectory($cache)
    $Archive = Join-Path $cache $filename
    if (-not (Test-Path -LiteralPath $Archive -PathType Leaf)) {
        $pending = Join-Path $cache "$filename.$([guid]::NewGuid()).pending"
        try {
            Invoke-WebRequest -Uri "https://dl.google.com/android/repository/$filename" -OutFile $pending -TimeoutSec 60
            $actual = (Get-FileHash -LiteralPath $pending -Algorithm SHA256).Hash
            if ($actual -ne $expectedSha256) {
                throw "Unexpected SHA-256 for ${filename}: $actual (expected $expectedSha256)"
            }
            Move-Item -LiteralPath $pending -Destination $Archive
        } finally {
            if (Test-Path -LiteralPath $pending) {
                Remove-Item -LiteralPath $pending
            }
        }
    }
}

$Archive = (Resolve-Path -LiteralPath $Archive).Path
$actual = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash
if ($actual -ne $expectedSha256) {
    throw "Unexpected SHA-256 for ${Archive}: $actual (expected $expectedSha256)"
}

$assets = Join-Path $app 'Assets/adb'
[void][IO.Directory]::CreateDirectory($assets)
$zip = [IO.Compression.ZipFile]::OpenRead($Archive)
try {
    foreach ($name in @('adb.exe', 'AdbWinApi.dll', 'AdbWinUsbApi.dll', 'NOTICE.txt', 'source.properties')) {
        $entry = $zip.GetEntry("platform-tools/$name")
        if (-not $entry) { throw "Missing $name in $filename" }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $assets $name), $true)
    }
} finally {
    $zip.Dispose()
}

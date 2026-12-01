# Rebuilds app/Assets/helper/InstallHelper.dex from docs/InstallHelper.java.
# Requires a JDK and an Android SDK with Build-Tools (d8) and one platform jar.
param(
    [string]$Sdk,
    [string]$BuildTools,
    [string]$Platform
)

$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '..'
$source = Join-Path $root 'docs/InstallHelper.java'
$destination = Join-Path $root 'app/Assets/helper/InstallHelper.dex'

if (-not $Sdk) {
    $candidates = @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT,
        (Join-Path $env:LOCALAPPDATA 'Android\Sdk'), 'C:\Android\Sdk')
    $Sdk = $candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Container) } | Select-Object -First 1
}
if (-not $Sdk -or -not (Test-Path -LiteralPath $Sdk -PathType Container)) {
    throw 'No Android SDK found. Pass -Sdk <path>.'
}

# -BuildTools and -Platform take a version ('35.0.0', 'android-35') as readily
# as a directory, so the README can quote a command that fits on one line.
if ($BuildTools -and $BuildTools -notmatch '[\\/]') {
    $BuildTools = Join-Path (Join-Path $Sdk 'build-tools') $BuildTools
}
if ($Platform -and $Platform -notmatch '[\\/]') {
    $Platform = Join-Path (Join-Path $Sdk 'platforms') $Platform
}

if (-not $BuildTools) {
    # Newest version first, and a release ahead of its own release candidates.
    # Sorting the names as text would put 9.0.0 above 35.0.0 and 35.0.0-rc1
    # above 35.0.0.
    $BuildTools = Get-ChildItem -LiteralPath (Join-Path $Sdk 'build-tools') -Directory |
        Where-Object { $_.Name -match '^\d+(\.\d+)+(-.+)?$' } |
        Sort-Object -Property @(
            @{ Expression = { [version](($_.Name -split '-')[0]) }; Descending = $true },
            @{ Expression = { $_.Name -notmatch '-' }; Descending = $true }
        ) | Select-Object -First 1 -ExpandProperty FullName
}
$d8 = Join-Path $BuildTools 'd8.bat'
if (-not (Test-Path -LiteralPath $d8 -PathType Leaf)) { throw "Missing d8 in $BuildTools" }

if (-not $Platform) {
    # The head unit runs Android 12; any equal or newer platform jar is usable.
    $Platform = Get-ChildItem -LiteralPath (Join-Path $Sdk 'platforms') -Directory |
        Where-Object { $_.Name -match '^android-\d+$' } |
        Sort-Object { [int](($_.Name -split '-')[-1]) } |
        Where-Object { [int](($_.Name -split '-')[-1]) -ge 31 } |
        Select-Object -First 1 -ExpandProperty FullName
}
$jar = Join-Path $Platform 'android.jar'
if (-not (Test-Path -LiteralPath $jar -PathType Leaf)) { throw "Missing android.jar in $Platform" }

$work = Join-Path ([IO.Path]::GetTempPath()) ("mazda-ez6-helper-" + [guid]::NewGuid().ToString('N'))
$classes = Join-Path $work 'classes'
$dex = Join-Path $work 'dex'
[void][IO.Directory]::CreateDirectory($classes)
[void][IO.Directory]::CreateDirectory($dex)
try {
    & javac --release 8 -Xlint:-options -cp $jar -d $classes $source
    if ($LASTEXITCODE -ne 0) { throw 'javac failed' }

    # Every generated class belongs on the command line, including the
    # anonymous inner classes javac names Outer$1.class. The array cast
    # matters: splatting a single path as a string passes it letter by letter.
    $inputs = @(Get-ChildItem -LiteralPath $classes -Filter '*.class' -File |
        Select-Object -ExpandProperty FullName)
    & cmd.exe /c $d8 --release --lib $jar --min-api 29 --output $dex @inputs
    if ($LASTEXITCODE -ne 0) { throw 'd8 failed' }

    $built = Join-Path $dex 'classes.dex'
    if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw 'd8 produced no classes.dex' }
    Copy-Item -LiteralPath $built -Destination $destination -Force
    # The bytes of a dex belong to the toolchain that made them, so a rebuild
    # that differs from the committed file can be read without guessing which
    # d8 wrote it.
    Write-Output ('Built {0} ({1} bytes) with d8 from build-tools {2} and platform {3}' -f `
        $destination,
        (Get-Item -LiteralPath $destination).Length,
        (Split-Path -Leaf $BuildTools),
        (Split-Path -Leaf $Platform))
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

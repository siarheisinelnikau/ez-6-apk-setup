# Signs a release executable for the in-app updater and writes <exe>.sig.
#
# The signature is ECDSA P-256 over SHA-256 of a short statement naming the
# version, the asset and the SHA-256 of the executable, so a signed build can
# neither be swapped for another file nor republished as a newer version. The
# updater refuses a release without a signature that verifies against the
# public key it was built with (see scripts/new-update-key.ps1).
param(
    [Parameter(Mandatory)]
    [string]$Executable,
    [Parameter(Mandatory)]
    [string]$Version,
    # The 96-byte private key as hex, as new-update-key.ps1 writes it.
    [string]$PrivateKey = $env:MAZDA_EZ6_UPDATE_SIGNING_KEY,
    # When given, the private key has to belong to it: a secret and a variable
    # that do not match would publish releases no build can install.
    [string]$PublicKey = $env:MAZDA_EZ6_UPDATE_KEY
)

$ErrorActionPreference = 'Stop'

function ConvertFrom-Hex([string]$Text, [int]$Length, [string]$Name) {
    $Text = $Text.Trim()
    if ($Text -notmatch "^[0-9a-fA-F]{$($Length * 2)}$") {
        throw "$Name must be $Length bytes of hexadecimal"
    }
    [byte[]]@(for ($i = 0; $i -lt $Text.Length; $i += 2) {
        [Convert]::ToByte($Text.Substring($i, 2), 16)
    })
}

function ConvertTo-Hex([byte[]]$Bytes) {
    -join ($Bytes | ForEach-Object { $_.ToString('x2') })
}

if (-not $PrivateKey) { throw 'Set MAZDA_EZ6_UPDATE_SIGNING_KEY or pass -PrivateKey' }
$key = ConvertFrom-Hex $PrivateKey 96 'The private key'
$point = [Security.Cryptography.ECPoint]::new()
$point.X = [byte[]]$key[32..63]
$point.Y = [byte[]]$key[64..95]
$parameters = [Security.Cryptography.ECParameters]::new()
$parameters.Curve = [Security.Cryptography.ECCurve+NamedCurves]::nistP256
$parameters.D = [byte[]]$key[0..31]
$parameters.Q = $point

if ($PublicKey) {
    $expected = ConvertFrom-Hex $PublicKey 64 'The public key'
    if ((ConvertTo-Hex $expected) -ne (ConvertTo-Hex ([byte[]]$key[32..95]))) {
        throw 'The signing key does not belong to MAZDA_EZ6_UPDATE_KEY'
    }
}

$Executable = (Resolve-Path -LiteralPath $Executable).Path
$asset = Split-Path -Leaf $Executable
$hash = (Get-FileHash -LiteralPath $Executable -Algorithm SHA256).Hash.ToLowerInvariant()
# Kept byte for byte in step with `signature::statement` in app/src/updates.
$statement = [Text.Encoding]::UTF8.GetBytes(
    "EZ6APKSetup update`nversion=$Version`nasset=$asset`nsha256=$hash`n")

$ecdsa = [Security.Cryptography.ECDsa]::Create($parameters)
try {
    # IEEE P1363 form: r || s, 64 bytes, which is what CNG verifies.
    $signature = $ecdsa.SignData($statement, [Security.Cryptography.HashAlgorithmName]::SHA256)
    if (-not $ecdsa.VerifyData($statement, $signature, [Security.Cryptography.HashAlgorithmName]::SHA256)) {
        throw 'The signature does not verify'
    }
} finally {
    $ecdsa.Dispose()
}

$output = "$Executable.sig"
[IO.File]::WriteAllText($output, (ConvertTo-Hex $signature) + "`n", [Text.Encoding]::ASCII)
Write-Output "Signed $asset as v$Version -> $output"

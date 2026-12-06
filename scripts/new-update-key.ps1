# Creates the key pair the in-app updater checks releases against.
#
# The private key is written to -PrivateKeyPath and printed nowhere: store it as
# the GitHub Actions secret MAZDA_EZ6_UPDATE_SIGNING_KEY and keep the file
# offline. The public key printed at the end goes into the Actions variable
# MAZDA_EZ6_UPDATE_KEY, which is built into the executable. A build without the
# variable never offers an update, because it has nothing to check one against.
param(
    [Parameter(Mandatory)]
    [string]$PrivateKeyPath
)

$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $PrivateKeyPath) {
    throw "$PrivateKeyPath already exists; a new key would orphan every build that trusts the old one"
}

function ConvertTo-Hex([byte[]]$Bytes) {
    -join ($Bytes | ForEach-Object { $_.ToString('x2') })
}

$ecdsa = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
try {
    $parameters = $ecdsa.ExportParameters($true)
    # D || X || Y: the private scalar and the public point, 96 bytes as hex.
    $private = ConvertTo-Hex ([byte[]]($parameters.D + $parameters.Q.X + $parameters.Q.Y))
    [IO.File]::WriteAllText($PrivateKeyPath, $private, [Text.Encoding]::ASCII)
    Write-Output 'Public key for the MAZDA_EZ6_UPDATE_KEY variable:'
    Write-Output (ConvertTo-Hex ([byte[]]($parameters.Q.X + $parameters.Q.Y)))
} finally {
    $ecdsa.Dispose()
}

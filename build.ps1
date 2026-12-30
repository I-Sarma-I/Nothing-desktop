param(
    [switch]$HardwareTest,
    [switch]$VerifyAncWrite,
    [switch]$DirectCargo,
    [switch]$AllowLockfileUpdate
)

$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    if (!$DirectCargo -and $env:GITHUB_ACTIONS -ne 'true') {
        $proxy = 'socks5h://127.0.0.1:10808'
        $env:CARGO_HTTP_PROXY = $proxy
        $env:HTTPS_PROXY = $proxy
        $env:HTTP_PROXY = $proxy
    }
    $buildArgs = @('build', '--release')
    if (!$AllowLockfileUpdate) { $buildArgs += '--locked' }
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) { throw 'Rust release build failed.' }

    $output = Join-Path $PSScriptRoot 'artifacts/Nothing.Desktop'
    New-Item -ItemType Directory -Force $output | Out-Null
    Copy-Item -LiteralPath 'target/release/nothing-desktop.exe' -Destination (Join-Path $output 'Nothing.Desktop.exe') -Force
    Copy-Item -LiteralPath 'assets/OFL.txt' -Destination (Join-Path $output 'OFL.txt') -Force

    if ($VerifyAncWrite) {
        & (Join-Path $output 'Nothing.Desktop.exe') --verify-anc-write
        if ($LASTEXITCODE -ne 0) { throw 'Read-back-verified ANC write failed.' }
    } elseif ($HardwareTest) {
        & (Join-Path $output 'Nothing.Desktop.exe') --hardware
        if ($LASTEXITCODE -ne 0) { throw 'Read-only hardware check failed.' }
    }

    Write-Host 'Ready: artifacts/Nothing.Desktop/Nothing.Desktop.exe'
}
finally {
    Pop-Location
}

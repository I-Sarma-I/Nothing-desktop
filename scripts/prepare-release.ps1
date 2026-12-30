param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^\d+\.\d+\.\d+$')]
    [string]$Version
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Push-Location $root
try {
    $manifestPath = Join-Path $root 'Cargo.toml'
    $manifest = [System.IO.File]::ReadAllText($manifestPath)
    $versionLine = [System.Text.RegularExpressions.Regex]::new('(?m)^version = "[^"]+"$')
    $manifest = $versionLine.Replace($manifest, ('version = "' + $Version + '"'), 1)
    [System.IO.File]::WriteAllText($manifestPath, $manifest, [System.Text.UTF8Encoding]::new($false))

    & (Join-Path $root 'build.ps1') -AllowLockfileUpdate
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }

    $output = Join-Path $root 'artifacts/release/win-x64'
    $archive = Join-Path $root "artifacts/Nothing.Desktop-$Version-win-x64.zip"
    New-Item -ItemType Directory -Force $output | Out-Null
    Copy-Item -LiteralPath 'artifacts/Nothing.Desktop/Nothing.Desktop.exe' -Destination (Join-Path $output 'Nothing.Desktop.exe') -Force
    Copy-Item -LiteralPath 'assets/OFL.txt' -Destination (Join-Path $output 'OFL.txt') -Force
    Copy-Item -LiteralPath 'LICENSE', 'README.md' -Destination $output -Force
    Compress-Archive -Path (Join-Path $output '*') -DestinationPath $archive -Force
    Write-Host "Packaged: $archive"
}
finally {
    Pop-Location
}

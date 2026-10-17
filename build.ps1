$ErrorActionPreference = 'Stop'

Push-Location -LiteralPath $PSScriptRoot
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) {
        throw "Release build failed (exit code $LASTEXITCODE)."
    }

    $metadataJson = cargo metadata --format-version 1 --no-deps --locked --offline
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not locate the Cargo build output.'
    }
    $metadata = $metadataJson | ConvertFrom-Json
    $executable = Join-Path $metadata.target_directory 'release\zzz-fetcher.exe'
    $destination = Join-Path $PSScriptRoot 'zzz-fetcher.exe'
    Copy-Item -LiteralPath $executable -Destination $destination -Force
    Write-Host "Built $destination"
}
finally {
    Pop-Location
}

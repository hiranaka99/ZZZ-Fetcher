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
    $destination = Join-Path $PSScriptRoot 'ZZZ-Fetcher.exe'
    Copy-Item -LiteralPath $executable -Destination $destination -Force
    # Windows retains existing casing on overwrite; a distinct intermediate name
    # makes the branding change reliable even when upgrading the old binary.
    $temporaryName = '.ZZZ-Fetcher-' + [guid]::NewGuid().ToString('N') + '.exe'
    Rename-Item -LiteralPath $destination -NewName $temporaryName
    Rename-Item -LiteralPath (Join-Path $PSScriptRoot $temporaryName) -NewName 'ZZZ-Fetcher.exe'
    Write-Host "Built $destination"
}
finally {
    Pop-Location
}

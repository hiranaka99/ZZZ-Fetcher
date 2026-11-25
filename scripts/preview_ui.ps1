param([switch]$NoBuild)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $projectRoot
try {
    if (-not $NoBuild) {
        cargo build --locked --offline --features ui-review
        if ($LASTEXITCODE -ne 0) { throw 'UI preview build failed.' }
    }
    $reviewRoot = Join-Path $projectRoot '.impeccable\review\usability'
    New-Item -ItemType Directory -Path $reviewRoot -Force | Out-Null
    $cases = @(
        @{Name='desktop-first-run';State='first-run';Size='1120x760';Zoom='1'},
        @{Name='desktop-idle';State='idle';Size='1120x760';Zoom='1'},
        @{Name='desktop-login';State='login';Size='1120x760';Zoom='1'},
        @{Name='desktop-capturing';State='capturing';Size='1120x760';Zoom='1'},
        @{Name='desktop-arriving';State='arriving';Size='1120x760';Zoom='1'},
        @{Name='desktop-success';State='success';Size='1120x760';Zoom='1'},
        @{Name='desktop-partial';State='partial';Size='1120x760';Zoom='1'},
        @{Name='desktop-error';State='error';Size='1120x760';Zoom='1'},
        @{Name='narrow-capturing';State='capturing';Size='920x680';Zoom='1'},
        @{Name='compact-first-run';State='first-run';Size='760x640';Zoom='1'},
        @{Name='compact-idle';State='idle';Size='760x640';Zoom='1'},
        @{Name='compact-capturing';State='capturing';Size='760x640';Zoom='1'},
        @{Name='compact-success';State='notes';Size='760x640';Zoom='1'},
        @{Name='compact-settings';State='settings';Size='760x640';Zoom='1'},
        @{Name='compact-error';State='error';Size='760x640';Zoom='1'},
        @{Name='desktop-zoom';State='long-path';Size='1120x760';Zoom='1.5'}
    )
    $conversion = @'
from PIL import Image
import sys
Image.open(sys.argv[1]).save(sys.argv[2])
'@
    $env:__COMPAT_LAYER = 'RunAsInvoker'
    try {
        foreach ($case in $cases) {
            $ppm = Join-Path $reviewRoot ($case.Name + '.ppm')
            $png = Join-Path $reviewRoot ($case.Name + '.png')
            $env:ZZZ_FETCHER_REVIEW_IMAGE = $ppm
            $env:ZZZ_FETCHER_REVIEW_STATE = $case.State
            $env:ZZZ_FETCHER_REVIEW_SIZE = $case.Size
            $env:ZZZ_FETCHER_REVIEW_ZOOM = $case.Zoom
            $process = Start-Process -FilePath (Join-Path $projectRoot 'target\debug\zzz-fetcher.exe') -ArgumentList '--gui' -WindowStyle Hidden -PassThru -Wait
            if ($process.ExitCode -ne 0) { throw "UI preview failed: $($case.Name)" }
            python -c $conversion $ppm $png
            if ($LASTEXITCODE -ne 0) { throw "Preview conversion failed: $($case.Name)" }
            Remove-Item -LiteralPath $ppm
        }
    } finally {
        Remove-Item Env:\__COMPAT_LAYER,Env:\ZZZ_FETCHER_REVIEW_IMAGE,Env:\ZZZ_FETCHER_REVIEW_STATE,Env:\ZZZ_FETCHER_REVIEW_SIZE,Env:\ZZZ_FETCHER_REVIEW_ZOOM -ErrorAction SilentlyContinue
    }
    Write-Host "Native renderer previews: $reviewRoot"
} finally { Pop-Location }

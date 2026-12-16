# PowerShell 7. Build from source in a fresh directory, never zip the user's live install.
$ErrorActionPreference = 'Stop'
$stage = $null
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read Cargo metadata.' }
    $version = ($metadata.packages | Where-Object name -eq 'folio').version
    if ($version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Expected a stable X.Y.Z package version.' }

    & ./scripts/fetch-pdfium.ps1
    $stage = (New-Item -ItemType Directory -Path "target/package-$([guid]::NewGuid())").FullName
    $folder = Join-Path $stage 'Folio Flow'
    & ./scripts/build-windows.ps1 -OutputDirectory $folder
    $info = (Get-Item -LiteralPath (Join-Path $folder 'Folio Flow.exe')).VersionInfo
    if ($info.ProductVersion -ne $version -or $info.FileVersion -ne $version) {
        throw "Executable version does not match Cargo.toml ($version)."
    }

    $name = "Folio-Flow-v$version-Windows-x64.zip"
    $zip = Join-Path $stage $name
    Compress-Archive -LiteralPath $folder -DestinationPath $zip
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
    New-Item -ItemType Directory -Force -Path dist | Out-Null
    Move-Item -LiteralPath $zip, "$zip.sha256" -Destination dist -Force
    Write-Host "Ready: dist/$name and dist/$name.sha256"
} finally {
    if ($stage -and (Test-Path -LiteralPath $stage)) { Remove-Item -LiteralPath $stage -Recurse -Force }
    Pop-Location
}

<#
.SYNOPSIS
  Builds the release executable and collects the portable package in dist.
#>
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$flags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location $root
try {
    # Panic messages hold source paths. Shorten them, so the program does not carry this computer's folders.
    $cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$(rustc --print sysroot)=rust", "--remap-path-prefix=$cargo=cargo", "--remap-path-prefix=$root=taskdesk" -join [char]0x1f
    cargo build --release
    if ($LASTEXITCODE) { throw 'The build failed.' }
    $version = [regex]::Match((Get-Content -Raw Cargo.toml), '(?m)^version = "([^"]+)"').Groups[1].Value
    $name = "TaskDesk-$version-win-x64"
    $folder = Join-Path $root "dist\$name"
    New-Item -ItemType Directory -Force -Path "$folder\docs\images" | Out-Null
    Copy-Item target\release\taskdesk.exe, tools\Install-TaskDesk.ps1, LICENSE, THIRD_PARTY_NOTICES.md $folder -Force
    Copy-Item docs\USER-GUIDE*.md, docs\CLI.md, docs\AI-INTEGRATION*.md "$folder\docs" -Force
    Copy-Item docs\images\lang-*.svg "$folder\docs\images" -Force
    Compress-Archive -Path "$folder\*" -DestinationPath "$folder.zip" -Force
    Get-FileHash "$folder.zip", "$folder\taskdesk.exe" -Algorithm SHA256 |
        ForEach-Object { '{0}  {1}' -f $_.Hash.ToLower(), (Split-Path $_.Path -Leaf) } |
        Set-Content -Encoding ascii "$root\dist\SHA256SUMS.txt"
    Get-ChildItem "$root\dist" -Recurse -File | Select-Object @{ n = 'KiB'; e = { [int]($_.Length / 1KB) } }, FullName
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags
    Pop-Location
}

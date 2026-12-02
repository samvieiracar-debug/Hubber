[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot '..\Cargo.toml'
$flagsAnteriores = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $perfil = [Environment]::GetFolderPath('UserProfile')
    if (-not $perfil) { throw 'O caminho do perfil Windows está indisponível.' }
    $remap = "--remap-path-prefix=$perfil=/build-user"
    $env:CARGO_ENCODED_RUSTFLAGS = (@($flagsAnteriores, $remap) | Where-Object { $_ }) -join [char]31
    & cargo build --release --locked --manifest-path $manifest
    if ($LASTEXITCODE -ne 0) { throw "A compilação terminou com código $LASTEXITCODE." }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $flagsAnteriores
}

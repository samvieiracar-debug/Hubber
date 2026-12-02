[CmdletBinding()]
param(
    [string]$Executavel = (Join-Path $PSScriptRoot '..\..\Hub de Projetos.exe'),
    [string]$PastaDeVersoes = (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Hub de Projetos'),
    [string]$Compilador = 'ISCC.exe',
    [string]$ClienteGoogleDesktop,
    [guid]$AplicativoAzure = [guid]::Empty,
    [guid]$LocatarioAzure = [guid]::Empty
)

$ErrorActionPreference = 'Stop'
$manifesto = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\Cargo.toml') -Raw
$versao = [regex]::Match($manifesto, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$').Groups[1].Value
if (-not $versao) { throw 'Versão numérica ausente no Cargo.toml.' }

$binario = Get-Item -LiteralPath $Executavel
$origem = $binario.FullName
if ($binario.VersionInfo.ProductVersion -notin @($versao, "$versao.0")) {
    throw "O executável informa versão '$($binario.VersionInfo.ProductVersion)'. Compile a versão $versao antes de empacotar."
}
$iscc = (Get-Command -Name $Compilador -CommandType Application -ErrorAction Stop).Source
$destino = (New-Item -ItemType Directory -Path (Join-Path $PastaDeVersoes "v$versao") -Force).FullName
$temporario = (New-Item -ItemType Directory -Path (Join-Path $destino ('.build-' + [guid]::NewGuid().ToString('N')))).FullName
$nome = "Hub-de-Projetos-Setup-$versao.exe"
$pacote = Join-Path $temporario $nome
$registro = Join-Path $temporario 'oauth-apps.json'

try {
    $opcoes = @()
    $apps = @{}
    if ($ClienteGoogleDesktop) {
        $cliente = (Get-Content -LiteralPath $ClienteGoogleDesktop -Raw | ConvertFrom-Json).installed
        if ($cliente.client_id -notmatch '^[a-zA-Z0-9._-]+\.apps\.googleusercontent\.com$' -or -not $cliente.client_secret) { throw 'Informe o JSON do aplicativo OAuth desktop do Google.' }
        $apps.google = @{client_id = [string]$cliente.client_id; client_secret = [string]$cliente.client_secret}
    }
    if ($AplicativoAzure -ne [guid]::Empty) { $apps.azure = $AplicativoAzure.ToString() }
    if ($LocatarioAzure -ne [guid]::Empty) {
        if ($AplicativoAzure -eq [guid]::Empty) { throw 'Informe o aplicativo Azure junto ao locatário.' }
        $apps.azure_tenant = $LocatarioAzure.ToString()
    }
    if ($apps.Count) {
        [IO.File]::WriteAllText($registro, ($apps | ConvertTo-Json -Compress))
        $opcoes += "/DHubOAuthApps=$registro"
    }
    & $iscc /Qp "/DHubVersion=$versao" "/DHubBinary=$origem" "/DBuildDir=$temporario" @opcoes (Join-Path $PSScriptRoot 'Hub.iss')
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup terminou com código $LASTEXITCODE." }
    $arquivoFinal = Join-Path $destino $nome
    if (Test-Path -LiteralPath $arquivoFinal) {
        [IO.File]::Replace($pacote, $arquivoFinal, [System.Management.Automation.Language.NullString]::Value)
    } else {
        [IO.File]::Move($pacote, $arquivoFinal)
    }
    Get-Item -LiteralPath $arquivoFinal
} finally {
    if (Test-Path -LiteralPath $registro) { Remove-Item -LiteralPath $registro }
    if (Test-Path -LiteralPath $pacote) { Remove-Item -LiteralPath $pacote }
    if ((Get-ChildItem -LiteralPath $temporario -Force | Measure-Object).Count -eq 0) {
        Remove-Item -LiteralPath $temporario
    }
}

[CmdletBinding()]
param([Parameter(Mandatory)][string]$Instalador)

$ErrorActionPreference = 'Stop'
$arquivo = Get-Item -LiteralPath $Instalador
$nome = [regex]::Match($arquivo.Name, '^Hub-de-Projetos-Setup-(\d+\.\d+\.\d+)\.exe$')
if (!$nome.Success -or $arquivo.Length -le 0 -or $arquivo.Length -gt 128MB) {
    throw 'Informe um instalador do Hub gerado por empacotar.ps1.'
}
$versao = $nome.Groups[1].Value
$meta = $arquivo.VersionInfo
$versaoDoArquivo = @($meta.FileMajorPart, $meta.FileMinorPart, $meta.FileBuildPart, $meta.FilePrivatePart) -join '.'
if ($versaoDoArquivo -ne "$versao.0") {
    throw 'A versão do arquivo difere do nome do instalador.'
}
$dados = [ordered]@{
    tag_name = "v$versao"
    draft = $false
    prerelease = $false
    assets = @([ordered]@{
        name = $arquivo.Name
        state = 'uploaded'
        size = $arquivo.Length
        digest = 'sha256:' + (Get-FileHash -LiteralPath $arquivo.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        browser_download_url = "https://github.com/samvieiracar-debug/Hubber/releases/download/v$versao/$($arquivo.Name)"
    })
}
$destino = Join-Path $arquivo.DirectoryName 'hub-update.json'
[IO.File]::WriteAllText($destino, ($dados | ConvertTo-Json -Depth 5))
Get-Item -LiteralPath $destino

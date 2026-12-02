[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Executavel,
    [Parameter(Mandatory)][string]$Versao,
    [Parameter(Mandatory)][string]$Compilador,
    [string]$ExecutavelLegado,
    [string]$PastaDeEnsaios = [IO.Path]::GetTempPath()
)

$ErrorActionPreference = 'Stop'
if ($Versao -notmatch '^\d+\.\d+\.\d+$' -or [version]$Versao -le [version]'0.0.1') {
    throw 'Informe uma versão numérica superior à versão de ensaio 0.0.1.'
}
$iscc = (Get-Command $Compilador -CommandType Application).Source
$binary = (Get-Item -LiteralPath $Executavel).FullName
$legacy = if ($ExecutavelLegado) { (Get-Item -LiteralPath $ExecutavelLegado).FullName } else { $binary }
$python = (Get-Command python -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$id = 'HubProjetos.Ensaio.' + [guid]::NewGuid().ToString('N')
$root = (New-Item -ItemType Directory -Path (Join-Path $PastaDeEnsaios $id)).FullName
$reg = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\${id}_is1"
$desktop = (New-Item -ItemType Directory -Path (Join-Path $root 'Desktop')).FullName
$shortcut = Join-Path $desktop 'Hub de Projetos.lnk'
$programDefault = Join-Path $root 'Programs\Hub de Projetos'
$program = Join-Path $root 'Aplicativo escolhido\Hub de Projetos'
$data = Join-Path $root 'Dados pessoais'
$relocated = Join-Path $root 'Dados transferidos'
$projects = Join-Path $root 'Fichas e projetos'
$fresh = Join-Path $root 'Novo núcleo de dados'
$freshProjects = Join-Path $root 'Novos projetos'
$shell = New-Object -ComObject WScript.Shell

function Build-Package([string]$Version, [string]$Payload) {
    & $iscc /Qp "/DTestRoot=$root" "/DTestId=$id" "/DHubVersion=$Version" "/DHubBinary=$Payload" "/DBuildDir=$root" (Join-Path $PSScriptRoot 'Hub.iss')
    if ($LASTEXITCODE -ne 0) { throw "Falha ao compilar $Version." }
    return Join-Path $root "Hub-de-Projetos-Setup-$Version.exe"
}

function Invoke-Package([string]$Path, [string]$Stage, [string[]]$Options, [switch]$ExpectFailure) {
    $log = Join-Path $root "$Stage.log"
    $argsList = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="{0}"' -f $log)) + @($Options | Where-Object { $_ })
    $process = Start-Process -FilePath $Path -ArgumentList $argsList -WindowStyle Hidden -PassThru -Wait
    if (($process.ExitCode -ne 0) -ne $ExpectFailure.IsPresent) {
        throw "$Stage terminou com código $($process.ExitCode). Consulte $log."
    }
}

function Check-Version([string]$Expected, [string]$Directory) {
    $installedBinary = Join-Path $Directory 'Hub de Projetos.exe'
    $uninstaller = Join-Path $Directory 'unins000.exe'
    $registration = Get-ItemProperty -LiteralPath $reg
    if ($registration.DisplayVersion -ne $Expected) { throw 'Versão incorreta no registro.' }
    if ($registration.UninstallString -notlike "*$uninstaller*") { throw 'Registro de desinstalação incorreto.' }
    if ($registration.DisplayIcon.Trim('"') -ne $installedBinary) { throw 'Ícone incorreto no registro de aplicativos instalados.' }
    $link = $shell.CreateShortcut($shortcut)
    if ($link.TargetPath -ne $installedBinary) { throw 'Destino incorreto no atalho de Área de Trabalho.' }
    $installedIcon = Join-Path $Directory 'hub.ico'
    if ($link.IconLocation -notlike "$installedIcon,*") { throw 'O atalho de Área de Trabalho perdeu o ícone do Hub.' }
    if ((Get-FileHash -LiteralPath $installedIcon).Hash -ne (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot '..\assets\hub.ico')).Hash) { throw 'O ícone instalado diverge do original.' }
    $removeLink = Join-Path $root 'Menu\Desinstalar Hub de Projetos.lnk'
    if ($shell.CreateShortcut($removeLink).TargetPath -ne $uninstaller) { throw 'Destino incorreto no atalho do desinstalador.' }
    if (-not (Test-Path -LiteralPath $uninstaller)) { throw 'Desinstalador ausente.' }
}

$prior = Build-Package '0.0.1' $binary
$current = Build-Package $Versao $binary
$portable = Join-Path $root 'Hub de Projetos.exe'
Copy-Item -LiteralPath $legacy -Destination $portable
$installedBinary = Join-Path $program 'Hub de Projetos.exe'
$uninstaller = Join-Path $program 'unins000.exe'
$chooseProgram = '/DIR="{0}"' -f $program

function Invoke-Hub([string]$Exe, [string[]]$Arguments) {
    $info = [Diagnostics.ProcessStartInfo]::new($Exe)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    foreach ($item in (@('--data-dir', $data) + $Arguments)) { $info.ArgumentList.Add($item) }
    $process = [Diagnostics.Process]::Start($info)
    try {
        $output = $process.StandardOutput.ReadToEndAsync()
        if (-not $process.WaitForExit(25000)) {
            $process.Kill()
            throw "O Hub de ensaio não respondeu a $Arguments em 25 s."
        }
        if ($process.ExitCode -ne 0) { throw "Falha do Hub de ensaio em $Arguments, código $($process.ExitCode)." }
        return $output.GetAwaiter().GetResult().TrimEnd()
    } finally { $process.Dispose() }
}

function Read-Profile {
    $ini = Join-Path $root ([guid]::NewGuid().ToString('N') + '.ini')
    $null = Invoke-Hub $binary @('--instalador-consultar', $ini)
    $values = @{}
    foreach ($line in [IO.File]::ReadAllLines($ini)) {
        if ($line -match '^([A-Za-z]+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
    }
    foreach ($key in @('HasProfile','DataDir','FreshDataDir','ProjectsRoot')) {
        if (-not $values.ContainsKey($key)) { throw "Campo $key ausente na consulta." }
    }
    return $values
}

function Check-Folders([string]$ExpectedData, [string]$ExpectedProjects) {
    $prefs = Read-Profile
    if ($prefs.HasProfile -ne '1' -or $prefs.DataDir -ne $ExpectedData -or $prefs.ProjectsRoot -ne $ExpectedProjects) {
        throw "Pastas divergentes. Banco em '$($prefs.DataDir)' e projetos em '$($prefs.ProjectsRoot)'."
    }
    @'
import json
from pathlib import Path
import sqlite3
import sys

data, projects = map(Path, sys.argv[1:])
with sqlite3.connect((data / "hub.sqlite3").resolve().as_uri() + "?mode=ro", uri=True) as db:
    row = db.execute("SELECT value FROM settings WHERE key='preferences'").fetchone()
    assert row and Path(json.loads(row[0])["projects_root"]) == projects
'@ | & $python -X utf8 - $ExpectedData $ExpectedProjects
    if ($LASTEXITCODE -ne 0) { throw 'A sugestão da pasta de novos projetos não foi efetivada no banco.' }
}

function Check-List([string]$Exe, [string]$Id) {
    $listing = Invoke-Hub $Exe @('--verificar')
    $expected = if ($Id) { "$Id`tFicha de ensaio" } else { '' }
    if ([string]$listing -cne $expected) { throw "Lista de projetos divergente. Esperado '$expected', recebido '$listing'." }
}

function Fixture([string]$Directory, [string]$Id, [switch]$Create) {
    $db = Join-Path $Directory 'hub.sqlite3'
    $mode = if ($Create) { 'rw' } else { 'ro' }
    @'
import json
from contextlib import closing
from pathlib import Path
import sqlite3
import sys

path, project, mode = sys.argv[1:]
data = json.dumps({"project": {"name": "Ficha de ensaio"}}, sort_keys=True)
record = (project, "Ficha de ensaio", 7, data)
event = (project, "ensaio", "Primeira tarefa", "2026-01-01T00:00:00Z", 7)
with closing(sqlite3.connect(Path(path).resolve().as_uri() + "?mode=" + mode, uri=True)) as db:
    if mode == "rw":
        with db:
            db.execute("INSERT INTO projects(id,name,revision,data) VALUES (?,?,?,?)", record)
            db.execute("INSERT INTO history(project_id,actor,description,timestamp,revision) VALUES (?,?,?,?,?)", event)
    assert db.execute("SELECT id,name,revision,data FROM projects ORDER BY id").fetchall() == [record]
    assert db.execute("SELECT project_id,actor,description,timestamp,revision FROM history ORDER BY id").fetchall() == [event]
    assert db.execute("PRAGMA quick_check").fetchone() == ("ok",)
'@ | & $python -X utf8 - $db $Id $mode
    if ($LASTEXITCODE -ne 0) { throw "A ficha, o histórico ou a integridade do banco divergiram em '$db'." }
}

try {
    $defaults = Read-Profile
    if ($defaults.HasProfile -ne '0' -or $defaults.DataDir -ne $data -or -not $defaults.ProjectsRoot -or (Test-Path -LiteralPath $data)) {
        throw 'A consulta inicial não apresentou sugestões automáticas sem criar o perfil.'
    }
    Invoke-Package $current 'instalacao-limpa'
    Check-Version $Versao $programDefault
    Check-List (Join-Path $programDefault 'Hub de Projetos.exe') ''
    Check-Folders $data $defaults.ProjectsRoot
    Invoke-Package (Join-Path $programDefault 'unins000.exe') 'remocao-de-perfil-vazio'
    $emptyProfile = Get-Item -LiteralPath $data
    $retained = [IO.Path]::GetFullPath((Join-Path $root 'Perfil vazio do ensaio'))
    if ($emptyProfile.Parent.FullName -ne $root -or ([IO.Path]::GetDirectoryName($retained)) -ne $root -or ($emptyProfile.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'O perfil vazio deve estar contido na raiz exclusiva do ensaio.'
    }
    Move-Item -LiteralPath $emptyProfile.FullName -Destination $retained
    Check-List $legacy ''
    Fixture $data 'ensaio-legado' -Create
    if ((Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $shortcut)) { throw 'O perfil legado deve estar sem atalho e instalação registrados.' }
    $detected = Read-Profile
    if ($detected.HasProfile -ne '1' -or $detected.DataDir -ne $data) { throw 'Reinstalação não reconheceu os dados deixados pela versão anterior.' }
    Invoke-Package $prior 'reinstalacao-com-dados-legados' @(('/HUBPROJETOS="{0}"' -f $detected.ProjectsRoot))
    Check-Version '0.0.1' $programDefault
    Check-Folders $data $detected.ProjectsRoot
    Check-List (Join-Path $programDefault 'Hub de Projetos.exe') 'ensaio-legado'
    Invoke-Package (Join-Path $programDefault 'unins000.exe') 'remocao-inicial'
    Fixture $data 'ensaio-legado'

    $link = $shell.CreateShortcut($shortcut)
    $link.TargetPath = $portable
    $link.Save()
    Invoke-Package $prior 'adocao-portatil' @($chooseProgram, ('/HUBDADOS="{0}"' -f $relocated), ('/HUBPROJETOS="{0}"' -f $projects))
    Check-Version '0.0.1' $program
    Check-Folders $relocated $projects
    Check-List $installedBinary 'ensaio-legado'
    Fixture $relocated 'ensaio-legado'
    if (-not (Select-String -LiteralPath (Join-Path $root 'adocao-portatil.log') -SimpleMatch 'portátil detectada' -Quiet)) { throw 'Cópia portátil não reconhecida.' }

    Invoke-Package $current 'atualizacao'
    Check-Version $Versao $program
    if (-not (Select-String -LiteralPath (Join-Path $root 'atualizacao.log') -SimpleMatch 'versão 0.0.1' -Quiet)) { throw 'Instalação anterior não reconhecida.' }
    if ((Get-FileHash -LiteralPath $binary).Hash -ne (Get-FileHash -LiteralPath $installedBinary).Hash) { throw 'O executável instalado diverge da release.' }
    Check-List $installedBinary 'ensaio-legado'
    Check-Folders $relocated $projects
    Invoke-Package $current 'mesma-versao'
    Check-Version $Versao $program
    Invoke-Package $prior 'downgrade' -ExpectFailure
    Check-Version $Versao $program
    Invoke-Package $uninstaller 'desinstalacao-padrao'
    if ((Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $installedBinary) -or (Test-Path -LiteralPath $shortcut)) { throw 'A remoção deixou atalhos, registro ou executável instalado.' }
    Fixture $relocated 'ensaio-legado'
    Invoke-Package $current 'reinstalacao-preserva' @($chooseProgram)
    Check-Folders $relocated $projects
    Check-List $installedBinary 'ensaio-legado'
    Invoke-Package $uninstaller 'remocao-com-perfil-retido'

    Invoke-Package $current 'reinstalacao-recusa-banco-ocupado' @($chooseProgram, '/HUBNOVO=1', ('/HUBDADOS="{0}"' -f $relocated)) -ExpectFailure
    Check-Folders $relocated $projects
    Fixture $relocated 'ensaio-legado'
    $obstacle = Join-Path $root 'arquivo existente'
    [IO.File]::WriteAllText($obstacle, 'preservar')
    $impossible = Join-Path $obstacle 'sem acesso'
    Invoke-Package $current 'reinstalacao-falha-ao-aplicar-pastas' @($chooseProgram, ('/HUBDADOS="{0}"' -f $impossible)) -ExpectFailure
    if ((Test-Path -LiteralPath $reg) -or (Test-Path -LiteralPath $installedBinary) -or (Test-Path -LiteralPath $shortcut)) {
        throw 'A falha na escolha de pastas deixou uma instalação parcial.'
    }
    if ([IO.File]::ReadAllText($obstacle) -ne 'preservar') { throw 'Arquivo de terceiros alterado ao escolher pasta inválida.' }
    Check-Folders $relocated $projects
    Check-List $binary 'ensaio-legado'
    Invoke-Package $current 'reinstalacao-limpa' @($chooseProgram, '/HUBNOVO=1', ('/HUBDADOS="{0}"' -f $fresh), ('/HUBPROJETOS="{0}"' -f $freshProjects))
    Check-Version $Versao $program
    Check-Folders $fresh $freshProjects
    Check-List $installedBinary ''
    Fixture $relocated 'ensaio-legado'
    Fixture $fresh 'ensaio-segundo' -Create
    Check-List $installedBinary 'ensaio-segundo'
    Invoke-Package $uninstaller 'desinstalacao-novo-perfil' @('/HUBNOVO=1')
    Invoke-Package $current 'reinstalacao-apos-novo-perfil' @($chooseProgram)
    Check-List $installedBinary ''
    $active = Read-Profile
    if ($active.DataDir -in @($relocated,$fresh)) { throw 'A reinstalação reutilizou um dos bancos dos perfis antigos.' }
    Fixture $relocated 'ensaio-legado'
    Fixture $fresh 'ensaio-segundo'
    Invoke-Package $uninstaller 'remocao-final'
    if ((Get-FileHash -LiteralPath $legacy).Hash -ne (Get-FileHash -LiteralPath $portable).Hash) { throw 'O arquivo portátil foi alterado.' }
    "Pastas padrão e escolhidas, atualização, portátil, bloqueio de downgrade, preservação e recomeço no setup e na desinstalação validados. Logs em $root."
} finally {
    foreach ($installed in @($program, $programDefault)) {
        $cleanup = Join-Path $installed 'unins000.exe'
        if (Test-Path -LiteralPath $cleanup) { Invoke-Package $cleanup 'limpeza-do-ensaio' }
    }
}

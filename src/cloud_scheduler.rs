use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

const SCHEDULER: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$service = New-Object -ComObject 'Schedule.Service'
$service.Connect()
$folder = $service.GetFolder('\')
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$name = 'HubProjetos-Backup-' + $sid + $env:HUB_SCHEDULE_SUFFIX
$mode = $env:HUB_SCHEDULE_MODE
$task = $null
try { $task = $folder.GetTask($name) } catch {
    if ($_.Exception.GetBaseException().HResult -ne -2147024894) { throw }
}
if ($mode -eq 'remove') {
    if ($null -ne $task) { $folder.DeleteTask($name,0) }
    exit 0
}
if ($mode -eq 'inspect') {
    if ($null -ne $task) { [Console]::Write($task.Xml) }
    exit 0
}
if ($mode -eq 'repair') {
    if ($null -eq $task) { exit 0 }
    $definition = $task.Definition
    $action = $definition.Actions.Item(1)
    if ($action.Path -ieq $env:HUB_SCHEDULE_EXE) { exit 0 }
} else {
    $definition = $service.NewTask(0)
    $definition.RegistrationInfo.Description = 'Backup de projetos do Hub a cada duas horas.'
    $definition.Principal.UserId = $sid
    $definition.Principal.LogonType = 3
    $definition.Principal.RunLevel = 0
    $definition.Settings.Enabled = $true
    $definition.Settings.Hidden = $true
    $definition.Settings.StartWhenAvailable = $true
    $definition.Settings.DisallowStartIfOnBatteries = $false
    $definition.Settings.StopIfGoingOnBatteries = $false
    $definition.Settings.MultipleInstances = 2
    $definition.Settings.ExecutionTimeLimit = 'PT2H'
    $trigger = $definition.Triggers.Create(1)
    $trigger.StartBoundary = (Get-Date).AddHours(2).ToString('yyyy-MM-ddTHH:mm:ss',[Globalization.CultureInfo]::InvariantCulture)
    $trigger.Repetition.Interval = 'PT2H'
    $action = $definition.Actions.Create(0)
    $action.Arguments = $env:HUB_SCHEDULE_ARGS
}
$action.Path = $env:HUB_SCHEDULE_EXE
$action.WorkingDirectory = [IO.Path]::GetDirectoryName($action.Path)
$null = $folder.RegisterTaskDefinition($name,$definition,6,$sid,$null,3,$null)
exit 0
"#;

fn default_profile() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA ausente")?)
            .join("HubProjetos"),
    )
}

fn profile_key(path: &Path) -> Result<String> {
    let path = std::fs::canonicalize(path).or_else(|_| std::path::absolute(path))?;
    let name = path
        .to_str()
        .context("Pasta de perfil inválida")?
        .trim_start_matches(r"\\?\");
    Ok(name
        .replace('/', r"\")
        .trim_end_matches('\\')
        .to_lowercase())
}

/// Escape a Windows argument containing a path, including the trailing slash on volume roots.
fn quote_directory(path: &Path) -> Result<String> {
    let text = path.to_str().context("Pasta de perfil inválida")?;
    ensure!(!text.contains('"'), "Pasta de perfil inválida");
    let trailing = text.chars().rev().take_while(|ch| *ch == '\\').count();
    Ok(format!("\"{text}{}\"", "\\".repeat(trailing)))
}

fn run(profile: &Path, mode: &str, exe: &Path) -> Result<String> {
    use std::os::windows::process::CommandExt;
    let key = profile_key(profile)?;
    let suffix = if key == profile_key(&default_profile()?)? {
        String::new()
    } else {
        format!("-{:.16}", format!("{:x}", Sha256::digest(key.as_bytes())))
    };
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot ausente")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let result = Command::new(powershell)
        .creation_flags(0x0800_0000)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            SCHEDULER,
        ])
        .env("HUB_SCHEDULE_MODE", mode)
        .env("HUB_SCHEDULE_EXE", exe)
        .env("HUB_SCHEDULE_SUFFIX", suffix)
        .env(
            "HUB_SCHEDULE_ARGS",
            format!(
                "--backup-automatico --data-dir {}",
                quote_directory(profile)?
            ),
        )
        .output()
        .context("Abrir o Agendador de Tarefas do Windows")?;
    ensure!(
        result.status.success(),
        "Agendador de Tarefas: {}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

pub fn configure(profile_dir: &Path, enabled: bool) -> Result<()> {
    let profile = std::path::absolute(profile_dir)?;
    run(
        &profile,
        if enabled { "enable" } else { "remove" },
        &std::env::current_exe()?,
    )?;
    Ok(())
}

pub fn maintain_installed(profile: &Path, remove: bool) -> Result<()> {
    run(
        profile,
        if remove { "remove" } else { "repair" },
        &std::env::current_exe()?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_volume_roots_and_paths_with_spaces() -> Result<()> {
        assert_eq!(quote_directory(Path::new(r"C:\"))?, r#""C:\\""#);
        assert_eq!(
            quote_directory(Path::new(r"C:\Projeto Local"))?,
            r#""C:\Projeto Local""#
        );
        Ok(())
    }

    #[test]
    #[ignore = "registra e remove uma tarefa real em um perfil isolado"]
    fn temporary_schedule_registers_repairs_and_removes() -> Result<()> {
        let temp = tempfile::Builder::new()
            .prefix("Hub agendamento ")
            .tempdir()?;
        let profile = temp.path();
        let exe = std::env::current_exe()?;
        struct Cleanup<'a>(&'a Path);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = configure(self.0, false);
            }
        }
        let _cleanup = Cleanup(profile);
        configure(profile, true)?;
        let xml = run(profile, "inspect", &exe)?;
        assert!(
            xml.contains("<Interval>PT2H</Interval>") && xml.contains("<Hidden>true</Hidden>"),
            "{xml}"
        );
        assert!(
            xml.contains("<LogonType>InteractiveToken</LogonType>")
                && xml.contains("--backup-automatico --data-dir")
        );
        assert!(xml.contains(profile.to_str().unwrap()));
        let new_exe = profile.join("Atualizado com espaço.exe");
        run(profile, "repair", &new_exe)?;
        assert!(run(profile, "inspect", &exe)?.contains(new_exe.to_str().unwrap()));
        configure(profile, false)?;
        run(profile, "repair", &exe)?;
        assert!(run(profile, "inspect", &exe)?.is_empty());
        Ok(())
    }
}

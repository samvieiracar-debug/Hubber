#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent_guide;
mod arena;
mod cloud;
mod cloud_oauth;
mod cloud_remote;
mod cloud_scheduler;
mod cloud_secrets;
mod cloud_sync;
mod drive_login;
mod git_tools;
use store::git_trust;
mod installer_profile;
mod mcp;
mod mcp_settings;
mod settings;
mod store;
mod ui;
mod updates;
#[cfg(windows)]
mod windows_dpapi;

use anyhow::{Context, Result, bail};
use std::{ffi::OsString, path::PathBuf};
use store::Store;

fn main() {
    if let Err(error) = run() {
        let message = format!("Não foi possível abrir o Hub de Projetos.\n\n{error:#}");
        eprintln!("{message}");
        let mut args = std::env::args_os();
        if args.any(|arg| {
            matches!(
                arg.to_str(),
                Some("--erro-instalação" | "--erro-instalacao")
            )
        }) && let Some(path) = args.next()
            && let Err(write_error) =
                installer_profile::utf16(std::path::Path::new(&path), &format!("{error:#}"))
        {
            eprintln!("{write_error:#}");
        }
        if !std::env::args_os().any(|arg| {
            matches!(
                arg.to_str(),
                Some(
                    "--backup-automatico"
                        | "--migrar-agendamento"
                        | "--remover-agendamento"
                        | "--verificar"
                        | "--instalador-consultar"
                        | "--instalador-aplicar"
                        | "--instalador-novo"
                        | "--erro-instalação"
                        | "--erro-instalacao"
                )
            )
        }) {
            show_startup_error(&message);
        }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut data_dir = None;
    let mut verify = false;
    let mut automatic = false;
    let mut maintenance = None;
    let mut installer = None;
    #[cfg(feature = "captura-interface")]
    let mut screenshots = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--data-dir") => {
                data_dir = Some(PathBuf::from(
                    args.next().context("Informe a pasta após --data-dir")?,
                ));
            }
            Some("--verificar") => verify = true,
            Some("--backup-automatico") => automatic = true,
            Some("--migrar-agendamento") => maintenance = Some(false),
            Some("--remover-agendamento") => maintenance = Some(true),
            Some("--erro-instalação" | "--erro-instalacao") => {
                args.next()
                    .context("Informe o arquivo para a mensagem do instalador.")?;
            }
            Some("--instalador-consultar") => {
                installer = Some(installer_profile::Command::Query(
                    args.next().context("Informe o arquivo INI.")?.into(),
                ));
            }
            Some("--instalador-novo") => installer = Some(installer_profile::Command::New),
            Some("--instalador-aplicar") => {
                let data = args.next().context("Informe a pasta do banco.")?.into();
                let projects = args.next().context("Informe a pasta de projetos.")?.into();
                let fresh = match args.next().as_deref().and_then(|v| v.to_str()) {
                    Some("novo") => true,
                    Some("manter") => false,
                    _ => bail!("Escolha manter ou novo para a instalação."),
                };
                installer = Some(installer_profile::Command::Apply {
                    data,
                    projects,
                    fresh,
                });
            }
            #[cfg(feature = "captura-interface")]
            Some("--capturar-interface") => {
                screenshots = Some(PathBuf::from(
                    args.next().context("Informe a pasta das imagens")?,
                ));
            }
            _ => bail!("Opção desconhecida: {}", arg.to_string_lossy()),
        }
    }
    #[cfg(feature = "captura-interface")]
    if screenshots.is_some() && data_dir.is_none() {
        bail!("Use --data-dir com um banco de teste para capturar a interface.");
    }
    let directory = data_dir
        .or_else(default_data_dir)
        .context("A pasta de dados padrão do usuário está indisponível. Informe --data-dir.")?;
    if let Some(command) = installer {
        return installer_profile::execute(&directory, command);
    }
    if let Some(remove) = maintenance {
        return cloud_scheduler::maintain_installed(&directory, remove);
    }
    let store = Store::open_profile(&directory)?;
    #[cfg(windows)]
    let tls_warning = mcp::migrate_tls_identities(store.profile_path())
        .err()
        .map(|error| format!("A proteção de uma identidade TLS do MCP ficou pendente. {error:#}"));
    #[cfg(not(windows))]
    let tls_warning: Option<String> = None;
    if let Some(message) = &tls_warning {
        eprintln!("{message}");
    }
    if automatic {
        return cloud::automatic(&store);
    }
    if verify {
        for item in store.projects()? {
            println!("{}\t{}", item.id, item.name);
        }
        return Ok(());
    }

    let viewport = eframe::egui::ViewportBuilder::default()
        .with_icon(eframe::icon_data::from_png_bytes(include_bytes!(
            "../assets/hub.png"
        ))?)
        .with_inner_size([1320.0, 830.0])
        .with_min_inner_size([875.0, 575.0]);
    let check_updates = !cfg!(debug_assertions);
    #[cfg(feature = "captura-interface")]
    let check_updates = check_updates && screenshots.is_none();
    #[cfg(feature = "captura-interface")]
    let viewport = if screenshots.is_some() {
        let width = std::env::var("HUB_CAPTURE_WIDTH")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|width| (875.0..=1920.0).contains(width))
            .unwrap_or(1320.0);
        viewport
            .with_inner_size([width, 830.0])
            .with_visible(false)
            .with_active(false)
    } else {
        viewport
    };
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let (send_update, prepared_update) = std::sync::mpsc::channel();
    let update_directory = directory.join("atualizacoes");
    eframe::run_native(
        "Hub de Projetos",
        options,
        Box::new(move |cc| {
            let app = ui::HubApp::new(
                cc,
                store,
                tls_warning,
                update_directory,
                send_update,
                check_updates,
            )?;
            #[cfg(feature = "captura-interface")]
            let app = app.with_capture(screenshots)?;
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    if let Ok(installer) = prepared_update.try_recv() {
        return installer.launch();
    }
    Ok(())
}

fn default_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share").into())
        })
        .filter(|directory: &OsString| !directory.is_empty())
        .map(|directory| PathBuf::from(directory).join("HubProjetos"))
}

#[cfg(windows)]
fn show_startup_error(message: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(window: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    let text: Vec<_> = message.encode_utf16().chain([0]).collect();
    let title: Vec<_> = "Hub de Projetos".encode_utf16().chain([0]).collect();
    // Both strings stay alive and null-terminated throughout the call.
    unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x0000_0010) };
}

#[cfg(not(windows))]
fn show_startup_error(_: &str) {}

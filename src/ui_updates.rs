use super::{i18n::choose as t, muted, panel, primary_button, title};
use crate::updates::{self, Availability, Candidate, Prepared};
use eframe::egui::{self, Ui};
use std::{path::PathBuf, sync::mpsc};

enum Phase {
    Idle,
    Checking(mpsc::Receiver<anyhow::Result<Availability>>),
    Checked(Availability),
    Downloading(mpsc::Receiver<anyhow::Result<Prepared>>),
    Opening,
    Error(String),
}

pub(super) struct UpdatesView {
    phase: Phase,
    directory: PathBuf,
    ready: mpsc::Sender<Prepared>,
}

impl UpdatesView {
    pub(super) fn new(directory: PathBuf, ready: mpsc::Sender<Prepared>) -> Self {
        Self {
            phase: Phase::Idle,
            directory,
            ready,
        }
    }

    pub(super) fn check(&mut self, ctx: &egui::Context) {
        if self.busy() || !cfg!(windows) {
            return;
        }
        let (send, receive) = mpsc::channel();
        self.phase = Phase::Checking(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(updates::check());
            ctx.request_repaint();
        });
    }

    fn download(&mut self, ctx: &egui::Context, candidate: Candidate) {
        let (send, receive) = mpsc::channel();
        self.phase = Phase::Downloading(receive);
        let ctx = ctx.clone();
        let directory = self.directory.clone();
        std::thread::spawn(move || {
            let _ = send.send(updates::download(candidate, directory));
            ctx.request_repaint();
        });
    }

    fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking(_) | Phase::Downloading(_) | Phase::Opening
        )
    }

    pub(super) fn available_tag(&self) -> Option<&str> {
        match &self.phase {
            Phase::Checked(Availability::Available(candidate)) => Some(&candidate.tag),
            _ => None,
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        fn finished<T>(receiver: &mpsc::Receiver<anyhow::Result<T>>) -> Option<anyhow::Result<T>> {
            match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err(anyhow::anyhow!(
                    "{}",
                    t("Operação interrompida.", "Operation interrupted.")
                ))),
                Err(mpsc::TryRecvError::Empty) => None,
            }
        }
        let result = match &self.phase {
            Phase::Checking(receiver) => finished(receiver).map(|r| r.map(Phase::Checked)),
            Phase::Downloading(receiver) => finished(receiver).map(|r| {
                r.and_then(|installer| {
                    self.ready.send(installer).map_err(|_| {
                        anyhow::anyhow!("Não foi possível encaminhar o instalador para abertura.")
                    })?;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    Ok(Phase::Opening)
                })
            }),
            _ => None,
        };
        if let Some(result) = result {
            self.phase = result.unwrap_or_else(|error| Phase::Error(format!("{error:#}")));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, auto_check: &mut bool) {
        panel().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(title(t("Atualizações do Hub", "Hub updates"), 19.0));
            ui.horizontal_wrapped(|ui| {
                ui.label(t("Versão instalada", "Installed version"));
                ui.strong(format!("v{}", updates::APP_VERSION));
                ui.hyperlink_to(updates::REPOSITORY, updates::RELEASES_URL);
            });
            if !cfg!(windows) {
                muted(ui, t("As atualizações pelo Hub estão disponíveis no Windows.",
                    "In-app updates are available on Windows."));
                return;
            }
            let automatic = ui.checkbox(auto_check, t("Verificar atualizações ao abrir", "Check for updates on startup"));
            if automatic.changed() && *auto_check {
                self.check(ui.ctx());
            }
            ui.add_space(6.0);
            let mut check = false;
            let mut download = None;
            match &self.phase {
                Phase::Idle => {}
                Phase::Checking(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("Consultando o GitHub…", "Checking GitHub…"));
                    });
                }
                Phase::Checked(Availability::NoRelease) => {
                    muted(ui, t("Ainda não há uma release estável no Hubber.", "There is no stable Hubber release yet."));
                }
                Phase::Checked(Availability::Current) => {
                    ui.label(t("O Hub está atualizado.", "The Hub is up to date."));
                }
                Phase::Checked(Availability::Available(candidate)) => {
                    ui.strong(format!("{} {}", t("Versão disponível", "Available version"), candidate.tag));
                    muted(ui, t("O Hub fecha após verificar o download e abre o instalador para você confirmar.",
                        "After validating the download, the Hub closes and opens the installer for confirmation."));
                    if ui.add(primary_button(t("Baixar e atualizar", "Download and update"))).clicked() {
                        download = Some(candidate.clone());
                    }
                }
                Phase::Downloading(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("Baixando e verificando o instalador…", "Downloading and validating the installer…"));
                    });
                }
                Phase::Opening => { ui.label(t("Abrindo o instalador…", "Opening the installer…")); }
                Phase::Error(message) => { ui.colored_label(ui.visuals().error_fg_color, message); }
            }
            if !self.busy() {
                check = ui.button(t("Verificar agora", "Check now")).clicked();
            }
            if let Some(candidate) = download {
                self.download(ui.ctx(), candidate);
            } else if check {
                self.check(ui.ctx());
            }
        });
    }
}

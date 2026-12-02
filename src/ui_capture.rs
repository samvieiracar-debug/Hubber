use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use super::{HubApp, Section};
use eframe::egui::{self, ColorImage, ViewportCommand};

const SCENES: &[(&str, Section, Option<usize>)] = &[
    ("01-inicial", Section::Hub, None),
    ("02-dados-primeiro", Section::Project, Some(0)),
    ("03-dados-segundo", Section::Project, Some(1)),
    ("04-dados-terceiro", Section::Project, Some(2)),
    ("05-quadro", Section::Board, Some(0)),
    ("06-mcp", Section::Mcp, None),
    ("07-coluna-concluido", Section::Board, Some(0)),
    ("08-coluna-ativa", Section::Board, Some(0)),
    ("09-editar-dados", Section::Project, Some(0)),
    ("10-preferencias", Section::Settings, None),
    ("11-pastas", Section::Settings, None),
    ("12-nuvem", Section::Settings, None),
    ("13-rede", Section::Settings, None),
    ("14-backup-projeto", Section::ProjectBackup, Some(0)),
    ("15-git", Section::Git, Some(0)),
];

pub(super) struct Sequence {
    output: PathBuf,
    projects: Vec<String>,
    scene: usize,
    frames: u8,
    waiting: bool,
}

impl HubApp {
    pub fn with_capture(mut self, output: Option<PathBuf>) -> anyhow::Result<Self> {
        if let Some(output) = output {
            self.capture = Some(Sequence {
                projects: self
                    .settings_store
                    .projects()?
                    .into_iter()
                    .map(|project| project.id)
                    .collect(),
                output,
                scene: 0,
                frames: 0,
                waiting: false,
            });
        }
        Ok(self)
    }
}

impl Sequence {
    pub(super) fn update(&mut self, app: &mut HubApp, ctx: &egui::Context) {
        let Some(&(name, section, index)) = SCENES.get(self.scene) else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        let id = match index {
            Some(index) => match self.projects.get(index) {
                Some(id) => Some(id.as_str()),
                None => {
                    self.scene += 1;
                    ctx.request_repaint();
                    return;
                }
            },
            None => None,
        };
        if self.waiting {
            let image = ctx.input(|input| {
                input.events.iter().find_map(|event| {
                    if let egui::Event::Screenshot { image, .. } = event {
                        Some(image.clone())
                    } else {
                        None
                    }
                })
            });
            if let Some(image) = image {
                if let Err(error) = write_ppm(&self.output, name, &image) {
                    eprintln!("Gravar captura {name}: {error}");
                    self.scene = SCENES.len();
                } else {
                    self.scene += 1;
                }
                self.frames = 0;
                self.waiting = false;
            }
        } else {
            if self.frames == 0 {
                if let Some(id) = id {
                    app.open_project(id.to_owned());
                } else {
                    app.selected = None;
                    app.project = None;
                }
                app.section = section;
                if section == Section::Settings {
                    use super::preferences::Tab;
                    app.editor = None;
                    app.preferences.tab = match name {
                        "11-pastas" => Tab::Folders,
                        "12-nuvem" => Tab::Cloud,
                        "13-rede" => Tab::Mcp,
                        _ => Tab::General,
                    };
                }
                app.kanban_jump = match name {
                    "07-coluna-concluido" => Some(4),
                    "08-coluna-ativa" => Some(0),
                    _ => None,
                };
                self.frames = 1;
            } else if id.is_none_or(|id| app.project.as_ref().is_some_and(|item| item.id == id)) {
                if self.frames == 1
                    && name == "09-editar-dados"
                    && let Some(project) = app.project.as_ref()
                {
                    app.editor = Some(super::data::Editor::existing(
                        project,
                        "project",
                        &project.data["project"],
                    ));
                }
                if section == Section::Git && !app.git.captured_state_ready() {
                    ctx.request_repaint_after(Duration::from_millis(80));
                    return;
                }
                self.frames += 1;
                if self.frames == 4 {
                    ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
                    self.waiting = true;
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

fn write_ppm(directory: &Path, name: &str, image: &ColorImage) -> std::io::Result<()> {
    fs::create_dir_all(directory)?;
    let mut file = BufWriter::new(File::create(directory.join(format!("{name}.ppm")))?);
    write!(file, "P6\n{} {}\n255\n", image.size[0], image.size[1])?;
    for pixel in &image.pixels {
        file.write_all(&[pixel.r(), pixel.g(), pixel.b()])?;
    }
    file.flush()
}

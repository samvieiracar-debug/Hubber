use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub enum GuideFormat {
    #[default]
    Markdown,
    Json,
    Yaml,
}

impl GuideFormat {
    pub const ALL: [Self; 3] = [Self::Markdown, Self::Json, Self::Yaml];

    pub fn code(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Json => "json",
            Self::Yaml => "yaml",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
            Self::Yaml => "YAML",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Markdown => "text/markdown",
            Self::Json => "application/json",
            Self::Yaml => "application/yaml",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" | "text/markdown" => Some(Self::Markdown),
            "json" | "application/json" => Some(Self::Json),
            "yaml" | "yml" | "application/yaml" => Some(Self::Yaml),
            _ => None,
        }
    }

    pub fn filename(self) -> String {
        format!("guia-do-hub.{}", self.code())
    }

    pub fn uri(self) -> String {
        format!("hub://instructions/{}", self.filename())
    }
}

#[derive(Serialize)]
pub(crate) struct AgentGuide<'a> {
    pub perfil: &'a str,
    pub uso: &'static str,
    #[serde(serialize_with = "tool_map")]
    pub ferramentas: Vec<(&'a str, &'a str)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instrucao: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuar: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roteiro: Option<&'static str>,
}

fn tool_map<S: serde::Serializer>(
    tools: &[(&str, &str)],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(tools.iter().copied())
}

impl AgentGuide<'_> {
    pub fn render(&self, format: GuideFormat) -> String {
        match format {
            GuideFormat::Json => serde_json::to_string(self).expect("guide contains only strings"),
            GuideFormat::Markdown => {
                let mut guide =
                    format!("# Hub · {}\n{}\n\n## Ferramentas\n", self.perfil, self.uso);
                for (name, description) in &self.ferramentas {
                    let _ = writeln!(guide, "- `{name}` — {description}");
                }
                if let Some(value) = self.instrucao {
                    let _ = write!(guide, "\n## Instrução da conexão\n{value}\n");
                }
                if let Some(value) = &self.continuar {
                    let _ = writeln!(guide, "{value}");
                }
                if let Some(value) = self.roteiro {
                    let _ = write!(guide, "\n## Roteiro de colaboração\n{value}");
                }
                guide.trim_end().to_owned()
            }
            GuideFormat::Yaml => {
                // JSON-quoted strings are valid YAML 1.2 scalars.
                // Quoting even user-authored text preserves newlines, punctuation and leading spaces.
                let quoted = |value: &str| serde_json::to_string(value).unwrap();
                let mut guide = format!(
                    "perfil: {}\nuso: {}\nferramentas:\n",
                    quoted(self.perfil),
                    quoted(self.uso)
                );
                for (name, description) in &self.ferramentas {
                    let _ = writeln!(guide, "  {name}: {}", quoted(description));
                }
                for (key, value) in [
                    ("instrucao", self.instrucao),
                    ("continuar", self.continuar.as_deref()),
                    ("roteiro", self.roteiro),
                ] {
                    if let Some(value) = value {
                        let _ = writeln!(guide, "{key}: {}", quoted(value));
                    }
                }
                guide
            }
        }
    }
}

use std::borrow::Cow;
use std::cell::Cell;

thread_local! {
    static ENGLISH: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn set_english(enabled: bool) {
    ENGLISH.set(enabled);
}

pub(super) fn english() -> bool {
    ENGLISH.get()
}

pub(super) fn choose<'a>(portuguese: &'a str, english_text: &'a str) -> &'a str {
    if english() { english_text } else { portuguese }
}

/// Translate interface labels only. Project content and stable protocol keys bypass this catalog.
pub(super) fn tr(label: &str) -> &str {
    if !english() {
        return label;
    }
    match label {
        "Projetos" => "Projects",
        "Atividades" => "Activities",
        "Agente" => "Agent",
        "Versões e commits" => "Versions and commits",
        "Anotações" => "Notes",
        "Relatos dos chats" => "Chat reports",
        "Dados do projeto" => "Project details",
        "MCP e permissões" => "MCP and permissions",
        "Configurações" => "Settings",
        "A execução do servidor MCP foi encerrada." => "The MCP server stopped.",
        "Permissões salvas." => "Permissions saved.",
        "Chat solicitado no Codex." => "Requested the chat in Codex.",
        "Evidência aberta." => "Evidence opened.",
        "Projeto criado." => "Project created.",
        "Alteração salva." => "Changes saved.",
        "Credencial emitida. Copie e guarde em local seguro." => {
            "Credential issued. Copy it and keep it somewhere safe."
        }
        "Servidor MCP ligado na rede local." => "MCP server running on the local network.",
        "Servidor MCP desligado." => "MCP server stopped.",
        "O Codex não confirmou o envio." => "Codex did not confirm delivery.",
        "O pedido está bloqueado." => "The request is blocked.",
        "Solicitação registrada para o chat gerente." => "Request recorded for the manager chat.",
        "MCP ligado" => "MCP online",
        "MCP desligado" => "MCP offline",
        "Visão geral" => "Overview",
        "Conexões de agentes" => "Agent connections",
        "Fazer backup do banco local" => "Back up the local database",
        "Atualizar" => "Refresh",
        "Novo projeto" => "New project",
        "Nome do projeto" => "Project name",
        "Criar projeto" => "Create project",
        "Backup do banco" => "Database backup",
        "Caminho completo do novo arquivo .sqlite3" => "Full path for the new .sqlite3 file",
        "Gravar backup" => "Save backup",
        "Ativa" => "Active",
        "Em andamento" => "In progress",
        "A seguir" => "Up next",
        "Concluído" => "Done",
        "Próxima fase" => "Next phase",
        "Neste ciclo" => "This cycle",
        "Última versão" => "Latest version",
        "+ Adicionar etapa" => "+ Add stage",
        "Nenhuma atividade nesta fase." => "No activities in this phase.",
        "Checklist de entrega" => "Delivery checklist",
        "+ Nova tarefa" => "+ New task",
        "Atividade em foco" => "Focus activity",
        "Abrir tarefa" => "Open task",
        "Buscar atividade…" => "Search activities…",
        "Busque por título, descrição, responsável ou ID" => {
            "Search by title, description, owner or ID"
        }
        "Todas as prioridades" => "All priorities",
        "Prioridade" => "Priority",
        "Limpar filtros" => "Clear filters",
        "Ir para coluna" => "Jump to column",
        "Recolher ou expandir a coluna" => "Collapse or expand column",
        "Expandir" => "Expand",
        "Recolher" => "Collapse",
        "Adicionar nesta coluna" => "Add to this column",
        "Sem atividades" => "No activities",
        "Editar tarefa" => "Edit task",
        "Mover para" => "Move to",
        "itens" => "items",
        "Jogo Roblox" => "Roblox game",
        "Buscar projeto" => "Find a project",
        "+ Novo projeto" => "+ New project",
        "Nenhum projeto cadastrado" => "No projects yet",
        "Nenhum projeto encontrado" => "No matching projects",
        "Seus projetos" => "Your projects",
        "1 projeto" => "1 project",
        "projetos" => "projects",
        "1 atividade em andamento" => "1 activity in progress",
        "atividades em andamento" => "activities in progress",
        "1 atividade" => "1 activity",
        "atividades" => "activities",
        "Abrir painel" => "Open dashboard",
        "Abrir painel de" => "Open dashboard for",
        "Resumo" => "Summary",
        "Funcionalidades documentadas" => "Documented features",
        "Trabalho recente" => "Recent work",
        "Só o nome está cadastrado" => "Only the project name is set",
        "Em Editar dados, você pode adicionar uma descrição e um guia para os agentes." => {
            "Choose Edit details to add a description and an agent guide."
        }
        "Descrição do jogo" => "Game description",
        "Sobre o projeto" => "About the project",
        "Notas da versão" => "Release notes",
        "Guia para agentes" => "Agent guide",
        "Editar dados" => "Edit details",
        "Versão" => "Version",
        "Revisão" => "Revision",
        "Estado da versão salva" => "Saved version status",
        "Versão instalada" => "Installed version",
        "Instalação" => "Installation",
        "Ler texto completo" => "Read full text",
        "Publicação no Roblox" => "Roblox publishing",
        "Solicitar atualização…" => "Request update…",
        "Título público" => "Public title",
        "Última solicitação" => "Latest request",
        "Detalhes da publicação" => "Publishing details",
        "O pedido foi enfileirado, mas o chat pode precisar ser aberto manualmente." => {
            "The request was queued. You may need to open the chat manually."
        }
        "Bloqueada" => "Blocked",
        "Falhou no envio" => "Delivery failed",
        "Confirmada" => "Confirmed",
        "Enfileirada" => "Queued",
        "Em envio" => "Sending",
        "Nenhuma registrada" => "None recorded",
        "Encaminhar ao chat gerente?" => "Send to the manager chat?",
        "O Codex vai receber o título, a descrição e as notas da versão salvos no projeto." => {
            "Codex will receive the title, description and release notes saved in this project."
        }
        "Encaminhar pedido" => "Send request",
        "Cancelar" => "Cancel",
        "Painel original" => "Original dashboard",
        "Código-fonte" => "Source code",
        "Instalador" => "Installer",
        "Pasta de evidências" => "Evidence folder",
        "Documentação" => "Documentation",
        "Código da seleção do save" => "Save selection source code",
        "Referências do projeto" => "Project references",
        "Copiar" => "Copy",
        "Tarefa" => "Task",
        "Anotação" => "Note",
        "Relato" => "Report",
        "Frente de trabalho" => "Workstream",
        "Atualização de agente" => "Agent update",
        "Registro" => "Record",
        "Salvar" => "Save",
        "Confirmar exclusão" => "Confirm deletion",
        "Excluir…" => "Delete…",
        "Título" => "Title",
        "Descrição" => "Description",
        "Responsável" => "Owner",
        "Ordem" => "Order",
        "Publicação" => "Publishing",
        "Evidência" => "Evidence",
        "Hash do commit" => "Commit hash",
        "Referência" => "Reference",
        "Autor" => "Author",
        "Papel" => "Role",
        "Título do chat" => "Chat title",
        "ID da tarefa" => "Task ID",
        "Atualização" => "Update",
        "Nome" => "Name",
        "As notas acompanham a descrição no pedido ao Roblox." => {
            "Release notes accompany the description in the Roblox request."
        }
        "Caminho do painel original" => "Original dashboard path",
        "Caminho de referência do projeto" => "Project reference path",
        "Marcar item como concluído" => "Mark item as done",
        "Descrição do item" => "Item description",
        "Remover" => "Remove",
        "+ Adicionar item" => "+ Add item",
        "Abrir Git do projeto" => "Open project Git",
        "Commits registrados" => "Recorded commits",
        "Registrar commit existente" => "Record an existing commit",
        "Registro de commit" => "Commit record",
        "+ Nova versão" => "+ New version",
        "Versões" => "Versions",
        "Nenhuma versão registrada." => "No versions recorded.",
        "Nenhum commit registrado." => "No commits recorded.",
        "+ Nova anotação" => "+ New note",
        "Nenhuma anotação registrada." => "No notes recorded.",
        "+ Novo relato" => "+ New report",
        "Nenhum relato registrado." => "No reports recorded.",
        "Editar" => "Edit",
        "Ler completo" => "Read more",
        "Copiar referência" => "Copy reference",
        "Abrir evidência" => "Open evidence",
        "Use uma referência a um arquivo local." => "Use a reference to a local file.",
        "Defina a pasta do projeto para abrir referências relativas." => {
            "Set the project folder to open relative paths."
        }
        "A pasta de evidências precisa ser local." => "The evidence folder must be local.",
        "A referência aponta para fora da pasta do projeto." => {
            "The reference points outside the project folder."
        }
        "A referência não corresponde a um arquivo ou pasta disponível." => {
            "The referenced file or folder is unavailable."
        }
        "+ Nova frente" => "+ New workstream",
        "+ Registrar atualização" => "+ Add update",
        "Codex conectado" => "Codex connected",
        "Registros salvos" => "Saved records",
        "Atualizar chats do Codex" => "Refresh Codex chats",
        "Tarefa atual" => "Current task",
        "Agora" => "Now",
        "Editar tarefa e checklist" => "Edit task and checklist",
        "Gerente do projeto" => "Project manager",
        "Última atualização do gerente" => "Latest manager update",
        "Frentes do projeto" => "Project workstreams",
        "Nenhuma frente registrada." => "No workstreams recorded.",
        "Histórico de atualizações" => "Update history",
        "Editar atualização" => "Edit update",
        "Atualização salva" => "Saved update",
        "Ativo" => "Active",
        "Inativo" => "Idle",
        "Interrompido" => "Interrupted",
        "Sem status" => "No status",
        "Última atualização" => "Latest update",
        "Último relato" => "Latest report",
        "Abrir chat no Codex" => "Open chat in Codex",
        "Credencial emitida" => "Credential issued",
        "Copiar chave" => "Copy key",
        "Ocultar" => "Hide",
        "Conexões" => "Connections",
        "+ Nova conexão" => "+ New connection",
        "Nenhuma conexão cadastrada." => "No connections yet.",
        "Revogada" => "Revoked",
        "Editar conexão" => "Edit connection",
        "Sem projetos vinculados" => "No linked projects",
        "Pode criar projetos" => "Can create projects",
        "Permissões do Hub" => "Hub permissions",
        "Permitir criar projetos" => "Allow project creation",
        "Acesso aos projetos que esta conexão criar" => {
            "Access to projects this connection creates"
        }
        "Apenas criar" => "Create only",
        "Servidor MCP" => "MCP server",
        "Ligado" => "Online",
        "Desligado" => "Offline",
        "Copiar endereço" => "Copy address",
        "Desligar MCP" => "Stop MCP",
        "Copiar caminho do certificado" => "Copy certificate path",
        "Endereço e porta" => "Address and port",
        "Ligar MCP" => "Start MCP",
        "Informe um endereço e uma porta válidos." => "Enter a valid address and port.",
        "Use 127.0.0.1 para este PC ou o IPv4 privado para outros computadores." => {
            "Use 127.0.0.1 for this PC or a private IPv4 address for other computers."
        }
        "Nova conexão" => "New connection",
        "Nome do cliente ou da sessão" => "Client or session name",
        "Conexão ativa" => "Enable connection",
        "Instruções para o agente" => "Agent instructions",
        "Permissões por projeto" => "Project permissions",
        "Nenhum projeto cadastrado." => "No projects yet.",
        "Salvar permissões" => "Save permissions",
        "Salvar e emitir chave" => "Save and issue key",
        "Uma chave nova substitui a chave anterior desta conexão." => {
            "A new key replaces the previous key for this connection."
        }
        "Revogar conexão" => "Revoke connection",
        "Sem acesso" => "No access",
        "Acesso total" => "Full access",
        "Gerenciar ficha e quadro" => "Manage project and board",
        "Somente leitura" => "Read only",
        "Personalizado" => "Custom",
        "Permissões individuais" => "Individual permissions",
        "Repositório de código" => "Code repository",
        "Configurações globais do Hub" => "Hub-wide settings",
        "Acesso às configurações do Hub" => "Hub settings access",
        "Configurações do projeto" => "Project settings",
        "Consultar pastas e repositório de código" => "View project folders and code repository",
        "Configurar pastas e repositório de código" => "Set project folders and code repository",
        "Permitir repositório público no GitHub para o código" => {
            "Allow a public GitHub repository for code"
        }
        "Consultar pastas e destino de backup do Hub" => "View Hub folders and backup destination",
        "Configurar pastas e destino de backup do Hub" => "Set Hub folders and backup destination",
        "Permitir repositório público no GitHub para backups" => {
            "Allow a public GitHub repository for backups"
        }
        "A conexão contém uma permissão do Hub desconhecida" => {
            "The connection contains an unknown Hub-level permission"
        }
        "Ficha e quadro" => "Project and board",
        "Ver arquivos alterados e diffs" => "View changed files and diffs",
        "Criar commits na pasta de código" => "Create commits in the code folder",
        "Publicar commits com push" => "Publish commits with push",
        "Ver dados do projeto" => "View project details",
        "Editar dados do projeto" => "Edit project details",
        "Consultar guia" => "Read guide",
        "Editar o guia para agentes deste projeto" => "Edit this project's agent guide",
        "Consultar histórico de alterações" => "View change history",
        "Ver tarefas e checklists" => "View tasks and checklists",
        "Criar tarefas" => "Create tasks",
        "Editar tarefas" => "Edit tasks",
        "Excluir tarefas" => "Delete tasks",
        "Marcar itens do checklist" => "Check checklist items",
        "Ver versões" => "View versions",
        "Criar versões" => "Create versions",
        "Editar versões" => "Edit versions",
        "Excluir versões" => "Delete versions",
        "Ver commits" => "View commits",
        "Registrar commits" => "Record commits",
        "Ver registros de commits na ficha" => "View commit records in the project",
        "Adicionar registros de commits à ficha" => "Add commit records to the project",
        "Editar registros de commits" => "Edit commit records",
        "Excluir registros de commits" => "Delete commit records",
        "Ver anotações" => "View notes",
        "Criar anotações" => "Create notes",
        "Editar anotações" => "Edit notes",
        "Excluir anotações" => "Delete notes",
        "Ver relatos" => "View reports",
        "Criar relatos" => "Create reports",
        "Editar relatos" => "Edit reports",
        "Excluir relatos" => "Delete reports",
        "Ver agentes" => "View agents",
        "Ver atualizações de agentes" => "View agent updates",
        "Registrar atualizações de agentes" => "Record agent updates",
        "Editar atualizações de agentes" => "Edit agent updates",
        "Excluir atualizações de agentes" => "Delete agent updates",
        "Ver etapas de desenvolvimento" => "View development stages",
        "Criar etapas de desenvolvimento" => "Create development stages",
        "Editar etapas de desenvolvimento" => "Edit development stages",
        "Excluir etapas de desenvolvimento" => "Delete development stages",
        "Esse identificador de projeto já existe" => "This project ID already exists",
        "Já existe um arquivo nesse destino" => "A file already exists at this destination",
        "O caminho do backup não é válido" => "The backup path is invalid",
        "Gravar a cópia do banco" => "Could not write the database backup",
        "Instruções maiores que 32 KB" => "Instructions exceed 32 KB",
        "A permissão aponta para um projeto inexistente" => {
            "This permission references a missing project"
        }
        "A conexão contém uma ação desconhecida" => {
            "The connection contains an unknown permission"
        }
        "Ative a conexão antes de gerar uma credencial" => {
            "Enable the connection before issuing a credential"
        }
        "Banco local indisponível" => "Local database unavailable",
        "Projeto não encontrado" => "Project not found",
        "Limite de revisões atingido" => "Revision limit reached",
        "Nome de projeto inválido" => "Invalid project name",
        "Registro inválido" => "Invalid record",
        "O registro foi excluído" => "This record was deleted",
        "O registro a editar não existe mais" => "This record no longer exists",
        "Registro não encontrado" => "Record not found",
        "Tarefa não encontrada" => "Task not found",
        "Item do checklist não encontrado" => "Checklist item not found",
        "O checklist mudou. Consulte o item novamente antes de atualizar" => {
            "The checklist changed. Refresh the item before editing it"
        }
        "Nome inválido" => "Invalid name",
        "Identificador inválido" => "Invalid ID",

        "Pasta de dados local do Codex indisponível." => {
            "The local Codex data folder is unavailable."
        }
        "Pasta local do projeto indisponível." => "The local project folder is unavailable.",
        "Ler o índice local de chats do Codex" => "Could not read the local Codex chat index",
        "Identificar chats vinculados ao projeto" => {
            "Could not identify chats linked to this project"
        }
        "Chat sem identificador válido." => "The chat ID is invalid.",
        "Executável local do Codex indisponível." => "The local Codex executable is unavailable.",
        "Pasta de dados do hub indisponível." => "The hub data folder is unavailable.",
        "Os IDs do projeto diferem da autorização local de publicação." => {
            "Project IDs differ from the locally approved publishing destination."
        }
        "Informe uma revisão válida." => "Enter a valid revision.",
        "Preencha título público, descrição do jogo e descrição da versão." => {
            "Enter the public title, game description and release notes."
        }
        "Os textos excedem o tamanho da integração Roblox." => {
            "The text exceeds the limit for the Roblox integration."
        }
        "O Codex não confirmou o enfileiramento do pedido." => {
            "Codex did not confirm that the request was queued."
        }
        "Iniciar o Codex local" => "Could not start the local Codex application",
        "Ler a saída do Codex" => "Could not read the Codex output",
        "Ler os erros do Codex" => "Could not read the Codex error output",
        "Tempo esgotado ao aguardar o Codex. Consulte o chat gerente antes de repetir." => {
            "Codex timed out. Check the manager chat before retrying."
        }
        "Falha ao ler a saída do Codex" => "Could not read the Codex output",
        "Falha ao ler os erros do Codex" => "Could not read the Codex error output",
        "Lista de chats ausente" => "No chat list available",
        "Use 127.0.0.1, ::1 ou o endereço privado deste PC na rede local." => {
            "Use 127.0.0.1, ::1 or this PC's private address on the local network."
        }
        "Não foi possível criar o executor do MCP." => "Could not create the MCP runtime.",
        "Não foi possível iniciar a execução do servidor MCP." => {
            "Could not start the MCP server."
        }
        "Identidade local do MCP inválida." => "Invalid local MCP identity.",
        "Não foi possível guardar a identidade TLS." => "Could not save the TLS identity.",
        "Não foi possível ler a identidade TLS." => "Could not read the TLS identity.",
        _ => label,
    }
}

/// Worker messages arrive in the original language; resolve them when displayed.
pub(super) fn message(source: &str) -> Cow<'_, str> {
    if english() {
        if let Some(path) = source.strip_prefix("Backup gravado em ") {
            return Cow::Owned(format!("Backup saved to {path}"));
        }
        if let Some(address) = source
            .strip_prefix("Não foi possível usar o endereço ")
            .and_then(|s| s.strip_suffix('.'))
        {
            return Cow::Owned(format!("Could not use address {address}."));
        }
        if let Some(detail) = source.strip_prefix("O Codex recusou o pedido. ") {
            return Cow::Owned(format!("Codex declined the request. {detail}"));
        }
        if let Some(field) = source.strip_prefix("O campo ").and_then(|s| {
            s.strip_suffix(" foi alterado em outra edição. Atualize a ficha e tente novamente")
        }) {
            return Cow::Owned(format!(
                "The {field} field changed in another edit. Refresh and try again."
            ));
        }
    }
    Cow::Borrowed(tr(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_visible_language_and_preserves_paths() {
        set_english(true);
        assert_eq!(tr("Dados do projeto"), "Project details");
        assert_eq!(tr("Criar tarefas"), "Create tasks");
        for (_, label, _) in crate::store::ACTIONS
            .iter()
            .chain(crate::store::HUB_ACTIONS)
        {
            assert_ne!(tr(label), *label, "missing permission label: {label}");
        }
        assert_eq!(
            message("Backup gravado em D:/Projetos/a.sqlite3"),
            "Backup saved to D:/Projetos/a.sqlite3"
        );
        set_english(false);
        assert_eq!(tr("Criar tarefas"), "Criar tarefas");
    }
}

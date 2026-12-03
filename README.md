<p align="center">
  <img src="assets/hub.png" width="76" height="76" alt="Ícone do Hub de Projetos">
</p>

<h1 align="center">Hub de Projetos</h1>

<p align="center">
  Organize seus projetos, acompanhe o que está em andamento e compartilhe o contexto do trabalho com seus agentes.
</p>

<p align="center">
  <a href="https://github.com/samvieiracar-debug/Hubber/releases/latest"><strong>Baixar para Windows</strong></a>
  · <a href="#primeiros-passos">Primeiros passos</a>
  · <a href="docs/GUIA.md">Manual de uso</a>
</p>

![Tela inicial do Hub com cartões de três projetos de demonstração, busca e opções de lista e ordenação](docs/imagens/projetos.png)

O Hub é um aplicativo nativo para Windows. Cada projeto reúne ficha, quadro de tarefas, checklists, notas e histórico em um banco SQLite local. Você pode vincular a pasta do código, usar Git pela interface e dar a agentes acesso ao projeto via MCP com permissões por conexão.

## Primeiros passos

1. Baixe `Hub-de-Projetos-Setup-*.exe` na [última release](https://github.com/samvieiracar-debug/Hubber/releases/latest). Execute o instalador e abra o Hub pelo atalho.
2. Clique em **Novo projeto**. Em **Dados do projeto**, escreva a descrição, adicione um guia para os agentes e escolha a pasta do código, se houver.
3. Abra **Atividades**, crie uma tarefa e registre os próximos passos no checklist. Na tela inicial, alterne entre **Cartões** e **Lista** para navegar pelos projetos.

## Como o trabalho flui

```mermaid
flowchart TD
    A["Crie a ficha do projeto"] --> B["Organize as tarefas e os checklists"]
    B --> C["Trabalhe e registre o progresso"]
    B -->|Acesso opcional| D["Conecte um agente pelo MCP"]
    D -->|"Conforme as permissões"| C
    C -->|Com repositório vinculado| E["Revise as mudanças e publique pelo Git"]
    C --> F["Consulte o histórico e faça backup quando precisar"]
    E --> F
```

## Veja o Hub em uso

### Acompanhe as atividades

O quadro separa as tarefas por etapa. Abra um cartão para ver a descrição e o checklist. O painel também guarda versões, anotações e relatos do projeto.

![Quadro do projeto Atlas de Trilhas com atividade em foco e cinco colunas de trabalho](docs/imagens/quadro.png)

### Revise e publique código

Na aba **Git**, confira o diff, escolha os arquivos do commit e revise o destino antes de publicar. Cada projeto pode ter seu próprio repositório e branch no GitHub.

![Aba Git com dois arquivos alterados selecionados, ações de diff e botão Revisar commit](docs/imagens/git.png)

### Compartilhe contexto com agentes

O MCP (Model Context Protocol) conecta um cliente de agentes ao Hub. Em **MCP e permissões**, crie a conexão, escolha os projetos e defina o que o agente pode consultar ou editar. O cliente recebe o guia de uso e as instruções salvas para aquele acesso.

![Painel MCP com duas conexões de demonstração e o controle para ligar o servidor local](docs/imagens/mcp.png)

*As capturas usam projetos fictícios em um perfil de demonstração.*

## Continue pelo manual

O [manual de uso](docs/GUIA.md) explica como configurar as pastas, instalar atualizações, salvar e restaurar backups, sincronizar dois PCs e conectar um cliente MCP. Também inclui os passos de Git e de compilação no Windows.

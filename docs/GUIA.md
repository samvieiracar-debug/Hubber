# Manual do Hub de Projetos

[Voltar à apresentação do Hub](../README.md)

Use este guia para instalar o Hub, montar seu primeiro quadro e configurar as integrações à medida que precisar delas.

- [Instalar e atualizar](#instalar-e-atualizar)
- [Projetos e atividades](#projetos-e-atividades)
- [Preferências e pastas](#preferências-e-pastas)
- [Backup e sincronização entre PCs](#backup-e-sincronização-entre-pcs)
- [Git do projeto](#git-do-projeto)
- [Conectar por MCP](#conectar-por-mcp)
- [Compilar e distribuir](#compilar-e-distribuir)

## Instalar e atualizar

Baixe `Hub-de-Projetos-Setup-*.exe` na [última release do Hubber](https://github.com/samvieiracar-debug/Hubber/releases/latest). Execute o instalador e abra **Hub de Projetos** pelo atalho. Um perfil novo começa vazio. A desinstalação está disponível no menu Iniciar e em **Aplicativos instalados** do Windows.

### Escolher ou reutilizar um perfil

O instalador preenche os caminhos do programa, do banco e da pasta padrão de projetos. Na primeira instalação, você pode aceitar os caminhos ou escolher outros. O perfil padrão do Windows usa `%LOCALAPPDATA%\HubProjetos`. Confira o caminho do banco em **Configurações → Pastas**.

Quando o instalador encontra uma instalação compatível ou o atalho da edição portátil, ele oferece **Atualizar**. Use **Manter o perfil atual** para continuar com as fichas e o histórico existentes. Escolha **Começar sem projetos e guardar os dados anteriores neste PC** se quiser usar outro perfil vazio. O instalador sugere uma pasta livre para o novo banco.

Para mover o executável de uma instalação registrada, desinstale mantendo os dados e escolha o novo destino ao reinstalar.

### Atualizar pelo app

O Hub verifica as releases ao abrir. Em **Configurações → Atualizações**, você pode desligar essa consulta ou clicar em **Verificar agora**. Quando houver uma versão nova, clique em **Baixar e atualizar**. O Hub confere o tamanho, o SHA-256 e a versão do instalador, fecha a janela e abre o Inno Setup para você confirmar.

![Configurações de atualizações com a versão do app, o repositório Hubber e o controle de consulta automática](imagens/atualizacoes.png)

## Projetos e atividades

1. Na tela **Projetos**, clique em **Novo projeto** e informe o nome.
2. Em **Dados do projeto**, use **Editar dados** para registrar a descrição, o status e o guia para os agentes. Use **Pastas** para vincular os diretórios do projeto.
3. Em **Atividades**, crie as tarefas, escolha prioridade e etapa e marque os itens do checklist conforme o trabalho avança.

![Ficha de demonstração com resumo, descrição, guia para agentes e referência ao código](imagens/ficha.png)

Na tela inicial, escolha **Cartões** ou **Lista** e use **Ordenar por** para encontrar os projetos pelo nome, pela ordem de cadastro ou pelo número de atividades em andamento. Na lista, **Abrir em** leva direto ao quadro, à ficha, ao Git, às versões ou ao backup.

![Lista com três projetos de demonstração, controles de ordenação, detalhes expansíveis e botões Abrir em](imagens/lista.png)

A aba **Agente** mostra a atividade em foco e as atualizações por agente. Em **Versões e commits**, **Anotações** e **Relatos dos chats**, você pode registrar entregas, decisões e evidências.

Em **Dados do projeto → Integrações**, você pode associar os chats do Codex à pasta do projeto e configurar uma experiência do Roblox. Essas autorizações valem neste PC. **Solicitar atualização no Roblox** pede confirmação antes de encaminhar os metadados do jogo ao chat gerente. O painel mostra o enfileiramento e a confirmação da alteração em estados diferentes.

## Preferências e pastas

Em **Configurações → Aparência e idioma**, escolha português ou inglês e tema claro, escuro ou do Windows. Ative **Reduzir movimento** para desativar as transições do Hub. O app também respeita a preferência de animação do Windows.

Em **Configurações → Pastas**, confira os destinos que o Hub usa.

| Pasta | O que guarda |
| --- | --- |
| Banco de dados | O SQLite do Hub inteiro, com fichas, quadros e histórico. Feche as janelas e reabra o Hub para concluir uma transferência agendada. |
| Pasta padrão de projetos | Uma subpasta para cada projeto novo. |
| Código do projeto | Os arquivos de trabalho do projeto. Esta é a pasta usada pelo Git. |
| Ficha do projeto | A exportação JSON daquele projeto quando a pasta é configurada. |

## Backup e sincronização entre PCs

### Escolher a operação

| Operação | Onde encontrar | Quando usar |
| --- | --- | --- |
| Backup local | **Backup local**, na barra superior | Guardar uma cópia do banco inteiro no PC. |
| Backup na nuvem | **Backup na nuvem**, na tela inicial | Guardar uma cópia do Hub no destino configurado. Se o GitHub for público, a cópia inclui os dados compartilháveis das fichas, dos quadros e dos históricos. |
| Backup de um projeto | **Backup do projeto**, na barra lateral da ficha | Copiar ou restaurar a ficha, o quadro, os checklists e o histórico de um projeto. |
| Sincronizar PCs | **Sincronizar PCs**, em **Configurações → Nuvem** | Trazer e combinar mudanças entre instalações que usam o mesmo destino. |

Ao restaurar, confira a confirmação. O Hub guarda uma cópia do estado local anterior e preserva as credenciais e as preferências do PC.

![Tela Backup do projeto com opções de cópia e restauração na nuvem e no PC](imagens/backup.png)

### Configurar um provedor

Em **Configurações → Nuvem**, selecione o provedor e conecte a conta. O botão de entrada abre o navegador padrão do Windows. Depois da autorização, preencha o destino e clique em **Salvar e usar este destino**.

- **Google Drive** usa **Entrar com Google no navegador ↗**. Na primeira configuração, preencha o **Client ID** e o **Client Secret** de um aplicativo OAuth para computador ou importe o JSON dele. O Hub guarda o registro neste PC, protege o segredo com o Windows e reutiliza autorizações existentes. Use `root` para Meu Drive. No segundo PC, use o mesmo cliente OAuth, a mesma conta e o mesmo destino. [Autorização Google para aplicativos desktop](https://developers.google.com/identity/protocols/oauth2/native-app)
- **GitHub** usa **Entrar com GitHub** com o Git Credential Manager do Git para Windows. Em **Configurações → Nuvem → GitHub**, **Código do projeto** vincula um repositório e uma branch a cada ficha. **Backup e sincronização** escolhe onde guardar as fichas e os quadros. Os dois seletores permitem filtrar por repositórios públicos ou privados em que a conta pode gravar. Para autorizar um backup público, confira o nome do repositório e confirme que o conteúdo pode ser lido por qualquer pessoa. O caminho inicial é `backups/hub.sqlite3`. Quem usa token pessoal também pode configurar o backup. [Git Credential Manager para GitHub](https://github.com/git-ecosystem/git-credential-manager/blob/main/docs/github.md)
- **Azure Blob Storage** usa **Entrar com Microsoft**. Configure o ID de um aplicativo público de desktop do Microsoft Entra com redirecionamento `http://localhost` e permissão delegada `Azure Storage / user_impersonation`. Para um aplicativo de locatário único, informe também o ID do diretório. A conta precisa de acesso de dados ao contêiner, como **Storage Blob Data Contributor**. Você também pode usar assinatura SAS. Informe a URL HTTPS do arquivo de backup. [Aplicativos desktop no Entra](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-registration) · [Acesso a blobs com Microsoft Entra](https://learn.microsoft.com/en-us/azure/storage/blobs/authorize-access-azure-active-directory)

**Verificar alterações e enviar backup a cada 2 horas** cria uma tarefa no Agendador do Windows. Ela funciona com a sessão do usuário aberta, mesmo depois de fechar a janela do Hub. Uma verificação com conteúdo idêntico ao último backup registrado pula o envio. A desinstalação remove o agendamento padrão.

### Primeiro login sem um aplicativo registrado

**Google Drive.** No Google Cloud, escolha ou crie um projeto e ative a API do Drive. Na plataforma de autenticação Google, configure o nome do aplicativo e o público. Se escolher público externo em modo de teste, adicione sua conta aos usuários de teste. Em **Clientes**, crie um cliente do tipo **Aplicativo para computador**. Em **Configurações → Nuvem → Google Drive**, copie o **Client ID** e o **Client Secret** para os campos correspondentes ou use **Importar JSON do aplicativo…**. Clique em **Entrar com Google no navegador ↗**, escolha sua conta e autorize o Drive. Ao voltar ao Hub, confira a pasta e clique em **Salvar e usar este destino**. [Ativar API do Drive](https://console.cloud.google.com/apis/library/drive.googleapis.com) · [Criar cliente OAuth](https://console.cloud.google.com/auth/clients)

Para um aplicativo externo com publicação **Em testes**, o Google dá à autorização de renovação do Drive uma validade de sete dias. Para manter os backups automáticos depois desse período, conclua a publicação adequada ao seu público ou autorize a conta novamente. [Validade dos tokens de renovação do Google](https://developers.google.com/identity/protocols/oauth2#expiration)

**Microsoft Azure.** Em **Registros de aplicativo**, registre o Hub no diretório que contém sua conta de trabalho. Em **Autenticação**, adicione a plataforma de desktop e o endereço de retorno `http://localhost`. Em **Permissões de API**, adicione a permissão delegada `Azure Storage / user_impersonation`. Copie o **ID do aplicativo (cliente)** e, para aplicativo de locatário único, o **ID do diretório (locatário)** para o Hub. Salve e clique em **Entrar com Microsoft**. O contêiner de backup deve existir e sua conta precisa ter acesso de dados a ele. [Registros de aplicativo no Azure](https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade)

### Sincronizar dois computadores

Para trabalhar em dois computadores, configure o mesmo destino em ambos e clique em **Sincronizar PCs** após editar ou ao trocar de máquina. O Hub compara os dados com a última sincronização, combina mudanças independentes e pede uma decisão por campo quando ambos mudaram o mesmo valor. A sincronização utiliza um documento próprio. As permissões, vínculos locais com o Codex e caminhos particulares ficam neste PC. O Hub filtra padrões conhecidos de credenciais nos campos compartilhados. Inclua nas fichas apenas conteúdo que possa ser lido pelas pessoas com acesso ao destino. O backup geral fica disponível para recuperação.

O documento de sincronização `hub-sync.json` aceita até **256 MiB no Azure**, **100 MB no GitHub** e **4 MiB no Google Drive**. O Hub processa esse JSON em memória durante a comparação. Os backups SQLite completos ou individuais são enviados em fluxo e admitem até **2 GiB no Azure e no Drive**, e **100 MB no GitHub**. [Limites da API de conteúdo do GitHub](https://docs.github.com/en/rest/repos/contents) · [Modalidades de upload do Drive](https://developers.google.com/workspace/drive/api/guides/manage-uploads)

Atualize os dois PCs para a versão 0.2.6 ou posterior para sincronizar exclusões. O Hub lê documentos de sincronização anteriores e grava o formato v3 quando precisa transmitir uma exclusão. O histórico de versões do provedor pode conservar cópias antigas.

Em um repositório público do GitHub, o backup inclui os dados compartilháveis das fichas, quadros e históricos. As configurações locais e os acessos MCP ficam no computador. Confira o texto das fichas antes de autorizar a publicação.

## Git do projeto

Em **Dados do projeto → Configurar repositório**, entre com GitHub, escolha o repositório e a branch e clique em **Salvar no projeto**. Uma ficha que só tem nome já pode guardar esse vínculo. Você também pode escolher a ficha em **Configurações → Nuvem → GitHub → Código do projeto**.

Escolha a pasta de código em **Dados do projeto → Pastas**. Na aba **Git**, clique em **Confiar nesta pasta neste PC** para lembrar sua escolha ao reabrir o Hub, ou em **Só nesta sessão** para liberar até fechar o app. Use **Esquecer pasta** para revogar o acesso. Cada PC tem suas próprias autorizações.

Se a pasta ainda estiver sem repositório, o Hub mostra **Pasta sem repositório Git**. Confira a pasta e a branch inicial e clique em **Configurar ambiente Git** para criar o repositório ali. Se faltar a identidade do Git, preencha o nome e o e-mail de autor e clique em **Salvar identidade neste repositório**.

Em **Arquivos alterados**, a lista abre com todos os arquivos marcados. Clique no nome para tirar ou incluir um arquivo, ou use **Desmarcar todos** e **Selecionar todos** para mudar a lista inteira. **Ver diff** mostra o conteúdo e preserva a seleção. Com pelo menos um arquivo marcado, clique em **Revisar commit**, confira a lista, escreva a mensagem e confirme em **Criar commit**. Para enviar ao GitHub, clique em **Revisar push…**, confira a conta, o repositório e a branch e confirme em **Publicar commits**.

Em **Versões e commits**, **Abrir Git do projeto** leva a esse mesmo fluxo. Use **Registrar commit existente** para anotar na ficha um commit já criado.

Se o GitHub tiver commits que faltam no branch local, use **Integrar do GitHub** na aba **Git**. A integração usa o repositório e o branch exibidos ali e requer que as alterações locais já tenham sido commitadas. Se os dois repositórios do projeto foram inicializados separadamente, marque **Juntar históricos iniciados separadamente** na confirmação. Em caso de conflito, salve os arquivos corrigidos no seu editor, clique em **Marcar resolvido** e depois em **Concluir merge**. Confira o resultado antes de usar **Revisar push…**.

Os comandos **Pull** e **Push** do remoto configurado usam o Git instalado no Windows e as credenciais do Git neste PC. O pull aceita avanço direto. Se o projeto depende de hooks locais de pré-push, como Git LFS, use esse fluxo com o remoto correspondente.

## Excluir um projeto

Abra **Dados do projeto → Excluir projeto…** e confira o nome na confirmação. O Hub remove a ficha, o quadro, o histórico e os acessos MCP desse projeto. A pasta de código, os arquivos exportados, os backups anteriores e o repositório no GitHub ficam preservados. Na próxima sincronização, outros PCs com a versão 0.2.6 ou posterior recebem a exclusão. Se alguém editou a ficha em paralelo, o Hub pede que você escolha qual alteração manter.

## Conectar por MCP

1. Abra **MCP e permissões → Nova conexão**, selecione o perfil de acesso e os projetos e escreva as instruções para essa conexão. Emita a chave e guarde-a no cliente autorizado.
2. Clique em **Ligar MCP**. Para usar no mesmo computador, mantenha o endereço padrão `127.0.0.1:8765`. Para outro computador, informe o endereço privado do PC na rede local e use a URL mostrada no app.
3. Na rede local, use o certificado público que o hub mostra para habilitar a confiança no cliente. Compartilhe apenas o arquivo `.crt`. A chave privada continua no computador do hub. O firewall do host precisa aceitar a porta escolhida na rede em que você autorizar o acesso.
4. Configure o cliente para **Streamable HTTP**, com o cabeçalho `Authorization: Bearer` e a chave emitida. Prefira a configuração de variável de ambiente do cliente para guardar a chave. No Codex, a entrada fica assim

   ```toml
   [mcp_servers.hub_projetos]
   url = "http://127.0.0.1:8765/mcp"
   bearer_token_env_var = "HUB_PROJETOS_MCP_TOKEN"
   ```

   Substitua a URL se tiver escolhido outra porta ou a rede local. As sessões que usam essa entrada recebem as permissões da mesma conexão. Use outra credencial nas sessões que precisam de permissões diferentes.
5. Na conexão, o cliente já recebe o guia em `initialize.instructions`. Ele descreve as ferramentas liberadas e inclui as instruções personalizadas. O agente usa `get_project_context` para consultar o projeto escolhido, suas permissões e a atividade em foco. Com `known_revision`, uma consulta repetida devolve apenas a confirmação quando o projeto continua igual.

### Chave e conexões abertas

Em **MCP e permissões**, use **Copiar chave** no cartão da conexão para copiar a credencial atual. O Windows protege a cópia neste PC. Chaves emitidas antes da versão 0.2.7 passam a poder ser copiadas assim que um cliente se autentica com elas. Se tanto o Hub antigo quanto todos os clientes perderam a chave, use **Salvar e emitir chave** para substituí-la.

O indicador no rodapé conta as conexões HTTP autenticadas que permanecem abertas. Um cliente ocioso pode fechar a conexão e reabri-la ao chamar o MCP.

### Ficha, instruções e configurações pelo MCP

Em **MCP e permissões → Editar conexão**, escolha o projeto e as permissões de edição da ficha e do guia. Em **Configurações globais do Hub**, escolha as permissões para pastas e backup. Após salvar, reconecte o cliente para que ele receba o catálogo atualizado.

- `get_project_context` e `update_project` permitem ler e editar nome, descrição e demais campos da ficha. Para um texto longo, consulte o campo individual e use a revisão retornada ao editar.
- `update_project_guide` altera o **Guia para agentes** do projeto. A revisão vem de `get_project_context` com `section="guide"`.
- `get_project_settings` e `update_project_settings` consultam e configuram as pastas de código e da ficha, o repositório de código e a branch.
- `get_hub_settings` e `update_hub_settings` consultam e alteram as pastas padrão e do banco, o provedor, o destino e o agendamento de backup. A mudança da pasta do banco é aplicada na próxima abertura. A autorização da conta de nuvem acontece no aplicativo. Para escolher um repositório público no GitHub, a conexão precisa da permissão correspondente e deve confirmar o nome do destino.

### Criar um projeto com uma conexão livre

Em **MCP e permissões → Editar conexão**, marque **Permitir criar projetos**. Selecione quais permissões a conexão receberá nas fichas que cadastrar. **Apenas criar** permite registrar a ficha. **Somente leitura**, **Acesso total** e **Permissões individuais** também controlam o trabalho posterior. As permissões sobre fichas existentes continuam na lista por projeto. Salve e reconecte o cliente para atualizar o catálogo de ferramentas.

O agente pode chamar `create_project` informando `name`, mesmo com o Hub vazio. A resposta fornece o `project_id` para as próximas operações. Para repetir com segurança após perder uma resposta, envie o mesmo `request_id` e nome na nova tentativa. A criação fica registrada no histórico.

### Commit e push pelo MCP

Em **MCP e permissões → Editar conexão → Permissões por projeto**, habilite as operações Git que a conexão pode executar. Na aba **Git** do projeto, use **Confiar nesta pasta neste PC** ou **Só nesta sessão** para autorizar o clone neste computador. Para publicar, escolha o repositório de código e a branch em **Dados do projeto → Configurar repositório** e conecte a conta do GitHub.

| Ferramenta | Como o agente usa |
| --- | --- |
| `git_review` | Consulta branch, commit atual, destino e revisão. Com permissão de leitura de Git, lista arquivos alterados e mostra o diff do arquivo escolhido. |
| `git_commit` | Recebe a revisão, os caminhos selecionados e a mensagem. Cria o commit local nesses arquivos. |
| `git_push` | Depois de uma nova revisão, recebe a revisão e o destino conferido. Publica o commit na branch de código configurada para o projeto. |

As conexões existentes conservam as permissões anteriores. Depois de editar a conexão, reconecte o cliente para atualizar o catálogo e o guia.

### Formato e roteiro do agente

Em **MCP e permissões → Editar conexão**, escolha **Markdown**, **JSON** ou **YAML**. Markdown é o padrão de perfis novos e existentes. Ative **Incluir roteiro de colaboração** para o agente acompanhar atividades e validar etapas com você. Essa opção começa desligada e vale só para a conexão editada. Reconecte o cliente para receber o guia atualizado na abertura.

O cliente pode reler a versão atual em qualquer formato com `resources/read`. Os recursos `hub://instructions/guia-do-hub.md`, `hub://instructions/guia-do-hub.json` e `hub://instructions/guia-do-hub.yaml` também aparecem em `resources/list`. Todos usam as permissões da credencial apresentada. O Hub envia até 600 caracteres de instruções personalizadas na abertura e inclui a indicação de como continuar quando houver mais texto.

Clientes que desejam indicar um formato durante `initialize` podem informar `capabilities.experimental["hub-projetos/guide-format"].format` como `"md"`, `"json"` ou `"yaml"`. Essa extensão é opcional. Uma preferência ausente ou desconhecida usa o formato da conexão. Clientes que usam `server/discover` recebem o guia no formato salvo.

Fechar a janela encerra o MCP. Revogar uma conexão bloqueia as próximas chamadas dessa credencial.

## Compilar e distribuir

Na pasta do código, rode `cargo build --release --locked` com Rust 1.95 ou superior e as ferramentas de compilação C++ do Windows. Para executar a suíte, rode `cargo test --locked`. O aplicativo usa dependências Rust para a janela e o MCP e incorpora o motor SQLite no executável.

Para gerar uma versão de distribuição no Windows, use `installer/compilar-release.ps1`. O script remapeia o caminho do perfil do desenvolvedor nos diagnósticos incorporados ao executável. Passe o executável resultante ao parâmetro `-Executavel` de `installer/empacotar.ps1`.

Para publicar uma atualização do app, atualize sua versão no Cargo e publique uma tag estável `vX.Y.Z` no commit correspondente. Anexe `Hub-de-Projetos-Setup-X.Y.Z.exe` e o `hub-update.json` gerado por `installer/manifesto-atualizacao.ps1 -Instalador CAMINHO_DO_EXE` a uma release em rascunho. Compare o SHA-256 de cada arquivo no GitHub com o arquivo local antes de publicar. O manifesto permite que o Hub consulte a release quando a API atinge o limite de requisições. O Hub exibe a versão do app. A versão de arquivo Windows do instalador acrescenta um quarto componente zero.

Para distribuir um instalador com seu próprio registro de aplicativo e habilitar a entrada pelo navegador no primeiro uso, `installer/empacotar.ps1` aceita `-ClienteGoogleDesktop <caminho-do-JSON>`, `-AplicativoAzure <ID-público>` e `-LocatarioAzure <ID-opcional>`. O empacotador seleciona apenas os campos do registro de desktop solicitado. Cada usuário autoriza a própria conta no navegador.

#ifndef HubVersion
  #error Informe HubVersion ao compilar.
#endif
#ifndef HubBinary
  #error Informe o caminho de HubBinary ao compilar.
#endif
#ifndef BuildDir
  #error Informe BuildDir ao compilar.
#endif

#ifdef TestRoot
  #ifndef TestId
    #error Informe um TestId exclusivo para o ensaio isolado.
  #endif
  #define InstallId TestId
  #define InstallDir TestRoot + "\Programs\Hub de Projetos"
  #define DesktopDir TestRoot + "\Desktop"
  #define MenuDir TestRoot + "\Menu"
  #define DisplayName "Hub de Projetos (ensaio isolado)"
#else
  #define InstallId "2044e8ba-e4ef-4932-8f79-b3070285e3e6"
  #define InstallDir "{localappdata}\Programs\Hub de Projetos"
  #define DesktopDir "{userdesktop}"
  #define MenuDir "{userprograms}\Hub de Projetos"
  #define DisplayName "Hub de Projetos"
#endif

[Setup]
AppId={#InstallId}
AppName={#DisplayName}
AppVersion={#HubVersion}
AppVerName={#DisplayName} {#HubVersion}
DefaultDirName={#InstallDir}
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=..\assets\hub.ico
SetupMutex={#InstallId}-Setup
UninstallDisplayIcon={app}\Hub de Projetos.exe
OutputDir={#BuildDir}
OutputBaseFilename=Hub-de-Projetos-Setup-{#HubVersion}
VersionInfoVersion={#HubVersion}.0
VersionInfoDescription=Instalador do Hub de Projetos
Compression=lzma2
SolidCompression=yes
WizardStyle=modern dynamic
WizardImageFile=..\assets\hub.png
WizardSmallImageFile=..\assets\hub.png
WizardImageBackColor=none
DisableWelcomePage=no
DisableDirPage=no
DisableProgramGroupPage=yes
DisableReadyPage=no
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Files]
#ifdef HubOAuthApps
Source: "{#HubOAuthApps}"; DestDir: "{app}"; DestName: "oauth-apps.json"; Flags: ignoreversion
#endif
Source: "{#HubBinary}"; DestDir: "{app}"; DestName: "Hub de Projetos.exe"; Flags: ignoreversion
Source: "..\assets\hub.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{#DesktopDir}\Hub de Projetos"; Filename: "{app}\Hub de Projetos.exe"; WorkingDir: "{app}"; IconFilename: "{app}\hub.ico"; Check: CanWriteDesktopLink
Name: "{#MenuDir}\Hub de Projetos"; Filename: "{app}\Hub de Projetos.exe"; WorkingDir: "{app}"; IconFilename: "{app}\hub.ico"
Name: "{#MenuDir}\Desinstalar Hub de Projetos"; Filename: "{uninstallexe}"; WorkingDir: "{app}"

[Run]
#ifndef TestRoot
Filename: "{app}\Hub de Projetos.exe"; Parameters: "--migrar-agendamento"; Flags: runhidden waituntilterminated
#endif
Filename: "{app}\Hub de Projetos.exe"; Description: "Abrir Hub de Projetos"; WorkingDir: "{app}"; Flags: postinstall nowait skipifsilent unchecked

#ifndef TestRoot
[UninstallRun]
Filename: "{app}\Hub de Projetos.exe"; Parameters: "--remover-agendamento"; Flags: runhidden waituntilterminated skipifdoesntexist; RunOnceId: "RemoverAgendamentoDoHub"
#endif

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#InstallId}_is1';

var
  InstalledVersion, InstalledDir, LegacyTarget, CurrentData, CurrentProjects, FreshData: String;
  KeepDataChoice, FreshDataChoice, KeepProjectsChoice, FreshProjectsChoice, SuggestedProjects: String;
  DesktopLinkAllowed, HasProfile, LastFreshChoice, ConfiguredProjects, ExplicitProjects, Switching: Boolean;
  ProfilePage: TInputOptionWizardPage;
  FoldersPage: TInputDirWizardPage;

function CanWriteDesktopLink: Boolean;
begin
  Result := DesktopLinkAllowed;
end;

function DetectDesktopLink: String;
var
  Path, Target: String;
  Shell, Link: Variant;
begin
  Result := '';
  Path := ExpandConstant('{#DesktopDir}\Hub de Projetos.lnk');
  DesktopLinkAllowed := not FileExists(Path);
  if DesktopLinkAllowed then Exit;
  try
    Shell := CreateOleObject('WScript.Shell');
    Link := Shell.CreateShortcut(Path);
    Target := Link.TargetPath;
    DesktopLinkAllowed := (CompareText(ExtractFileName(Target), 'Hub de Projetos.exe') = 0)
      and (String(Link.Arguments) = '');
    if DesktopLinkAllowed and FileExists(Target) then
      Result := Target;
  except
    Log('Não foi possível ler o atalho existente. O atalho da Área de Trabalho será mantido.');
  end;
end;

function InitializeSetup: Boolean;
var
  ExistingNumber, PackageNumber: Int64;
begin
  Result := True;
  LegacyTarget := DetectDesktopLink;
  if RegQueryStringValue(HKCU, UninstallKey, 'DisplayVersion', InstalledVersion) then begin
    if not RegQueryStringValue(HKCU, UninstallKey, 'Inno Setup: App Path', InstalledDir) then
      RegQueryStringValue(HKCU, UninstallKey, 'InstallLocation', InstalledDir);
    if StrToVersion(InstalledVersion, ExistingNumber) and StrToVersion('{#HubVersion}', PackageNumber) then
      if ComparePackedVersion(ExistingNumber, PackageNumber) > 0 then begin
        SuppressibleMsgBox('A versão ' + InstalledVersion + ' já está instalada. Use um instalador dessa versão ou mais recente.', mbError, MB_OK, IDOK);
        Log('Instalação cancelada para proteger uma versão mais recente.');
        Result := False;
        Exit;
      end;
    Log('Instalação existente detectada, versão ' + InstalledVersion + '.');
  end else if LegacyTarget <> '' then
    Log('Edição portátil detectada pelo atalho da Área de Trabalho.');
end;

function QuotedPath(Value: String): String;
var
  I: Integer;
begin
  if Pos('"', Value) <> 0 then RaiseException('Uma pasta não pode conter aspas.');
  { Backslashes immediately before the closing quote must be doubled on Windows. }
  I := Length(Value);
  Result := '"' + Value;
  while I > 0 do begin
    if Value[I] <> '\' then Break;
    Result := Result + '\';
    I := I - 1;
  end;
  Result := Result + '"';
end;

function RunProfileCommand(const Exe, Args: String): String;
var
  ErrorFile, Parameters: String;
  Lines: TStringList;
  ExitCode: Integer;
begin
  ErrorFile := ExpandConstant('{tmp}\hub-installer-error.txt');
  if FileExists(ErrorFile) then DeleteFile(ErrorFile);
  Parameters := Args + ' --erro-instalação ' + QuotedPath(ErrorFile);
#ifdef TestRoot
  Parameters := Parameters + ' --data-dir ' + QuotedPath(ExpandConstant('{#TestRoot}\Dados pessoais'));
#endif
  if not Exec(Exe, Parameters, ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := 'Não foi possível iniciar o Hub. ' + SysErrorMessage(ExitCode)
  else if ExitCode <> 0 then begin
    Result := 'O Hub não conseguiu configurar o perfil (código ' + IntToStr(ExitCode) + ').';
    if FileExists(ErrorFile) then begin
      Lines := TStringList.Create;
      try
        Lines.LoadFromFile(ErrorFile);
        if Trim(Lines.Text) <> '' then Result := Trim(Lines.Text);
      finally
        Lines.Free;
      end;
    end;
  end else
    Result := '';
  if Result <> '' then Log(Result);
end;

function FreshRequested: Boolean;
var
  Value: String;
begin
  Value := ExpandConstant('{param:HUBNOVO|0}');
  if (Value <> '0') and (Value <> '1') then RaiseException('Use /HUBNOVO=0 ou /HUBNOVO=1.');
  Result := Value = '1';
end;

function SameFolder(const A, B: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(A), RemoveBackslashUnlessRoot(B)) = 0;
end;

procedure DataFolderChanged(Sender: TObject);
var
  NewSuggestion: String;
begin
  if Switching or ExplicitProjects or (HasProfile and not LastFreshChoice) then Exit;
  NewSuggestion := AddBackslash(FoldersPage.Values[0]) + 'Projetos';
  if SameFolder(FoldersPage.Values[1], SuggestedProjects) then
    FoldersPage.Edits[1].Text := NewSuggestion;
  SuggestedProjects := NewSuggestion;
end;

procedure ConfigureProfilePages;
var
  IniFile, ErrorMsg, OverrideData, OverrideProjects: String;
begin
  IniFile := ExpandConstant('{tmp}\hub-profile.ini');
  ExtractTemporaryFile('Hub de Projetos.exe');
  ErrorMsg := RunProfileCommand(ExpandConstant('{tmp}\Hub de Projetos.exe'),
    '--instalador-consultar ' + QuotedPath(IniFile));
  if ErrorMsg <> '' then RaiseException(ErrorMsg);
  CurrentData := GetIniString('Hub', 'DataDir', '', IniFile);
  CurrentProjects := GetIniString('Hub', 'ProjectsRoot', '', IniFile);
  FreshData := GetIniString('Hub', 'FreshDataDir', '', IniFile);
  if (CurrentData = '') or (FreshData = '') then RaiseException('O Hub retornou um perfil incompleto.');
  HasProfile := GetIniString('Hub', 'HasProfile', '0', IniFile) = '1';
  ConfiguredProjects := GetIniString('Hub', 'ProjectsConfigured', '0', IniFile) = '1';

  ProfilePage := CreateInputOptionPage(wpSelectDir, 'Projetos deste computador',
    'Como você quer abrir o Hub?', 'Encontramos dados de uma instalação anterior.', True, False);
  ProfilePage.Add('Usar meus projetos e configurações');
  ProfilePage.Add('Começar sem projetos e guardar os dados anteriores neste PC');
  ProfilePage.SelectedValueIndex := Ord(FreshRequested);
  LastFreshChoice := ProfilePage.SelectedValueIndex = 1;
  FoldersPage := CreateInputDirPage(ProfilePage.ID, 'Pastas do Hub',
    'Onde o Hub deve guardar seus dados?',
    'Você pode alterar estas pastas depois, nas configurações do Hub.', False, '');
  FoldersPage.Add('Banco de dados do Hub');
  FoldersPage.Add('Pasta padrão para novos projetos');
  OverrideData := ExpandConstant('{param:HUBDADOS|}');
  OverrideProjects := ExpandConstant('{param:HUBPROJETOS|}');
  KeepDataChoice := CurrentData;
  FreshDataChoice := FreshData;
  KeepProjectsChoice := CurrentProjects;
  if LastFreshChoice then begin
    if OverrideData <> '' then FreshDataChoice := OverrideData;
    FoldersPage.Edits[0].Text := FreshDataChoice;
  end else begin
    if OverrideData <> '' then KeepDataChoice := OverrideData;
    FoldersPage.Edits[0].Text := KeepDataChoice;
  end;
  if not HasProfile then KeepProjectsChoice := AddBackslash(KeepDataChoice) + 'Projetos';
  FreshProjectsChoice := AddBackslash(FreshDataChoice) + 'Projetos';
  if LastFreshChoice then FoldersPage.Edits[1].Text := FreshProjectsChoice
  else FoldersPage.Edits[1].Text := KeepProjectsChoice;
  SuggestedProjects := AddBackslash(FoldersPage.Values[0]) + 'Projetos';
  ExplicitProjects := OverrideProjects <> '';
  if OverrideProjects <> '' then FoldersPage.Edits[1].Text := OverrideProjects;
  FoldersPage.Edits[0].OnChange := @DataFolderChanged;
end;

procedure SwitchProfileFolder;
var
  Fresh: Boolean;
begin
  Fresh := ProfilePage.SelectedValueIndex = 1;
  if LastFreshChoice = Fresh then Exit;
  Switching := True;
  if Fresh then begin
    KeepDataChoice := FoldersPage.Values[0];
    KeepProjectsChoice := FoldersPage.Values[1];
    FoldersPage.Edits[0].Text := FreshDataChoice;
    FoldersPage.Edits[1].Text := FreshProjectsChoice;
  end else begin
    FreshDataChoice := FoldersPage.Values[0];
    FreshProjectsChoice := FoldersPage.Values[1];
    FoldersPage.Edits[0].Text := KeepDataChoice;
    FoldersPage.Edits[1].Text := KeepProjectsChoice;
  end;
  SuggestedProjects := AddBackslash(FoldersPage.Values[0]) + 'Projetos';
  LastFreshChoice := Fresh;
  Switching := False;
end;

function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := (PageID = ProfilePage.ID) and not HasProfile;
end;

function FolderError(const Value: String): String;
var
  Drive: String;
begin
  Result := 'Informe o caminho completo de uma pasta.';
  if (Value = '') or (Pos('"', Value) <> 0) then Exit;
  Drive := ExtractFileDrive(Value);
  if (Drive = '') or ((Copy(Drive, 1, 2) <> '\\') and
    (Copy(Value, Length(Drive) + 1, 1) <> '\')) then Exit;
  if FileExists(Value) then Result := 'O caminho escolhido aponta para um arquivo: ' + Value
  else Result := '';
end;

function HasContents(const Folder: String): Boolean;
var
  Entry: TFindRec;
begin
  Result := False;
  if FindFirst(AddBackslash(Folder) + '*', Entry) then begin
    try
      repeat
        if (Entry.Name <> '.') and (Entry.Name <> '..') then begin
          Result := True;
          Exit;
        end;
      until not FindNext(Entry);
    finally
      FindClose(Entry);
    end;
  end;
end;

function ValidateFolders: String;
var
  Data, Projects: String;
begin
  Data := Trim(FoldersPage.Values[0]);
  Projects := Trim(FoldersPage.Values[1]);
  FoldersPage.Edits[0].Text := Data;
  FoldersPage.Edits[1].Text := Projects;
  Result := FolderError(Data);
  if Result <> '' then Exit;
  if Projects <> '' then begin
    Result := FolderError(Projects);
    if Result <> '' then Exit;
  end;
  if ((ProfilePage.SelectedValueIndex = 1) or not SameFolder(Data, CurrentData)) and
      FileExists(AddBackslash(Data) + 'hub.sqlite3') then
    Result := 'Essa pasta já contém um banco do Hub. Escolha outra pasta para os dados.'
  else if (ProfilePage.SelectedValueIndex = 1) and DirExists(Data) and HasContents(Data) then
    Result := 'A pasta do novo banco precisa estar vazia. Escolha outra pasta.';
end;

function ValidateProgramFolder: String;
begin
  Result := '';
  if (InstalledDir <> '') and not SameFolder(WizardDirValue, InstalledDir) then
    Result := 'O Hub está instalado em ' + InstalledDir + '. Para trocar a pasta do programa, '
      + 'desinstale mantendo seus projetos e rode o instalador novamente.';
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  ErrorMsg: String;
begin
  ErrorMsg := '';
  if CurPageID = ProfilePage.ID then SwitchProfileFolder
  else if CurPageID = wpSelectDir then ErrorMsg := ValidateProgramFolder
  else if CurPageID = FoldersPage.ID then ErrorMsg := ValidateFolders;
  if ErrorMsg <> '' then begin
    Log(ErrorMsg);
    SuppressibleMsgBox(ErrorMsg, mbError, MB_OK, IDOK);
  end;
  Result := ErrorMsg = '';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := ValidateProgramFolder;
  if Result = '' then Result := ValidateFolders;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Mode, Projects, ErrorMsg: String;
  KeepUnconfigured: Boolean;
begin
  if CurStep <> ssInstall then Exit;
  Mode := 'manter';
  if ProfilePage.SelectedValueIndex = 1 then Mode := 'novo';
  KeepUnconfigured := WizardSilent and not ExplicitProjects and not ConfiguredProjects
    and HasProfile and (Mode = 'manter');
  if HasProfile and (Mode = 'manter') and SameFolder(CurrentData, FoldersPage.Values[0])
     and SameFolder(CurrentProjects, FoldersPage.Values[1]) and (ConfiguredProjects or KeepUnconfigured) then Exit;
  Projects := FoldersPage.Values[1];
  if KeepUnconfigured then Projects := '';
  ErrorMsg := RunProfileCommand(ExpandConstant('{tmp}\Hub de Projetos.exe'), '--instalador-aplicar '
    + QuotedPath(FoldersPage.Values[0]) + ' ' + QuotedPath(Projects) + ' ' + Mode);
  if ErrorMsg <> '' then RaiseException(ErrorMsg);
end;

function IsUpdate: Boolean;
begin
  Result := (InstalledVersion <> '') or (LegacyTarget <> '');
end;

procedure CenterWelcomeIcon(Image: TBitmapImage);
var
  Side: Integer;
begin
  Side := (Image.Width * 2) div 3;
  Image.SetBounds(Image.Left + (Image.Width - Side) div 2,
    Image.Top + (Image.Height - Side) div 2, Side, Side);
  Image.Anchors := [akLeft, akTop];
end;

procedure InitializeWizard;
var
  Details: String;
begin
  CenterWelcomeIcon(WizardForm.WizardBitmapImage);
  CenterWelcomeIcon(WizardForm.WizardBitmapImage2);
  ConfigureProfilePages;
  if not IsUpdate then Exit;
  if InstalledVersion <> '' then
    Details := 'Versão instalada: ' + InstalledVersion + '.'
  else
    Details := 'O atalho da Área de Trabalho aponta para uma cópia portátil. Ele passará a abrir a versão instalada. A cópia portátil será mantida.';
  WizardForm.WelcomeLabel1.Caption := 'Atualizar o Hub de Projetos';
  WizardForm.WelcomeLabel2.Caption := Details + #13#10#13#10
    + 'Versão deste pacote: {#HubVersion}.' + #13#10#13#10
    + 'Confira o perfil e as pastas nas próximas etapas.';
  WizardForm.WelcomeLabel1.AdjustHeight;
  WizardForm.WelcomeLabel2.AdjustHeight;
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectDir) and (InstalledDir <> '') then begin
    WizardForm.DirEdit.ReadOnly := True;
    WizardForm.DirBrowseButton.Enabled := False;
    WizardForm.SelectDirBrowseLabel.Caption := 'A atualização usa a pasta do programa instalado. Para mudar esse local, desinstale mantendo seus projetos e abra o instalador novamente.';
  end;
  if CurPageID = FoldersPage.ID then SwitchProfileFolder;
  if (CurPageID = wpReady) and IsUpdate then begin
    WizardForm.PageNameLabel.Caption := 'Pronto para atualizar';
    WizardForm.ReadyLabel.Caption := 'Confira as opções e clique em Atualizar para instalar a versão {#HubVersion}.';
    WizardForm.NextButton.Caption := '&Atualizar';
  end;
end;

function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo,
  MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := MemoDirInfo + NewLine + NewLine + 'Banco de dados do Hub' + NewLine
    + Space + FoldersPage.Values[0];
  if FoldersPage.Values[1] <> '' then
    Result := Result + NewLine + NewLine + 'Pasta padrão para novos projetos' + NewLine + Space + FoldersPage.Values[1];
  if HasProfile then begin
    Result := Result + NewLine + NewLine + 'Projetos deste computador' + NewLine + Space;
    if ProfilePage.SelectedValueIndex = 1 then Result := Result + 'Começar sem projetos'
    else Result := Result + 'Manter o perfil atual';
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  NewProfile: Boolean;
  ErrorMsg: String;
begin
  if CurUninstallStep <> usUninstall then Exit;
  NewProfile := FreshRequested;
  if not (UninstallSilent or NewProfile) then begin
    NewProfile := SuppressibleMsgBox(
      'Quer começar sem projetos na próxima instalação?' + #13#10#13#10
      + 'Escolha “Sim” para abrir uma lista vazia. Seu perfil atual ficará guardado neste computador.' + #13#10
      + 'Escolha “Não” para reabrir os mesmos projetos e configurações na próxima instalação.',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
  end;
  if NewProfile then begin
    ErrorMsg := RunProfileCommand(ExpandConstant('{app}\Hub de Projetos.exe'), '--instalador-novo');
    if ErrorMsg <> '' then RaiseException(ErrorMsg);
  end;
end;

; Instalador do KOMA para Windows (por usuário, sem administrador), adaptado da versão anterior do KOMA.
; Gerado por `cargo run -p koma-empacotar` (crates/empacotar) com -DVERSION, -DBUNDLE, -DOUTFILE e -DREMOVER.
; Instala por cima da versão anterior do KOMA: mesma pasta e mesma entrada de desinstalação. A biblioteca fica em
; %LOCALAPPDATA%\KOMA e as configurações em %APPDATA%\KOMA; nada disso é apagado aqui.
Unicode true
SetCompressor /SOLID lzma
!include "MUI2.nsh"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\KOMA"
!define WEBVIEW2 "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
Name "KOMA"
Caption "KOMA ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\KOMA"
RequestExecutionLevel user
ShowInstDetails nevershow
ShowUninstDetails nevershow
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "KOMA"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "FileDescription" "Instalador do KOMA"
VIAddVersionKey /LANG=0 "LegalCopyright" "Jean Vitor (GPL-3.0-or-later)"

!define MUI_ICON "${BUNDLE}\koma.ico"
!define MUI_UNICON "${BUNDLE}\koma.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\koma.exe"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Spanish"

LangString CloseKoma ${LANG_PORTUGUESEBR} "Feche o KOMA antes de continuar e clique em OK."
LangString CloseKoma ${LANG_ENGLISH} "Close KOMA before continuing, then click OK."
LangString CloseKoma ${LANG_SPANISH} "Cierre KOMA antes de continuar y haga clic en Aceptar."
LangString NotKoma ${LANG_PORTUGUESEBR} "A pasta escolhida já tem outros arquivos e não é uma instalação do KOMA. Escolha uma pasta vazia."
LangString NotKoma ${LANG_ENGLISH} "The chosen folder already has other files and is not a KOMA installation. Choose an empty folder."
LangString NotKoma ${LANG_SPANISH} "La carpeta elegida ya tiene otros archivos y no es una instalación de KOMA. Elija una carpeta vacía."
LangString NoWebView ${LANG_PORTUGUESEBR} "O KOMA precisa do Microsoft Edge WebView2, que não foi encontrado. Instale-o em go.microsoft.com/fwlink/p/?LinkId=2124703 antes de abrir o KOMA."
LangString NoWebView ${LANG_ENGLISH} "KOMA needs Microsoft Edge WebView2, which was not found. Install it from go.microsoft.com/fwlink/p/?LinkId=2124703 before opening KOMA."
LangString NoWebView ${LANG_SPANISH} "KOMA necesita Microsoft Edge WebView2, que no se encontró. Instálelo desde go.microsoft.com/fwlink/p/?LinkId=2124703 antes de abrir KOMA."

; KOMA aberto: um .exe em execução não abre para escrita (renomear ainda funcionaria). Nada é
; escrito nem apagado aqui. $R0 = o arquivo.
!macro EsperarFechar UN
Function ${UN}EsperarFechar
  IfFileExists $R0 0 fim
  de_novo:
  ClearErrors
  FileOpen $0 $R0 a
  IfErrors 0 livre
  MessageBox MB_OKCANCEL|MB_ICONEXCLAMATION "$(CloseKoma)" IDOK de_novo
  Abort
  livre:
  FileClose $0
  fim:
FunctionEnd
!macroend
!insertmacro EsperarFechar ""
!insertmacro EsperarFechar "un."

; A janela usa o WebView2 do sistema (vem no Windows 11 e na maioria dos Windows 10).
Function AvisarWebView2
  ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" "pv"
  StrCmp $0 "" 0 pronto
  ReadRegStr $0 HKCU "${WEBVIEW2}" "pv"
  StrCmp $0 "" 0 pronto
  ReadRegStr $0 HKLM "${WEBVIEW2}" "pv"
  StrCmp $0 "" 0 pronto
  MessageBox MB_OK|MB_ICONINFORMATION "$(NoWebView)"
  pronto:
FunctionEnd

; A pasta pode vir de /D= na linha de comando: só serve vazia ou com um KOMA (este ou o do Electron),
; porque a instalação apaga subpastas de lá.
Function ConferirPasta
  IfFileExists "$INSTDIR\koma.exe" ok
  IfFileExists "$INSTDIR\electron\KOMA.exe" ok
  FindFirst $0 $1 "$INSTDIR\*.*"
  laco:
  StrCmp $1 "" vazia
  StrCmp $1 "." proximo
  StrCmp $1 ".." proximo
  FindClose $0
  MessageBox MB_OK|MB_ICONSTOP "$(NotKoma)"
  Abort
  proximo:
  FindNext $0 $1
  Goto laco
  vazia:
  FindClose $0
  ok:
FunctionEnd

Section "KOMA"
  Call ConferirPasta
  StrCpy $R0 "$INSTDIR\koma.exe"
  Call EsperarFechar
  StrCpy $R0 "$INSTDIR\electron\KOMA.exe"
  Call EsperarFechar
  StrCpy $R0 "$INSTDIR\runtime\node.exe"
  Call EsperarFechar
  ; A versão anterior sai inteira (a do Electron também), para não sobrar arquivo velho.
  RMDir /r "$INSTDIR\electron"
  RMDir /r "$INSTDIR\server"
  RMDir /r "$INSTDIR\runtime"
  RMDir /r "$INSTDIR\telas"
  RMDir /r "$INSTDIR\models"
  ; O KOMA feito no Linux (alvo gnu) levava o carregador do WebView2 ao lado; o feito no Windows não.
  Delete "$INSTDIR\WebView2Loader.dll"
  SetOutPath "$INSTDIR"
  File /r "${BUNDLE}\*"
  WriteUninstaller "$INSTDIR\Desinstalar KOMA.exe"
  CreateShortcut "$SMPROGRAMS\KOMA.lnk" "$INSTDIR\koma.exe" "" "$INSTDIR\koma.ico" 0
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "KOMA"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Jean Vitor"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\koma.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Desinstalar KOMA.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  Call AvisarWebView2
SectionEnd

; Apaga só os arquivos e pastas que o pacote instalou (lista gerada em REMOVER) e a pasta, se ficar
; vazia. Sem koma.exe ao lado, o desinstalador foi copiado para outro lugar: não apaga nada.
Section "Uninstall"
  IfFileExists "$INSTDIR\koma.exe" +2
  Abort
  StrCpy $R0 "$INSTDIR\koma.exe"
  Call un.EsperarFechar
  Delete "$SMPROGRAMS\KOMA.lnk"
!include "${REMOVER}"
  Delete "$INSTDIR\Desinstalar KOMA.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd

# KOMA

**Escolha a obra. O KOMA faz o resto.** O KOMA é uma biblioteca pessoal de mangás, manhwas e manhuas para o computador. Você adiciona uma obra e ele encontra os capítulos, baixa as páginas, lê o texto dos balões, traduz e entrega as páginas prontas para ler no seu idioma.

Funciona no Linux (x86_64) e no Windows. É software livre, sem conta, sem servidor e sem telemetria. Foi escrito em Rust: um programa só, com a leitura dos balões e o desenho da tradução feitos no seu computador.

## O que ele faz

- **Biblioteca:** busca pelo título, com capa, sinopse e nomes alternativos, e filtros de gênero, público e situação. Acompanha favoritos, "continuar lendo", capítulos novos e o progresso de cada capítulo. Ao adicionar uma obra, você escolhe quais capítulos baixar e diz em qual parou de ler.
- **Fontes:** MangaDex, o WEBTOON oficial (episódios gratuitos) e a publicação original quando ela tem páginas públicas (Naver Webtoon). O Shonen Jump+ entra só como índice de capítulos, porque as páginas dele são protegidas. **O KOMA não traz nenhuma fonte não oficial.** Você pode adicionar seus próprios sites em **Preferências → Fontes**, por sua conta.
- **Conteúdo adulto:** desligado de início. Só aparece depois que você liga em **Preferências** e confirma a idade.
- **Leitura dos balões no computador:** os modelos de página e de borracha do próprio KOMA acham os balões e apagam o texto original; o PP-OCRv5 lê o texto (alfabeto latino, chinês e coreano). Tudo roda no processador ou na placa de vídeo.
- **Páginas traduzidas:** a tradução é desenhada dentro do balão. A página original fica a um clique.
- **Desempenho:** em **Preferências → Desempenho**, o KOMA escolhe um perfil para o seu computador (Leve, Equilibrado ou Máximo) e só usa a placa de vídeo quando ela é mais rápida. Dá para limitar o uso e deixar o KOMA desacelerar quando o computador esquentar.
- **Leitor:** rolagem contínua, rolagem automática, "Refazer este capítulo", **editor de balões** (corrija um texto e só aquela página é desenhada de novo; a correção entra no glossário da obra) e **Reportar erro**.
- **Segundo plano:** fechar a janela deixa o KOMA no ícone da bandeja. Ele pode iniciar com o computador, procura capítulos novos todo dia no horário que você escolher e avisa quando sai um.
- **Ler no celular (opcional):** pelo Wi-Fi de casa, com QR code e código de acesso. Nada fica exposto na internet.
- **AniList (opcional):** ao marcar um capítulo como lido, o seu progresso no AniList sobe.
- **Idiomas:** telas em português, inglês ou espanhol. Cada obra pode ser traduzida para português do Brasil, inglês, espanhol, francês, alemão ou italiano.
- **Dispositivo externo e nuvem (opcionais):** guarde os capítulos antigos num HD, pendrive ou pasta de rede, ou no Google Drive, OneDrive ou outro serviço do rclone. Cada capítulo vira um arquivo `.cbz`, que abre em qualquer leitor de quadrinhos.

## Quem traduz

Configure em **Preferências → Tradução**:

| Opção | Como funciona |
|---|---|
| **Google Tradutor (grátis)** | Sem conta nem chave. Fala por fala, sem o contexto do capítulo. |
| **DeepL API Free** | Grátis dentro da franquia mensal de uma conta DeepL API Free. A chave fica criptografada no KOMA. |
| **Assinatura Claude ou ChatGPT** | Usa o login do Claude Code ou do Codex deste computador, sem chave de API; consome o limite do seu plano. Traduz o capítulo inteiro com contexto. |
| **KPassword** | Vários provedores, com as chaves no cofre do KPassword (Linux). O KOMA nunca vê a chave. |
| **OpenRouter** | Chave guardada criptografada no KOMA; qualquer modelo do catálogo do OpenRouter. |

O texto só sai do computador depois que você autoriza o provedor.

## Instalar

Baixe o instalador na página de [Releases](https://github.com/mnstechbr/KOMA/releases):

- **Linux (Fedora e derivados):** o pacote `koma-<versão>.x86_64.rpm`.
- **Windows:** o `KOMA-Setup-<versão>.exe`. Ele instala para o seu usuário, sem pedir administrador, e precisa do WebView2, que já vem no Windows 11. Se algo falhar, abra um aviso em [Issues](https://github.com/mnstechbr/KOMA/issues).

## Montar a partir do código

Requisitos: Rust (edição 2024), o alvo `wasm32-unknown-unknown`, [trunk](https://trunkrs.dev/) e Git com [Git LFS](https://git-lfs.com/) (os modelos ficam em `models/`).

- **Windows:** o Visual Studio Build Tools com "Desenvolvimento para desktop com C++" (o compilador MSVC e o Windows SDK) e o [NSIS](https://nsis.sourceforge.io/) descompactado em `artifacts/runtimes/win32-x64/` (ou instalado, ou apontado por `KOMA_NSIS`).
- **Linux:** as bibliotecas do WebKitGTK 4.1, GTK 3, libsoup 3 e libayatana-appindicator; gerar o RPM pede o `rpm-build`.

```powershell
git lfs install
git clone https://github.com/mnstechbr/KOMA.git koma; cd koma
rustup target add wasm32-unknown-unknown
cargo install trunk --locked
cargo run -p koma-empacotar
```

No Windows sai o instalador em `target\pacote\KOMA-Setup-<versão>.exe`. No Linux sai a pasta `~/.cache/koma-rust/pacote/koma-<versão>` (rode o `instalar.sh` dela para instalar só para o seu usuário) e o RPM; `--sem-rpm` gera só a pasta. `--sem-compilar` reaproveita as telas e o programa já compilados. A compilação é pesada (vários minutos e alguns GB de memória).

## Onde ficam os dados

| O quê | Linux | Windows |
|---|---|---|
| Biblioteca, banco SQLite e páginas | `~/.local/share/koma/library` | `%LOCALAPPDATA%\KOMA\library` |
| Aplicativo instalado | `~/.local/share/koma/app/current` | `%LOCALAPPDATA%\Programs\KOMA` |

Para fazer backup, feche o KOMA (Sair, no menu do ícone da bandeja) e copie a pasta `library` inteira.

## Privacidade

O KOMA não tem conta, servidor nem telemetria. A biblioteca, a leitura dos balões e o progresso ficam no seu computador. Só sai dele:

- os pedidos às fontes das obras;
- o texto dos balões enviado ao provedor de tradução que você autorizar;
- os capítulos enviados para a nuvem que você conectar (opcional);
- o seu progresso enviado ao AniList, se você conectar (opcional).

## Licença

KOMA © Jean Vitor. Software livre sob a [GNU General Public License v3.0 ou posterior](LICENSE). As bibliotecas, modelos e fontes de terceiros usados pelo KOMA, com as licenças de cada um, estão em [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).

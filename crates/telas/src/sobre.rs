//! Sobre o KOMA: autoria, como funciona, privacidade e licenças.

use leptos::prelude::*;

use crate::i18n::{t, tv};
use crate::icones as i;
use crate::ui::icone;

pub const CRIADOR: &str = "Jean Vitor";
const PAPEL: &str = "Idealizador e Desenvolvedor Full Stack";
const LINKEDIN: &str = "https://www.linkedin.com/in/jean-vitor-16a19642a/";
const GITHUB: &str = "https://github.com/mnstechbr";

pub fn sobre() -> impl IntoView {
    let nome = [("name", &CRIADOR as &dyn std::fmt::Display)];
    view! {
        <div data-koma-about="">
            <header class="koma-page-head">
                <div>
                    <p class="koma-eyebrow">{t("Seu universo, quadro a quadro")}</p>
                    <h1>{t("Sobre o KOMA")}</h1>
                    <p>{t("Sua biblioteca pessoal de mangás, manhwas e manhuas, com descoberta de obras e preparação da leitura em português brasileiro.")}</p>
                </div>
            </header>
            <div class="koma-prose">
                <section class="koma-panel flex flex-col gap-3 p-7">
                    <p class="koma-eyebrow">{t("Criador")}</p>
                    <h2 class="koma-section-title">{CRIADOR}</h2>
                    <p class="font-semibold !text-[var(--ink)]">{t(PAPEL)}</p>
                    <p>{tv("O KOMA nasceu da visão de {name}: escolher uma obra e deixar o aplicativo organizar a coleta, a tradução e a leitura. Um projeto pessoal com identidade própria, desenvolvido a partir dessa direção e de tecnologias open source.", &nome)}</p>
                    <div class="koma-actions">
                        <a href=LINKEDIN target="_blank" rel="noreferrer" class="koma-outline-button">
                            {icone(i::LINKEDIN, 18, "", false)}
                            {tv("LinkedIn de {name}", &nome)}
                        </a>
                        <a href=GITHUB target="_blank" rel="noreferrer" class="koma-outline-button">
                            {icone(i::GITHUB, 18, "", false)}
                            {tv("GitHub de {name}", &nome)}
                        </a>
                    </div>
                </section>
                <section class="koma-box flex flex-col gap-3">
                    <h2>{icone(i::BOOK, 22, "", false)}{t("Da escolha à leitura")}</h2>
                    <p>{t("Adicione uma obra, acompanhe a preparação dos capítulos e atualize a biblioteca quando quiser buscar novidades. Importe também arquivos do seu computador. Os originais são preservados, e trechos que exigem conferência ficam sinalizados.")}</p>
                </section>
                <section class="koma-box flex flex-col gap-3">
                    <h2>{icone(i::HARD_DRIVE, 22, "", false)}{t("Biblioteca no seu computador")}</h2>
                    <p>{t("Imagens, OCR, biblioteca e progresso ficam no seu computador. A pesquisa e a coleta consultam fontes externas. A tradução e a revisão podem enviar diálogos aos provedores que você autorizar, usando suas credenciais pelo KPassword. Não é necessário criar uma conta no KOMA.")}</p>
                </section>
                <details class="koma-details">
                    <summary>{t("Licenças e componentes")}</summary>
                    <div>
                        <p>{t("O KOMA usa componentes open source. As licenças e os avisos de autoria desses componentes são preservados nos arquivos LICENSE e THIRD-PARTY-NOTICES do pacote. A autoria do KOMA é apresentada acima; esses avisos documentam a origem dos componentes.")}</p>
                        <p>{t("Fontes tipográficas: Dela Gothic One e IBM Plex Sans, ambas sob a SIL Open Font License 1.1.")}</p>
                    </div>
                </details>
            </div>
        </div>
    }
}

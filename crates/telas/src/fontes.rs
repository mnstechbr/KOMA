//! Fontes de obras: o que cada conector consegue (índice de capítulos e páginas).

use leptos::prelude::*;

use crate::i18n::t;

/// (nome, origem, tem índice, tem páginas, nota)
const FONTES: [(&str, &str, bool, bool, &str); 9] = [
    (
        "Shonen Jump+",
        "Japão",
        true,
        false,
        "Só o índice de capítulos: as páginas vêm protegidas (embaralhadas) e o KOMA não as desembaralha.",
    ),
    (
        "MANGA Plus",
        "Japão",
        false,
        false,
        "Conector de catálogo e páginas ainda não implementado.",
    ),
    (
        "Naver Webtoon",
        "Coreia",
        true,
        true,
        "Fonte original de muitos manhwas. Pesquisa pelo título coreano, índice público e páginas gratuitas, com OCR coreano local.",
    ),
    (
        "KakaoPage",
        "Coreia",
        false,
        false,
        "Vínculo original identificado; catálogo dinâmico e páginas ainda sem conector.",
    ),
    (
        "Lezhin Comics",
        "Coreia",
        true,
        false,
        "Consulta do índice público. Páginas com controle de acesso não são obtidas.",
    ),
    (
        "Kuaikan Manhua",
        "China",
        true,
        false,
        "Índice e prévias públicos. A consulta integral exige verificação da fonte; prévias não viram capítulos prontos.",
    ),
    (
        "Tencent Dongman",
        "China",
        true,
        false,
        "Consulta do índice público. O decodificador de páginas não está implementado.",
    ),
    (
        "WEBTOON",
        "Oficial (EN)",
        true,
        true,
        "Publicação oficial em inglês. Pesquisa automática pelo título; somente episódios gratuitos.",
    ),
    (
        "MangaDex",
        "Alternativa",
        true,
        true,
        "Pesquisa por títulos e aliases, metadados, capítulos e imagens públicas.",
    ),
];

pub fn fontes() -> impl IntoView {
    let sim = |b: bool| if b { "koma-yes" } else { "koma-no" };
    view! {
        <div>
            <a href="/inicio/secoes" class="koma-text-link koma-back">{t("← Biblioteca")}</a>
            <header class="koma-page-head">
                <div>
                    <h1>{t("Fontes de obras")}</h1>
                    <p>{t("O KOMA consulta os vínculos da publicação original e as fontes vinculadas à obra. A tabela distingue acompanhamento de catálogo e coleta de páginas. A disponibilidade de cada obra aparece nos detalhes depois de atualizar.")}</p>
                </div>
            </header>
            <div class="koma-table-wrap">
                <table class="koma-table">
                    <thead>
                        <tr>
                            <th>{t("Fonte")}</th>
                            <th>{t("Origem")}</th>
                            <th>{t("Índice de capítulos")}</th>
                            <th>{t("Coleta de páginas")}</th>
                        </tr>
                    </thead>
                    <tbody>
                        {FONTES.iter().map(|&(nome, origem, indice, paginas, nota)| view! {
                            <tr>
                                <td><strong>{nome}</strong><p>{t(nota)}</p></td>
                                <td>{t(origem)}</td>
                                <td class=sim(indice)>{if indice { t("Implementado") } else { t("Pendente") }}</td>
                                <td class=sim(paginas)>{if paginas { t("Episódios públicos") } else { t("Pendente") }}</td>
                            </tr>
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
            <div class="koma-prose mt-8">
                <p>{t("A busca por títulos consulta o MangaDex e as fontes personalizadas, com a fonte identificada em cada resultado. Ao atualizar uma obra, o KOMA pesquisa o mesmo título no WEBTOON e nas fontes que você adicionou, une os capítulos por número e escolhe a versão de cada capítulo nesta ordem: publicação original, PT-BR, edição oficial traduzida, MangaDex e demais sites. Se uma fonte falhar ou o episódio for pago, tenta a próxima.")}</p>
                <p>{t("Você pode vincular o endereço da mesma obra numa fonte suportada dentro dos detalhes dela. Esse vínculo importa todos os capítulos encontrados, sem cadastro manual de cada capítulo.")}</p>
            </div>
        </div>
    }
}

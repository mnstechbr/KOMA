# SPDX-License-Identifier: GPL-3.0-or-later
"""Frases plausíveis (sem sentido) em japonês, chinês, coreano e alfabeto latino.

Os caracteres vêm só dos dicionários do PaddleOCR (Apache-2.0). A frequência é aproximada:
uma lista curta dos ideogramas mais comuns, as tabelas de nível 1 do GB2312, Big5 e JIS X 0208
(que já agrupam os caracteres de uso corrente) e pesos por letra/jamo.
"""

from pathlib import Path

import numpy as np

DICIONARIOS = Path(__file__).resolve().parents[2] / "models"

# Ideogramas mais frequentes em textos chineses, em ordem aproximada (dado factual de frequência).
FREQ_HAN = (
    "的一是不了人我在有他这个们中来上大为和国地到以说时要就出会可也你对生能而子那得于着下自之年过发后作里"
    "用道行所然家种事成方多经么去法学如都同现当没动面起看定天分还进好小部其些主样理心她本前开但因只从想实日"
    "军者意无力它与长把机十民第公此已工使情明性知全三又关点正业外将两高间由问很最重并物手应战向头文体政美相"
    "见被利什二等产或新己制身果加西斯月话合回特代内信表化老给世位次度门任常先海通教儿原东声提立及比员解水名"
    "真论处走义各入几口认条平系气题活尔更别打女变四神总何电数安少报才结反受目太量再感建务做接必场件计管期市"
    "直德资命山金指克许统区保至队形社便空决治展马科司五基眼书非则听白却界达光放强即像难且权思王象完设式色路"
    "记南品住告类求据程北边死张该交规万取拉格望觉术领共确传师观清今切院让识候带导争运笑飞风步改收根干造言联"
    "持组每济车亲极林服快办议往元英士证近失转夫令准布始怎呢存未远叫台单影具罗字爱击流备兵连调深商算质团集百"
    "需价花党华城石级整府离况亚请技际约示复病息究线似官火断精满支视消越器容照须九增研写称企八功吗包片史委乎"
    "查轻易早曾除农找装广显吧阿李标谈吃图念六引历首医局突专费号尽另周较注语仅考落青随选列武红响虽推势参希古"
    "众构房半节土投某案黑维革划敌致陈律足态护七兴派孩验责营星够章音跟志底站严巴例防族供效续施留讲型料终答紧"
    "黄绝奇察母京段依批群项故按河米围江织害斗双境客纪采举杀攻父苏密低朝友诉止细愿千值仍男钱破网热助倒育属坐"
    "帝限船脸职速刻乐否刚威毛状率甚独球般普怕弹校苦创假久错承印晚兰试股拿脑预谁益阳若哪微尼继送急血惊伤素药"
    "适波夜省初喜卫源食险待述陆习置居劳财环排福纳欢雷警获模充负云停木游龙树疑层冷洲冲射略范竟句室异激汉村哈"
)
HIRAGANA_FREQ = "のにはをたがでてとしいうかなるんっますれらこそあもよねだきけくさせつちりおえみめやわじどばべぶびほふへひゆろぐげござずぜぞぬゃゅょぇぉ"
KO_COMUNS = "이다는의에가을를하고지서요니습까나도한로리게기어아사자해있없그저우시들만수대것내네말좀왜안돼거야"
LATIM_COMUNS = (
    "the you i to it is what that a and of me we he she this in no not don't i'm be on can for have are your just "
    "my so do know all was it's right but here there with come now get him her they go let's will like why who "
    "how well yes okay oh hey wait stop see out up think going want about one time never back look did really "
    "still something sure need us then good been over can't away again too"
).split()
LETRAS_EN = "etaoinshrdlcumwfgypbvkjxqz"
FREQ_EN = np.array([12.7, 9.1, 8.2, 7.5, 7.0, 6.7, 6.3, 6.1, 6.0, 4.3, 4.0, 2.8, 2.8, 2.4, 2.4, 2.2, 2.0, 2.0, 1.9, 1.5, 1.0, 0.8, 0.2, 0.2, 0.1, 0.1])

# Peso das iniciais, vogais e finais do hangul (0xAC00 + (I*21+V)*28 + F).
KO_INI = np.array([9, 1, 6, 6, 1, 4, 5, 3, 1, 7, 2, 10, 6, 1, 2, 1, 1, 1, 6], float)
KO_VOG = np.array([10, 4, 2, 1, 7, 3, 2, 1, 8, 3, 1, 2, 1, 6, 2, 1, 1, 3, 9, 2, 10], float)
KO_FIN = np.array([40, 4, 1, 1, 8, 1, 1, 1, 6, 1, 1, 1, 1, 1, 1, 1, 4, 3, 1, 3, 2, 7, 1, 1, 1, 1, 1, 1], float)


def _ler(nome: str) -> list[str]:
    return [linha.rstrip("\n") for linha in (DICIONARIOS / nome).read_text(encoding="utf-8").splitlines() if linha.strip()]


def _codifica(c: str, codec: str) -> bytes | None:
    try:
        return c.encode(codec)
    except UnicodeEncodeError:
        return None


class Pool:
    """Escolha ponderada de caracteres."""

    def __init__(self, chars, pesos=None):
        self.chars = list(chars)
        p = np.ones(len(self.chars)) if pesos is None else np.asarray(pesos, float)
        self.cdf = np.cumsum(p / p.sum())

    def __len__(self):
        return len(self.chars)

    def um(self, rng) -> str:
        return self.chars[min(int(np.searchsorted(self.cdf, rng.random())), len(self.chars) - 1)]

    def varios(self, rng, n) -> str:
        idx = np.minimum(np.searchsorted(self.cdf, rng.random(n)), len(self.chars) - 1)
        return "".join(self.chars[i] for i in idx)


class Textos:
    def __init__(self, cobre=None):
        """`cobre(escrita, c)` diz se as fontes daquela escrita têm o caractere."""
        geral = _ler("paddleocr_v5_dict.txt")
        coreano = set(_ler("paddleocr_v5_korean_dict.txt"))
        latim = _ler("paddleocr_v5_latin_dict.txt")
        dic = set(geral)
        ok = cobre or (lambda e, c: True)
        han = [c for c in geral if len(c) == 1 and "一" <= c <= "鿿"]

        def nivel(codec, lo, hi):
            out = []
            for c in han:
                b = _codifica(c, codec)
                if b and len(b) == 2 and lo <= b[0] <= hi:
                    out.append(c)
            return out

        def frequentes(codec, esc):
            return [c for c in FREQ_HAN if c in dic and _codifica(c, codec) and ok(esc, c)]

        def mistura(top, resto, esc):
            resto = [c for c in resto if c not in set(top) and ok(esc, c)]
            pesos = [1.0 / (i + 20) for i in range(len(top))]
            massa = sum(pesos)  # o resto leva ~15% da massa
            return Pool(top + resto, pesos + [massa * 0.18 / max(len(resto), 1)] * len(resto))

        self.han = {
            "zh_s": mistura(frequentes("gb2312", "zh_s"), nivel("gb2312", 0xB0, 0xD7), "zh_s"),
            "zh_t": mistura(frequentes("big5", "zh_t"), nivel("big5", 0xA4, 0xC6), "zh_t"),
            "ja": mistura(frequentes("shift_jis", "ja"), nivel("shift_jis", 0x88, 0x98), "ja"),
        }
        hira = [c for c in HIRAGANA_FREQ if c in dic and ok("ja", c)]
        self.hira = Pool(hira, [1.0 / (i + 3) for i in range(len(hira))])
        kata = [c for c in geral if len(c) == 1 and "ァ" <= c <= "ヺ" and ok("ja", c)]
        self.kata = Pool(kata + ["ー", "ッ", "ン"], [1.0] * len(kata) + [8.0, 4.0, 4.0])

        sil, pes = [], []
        for c in coreano:
            if len(c) == 1 and "가" <= c <= "힣" and ok("ko", c):
                k = ord(c) - 0xAC00
                i, v, f = k // 588, (k % 588) // 28, k % 28
                sil.append(c)
                pes.append(KO_INI[i] * KO_VOG[v] * KO_FIN[f] * (30 if c in KO_COMUNS else 1))
        self.ko = Pool(sil, pes)

        self.acentos = [c for c in latim if len(c) == 1 and c.isalpha() and ord(c) > 0xBF and ord(c) < 0x180]
        self.letras = Pool(LETRAS_EN, FREQ_EN)

    # ---------- palavras ----------
    def _palavra_latim(self, rng, cobre) -> str:
        if rng.random() < 0.75:  # o resto são palavras inventadas com frequência de letras do inglês
            return LATIM_COMUNS[rng.integers(len(LATIM_COMUNS))]
        n = int(np.clip(rng.geometric(0.22), 1, 12))
        w = self.letras.varios(rng, n)
        if rng.random() < 0.03 and self.acentos:
            i = rng.integers(n)
            a = self.acentos[rng.integers(len(self.acentos))]
            if cobre(a):
                w = w[:i] + a + w[i + 1 :]
        return w

    def _token_ja(self, rng) -> str:
        r = rng.random()
        if r < 0.5:
            return self.han["ja"].varios(rng, rng.integers(1, 3)) + self.hira.varios(rng, rng.integers(1, 4))
        if r < 0.8:
            return self.hira.varios(rng, rng.integers(1, 5))
        return self.kata.varios(rng, rng.integers(2, 6))

    # ---------- linhas ----------
    def linha(self, rng, escrita: str, n: int, cobre=lambda c: True, maiusc=False, final=True) -> str:
        """Uma linha com ~n caracteres (latim: n letras aproximadas; CJK: n caracteres)."""
        if escrita == "latin":
            palavras, tam = [], 0
            while tam < n:
                p = self._palavra_latim(rng, cobre)
                palavras.append(p)
                tam += len(p) + 1
            s = " ".join(palavras)
            if rng.random() < 0.15 and len(palavras) > 1:
                s = s.replace(" ", ", ", 1)
            if final:
                s += [".", "!", "?", "...", "!!", "!?", "", "", ","][rng.integers(9)]
            if rng.random() < 0.08:
                s = "..." + s
            s = s.upper() if maiusc else (s[:1].upper() + s[1:])
            return s
        if escrita == "ko":
            out = ""
            while len(out) < n:
                out += self.ko.varios(rng, rng.integers(1, 5)) + " "
            out = out.strip()
            if final:
                out += ["다.", "요.", "까?", "!", "?", "...", "", "!!", ","][rng.integers(9)]
            return out
        if escrita == "ja":
            out = ""
            while len(out) < n:
                out += self._token_ja(rng)
                if rng.random() < 0.12:
                    out += "、"
            out = out[:n]
            if final:
                out += ["。", "！", "？", "…", "……", "！？", "", "", "っ"][rng.integers(9)]
            return out
        pool = self.han[escrita]
        out = ""
        while len(out) < n:
            out += pool.varios(rng, rng.integers(2, 8))
            if rng.random() < 0.18:
                out += "，"
        out = out[:n].rstrip("，")
        if final:
            out += ["。", "！", "？", "…", "……", "！？", "", ""][rng.integers(8)]
        return out

    def sfx(self, rng, escrita: str) -> str:
        if escrita == "latin":
            base = ["BOOM", "BAM", "WHAM", "CRASH", "THUD", "SWISH", "KRAK", "ZOOM", "DOKI", "GRR", "SHHH", "FWOOSH", "BANG", "SLAM", "TAP"]
            s = base[rng.integers(len(base))] if rng.random() < 0.6 else self.letras.varios(rng, rng.integers(2, 6)).upper()
            return s + "!" * int(rng.integers(0, 3))
        if escrita == "ja":
            u = self.kata.varios(rng, rng.integers(1, 3)) if rng.random() < 0.7 else self.hira.varios(rng, rng.integers(1, 3))
            return (u * int(rng.integers(1, 4)))[:6] + ["", "ッ", "ー", "！"][rng.integers(4)]
        if escrita == "ko":
            return self.ko.varios(rng, rng.integers(1, 4)) + ["", "!", "~"][rng.integers(3)]
        return self.han[escrita].varios(rng, rng.integers(1, 4)) + ["", "！", "！！"][rng.integers(3)]

    def furigana(self, rng) -> str:
        return self.hira.varios(rng, rng.integers(2, 5))


if __name__ == "__main__":
    t = Textos()
    rng = np.random.default_rng(1)
    for e in ["latin", "ja", "zh_s", "zh_t", "ko"]:
        print(e, len(t.han.get(e, t.ko)) if e != "latin" else "", "|", t.linha(rng, e, 12, maiusc=True), "|", t.sfx(rng, e))
    assert all(5 <= len(t.linha(rng, "zh_s", 6, final=False)) <= 6 for _ in range(50))

#!/usr/bin/env python3
"""Il docset e' minimo, corrente e non e' un database.

# Che cosa questo gate impedisce

Una documentazione che cresce per accumulo smette di essere letta: quando i
documenti sono centoventidue, nessuno sa quale valga ancora. Il rimedio non e'
scriverne di migliori, e' impedire che il numero cresca.

Sette Markdown, e nessun altro. Quattro sono il docset canonico; tre sono file
operativi che una piattaforma o Cargo leggono per convenzione di percorso, e
restano per quello, non come documentazione.

# Le proprieta' verificate

1. l'allowlist e' **esatta**: nessun `.md` tracciato fuori da essa, e nessuno
   dei sette mancante;
2. i README vendorizzati stanno dentro l'albero che il lock del fork
   impronta -- non si confrontano con una baseline, che sarebbe una difesa
   piu' debole e romperebbe ogni aggiornamento di fork. Sono
   contenuto di terzi e input del packaging Cargo, non nostri da riscrivere;
3. nessun gate legge un Markdown come input macchina;
4. ogni collegamento relativo risolve;
5. i tre documenti di `docs/` sono raggiungibili da `README.md`;
6. `docs/RELEASE.md` e' coerente con `assurance/current-state.json`;
7. nessun riferimento residuo alla cronaca eliminata.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

try:
    from . import strict_json
except ImportError:
    import strict_json

sys.path.insert(0, str(Path(__file__).resolve().parent))

# Il renderer del blocco di stato. Vive separato perche' non legge il
# docset: legge JSON e restituisce testo.
import stato_release  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
STATO = ROOT / "assurance" / "current-state.json"

CANONICI = [
    "CHANGELOG.md",
    "README.md",
    "docs/PRODUCT.md",
    "docs/ENGINEERING.md",
    "docs/RELEASE.md",
    # Il quinto ha un destinatario che gli altri quattro non hanno: chi
    # **riceve** il prodotto. PRODUCT dice che cosa promette, ENGINEERING come
    # e' fatto, RELEASE dove siamo -- tutte domande di chi ci lavora. «Che cosa
    # scarico, come verifico che sia arrivato intero, che cosa riscrivo nel mio
    # codice» e' un'altra cosa, e infilarla in uno dei quattro l'avrebbe resa
    # una sezione che chi la cerca non trova.
    "docs/INSTALL.md",
    # Il sesto e' l'unico che non descrive il prodotto: descrive lo
    # **scostamento** fra il prodotto e i contratti pubblici, e l'ordine in
    # cui chiuderlo. Metterlo dentro RELEASE l'avrebbe confuso con lo stato
    # misurato, che e' generato e non si scrive a mano; dentro ENGINEERING
    # sarebbe diventato una sezione su come siamo fatti, mentre dice dove
    # andiamo. Ha una scadenza: quando la 4.0.0 e' qualificata, questo
    # documento esce dall'allowlist invece di restare a invecchiare.
    "docs/PIANO-4.0.0.md",
    # Il settimo e l'ottavo arrivano dopo la pubblicazione della 4.0.0, e
    # stanno insieme perche' uno legge l'altro.
    #
    # Il piano della 4.1.0 ha lo stesso ruolo del sesto -- dove andiamo, non
    # come siamo fatti -- e la stessa scadenza: esce quando le sue voci sono
    # chiuse. Il censimento e' l'unico canonico che non descrive ne' il
    # prodotto ne' la direzione: descrive **il grafo delle dipendenze in un
    # giorno preciso**, e per questo porta la data nel nome. Senza, un
    # documento canonico inviterebbe a leggerlo come stato corrente, e il
    # grafo cambia al primo aggiornamento.
    #
    # Il piano 4.0.0 **non** esce dall'allowlist insieme a loro, contro cio'
    # che il suo stesso commento prescrive: le due deviazioni registrate in
    # `contracts/adozione-4.0.0.json` indicano le sue righe B10 e B12c come
    # luogo di tracciamento, e cancellarlo romperebbe i riferimenti di due
    # deviazioni aperte. La scadenza si sposta, non si esegue.
    "docs/PIANO-4.1.0.md",
    "docs/CENSIMENTO-LIBRERIE-2026-09-15.md",
]

# Letti da una piattaforma o da Cargo per convenzione di percorso. Non sono
# documentazione: sono configurazione che si dà il caso sia scritta in Markdown.
OPERATIVI = {
    "vendor/dxf/README.md": "Cargo.toml del fork dichiara `readme`; contenuto di terzi",
    "vendor/gdal/README.md": "Cargo.toml del fork dichiara `readme`; contenuto di terzi",
    # Il terzo fork ridistribuisce anche un CHANGELOG e la propria licenza in
    # Markdown. L'integrita' dell'albero `vendor/shapefile` e' verificata per
    # intero -- venticinque file, un digest solo -- da
    # `scripts/check_shapefile_fork.py` contro il lock del fork, che e' una
    # difesa piu' forte del confronto di un file con una baseline. Dal
    # 2026-09-10 vale per tutti e tre i fork: vedi `vendor_coperti_dai_lock`.
    "vendor/shapefile/README.md": "Cargo.toml del fork dichiara `readme`; contenuto di terzi",
    "vendor/shapefile/CHANGELOG.md": "cronaca upstream ridistribuita; contenuto di terzi",
    "vendor/shapefile/LICENSE.md": "licenza MIT upstream ridistribuita; contenuto di terzi",
    # Il quarto fork, dalla 4.2.0: il pacchetto crates.io di `parquet` porta
    # tre Markdown, e l'albero si vendorizza intero come nella base di
    # plenora-data-tools. L'integrita' e' di `scripts/check_parquet_fork.py`.
    "vendor/parquet/README.md": "Cargo.toml del fork dichiara `readme`; contenuto di terzi",
    "vendor/parquet/CONTRIBUTING.md": "parte del pacchetto upstream ridistribuito; contenuto di terzi",
    "vendor/parquet/THRIFT.md": "parte del pacchetto upstream ridistribuito; contenuto di terzi",
    ".github/pull_request_template.md": "GitHub lo legge per convenzione di percorso",
    "upstream/arrow-rs-byte-stream-split/SEGNALAZIONE.md": (
        "il testo della segnalazione ad arrow-rs, che vive accanto al caso "
        "minimo perche' i due si leggono insieme: il documento cita l'output "
        "che il programma stampa, e separarli lascerebbe l'uno a descrivere "
        "una versione dell'altro. Non e' documentazione del prodotto -- quella "
        "sta in `docs/` -- ed e' scritto in inglese perche' il destinatario e' "
        "un progetto di terzi."
    ),
    "contracts/copie-dal-pin/io-tools-v3.md": (
        "copia verbatim del profilo `profiles/io-tools-v3.md` dal pin di "
        "plenora-contracts, il primo profilo che il pin pubblica in Markdown "
        "(il v1 era JSON). L'integrita' e' del digest sha256 in "
        "`contracts/copie-dal-pin/provenienza.json`, come per le altre copie. "
        "Non e' documentazione del prodotto -- quella sta in `docs/` -- ma il "
        "testo del contratto adottato, fissato qui perche' chi legge "
        "l'adozione non debba un checkout dei contratti."
    ),
    "sdk/python/README.md": (
        "`pyproject.toml` lo dichiara `readme`, e finisce nei metadati del "
        "pacchetto: e' la stessa convenzione di percorso dei fork Cargo. Non "
        "e' documentazione del prodotto -- quella sta in `docs/` -- ma la "
        "pagina che chi installa l'SDK vede dal proprio gestore di pacchetti."
    ),
}

AMMESSI = set(CANONICI) | set(OPERATIVI)

# I soli file che possono **leggere** un documento.
#
# Il criterio non e' «questi due file», e' che cosa fanno con cio' che leggono:
# lo **validano** — collegamenti, numeri, raggiungibilita' — invece di
# estrarne stato operativo. Un gate che leggesse un numero da un documento per
# usarlo altrove sarebbe la dipendenza che questa regola vieta, e starebbe
# fuori dall'eccezione anche se comparisse qui.
#
# Sono due perche' una sonda che verifica il validatore deve leggere cio' che
# il validatore legge: escluderla costringerebbe a non sondarlo.
VALIDATORI = {
    "scripts/check_docset.py",
    "scripts/test_check_docset.py",
}

# Chi **trascrive** un documento invece di estrarne stato.
#
# E' un'eccezione di natura diversa da quella dei validatori, e sta in un
# insieme suo per non allargare quello: un validatore legge per **verificare**,
# un trascrittore copia il testo dove il testo deve andare. Mescolarli avrebbe
# reso `VALIDATORI` un elenco di «script che possono leggere i documenti», che
# e' esattamente la regola che qui non si vuole.
#
# Il costruttore del pacchetto Python mette `sdk/python/README.md` nel campo
# `Description` dei metadati. Nella convenzione dei pacchetti Python la
# descrizione lunga **e'** il README, e `pyproject.toml` lo dichiara con
# `readme = "README.md"`: un costruttore che lo riscrivesse a mano produrrebbe
# due testi destinati a divergere, e chi installa leggerebbe quello sbagliato.
TRASCRITTORI = {
    "scripts/costruisci-pacchetto-python.py",
}

# I nomi della cronaca eliminata, **derivati** dalla baseline invece che
# scritti a mano.
#
# Un elenco compilato a mano e' incompleto per costruzione: la prima stesura
# dimenticava `ROADMAP-1.1.0.md`, `Prestazioni.md` e `Architetture.md`, e quei
# riferimenti restavano vivi nel codice senza che nulla li vedesse. Qui i nomi
# vengono da cio' che la baseline conteneva e il docset non contiene piu': se
# un documento sparisce, il suo nome entra nell'elenco da solo.
BASELINE_DOCSET = "2fe9b54"


def _nomi_eliminati() -> list[str]:
    uscita = subprocess.run(
        ["git", "ls-files", "--with-tree", BASELINE_DOCSET, "*.md"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    )
    spariti = [r for r in uscita.stdout.splitlines() if r and r not in AMMESSI]
    # Un nome base e' al bando solo se **nessun** documento ammesso lo porta
    # ancora. `README.md` era sparito da una sottodirectory ed e' vivo alla
    # radice, in `vendor/dxf/` e in `sdk/python/`: metterlo al bando rendeva
    # rosso ogni `readme = "README.md"` fuori da `vendor/`, che e' il modo in
    # cui un manifesto Python o Cargo dichiara il proprio.
    #
    # E' lo stesso riguardo che le cartelle avevano gia' -- contano solo se non
    # esistono piu' -- e che ai nomi non era stato dato: l'elenco confronta
    # nomi base con percorsi ammessi, e i due non si incontrano mai.
    vivi = {Path(r).name for r in AMMESSI}
    nomi = {Path(r).name for r in spariti} - vivi
    # Le directory contano solo se **non esistono piu'**: `docs/` e
    # `vendor/dxf/` contenevano documenti eliminati ma sono vive, e vietarne il
    # nome renderebbe rosso ogni riferimento legittimo. La prima stesura lo
    # faceva.
    cartelle = {
        str(Path(r).parent) + "/"
        for r in spariti
        if Path(r).parent != Path(".") and not (ROOT / Path(r).parent).exists()
    }
    return sorted(re.escape(n) for n in nomi | cartelle)


# Dove cercare i riferimenti residui: codice, script, CI e il docset stesso.
# I JSON sono nel perimetro: un manifesto che cita un documento eliminato lo
# cita quanto un commento, e nessuno lo rileggera' per accorgersene.
#
# Accenderlo ha richiesto prima di risolvere i manifesti storici orfani sotto
# `release/`: quattordici file che nessuno leggeva piu', piu' la candidate
# `1.0.1`. Il loro fatto vivo — una candidate pendente legata a uno SHA vecchio
# e non autorizzata — e' nel registro del contratto corrente; la provenienza
# resta in git.
PERIMETRO = ("*.rs", "*.py", "*.sh", "*.toml", "*.yml", "*.yaml", "*.md", "*.json")


def _elenco(argomenti: list[str]) -> list[str]:
    uscita = subprocess.run(
        ["git", "ls-files", *argomenti],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    )
    return [r for r in uscita.stdout.splitlines() if r]


def nel_perimetro(estensione: str) -> list[str]:
    """I file tracciati **e** gli untracked non ignorati.

    Il gate misurava i soli tracciati, e quella scelta apriva una finestra
    esattamente dove serviva chiuderla: un nuovo lettore di Markdown, o un
    nuovo documento, e' untracked fino al primo `git add`. Chi lo scrive lancia
    il livello 1 prima di committare, e sarebbe stato verde proprio nel momento
    in cui l'errore era presente sul disco.

    Gli ignorati restano fuori: `target/`, gli artefatti di build e le copie di
    lavoro non sono materiale del repository, e includerli renderebbe il gate
    dipendente da cio' che c'e' sulla macchina di chi lo lancia.
    """
    visti = _elenco([estensione]) + _elenco(
        ["--others", "--exclude-standard", estensione]
    )
    # Anche le cancellazioni non staged appartengono allo stato da verificare.
    fuori: list[str] = []
    for percorso in visti:
        if percorso not in fuori and (ROOT / percorso).is_file():
            fuori.append(percorso)
    return sorted(fuori)


def tracciati(estensione: str) -> list[str]:
    """I soli tracciati. Serve dove la domanda e' «che cosa e' committato»."""
    return _elenco([estensione])


def allowlist() -> list[str]:
    errori: list[str] = []
    presenti = set(nel_perimetro("*.md"))

    for extra in sorted(presenti - AMMESSI):
        errori.append(
            f"{extra}: Markdown tracciato fuori dall'allowlist. Il docset e' "
            "minimo per scelta: un documento in piu' e' un documento che "
            "nessuno rileggera'."
        )
    for mancante in sorted(AMMESSI - presenti):
        errori.append(f"{mancante}: documento dell'allowlist assente")
    return errori


def vendor_coperti_dai_lock() -> list[str]:
    """I README vendorizzati stanno dentro l'albero che il lock del fork copre.

    # Perche' non un confronto con una baseline

    Fino al 2026-09-10 questa prova confrontava `vendor/dxf/README.md` e
    `vendor/gdal/README.md` byte per byte con una revisione fissa. Era una
    difesa piu' debole di quella che c'e' gia', e in piu' era **sbagliata**:
    quei file cambiano legittimamente quando si aggiorna un fork, e infatti ha
    reso rosso l'aggiornamento di `gdal` alla 0.19.0, che ne porta uno nuovo.

    L'integrita' dei tre alberi vendorizzati e' verificata per intero dai
    rispettivi gate -- un digest solo su tutto l'insieme versionato, README
    compreso -- contro il lock del fork. E' esattamente la ragione, gia'
    scritta qui sopra, per cui `vendor/shapefile` non era mai entrato in questa
    prova.

    Resta pero' qualcosa da verificare, ed e' la delega: che quei file siano
    davvero **dentro** l'insieme che il digest copre. Una delega non
    controllata e' un buco con l'aria di una difesa.
    """
    import sys

    sys.path.insert(0, str(ROOT / "scripts"))
    from fork_comune import insieme_versionato  # noqa: E402

    errori: list[str] = []
    for relativo, lock in (
        ("vendor/dxf/README.md", "scripts/dxf-fork-lock.json"),
        ("vendor/gdal/README.md", "scripts/gdal-fork-lock.json"),
        ("vendor/shapefile/README.md", "scripts/shapefile-fork-lock.json"),
        ("vendor/parquet/README.md", "scripts/parquet-fork-lock.json"),
    ):
        percorso = ROOT / relativo
        if not percorso.is_file():
            errori.append(f"{relativo}: assente")
            continue
        radice = percorso.parent
        coperti = {p.resolve() for p in insieme_versionato(radice)}
        if percorso.resolve() not in coperti:
            errori.append(
                f"{relativo}: fuori dall'insieme versionato che "
                f"`{lock}` impronta. E' contenuto di terzi ridistribuito, e "
                "senza il digest del fork nessuno si accorgerebbe di una "
                "riscrittura."
            )
    return errori


def nessun_markdown_come_database() -> list[str]:
    """Nessun gate legge un Markdown come input macchina."""
    errori: list[str] = []
    lettura = re.compile(r"""read_text|read_bytes|open\(|load\(""")
    for percorso in nel_perimetro("scripts/*.py") + nel_perimetro("scripts/*.sh"):
        if percorso in VALIDATORI | TRASCRITTORI:
            continue
        testo = (ROOT / percorso).read_text(encoding="utf-8", errors="replace")
        for numero, riga in enumerate(testo.splitlines(), 1):
            nuda = riga.split("#", 1)[0]
            if ".md" not in nuda or not lettura.search(nuda):
                continue
            if any(operativo in nuda for operativo in OPERATIVI):
                continue
            errori.append(
                f"{percorso}:{numero}: legge un Markdown come input macchina. "
                "Un gate che dipende dalla prosa dipende da qualcosa che "
                "nessuno puo' validare e che si riscrive senza accorgersene."
            )
    return errori


def collegamenti() -> list[str]:
    """Ogni collegamento relativo del docset risolve."""
    errori: list[str] = []
    ancora = re.compile(r"\[[^\]]*\]\(([^)#]+)(#[^)]*)?\)")
    for relativo in CANONICI:
        sorgente = ROOT / relativo
        for bersaglio, _ in ancora.findall(sorgente.read_text(encoding="utf-8")):
            if bersaglio.startswith(("http://", "https://", "mailto:")):
                continue
            risolto = (sorgente.parent / bersaglio).resolve()
            if not risolto.exists():
                errori.append(f"{relativo}: collegamento rotto verso «{bersaglio}»")
    return errori


def raggiungibili() -> list[str]:
    """I documenti di `docs/` sono raggiungibili da `README.md`."""
    testo = (ROOT / "README.md").read_text(encoding="utf-8")
    return [
        f"{relativo}: non e' raggiungibile da README.md"
        for relativo in CANONICI
        if relativo != "README.md" and relativo not in testo
    ]


def stato_coerente() -> list[str]:
    """Il blocco di stato di `docs/RELEASE.md` e' quello reso dalla fonte.

    Prima il gate cercava ogni numero della fonte **come sottostringa** nel
    documento. Coglieva un numero cambiato in un solo posto, e nient'altro: un
    campo dichiarato dalla fonte e mai nominato passava, perche' il gate non
    sapeva quali campi pretendere, e un numero giusto sotto l'etichetta
    sbagliata passava, perche' cercava la cifra e non la coppia.

    Ora il documento riceve il blocco invece di riportarlo, e il confronto e'
    carattere per carattere fra i due marcatori.

    Il valore di `release_authorized` non viene fissato qui. E' una decisione
    scritta, e la condizione che la usa vive dove le condizioni di
    autorizzazione sono congiunte: `check_release_contract.py --release`. Un
    perno in questo gate diventerebbe rosso il giorno in cui l'autorizzazione
    fosse legittima, e verrebbe tolto in fretta.
    """
    if not STATO.exists():
        return [f"{STATO}: fonte strutturata dello stato assente"]
    atteso, errori = stato_release.blocco(
        strict_json.loads(STATO.read_text(encoding="utf-8")),
        strict_json.loads(stato_release.REGISTRO.read_text(encoding="utf-8")),
    )
    if errori:
        return errori

    testo = (ROOT / "docs" / "RELEASE.md").read_text(encoding="utf-8")
    for marcatore in (stato_release.APERTURA, stato_release.CHIUSURA):
        if testo.count(marcatore) != 1:
            return [
                f"docs/RELEASE.md: il marcatore «{marcatore}» compare "
                f"{testo.count(marcatore)} volte, e ne serve esattamente una."
            ]
    if testo.index(stato_release.APERTURA) > testo.index(stato_release.CHIUSURA):
        return ["docs/RELEASE.md: i marcatori del blocco generato sono invertiti"]

    principio = testo.index(stato_release.APERTURA)
    conclusione = testo.index(stato_release.CHIUSURA) + len(stato_release.CHIUSURA)
    corrente = testo[principio:conclusione]
    if corrente != atteso:
        return [
            "docs/RELEASE.md: il blocco generato non coincide con la fonte "
            "strutturata. Si rigenera con `python3 scripts/check_docset.py "
            "--riscrivi-stato`; scriverlo a mano crea la seconda verita' che "
            "quel blocco esiste per impedire."
        ]
    return qualifica_sistema_coerente(testo)


def qualifica_sistema_coerente(testo: str) -> list[str]:
    gate = strict_json.loads((ROOT / 'release/system-rc-gate.json').read_text(encoding='utf-8'))
    expected = stato_release.system_block(gate)
    if testo.count(stato_release.SYSTEM_OPEN) != 1 or testo.count(stato_release.SYSTEM_CLOSE) != 1:
        return ['docs/RELEASE.md: marcatori della qualifica di sistema mancanti o duplicati']
    start = testo.index(stato_release.SYSTEM_OPEN)
    end = testo.index(stato_release.SYSTEM_CLOSE) + len(stato_release.SYSTEM_CLOSE)
    return [] if testo[start:end] == expected else ['docs/RELEASE.md: qualifica di sistema non rigenerata dalla fonte']


def runbook_operativo() -> list[str]:
    """Il runbook copre l'intero ciclo, non soltanto la costruzione.

    Il criterio di uscita nomina installazione, aggiornamento, rollback e
    recovery. Queste parole da sole non bastano: la procedura deve anche
    verificare prima di attivare e vietare l'estrazione sopra una versione
    esistente.
    """
    percorso = ROOT / "docs" / "RELEASE.md"
    testo = percorso.read_text(encoding="utf-8")
    apertura = "#### Installazione, aggiornamento, rollback e recovery"
    chiusura = "### 6. Decisione finale di rilascio"
    if apertura not in testo or chiusura not in testo:
        return ["docs/RELEASE.md: sezione operativa del runbook assente"]
    inizio = testo.index(apertura)
    fine = testo.index(chiusura, inizio)
    runbook = testo[inizio:fine].lower()
    errori: list[str] = []
    richiesti = (
        "**installazione.**",
        "**attivazione e aggiornamento.**",
        "**rollback.**",
        "**recovery dei dati.**",
        "check-digest-manifesto.py",
        "affiancate",
        "non estrarre mai sopra",
    )
    for richiesto in richiesti:
        if richiesto not in runbook:
            errori.append(f"docs/RELEASE.md: runbook senza «{richiesto}»")
    if "verificare il checksum" in runbook and "rinominare la directory" in runbook:
        if runbook.index("verificare il checksum") > runbook.index("rinominare la directory"):
            errori.append("docs/RELEASE.md: il runbook attiva prima di verificare")
    return errori


def riscrivi_stato() -> int:
    """Propaga la fonte strutturata nel documento.

    La scrittura sta qui e non in `stato_release` per non allargare la
    allowlist chiusa dei validatori: questo file e la sua sonda sono gia' i due
    ammessi a leggere il docset, e un terzo modulo che apre `RELEASE.md`
    andrebbe aggiunto a quella lista con l'unica ragione di avere una funzione
    in piu'.

    L'autorita' resta la fonte. Che il gate sappia anche riscrivere non e' un
    modo di rendersi verde: rende verde il documento **facendolo coincidere con
    il JSON**, che e' esattamente cio' che il controllo pretende.
    """
    atteso, errori = stato_release.blocco(
        strict_json.loads(STATO.read_text(encoding="utf-8")),
        strict_json.loads(stato_release.REGISTRO.read_text(encoding="utf-8")),
    )
    if errori:
        for messaggio in errori:
            print(messaggio, file=sys.stderr)
        return 1

    percorso = ROOT / "docs" / "RELEASE.md"
    testo = percorso.read_text(encoding="utf-8")
    if testo.count(stato_release.APERTURA) != 1 or testo.count(stato_release.CHIUSURA) != 1:
        print("docs/RELEASE.md: marcatori del blocco generato assenti o ripetuti", file=sys.stderr)
        return 1
    principio = testo.index(stato_release.APERTURA)
    conclusione = testo.index(stato_release.CHIUSURA) + len(stato_release.CHIUSURA)
    testo = testo[:principio] + atteso + testo[conclusione:]
    gate = strict_json.loads((ROOT / 'release/system-rc-gate.json').read_text(encoding='utf-8'))
    if testo.count(stato_release.SYSTEM_OPEN) != 1 or testo.count(stato_release.SYSTEM_CLOSE) != 1:
        print('docs/RELEASE.md: marcatori qualifica sistema mancanti o duplicati', file=sys.stderr)
        return 1
    start = testo.index(stato_release.SYSTEM_OPEN)
    end = testo.index(stato_release.SYSTEM_CLOSE) + len(stato_release.SYSTEM_CLOSE)
    testo = testo[:start] + stato_release.system_block(gate) + testo[end:]
    percorso.write_text(testo, encoding="utf-8", newline="\n")
    print("docs/RELEASE.md: blocco di stato rigenerato dalla fonte strutturata")
    return 0


def cronaca_residua() -> list[str]:
    """Nessun riferimento a cio' che e' stato eliminato."""
    errori: list[str] = []
    schemi = [re.compile(s) for s in _nomi_eliminati()]
    for modello in PERIMETRO:
        for percorso in nel_perimetro(modello) + nel_perimetro(f"*/{modello}"):
            if percorso.startswith("vendor/") or percorso in VALIDATORI | TRASCRITTORI:
                continue
            testo = (ROOT / percorso).read_text(encoding="utf-8", errors="replace")
            for schema in schemi:
                trovato = schema.search(testo)
                if trovato:
                    errori.append(
                        f"{percorso}: riferisce «{trovato.group(0)}», che non "
                        "esiste piu'. Un collegamento al nulla promette un "
                        "approfondimento che non c'e'."
                    )
    return sorted(set(errori))


CONTROLLI = (
    ("allowlist", allowlist),
    ("README vendorizzati coperti dai lock", vendor_coperti_dai_lock),
    ("nessun Markdown come database", nessun_markdown_come_database),
    ("collegamenti relativi", collegamenti),
    ("raggiungibilita' da README", raggiungibili),
    ("RELEASE.md coerente con lo stato", stato_coerente),
    ("runbook operativo completo", runbook_operativo),
    ("nessuna cronaca residua", cronaca_residua),
)



# I blocchi del prodotto usano gli stessi marcatori del blocco di release.
PRODUCT_DOCUMENTS = ("README.md", "docs/PRODUCT.md", "docs/INSTALL.md")
PRODUCT_SECTIONS = {
    "README.md": {"versione", "formati", "comandi", "quote"},
    "docs/PRODUCT.md": {"versione", "formati", "opzioni", "buste", "quote", "uscite", "errori", "perdite"},
    "docs/INSTALL.md": {"versione", "formati", "opzioni"},
}

def _table(headers, rows):
    def cell(value):
        if isinstance(value, (dict, list)):
            value = json.dumps(value, ensure_ascii=False, separators=(",", ":"))
        return str(value if value is not None else "assente").replace("|", "\\|").replace("\n", " ")
    return "\n".join("| " + " | ".join(map(cell, row)) + " |" for row in
                     [headers, ["---"] * len(headers), *rows])

def product_blocks(binary):
    """Legge il catalogo compilato e le tabelle operative, senza copie di dati."""
    import tomllib
    def run(path, *args):
        return json.loads(subprocess.check_output([str(path), *args], cwd=ROOT))
    binary = Path(binary).resolve()
    catalog = run(binary, "catalog")["result"]["drivers"]
    suffix = ".exe" if sys.platform == "win32" else ""
    tables = run(binary.parent / "examples" / ("doc_tables" + suffix))
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]
    if not any(line.startswith('## ' + version + ' - ') for line in
               (ROOT / 'CHANGELOG.md').read_text(encoding='utf-8').splitlines()):
        raise ValueError('CHANGELOG senza voce per la versione del workspace: ' + version)
    actual = run(binary, "--version")
    if actual["result"]["component_version"] != version:
        raise ValueError("binario non allineato a Cargo.toml: ricostruire prima del docset")
    blocks = {"versione": "Versione del prodotto: **" + version + "**.\n\n" +
              _table(["Artefatto Python", "Nome"], [["wheel", f"plenora_io-{version}-py3-none-any.whl"], ["sdist", f"plenora_io-{version}.tar.gz"]])}
    blocks["formati"] = _table(["Id", "Estensioni", "Direzione", "Feature", "Lettura nativa", "Lettura effettiva", "Pruning spaziale / predicati", "Fedeltà", "Tipi scrivibili"], [
        [d["id"], d["recognised_suffixes"], d["direction"], d["required_feature"], d["native_read_mode"], d["read_mode"], d["spatial_pruning_support"] + " / " + d["predicate_pruning_support"], d["fidelity_class"], d["write_capabilities"]["allowed_types"]] for d in catalog])
    blocks["opzioni"] = _table(["Driver", "Chiave", "Fase", "Dominio", "Default", "Significato"], [
        [d["id"], o["key"], o["phase"], o["value"], o["default"], o["description"]] for d in catalog for o in d["format_options"]])
    blocks["quote"] = _table(["Flag / campo", "Default", "Unità", "Ambito", "Fasi"], [
        [q["flag"] or q["name"], q["default"], q["unit"], q["scope"], q["phases"]] for q in tables["quotas"]] + [["--deadline-ms", tables["deadline_ms"], "ms", "operazione; scadenza distinta dalle quote", "timeout"]])
    try:
        from .doc_runtime import cases
    except ImportError:
        from doc_runtime import cases
    blocks["errori"] = "Il profilo base non abilita `gdal-backend`; il profilo `gdal-backend` abilita il tier GDB. `tutti` indica un atteso comune. I campioni eseguiti sono selezionati dal catalogo del binario: senza tier, FileGDB rifiuta la lettura prima della validazione strutturale.\n\n" + _table(["Situazione", "Driver", "Profilo", "Caso eseguito", "Categoria", "Fase", "Codice", "Exit", "Messaggio"], [
        [e[k] for k in ("situation", "driver", "profile", "scenario", "category", "phase", "code", "exit", "message")] for e in cases(tables)])
    blocks["perdite"] = "Regole per elemento: Preserved conserva, Rejected rifiuta, Transformed dichiara la trasformazione indicata. NotApplicable indica un elemento non esprimibile nella grammatica sorgente, con motivo e riferimento: non e' una prova passata. La scrittura riguarda la rappresentazione Arrow dell'elemento, inclusi i metadati nativi di formati diversi; non richiede un oggetto nativo del formato destinazione.\n\n" + _table(
        ["Driver", "Elemento", "Lettura", "Scrittura"], [[d["driver"], e["element"], e["read"], e["write"]] for d in tables["losses"] for e in d["elements"]])
    source = (ROOT / "crates/plenora-io-tools/src/lib.rs").read_text(encoding="utf-8")
    projection = source.split("pub const fn uscita_della_categoria", 1)[1].split("\n}", 1)[0]
    exits = [["successo", 0]]
    for names, code in re.findall(r'((?:ErrorCategory::\w+[\s|]*)+)\s*=> (\d+)', projection):
        exits.extend([[re.sub(r'(?<!^)(?=[A-Z])', '_', name).lower(), code] for name in re.findall(r'ErrorCategory::(\w+)', names)])
    blocks["uscite"] = _table(["Categoria", "Exit"], exits)
    envelope_source = (ROOT / "crates/plenora-io-tools/src/busta.rs").read_text(encoding="utf-8")
    operations = run(binary, "capabilities")["result"]["operations"]
    contracts = re.findall(r'"([a-z-]+)" => "(plenora-[^"]+)"\.to_owned', envelope_source)
    discovery = next(i for i, (command, _) in enumerate(contracts) if command == 'capabilities')
    contracts[discovery:discovery] = [(op["id"].removeprefix("io."), op["output"]["contract"]) for op in operations]
    contracts.append(("--version", actual["contract"]))
    output_source = (ROOT / "crates/plenora-io-tools/src/busta/uscita.rs").read_text(encoding="utf-8")
    error_contract = re.search(r'Err\(error\) => \("error", "([^"]+)"\.to_owned\(\), "error", error\)', output_source)
    if error_contract is None:
        raise ValueError("contratto della busta di errore non trovato")
    contracts.append(("errori", error_contract[1]))
    blocks["buste"] = _table(["Comando", "Contratto", "Protocollo"], [[cmd, contract, actual["protocol_version"]] for cmd, contract in contracts])
    cli = (ROOT / "crates/plenora-io-tools/src/cli.rs").read_text(encoding="utf-8")
    whitelist = cli.split('match flag.as_str() {', 1)[1].split('_ => false', 1)[0]
    flags = {cmd: [] for cmd in ("inspect", "layers", "read", "write", "convert", "archive-list")}
    for arm in re.finditer(r'((?:"--[\w-]+"\s*\|?\s*)+)\s*=>\s*(.*?)(?:,\n|}\n)', whitelist, re.S):
        names = re.findall(r'"(--[\w-]+)"', arm[1])
        expression = arm[2].strip().strip('{').strip()
        for cmd in flags:
            # `command != "x"`: tutti i comandi documentati tranne `x`.
            escluso = re.fullmatch(r'command != "([\w-]+)"', expression)
            if expression == "true" or f'"{cmd}"' in expression or (escluso and escluso[1] != cmd):
                flags[cmd].extend(names)
    flags['recognize'] = ['--format']
    declared_flags = set(re.search(r'const OPZIONI_AMMESSE: &str = "([^"]+)"', source)[1].split(", "))
    if set(flag for names in flags.values() for flag in names) != declared_flags:
        raise ValueError("flag del parser non interamente documentati")
    if not all(flags.values()):
        raise ValueError("definizione flag non riconosciuta")
    blocks["comandi"] = _table(["Comando", "Flag ammessi"], [[cmd, ", ".join(names)] for cmd, names in flags.items()] + [["catalog, capabilities", "--format json"], ["--help, -h; <comando> --help", "help testuale"], ["--version, -V", "busta versione"]])
    return blocks

def product_marker(name, end=False):
    return f"<!-- generato da codice/{name}: {'fine' if end else 'inizio'} -->"

def product_docset(binary, rewrite=False):
    blocks = product_blocks(binary)
    errors = []
    seen = set()
    for relative in PRODUCT_DOCUMENTS:
        path = ROOT / relative
        text = path.read_text(encoding="utf-8")
        for name, block in blocks.items():
            start, end = product_marker(name), product_marker(name, True)
            if start not in text:
                if name in PRODUCT_SECTIONS.get(relative, set()):
                    errors.append(f"{relative}: blocco {name} richiesto ma assente")
                continue
            seen.add(name)
            pattern = re.escape(start) + r".*?" + re.escape(end)
            expected = start + "\n\n" + block + "\n\n" + end
            matches = re.findall(pattern, text, re.S)
            if len(matches) != 1:
                errors.append(f"{relative}: marcatori {name} incompleti o duplicati")
            elif rewrite:
                text = re.sub(pattern, lambda _: expected, text, flags=re.S)
            elif matches[0] != expected:
                errors.append(f"{relative}: blocco {name} diverso dal codice")
        if rewrite:
            path.write_text(text, encoding="utf-8")
    errors.extend(f"blocco del prodotto assente: {name}" for name in blocks.keys() - seen)
    return errors



def document_examples(binary):
    """Esegue ogni riga CLI nei blocchi di codice, senza shell e in target."""
    import shlex
    import tempfile
    errors = []
    commands = 0
    with tempfile.TemporaryDirectory(prefix="docset-", dir=ROOT / "target") as directory:
        work = Path(directory)
        (work / "esempio.geojson").write_text(json.dumps({"type": "FeatureCollection", "features": [
            {"type": "Feature", "properties": {"nome": "esempio"}, "geometry": {"type": "Point", "coordinates": [1, 2]}}
        ]}), encoding="utf-8")
        for relative in PRODUCT_DOCUMENTS:
            text = (ROOT / relative).read_text(encoding="utf-8")
            for language, body in re.findall(r'^```([^\n]*)\n(.*?)^```', text, re.M | re.S):
                expected = None
                for line in body.splitlines():
                    if line.startswith("# esito: "):
                        expected = json.loads(line.removeprefix("# esito: "))
                    elif re.match(r'^(?:bin/)?plenora-io(?:\.exe)?(?: |$)', line):
                        # Il layout dell'archivio non è un comando shell.
                        if "(bin/plenora-io.exe su Windows)" in line:
                            continue
                        if expected is None:
                            errors.append(f"{relative}: esempio senza esito dichiarato: {line}")
                            continue
                        argv = shlex.split(line)[1:]
                        result = subprocess.run([str(Path(binary).resolve()), *argv], cwd=work, capture_output=True, text=True, encoding="utf-8", timeout=60)
                        commands += 1
                        try:
                            value = json.loads(result.stdout)
                            for key, wanted in expected.items():
                                observed = result.returncode if key == "exit" else value
                                if key != "exit":
                                    for part in key.split("."):
                                        observed = observed[part]
                                if observed != wanted:
                                    errors.append(f"{relative}: {line}: {key} = {observed!r}, atteso {wanted!r}")
                            if result.stderr:
                                errors.append(f"{relative}: {line}: stderr non vuoto")
                        except (ValueError, KeyError, TypeError) as error:
                            errors.append(f"{relative}: {line}: risposta non conforme: {error}")
                        expected = None
    if commands == 0:
        errors.append("nessun esempio CLI eseguito")
    return errors


def main(argv: list[str] | None = None) -> int:
    argomenti = argparse.ArgumentParser(description=__doc__)
    argomenti.add_argument(
        "--riscrivi-stato",
        action="store_true",
        help="propaga assurance/current-state.json nel blocco generato di docs/RELEASE.md",
    )
    argomenti.add_argument("--binary", type=Path, help="binario gia' compilato nel profilo da verificare, con examples/doc_tables accanto; non ricompila")
    argomenti.add_argument("--riscrivi-prodotto", action="store_true")
    opzioni = argomenti.parse_args(argv)
    if not opzioni.riscrivi_stato and opzioni.binary is None:
        # Anche il confronto deve usare le tabelle appena compilate.
        import os
        environment = dict(os.environ)
        environment.setdefault("CARGO_BUILD_JOBS", "4")
        environment.setdefault("CARGO_INCREMENTAL", "0")
        subprocess.run(["cargo", "build", "--locked", "--quiet", "-p", "plenora-io-tools",
                        "--bin", "plenora-io", "--example", "doc_tables"],
                       cwd=ROOT, env=environment, check=True)
        opzioni.binary = Path(environment.get("CARGO_TARGET_DIR", ROOT / "target")) / "debug" / ("plenora-io.exe" if sys.platform == "win32" else "plenora-io")
    if opzioni.riscrivi_prodotto:
        errors = product_docset(opzioni.binary, rewrite=True)
        for error in errors:
            print(error, file=sys.stderr)
        return int(bool(errors))
    if opzioni.riscrivi_stato:
        return riscrivi_stato()

    try:
        from .doc_runtime import verify, run
    except ImportError:
        from doc_runtime import verify, run
    suffix = ".exe" if sys.platform == "win32" else ""
    tables = run(opzioni.binary.resolve().parent / "examples" / ("doc_tables" + suffix), [])[1]
    errori = product_docset(opzioni.binary) + document_examples(opzioni.binary) + verify(opzioni.binary, tables)
    for error in errori:
        print(error, file=sys.stderr)
    for nome, controllo in CONTROLLI:
        trovati = controllo()
        if trovati:
            print(f"--- {nome}", file=sys.stderr)
            for messaggio in trovati:
                print(f"    {messaggio}", file=sys.stderr)
        errori.extend(trovati)

    if errori:
        return 1
    print(
        f"docset verificato: {len(CANONICI)} documenti canonici, "
        f"{len(OPERATIVI)} file operativi, nessun altro Markdown nel perimetro "
        "(tracciati piu' untracked non ignorati); blocco di stato coerente con "
        "la fonte strutturata."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

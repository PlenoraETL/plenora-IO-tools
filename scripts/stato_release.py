#!/usr/bin/env python3
"""Il blocco di stato di `docs/RELEASE.md`, reso dalle fonti strutturate.

# Perche' esiste

I numeri dello stato vivevano in due posti: `assurance/current-state.json` e la
prosa di `docs/RELEASE.md`. Il gate verificava che ogni numero della fonte
**comparisse** nel documento — una sottostringa, cercata ovunque. Bastava a
cogliere un numero cambiato in un solo posto, e non bastava a nient'altro: un
campo che la fonte dichiara e il documento non nomina passava, perche' il gate
non sapeva quali campi pretendere; e un numero giusto scritto accanto
all'etichetta sbagliata passava, perche' cercava la cifra e non la coppia.

Qui il documento non riporta i numeri: li **riceve**. Il blocco fra i due
marcatori e' reso da questo modulo e confrontato carattere per carattere, e
l'insieme dei campi resi e' un elenco chiuso — `CAMPI_RICHIESTI` — che una
sonda confronta con cio' che il renderer produce davvero. Aggiungere un campo
alla fonte senza renderlo, o renderlo senza dichiararlo, e' rosso.

# Che cosa questo modulo non fa

Non legge `docs/RELEASE.md`. Legge solo JSON e restituisce testo: la lettura e
la riscrittura del documento stanno in `check_docset.py`, che e' gia' uno dei
due validatori ammessi a leggere il docset. Tenerlo cosi' evita di allargare
quella allowlist chiusa per un modulo che non ha bisogno di aprire il file.

# Due fonti, e la ragione per cui sono due

* `assurance/current-state.json` — le misure e lo stato;
* `assurance/registries/release-contract-current.json` — l'elenco dei blocchi.

Che i numeri dello stato coincidano con le **loro** fonti — l'evidenza della
corsa, il registro di ASSURANCE-N1, `Cargo.toml`, i tag di git — non si
verifica qui: e' l'invariante `stato.fonti-legate` del contratto corrente. Qui
si rende cio' che lo stato dice; li' si verifica che lo stato non se lo sia
scritto da solo.

L'elenco dei blocchi e' del registro perche' e' li' che un blocco nasce e muore.
`current-state.json` ne conservava una copia, e questo modulo pretendeva che le
due coincidassero. Il confronto funzionava; restava una **seconda
rappresentazione degli stessi dati**, da tenere allineata a mano e da
riscrivere a ogni blocco che nasce o muore.

Lo stato dichiara ora la fonte e nient'altro: elenco e conteggio vengono dal
registro. Un allineamento che non serve fare non si puo' sbagliare.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys

try:
    from . import strict_json
except ImportError:
    import strict_json

ROOT = pathlib.Path(__file__).resolve().parent.parent
STATO = ROOT / "assurance" / "current-state.json"
REGISTRO = ROOT / "assurance" / "registries" / "release-contract-current.json"

APERTURA = "<!-- generato da assurance/current-state.json: inizio -->"
CHIUSURA = "<!-- generato da assurance/current-state.json: fine -->"

# L'elenco chiuso dei campi che il blocco deve rendere. Un campo in piu' nella
# fonte non entra nel documento da solo, e un campo che sparisce dal renderer
# non sparisce in silenzio: le sonde confrontano questo elenco con le chiavi
# che `campi()` produce davvero.
CAMPI_RICHIESTI = (
    "baseline documentale",
    "ultima qualificata",
    "revisione misurata",
    "passi del checkpoint",
    "passi verdi",
    "passi omessi",
    "passi falliti",
    "input di replay",
    "target di replay",
    "crash di replay",
    "target di smoke eseguiti",
    "target di smoke totali",
    "finding di smoke",
    "target in quarantena",
    "copertura LCOV",
    "righe coperte LCOV",
    "righe strumentate LCOV",
    "copertura cargo",
    "soglia di copertura",
    "baseline differenziale",
    "esito differenziale",
    "gruppi ASSURANCE-N1",
    "gruppi ASSURANCE-N1 aperti",
    "blocchi",
    "capacità differite",
    "S9, qualificato su",
    "candidate, versione del manifesto",
    "candidate, stato",
    "candidate, revisione congelata",
    "candidate, versione del workspace",
    "candidate, artefatti congelati",
    "candidate, tag previsto",
    "candidate, tag creato",
    "candidate, revisione del tag",
    "candidate, tag sulla candidate",
    "candidate, assurance entro l'allowlist",
    "candidate, release_action consentita",
    "release_authorized",
)


def _intero(valore: int) -> str:
    """`36055` diventa `36 055`. Le migliaia si separano con uno spazio."""
    return f"{valore:,}".replace(",", " ")


def _percentuale(valore: float) -> str:
    return f"{valore:.2f}".replace(".", ",") + "%"


def _booleano(valore: bool) -> str:
    return "sì" if valore else "no"


def _letterale(valore: bool) -> str:
    """`release_authorized` si rende con il proprio letterale JSON.

    E' il campo su cui altri gate fanno leva, e un «no» al suo posto
    costringerebbe a cercare la prosa invece del valore.
    """
    return "`true`" if valore else "`false`"


def campi(stato: dict, registro: dict) -> dict[str, str]:
    """Etichetta -> valore reso. Le chiavi sono `CAMPI_RICHIESTI`, in ordine.

    Il registro serve per il solo conteggio dei blocchi: lo stato non ne
    conserva piu' una copia.
    """
    revisioni = stato["revisioni"]
    misura = stato["ultima_misura"]
    checkpoint = misura["checkpoint"]
    fuzz = misura["fuzz"]
    copertura = misura["copertura"]
    differenziale = misura["diagnostica_differenziale"]
    n1 = stato["aperto"]["assurance_n1"]
    s9 = stato["chiuso"]["s9_errori_strutturati"]
    candidate = stato["aperto"]["candidate_release"]

    return {
        "baseline documentale": f"`{revisioni['baseline_documentale']['sha']}`",
        "ultima qualificata": f"`{revisioni['ultima_qualificata']['sha']}`",
        "revisione misurata": f"`{misura['sha']}`",
        "passi del checkpoint": _intero(checkpoint["passi_eseguiti"]),
        "passi verdi": _intero(checkpoint["passi_verdi"]),
        "passi omessi": _intero(checkpoint["passi_omessi"]),
        "passi falliti": _intero(checkpoint["passi_falliti"]),
        "input di replay": _intero(fuzz["replay_input"]),
        "target di replay": _intero(fuzz["replay_target"]),
        "crash di replay": _intero(fuzz["replay_crash"]),
        "target di smoke eseguiti": _intero(fuzz["smoke_target_eseguiti"]),
        "target di smoke totali": _intero(fuzz["smoke_target_totali"]),
        "finding di smoke": _intero(fuzz["smoke_finding"]),
        "target in quarantena": _intero(fuzz["quarantena"]),
        "copertura LCOV": _percentuale(copertura["lcov_percentuale"]),
        "righe coperte LCOV": _intero(copertura["lcov_righe_coperte"]),
        "righe strumentate LCOV": _intero(copertura["lcov_righe_strumentate"]),
        "copertura cargo": _percentuale(copertura["cargo_lines_percentuale"]),
        "soglia di copertura": _percentuale(copertura["soglia"]),
        "baseline differenziale": f"`{differenziale['baseline']}`",
        "esito differenziale": differenziale["esito"],
        "gruppi ASSURANCE-N1": _intero(n1["gruppi_totali"]),
        "gruppi ASSURANCE-N1 aperti": _intero(n1["gruppi_aperti"]),
        "blocchi": _intero(len(_bloccanti(registro))),
        "capacità differite": _intero(len(_differite(registro))),
        "S9, qualificato su": f"`{s9['qualificato_su']}`",
        "candidate, versione del manifesto": f"`{candidate['versione_manifesto']}`",
        "candidate, stato": candidate["stato"],
        # I campi del congelamento esistono da quando il congelamento c'e'
        # stato. Su una candidate `iniziale` mancano, e la tabella lo **dice**
        # invece di non nominarli: una riga assente si legge come una
        # dimenticanza, e una tabella che tace su cio' che non c'e' ancora non
        # e' piu' prudente di una che lo dichiara.
        "candidate, revisione congelata": _non_ancora(
            candidate.get("revisione_candidate"), "non congelata"
        ),
        "candidate, versione del workspace": f"`{candidate['versione_workspace']}`",
        "candidate, artefatti congelati": (
            _intero(len(candidate["artefatti"]))
            if "artefatti" in candidate
            else "non congelati"
        ),
        "candidate, tag previsto": f"`{candidate['tag_previsto']}`",
        "candidate, tag creato": _booleano(candidate["tag_creato"]),
        "candidate, revisione del tag": _non_ancora(
            candidate.get("tag_revisione"), "nessun tag"
        ),
        "candidate, tag sulla candidate": _booleano(
            candidate["tag_sulla_candidate"]
        ),
        "candidate, assurance entro l'allowlist": (
            _booleano(candidate["assurance_entro_l_allowlist"])
            if "assurance_entro_l_allowlist" in candidate
            else "non derivabile senza congelamento"
        ),
        "candidate, release_action consentita": _booleano(
            candidate["release_action_allowed"]
        ),
        "release_authorized": _letterale(stato["release_authorized"]),
    }


def _non_ancora(valore, assente: str) -> str:
    """Un valore che c'e', oppure la ragione per cui non c'e' ancora."""
    return f"`{valore}`" if valore is not None else assente


def _bloccanti(registro: dict) -> list[dict]:
    return [
        v for v in registro.get("invarianti", []) if v.get("stato") == "release_blocking"
    ]


def _differite(registro: dict) -> list[dict]:
    return [v for v in registro.get("invarianti", []) if v.get("stato") == "differita"]


def differite(registro: dict) -> tuple[list[tuple[str, str, str]], list[str]]:
    """`[(id, sintesi, non_promette)]` delle capacità differite, più gli errori.

    Una capacità differita è una capacità **rimossa dai requisiti senza essere
    stata verificata**. Il conteggio da solo la renderebbe indistinguibile da un
    blocco chiuso: quello che la distingue è la promessa che la release ritira,
    e quella promessa va **resa**, non riassunta. Perciò la colonna esiste, ed è
    la stessa prosa che il registro obbliga a scrivere.

    Renderla qui la lega al confronto carattere per carattere di
    `check_docset.py`: cambiare il non-promette nel registro senza rigenerare il
    documento è rosso, e cambiarlo nel documento senza toccare il registro lo è
    altrettanto.
    """
    errori: list[str] = []
    righe: list[tuple[str, str, str]] = []
    for voce in _differite(registro):
        sintesi = voce.get("sintesi")
        if not sintesi:
            errori.append(
                f"{voce['id']}: differita senza `sintesi`. Una capacità "
                "rinviata che non compare in tabella è una capacità rinviata "
                "in silenzio."
            )
            sintesi = "—"
        non_promette = (voce.get("differita") or {}).get("non_promette")
        if not non_promette:
            errori.append(
                f"{voce['id']}: differita senza `differita.non_promette`. È il "
                "campo che impedisce a «non richiesta qui» di leggersi come "
                "«funziona», ed è l'unica ragione per cui questa tabella è "
                "separata da quella dei blocchi."
            )
            non_promette = "—"
        righe.append((voce["id"], sintesi, non_promette))
    return righe, errori


def blocchi(registro: dict) -> tuple[list[tuple[str, str]], list[str]]:
    """`[(id, sintesi)]` dei bloccanti, piu' gli errori di coerenza.

    L'elenco e' del **registro**, e di nessun altro. `current-state.json` ne
    conservava una copia che questo modulo confrontava; il confronto reggeva,
    ma la copia restava una seconda rappresentazione da riscrivere a ogni
    blocco che nasce o muore. Un allineamento che non serve fare non si puo'
    sbagliare.
    """
    errori: list[str] = []
    bloccanti = _bloccanti(registro)

    righe: list[tuple[str, str]] = []
    for voce in bloccanti:
        sintesi = voce.get("sintesi")
        if not sintesi:
            errori.append(
                f"{voce['id']}: bloccante senza `sintesi`. La tabella dello "
                "stato ha bisogno di una riga, e scriverla a mano nel documento "
                "creerebbe la seconda verita' che questo blocco elimina."
            )
            sintesi = "—"
        righe.append((voce["id"], sintesi))
    return righe, errori


def blocco(stato: dict, registro: dict) -> tuple[str, list[str]]:
    """Il testo fra i marcatori, marcatori inclusi."""
    valori = campi(stato, registro)
    mancanti = [c for c in CAMPI_RICHIESTI if c not in valori]
    inattesi = [c for c in valori if c not in CAMPI_RICHIESTI]
    errori = [f"campo richiesto «{c}» non reso" for c in mancanti]
    errori += [f"campo «{c}» reso ma non dichiarato in CAMPI_RICHIESTI" for c in inattesi]
    if errori:
        # Senza l'insieme dei campi non c'e' un blocco da rendere: proseguire
        # produrrebbe un testo parziale, e un testo parziale confrontato
        # carattere per carattere darebbe un rosso che parla del confronto
        # invece che della causa.
        return "", errori

    righe_blocchi, errori_blocchi = blocchi(registro)
    errori.extend(errori_blocchi)

    parti = [
        APERTURA,
        "",
        "> Questo blocco è **generato**. La sua autorità è",
        "> [`assurance/current-state.json`](../assurance/current-state.json); modificarlo",
        "> a mano crea la seconda verità che esiste per impedire.",
        "",
        "| Campo | Valore |",
        "|---|---|",
    ]
    parti += [f"| {etichetta} | {valori[etichetta]} |" for etichetta in CAMPI_RICHIESTI]
    parti += [
        "",
        "I blocchi sono l'elenco esatto dei `release_blocking` del",
        "[registro del contratto corrente](../assurance/registries/release-contract-current.json)",
        "— non un riassunto:",
        "",
        "| Blocco | Sintesi |",
        "|---|---|",
    ]
    parti += [f"| `{identita}` | {sintesi} |" for identita, sintesi in righe_blocchi]

    righe_differite, errori_differite = differite(registro)
    errori.extend(errori_differite)
    if righe_differite:
        parti += [
            "",
            "Le capacità **differite** non sono blocchi chiusi: non sono richieste",
            "da questa release e **non sono verificate**. Ciascuna dichiara che cosa",
            "la release non promette, ed è la sola lettura autorizzata del rinvio:",
            "",
            "| Capacità | Sintesi | La release non promette |",
            "|---|---|---|",
        ]
        parti += [
            f"| `{identita}` | {sintesi} | {non_promette} |"
            for identita, sintesi, non_promette in righe_differite
        ]
    parti += ["", CHIUSURA]
    return "\n".join(parti), errori


def main(argv: list[str] | None = None) -> int:
    argomenti = argparse.ArgumentParser(description=__doc__)
    argomenti.add_argument(
        "--aggiorna-misure", action="store_true",
        help="riallinea nello stato le misure fuzz/ASan dalle fonti del contratto",
    )
    opzioni = argomenti.parse_args(argv)
    if opzioni.aggiorna_misure:
        try:
            from . import check_release_contract as contratto
        except ImportError:
            import check_release_contract as contratto
        stato = strict_json.loads(STATO.read_text(encoding="utf-8"))
        for nome, fonte in (
            ("fuzz_reader_shapefile", contratto.REGISTRO_DI_PROFONDITA),
            ("fuzz_filegdb", contratto.REGISTRO_DI_PROFONDITA_FILEGDB),
        ):
            registro = strict_json.loads(fonte.read_text(encoding="utf-8"))
            misura = strict_json.loads((ROOT / registro["artefatto"]).read_text(encoding="utf-8"))
            stato["chiuso"][nome]["misura"] = registro["artefatto"]
            stato["chiuso"][nome]["requisiti_di_profondita"] = len(misura["requisiti"])
        fonte_asan = contratto.MISURA_ASAN_FILEGDB
        asan = strict_json.loads(fonte_asan.read_text(encoding="utf-8"))
        filegdb = stato["chiuso"]["fuzz_filegdb"]
        filegdb["confine_asan"] = fonte_asan.relative_to(ROOT).as_posix()
        for chiave in ("contatori_di_copertura", "file_sorgente_gdal_strumentati",
                       "simboli_asan_nella_libreria"):
            filegdb[chiave] = asan[chiave]
        errori = contratto.validate_stato_corrente(stato)
        if errori:
            for messaggio in errori:
                print(messaggio, file=sys.stderr)
            return 1
        STATO.write_bytes((json.dumps(stato, ensure_ascii=False, indent=2) + "\n").encode("utf-8"))
        print("stato: misure fuzz/ASan riallineate e fonti del contratto verificate")
        return 0
    testo, errori = blocco(
        strict_json.loads(STATO.read_text(encoding="utf-8")),
        strict_json.loads(REGISTRO.read_text(encoding="utf-8")),
    )
    for messaggio in errori:
        print(messaggio, file=sys.stderr)
    if errori:
        return 1
    print(testo)
    return 0


if __name__ == "__main__":
    sys.exit(main())


SYSTEM_OPEN = "<!-- generato da release/system-rc-gate.json: inizio -->"
SYSTEM_CLOSE = "<!-- generato da release/system-rc-gate.json: fine -->"


def system_block(gate: dict) -> str:
    """Render the system gate; never substitute a validator test for a campaign."""
    base = 1
    for key in ('required_fixtures', 'fixture_variants', 'required_directions', 'required_platforms'):
        base *= len(gate[key])
    lines = [SYSTEM_OPEN, '### 4. Qualifica cross-component', '',
             f"Stato: `{gate['status']}`; evidenza: `{gate['evidence']['status']}`. "
             f"Owner: `{gate['external_owner']}`.", '',
             f"ICD adottato: `{gate['icd']['revision']}`, da `{gate['icd']['source']}`.", '',
             f"Matrice: {base} combinazioni di base, {base * len(gate['required_surfaces'])} celle "
             f"con {len(gate['required_surfaces'])} superfici; {len(gate['required_properties'])} proprieta per hop.", '']
    for key in ('required_directions', 'required_platforms', 'required_surfaces', 'fixture_variants',
                'required_fixtures', 'required_properties', 'required_operations'):
        lines.append(f"- `{key}`: " + ', '.join(f'`{v}`' for v in gate[key]))
    lines += ['', 'Le classi di ingresso restano distinte:', '']
    for kind, rule in gate['input_rules'].items():
        fixtures = [name for name, cls in gate['fixture_classes'].items() if cls == kind]
        lines.append(f"- `{kind}` ({', '.join(fixtures)}): {rule}")
    lines += ['', 'Condizioni del gate:', '']
    lines += ['- ' + condition for condition in gate['pass_conditions']]
    lines += ['', f"Bundle v{gate['bundle_contract']['version']}: "
              f"validatore `{gate['bundle_contract']['validator']}`.", '',
              gate['bundle_contract']['integrity'], '', gate['bundle_contract']['trust_boundary'], '',
              'Il puntatore `evidence.bundle` contiene percorso e SHA-256 del bundle indice in `assurance/evidence/`. '
              'Ogni artefatto referenziato deve essere presente offline, non vuoto, hashato e usato. '
              'Il bundle include lock, manifest, report, comandi, ambienti e indice fixture; il lock lega '
              'oggetti Git di componenti/ICD/harness e artefatti eseguiti a piattaforme e superfici. '
              'Le osservazioni fixture/output/expected sono file Arrow IPC: metadati confrontati byte per byte '
              'e fixture CRS in WKT, WKT2 o PROJJSON, con identificatori alla radice verificati dall oracolo al pin adottato. '
              'I payload WKB/EWKB devono esercitare realmente tipi, dimensioni e SRID richiesti. '
              'I valori sono confrontati dopo serializzazione Arrow canonica. Le operazioni identitarie si confrontano '
              'anche con la sorgente; derivazioni e trasformazioni richiedono attese e rapporti localizzati. '
              'I log riproducono il comando osservato; le prove CRS dei tre componenti restano indipendenti '
              'e referenziano errori e stato completo della destinazione prima/dopo, senza propagare il conflitto proibito.', '',
              'Vocabolario, parser WKB/EWKB, CRS e primaria derivano dagli oggetti Git del contratto adottato, '
              'disponibili offline in `PLENORA_CONTRACTS` o `.plenora-contracts`; un checkout modificato non cambia il pin. '
              'Le varianti mantengono entrambe `geoarrow.wkb`: cambia soltanto `ARROW:extension:metadata`. '
              'Le fixture intere non richiedono geometria; uint64 parte da valori non ordinati. '
              'I requisiti di campagna sono dichiarati in `fixture_requirements` e `variant_rules`, separati dal vocabolario normativo. '
              'Ogni comando positivo porta `semantics` nel log: identificatore pubblico e kind; un `geometry_compute` '
              'attesta geometry_selection e produced_geometry_ids. Il validatore verifica operandi PRIM-007, '
              'applicabilita CRS GEO-006/015/019/020, precisione GEO-014 e transizione della primaria PRIM-005. '
              'requested_primary o replaces_primary_with dichiarano una richiesta o un contratto di sostituzione espliciti; '
              'sort e pass-through non attestano una computazione geometrica. Un calcolo fuori dal dominio '
              'decidibile dall oracolo non e qualificato e non rende invalido il relativo ingresso. '
              'La qualifica verifica direttamente il bundle contro i contratti adottati.', '',
              'Il formato dettagliato e gli esempi sintetici di validazione sono nei moduli '
              '`scripts/system_qualification.py` e `scripts/test_system_qualification.py`. '
              'Questi test non attestano una corsa congiunta. Il bundle completo dell owner resta necessario: '
              '`verified` con evidenza non superata e `differita` con evidenza completa superata sono incoerenti.', '',
              'Blocchi aperti:', '']
    lines += ['- ' + blocker for blocker in gate['open_blockers']]
    lines += ['', gate['open_blockers_nota'], '', SYSTEM_CLOSE]
    return '\n'.join(lines)

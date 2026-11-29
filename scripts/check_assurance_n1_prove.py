#!/usr/bin/env python3
"""Le prove di ASSURANCE-N1 sono **test eseguiti**, non riferimenti testuali.

# Che cosa questo gate aggiunge a `check_assurance_n1.py`

Quello verifica che il registro sia coerente e che una prova sia **nominata**.
La prima stesura cercava `fn <nome>(` nel file del gruppo, e non bastava: un
simbolo che esiste puo' essere

* un helper senza `#[test]`, che nessuno esegue;
* un test marcato `#[ignore]`, che il harness elenca e salta;
* un test sotto un `cfg` inattivo nella configurazione in cui si misura;
* un test che esiste con quel nome ma in un altro modulo.

Nessuno dei quattro casi copre un ramo, e tutti e quattro passavano.

Qui la prova e' verificata **eseguendola**: si lancia il harness per ogni
coppia `(crate, configurazione)` dichiarata, si legge l'elenco dei test
davvero eseguiti con il loro esito, e si pretende che ogni identita'
dichiarata compaia **una volta sola** e con esito `ok`.

# Perche' la configurazione fa parte dell'identita'

`--all-features` abilita `gdal-backend`, e il ramo stub di `driver-filegdb`
esiste solo **senza**. Un test che copre uno dei due non copre l'altro, e una
prova che non dice in quale configurazione gira e' ambigua esattamente dove
conta.

# Coperto e irraggiungibile non sono la stessa cosa

Un ramo puo' essere fermo perche' una guardia a monte lo rende inarrivabile
dall'API pubblica. Quel ramo **non e' coperto**, e presentarlo come tale
sarebbe la compensazione che ASSURANCE-N1 esiste per escludere.

Le prove con `esito: irraggiungibile` devono percio' dichiarare:

* `righe` — quali righe restano scoperte;
* `guardia` — quale controllo a monte rifiuta per primo.

Il test che le accompagna non copre quelle righe: prova la **precedenza**, cioe'
che sia la guardia dichiarata a rifiutare. E' un contratto piu' forte di una
nota, perche' rossa se la precedenza cambia.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys

try:
    from . import strict_json
except ImportError:
    import strict_json

ROOT = pathlib.Path(__file__).resolve().parent.parent
REGISTRO = ROOT / "assurance" / "registries" / "assurance-n1-copertura-negativa.json"

CONFIGURAZIONI = {"default": [], "all-features": ["--all-features"]}

# Il bersaglio fa parte dell'identita' della misura quanto la
# configurazione: `--lib` su un crate binario non elenca nulla, e un elenco
# vuoto non e' un verde.
BERSAGLI = {"lib": ["--lib"], "bins": ["--bins"], "tests": ["--tests"]}
BERSAGLIO_PREDEFINITO = "lib"
ESITI_PROVA = {"coperto", "irraggiungibile"}
CAMPI_PROVA = {"crate", "test", "configurazione", "esito"}
CAMPI_IRRAGGIUNGIBILE = {"righe", "guardia"}

# `test tests::nome ... ok` / `... ignored` / `... FAILED`
RIGA_ESITO = re.compile(r"^test\s+(?P<id>\S+)\s+\.\.\.\s+(?P<esito>ok|ignored|FAILED)\s*$")


def comando_test(
    crate: str, configurazione: str, bersaglio: str = BERSAGLIO_PREDEFINITO
) -> list[str]:
    """Il comando del harness, in un solo posto.

    Un solo costruttore evita duplicazioni: due costruttori del comando
    divergerebbero, e divergerebbero in silenzio — uno misurerebbe un
    bersaglio e l'altro ne dichiarerebbe un altro.
    """
    return [
        "cargo", "test", "--no-fail-fast", "-p", crate,
        *CONFIGURAZIONI[configurazione],
        *BERSAGLI[bersaglio],
    ]


def analizza_uscita(testo: str) -> tuple[dict[str, str], list[str]]:
    """`(test-id -> esito, errori)` dall'uscita del harness.

    Un'identita' che compare due volte e' un errore e non un dettaglio: due
    test omonimi in moduli diversi renderebbero ambiguo **quale** dei due
    chiude il gruppo, e il registro non potrebbe dirlo.
    """
    esiti: dict[str, str] = {}
    duplicati: list[str] = []
    for riga in testo.splitlines():
        trovato = RIGA_ESITO.match(riga.strip())
        if trovato is None:
            continue
        identita = trovato.group("id")
        if identita in esiti:
            duplicati.append(
                f"{identita}: identita' duplicata nell'elenco dei test eseguiti. "
                "Con due test omonimi il registro non puo' dire quale chiude il "
                "gruppo."
            )
            continue
        esiti[identita] = trovato.group("esito")
    return esiti, duplicati


# Le disposizioni che dichiarano prove, e le cui prove vanno **eseguite**.
#
# `parziale` sta qui accanto a `chiuso` di proposito: un gruppo con un residuo
# resta debito, ma cio' che ha gia' coperto e' coperto, e va verificato con lo
# stesso rigore. Escluderlo renderebbe conveniente lasciare un residuo aperto
# per sottrarre le proprie prove al harness.
CON_PROVA = {"chiuso", "parziale"}


def prove_dichiarate(gruppi: list[dict]) -> list[tuple[str, dict]]:
    """`(gruppo, prova)` per ogni prova dichiarata da un gruppo che ne ha."""
    fuori: list[tuple[str, dict]] = []
    for voce in gruppi:
        if voce.get("disposizione") not in CON_PROVA:
            continue
        for prova in voce.get("prova") or []:
            if isinstance(prova, dict):
                fuori.append((voce["gruppo"], prova))
    return fuori


def verifica_prove(
    gruppi: list[dict], elenchi: dict[tuple[str, str, str], dict[str, str]]
) -> list[str]:
    """Ogni prova dichiarata e' un test eseguito e passato.

    `elenchi` mappa `(crate, configurazione, bersaglio)` all'esito dei test
    eseguiti.
    """
    errori: list[str] = []
    for gruppo, prova in prove_dichiarate(gruppi):
        mancanti = CAMPI_PROVA - set(prova)
        if mancanti:
            errori.append(f"{gruppo}: prova con campi mancanti {sorted(mancanti)}")
            continue

        configurazione = prova["configurazione"]
        if configurazione not in CONFIGURAZIONI:
            errori.append(
                f"{gruppo}: configurazione «{configurazione}» non ammessa; "
                f"scegliere fra {sorted(CONFIGURAZIONI)}"
            )
            continue

        if prova["esito"] not in ESITI_PROVA:
            errori.append(
                f"{gruppo}: esito «{prova['esito']}» non ammesso; "
                f"scegliere fra {sorted(ESITI_PROVA)}"
            )
            continue

        if prova["esito"] == "irraggiungibile":
            senza = CAMPI_IRRAGGIUNGIBILE - set(prova)
            if senza:
                errori.append(
                    f"{gruppo}: prova «irraggiungibile» senza {sorted(senza)}. "
                    "Un ramo non coperto va dichiarato con le righe che restano "
                    "scoperte e con la guardia che rifiuta per prima, altrimenti "
                    "e' indistinguibile da un ramo coperto."
                )
                continue

        bersaglio = prova.get("bersaglio", BERSAGLIO_PREDEFINITO)
        if bersaglio not in BERSAGLI:
            errori.append(
                f"{gruppo}: bersaglio «{bersaglio}» non ammesso; "
                f"scegliere fra {sorted(BERSAGLI)}"
            )
            continue

        chiave = (prova["crate"], configurazione, bersaglio)
        elenco = elenchi.get(chiave)
        if elenco is None:
            errori.append(
                f"{gruppo}: nessuna misura per {prova['crate']} in configurazione "
                f"«{configurazione}» sul bersaglio «{bersaglio}». Una prova non "
                "misurata non e' una prova."
            )
            continue

        identita = prova["test"]
        esito = elenco.get(identita)
        if esito is None:
            errori.append(
                f"{gruppo}: «{identita}» non compare fra i test eseguiti di "
                f"{prova['crate']} ({configurazione}). Un simbolo che esiste ma "
                "non viene eseguito non copre niente: puo' essere un helper "
                "senza `#[test]` o un test sotto un `cfg` inattivo."
            )
        elif esito == "ignored":
            errori.append(
                f"{gruppo}: «{identita}» e' marcato `#[ignore]`. Il harness lo "
                "elenca e lo salta: chiude un gruppo senza eseguire nulla."
            )
        elif esito != "ok":
            errori.append(f"{gruppo}: «{identita}» non passa (esito «{esito}»)")
    return errori


def coppie_da_misurare(gruppi: list[dict]) -> list[tuple[str, str, str]]:
    """Le terne `(crate, configurazione, bersaglio)` distinte, senza ripetizioni.

    Un test condiviso fra piu' gruppi si esegue **una volta sola**: ripetere la
    misura non la rende piu' vera, e allunga il checkpoint di minuti che non
    aggiungono nulla.
    """
    viste: list[tuple[str, str, str]] = []
    for _, prova in prove_dichiarate(gruppi):
        chiave = (
            prova.get("crate"),
            prova.get("configurazione"),
            prova.get("bersaglio", BERSAGLIO_PREDEFINITO),
        )
        if None in chiave or chiave[1] not in CONFIGURAZIONI or chiave[2] not in BERSAGLI:
            continue
        if chiave not in viste:
            viste.append(chiave)
    return viste


def esegui_harness(
    crate: str, configurazione: str, bersaglio: str = BERSAGLIO_PREDEFINITO, *, nomi=()
) -> tuple[dict[str, str], list[str]]:
    """`(test-id -> esito, errori)` da una corsa vera del harness.

    Il runner vive qui perche' lo usano tre gate — questo, il contratto
    corrente e le sonde deterministiche — e tre copie divergerebbero in
    silenzio.

    # L'exit code non si ignora

    La stesura precedente leggeva **solo lo stdout**. Un harness che esce con un
    codice diverso da zero e stampa comunque le righe `... ok` passava: succede
    quando un test **estraneo** alla prova fallisce, quando un doctest si rompe,
    o quando il binario aborta dopo aver elencato i test. Il gate diceva allora
    che le prove erano state eseguite e passate, ed era vero della singola riga
    letta e falso della corsa.

    Lo stdout si legge lo stesso, anche quando il codice e' diverso da zero: la
    diagnostica di quali test siano passati serve proprio quando qualcosa e'
    andato storto.
    """
    comando = comando_test(crate, configurazione, bersaglio)
    if nomi:
        comando.extend(['--locked', '--', '--exact', *nomi])
    try:
        esecuzione = subprocess.run(
            comando, cwd=ROOT, capture_output=True, text=True, check=False
        )
    except OSError as exc:
        return {}, [f"{crate} ({configurazione}, {bersaglio}): harness non avviato: {exc}"]
    return esito_harness(esecuzione, comando, f"{crate} ({configurazione}, {bersaglio})")


def esito_harness(esecuzione, comando: list[str], intestazione: str) -> tuple[dict[str, str], list[str]]:
    """Normalizza identita', duplicati, elenco vuoto ed exit code per tutti i gate."""
    esiti, duplicati = analizza_uscita(esecuzione.stdout)
    errori = [f"{intestazione}: {d}" for d in duplicati]

    if esecuzione.returncode != 0:
        errori.append(
            f"{intestazione}: «{' '.join(comando)}» esce con "
            f"{esecuzione.returncode}. Un harness che fallisce non certifica i "
            "test che ha elencato prima di fallire: l'elenco puo' essere "
            "completo e la corsa comunque rotta."
        )
    if not esiti:
        errori.append(
            f"{intestazione}: il harness non ha elencato alcun test. Senza "
            "elenco non si sa se le prove siano state eseguite, e un silenzio "
            "non va letto come un verde."
        )
    return esiti, errori


def misura(
    coppie: list[tuple[str, str, str]]
) -> tuple[dict[tuple[str, str, str], dict[str, str]], list[str]]:
    elenchi: dict[tuple[str, str, str], dict[str, str]] = {}
    errori: list[str] = []
    for crate, configurazione, bersaglio in coppie:
        esiti, trovati = esegui_harness(crate, configurazione, bersaglio)
        errori.extend(trovati)
        elenchi[(crate, configurazione, bersaglio)] = esiti
    return elenchi, errori


PROVE_CONFINE: dict[str, tuple[str, ...]] = {
    "driver-common": (
        "wkt_progressivo::sonde::il_tetto_sui_componenti_e_esatto",
        "wkt_progressivo::sonde::l_annidamento_oltre_il_tetto_e_rifiutato",
        "wkt_progressivo::sonde::la_coda_non_vuota_e_rifiutata_come_sintassi",
    ),
    "driver-geojson": (
        "geometria_progressiva::sonde::il_tetto_sui_componenti_e_esatto",
        "geometria_progressiva::sonde::una_lista_di_numeri_non_cresce_oltre_una_posizione",
        "geometria_progressiva::sonde::oltre_una_certa_profondita_rifiuta_serde_e_non_noi",
        # L'ultima via per entrare nell'albero senza pagare: una lista vuota
        # non era ne' una posizione ne' un elenco addebitato, e `[[],[],...]`
        # cresceva finche' il solo cap in byte non lo fermava. La sonda prova
        # che l'analisi si ferma sulla **prima**.
        "geometria_progressiva::sonde::una_lista_vuota_ferma_l_analisi_alla_prima",
    ),
}

def esegui(crate: str, nomi: tuple[str, ...], cosa: str = "sonda") -> list[str]:
    if not nomi:
        return [f"{crate}: nessuna identita da eseguire"]
    if len(nomi) != len(set(nomi)):
        return [f"{crate}: identita ripetute"]
    esiti, errori = esegui_harness(crate, 'default', nomi=nomi)
    return errori + verifica_nomi(crate, nomi, esiti, cosa)


def verifica_nomi(crate, nomi, esiti, cosa="sonda"):
    return [f"{crate}: {cosa} {nome} non passa o non e stata eseguita ({esiti.get(nome, 'assente')})"
            for nome in nomi if esiti.get(nome) != 'ok']


CAMPI_DETERMINISTICHE = {
    "ramo",
    "perche_dipendeva_dallo_scheduling",
    "seam",
    "crate",
    "configurazione",
    "bersaglio",
    "test",
    "che_cosa_provano",
}


def struttura_deterministiche(gruppi: list[dict]) -> list[str]:
    """Ogni gruppo dice quale ramo, perche' dipendeva, e che cosa prova."""
    errori: list[str] = []
    visti: set[str] = set()
    for voce in gruppi:
        ramo = voce.get("ramo", "<senza ramo>")
        mancanti = CAMPI_DETERMINISTICHE - set(voce)
        if mancanti:
            errori.append(f"{ramo}: campi mancanti {sorted(mancanti)}")
            continue
        if ramo in visti:
            errori.append(f"{ramo}: voce duplicata")
        visti.add(ramo)

        if voce["configurazione"] not in CONFIGURAZIONI:
            errori.append(f"{ramo}: configurazione «{voce['configurazione']}» non ammessa")
        if voce["bersaglio"] not in BERSAGLI:
            errori.append(f"{ramo}: bersaglio «{voce['bersaglio']}» non ammesso")

        identita = voce["test"]
        if not isinstance(identita, list) or not identita:
            errori.append(
                f"{ramo}: nessuna sonda. Un ramo dichiarato senza la sonda che "
                "lo esercita e' un ramo che torna a dipendere dallo scheduling."
            )
        elif not all(isinstance(nome, str) and nome for nome in identita):
            errori.append(f"{ramo}: identificatore che non e' una stringa non vuota")
        elif len(set(identita)) != len(identita):
            errori.append(f"{ramo}: identificatori ripetuti")

        for campo in ("perche_dipendeva_dallo_scheduling", "seam", "che_cosa_provano"):
            if not voce[campo]:
                errori.append(
                    f"{ramo}: `{campo}` vuoto. Una sonda senza la ragione per cui "
                    "esiste e' una sonda che qualcuno togliera'."
                )
    return errori


def esegui_deterministiche(gruppi: list[dict], elenchi=None) -> list[str]:
    """Esegue il harness una volta per terna e verifica ogni identita'."""
    per_terna: dict[tuple[str, str, str], list[dict]] = {}
    for voce in gruppi:
        chiave = (
            voce["crate"],
            voce["configurazione"],
            voce.get("bersaglio", BERSAGLIO_PREDEFINITO),
        )
        per_terna.setdefault(chiave, []).append(voce)

    errori: list[str] = []
    for (crate, configurazione, bersaglio), voci in per_terna.items():
        eseguiti, trovati = (esegui_harness(crate, configurazione, bersaglio) if elenchi is None
                            else (elenchi.get((crate, configurazione, bersaglio), {}), []))
        errori.extend(trovati)
        if not eseguiti:
            continue
        for voce in voci:
            for identita in voce["test"]:
                risultato = eseguiti.get(identita)
                if risultato is None:
                    errori.append(
                        f"{voce['ramo']}: «{identita}» non compare fra i test "
                        f"eseguiti di {crate}. Il ramo torna a dipendere dallo "
                        "scheduling, e la copertura a cambiare fra due corse."
                    )
                elif risultato == "ignored":
                    errori.append(f"{voce['ramo']}: «{identita}» e' marcato `#[ignore]`")
                elif risultato != "ok":
                    errori.append(f"{voce['ramo']}: «{identita}» non passa («{risultato}»)")
    return errori


REGISTRO_DETERMINISTICHE = ROOT / 'assurance/registries/sonde-deterministiche.json'


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--confine-deterministiche', action='store_true',
                        help='perimetro PR; N1 eseguito nel checkpoint diagnostico')
    args = parser.parse_args()
    # Ogni inventario viene letto una volta; una misura per terna, anche
    # quando N1, confine e deterministiche nominano lo stesso crate.
    gruppi = ([] if args.confine_deterministiche else
              strict_json.loads(REGISTRO.read_text(encoding='utf-8'))['gruppi'])
    deterministiche = strict_json.loads(REGISTRO_DETERMINISTICHE.read_text(encoding='utf-8'))['gruppi']
    errori = struttura_deterministiche(deterministiche)
    if not deterministiche:
        errori.append('registro sonde deterministiche vuoto')
    if errori:
        print('\n'.join(errori), file=sys.stderr)
        return 1
    coppie = set(coppie_da_misurare(gruppi))
    coppie.update((v['crate'], v['configurazione'], v.get('bersaglio', BERSAGLIO_PREDEFINITO)) for v in deterministiche)
    coppie.update((crate, 'default', 'lib') for crate in PROVE_CONFINE)
    elenchi, errori = misura(sorted(coppie))
    errori.extend(verifica_prove(gruppi, elenchi))
    errori.extend(esegui_deterministiche(deterministiche, elenchi))
    for crate, nomi in PROVE_CONFINE.items():
        errori.extend(verifica_nomi(crate, nomi, elenchi[(crate, 'default', 'lib')], 'confine'))
    for messaggio in errori:
        print(messaggio, file=sys.stderr)
    print(f'Prove nominate: N1, deterministiche e confine; {len(coppie)} configurazioni distinte')
    return int(bool(errori))


if __name__ == '__main__':
    raise SystemExit(main())

#!/usr/bin/env python3
"""Nessun percorso raggiunge il decoder esterno senza prevalidazione (FZ-0).

`arrow-ipc` e `parquet` convertono schema e corpo con funzioni **infallibili**:
dove l'input non e' quello che si aspettano chiamano `panic!`, `assert!` o
`unwrap()`. La barriera `catch_unwind` converte il panico in errore tipizzato e
resta come difesa in profondita', ma non chiude il difetto — sotto
`libfuzzer-sys` il panico diventa `abort()` prima dell'unwinding, e in
produzione un panico attraversa comunque il confine della libreria. Per questo
i driver prevalidano l'input **prima** di consegnarlo.

Una prevalidazione vale pero' quanto la sua copertura: basta un percorso nuovo
che costruisca il reader senza passarci, e il difetto rientra dalla porta di
servizio. Il compilatore non lo impedisce — sono due chiamate di funzione
qualsiasi, e nulla lega la seconda alla prima.

## Come misura

Per ogni costruttore di decoder sorvegliato, il gate individua **la funzione
che lo contiene** e pretende che la prevalidazione corrispondente compaia nella
stessa funzione, **prima** della chiamata. Due proprieta', ed entrambe servono:

* **presenza** — ogni costruzione e' preceduta dalla verifica. Senza questa,
  aggiungere un percorso nuovo che non prevalida passerebbe;
* **esclusivita'** — nessuna crate diversa da quelle dichiarate costruisce quei
  decoder. Senza questa, spostare la chiamata altrove aggirerebbe il gate
  restando verde.

Per Shapefile il modulo privato `aperto` costruisce i decoder soltanto nei
metodi del newtype validato; il gate controlla anche alias e campi privati.

L'ordine conta ed e' verificato: prevalidare *dopo* aver costruito il reader
non serve a niente, perche' il panico avviene durante la costruzione.
"""

from __future__ import annotations

import re
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import perimetro_dei_sorgenti as perimetro  # noqa: E402
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Sorvegliato:
    """Un costruttore di decoder esterno e la verifica che deve precederlo."""

    def __init__(
        self,
        costruttore: str,
        prevalidazione: str,
        file_ammessi: tuple[str, ...],
        nota: str,
        presenza_richiesta: bool = True,
    ) -> None:
        self.costruttore = costruttore
        self.prevalidazione = prevalidazione
        self.file_ammessi = file_ammessi
        self.nota = nota
        self.presenza_richiesta = presenza_richiesta


SORVEGLIATI = (
    Sorvegliato(
        "FileReader::try_new",
        "valida_file_ipc",
        ("crates/driver-ipc/src/lib.rs",),
        "arrow-ipc converte lo schema e affetta il corpo senza restituire "
        "errore sui valori che non riconosce",
    ),
    Sorvegliato(
        "ArrowReaderMetadata::try_new",
        "valida_schema_arrow_incorporato",
        ("crates/driver-geoparquet/src/aperto.rs",),
        "il footer Parquet puo' portare ARROW:schema, che passa dalla stessa "
        "conversione infallibile, e i suoi offset Thrift vengono usati senza "
        "controlli",
    ),
    Sorvegliato(
        "SerializedPageReader::new",
        "pagine::valida_chunk",
        ("crates/driver-geoparquet/src/lib.rs",),
        "la decompressione di una pagina alloca in un colpo solo quanto "
        "l'header di pagina dichiara, e nessun controllo di parquet lo lega al "
        "totale del chunk: senza prevalidazione l'esito e' un abort del "
        "processo, che nessun catch_unwind vede (FZ-0.2)",
    ),

)

# Le crate che possono legittimamente nominare i decoder sorvegliati. Un uso
# altrove sfuggirebbe alla verifica per costruzione.
CRATE_AMMESSE = {
    "FileReader::try_new": ("crates/driver-ipc",),
    "ParquetRecordBatchReaderBuilder::try_new": ("crates/driver-geoparquet",),
    "SerializedPageReader::new": ("crates/driver-geoparquet",),
}

INIZIO_FUNZIONE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)")


def e_un_file_di_prova(relativo: str) -> bool:
    """Un file che Cargo compila **solo** sotto `cargo test`.

    `crates/<nome>/tests/…` e' un target di test per definizione di Cargo: non
    entra in nessun artefatto spedito, e l'input che vi passa e' quello che la
    prova costruisce da se'. La stessa ragione per cui il gate esclude i moduli
    `#[cfg(test)]` inline vale qui, e la mancava soltanto perche' fino alla
    4.0.0 nessuna prova d'integrazione costruiva un decoder.

    L'esclusione e' per **percorso** e non per contenuto: un file sotto `src/`
    che si chiamasse `tests.rs` non passa di qui, e deve continuare a non
    passare -- il nome non lo rende un target di test.
    """
    parti = relativo.split("/")
    return len(parti) > 2 and parti[0] == "crates" and parti[2] == "tests"


def righe_di_test(testo: str) -> set[int]:
    """Le righe che stanno dentro un modulo `#[cfg(test)]`.

    Il perimetro del gate e' il percorso di **produzione**: un test costruisce
    da se' il file che poi rilegge, quindi non ha un input non fidato da
    prevalidare. L'esclusione e' dichiarata qui e contata nell'esito, cosi' non
    diventa un buco silenzioso: se un giorno la parte esclusa crescesse, si
    vedrebbe nel numero.
    """
    righe = testo.splitlines()
    dentro: set[int] = set()
    numero = 0
    while numero < len(righe):
        if righe[numero].strip().startswith("#[cfg(test)]"):
            # Salta fino alla graffa di apertura, poi conta fino alla chiusura.
            apertura = numero
            while apertura < len(righe) and "{" not in righe[apertura]:
                if righe[apertura].rstrip().endswith(";"):
                    dentro.update(range(numero, apertura + 1))
                    break
                apertura += 1
            if apertura < len(righe) and "{" not in righe[apertura]:
                numero = apertura + 1
                continue
            if apertura >= len(righe):
                break
            profondita = 0
            corrente = apertura
            while corrente < len(righe):
                profondita += righe[corrente].count("{") - righe[corrente].count("}")
                dentro.add(corrente)
                if profondita <= 0 and corrente >= apertura:
                    break
                corrente += 1
            numero = corrente + 1
            continue
        numero += 1
    return dentro


def funzioni(testo: str) -> list[tuple[str, int, int]]:
    """Spezza un sorgente Rust in (nome, riga_inizio, riga_fine).

    Il confine e' l'indentazione della firma: una funzione finisce dove
    comincia la successiva allo stesso livello o piu' esterno. E' grossolano
    quanto basta — serve ad attribuire una chiamata alla propria funzione, non
    ad analizzare il linguaggio.
    """
    righe = testo.splitlines()
    inizi: list[tuple[str, int, int]] = []
    for numero, riga in enumerate(righe):
        corrispondenza = INIZIO_FUNZIONE.match(riga)
        if corrispondenza:
            indentazione = len(riga) - len(riga.lstrip())
            inizi.append((corrispondenza.group(1), numero, indentazione))

    risultato: list[tuple[str, int, int]] = []
    for posizione, (nome, inizio, indentazione) in enumerate(inizi):
        fine = len(righe)
        for successivo_nome, successivo_inizio, successiva_indentazione in inizi[posizione + 1 :]:
            del successivo_nome
            if successiva_indentazione <= indentazione:
                fine = successivo_inizio
                break
        risultato.append((nome, inizio, fine))
    return risultato


MODULO_SHP = "crates/driver-shp/src/aperto.rs"


def codice_rust(testo: str) -> str:
    """Elimina commenti e stringhe conservando posizioni e righe."""
    from check_errori_redatti import spoglia
    return spoglia(testo)


def blocco(testo: str, apertura: int) -> tuple[int, int]:
    inizio = testo.index("{", apertura)
    profondita = 1
    fine = inizio + 1
    while fine < len(testo) and profondita:
        profondita += (testo[fine] == "{") - (testo[fine] == "}")
        fine += 1
    return inizio, fine


def verifica_shapefile(radice: Path) -> list[str]:
    """Il newtype privato e' l'unico proprietario dei costruttori SHP/DBF."""
    errori = []
    modulo = radice / MODULO_SHP
    if not modulo.is_file():
        return [f"{MODULO_SHP}: manca il confine dei decoder Shapefile"]
    testo = modulo.read_text(encoding="utf-8")
    codice = codice_rust(testo)
    lib = radice / "crates/driver-shp/src/lib.rs"
    if not lib.is_file() or not re.search(r"(?m)^mod aperto;", codice_rust(lib.read_text(encoding="utf-8"))):
        errori.append("Shapefile: aperto deve essere un modulo privato")
    struttura = re.search(r"\bstruct ShapefileAperto\s*\{", codice)
    implementazione = re.search(r"\bimpl ShapefileAperto\s*\{", codice)
    if not struttura or not implementazione:
        return errori + ["Shapefile: manca il newtype validato o la sua implementazione"]
    inizio, fine = blocco(codice, struttura.start())
    if re.search(r"\bpub\b", codice[inizio:fine]):
        errori.append("ShapefileAperto: lo stato validato deve avere campi privati")
    impl_inizio, impl_fine = blocco(codice, implementazione.start())
    funzioni_modulo = funzioni(testo)
    trovati = set()
    # Include qualificazioni e import con alias: un alias non sposta il confine.
    for sorgente in sorted((radice / "crates").rglob("*.rs")):
        relativo = sorgente.relative_to(radice).as_posix()
        if perimetro.e_codice_di_prova(sorgente) or e_un_file_di_prova(relativo):
            continue
        originale = sorgente.read_text(encoding="utf-8")
        sorg = codice_rust(originale)
        solo_test = righe_di_test(originale)
        for tipo, alias in re.findall(r"\b(ShapeReader|ReaderBuilder|Reader)\s+as\s+(\w+)", sorg):
            sorg = re.sub(r"\b" + re.escape(alias) + r"\s*::", tipo + "::", sorg)
        for alias, tipo in re.findall(r"\btype\s+(\w+)\s*=\s*(?:shapefile\s*::\s*)?(?:dbase\s*::\s*)?(ShapeReader|ReaderBuilder|Reader)\b", sorg):
            sorg = re.sub(r"\b" + re.escape(alias) + r"\s*::", tipo + "::", sorg)
        pattern = r"(?:(?:shapefile\s*::\s*)?ShapeReader|(?:shapefile\s*::\s*)?dbase\s*::\s*(?:Reader|ReaderBuilder)|\bReaderBuilder|shapefile\s*::\s*Reader)(?:::<[^;(){}]*>)?\s*::\s*(new|with_shx|from_path|default)\b"
        # Un Reader importato da dbase (anche con alias) e' anch'esso un decoder DBF.
        if re.search(r"(?:dbase|shapefile).*?\bReader\b", sorg):
            pattern += r"|\bReader(?:::<[^;(){}]*>)?\s*::\s*(?:new|from_path)\b"
        for chiamata in re.finditer(pattern, sorg):
            numero = sorg[:chiamata.start()].count("\n")
            if numero in solo_test:
                continue
            nome = chiamata.group()
            if relativo != MODULO_SHP:
                errori.append(f"{relativo}:{numero + 1}: {nome} fuori dal modulo validato, senza garanzia strutturale")
                continue
            if "from_path" in nome:
                errori.append(f"{MODULO_SHP}:{numero + 1}: {nome} riapre un percorso invece di usare gli handle validati")
            # Le sostituzioni degli alias possono cambiare gli offset, non le righe.
            riga_inizio_impl = codice[:impl_inizio].count("\n")
            riga_fine_impl = codice[:impl_fine].count("\n")
            contenitore = next((f for f in funzioni_modulo if f[1] <= numero < f[2]), None)
            metodo = contenitore[0] if contenitore else ""
            atteso = "shapes" if "ShapeReader" in nome else "records"
            if not (riga_inizio_impl <= numero <= riga_fine_impl and metodo == atteso):
                errori.append(f"{MODULO_SHP}:{numero + 1}: {nome} deve stare nel metodo {atteso} del newtype validato")
            else:
                firma = "\n".join(testo.splitlines()[contenitore[1]:numero + 1])
                if "&self" not in firma:
                    errori.append(f"{MODULO_SHP}: {metodo} deve ricevere lo stato validato")
                trovati.add(atteso)
    for metodo, inizio, fine in funzioni_modulo:
        if metodo in {"shapes", "records"} and re.search(r"\.\s*open\s*\(", "\n".join(codice.splitlines()[inizio:fine])):
            errori.append(f"{MODULO_SHP}: {metodo} riapre un percorso nel decoder")
    if trovati != {"shapes", "records"}:
        errori.append("Shapefile: i due punti di costruzione shapes/records devono essere presenti")
    # Solo valida puo' produrre lo stato, dopo entrambe le verifiche.
    for costruzione in re.finditer(r"\bShapefileAperto\s*\{", codice):
        if costruzione.start() == struttura.start() + len("struct ") or codice[max(0, costruzione.start()-5):costruzione.start()] == "impl ":
            continue
        numero = codice[:costruzione.start()].count("\n")
        if numero in righe_di_test(testo):
            continue
        contenitore = next((f for f in funzioni_modulo if f[1] <= numero < f[2]), None)
        prima = "\n".join(codice.splitlines()[contenitore[1]:numero]) if contenitore else ""
        if not contenitore or contenitore[0] != "valida" or not all(nome in prima for nome in ("valida_struttura_aperta", "read_dbf_layout_aperto")):
            errori.append("ShapefileAperto: costruzione senza validazione completa in Sorgenti::valida")
    return errori


def verifica_parquet(radice: Path) -> list[str]:
    """I builder ricevono soltanto il footer del newtype privato validato."""
    relativo = "crates/driver-geoparquet/src/aperto.rs"
    path = radice / relativo
    if not path.is_file():
        return ["Parquet: manca lo stato aperto validato"]
    codice = codice_rust(path.read_text(encoding="utf-8"))
    errori = []
    struttura = re.search(r"struct ParquetAperto\s*\{", codice)
    if not struttura:
        return ["Parquet: manca il newtype"]
    inizio, fine = blocco(codice, struttura.start())
    if re.search(r"\bpub\b", codice[inizio:fine]):
        errori.append("Parquet: i campi validati devono essere privati")
    testo_modulo = path.read_text(encoding="utf-8")
    for costruzione in re.finditer(r"\b(?:Self|ParquetAperto)\s*\{", codice):
        prima = codice[max(0, costruzione.start()-7):costruzione.start()]
        if prima.endswith("struct ") or prima.endswith("impl "):
            continue
        numero = codice[:costruzione.start()].count("\n")
        funzione = next((f for f in funzioni(testo_modulo) if f[1] <= numero < f[2]), None)
        prefisso = "\n".join(codice.splitlines()[funzione[1]:numero]) if funzione else ""
        if not funzione or funzione[0] != "new" or not all(x in prefisso for x in ("valida_schema_arrow_incorporato", "ArrowReaderMetadata::try_new")):
            errori.append("Parquet: stato costruito senza footer validato")
    lib = (radice / "crates/driver-geoparquet/src/lib.rs").read_text(encoding="utf-8")
    if not re.search(r"(?m)^mod aperto;", codice_rust(lib)):
        errori.append("Parquet: modulo aperto non privato")
    for sorgente in sorted((radice / "crates").rglob("*.rs")):
        rel = sorgente.relative_to(radice).as_posix()
        if perimetro.e_codice_di_prova(sorgente) or e_un_file_di_prova(rel):
            continue
        testo = sorgente.read_text(encoding="utf-8")
        sorg = codice_rust(testo)
        for tipo, alias in re.findall(r"\b(ParquetRecordBatchReaderBuilder|ArrowReaderMetadata)\s+as\s+(\w+)", sorg):
            sorg = re.sub(r"\b" + re.escape(alias) + r"\s*::", tipo + "::", sorg)
        for chiamata in re.finditer(r"(?:ParquetRecordBatchReaderBuilder|ArrowReaderMetadata)(?:::<[^;(){}]*>)?\s*::\s*(?:try_new\w*|new_with_metadata|load)\b", sorg):
            numero = sorg[:chiamata.start()].count("\n")
            if numero in righe_di_test(testo):
                continue
            nome = chiamata.group()
            contenitore = next((f for f in funzioni(testo) if f[1] <= numero < f[2]), None)
            metodo = "builder" if "new_with_metadata" in nome else "new"
            if rel != relativo or not contenitore or contenitore[0] != metodo:
                errori.append(f"{rel}:{numero+1}: decoder Parquet fuori dallo stato validato")
    return errori


def verifica(radice: Path) -> list[str]:
    """Restituisce l'elenco delle violazioni; vuoto se ogni percorso prevalida."""
    errori: list[str] = verifica_shapefile(radice) + verifica_parquet(radice)
    esclusi_di_test = 0

    for sorvegliato in SORVEGLIATI:
        trovato_almeno_uno = False
        for relativo in sorvegliato.file_ammessi:
            percorso = radice / relativo
            if not percorso.is_file():
                errori.append(f"{relativo}: manca, ma deve contenere la prevalidazione.")
                continue
            testo = percorso.read_text(encoding="utf-8")
            righe = testo.splitlines()
            blocchi = funzioni(testo)
            solo_test = righe_di_test(testo)

            for numero, riga in enumerate(righe):
                if sorvegliato.costruttore not in riga:
                    continue
                # I commenti che *citano* il costruttore non lo costruiscono.
                if riga.lstrip().startswith("//"):
                    continue
                if numero in solo_test:
                    esclusi_di_test += 1
                    continue
                trovato_almeno_uno = True
                contenitore = next(
                    (blocco for blocco in blocchi if blocco[1] <= numero < blocco[2]),
                    None,
                )
                if contenitore is None:
                    errori.append(
                        f"{relativo}:{numero + 1}: `{sorvegliato.costruttore}` fuori da "
                        "qualunque funzione: il gate non sa cosa dovrebbe precederlo."
                    )
                    continue
                nome, inizio, _ = contenitore
                # I commenti non prevalidano: un `// qui andrebbe valida_...`
                # soddisferebbe una ricerca testuale senza fare niente.
                prima = "\n".join(
                    testo_riga
                    for testo_riga in righe[inizio:numero]
                    if not testo_riga.lstrip().startswith("//")
                )
                if sorvegliato.prevalidazione not in prima:
                    errori.append(
                        f"{relativo}:{numero + 1}: `{nome}` costruisce "
                        f"`{sorvegliato.costruttore}` senza che "
                        f"`{sorvegliato.prevalidazione}` lo preceda nella stessa "
                        f"funzione. Divergenza: {sorvegliato.nota}."
                    )

        if not trovato_almeno_uno and sorvegliato.presenza_richiesta:
            errori.append(
                f"nessuna costruzione di `{sorvegliato.costruttore}` trovata in "
                f"{', '.join(sorvegliato.file_ammessi)}: se il percorso e' stato "
                "spostato, il gate va aggiornato insieme."
            )

    # Esclusivita': il costruttore non deve comparire fuori dalle crate ammesse.
    for costruttore, ammesse in CRATE_AMMESSE.items():
    # I file di prove non sono prodotto, e dalla separazione dei test non lo
    # si vede piu' aprendo il file: la risposta la da' `perimetro_dei_sorgenti`,
    # che legge i `mod` e sa quali stanno sotto `#[cfg(test)]`.
        for sorgente in sorted((radice / "crates").rglob("*.rs")):
            if perimetro.e_codice_di_prova(sorgente):
                continue
            relativo = sorgente.relative_to(radice).as_posix()
            if any(relativo.startswith(f"{crate}/") for crate in ammesse):
                continue
            if e_un_file_di_prova(relativo):
                # Contato come escluso, non ignorato: se un giorno la parte
                # esclusa crescesse, si vedrebbe nel numero dell'esito.
                esclusi_di_test += sum(
                    1
                    for riga in sorgente.read_text(encoding="utf-8").splitlines()
                    if costruttore in riga and not riga.lstrip().startswith("//")
                )
                continue
            testo = sorgente.read_text(encoding="utf-8")
            solo_test = righe_di_test(testo)
            for numero, riga in enumerate(testo.splitlines()):
                if costruttore not in riga or riga.lstrip().startswith("//"):
                    continue
                if numero in solo_test:
                    esclusi_di_test += 1
                    continue
                errori.append(
                    f"{relativo}:{numero + 1}: `{costruttore}` costruito fuori "
                    f"da {', '.join(ammesse)}, dove la prevalidazione non "
                    "arriva."
                )
    if errori:
        return errori
    return [f"__esclusi__{esclusi_di_test}"]


def main() -> int:
    from check_tempo_remoto import verify as verify_temporal
    esito = verifica(ROOT)
    esito.extend(verify_temporal())
    errori = [e for e in esito if not e.startswith("__esclusi__")]
    esclusi = next(
        (int(e.removeprefix("__esclusi__")) for e in esito if e.startswith("__esclusi__")),
        0,
    )
    if errori:
        for messaggio in errori:
            print(messaggio, file=sys.stderr)
        return 1
    print(
        "prevalidazione dei decoder verificata: "
        + ", ".join(
            f"{s.costruttore} preceduto da {s.prevalidazione}" for s in SORVEGLIATI
        )
        + "; Shapefile/DBF confinati al newtype privato validato"
        + f"; {esclusi} costruzioni escluse perche' in codice di test"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

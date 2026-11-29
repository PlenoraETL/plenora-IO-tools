# IO — leggere e scrivere file

IO è una libreria di I/O generale, usabile da qualsiasi strumento che legge e scrive file, geometrici e non.\
La versione descritta qui è **11.0.0**.\
Offre una CLI, un SDK Python e un'API Rust pubblica.\
Legge tabelle, attributi e geometrie attraverso dieci driver di formato.\
Usa Arrow come modello comune per trasferire i dati tra lettura e scrittura.\
Ispeziona formato, layer, colonne e sistema di riferimento prima della lettura.\
Propone interpretazioni quando mancano informazioni, senza applicarle automaticamente.\
Converte tra i formati supportati e dichiara le perdite di rappresentazione.\
Gestisce anche dati senza geometria; il supporto concreto dipende dal driver e dalla direzione.\
Restituisce risultati ed errori strutturati, utilizzabili anche in automazioni.

## Formati

La tabella descrive il supporto di IO, non tutte le possibilità delle specifiche dei formati.
«Senza geometria» significa un layer tabellare senza colonna geometrica, non una singola geometria nulla.

| Formato / id CLI | Lettura | Scrittura | Con geometria | Senza geometria | Varianti e limiti principali |
| --- | --- | --- | --- | --- | --- |
| CSV / `csv` | Sì | Sì | WKT o colonne X/Y esplicite | Sì, lettura e scrittura | `.csv`; separatore configurabile; tipi e metadati dipendono dalla rappresentazione testuale |
| Excel / `xls` | Sì | Sì | WKT o X/Y espliciti | Sì, lettura e scrittura | `.xlsx`; l'id `xls` non promette supporto del vecchio `.xls` |
| Arrow IPC / `ipc` | Sì | Sì | Sì, metadati Arrow | Sì, lettura e scrittura | `.arrow` file e `.arrows` stream; scrittura stream con `serialization=stream` |
| GeoParquet / `geoparquet` | Sì | Sì | Sì | Parquet tabellare ordinario non supportato | `.parquet`, GeoParquet 1.0/1.1; singolo file, non directory; la scrittura richiede geometria |
| GeoJSON / `geojson` | Sì | Sì | Sì | Non come layer tabellare; geometrie nulle ammesse | `.geojson`, `.json`; coordinate geografiche; vincoli sui tipi delle proprietà |
| GeoPackage / `gpkg` | Sì | Sì | Sì | Tabelle `attributes` non leggibili; scrittura richiede geometria | `.gpkg`; `inspect` può elencare oggetti non leggibili; selezionare un layer |
| Shapefile / `shp` | Sì | Sì | Sì | Scrittura richiede geometria | `.shp` con companion `.shx`, `.dbf`, `.prj`, `.cpg`; bundle `.shp.d`; limiti DBF su nomi e tipi |
| KML / `kml` | KML e KMZ | KML | Sì | Scrittura richiede geometria | `.kml`, `.kmz` in ingresso; non crea archivi KMZ; proprietà e geometrie possono perdere informazioni |
| DXF / `dxf` | Sì | Sì | Sì | Scrittura richiede geometria | `.dxf`; entità CAD, geometrie approssimate e attributi non conservati integralmente |
| FileGDB / `filegdb` | Con GDAL | Con GDAL | Sì | Tabelle leggibili; scrittura richiede geometria | Directory `.gdb`; profilo `filegdb` / feature `gdal-backend`; precisione e tipi vincolati dal formato |

`catalog` descrive le capacità e le opzioni del binario effettivamente in uso.
Una build senza GDAL risponde `UNSUPPORTED` alle operazioni FileGDB.
Un esito riuscito non implica assenza di perdite: leggere `fidelity`, `loss` e,
nelle conversioni, `read_loss` e `write_loss`.

## Installazione

**CLI.** Scaricare dalla [release GitHub 11.0.0](https://github.com/PlenoraETL/plenora-IO-tools/releases/tag/v11.0.0)
l'archivio della propria piattaforma (Windows o Linux x86-64), nel profilo `base`
o `filegdb`. Estrarre l'intero archivio, mantenendo insieme eseguibile e risorse;
aggiungere la directory del binario al `PATH`. Il comando si chiama `plenora-io`
(`plenora-io.exe` su Windows). La disponibilità del sorgente pubblico non sostituisce
i termini della [licenza](LICENSE).

**Python.** Usare Python 3.14 e la wheel della stessa release:

```powershell
python -m pip install ./plenora_io-11.0.0-py3-none-any.whl
```

La wheel pura richiede la CLI. `Client(binary=...)` ne sceglie il percorso;
in alternativa usare `PLENORA_IO_BIN` o il `PATH`. Una wheel nativa compatibile
include il motore e consente `Client()` senza CLI separata. `client.backend`
distingue `process` e `native`. Gli esempi sotto usano la wheel pura e il binario locale.

**Rust.** I crate si usano dal workspace sorgente, con dipendenza `path`;
non sono pubblicati su crates.io. Conservare l'intero checkout, compreso `vendor/`.
Serve la toolchain indicata in [rust-toolchain.toml](rust-toolchain.toml).
Per l'esempio completo qui sotto creare `target/readme-rust/Cargo.toml` con:

```toml
[package]
name = "io-esempi-documentazione"
version = "0.1.0"
edition = "2021"

[workspace]

[dependencies]
plenora-io-tools = { path = "../../crates/plenora-io-tools" }

```

Il percorso è relativo a quel manifest: adattarlo se il progetto consumatore è altrove.
`plenora_io_tools::operazioni` espone `catalog`, `inspect`, `layers`, `read`,
`write`, `convert`, `capabilities` e `elenca_archivio`.

## Tre esempi CLI

Comandi PowerShell, eseguiti dalla radice del checkout. La build richiesta è:

```powershell
cargo build --release -p plenora-io-tools
```

Preparare una directory nuova e le due fixture (UTF-8 senza BOM):

```powershell
$io = (Resolve-Path target/release/plenora-io.exe).Path
$work = Join-Path (Resolve-Path target).Path ("io-cli-" + [guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
Push-Location $work
$utf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $work 'tabella.csv'), "nome,valore`nAlfa,10`nBeta,20`n", $utf8)
[IO.File]::WriteAllText((Join-Path $work 'punto.geojson'), '{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"nome":"Roma"},"geometry":{"type":"Point","coordinates":[12.5,41.9]}}]}', $utf8)
& $io --version
& $io catalog
```

Esito: exit 0, versione `11.0.0`, catalogo di dieci driver. Su Linux usare il
binario `target/release/plenora-io`; argomenti e JSON delle operazioni sono identici.

### 1. Leggere un CSV senza geometria e tentare la scrittura Parquet

```powershell
& $io read tabella.csv --output tabella.arrow
& $io write tabella.arrow tabella.parquet --to geoparquet
```

La lettura riesce: exit 0, `rows_read: 2`, `truncated: false`, geometria `null`,
consegna Arrow IPC. **La scrittura Parquet senza geometria non è disponibile
in questa versione**: exit 3, `category: unsupported`, `code: UNSUPPORTED`,
`phase: write`, `details.capability_reason: geometry_not_supported`.
`tabella.parquet` non viene pubblicato; `tabella.arrow` resta utilizzabile.
Per scrivere GeoParquet con geometria vedere [gli esempi per formato](docs/ESEMPI.md).

`read` senza `--output` legge e conta le righe: il JSON è un resoconto, non un dump
delle celle. `write` prende un dataset Arrow IPC; `convert` prende direttamente
il formato sorgente. Le destinazioni devono essere assenti.

### 2. Ispezionare uno Shapefile senza .prj

La fixture viene creata dal GeoJSON e privata solo del proprio `.prj`:

```powershell
& $io convert punto.geojson senza-prj.shp --from geojson --to shp --out-opt publish_mode=loose_shapefile_set
Remove-Item -LiteralPath (Join-Path $work 'senza-prj.prj')
$ispezione = (& $io inspect senza-prj.shp | ConvertFrom-Json)
$ispezione.result.layers[0].status
$ispezione.result.layers[0].proposals.crs
& $io read senza-prj.shp --assume-crs EPSG:4326
```

Creazione e ispezione: exit 0. L'ispezione descrive il layer anche se non è ancora
leggibile: `status.readable: false`, errore del layer `CRS_REQUIRED`.
La proposta è `{"id":"EPSG:4326","reason":"geographic_extent"}`.
Le coordinate rientrano in un'estensione geografica: è un indizio, non una prova
del CRS. Qui conosciamo la fixture e lo assumiamo esplicitamente; la lettura
successiva riesce con una riga. `--assume-crs` assegna un'interpretazione,
non riproietta le coordinate. Per altri dati verificare il CRS con chi li fornisce.

`publish_mode=loose_shapefile_set` accetta la pubblicazione di più file separati;
per pubblicare il set come directory in una sola operazione usare `.shp.d`.

### 3. Convertire GeoJSON in GeoPackage

```powershell
& $io convert punto.geojson punto.gpkg --from geojson --to gpkg
& $io read punto.gpkg
Pop-Location
```

Entrambi exit 0: `publish_outcome: published`, una riga scritta e riletta.
La conversione riporta fedeltà `approximating`: consultare le ragioni e i report
di perdita prima di considerare equivalenti tutte le informazioni dei due file.

## Gli stessi esempi in Python

Programma completo, indipendente dalle fixture CLI. Con Python 3.14 e SDK installato,
salvarlo in `target/readme-python-example.py` ed eseguirlo dalla radice del repository.
Su Linux adattare il nome dell'eseguibile togliendo `.exe`.

```python
from pathlib import Path
from tempfile import TemporaryDirectory
from plenora_io import Client, PlenoraError

# Eseguire dalla radice del repository dopo la build release.
client = Client(binary=Path('target/release/plenora-io.exe').resolve())
with TemporaryDirectory(prefix='io-esempi-', dir='target') as tmp:
    d = Path(tmp)
    csv = d / 'tabella.csv'
    csv.write_text('nome,valore\nAlfa,10\nBeta,20\n', encoding='utf-8')
    geojson = d / 'punto.geojson'
    geojson.write_text(
        '{"type":"FeatureCollection","features":[{"type":"Feature",'
        '"properties":{"nome":"Roma"},"geometry":{"type":"Point",'
        '"coordinates":[12.5,41.9]}}]}', encoding='utf-8')

    # 1. CSV senza geometria: lettura riuscita, Parquet non supportato.
    letto = client.read(csv, d / 'tabella.arrow')
    print('CSV:', letto.rows_read)
    try:
        client.write(d / 'tabella.arrow', d / 'tabella.parquet', format='geoparquet')
    except PlenoraError as e:
        print(e.code, e.category, e.phase, e.remote_effect, dict(e.retry))

    # 2. Preparare uno Shapefile senza .prj e leggere la proposta.
    shp = d / 'senza-prj.shp'
    client.convert(geojson, shp, source_format='geojson', target_format='shp',
                   write_options={'publish_mode': 'loose_shapefile_set'})
    shp.with_suffix('.prj').unlink()
    layer = client.inspect(shp).layers[0]
    print('Leggibile:', layer.status['readable'])
    for proposta in layer.proposals.crs:
        print(proposta.id, proposta.reason)
    print('Stima:', layer.row_estimate.rows, layer.row_estimate.source)
    # Qui conosciamo le coordinate della fixture: assumiamo il CRS esplicitamente.
    print('SHP:', client.validate(shp, assume_crs='EPSG:4326').rows_read)

    # 3. GeoJSON -> GeoPackage.
    risultato = client.convert(geojson, d / 'punto.gpkg',
                               source_format='geojson', target_format='gpkg')
    print('GPKG pubblicato:', risultato.published)
    print('GPKG:', client.validate(d / 'punto.gpkg').rows_read)

```

Esito verificato: `CSV: 2`; `UNSUPPORTED unsupported write none {'kind': 'never'}`;
`Leggibile: False`; `EPSG:4326 geographic_extent`; `Stima: 1 exact`;
`SHP: 1`; `GPKG pubblicato: True`; `GPKG: 1`.
I [modelli e le altre modalità dell'SDK](sdk/python/README.md) consentono di leggere
queste informazioni senza analizzare il testo dei messaggi.

## Gli stessi esempi in Rust

Con il manifest precedente, salvare il programma in `target/readme-rust/src/main.rs`.
Eseguirlo dalla radice del checkout con:

```powershell
cargo run --offline --release --manifest-path target/readme-rust/Cargo.toml --target-dir target
```

`--offline` usa la cache Cargo già disponibile dopo la build; se mancano dipendenze
del consumatore, consentirne il download togliendo quel flag.

```rust
use plenora_io_tools::operazioni::{self as io, Richiesta};
use std::{error::Error, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    // Directory nuova a ogni esecuzione; tutti i file restano sotto target/.
    let d = Path::new("target").join(format!("io-rust-{}", std::process::id()));
    fs::create_dir(&d)?;
    fs::write(d.join("tabella.csv"), "nome,valore\nAlfa,10\nBeta,20\n")?;
    fs::write(d.join("punto.geojson"), r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"nome":"Roma"},"geometry":{"type":"Point","coordinates":[12.5,41.9]}}]}"#)?;

    // Le operazioni rendono Result<Value, Value>: Err contiene la busta JSON.
    let esegui = |esito: io::Esito| -> Result<_, Box<dyn Error>> {
        esito.map_err(|busta| std::io::Error::other(busta.to_string()).into())
    };

    // 1. CSV senza geometria: lettura riuscita, Parquet non supportato.
    let letto = esegui(io::read(Richiesta::sulla_sorgente(d.join("tabella.csv"))
        .con_destinazione(d.join("tabella.arrow"))))?;
    println!("CSV: {}", letto["rows_read"]);
    match io::write(Richiesta::sulla_sorgente(d.join("tabella.arrow"))
        .con_destinazione(d.join("tabella.parquet"))
        .con_formato_destinazione("geoparquet")) {
        Ok(valore) => println!("{valore}"),
        Err(busta) => println!("{}", busta["error"]),
    }

    // 2. Shapefile senza .prj: inspect riesce anche con layer non leggibile.
    esegui(io::convert(Richiesta::sulla_sorgente(d.join("punto.geojson"))
        .con_destinazione(d.join("senza-prj.shp"))
        .con_formato_sorgente("geojson").con_formato_destinazione("shp")
        .con_opzione_di_scrittura("publish_mode", "loose_shapefile_set")))?;
    fs::remove_file(d.join("senza-prj.prj"))?;
    let info = esegui(io::inspect(Richiesta::sulla_sorgente(d.join("senza-prj.shp"))))?;
    println!("Leggibile: {}", info["layers"][0]["status"]["readable"]);
    println!("Proposte: {}", info["layers"][0]["proposals"]["crs"]);
    let letto = esegui(io::read(Richiesta::sulla_sorgente(d.join("senza-prj.shp"))
        .con_crs_assunto("EPSG:4326")))?;
    println!("SHP: {}", letto["rows_read"]);

    // 3. GeoJSON -> GeoPackage.
    let scritto = esegui(io::convert(Richiesta::sulla_sorgente(d.join("punto.geojson"))
        .con_destinazione(d.join("punto.gpkg"))
        .con_formato_sorgente("geojson").con_formato_destinazione("gpkg")))?;
    println!("GPKG: {}", scritto["publish_outcome"]);
    let letto = esegui(io::read(Richiesta::sulla_sorgente(d.join("punto.gpkg"))))?;
    println!("GPKG righe: {}", letto["rows_read"]);
    Ok(())
}

```

Esito verificato: due righe CSV; busta `UNSUPPORTED` in scrittura Parquet;
layer Shapefile non leggibile con proposta `EPSG:4326`; una riga dopo l'assunzione;
GeoPackage `published`, una riga riletta. `Ok` contiene il risultato dell'operazione;
`Err` contiene la busta d'errore, senza codice d'uscita di processo.

## Come leggere un errore

La CLI emette su **stdout** una busta JSON `plenora-error-v1` con `status: error`
e un exit code diverso da zero. Leggere i quattro assi di `error`:

| Asse | Domanda a cui risponde | Esempio |
| --- | --- | --- |
| `category` | Che classe di problema è? | `unsupported`, `crs`, `invalid_configuration` |
| `phase` | In quale fase è avvenuto? | `validate`, `read`, `write`, `commit` |
| `remote_effect` | Che effetto può essere già avvenuto sulla destinazione? | `none`, `committed`, `unknown` |
| `retry.kind` | È consentito ritentare? | `never` |

`code` identifica il caso specifico (`CRS_REQUIRED`, `UNSUPPORTED`, `CLI_USAGE`);
`message` serve alla persona. Automatizzare sui campi strutturati, non sul messaggio.
`remote_effect` vale anche per file locali: se è `unknown`, verificare la destinazione
prima di ripetere una scrittura. In Python la radice delle eccezioni è `PlenoraError`;
in Rust la busta è il valore `Err`. Un `inspect` riuscito può contenere errori nei
singoli `layers[].status`: controllare anche quelli.

## Approfondimenti

- [Esempi CLI per tutti i formati](docs/ESEMPI.md), con fixture, risultati e limiti.
- [SDK Python](sdk/python/README.md): installazione, modelli, sorgenti e gestione errori.
- [Documentazione in docs/](docs/): altri riferimenti del progetto.
- [Schema del protocollo CLI](release/cli-protocol-v2.json): campi dei risultati.

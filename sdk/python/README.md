# IO — SDK Python 12.0.0

Leggere, ispezionare e scrivere file geometrici e tabellari da Python, usando gli
stessi driver e risultati strutturati della CLI. Il supporto senza geometria è
specifico del formato: CSV, XLSX e Arrow IPC si leggono e scrivono; il writer
GeoParquet richiede una geometria. La [tabella dei formati](../../README.md#formati)
descrive le altre condizioni.

## Installazione

Serve **Python 3.14** (`>=3.14,<3.15`). Scaricare la wheel dalla
[release GitHub 12.0.0](https://github.com/PlenoraETL/plenora-IO-tools/releases/tag/v12.0.0).
La wheel pura si installa dalla directory del download con:

```powershell
python -m pip install ./plenora_io-12.0.0-py3-none-any.whl
```

Installare anche il binario CLI della stessa versione e indicarlo con
`Client(binary=...)`, `PLENORA_IO_BIN` o `PATH`. La wheel nativa della piattaforma
include il modulo del motore e non richiede un binario separato.
L'ordine di scelta è: `binary` esplicito, `PLENORA_IO_BIN`, modulo nativo,
binario accanto al pacchetto o nel `PATH`. `client.backend` vale `native` o `process`;
`client.binary` è `None` nel primo caso. `Client.version()` legge la versione del
motore, mentre `plenora_io.version()` quella del pacchetto installato.

## Tre esempi completi

Il programma seguente crea tutte le proprie fixture e usa il binario release locale.
Eseguirlo dalla radice del repository, dopo `cargo build --release -p plenora-io-tools`.
Su Linux usare `target/release/plenora-io` senza `.exe`.
Le destinazioni sono nuove; la directory temporanea viene rimossa alla fine.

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

Output storico verificato con Python 3.14.6, wheel pura 11.0.0 e CLI locale 11.0.0:

```text
CSV: 2
UNSUPPORTED unsupported write none {'kind': 'never'}
Leggibile: False
EPSG:4326 geographic_extent
Stima: 1 exact
SHP: 1
GPKG pubblicato: True
GPKG: 1
```

Il primo esempio dichiara un limite del prodotto: il CSV senza geometria è letto
e consegnato in Arrow, ma non viene scritto in Parquet. Il secondo distingue
un'ispezione riuscita da un layer leggibile: la proposta CRS non viene applicata
da sola. L'assunzione è giustificata qui dai dati creati nell'esempio; non è una
riproiezione. Il terzo pubblica il GeoPackage e lo rilegge; controllare anche
`risultato.read_loss`, `write_loss` e `conversion_fidelity` per le perdite.

## Modelli da conoscere

| Modello / metodo | Uso |
| --- | --- |
| `Inspect` da `client.inspect(source)` | `format`, `fidelity`, `layers`; `layer(name)` cerca un layer per nome |
| `Layer` | `id`, `name`, `fields`, `geometry`, `metadata`, `status`, `proposals`, `row_estimate`; `geometry is None` indica un layer tabellare |
| `Layer.status` | `readable` dice se si può leggere; se falso, `error` conserva la busta del motivo |
| `Layer.proposals` / `Proposals` | `crs`, `dbf_encoding`, `geometry`: elenchi di candidati, mai applicati automaticamente; `empty` indica che sono tutti vuoti |
| `CrsProposal` | `id` e `reason`; il candidato può essere passato come `assume_crs` dopo averlo verificato |
| `DbfEncodingProposal` | `encoding` e `reason`; la scelta va in `options={"encoding": ...}` |
| `GeometryProposal` | `options` e `reason`; le opzioni dichiarano WKT o X/Y in un formato tabellare |
| `Layer.row_estimate` / `RowEstimate` | Può essere `None`; altrimenti ha `rows` e `source`: `header`, `metadata`, `index` o `exact`. Un valore da header può includere record cancellati; non equivale sempre a righe effettivamente lette |
| `client.riconosci(path)` / `Riconoscimento` | Sonda i primi 128 KiB: `content` è il descrittore riconosciuto dai byte, `name` quello dal nome; ciascuno può essere `None`. Non apre un driver e non valida il dataset |
| `Validation` da `validate` o `read` | `rows_read`, `truncated`, fedeltà e perdita; `read` valorizza anche `delivered` |
| `WriteResult`, `ConvertResult` | Conteggi, perdite, `publish_outcome`, `published`; distinguere pubblicazione da durabilità confermata |

I modelli conservano il documento di origine in `raw`. Per sorgenti con più layer,
ispezionare gli identificatori e passare `layer=<id>` alle operazioni.

## Scegliere l'operazione

`validate(source)` legge e conta senza consegnare le celle. `read(source, output)`
consegna un file Arrow IPC e restituisce il resoconto. `write(source, destination,
format=...)` prende Arrow IPC. `convert(source, target, source_format=...,
target_format=...)` collega direttamente due formati: gli id sono quelli di
`catalog()`, ad esempio `xls`, `shp`, `geoparquet`.

Le sorgenti possono essere percorsi, `Bytes(nome, dati)` o
`Archivio(archivio, voce, limiti)`; `elenca_archivio()` elenca le voci ZIP.
Il nome logico serve anche a scegliere il driver. `read_options` e `write_options`
indirizzano le opzioni al rispettivo driver; `options` le passa a entrambi.
`Limits` configura le quote dell'operazione. `AsyncClient` espone le stesse
operazioni di dominio con `await`.

Con l'extra opzionale `pyarrow` della wheel (serie `>=25,<26`), `read_table()` rende
`TableRead(table, result)` e `write()` accetta anche oggetti Arrow. La tabella
intera resta in memoria: per dati grandi usare la consegna IPC e un lettore a batch.
Gli esempi sopra non richiedono PyArrow.

## Errori

Catturare `PlenoraError` e leggere `category`, `phase`, `remote_effect`,
`retry` (con chiave `kind`): sono i quattro assi della busta. `code` identifica
il caso specifico; `message` è destinato alla persona. Non fare parsing del testo.
Gli errori del comando hanno classi derivate da `CommandFailed`; errori di
argomento, discovery o protocollo sono anch'essi sotto `PlenoraError`.

`inspect()` può riuscire con `layer.status['readable'] == False`: controllare
`status['error']` e le proposte prima di leggere. La mancanza di `.prj` nell'esempio
produce `CRS_REQUIRED` nel layer, non un'eccezione di `inspect()`.

Una scrittura può essere già avvenuta se l'errore ha `remote_effect: unknown`
(ad esempio dopo un timeout o una risposta non decodificabile). Verificare i file
prima di ritentare. `committed` indica un effetto già pubblicato; anche
`publish_outcome: published_durability_unconfirmed` indica un file pubblicato.
La cancellazione cooperativa attende il rientro del lavoro e non annulla una
pubblicazione già effettuata.

Vedere gli [esempi CLI per formato](../../docs/ESEMPI.md), il
[README della libreria](../../README.md) e lo [schema CLI](../../release/cli-protocol-v2.json).

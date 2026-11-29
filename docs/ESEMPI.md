# Esempi CLI per i dieci formati

Questi esempi creano le proprie fixture, scrivono un file per formato e lo
rileggono con il checkout IO che include la correzione 11.1.0. I comandi sono PowerShell e vanno eseguiti in ordine,
dalla radice del checkout. Ogni blocco indica l'esito osservato sul binario locale.
Su Linux gli argomenti della CLI restano identici; adattare la preparazione dei
file alla propria shell e usare l'eseguibile senza `.exe`.

## Preparazione comune

```powershell
cargo build --release -p plenora-io-tools
$io = (Resolve-Path target/release/plenora-io.exe).Path
$work = Join-Path (Resolve-Path target).Path ("io-formati-" + [guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
Push-Location $work
$utf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $work 'tabella.csv'), "nome,valore`nAlfa,10`nBeta,20`n", $utf8)
[IO.File]::WriteAllText((Join-Path $work 'punto.geojson'), '{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"nome":"Roma"},"geometry":{"type":"Point","coordinates":[12.5,41.9]}}]}', $utf8)
& $io read tabella.csv --output tabella.arrow
& $io read punto.geojson --output punto.arrow
```

Build riuscita. Le due letture hanno exit 0, rispettivamente `rows_read: 2` e `1`,
`truncated: false`; consegnano contenitori Arrow IPC. La prima fixture non ha
geometria, la seconda contiene un punto e l'attributo `nome`.

`write` prende uno di questi contenitori; `read` senza destinazione attraversa
le righe e ne riporta il conteggio, senza stamparne le celle. Per ottenere le
celle aggiungere `--output nuovo.arrow`. Le destinazioni devono essere assenti:
per ripetere tutti gli esempi ripartire dalla preparazione, che crea una directory nuova.

## 1. CSV — `csv`

```powershell
& $io write tabella.arrow esempio.csv --to csv
& $io read esempio.csv
```

Entrambi exit 0; `rows_written: 2`, `rows_read: 2`, geometria assente.
La geometria tabellare si dichiara con `--in-opt wkt_column=<nome>` oppure con
`x_column` e `y_column`, oltre al CRS quando necessario. Non si deduce
automaticamente dalle intestazioni: `inspect` può proporre le opzioni.
In scrittura `geometry_encoding` può essere `wkt` o `xy`; i limiti di tipi e
metadati della rappresentazione testuale vengono riportati nella fedeltà.

## 2. Excel XLSX — `xls`

```powershell
& $io write tabella.arrow esempio.xlsx --to xls
& $io read esempio.xlsx
```

Entrambi exit 0; due righe scritte e rilette. Il nome del driver è `xls`, ma
questo esempio e il supporto dichiarato riguardano **XLSX**, non il vecchio `.xls`.
Per dati geometrici usare le opzioni WKT o X/Y e un CRS esplicito; un normale
foglio senza geometria non ne richiede uno. La scrittura osservata riporta
`approximating`: verificare conversioni di tipi e metadati nel report.

## 3. Arrow IPC — `ipc`

```powershell
& $io write punto.arrow esempio.arrow --to ipc
& $io read esempio.arrow
& $io write punto.arrow esempio.arrows --to ipc --out-opt serialization=stream
& $io read esempio.arrows
```

Tutti exit 0; una riga per scrittura e lettura, fedeltà `lossless` su questa fixture.
Sono supportati il contenitore `file` (default) e la serializzazione `stream`;
il suffisso da solo non sceglie il writer stream. Quest'ultimo viene comunque
pubblicato dopo la scrittura completa, non consegnato progressivamente al destinatario.
IPC supporta anche tabelle senza geometria, come `tabella.arrow` della preparazione.

## 4. GeoParquet — `geoparquet`

```powershell
& $io write punto.arrow esempio.parquet --to geoparquet
& $io read esempio.parquet
```

Entrambi exit 0; una riga scritta e riletta. Scrittura `approximating`, lettura
`lossless` sul file prodotto: la fedeltà del file risultante non annulla le perdite
già avvenute in scrittura. Il driver legge GeoParquet 1.0/1.1 e singoli file,
non directory Parquet. Può usare metadati geometrici Arrow o, nei file privi di
metadati `geo`, il riconoscimento della colonna geometrica previsto dal driver.

Il driver scrive **Parquet puro senza metadati `geo` quando il layer non ha
geometria**, e GeoParquet quando la geometria e' presente. Il caso tabellare:

```powershell
& $io write tabella.arrow tabella.parquet --to geoparquet
& $io read tabella.parquet --output riletta.arrow
& $io convert tabella.parquet ritorno.csv --from geoparquet --to csv
& $io read ritorno.csv
```

Tutti exit 0, due righe senza geometria. Il test del binario esegue questa
sequenza anche con celle nulle e confronta valori, tipi e null nel round trip
CSV -> Parquet -> CSV. Restano i limiti di rappresentazione dei tipi del CSV.

## 5. GeoJSON — `geojson`

```powershell
& $io write punto.arrow esempio.geojson --to geojson
& $io read esempio.geojson
```

Entrambi exit 0; una riga scritta e riletta, fedeltà `conditional`.
La fixture è una FeatureCollection con coordinate geografiche. Geometrie nulle
sono rappresentabili, ma il writer non accetta un contratto puramente tabellare
senza colonna geometrica. Proprietà e tipi devono essere rappresentabili in JSON;
una conversione non è una riproiezione.

## 6. GeoPackage — `gpkg`

```powershell
& $io write punto.arrow esempio.gpkg --to gpkg
& $io read esempio.gpkg
```

Entrambi exit 0; una riga scritta e riletta. Scrittura `approximating`, lettura
`conditional`. Il driver legge e scrive anche tabelle senza geometria,
registrate in `gpkg_contents` con `data_type = 'attributes'`:

```powershell
& $io write tabella.arrow tabella.gpkg --to gpkg
& $io read tabella.gpkg
```

Entrambi exit 0, due righe. Il GeoPackage aggiunge una chiave primaria intera
quando manca; la rilettura la espone. `inspect` puo' elencare anche oggetti non
leggibili, per esempio tiles e viste: controllare `layers[].status`.

## 7. Shapefile — `shp`

```powershell
& $io write punto.arrow esempio.shp.d --to shp
& $io read esempio.shp.d
```

Entrambi exit 0; una riga scritta e riletta. `.shp.d` è una directory che contiene
il set Shapefile e ne permette la pubblicazione con un unico rename.
Per file sciolti usare una destinazione `.shp` e accettare esplicitamente
`--out-opt publish_mode=loose_shapefile_set`: il set di più file non è pubblicato
in modo atomico rispetto a un arresto del sistema.

I companion appartengono al dataset: conservare `.shx`, `.dbf` e, quando presenti,
`.prj` e `.cpg`. Un `.prj` mancante può lasciare il layer non leggibile finché
non si sceglie il CRS; vedere [l'esempio di ispezione](../README.md#2-ispezionare-uno-shapefile-senza-prj).
Il writer richiede geometria; nomi, larghezze, tipi e codifica degli attributi
sono soggetti ai limiti DBF. Qui la scrittura è `approximating` e la lettura `conditional`.

## 8. KML e KMZ — `kml`

```powershell
& $io write punto.arrow esempio.kml --to kml
& $io read esempio.kml
```

Entrambi exit 0; una riga scritta e riletta, fedeltà `approximating`.
Il writer produce **KML XML, non ZIP/KMZ**. Anche assegnargli un nome `.kmz`
non cambia la serializzazione: non usarlo per creare un archivio KMZ.
Attributi, tipi e geometrie sono limitati dalla rappresentazione KML;
il writer richiede una colonna geometrica.

Per provare il lettore KMZ si crea qui l'archivio con la libreria standard Python
(Python deve essere nel `PATH`); IO viene usato per la lettura:

```powershell
python -c "import zipfile; z=zipfile.ZipFile('esempio.kmz','w',compression=zipfile.ZIP_DEFLATED); z.write('esempio.kml','doc.kml'); z.close()"
& $io read esempio.kmz
```

Creazione archivio exit 0; lettura exit 0, una riga. La compressione è eseguita
dal codice della fixture, non da un writer KMZ di IO.

## 9. DXF — `dxf`

```powershell
& $io write punto.arrow esempio.dxf --to dxf
& $io read esempio.dxf
```

Entrambi exit 0; una riga scritta e riletta, fedeltà `approximating`.
DXF non è un contenitore tabellare generale: gli attributi non vengono conservati
integralmente e alcune geometrie vengono approssimate. Il writer richiede geometria.
Per CRS non dichiarati in ingresso occorre un'assunzione esplicita; non dedurre
un CRS dalla sola presenza di coordinate CAD.

## 10. FileGDB — `filegdb`

Serve un binario con `gdal-backend` e il relativo runtime GDAL. La build comune
iniziale è senza questa feature: con quella, lettura e scrittura FileGDB rispondono
exit 3 / `UNSUPPORTED`. Per questo blocco impostare `PLENORA_IO_GDB_BIN` al percorso
del binario del profilo `filegdb`, oppure di una build locale con
`cargo build --release -p plenora-io-tools --features gdal-backend` e GDAL configurato.

La fixture usa lo Shapefile creato al punto 7: la sua lettura dichiara esplicitamente
dimensioni XY e tipo Point, necessari al writer FileGDB. Il contratto generico
del GeoJSON iniziale dichiara dimensioni `unknown` e viene rifiutato da questo writer.

```powershell
$ioGdb = $env:PLENORA_IO_GDB_BIN
& $io read esempio.shp.d --output punto-xy.arrow
& $ioGdb write punto-xy.arrow esempio.gdb --to filegdb
& $ioGdb read esempio.gdb
```

Verificato anche con build locale `gdal-backend` e runtime GDAL 3.13.2:
tutti exit 0, una riga consegnata, scritta e riletta. La directory `.gdb` è il
dataset: non sostituirla con un singolo file interno.
La fedeltà FileGDB osservata è `approximating`; il report segnala tra l'altro
precisione nativa, metadati e identificatore nativo non conservati integralmente.
Le tabelle senza geometria sono leggibili, ma il writer richiede geometria.

## Fine e interpretazione degli esiti

```powershell
Pop-Location
```

Il catalogo dichiara `write_capabilities.requires_geometry`: `false` per
Parquet/GeoParquet, GeoPackage, XLSX, CSV e IPC; `true` per GeoJSON, KML, DXF,
Shapefile e il writer FileGDB. La verifica comune rifiuta un layer tabellare per
questi ultimi con `UNSUPPORTED`, fase `write`, ragione `geometry_not_supported`,
prima di pubblicare file. FileGDB senza backend dichiara invece il backend assente.

Le fixture restano nella directory `target/io-formati-*` creata all'inizio.
I risultati sopra riassumono esecuzioni reali su Windows x86-64; non dimostrano
che ogni tipo o variante del formato sia rappresentabile. Le opzioni del binario
si consultano con `catalog`, i layer con `inspect` e `layers`.
`status: ok` va letto insieme a fedeltà e perdite; per gli errori usare
[i quattro assi della busta](../README.md#come-leggere-un-errore).

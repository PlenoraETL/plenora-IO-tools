# Ingegneria — come funziona e come viene verificato

Questo documento descrive la costruzione interna e la verifica. La superficie
che un consumatore vede sta in [PRODUCT.md](PRODUCT.md); lo stato del percorso
di rilascio sta in [RELEASE.md](RELEASE.md).

---

## Struttura dei crate

```
plenora-io-model     tipi semantici: contratti, geometria, WKB/WKT, errori, budget
plenora-io-core      pipeline: registry, adapter di lettura, publish, capability
driver-common        codice condiviso fra driver: WKT lossless, prevalidazione Arrow
driver-<formato>     dieci driver, uno per formato
plenora-io-tools       binario `plenora-io` e le buste JSON
plenora-bench        misure di prestazione, non spedito
plenora-fuzz         attrezzaggio di fuzzing, non spedito
```

Le dipendenze vanno in una direzione sola: i driver dipendono da `core` e da
`model`, mai fra loro. `model` non conosce i driver.

`vendor/dxf`, `vendor/gdal` e `vendor/shapefile` sono fork governati, fissati
da un lock più un registro di provenienza. Entrano nel grafo come
**dipendenze dirette per percorso con un nome di pacchetto proprio**
(`plenora-fork-dxf`, `plenora-fork-gdal`, `plenora-fork-shapefile`), mentre il
nome della libreria resta quello upstream. Fino alla 4.1.1 erano
`[patch.crates-io]`, e una patch vale solo dal workspace radice: chi usava
questi crate come dipendenza riceveva le versioni di crates.io senza i delta.
Allora la compilazione falliva per coincidenza -- i driver chiamano API che
solo i fork espongono --, non per costruzione. `scripts/fork_comune.py` vieta
che una sezione `[patch]` ricompaia, e il consumatore esterno di
`scripts/check_superficie_rust.py`, senza `[patch]`, prova che il grafo di chi
dipende da noi contiene i fork e nessun crate upstream con lo stesso nome.

Il lock ne fissa il **tree hash**, calcolato **esclusivamente sull'insieme che
git traccia**. Un artefatto di build non può alterarlo — è il punto: un lock
ricalcolato con `vendor/<crate>/target/` presente registrerebbe un residuo come
contenuto del fork governato. Un file estraneo viene comunque **rifiutato a
parte**, perché non alterare l'impronta non vuol dire ignorare.

Due conseguenze operative:

* impacchettare un fork richiede `--target-dir` **fuori** dall'albero
  vendorizzato. `cargo package` scrive altrimenti in `vendor/<crate>/target/`.
  Quell'artefatto **non entra nel tree hash** — l'impronta guarda solo ciò che
  git traccia, ed è la proprietà che impedisce a un lock ricalcolato di
  registrarlo come contenuto del fork — ma viene **rifiutato a parte**, come
  file estraneo dentro un albero governato. Le due difese sono indipendenti:
  l'impronta non si può avvelenare, e l'estraneo non resta invisibile;
* `vendor/gdal` **non è impacchettabile** con `cargo package`: conserva
  `.cargo_vcs_info.json`, un nome che Cargo riserva. Il metadato è tenuto di
  proposito per l'attribuzione, e il crate non viene mai pubblicato — è
  risolto per path. Il limite è di `cargo package`, non del fork.

## Interfaccia dei driver

Un driver implementa `FormatDriver`, che ha due soli metodi statici:

```rust
fn open(&self, source: Source, opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>>;
fn create(&self, sink: Sink, plan: &WritePlan, opts: &WriteOptions) -> Result<Box<dyn FormatWriter>>;
```

`open` non legge righe: legge header, schema e CRS, e restituisce un handle.
Lo **stato mutabile vive nel reader**, non nell'handle: da un handle si aprono
più reader indipendenti se il formato lo consente, e il descrittore dichiara
quanti.

`create` verifica che il contratto sia **rappresentabile** prima di toccare la
destinazione. Un piano che il formato non sa scrivere è rifiutato in fase di
validazione, non a metà scrittura.

`ReadOptions` è consumato **per valore**, e non è una preferenza stilistica: le
opzioni trasportano l'`InputPermit`, che il preflight estrae per `move`. Da un
riferimento condiviso non si estrae nulla, e le alternative che lo conservassero
reintrodurrebbero proprio ciò che il permit esiste per escludere — uno stato
mutabile dietro una firma immutabile, e la possibilità di osservare due volte la
stessa sorgente.

## Pipeline di lettura

Il perimetro fisico e' dichiarato in `plenora-io-core/src/dataset_files.rs`:
il costruttore di ogni `FormatDescriptor` richiede la sua dichiarazione,
anche per i driver a file singolo. La stessa tabella guida preflight,
risoluzione dei companion e no-clobber. Un companion presente partecipa a
quota, identita' e footprint anche quando il decoder lo ignora; gli alberi
comprendono tutti i discendenti. Il principale e i suffissi SQLite seguono
le regole del filesystem. Per i companion con estensione si conserva lo stem
del principale: la grafia esatta ha precedenza, poi si confronta l'estensione
senza distinguere le maiuscole e si rifiutano i candidati ambigui. Nel
contenitore Shapefile si risolve anche la grafia effettiva di `data.shp`.
Le prove enumerano ogni voce della tabella e simulano i nomi ambigui anche
sui filesystem Windows non sensibili alle maiuscole.
I test dei symlink li creano quando il sistema concede il privilegio.


```
Source ──preflight──> open ──> OpenDatasetHandle ──> open_layer_reader ──> next_batch*
           │                        │                                          │
           │                        └─ contratti di layer                      └─ RecordBatch
           └─ enumera, addebita, pubblica il footprint
```

Il **preflight** enumera la sorgente e ne addebita il costo al budget prima che
il driver la apra. Per i formati a lettura materializzata è l'unica difesa: il
parser ha bisogno di tutto l'input prima di consegnare la prima riga, e un
limite verificato dopo non è un limite.

«Materializzata» descrive **quanto input serve**, non dove sta. Il supporto
fisico è un asse separato — il buffering — e confondere i due è il difetto che
il modello tiene distinto per costruzione: un parser che riversa tutta la
sorgente in uno spool RAM-poi-disco è materializzato con buffering adattivo, e
la coppia dice che serve tutto l'input ma non tutta la memoria.

L'adapter comune impone l'**atomicità operativa**: qualunque sia la modalità
nativa del formato, il consumatore vede uno stream sequenziale, e un errore a
metà non consegna righe. Ciò che il driver produce in anticipo finisce nello
spool.

### Spool e memoria

Il buffering è adattivo: memoria finché il budget lo consente, poi un file
temporaneo. Lo spool è **bounded** — superare la quota di spill è
`ResourceLimit`, non una scrittura senza fine.

La soglia di migrazione **non è `memory_bytes`**: è la metà della capacità di
memoria *effettiva*, cioè metà del minimo fra la quota locale della pipeline e
quella del pool condiviso quando un pool c'è. L'altra metà resta al batch che il
reader sta materializzando: con la soglia al 100% il buffer potrebbe consumare
l'intera quota e far fallire la materializzazione del batch successivo, cioè
rendere lo spool inutile proprio nel caso che deve risolvere. Derivarla dalla
capacità effettiva e non dal solo limite locale ha la stessa ragione: con un pool
più stretto, metà del limite locale sarebbe irraggiungibile e la migrazione non
scatterebbe mai.

Ne segue un vincolo che chi stringe `--memory-bytes` incontra: la quota deve
restare **oltre il doppio** di un batch materializzato, il cui target di default
è 8 MiB. Sotto quel valore il buffer sotto soglia e il batch in arrivo non ci
stanno insieme, e l'operazione si ferma con `LIMIT_EXCEEDED` — «batch
materializzato oltre la quota prenotata». È un rifiuto corretto, e non dice
niente sul buffering.

Il file temporaneo **non ha nome**. È creato con `tempfile::tempfile_in`, cioè
scollegato dal filesystem appena aperto su Unix e con `FILE_FLAG_DELETE_ON_CLOSE`
su Windows: nessun altro processo può aprirlo, perché non esiste un path da
aprire, e non restano orfani da spazzare nemmeno dopo un `SIGKILL` — il kernel
libera l'inode alla chiusura del descrittore.

`PLENORA_SPILL_DIR` sceglie la directory che ospita quell'inode, e serve a
metterlo su un volume capiente o veloce; senza la variabile si usa la directory
temporanea di sistema. Non vive accanto alla destinazione. Se la variabile è
impostata ma la directory non è utilizzabile, la creazione **fallisce chiuso**:
un ripiego silenzioso metterebbe dati su un volume che l'operatore non ha
scelto.

### Projection e pruning

`ReadRequest` distingue tre cose che è facile confondere:

| | |
|---|---|
| **projection** | quali colonne servono. Over-return ammesso, under-return vietato: un reader può restituire più colonne di quelle chieste, mai meno |
| **pruning** | quali blocchi si possono saltare senza leggerli. È un'ottimizzazione: saltare meno è sempre corretto |
| **filtering** | **non esiste**. La libreria non filtra righe: quella è responsabilità del chiamante |

`BatchTarget` è una **stima**, non un limite di memoria: le colonne a larghezza
variabile non consentono di conoscere in anticipo la dimensione di un batch.

La geometria è inclusa solo se la projection la richiede, se serve a un hint di
pruning spaziale, o se il contratto del consumatore la impone — mai forzata per
letture puramente tabellari.

## Pipeline di scrittura

### Rappresentabilita' dei valori DBF

Il driver Shapefile rifiuta i valori che non entrano nei campi DBF. La perdita
pianificata in `driver/perdita_pianificata.rs` descrive coercizioni di tipo e
metadati, non autorizza tagli o arrotondamenti di celle neppure con policy che
accettano perdite. E' la stessa scelta dei rifiuti numerici di GeoPackage.
Il rifiuto usa `shapefile.cell_not_representable` e la diagnostica strutturale
di riga; nessun valore entra nel messaggio. La prevalidazione del batch precede
il writer della dipendenza, e l'adapter comune vieta `finish` dopo un errore.

| Tipi Arrow al confine DBF | Percorso e controllo |
|---|---|
| Int8/16/32/64, UInt8/16/32/64 | Numeric 18/0: il testo prodotto dal `f64` deve coincidere con l'intero originale e occupare al massimo 18 byte, segno compreso. Non si usa un cast inverso saturante. |
| Float32/64 | Numeric 20/8: formattazione identica a `dbase`, massimo 20 byte; il testo deve tornare allo stesso valore binario, incluso il segno dello zero. Non finiti rifiutati. Float32 viene promosso esattamente a Float64; i non diadici come 0.1f32 sono rifiutati quando otto decimali non conservano il valore promosso. |
| Boolean | Logical: vero, falso e null, senza passaggio numerico. |
| Utf8 | Character 254: lunghezza in byte UTF-8, la codepage fissata dal builder e dichiarata nell'header; nessun taglio; vuoto, spazi iniziali/finali e NUL rifiutati. |
| Date32, Date64 | Character: data civile; Date64 deve essere multiplo di 86.400.000 ms, anche prima dell'epoca. |
| Time32(s/ms), Time64(us/ns), Timestamp(s/ms/us/ns, con/senza timezone) | Character: renderer temporale comune con tutte le cifre dell'unita', poi controllo dei 254 byte. |
| Float16, Decimal32/64/128/256, LargeUtf8/Utf8View, Binary/LargeBinary/BinaryView/FixedSizeBinary | Celle non nulle rifiutate dal renderer comune; nessun fallback numerico o testuale approssimato. |
| Duration, Interval, List/LargeList/FixedSizeList/ListView/LargeListView, Struct, Map, Union, Dictionary, RunEndEncoded | Non supportati: rifiuto nella capability o nel renderer, mai riduzione silenziosa. |
| Null e celle nulle | Restano null nella rappresentazione DBF del tipo scelto; non si legge il payload di una cella nulla. |

In lettura, N con decimali e F restano Float64, coerentemente con il contratto
numerico dei driver: non si cambia implicitamente schema in Decimal. Si
normalizzano segno, cifre ed esponente del testo originale e del rendering
round-trip di f64; se differiscono si rifiuta. E' fedelta' decimale, non la
pretesa che 0.1 sia una frazione binaria esatta. F viene ricostruito dai byte
ASCII, senza utilizzare il valore f32 intermedio di dbase. Gli interi N larghi
senza decimali mantengono il percorso i64 esatto. Il vecchio avviso
`dbf_numeric_integer_precision_unverifiable` e' sostituito da questa verifica:
un numero attestato non riceve un falso avviso, uno alterato viene rifiutato.

Character conserva gli spazi iniziali (`TrimOption::End`); gli spazi ASCII
finali sono convenzionalmente padding e un campo interamente padding e' null.
Il formato non distingue null da stringa vuota: il writer rifiuta quest'ultima.
I NUL finali sono padding: si rimuovono prima degli spazi finali. Un NUL
seguito da byte non NUL resta rifiutato prima del parser che troncherebbe il campo.

Il `.cpg` (massimo 128 byte) deve concordare con la codepage specifica
dichiarata dall'LDID; dichiarazioni discordi sono rifiutate. LDID 0x00 e 0x57
sono compatibili con qualunque `.cpg` supportato. Supportiamo UTF-8/65001,
ASCII/20127, ISO-8859-1/LATIN1/28591 e Windows-1250..1258 (anche CP e numero).
Senza `.cpg`: LDID 0xF0 = UTF-8, 0x57 = Latin-1 limitato ai byte non ambigui, 0x03 = Windows-1252,
0xC8..0xCB = Windows-1250/1251/1254/1253; LDID 0 ammette solo ASCII, senza
indovinare una codepage per gli altri byte. Ogni altra codepage e' rifiutata.
`encoding_rs =0.8.41` e' una dipendenza diretta pinnata del driver SHP
per le tabelle Windows e la decodifica senza replacement. Latin-1
viene decodificato separatamente: non e' un alias di Windows-1252. Sotto
LDID 0x57 senza `.cpg`, i byte 0x80..0x9F sono rifiutati: non si puo'
distinguere Latin-1 da Windows-1252 usato dai produttori ANSI. Serve un
`.cpg` esplicito per risolvere questa ambiguita'. In Windows-1252 i byte
non definiti 0x81, 0x8D, 0x8F, 0x90 e 0x9D sono sempre rifiutati.
Nomi e Character sono ricostruiti dai byte dopo la verifica; nessun risultato
della decodifica permissiva interna di dbase viene pubblicato. Il `.cpg`
`UTF-8` accompagna ora l'LDID 0xF0 gia' scritto: e' incluso in no-clobber,
quota, staging e publish ordinato (prima del marker `.shp`).

Le fixture offline originali in `driver-shp/src/tests/dbf_lettura.rs` costruiscono
header, descrittori e payload esatti senza writer numerici intermedi.

Le prove offline in `driver-shp/src/tests/dbf_scrittura.rs` confrontano anche
descrittori e byte dei record, e verificano il mancato publish dopo un batch
valido seguito da uno non rappresentabile. La misura delle righe di prodotto
viene aggiornata senza cambiare il tetto.

```
WritePlan ──validate_write──> create ──> write_to_layer* ──> finish ──> Published
              │                                                 │
              └─ capability-check per formato                   └─ publish atomico
```

Il **capability-check** è fail-closed: ciò che il formato non dichiara di saper
scrivere viene rifiutato. I driver possono aggiungere vincoli propri, mai
rimuoverne.

**EWKB in ingresso.** Prima del capability-check, `io.write` e `io.convert`
portano a WKB ISO una geometria dichiarata `ewkb` quando il sink non la scrive
(`plenora_io_core::ewkb`; oggi tutti tranne Arrow IPC). E' la forma che
plenora-database-tools emette, e `ARROW-VOCABULARY-1.0` la ammette. La
conversione conserva i valori delle coordinate bit per bit e scrive WKB ISO
little-endian: da un EWKB little-endian cambiano solo la parola di tipo e lo
SRID, da uno big-endian anche l'ordine dei byte (il valore si conserva, i byte
no). Non perde il SRID in
silenzio: e' ammessa solo se il SRID coincide con l'autorita' del CRS dei
metadati, e ogni geometria del payload deve portare quel SRID o nessuno.
Altrimenti e' un rifiuto `geometry_encoding` prima di creare la destinazione,
o un errore WKB durante la scrittura, che non pubblica nulla.

Il **publish** ha tre forme, e **due sole** sono crash-atomic: il rename di un
file singolo e il rename di una directory-dataset. La terza — il set di file
sciolti dello Shapefile, `*.shp` più companion — non lo è e non può esserlo,
perché quattro file separati non diventano visibili in un atto solo. Il
contratto di quella forma, l'opt-in che la richiede e la procedura di recovery
stanno in [PRODUCT.md § Publish](PRODUCT.md#publish-che-cosa-diventa-visibile-e-quando).

Con `--durable` il publish esegue `fsync` prima del rename, e l'esito di
durabilità è riportato: un `fsync` fallito **dopo** il rename è un caso distinto
da un publish non avvenuto, e il chiamante deve poterli separare.

Una scrittura rifiutata non lascia una destinazione, **tranne** nel set sciolto
con rollback fallito: lì l'errore dichiara `RemoteEffect::Partial` e
`RetryDisposition::RequiresRecovery`, ed è l'unico posto del componente dove un
errore ammette che il filesystem possa essere rimasto sporco. Ammetterlo è la
ragione per cui quei due campi esistono: un errore che tacesse sarebbe peggiore
del set sciolto stesso.

### Che cosa invecchia quando cambia una dipendenza

Gli artefatti di profondità del fuzzing e il confine ASan non dichiarano una
proprietà: la **misurano**, e portano l'impronta del perimetro che la determina.
Quando quel perimetro cambia, l'impronta non coincide più e il gate diventa
rosso — è il meccanismo che impedisce a una misura di sopravvivere al codice che
descriveva.

`Cargo.lock` è **dentro il perimetro di tutti**. Ne segue un fatto operativo che
conviene conoscere prima di aggiungere un crate, invece di scoprirlo un rosso
per volta:

| che cosa rimisurare | come |
|---|---|
| `assurance/profondita-fuzz-shapefile.json` | `bash scripts/fuzz-profondita.sh shp_reader` |
| `assurance/profondita-fuzz-geojson.json` | `bash scripts/fuzz-profondita.sh geojson_reader` |
| `assurance/profondita-fuzz-wkt.json` | `bash scripts/fuzz-profondita.sh wkt_parse` |
| `assurance/profondita-fuzz-filegdb.json` | `bash scripts/fuzz-profondita.sh filegdb_reader` |
| `assurance/asan-filegdb.json` | `bash scripts/asan-filegdb.sh` |

**Sono cinque, e la quinta è quella che si dimentica**: `asan-filegdb.json`
porta la stessa impronta del perimetro FileGDB, quindi resta rossa da sola dopo
che le quattro profondità sono tornate verdi. Se la sua corsa cambia
`contatori_di_copertura`, il valore va allineato anche in
`assurance/current-state.json` (`chiuso.fuzz_filegdb`), perché
`stato.fonti-legate` pretende che i due coincidano.

Le misure si rifanno **dopo** aver finito ogni modifica al codice, non durante:
gli artefatti registrano anche la riga di ciascun simbolo, quindi invecchiano
pure quando il codice si limita a spostarsi. Lo stesso vale per una modifica ai
soli commenti dentro un file del perimetro.

### Dove finiscono i log di una corsa

`S9_CHECKPOINT_LOG_DIR` sceglie dove il checkpoint scrive i propri passi e il
`risultato.json`. Il default è `/tmp`, che dentro un container sparisce con il
container: l'evidenza di una misura non si ricostruisce da un rapporto, quindi
una corsa di cui contano gli artefatti va puntata su un percorso che sopravvive.

`/.s9-checkpoint/<sha>-attempt-<n>` è quel percorso, ed è ignorato da Git per
due ragioni distinte. La prima è ovvia: sono artefatti locali. La seconda no —
l'impronta dell'albero enumera i file non tracciati **non ignorati**, quindi una
directory di log visibile renderebbe rosso `albero_invariato` per colpa dei log
della corsa che lo sta calcolando.

Una sottodirectory **nuova e vuota per tentativo**, non una riusata: i log di
una corsa precedente verrebbero attribuiti a quella nuova, o entrerebbero nel suo
manifesto degli artefatti.

`target/` sarebbe altrettanto persistente — nella ricetta Docker è un *volume*,
che sopravvive alla rimozione del container, ed è ciò che le corse fino a
`f4f8471` usavano. La differenza è che dal bind mount i log si leggono
direttamente, mentre da un volume serve un secondo container che lo monti.

## Difese sui formati ostili

| | |
|---|---|
| **prevalidazione** | i decoder compressi verificano rapporto e struttura **prima** di materializzare le celle |
| **barriera anti-panic** | i parser di terze parti che possono panicare girano dietro una barriera che converte il panico in errore tipizzato. Un panico catturato resta un panico avvenuto: la barriera è l'ultima difesa, non la prima |
| **GeoParquet** | larghezza del dizionario, allocazione di pagina e statistiche sono validate prima dell'uso; il pruning è fail-open, quindi una statistica sospetta fa leggere di più, mai di meno |
| **WKB/WKT** | ogni geometria passa da tetti su byte, componenti e profondità, in lettura e in scrittura. Per il WKT i tetti si applicano **durante** il parse (S12): l'analisi costruisce la geometria mentre consuma il testo e addebita ogni coordinata quando la legge, quindi ciò che non è stato letto non è stato allocato |

#### La capability `hostile_input_hardened`

Il catalogo la dichiara per driver, e dice una cosa sola: ogni testo che quel
driver interpreta come geometria passa da un'analisi che applica i tetti
**durante** il parse. `false` non dice «insicuro» — dice **non dichiarato**: un
driver binario ha altre difese, e riassumerle in un booleano solo lo renderebbe
inutile.

Oggi la dichiarano `csv`, `xls` e `geojson`.
`scripts/check_capability_input_ostile.py` non le crede: confronta la
dichiarazione con gli entry point che il driver attraversa davvero, nei due
versi — un `true` senza il parser è rosso, e un parser senza il `true` pure,
perché una garanzia che non è dichiarata è una garanzia che nessuno può usare.

Il campo entra nel catalogo come additivo opzionale, che la regola del
protocollo consente **con un record d'impatto**: il record è in
`release/cli-protocol-v2.json`, e il gate del contratto lo pretende.

#### L'unica incompatibilità osservabile di S12

Il parser WKT progressivo accetta esattamente ciò che accettava il precedente —
una sonda lo confronta con esso su oltre trecento casi generati per
combinazione — **salvo una cosa**: il testo non-whitespace che segue la
geometria era ignorato e ora è rifiutato.

`POINT (1 2))` e `POINT (1 2) POINT (3 4)` erano un punto, e il resto non
c'era. Una cella WKT rappresenta una geometria completa: ignorare una parentesi
in più o una seconda geometria nasconde un input malformato e contraddirebbe la
garanzia `hostile_input_hardened`. È un bug del confine precedente, non una
sintassi da conservare.

Lo spazio finale resta accettato, perché non è testo. Il rifiuto è un errore di
**sintassi** (`data_mapping/read/FORMAT_ERROR/never`), non di budget: dire «limite
superato» a chi ha una parentesi di troppo lo manderebbe ad allargare una quota
che non c'entra.

## Gestione degli errori

Ogni errore pubblico porta il quartetto `(category, phase, code, retry)` più
`remote_effect`. Il testo è scelto a compile time: vedi
[PRODUCT.md § PublicMessage](PRODUCT.md#publicmessage--il-testo-è-scelto-a-compile-time).

I nomi di campo e di layer non entrano nel testo: entrano in campi tipizzati che
raggiungono `error.details` sul wire. I dettagli delle perdite usano indici strutturali e categorie statiche.

---

## Verifica

### CI locale prima della consegna (sviluppatori e agenti)

Prima di consegnare una modifica si esegue
`python scripts/qualifica.py --rigenera`, poi `--solo-verifica`, e si allega
il verbale `target/qualifica/<corsa>/verbale.json` con i log pertinenti.
I gate non eseguiti sono `da CI/VM`, con comando e motivazione; il tetto non
viene modificato. La CI usa lo stesso comando diviso nei gruppi statici,
Rust e SDK. La procedura di rilascio e' in [RELEASE.md](RELEASE.md).

`ci_locale.py --esegui --profilo pr` resta il lettore generico del piano
Actions, con ricevuta `target/ci-locale/<corsa>/ricevuta.json`.
**Dichiarare verde solo ciò che la ricevuta dice PASS.** FAIL, NON ESEGUITO e
SALTATO hanno motivazioni distinte e non attestano la parità con la CI.

`python scripts/ci_locale.py --piano` stampa il piano JSON senza eseguire i
passi. Il piano deriva da `.github/workflows`, espande le matrici statiche,
le chiamate riusabili locali e le action composite. Conserva filtri PR,
condizioni, ambiente, shell, directory, servizi e dichiarazioni delle
toolchain. I filtri dei percorsi sono conservati ma non riducono la verifica
locale: senza il contesto della PR si considera l'intero piano.
Il gruppo statico di `qualifica.py` comprende inventario, controlli e discovery di `scripts/test_ci_locale.py`; ogni comando passa dallo stesso runner.

`--job windows` (ripetibile, oppure identificatore completo dal piano) limita
l'esecuzione, conservando gli altri passi nella ricevuta come NON ESEGUITI.
`--timeout` limita ciascun processo. Exit 1 indica almeno un FAIL; exit 2
indica una verifica incompleta o un errore del piano. Exit 0 richiede tutti
i passi PASS. L'esecuzione resta sequenziale e imposta `CARGO_BUILD_JOBS=4`
e `CARGO_INCREMENTAL=0`, registrando anche l'ambiente dichiarato dal workflow.

Il [contratto comune schema 2](#ci-locale-contratto-comune-della-famiglia-schema-2)
definisce opzioni, checkout e ricevute.
La tabella `ACTION_MAP` traduce checkout e verifiche di setup
Python/Rust; non scarica action o toolchain. La cache non viene
attestata. Ogni altra action è NON ESEGUIBILE con motivo. I job per un altro
sistema operativo e le shell mancanti sono NON ESEGUITI, senza sostituire pwsh
con Windows PowerShell. Le condizioni/espressioni ignote, i trasferimenti
di artefatti e le dipendenze `needs` non riprodotte sono NON ESEGUITI.
Le versioni richieste vengono verificate: poter leggere il piano con un
Python precedente a 3.14 non qualifica quel runtime.

Servizi/container dichiarati e comandi live sono NON ESEGUITI per default.
`--servizi-live` abilita i comandi live, ma non inventa il provisioning dei
servizi Actions. Pubblicazioni e workflow di release restano vietati anche
con questa opzione. Nessuna ricevuta locale dimostra la configurazione dei
required checks del server: dai file si osservano i job e `continue-on-error`.

### Due livelli

| | Quando | Che cosa esegue |
|---|---|---|
| **livello 1** | durante una tranche | tutti i passi del checkpoint **tranne** fuzz e copertura |
| **livello 2** | a chiusura di una tranche | tutto |

```
S9_LIVELLO=1 bash scripts/s9-checkpoint.sh    # livello 1
bash scripts/s9-checkpoint.sh                 # livello 2
```

Il livello 1 **non è un elenco a parte**: è lo stesso script con i passi pesanti
omessi. Aggiungere un passo al livello 2 lo aggiunge al livello 1 per omissione,
che è il verso giusto dell'errore — si può dimenticare di alleggerire un passo,
non di includerlo.

Una batteria composta a mano diverge dal checkpoint, e diverge in silenzio.

#### I nove passi pesanti

L'elenco è **chiuso**: `fuzz_replay`, `fuzz_smoke`, `coverage_pulizia`,
`coverage_misura`, `coverage_export`, `coverage_report_non_vuoto`,
`check_coverage_exclusions`, `coverage_soglia_dal_report`,
`coverage_soglia_controprova`.

Un decimo nome è un errore di programmazione dello script e rossa in entrambe le
modalità: marcare pesante un gate lo farebbe sparire dal livello 1 in silenzio.

*Omesso* non è *saltato*: un passo saltato doveva girare e conta fra i falliti;
un passo omesso non doveva girare, ma resta **stampato**. Un esito che non
elenca ciò che non ha misurato è il difetto che la modalità esiste per chiudere.

#### Integrità della misura

Due passi, e sono distinti perché misurano cose diverse:

| | |
|---|---|
| `revisione_invariata` | `git rev-parse HEAD` **riletto** a fine corsa e confrontato con quello iniziale |
| `albero_invariato` | impronta sha256 dell'albero, confrontata in testa e in coda |

L'impronta combina `git diff --cached` e `git diff`, entrambi con `--binary
--no-ext-diff --no-textconv`, e per ogni file non tracciato e non ignorato il
percorso più l'hash del contenuto, delimitati. Porta un prefisso versionato:
impronte di versioni diverse **non sono confrontabili**, e ciò che conta è il
confronto inizio/fine della stessa corsa.

Un conteggio di file sporchi non basterebbe: un passo che modifichi un file già
`M` lo lascia identico.

L'impronta **fallisce** invece di restituire il vuoto se un comando git non
acquisisce. Acquisire prima e hashare dopo è la differenza fra «albero pulito» e
«git rotto», che altrimenti darebbero lo stesso valore.

Al livello 2 l'albero deve essere pulito in partenza; al livello 1 può essere
sporco, ma deve restare sporco **allo stesso modo**.

#### Il risultato sta su disco

L'esito viveva solo sullo stdout. Una corsa è già stata scartata per intero
perché il container girava con `--rm`: il verdetto era stato osservato, le
misure no, e non si combinano il verdetto di una corsa e i numeri di un'altra.

Ogni corsa scrive ora `risultato.json` — livello, esito, revisione e impronta
iniziali e finali, passi, verdi, omessi e i nomi dei passi rossi — accanto agli
artefatti, oppure dove punta `S9_CHECKPOINT_RISULTATO`. La scrittura è
**atomica**: il file viene prodotto a parte nella stessa directory e poi
rinominato, quindi chi legge vede la versione precedente o quella nuova, mai
metà della nuova.

Il file compare all'avvio con esito `in_corso`, e viene sostituito alla fine. È
la differenza fra «non è mai partita» e «è morta a metà», che nessun altro
artefatto distingue. Se il risultato non è scrivibile la corsa **fallisce**
invece di proseguire: un esito che vive solo sullo stdout è ciò che il file
esiste per evitare.

Ogni uscita terminale lo sostituisce, non solo quelle che misurano:
`albero_sporco`, `impronta_iniziale_non_calcolabile`, `non_superato`,
`livello_1_verificato`, `superato`. Un rifiuto in partenza ha una causa nota, e
lasciare `in_corso` lo farebbe leggere come una corsa morta a metà.

Il file porta anche l'**elenco dei passi** — identità, esito e log di ciascuno —
e non solo i contatori. I contatori dicono quanti; l'elenco dice quali, ed è ciò
che permette di riconciliare gli artefatti con i passi invece di crederli sulla
parola.

`exit` **non compare fuori da `concludi`**, e la regola è verificata invece che
ricordata: una sonda rimuove il corpo di quella funzione dal testo dello script
e pretende che in ciò che resta non ce ne sia nessuna. Una seconda sonda le
inietta un'uscita vietata su un file costruito apposta, perché una regola che
non può fallire non verifica niente.

### Fedelta' delle celle XLSX

La matrice di regressione e' in `crates/driver-xls/src/tests/valori.rs`;
le prove dello spool e della geometria sono in `tests.rs`. I `match` del
mapping enumerano tutte le varianti di `calamine::Data` senza wildcard:

| Variante | Esito |
|---|---|
| Int | intero; inferenza comune puo' allargare la colonna |
| Float | numero finito; non finito rifiutato |
| String | testo |
| Bool | booleano |
| DateTime | Date32, Timestamp(Microsecond, None), Duration(Microsecond); epoca dal workbook, conversione esatta o rifiuto |
| DateTimeIso | testo ISO |
| DurationIso | testo ISO |
| Error | rifiuto, mai null |
| Empty | null |

I tipi Arrow effettivamente scritti da `write_cell` sono enumerati nelle
sonde, con confronto dei valori riletti da calamine e dell'XML numerico:

| Tipi | Rappresentazione |
|---|---|
| Int8, Int16, Int32, Int64; UInt8, UInt16, UInt32, UInt64 | numero, solo [-2^53, 2^53] |
| Float32, Float64 | numero finito; ampliamento Float32 esatto |
| Boolean | booleano |
| Utf8 | testo |
| Date32, Date64 | testo data ISO |
| Time32(second, millisecond), Time64(microsecond, nanosecond) | testo orario |
| Timestamp(second, millisecond, microsecond, nanosecond) | testo istante, con convenzione UTC del renderer comune quando c'e' un fuso |
| null di un tipo ammesso | cella assente |
| Binary geometrico | WKT oppure due numeri XY; prove geometriche separate in `tests.rs` |

Gli altri tipi non hanno una resa attributo nel convertitore comune: fra
essi Decimal128/256, Duration, LargeUtf8 e Binary non geometrico hanno
controprove di rifiuto. Non attraversano f64. Una capability di classe non
rende rappresentabile ogni tipo concreto: il convertitore resta fallibile.
Le fixture temporali ed errore sono costruite dal writer di test fissato in
`Cargo.lock` e da parti OOXML dichiarate nel sorgente; calamine deve prima
produrre la variante attesa, poi IO legge i valori Arrow con confronto esatto.
Le prove coprono seriali 0/1/59/60/61, data pura, data con ora (anche a
mezzanotte), ora con millisecondi, durata, entrambi i calendari, colonne
miste, #DIV/0!, #N/A e vuoto. Gli errori non diventano null.

`date_native.rs` legge gli stili del foglio scelto tramite relazioni OOXML:
calamine conserva l'epoca e distingue la durata ma non la data pura dall'ora.
Lo spool conserva gli interi temporali; lo schema li ricostruisce come array
Arrow temporali, preservando i bitmap null. Si decodifica esattamente il
binary64 e si moltiplica la mantissa per 86_400_000 in u128: il rapporto
razionale viene arrotondato al millisecondo piu' vicino, round-half-even.
Il candidato e' accettato solo se il rapporto ms/86_400_000, riconvertito
in binary64 con aritmetica intera e round-half-even, riproduce gli stessi
bit del seriale. Nessun prodotto floating point decide l'esattezza.
Un seriale a un ULP da un istante valido viene quindi rifiutato se non e'
la rappresentazione canonica di un altro millisecondo. La regola vale anche
per le durate. Date32 richiede formato solo data e ms multiplo di 86_400_000.
Sono esclusi i seriali negativi e quelli oltre il 9999-12-31; per le durate
il dominio e' [0, 2958466) giorni, indipendente dall'epoca. Nel 1900 [0,1)
e [60,61) sono rifiutati; 1-59 usano l'origine 1899-12-31, da 61 in poi
si sottrae il giorno fittizio. Il calendario 1904 parte da 1904-01-01.
Nessun fuso viene inventato.

La risoluzione Excel accettata e' il millisecondo; Timestamp e Duration Arrow
restano in microsecondi (ms * 1000, sempre interi nel dominio). Orari come
13:17:42, 23:59:59.999 e 00:00:00.001 sono ammessi; informazione sub-ms
non canonica e' rifiutata. Le prove includono fixture OOXML nei due calendari
e 80.000 casi deterministici, estremi inclusi, con divisione IEEE indipendente
come oracolo e rifiuto dei seriali adiacenti a un ULP.
Non si applica quindi alcuna perdita pianificata. Colonne con date e altri
tipi o tipi temporali diversi sono rifiutate; il vuoto rimane null.

### Provenienza delle regressioni Excel

`crates/driver-xls/tests/fixtures/excel-workbook-1904.xml` riproduce la struttura ridotta di `xl/workbook.xml`
di un file Excel per Mac reale pubblicata in
[calamine #706](https://github.com/tafia/calamine/issues/706).
Provenienza puntuale e adattamenti sono in `crates/driver-xls/tests/fixtures/source.json`: dichiarazioni
namespace rese esplicite e foglio S rinominato Sheet1. Il blocco extLst,
il suo URI e x15:workbookPr sono copiati dalla riproduzione pubblicata.
Non si attribuisce il contenitore di test completo a Excel: viene creato
con rust_xlsxwriter 0.100.0, poi il workbook XML viene sostituito con questa
fixture. I test confrontano i valori Arrow e i quattro booleani XML.

Il tentativo locale di creare un nuovo workbook con Excel COM il 2026-11-02
e' fallito con 80070520 (sessione di accesso non disponibile).
Le formule TIME con millisecondi nei test sono OOXML con cache esplicita:
non attestano un ricalcolo locale con Excel. Il test sui float estremi
controlla la notazione esponenziale e il round-trip esatto con calamine;
l'apertura in Excel richiede ancora una sessione COM utilizzabile.

### Fuzzing

| | |
|---|---|
| **replay** | rigioca semi, corpus e artefatti noti su tutti i target. Deterministico: trova sempre ciò che c'è |
| **smoke** | cerca input nuovi per un tempo limitato. Ritrova il noto solo per fortuna, ed è la ragione per cui il replay viene **prima** |
| **quarantena** | target esclusi dallo smoke ma **compilati comunque**. Deve essere vuota |

I target sono quindici. La corrispondenza con i driver **non è uno a uno**,
e la differenza conta:

| Driver | Target |
|---|---|
| csv, geojson, kml, dxf, xls, ipc, geoparquet, gpkg | reader dedicato |
| gpkg | anche `gpkg_geometry` |
| ipc | anche `ipc_to_gpkg`, che esercita la conversione |
| model | `from_wkb`, `wkt_parse` |
| shp | `shp_wkb` (conversione WKB ↔ forme ESRI) e `shp_reader` (il formato) |
| filegdb | `filegdb_reader`, con il confine misurato descritto sotto |

#### FileGDB, e un confine che va detto

`filegdb_reader` attraversa il percorso vero: entry point con `gdal-backend`,
catalogo, schema, righe. Un FileGDB però non è un file ma una **directory** di
tabelle che si citano per GUID, e il formato è proprietario: costruirne uno da
un blob significherebbe riscrivere `OpenFileGDB`. Il target parte quindi da una
fixture **vera** — prodotta da `ogr2ogr` da un GeoJSON versionato — e ne
sostituisce una parte per volta.

Il limite è misurato, non dichiarato: `libgdal.so` è di sistema e **non
strumentata**, un solo modulo porta contatori di copertura e zero file sorgente
C/C++ compaiono nei dati di copertura.

| | |
|---|---|
| AddressSanitizer **copre** | il nostro codice per intero, e l'intercettazione dell'allocatore al confine: un accesso di GDAL nella redzone di un'allocazione ASan viene visto |
| **non copre** | gli accessi interni a GDAL — stack, globali, o dentro l'allocazione |
| il fuzzer **non è guidato** | dentro GDAL: nessun contatore, nessun feedback |

Una campagna verde dice che il percorso Rust regge input ostili e che GDAL non è
stato portato a un crash **osservabile**. Non dice che GDAL sia stato esplorato.

Lo stesso confine vale per `gpkg_reader` e il `SQLite` incluso in
`libsqlite3-sys`: il C è compilato dal crate `cc` senza i flag del sanitizer,
quindi la tabella sopra si legge con `SQLite` al posto di GDAL. Il 2026-10-23
lo smoke del livello 2 sulla candidate 5.0.1 ha visto un SEGV dentro
`sqlite3VdbeExec` e nessun referto d'accesso: un errore di memoria interno al
motore resta invisibile fino al crash, e l'input che lo provoca può non essere
quello che libFuzzer conserva (non si è riprodotto né da solo né col seme). Il
lettore apre perciò ogni `GeoPackage` con le difese che `SQLite` raccomanda per
i database ostili (`apri_in_lettura` in `driver-gpkg`), che sono mitigazioni e
non una prova di sicurezza della memoria del motore. Condizione di rientro:
strumentare anche il C incluso (ASan e copertura) e far girare `gpkg_reader`
con il feedback dentro `SQLite`.

`shp_reader` è arrivato dopo, e la ragione dice qualcosa sul metodo. Uno
Shapefile non è un file: il driver riceve il `.shp` e risale ai fratelli
cambiando estensione. Un target che consegni al fuzzer un solo blob non apre
niente, e per anni `shp_wkb` è stato contato come «copertura di shp» pur non
leggendo un header, una tabella `.dbf` o un `.prj`.

Il target divide perciò l'input in quattro parti — `.shp`, `.shx`, `.dbf`, il
resto come `.prj` — e le materializza in una directory temporanea **nuova a ogni
invocazione**: se fosse riusata, il `.prj` di una mutazione sopravvivrebbe alla
successiva e il fuzzer misurerebbe la propria directory. Le lunghezze dichiarate
si **saturano** invece di far scartare l'input, così le mutazioni
sull'intestazione restano casi di prova; nessuna allocazione deriva da un valore
dichiarato e nessun percorso dal payload.

Alle prime campagne il target ha aperto una **famiglia** di difetti, non un
difetto: ogni valore che i due decoder leggono dal file viene usato come se il
file l'avessero scritto loro. Offset e larghezze diventano indici di fetta,
conteggi diventano capacità di vettore, differenze fra voci d'indice diventano
numeri di punti da leggere. L'elenco per esteso è in
[RELEASE.md](RELEASE.md); qui conta la forma, che è la stessa già nota per
`arrow-ipc` e `parquet`.

Il driver faceva già alcuni controlli, ma **dopo** aver costruito il reader: il
panico arrivava prima. Le due prevalidazioni sono ora funzioni a sé, sorvegliate
dallo stesso gate degli altri decoder, che pretende la verifica **prima** della
costruzione e in nessun'altra crate.

I semi non sono blob committati: `scripts/genera_semi_shp.py` li **deriva** dalla
specifica del formato — deliberatamente non dal writer del driver, che li
renderebbe validi per costruzione anche il giorno in cui sbagliasse — e
`--verifica` li ricontrolla byte a byte in CI. Che raggiungano il parsing non è
dedotto dal fatto che il replay non crasha: le sonde di `driver-shp` chiamano lo
**stesso** entry point del target sui semi versionati e verificano il numero di
righe drenate e il messaggio esatto dei rifiuti.

### Copertura

Misurata con `cargo llvm-cov --all-features`, soglia 80%. Le feature contano:
`driver-filegdb` tiene l'intero percorso GDAL dietro `gdal-backend`, e senza
quella feature quel codice non era «scoperto» ma **invisibile** — fuori dal
denominatore, quindi incapace di abbassare la soglia. Il job di copertura
installa percio' GDAL, e `scripts/check_coverage_exclusions.py` verifica che
**ogni** misuratore porti `--all-features` — la verifica era globale, e con tre
misuratori bastavano gli altri due a tenerla verde — e che **ogni** ancora
compaia nel report. Un'ancora e' la prima funzione dentro un blocco `cfg` che
nomina positivamente una feature, derivata dal sorgente invece che scritta a
mano; i blocchi che non cominciano con una funzione, e quelli dentro un modulo
`cfg(test)`, restano fuori e il gate li **dichiara** invece di far finta di
guardarli.

Il checkpoint riporta **due proiezioni** dello stesso profdata — i record `DA:` del report LCOV e la colonna
«Lines» di `llvm-cov` — che contano insiemi diversi di righe strumentate e non
sono intercambiabili. Entrambe sono richieste.

La catena è **concatenata**: pulizia, misura, export, report non vuoto,
esclusioni, soglia dal report, controprova. Ogni passo dipende dal **precedente**,
non dal primo: un export fallito non deve lasciar girare la soglia su un file
vecchio.

Il checkpoint riporta anche la **copertura delle sole righe cambiate** rispetto
a una baseline. Non è una soglia e non ne ha una: distingue la crescita
meccanica del denominatore da un ramo semantico non esercitato.

### ASSURANCE-N1 — copertura dei rami negativi

Registro dei rami d'errore mai eseguiti, in
`assurance/registries/assurance-n1-copertura-negativa.json`. Tre stati, e la
distinzione è il punto:

| | |
|---|---|
| **aperto** | il ramo non è coperto e nessuno ha dimostrato che non possa esserlo |
| **coperto** | un test **eseguito** lo attraversa e ne verifica il contratto |
| **irraggiungibile** | il ramo non è raggiungibile dall'API pubblica perché una guardia a monte rifiuta prima. Deve dichiarare le **righe** che restano scoperte e la **guardia**, e un test prova la precedenza |

Un ramo irraggiungibile **non è un ramo coperto**, e presentarlo come tale
sarebbe la compensazione che il registro esiste per escludere.

La precedenza delle guardie è un invariante **interno** di ASSURANCE-N1: serve a
mantenere vera l'irraggiungibilità. Non è una promessa di compatibilità
pubblica, e se cambiasse il test rossa per dire che il gruppo va riaperto.

#### Una prova è un test eseguito

Un simbolo che esiste può essere un helper senza `#[test]`, un test `#[ignore]`,
un test sotto un `cfg` inattivo o un omonimo. Nessuno dei quattro copre un ramo.

`scripts/check_assurance_n1_prove.py` **esegue** il harness per ogni coppia
`(crate, configurazione)` distinta — deduplicata — e pretende che ogni identità
dichiarata compaia una volta sola e con esito `ok`. La configurazione fa parte
dell'identità: `--all-features` abilita `gdal-backend`, e il ramo stub di
`driver-filegdb` esiste solo senza.

Due modalità, e il verde dell'una non è il verde dell'altra: `--integrita` dice
che il registro è coerente, `--release` è rossa finché il debito non è a zero.

### Il vecchio gate di readiness della patch 1.0.1

È stato **ritirato** perché non governa il percorso di release corrente; gli
invarianti ancora applicabili sono nel registro del contratto corrente.

---

## Misure di prestazione

`plenora-bench` misura throughput, picco RSS, allocazioni e codifica/decodifica
WKB per driver, e registra la misura corrente sotto `target/`.

**Non è un gate di rilascio**, ed è escluso dai gate di CI insieme a
`plenora-fuzz`: è attrezzaggio, non componente distribuibile. Una regressione
prestazionale non blocca oggi nulla automaticamente — va confrontata a mano
su misure esplicitamente identificate.

Il benchmark Windows/FileGDB misura il binario corrente, senza tag o binari
precedenti. Righe e checksum sono verificati contro la fixture sintetica;
la velocita non ha una soglia di release.

## Distribuzione

Il contratto è stato deciso **prima** del packaging, perché tre workflow
scritti su assunzioni non provate sarebbero tre volte lo stesso errore. Gli
artefatti ora esistono: quattro per corsa, due piattaforme per due profili.

La matrice sta in `assurance/registries/distribuzione-matrice.json`: sistemi,
architetture, nomi degli archivi, layout installato, i due profili e il
contratto del runtime nativo. Qui c'è il perché.

### Due profili, non uno con un interruttore

`base` porta il binario, il manifesto, l'SBOM e le licenze. Ciò che **non**
porta è un runtime nativo: senza `gdal-backend` il workspace è Rust puro, e
`driver-filegdb` degrada a uno stub che rifiuta la capability invece di
fingerla.

`filegdb` aggiunge il runtime GDAL fissato e i suoi dati. Il profilo sta nel
nome dell'archivio perché due archivi della stessa versione e piattaforma
differiscono per una capability, non per un dettaglio di build: chi scarica
deve poterlo leggere invece di scoprirlo eseguendo `catalog`.

### Il runtime è fissato

GDAL **3.9.3** su entrambe le piattaforme distribuite, da conda-forge. Non è una
preferenza: oggi la CI misura FileGDB in scrittura *assente* su Ubuntu 22.04 e
*presente* su 24.04. È la distribuzione a decidere che cosa il prodotto sa
fare, e un artefatto che eredita quella decisione non ha un'identità stabile.

Perché 3.9 e non l'ultima: `gdal-sys 0.12.0` spedisce binding pre-costruiti
soltanto fino a 3.9, e su 3.10 la build si ferma da sola. Le due uscite da quel
vicolo sono peggiori. La feature `bindgen` genera i binding a build time, e
`bindgen` non è una libreria in più: è un **generatore di codice** che va
fissato e qualificato insieme a ciò che gli serve — `libclang`, gli header di
GDAL, e la versione di clang che li interpreta. Sono tre nuovi input di
costruzione, ciascuno capace di cambiare i binding senza che nessuna riga del
repository cambi. I binding pre-generati tolgono quel problema alla radice:
sono byte nel crate, già dentro il perimetro fissato. Dichiarare a `gdal-sys` una
versione diversa da quella spedita compila l'ABI di una serie contro la
libreria di un'altra — ed è ciò che il progetto faceva su Windows, dove il lock
dichiarava una libreria 3.10.3 con binding 3.6.0 e l'installatore forzava la
versione per farla compilare. Nessun gate lo vedeva, perché la forzatura
mascherava proprio la condizione che avrebbe fermato la build.

Una catena sola per entrambe. Windows veniva da OSGeo4W, con un formato di
lock proprio; ora prende da conda-forge come Linux. Origini diverse per la
stessa versione non danno la stessa identità, e la differenza si sarebbe vista
solo a valle.

Una versione uguale resta la **precondizione** perché la capability sia uguale,
non la prova: la stessa versione compilata con opzioni diverse dà driver
diversi, e build per piattaforme diverse restano build diverse. A dimostrarlo è
lo smoke, che su ogni piattaforma **crea** un FileGDB vero con l'artefatto
installato, lo **rilegge**, e verifica schema, numero di righe e geometria.
`catalog` dichiara ciò che il driver crede di poter fare; fra la dichiarazione
e il fatto c'è la GDAL spedita.

#### La GDAL della distribuzione nelle prove

Il pin sopra vale per ciò che si **spedisce**. Le prove usano un'altra GDAL, e
quella non è fissata: i job `qualifica` e `gdal` della CI e `fuzz`, `gdal-linux-matrix`,
`coverage` del workflow settimanale, la «Release checkout qualification» e
l'immagine `Dockerfile.dev` installano `libgdal-dev` (e `gdal-bin`) con
`apt-get` senza versione, cioè quella che la distribuzione del runner o Debian 12
porta il giorno della corsa. Le immagini di base sono fissate per digest; i
pacchetti apt installati sopra no.

È una deviazione da «versioni pinnate esatte», ed è dichiarata così:

- **regola**: ogni dipendenza ha una versione esatta;
- **ambito**: la GDAL contro cui compilano e girano test, fuzz, copertura e la
  sonda ASan della qualifica — non gli artefatti, che usano
  `scripts/linux-gdal-lock.json` (Linux) e `scripts/windows-gdal-lock.json`;
- **hazard**: un aggiornamento della distribuzione cambia la GDAL sotto prova
  senza che il repository cambi, e un verde su una versione non prova l'altra.
  `gdal-linux-matrix` lo rende visibile in un verso — misura FileGDB su 22.04 e
  24.04, che portano GDAL diverse — ma non lo impedisce;
- **condizione di rientro**: le prove materializzano la GDAL dal lock con
  `scripts/install-linux-gdal.py`, come fa già la distribuzione, oppure apt
  installa una versione fissata da uno snapshot dell'archivio.

### Che cosa si promette sulla risoluzione delle dipendenze

> L'artefatto **integro, così come consegnato**, risolve GDAL e ogni
> dipendenza che non appartenga all'allowlist ABI di sistema dentro il proprio
> albero. Il gate verifica ogni risoluzione. Un'installazione modificata dopo
> la consegna non conserva la qualifica.

La prima stesura prometteva che il binario carichi *solo* le librerie spedite
e altrimenti fallisca. Non è garantito dall'RPATH: `$ORIGIN/../lib` viene
cercato per primo, ma il caricatore può comunque trovare una libreria con lo
stesso SONAME nei percorsi di sistema se quella spedita sparisce, e anche su
Windows la ricerca prosegue oltre la directory del binario. Era una promessa
tecnicamente falsa, e in un contratto è peggio di una promessa assente.

Il fail-closed anche dopo la rimozione di una libreria si otterrebbe con
SONAME privati o con un launcher che verifica prima di eseguire. È un
progetto a sé, e va soppesato contro la LGPL: le sue librerie devono restare
sostituibili, e un artefatto che rifiutasse una sostituzione legittima
violerebbe la licenza che sta rispettando.

I meccanismi restano quelli: `$ORIGIN/../lib` su Linux,
DLL accanto al binario su Windows, che è dove il caricatore guarda.
`GDAL_DATA` e `PROJ_DATA` si risolvono dal percorso del binario e non
dall'ambiente — un artefatto che dipendesse da variabili impostate a mano
funzionerebbe sulla macchina di chi lo ha costruito e altrove no.
`GDAL_DRIVER_PATH` è fissata ai plugin spediti, vuota se non se ne spedisce
alcuno.

### Lo strumento dell'inventario Arrow

`scripts/arrow-api` è un piccolo crate di sviluppo, fuori dal workspace e mai
distribuito, che con `syn` enumera gli item pubblici dell'API Rust per la prova
degli ingressi Arrow (`scripts/check_arrow_external.py`). Non aggiunge crate
alla catena di fornitura: `syn =2.0.119` e `quote =1.0.47` sono già nel grafo
del workspace come dipendenze delle proc-macro, e il crate le fissa alle stesse
versioni esatte, con un lock proprio. La motivazione è la prova per
costruzione: un'analisi testuale delle firme non risolve alias, tipi associati
e vincoli generici, il parser di Rust sì.

### Le baseline non sono alias

`windows-2022`, non `windows-latest`: un alias
migra fra versioni del sistema, e con lui migrerebbe la base di costruzione
senza che nessuno lo decida. Un artefatto la cui baseline cambia da sola non
ha una provenienza.

Su Linux la base è `ubuntu:22.04`, e la soglia dichiarata è **glibc 2.35** —
non quella dell'immagine di sviluppo, che è Debian 12. Dedurre la soglia
dall'ambiente di lavoro escluderebbe Ubuntu 22.04 per un accidente invece che
per una proprietà del prodotto: il limite che la CI misura su 22.04 riguarda
la GDAL *di sistema*, e il profilo distribuito porta la propria. La
compatibilità si dimostra costruendo sulla base fissata, eseguendo lo smoke
dell'artefatto installato su Ubuntu 22.04, e controllando le versioni
`GLIBC_*` richieste dal binario e da ogni libreria spedita. Se la chiusura del
lock pretenderà davvero una glibc successiva, a dirlo sarà quel controllo.

macOS non è supportata: nessuna compilazione, prova CI o distribuzione.
Le piattaforme supportate sono Linux e Windows; le altre producono un
errore di compilazione esplicito in `plenora-io-core`.

Su Windows lo smoke gira su Windows Server 2022 e dimostra quello. Windows 10
22H2 e Windows 11 sono dichiarati sulla compatibilità dell'ABI Win32 e
sull'assenza di API riservate al server: è un'affermazione di compatibilità,
non una prova eseguita, e va letta come tale finché non esiste un runner
client.

### Che cosa l'artefatto porta con sé

Le licenze di ogni componente spedito, generate dal lock e non scritte a
mano; un `MANIFEST.json` con versione, revisione, profilo, piattaforma e
l'elenco dei file con SHA-256; un SBOM SPDX che prende le dipendenze Rust da
`Cargo.lock` e quelle native dal lock del runtime.

### Che cosa non è ancora vero

Nessun artefatto è stato prodotto e nessuno smoke è stato eseguito. Il gate
che verificherà tutto questo non esiste, e la ragione è la stessa scritta
nell'invariante `distribuzione.artefatti-qualificati`: finché non c'è un
artefatto, un gate che lo verifichi ritornerebbe verde su niente. Il registro
elenca che cosa dovrà rifiutare, così quando nascerà non se lo inventerà.

Durante lo sviluppo si producono soltanto artefatti di **prova**, e si vede
dal manifesto: `canale: "prova"`, provenance `non_release: true`. Nessuno
entra in un'evidenza qualificata.

## Registri macchina

Regola di famiglia (decisione del titolare, passo 9): niente registri o inventari derivati dal codice e confrontati con il codice. I controlli leggono direttamente i sorgenti; le motivazioni dei fallback stanno accanto al ripiego. Restano i contratti adottati e i pin (compreso scripts/gdal-fork-lock.json), le eccezioni motivate alle dipendenze, i digest delle fixture indipendenti, i rinvii fuzz/ASan con ragione e impronta e i risultati delle campagne. Il tetto resta 67.000 righe: scripts/code_size.py misura il codice a ogni esecuzione, senza registrare la misura corrente.

I file strutturati conservati esprimono politiche, pin o evidenze:

| Percorso | Contenuto | Gate |
|---|---|---|
| `assurance/current-state.json` | riepilogo storico delle campagne | documento, non autorizza release |
| `assurance/registries/dependency-exceptions.json` | advisory accettati, con condizione di chiusura | `audit_ignores.py`, CI |
| `assurance/registries/vendor-{dxf,gdal}-fork.json` | provenienza dei fork | `check_{dxf,gdal}_fork.py` |
| `assurance/registries/assurance-n1-copertura-negativa.json` | rami negativi | `check_assurance_n1*.py` |
| `assurance/registries/sonde-deterministiche.json` | i rami che dipendevano dallo scheduling, e la sonda che li esercita | `check_assurance_n1_prove.py` |
| `assurance/campagne-copertura.json` | il verbale della dimostrazione di riproducibilità della copertura | nessuno: è un fatto passato, non una fonte |
| `assurance/registries/distribuzione-matrice.json` | piattaforme, profili, layout e contratto del runtime GDAL | nessuno ancora: il gate nasce con il primo artefatto |
| `release/cli-protocol-v2.json` | le sei buste della CLI | `check_protocollo_v2.py`, CI |
| `release/system-rc-gate.json` | qualifica cross-component | esterno |
| `assurance/evidence/checkpoint-<sha>.json` | campagne già eseguite | documenti storici |

Il contratto di rilascio monolitico è ritirato nella 11.0.0. La release
richiama CI e notturno sul tag; distribuzione e abi3 completano il gate.
I rinvii fuzz/ASan conservano ragioni e impronte come documenti; i registri
delle campagne conservano i risultati storici. Non impongono una rimisura
di profondità o del confine GDAL sul runner del tag. Il fuzz settimanale
copre il perimetro con ritardo massimo di sette giorni; il rilascio lo
riesegue tramite workflow_call. Procedura in [RELEASE](RELEASE.md).

I passi sono definiti dal codice eseguibile del checkpoint. Le ricevute delle
corse sono verificate contro la revisione misurata, senza duplicare il piano
in un registro corrente. Le vecchie ricevute restano leggibili tramite Git.

Gli artefatti della corsa sono **riconciliati con i passi**: l'evidenza porta
l'elenco delle 57 identità con esito e log, i conteggi ne sono il riassunto
derivato, e il manifest dev'essere esattamente i 55 log dei passi più
`catalog.json`, `coverage_diff.log`, `lcov.info` e `risultato.json`. Un manifest
ridotto lascerebbe la riconciliazione a dichiarare passi di cui non resta
traccia. `coverage_diff.log` ne fa parte, quindi la diagnostica differenziale è
obbligatoria per qualificare: un'evidenza descrive una corsa completa.

L'evidenza citata da `current-state.json` è verificata **nella propria coerenza
interna** prima di essere usata come fonte: una sola revisione fra inizio e
fine, una sola impronta, conteggi dei passi che tornano fra loro e con un esito
superato, misure che non lo contraddicono, e digest degli artefatti ricalcolato
dal manifest che lo accompagna. Una copia fedele di un documento che si
contraddice non è una verifica.

---

## Misurare il soak

Su Linux, dalla radice del repository:

```bash
python3 scripts/soak_misurato.py dxf_reader --seconds 3600 --output-dir /work/.s9-checkpoint/soak-dxf-candidate
```

La directory deve essere nuova e stare su storage persistente. Contiene
`campagna.log` e `referto.json`, con comando, exit code, campioni iniziali e
finali, digest del log e del misuratore, e giudizio. Il comando usa `fuzz-smoke.sh` sul singolo
bersaglio e ne eredita toolchain, corpus e opzioni d'ambiente. Un target saltato
o un errore di preparazione non può dare una durata dimostrata.

Il tempo del wrapper comprende preparazione e build: serve anche il riepilogo
del fuzzer con almeno i secondi richiesti. Gli scarti assoluti fra MONOTONIC,
BOOTTIME e parete devono restare entro il 5% della durata richiesta, tolleranza
del misuratore storico riportata nel referto. La concordanza significa nessuna
discontinuità rilevata; uno scarto può dipendere anche da una correzione della
parete e non identifica da solo la causa. La CPU dei figli comprende la build
ed è **diagnostica senza soglia**, non una stima della durata utile del fuzzer.

`finding: true` indica un segnale riconosciuto di libFuzzer o sanitizer nel log
del target; `null` lascia un fallimento da classificare. Il solo exit nonzero
non è un finding, e l'assenza di `Done` non prova il mancato avvio. Exit zero del
misuratore richiede esito `completa`; gli altri giudizi escono 1, gli errori
d'invocazione 2. Una terminazione forzata del misuratore può lasciare solo il
log: senza referto conclusivo non c'è qualifica. La gestione del ciclo di vita
resta R2 e il legame con la candidate resta R3 del piano 4.1.0.

Le regressioni si eseguono con `python3 -m unittest scripts.test_soak_misurato`,
anche su Windows. CI e checkpoint le includono senza lanciare un soak.
`scripts/fixtures/soak/` conserva misuratore e referto originali della 4.0.0,
più l'estratto del giudizio corretto e la provenienza; i digest degli originali
sono verificati dalle prove. Il riepilogo usato nella sonda storica è ricostruito
dai numeri del referto, non è presentato come il log originale.

## Comandi canonici

### Censimento dei percorsi per colonna geometrica

La classe corretta è la lettura dei metadati della primaria attraverso un
percorso più completo di quello delle secondarie. La risoluzione del campo
sta in `crates/plenora-io-model/src/geometry.rs:503`, condivisa da
`DataContract::geometries()` (`contract.rs:324`), IPC e GeoParquet.
Il costruttore conserva le dichiarazioni discordanti per farle rifiutare;
non le cancella riscrivendo la primaria. Il nuovo sito di errore
`geometry/crs_metadata.rs::incoerente` usa il quartetto
`Crs/Validate/Crs/Never`: questa è la ragione dell'aggiornamento dello snapshot.
La misura delle righe è aggiornata senza alzare il tetto.

| Formato / superficie | Lettura | Scrittura |
|---|---|---|
| GeoParquet | `driver-geoparquet/src/lib.rs:1129`, `multigeometria.rs:12`: confronto delle dichiarazioni prima del retag, per primaria e secondarie; stesso lettore CRS anche nel Parquet senza `geo`. | `lib.rs:1272`, `multigeometria.rs:86`: tutte le colonne da `geometries()`, stesso `crs_da_scrivere`; un identificatore senza PROJJSON non diventa `null`. L'omissione CRS84 è coerente anche nello schema incorporato. |
| IPC | `driver-ipc`: tutte le geometrie; `primary::PrimaryState` risolve lo stato ricevuto. | `primary::emit` prima dello staging e dopo la proiezione comune; file e stream condividono i controlli. |
| GeoPackage | `driver-gpkg/src/lib.rs:1423`: più righe geometriche per la stessa tabella sono rifiutate, non diventano layer separati con BLOB opachi. | `lib.rs:406`: rifiuto comune multigeometria. |
| FileGDB | `driver-filegdb/src/lib.rs:1516`: conta i campi, dichiara il conteggio e rifiuta il reader multigeometria (`rifiuta_piu_geometrie`, riga 125); nessun passaggio silenzioso al primo campo. | `lib.rs:508`: rifiuto comune; backend nativo subordinato a GDAL. |
| CSV | `driver-csv/src/lib.rs:215`: un solo mapping WKT oppure XY, dichiarazioni simultanee rifiutate; CRS da opzione, nessun CRS secondario nel formato. | `lib.rs:393`: rifiuto comune. |
| XLSX | `driver-xls/src/lib.rs:1159`: stessa esclusione fra mapping WKT e XY; CRS da opzione. | `lib.rs:376`: rifiuto comune. |
| Shapefile | `driver-shp/src/lib.rs:647`: una shape per record e CRS del `.prj`. | `lib.rs:726`: rifiuto comune. |
| GeoJSON | `driver-geojson/src/lib.rs:151`: un membro geometry per feature, CRS del formato. | `lib.rs:202`: rifiuto comune. |
| KML | `driver-kml/src/lib.rs:348`: geometria del placemark, CRS del formato. | `lib.rs:420`: rifiuto comune. |
| DXF | `driver-dxf/src/lib.rs:526`: geometrie delle entità, contratto per layer; nessuna seconda colonna geometrica. | `lib.rs:607`: rifiuto comune. |
| SDK Python | `_models.py:651` conserva la vista JSON: `Layer.geometry` è solo la primaria, `fields[].geometry` marca ogni geometria (`plenora-io-tools/src/lib.rs:467`). Limite di introspezione dichiarato in PRODUCT, non una vista dei CRS di tutte le colonne. | `_client.py:548`, `_arrow.py:107`: inoltra lo schema Arrow senza scegliere una geometria; il driver IPC conserva la multigeometria e la chiave di schema PRIM. `convert` usa gli stessi driver Rust. |

I percorsi dei crate nella tabella sono relativi a `crates/`; quelli Python a
`sdk/python/src/plenora_io/`. Il rifiuto comune dei writer è in
`plenora-io-core/src/capabilities.rs:326`. In lettura,
`driver/reader_adapters.rs:79` verifica ogni geometria e conserva i rifiuti CRS
per layer, senza chiudere i layer sani di un dataset multilayer.
Le prove `multigeometria.rs` usano coordinate asimmetriche e CRS84/UTM 32N,
confrontando buffer, null e CRS nel round-trip; il caso legacy EPSG:3857
senza definizione verifica il rifiuto senza pubblicazione. Le prove del
modello scambiano primaria e secondaria e verificano conflitti fra forme.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-features
cargo test --workspace
cargo test --workspace --all-features --doc
```

La matrice `filegdb_enumeration` di `plenora-io-tools` con `gdal-backend`
richiede il runtime GDAL e Python con `pyarrow` (in CI, versione 25.0.1).
`PLENORA_ENUM_PYTHON` seleziona l'interprete del venv; in sua assenza si usa
`python3` su Linux e `python` su Windows. Su Linux occorre un utente **non
root**, affinché `chmod 000` neghi realmente la lettura; su Windows la prova
usa un lock esclusivo. PyArrow mancante o esecuzione come root fanno fallire
la matrice con `ambiente non adatto: …`, senza saltare le prove.
La CI prepara l'interprete da `.python-version` e il venv tramite
`.github/actions/setup-enumeration-python`.

Le due configurazioni sono entrambe necessarie: `--all-features` abilita
`gdal-backend`, e il ramo stub di `driver-filegdb` **non viene compilato** con
quella feature attiva.

Il fuzzing gira in container, con la toolchain nightly e gli strumenti LLVM
richiesti da `cargo fuzz coverage`:

```bash
cargo +nightly fuzz build
bash scripts/fuzz-replay.sh [target]
bash scripts/fuzz-smoke.sh [target]
```

## Flusso di lavoro

```
tranche ──> livello 1 ──> commit ──> livello 2 ──> evidenza in un commit separato
```

**Una tranche per commit.** Non si comincia la successiva nello stesso commit:
il valore dello staging è che ogni passo sia verde da solo, e due cambi
insieme non si possono più separare quando uno rossa.

**L'evidenza sta in un commit distinto da quello misurato**, e dichiara di non
ereditare la misura: i numeri valgono per lo SHA misurato e per nessun altro
albero.

**Le sonde distruttive girano su copie isolate.** Una sonda che muta l'albero
per verificare un gate deve lavorare su una copia, con il workspace montato in
sola lettura: un test che rompe l'albero che sta misurando non è un test. Il
ripristino non usa `git checkout`, che cancellerebbe modifiche non committate.

### GeoPackage: conservazione dello schema SQL

La lettura dello schema vive in `driver-gpkg/src/schema.rs`: separa il
vocabolario dei tipi SQL conservabili dalla validazione dei metadati ricevuti
in scrittura. Il sito `build_schema` del registro dei quartetti si sposta da
`lib.rs` a `schema.rs`, mantenendo `Crs/Validate/Crs/Never`: cambia il percorso,
non la classificazione dell'errore. La matrice in
`driver-gpkg/src/tests/storage_schema.rs` prova le cinque classi di storage
contro ogni dichiarazione del vocabolario e i rappresentanti delle famiglie
normalizzate, sia sul convertitore sia su file SQLite reali. Il report di
schema usa solo ragioni chiuse e indice del layer; nessun testo SQL o valore
di riga entra nei messaggi. La ricerca nel catalogo usa NOCASE, come la
risoluzione degli identificatori SQLite.

### Limite GPKG: sorgente stabile e nomi Win32

- **Regola**: leggere solo un file consolidato e stabile; controllare i companion
  prima dell'apertura e dopo il drenaggio del layer, sullo stesso nome aperto.
- **Ambito**: tutte le letture GPKG con `immutable=1`; su Windows solo nomi
  non estesi invariati da Win32 e canonicalizzati allo stesso file. Nomi
  riservati, punti/spazi finali e percorsi di almeno 260 unita UTF-16 rifiutati.
- **Hazard**: non esiste un lock sull'insieme principale/companion. Un companion
  creato e rimosso fra i controlli puo essere ignorato; scrittori concorrenti,
  sostituzioni del file o degli alias possono produrre dati incoerenti. Il
  controllo finale rileva soltanto i companion ancora presenti. Il limite
  MAX_PATH rifiuta anche file legittimi su sistemi abilitati ai percorsi lunghi.
- **Condizione di rientro**: protocollo di esclusione verificato sull'intero
  insieme o snapshot coerente del produttore; per i percorsi lunghi, supporto
  SQLite verificato con identita del nome e dei companion su tutte le piattaforme.


### Limite Arrow C deliberato (10 novembre 2026)

Il [registro dei limiti Arrow C](../assurance/registries/limiti-arrow-c.json)
conserva regola, ambito, hazard e condizione di rientro della decisione
?Accetta con limite?. Gli originali PyArrow vengono validati prima del C;
le capsule terze sono accettate con full validation dopo import, senza
pretendere di ricostruire capacita' fisiche non esposte dal protocollo.
Il binding e il runtime IO importano IPC e applicano il confine del driver.

### Helper Rust su Arrow gia validato

`AdaptiveBatchSizer::observe` e `incremental_batch_memory_size` restano
helper non fallibili con precondizione di validazione, registrata in
`assurance/registries/limiti-arrow-c.json`. Gli helper fallibili
`driver-common::json_from_array` e `cell_string` validano invece l'intero
array e controllano l'indice. Nei cicli i writer costruiscono una sola
`ValidatedArray` per colonna e riusano lo snapshot per tutte le celle.

`scripts/check_arrow_external.py` verifica direttamente il routing verso le
guardie Arrow, la validazione completa e il limite del prefisso IPC.
L'estrattore syn verifica il divieto di alias e bound Arrow pubblici senza
confrontarlo con un inventario salvato. Le prove Rust e SDK installate
esercitano i confini effettivi; nessuna classificazione versionata sostituisce
la validazione dei dati.

### Riconciliazione Arrow del piano Rust (correzione 2)

`primary::reconcile_schema_contract` e' il punto unico usato da
`DataContract::geometries` e da `primary::validate_contract`. Writer, proiezioni
e adattamento EWKB passano da questi ingressi prima di normalizzare lo schema.
Il vocabolario precede il confronto, anche con `geometry: Some`; i metadati
canonici del campo ricevuto vengono letti indipendentemente dal piano.
Il costruttore infallibile conserva ogni schema ricevuto e i suoi difetti;
`from_schema` offre la costruzione fallibile. Anche per Arrow esterno senza vocabolario Plenora, le proprieta non dichiarate
non si ricavano dal piano: le dimensioni restano sconosciute. I reader di formati nativi
serializzano esplicitamente il loro contratto prima di passare al bordo comune.

`geometrie_multiple.rs` enumera i chiamanti con syn e confronta la cardinalita
con una tabella attesa indipendente. Le prove funzionali includono IPC emesso
file/stream, GeoParquet prodotto da PyArrow senza chiave primaria incorporata,
proiezione con oracolo di valori/null, spill su batch non vuoti, runtime con
artefatto e SDK Table/reader/C stream/C array. Non costituiscono una misura
fuzz/ASan o la qualifica della distribuzione 8.0.0.

### Conversioni temporali da file esterni

I moduli `vendor/dxf/src/temporal.rs`, `vendor/parquet/src/temporal.rs` e
`vendor/gdal/src/temporal.rs` centralizzano le conversioni temporali dei fork.
DXF accetta giorni giuliani civili negli anni 0001–9999: zero non indica
un'epoca sostitutiva ed e' rifiutato. Le date si arrotondano al secondo piu'
vicino; le durate TDINDWG/TDUSRTIMER sono giorni, convertiti in secondi
binary64 e poi arrotondati al nanosecondo. Le ore locali ambigue o inesistenti
sono rifiutate. SUNSTUDY richiede secondi nel giorno fra 0 e 86399.
Un input non rappresentabile produce `InvalidTemporalValue` o il `ParseError`
del decoder/iteratore, mai clamp a 1900.
La fonte delle unita' e' la [specifica Autodesk](https://help.autodesk.com/cloudhelp/2023/ENU/AutoCAD-DXF/files/GUID-6942BAF3-095F-4217-9F61-6931975D3A64.htm).

GeoParquet rifiuta l'intero file se una foglia dello schema fisico e' INT96,
prima della conversione Arrow e prima di projection/pruning: anche una colonna
non richiesta e statistiche min/max estreme ricevono il medesimo rifiuto.
Le API raw INT96 del fork conservano il contratto upstream e non sono usate
da IO dopo questa barriera. I riferimenti `arrow_reader/mod.rs:2587–2619`
della raccolta iniziale erano test di array, non conversioni delle statistiche.
I formatter record Parquet mantengono il dominio chrono per DATE/timestamp;
fuori dominio emettono la diagnostica `<invalid temporal value>` in Display
e come stringa JSON. TIME richiede [0, 86400) secondi nelle unita' del campo.
Non si trasforma un valore invalido in null o epoch.

Il setter datetime GDAL richiede anni locali 0001–9999, secondi interi e offset
multipli di 900 secondi. Verifica l'offset prima degli accessori locali;
UTC usa tzflag 100 (0 significa timezone sconosciuta). Non perde frazioni.
DBF e GeoPackage mantengono i rispettivi percorsi testuali: il 29 febbraio
2023 DBF e' conservato come testo, non certificato come data calendariale;
GeoPackage conserva anche testo fuori calendario e rifiuta le coercizioni
numeriche secondo l'affinita'. Excel conserva la validazione millisecondi
1900/1904 esistente, compreso il rifiuto del giorno fittizio 1900-02-29.

`check_prevalidazione_decoder.py` esegue anche `check_tempo_remoto.py`:
la guardia riusa la classificazione prodotto/prove e vieta i costruttori
panicking e gli unwrap calendariali nel perimetro dichiarato. E' una regola
statica conservativa, non un'analisi di taint. Le sonde negative stanno in
`test_check_tempo_remoto.py`. Nuovi converter XML DXF devono propagare Result.
Le nuove fixture si rigenerano con i test `tempo_remoto` e l'opt-in locale
`TEMPO_GENERATE_SEEDS=1`; i test ordinari non scrivono nel repository.

La correzione temporale del 15 novembre 2026 richiede un nuovo congelamento
della candidate 9.0.0 per decisione del titolare. Il cambiamento sotto
`vendor/gdal/src` invalida profondita' fuzz FileGDB e ASan FileGDB; i nuovi
test sotto `driver-shp/src` invalidano anche la profondita' Shapefile.
Queste misure vanno ripetute sul codice definitivo, senza riallinearne a mano
le impronte. Il fuzz breve locale a mutazione non le sostituisce.

## CI locale: contratto comune della famiglia, schema 2

Implementazione di riferimento: `scripts/ci_locale.py` in IO. Database deve
adottare questo contratto prima di dichiararsi compatibile; questa modifica
non modifica il repository database. Il confronto dei due strumenti ha
conservato l'espansione IO di matrici, composite, workflow riusabili ed
espressioni, e adottato la distinzione database tra processo non avviabile
e processo avviato che fallisce. Non si duplicano i comandi dei workflow.

### Avvio e opzioni

Da root, con Python disponibile:

```sh
python -m pip install -r requirements-ci-locale.txt
python scripts/ci_locale.py --piano --profilo pr
python scripts/ci_locale.py --esegui --profilo pr
python scripts/ci_locale.py --esegui --profilo pr --offline
```

`requirements-ci-locale.txt` fissa `PyYAML==6.0.3`. Se il modulo manca,
l'avvio termina con codice 2 e istruzione di installazione, senza traceback.
Il piano può essere letto con una versione Python diversa da quella richiesta
dai job; la versione richiesta è una precondizione dell'esecuzione.

Opzioni identiche per ogni libreria:

| Opzione | Contratto |
| --- | --- |
| `--piano` / `--esegui` | Mutuamente esclusive, una obbligatoria |
| `--profilo pr` | Default e unico profilo attuale; sovrainsieme dei workflow pull_request |
| `--job KEY` | Ripetibile; chiave o ID completo della cella; sconosciuto: errore 2 anche nel piano |
| `--offline` | Esplicito; assente significa online |
| `--servizi-live` | Opt-in ai comandi live; non provisiona services/container Actions |
| `--timeout N` | Secondi per passo, default 1800 |

Il piano conserva tutti i passi anche se non selezionati, con disponibilità
`ESEGUIBILE` / `NON ESEGUIBILE` e motivo. Non esegue i gate e non scrive
ricevute. Può interrogare Git e rustup per verificare precondizioni locali.

### Rete e precondizioni

Online imposta `PIP_NO_INDEX=0`, `CARGO_NET_OFFLINE=false`; offline imposta
`PIP_NO_INDEX=1`, `CARGO_NET_OFFLINE=true`. Entrambe impongono
`CARGO_BUILD_JOBS=4`, `CARGO_INCREMENTAL=0` e disabilitano il controllo
versione pip. Questi valori prevalgono su host e workflow.

Offline i download riconosciuti e pip senza `--no-index --find-links` a una
wheelhouse locale esistente non partono: `NON ESEGUITO`, motivo con `offline`.
Una wheelhouse esplicita è responsabilità dell'ambiente (deve contenere tutte
le dipendenze); un errore del comando eseguito resta FAIL.
I comandi Cargo che risolvono dipendenze sono conservativamente NON ESEGUITI:
la mera presenza della cache non ne certifica la completezza per tutte le
feature, target e workspace. Anche una cache completa può quindi produrre
NON ESEGUITO; non si promette esecuzione massima offline. `cargo fmt` non è
escluso per questa ragione. Non si riclassificano errori Cargo leggendo i log.
Il riconoscimento include il contenuto degli script locali direttamente
richiamati; non è un sandbox di rete per programmi arbitrari o import transitivi.

La tabella `PRECONDITIONS` è l'unico punto dichiarativo per adattamenti locali,
oltre ai requisiti già dichiarati nei workflow:

| Precondizione | Verifica prima del passo |
| --- | --- |
| Piattaforma / shell | OS dichiarato, shell mappata e presente nel PATH |
| Python / Rust | Versione Python; toolchain e componenti rustup installati |
| Storia completa | Checkout fetch-depth 0: clone non shallow |
| Oracolo storico IO | BASELINE_REVISION letta dal comparatore, commit/tag risolvibile, file --old e --new presenti |
| Servizi / container | Opt-in esplicito; provisioning Actions non mappato |
| GDAL, Docker, pwsh, cargo, git | Eseguibile richiesto presente nel PATH |
| Provisioning sistema | sudo/apt-get/brew/choco riservati alla CI, non eseguiti localmente |

Le altre librerie estendono gli adattamenti dichiarativi per i propri requisiti,
senza cambiare opzioni o schema. Una precondizione assente produce sempre
NON ESEGUITO con motivo, mai FAIL. La revisione storica è quella del sorgente,
non un tag arbitrario inventato dal runner. I checkout aggiuntivi seguono il contratto seguente.

### Esiti e ricevuta

Esiti dei passi: `PASS` (processo eseguito, codice zero), `FAIL` (processo
eseguito con codice non zero o timeout), `NON ESEGUITO` (precondizione,
selezione, mapping o contesto mancante), `SALTATO` (riservato per compatibilità;
non usato per piattaforme o strumenti mancanti). Condizioni false sono
NON ESEGUITO con `condition_false=true` e non bloccano i passi successivi.
Un errore di avvio è NON ESEGUITO. `continue-on-error` non nasconde un FAIL.
Un log che dichiara prove saltate impedisce PASS anche con codice zero.

Ricevuta UTF-8 JSON in `target/ci-locale/<timestamp-UTC>-<id>/ricevuta.json`,
aggiornata dopo ogni passo. Campi comuni obbligatori:

| Livello | Campi |
| --- | --- |
| Root | schema (2), network_mode (online/offline), services_opt_in, sha, dirty, started_at, host, python, selected_jobs, profile, sources, overrides, jobs, steps, counts |
| Root a fine esecuzione | finished_at, final_sha, final_dirty, exit_code |
| jobs[] | id, matrix, needs, reason, status (a job concluso) |
| steps[] | job, source, raw, name, run, uses, with, shell, working_directory, env, if, continue_on_error, toolchain, status, reason, services, container, duration_seconds, exit_code, command, environment, log, condition_false |

`sources` associa percorsi dei workflow/action ai loro SHA-256; `overrides`
registra la policy effettiva. `exit_code` e `log` del passo sono null se non
eseguito; `command` diventa argv per i passi avviati. Sono ammessi campi
aggiuntivi (children, mapping, parent_conditions, resolved_run).
`counts` conta gli esiti presenti; chiavi assenti valgono zero.
Exit del runner: 1 se almeno un FAIL; altrimenti 2 per copertura incompleta
o piano vuoto; 0 solo con tutti i job PASS. Il piano valido esce con 0.

### Adozione database e verifiche

Database deve sostituire POLICY_ENV sempre offline con la policy parametrica,
adottare il file requisiti e il bootstrap, le precondizioni e i nomi della
ricevuta sopra (`steps/status/exit_code`, non `results/outcome/returncode`).
Non dichiarare compatibili ricevute schema 1 dei due repository.

```sh
python -m unittest scripts.test_ci_locale
```

I test verificano dipendenza assente, rete, precondizioni, errori di avvio,
timeout e controprova di un processo realmente rosso anche offline.
Il confronto indipendente piano/workflow e le sue mutazioni restano nei test
scoperti dal piano comune di `qualifica.py --solo-verifica`.

### Checkout aggiuntivi

`actions/checkout` con `path` richiede un ref esplicito e una destinazione
interna diversa dalla radice. Le espressioni (inclusi i pin letti dai file e
scritti in `GITHUB_OUTPUT`) sono risolte al momento del passo.
Per `repository: OWNER/REPO`, la variabile `CI_LOCALE_SORGENTE_<NOME>` indica
una sorgente Git locale: NOME e il nome REPO in maiuscolo, con ogni carattere
non alfanumerico sostituito da `_`. Esempio:
`CI_LOCALE_SORGENTE_PLENORA_CONTRACTS=C:/pg/contracts-icd`.
Senza variabile, online usa `https://github.com/OWNER/REPO.git`; offline il
passo resta NON ESEGUITO con il nome della variabile mancante. Senza repository,
la sorgente e il worktree corrente (anche offline). Nessuna sorgente viene modificata.
Il clone isolato acquisisce il ref esplicito, lo risolve a commit e verifica
HEAD dopo checkout detached; un pin SHA completo deve coincidere con lo SHA
risolto. Ref inesistente, SHA diverso o comando Git fallito producono FAIL.
Il log della ricevuta contiene repository, source, ref, path, expected_sha e
obtained_sha. Una destinazione esistente si riusa solo se e un clone pulito
della stessa sorgente; non si cancellano o resettano modifiche locali.
Submodules e LFS restano NON ESEGUITI quando richiesti.
Il piano non clona e non accede alla rete. Lo schema ricevute resta 2.


### CI snella (11.0.0)

La verifica su push/PR ha tre job: `qualifica` esegue
`python scripts/qualifica.py --solo-verifica` su Ubuntu, `windows` prova il
workspace e le integrazioni Windows, `gdal` verifica Ubuntu 22.04/GDAL 3.4.
Il comando unico include sonde statiche e native, contratti al pin, vettori
Arrow e primary geometry, superficie Rust esterna e smoke/riproducibilita SDK.
I log dei gate rossi sono visibili anche nella console; i verbali sono artefatti.

Fuzz, coverage (soglia 80%), audit/deny, dependency-policy e matrice GDAL completa
vivono in `notturno.yml` (lunedi 05:17 UTC e dispatch). Le wheel abi3 e i test
installati su Linux/Windows vivono nel tag `release.yml` e bloccano la
pubblicazione. Distribuzione e qualifica di release conservano gli ingressi
manuali autonomi, descritti in RELEASE.md. I retry apt sono tre e l'ultimo
errore termina il job. La CI non trasforma i rinvii locali in evidenze verdi.

## Criterio dei controlli (11.1.0)

Un controllo in `scripts/` resta se prende una regressione che `cargo test
--workspace` e i test SDK non prendono, custodisce una decisione umana (pin,
rinvio motivato, eccezione o tetto), oppure verifica un fatto esterno
(contratti al pin, licenze, supply-chain). I supporti e le loro controprove
restano in quanto necessari a queste verifiche o alla costruzione degli artefatti.

`piano_gate.py` espande un piano piatto: suite, self-test e controlli hanno
ciascuno un esito nel verbale di `qualifica.py`, unico runner per log, timeout,
errori di avvio e discovery vuota. `gate_inventory.py` carica e verifica
l'inventario una sola volta; non esegue altri controlli. Non esiste un secondo
runner nascosto nel gruppo statico.

`check_assurance_n1_prove.py` riunisce N1, sonde deterministiche e confini:
legge una volta ciascun registro e misura una sola volta ogni terna
crate/configurazione/bersaglio. Conserva il rifiuto di prove assenti, ignorate,
duplicate e di harness falliti. Il piano PR seleziona `--confine-deterministiche`;
N1 conserva il perimetro del checkpoint diagnostico, senza aggiungere una
seconda esecuzione della suite tools alla PR. La suite prova il comportamento; qui resta
la verifica che le prove dichiarate siano effettivamente presenti ed eseguite.
I wrapper `check_requires_python.py` e `check_assurance_fallbacks.sh` sono
ritirati: si invocano direttamente `check_python_version.py` e
`check_assurance_fallbacks.py`.

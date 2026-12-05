# Changelog

## 12.1.1 - non rilasciata

- Lotto «colla» (piani/io-lotto-colla-resoconto-06-12.md), comportamento invariato: le code di
  `create`, `finish` e `open` dei driver passano agli helper del core
  (`destinazione_a_un_layer`, `StagedFile::per_dataset`, `pubblica_senza_perdite`,
  `colonne_proiettate`) e di driver-common (`nome_del_layer`, `celle_e_geometria`); la
  coercizione di tipo e' un solo costruttore del rapporto di perdita.
- Il codice usato solo da prove e fuzzer esce dal prodotto: convertitore e scrittore GeoJSON di
  geo_types in `driver_geojson::sonde_geo` (feature `sonde`, accesa da plenora-fuzz); routine 2D
  di DXF nel modulo di prove. `wkb_from_gj_value` e `write_geo_geojson` non sono piu' esportate
  dal driver GeoJSON.
- La dimensione del prodotto si misura in righe di codice (vuote e commenti esclusi) e i moduli
  `cfg(any(test, ...))` sono prove; tetto alla misura esatta.

## 12.1.0 - 2026-12-05

- Arrow IPC: un solo handle del sistema operativo per apertura e lettura. La
  prevalidazione gira una volta e consegna lo schema che ha verificato (il
  footer o il flusso non si rileggono per lo schema); il lettore decodifica
  gli stessi byte, e un file sostituito sul disco dopo l'apertura non entra.
  Solo una lettura oltre il prefisso prevalidato in apertura (`inspect` con
  `row_limit`, poi `read` piu' ampia) prevalida di nuovo la parte mai
  verificata. Il messaggio dello schema discorde fra prevalidazione e decoder
  e' «schema IPC discorde dalla prevalidazione» (prima «cambiato alla
  riapertura»); classe e codice invariati.
- GeoParquet: il footer si decodifica una volta in un valore posseduto
  (`ParquetMetaDataReader` con tetto di memoria e profondita' dello schema),
  senza la copia profonda dei metadati; la prevalidazione delle pagine
  percorre ogni chunk una volta (header, poi indici e livelli dove servono)
  invece di due passate. Su un file con piu' difetti esce il primo in ordine
  di file; nessuna pagina si decomprime prima che gli header del suo chunk
  siano passati. Messaggi, classi e codici invariati.
- GeoPackage: una sola connessione SQLite per apertura e lettura. Il dataset
  tiene la connessione dell'apertura e ogni lettore la riusa (il file letto e'
  quello che `inspect` ha verificato, non uno riaperto dal percorso); la
  perdita nativa del catalogo (accessori `gpkg_*`, stili) si legge una volta
  in apertura per layer invece che a ogni lettore. Un catalogo accessorio non
  leggibile rifiuta il layer in apertura (prima falliva la lettura). Il divieto
  dei companion WAL/SHM/journal resta verificato anche alla lettura.
- Shapefile: i campi data e data-e-ora del DBF si verificano nella passata che
  legge i record (inferenza e lettura), non in una passata propria in
  apertura; con un limite di righe l'apertura conta i record fisici del
  prefisso leggendo un byte per record. Stessi messaggi, stessa classe; su un
  file con piu' difetti puo' cambiare quale esce per primo (ordine di file).
- XLSX: con un limite di righe, il prefisso della cartella si scrive
  dall'archivio ZIP gia' analizzato in apertura, senza rileggere la directory
  centrale. Nessun cambiamento osservabile.
- Dipendenze: `calamine` 0.39.0 (RUSTSEC-2026-0628: i parser `.xls`, `.xlsb` e
  `.ods`, che IO non usa; letto solo `.xlsx`) e `zip` 9.9.0, con la politica
  comune della famiglia aggiornata dallo strumento di allineamento. Dalla 9.9
  `zip` rifiuta da se' una voce la cui dimensione compressa dichiarata supera
  l'archivio: quel caso esce come «voce XLSX non valida» (formato) prima del
  nostro limite sulla somma, che resta per le dimensioni decompresse
  (`decompression_ratio`).

## 12.0.0 - 2026-12-02

- **Incompatibile: ordine degli errori di apertura.** I formati testuali (CSV,
  GeoJSON, KML, DXF ASCII) non hanno piu' una passata strutturale separata
  prima delle opzioni: la struttura si verifica nella passata di inferenza
  dello schema, dopo le opzioni e prima del CRS, e il file si percorre una
  volta di meno. Con un'opzione non valida su un file corrotto esce l'errore
  dell'opzione (prima quello del contenuto); su un file con piu' difetti esce
  il primo in ordine di documento. Categoria, codice e fase dell'errore di
  contenuto restano `data_mapping`, `FORMAT_ERROR`, `read`; il testo e' quello
  del driver. Il file vuoto e i contenitori binari (Shapefile, GeoPackage,
  FileGDB, Parquet, Arrow IPC, XLSX, DXF binario) restano verificati prima
  delle opzioni. Il
  fork `dxf` richiede `0/EOF` e rifiuta contenuto dopo; il driver rifiuta un
  DXF senza sezioni. `driver-common` non dipende piu' da `quick-xml` e `serde`.
- I buffer Arrow di un batch si validano una volta: all'ingresso nel core in
  lettura (`VerifiedReader`) e all'ingresso in scrittura (`LimitedWriter`).
  I driver, il worker, il gate del lettore unico, lo spool, la conversione
  EWKB, gli attributi del piano e i renderer dei writer non li rivalidano piu'
  (prima fino a cinque volte per batch in lettura e tre in scrittura). I
  componenti WKB si contano nella stessa ispezione della verifica, non in una
  seconda passata; in scrittura la nullability si verifica una volta per
  batch. Tolte le guardie morte dei driver su destinazione esistente e opzioni
  gia' validate. Nessun cambiamento del comportamento osservabile.
- INPUT: il CSV inferisce tipi degli attributi, geometria WKT e osservazioni
  sulle coordinate in una sola passata sui record invece di tre (il file si
  percorre tre volte, non cinque); XLSX legge `workbook.xml`, le relazioni e
  `styles.xml` una volta per cartella invece che per foglio; il core riconcilia
  il contratto una volta per lettore e fissa le perdite del driver alla fine,
  non a ogni batch. La precedenza degli errori e' quella di prima.

## 11.2.0 - 2026-11-30

- Suite IO breve: dieci formati e CSV tabellare, 10.000 righe fisse, lettura e
  scrittura; nel notturno confronto della mediana con l'ultimo artefatto dello
  stesso ramo, rosso oltre +15%. Campagna cargo-mutants osservativa con artefatti.
- Mappa delle promesse pubbliche e dei test in `docs/PROMESSE.md`; nessun test
  rimosso senza prova di duplicazione di input e proprieta.
- Verifica cumulativa delle colonne prima della creazione del writer, guardie
  WKB condivise e default dei parser derivati dalle quote. In Python i campi
  non specificati di `LimitiArchivio` valgono ora `None`: omettono i flag e
  delegano i default alla tabella del core; gli override espliciti restano interi.

- Confronto CLI/SDK Python/API Rust su fixture fisse, errori e dati Arrow canonici;
  artefatti Linux/Windows confrontati nel job finale della CI.
- Lo SDK accetta un CRS risolto dalla definizione con identificatore nullo,
  come CLI, Rust e lo schema del protocollo; coperta la rilettura FileGDB.
- Rimossa la guardia di configurazione `max_wkb_depth > 32`: la verifica WKB
  conserva il limite GEO-011, provato in ispezione e decodifica anche con quota larga.

- I test leggono i contratti dal checkout del pin, verificato con impronta SHA-256.
- Rimossi i seguenti file copiati e i gate di confronto copia/pin:
  - `contracts/copie-dal-pin/capabilities-v2.schema.json`
  - `contracts/copie-dal-pin/error-v1.schema.json`
  - `contracts/copie-dal-pin/io-read-cancelled-error.json`
  - `contracts/copie-dal-pin/io-read-request.json`
  - `contracts/copie-dal-pin/io-read-success.json`
  - `contracts/copie-dal-pin/io-tools-v1.json`
  - `contracts/copie-dal-pin/io-tools-v3.json`
  - `contracts/copie-dal-pin/io-tools-v3.md`
  - `contracts/copie-dal-pin/provenienza.json`
  - `contracts/copie-dal-pin/public-catalog-v2.schema.json`
  - `contracts/copie-dal-pin/runtime-v1.json`
  - `contracts/copie-dal-pin/runtime-vector-v1.schema.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-binding-version-leading-zero.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-binding-version-number.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-binding-version-unsupported.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-deadline-expired.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-deadline-negative-zero.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-deadline-offset.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-message-id-braces.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-message-id-missing.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-operation-version-leading-zero.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-operation-version-missing.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-operation-version-number.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/io-read-operation-version-unknown.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/provenienza.json`
  - `crates/plenora-io-tools/tests/fixtures/sonde-runtime-proposte/runtime-probe-v1.schema.json`
  - `scripts/check_copie_dal_pin.py`
  - `scripts/test_check_copie_dal_pin.py`

## 11.1.0 - 2026-11-30

- Correzione del supporto ai dataset senza colonna geometrica: Parquet/GeoParquet
  legge e scrive Parquet puro senza metadati `geo` per tabelle, GeoParquet per
  layer geometrici; GeoPackage legge e scrive tabelle `attributes` registrate
  in `gpkg_contents`; XLSX, CSV e IPC mantengono lettura e scrittura tabellare.
  GeoJSON, KML, DXF e Shapefile richiedono geometria; FileGDB legge tabelle con
  GDAL, mentre il writer richiede geometria. Ogni descrittore dichiara
  `requires_geometry`, usato dalla verifica comune per il rifiuto tipizzato
  `UNSUPPORTED` / `geometry_not_supported` in fase `write`.
  Test per enumerazione dei dieci formati, file nativi tabellari e round trip
  CSV -> Parquet -> CSV con tipi e null; esempio CLI eseguito dal test binario.

### Processo

- Seconda passata dei gate: per ogni proprieta serve una modifica concreta di
  una riga che lasci verdi Rust/SDK e faccia fallire il controllo, salvo fatti
  esterni, decisioni umane e artefatti nelle classi deliberate dal titolare.
- Rimossi per assenza di una riga aggiuntiva: `check-conversioni.py`, `check-windows-filegdb-benchmark.ps1`, `check_arrow_external.py`, `check_assurance_n1_prove.py`, `check_buste_v2.py`, `check_capability_input_ostile.py`, `check_categorie_di_perdita.py`, `check_coverage_threshold.py`, `check_docset.py`, `check_errori_redatti.py`, `check_footer_field_conflicts.py`, `check_metadati_geoparquet.py`, `check_prevalidazione_decoder.py`, `check_protocollo_v2.py`, `check_quarantena_fuzz.py`, `check_riuso_evidenze.py`, `check_sdk_python.py`, `check_tempo_remoto.py`, `check_test_layout.py`.
- Rimossi inventario dei gate, qualifica cross-component locale, checkpoint S9,
  ricevute e interprete duplicato della CI, confronti delle campagne e vettori
  funzionali duplicati; eliminati self-test, registri e fixture senza consumatori.
- Ridotti identita pubblica, budget legacy, lint, pin delle dipendenze e schemi
  GeoParquet alle singole proprieta dimostrate o escluse; niente verifiche
  aggiuntive delle condizioni gia rifiutate dal compilatore.
- Fusi i supporti JSON/perimetro/lessico/doctest in `gate_support.py`; discovery
  nel piano comune. Conservati costruzione degli artefatti, licenze, pin,
  deny/audit, eccezioni, rinvii motivati e tetto del codice.
- Prodotto e test Rust/SDK invariati; le mutazioni sperimentali sono ripristinate
  byte per byte e controllate con SHA-256 e stato Git. Nessun commit automatico.

## 11.0.0 - non rilasciata

### Processo

- Gate di release snello: tag/versione/albero pulito, CI sul tag, notturno
  completo nello stesso run, distribuzione e abi3. Il fuzz settimanale copre
  il perimetro con ritardo massimo di 7 giorni; niente rimisure di profondità
  o autorizzazione candidate come requisito aggiuntivo.
- Script ritirati: `check_release_contract.py`, `test_check_release_contract.py`, `prepara_manifesto_release.py`, `test_prepara_manifesto_release.py`, `congela_tag.py`, `pubblica_release.py`, `stato_release.py`.
  Ritirati anche il wrapper release-qualification e i registri del rito;
  conservati documenti dei rinvii e campagne, policy replay e dispatch distribuzione.


- CI snella: tre job su push/PR, controlli pesanti settimanali e wheel abi3
  al tag; pubblicazione vincolata a qualifica, distribuzione e test abi3 verdi.
  Il comando unico comprende anche smoke SDK, vettori al pin e superficie Rust.

### Incompatibilita'

Release **major**, per decisione del titolare. Nessun repository della famiglia
 dipende dai crate Rust di IO: le API ritirate sono rimosse senza periodo di
 deprecazione.

| API rimossa | Sostituto nella 11.0.0 |
|---|---|
| `driver::prepare_layer`, `driver::prepare_projected_layer` e ordine storico `projection_first` | `OpenDatasetHandle::open_layer_reader` sul dataset verificato; per i driver `verify_layer` e `VerifiedLayer::projection`. Ordine: layer assente, rifiuto del layer, proiezione. |
| `with_cancellation`, `with_batch_target` | `ReadRequest.cancellation` e `ReadRequest.batch_target`, applicati dal dataset collegato con `with_read_budget`; consegna atomica unica. |
| `loss_table::with_native_report` | `OpenDatasetHandle::native_read_loss`, unito dal reader verificato al rapporto osservato. |
| `Sorgente::per_lettura`, `ReadOptions::sorgente_di`, `Sorgente::Percorso` e vecchio enum `Source` a sola variante | Passare direttamente `Sorgente::Path`, `Byte` o `Archivio` a `FormatDriver::open`; `Source` e' il nome riesportato dello stesso enum. Nome e contenuto viaggiano insieme. |
| `IntoWriteParts` | `WriteBudgetParts` direttamente; `WriteOptions::from_write_parts` conserva la firma concreta. |
| `tools::DriverRegistry` (`predefinito`, `driver_for_path`, `into_inner`, `Deref`) | `tools::driver_registry()` restituisce `core::DriverRegistry`; `tools::recognize_driver_for_path()` cerca per nome. |
| `ColumnOrder`, `SchemaAssembly`, `ScalarConstraints` e relativi metodi del descrittore | Ordinamento e vincoli locali; `DataContract::new`, versione esplicita FileGDB e assemblaggio geometrico comune senza descrittore. |
| `NativeCrsEvidence`, `stores_east_first` | `crs_evidence::resolve` con evidenze, eventuale tipo noto e convenzione degli assi espliciti. |
| `CrsOutputPolicy`, `crs_output::plan` e metodi `crs_*` di politica del descrittore | Regole locali GeoPackage, GeoParquet e FileGDB; `crs_output::plan_wkt` e costanti native per Shapefile/DXF. |
| `finalization` e `FinalizationPolicy` | Sequenza locale di chiusura, rilettura, pubblicazione e stato `Published`; conservate le nove riletture native. |

- **Codice di filo `CRS_INVALID`:** gli errori CRS diversi dal CRS assente
  non escono piu' come `CRS_REQUIRED`. Per intercettare tutti gli errori CRS
  usare `category: crs`; `CRS_REQUIRED` indica solo un CRS che il chiamante
  puo' fornire.
- **`PlenoraIoError.situazione: Option<Situation>`:** nuovo campo pubblico
  Rust non serializzato. I letterali devono aggiungerlo, normalmente a
  `None`; `Situation::error/error_with` lo impostano. Costruttori espliciti
  e deserializzazione lo lasciano a `None`.
- **Visita WKB severa GeoPackage:** rifiutati byte in coda, profondita' oltre
  32 e tipi indeterminati. I blob prima tollerati possono risultare
  illeggibili gia' in `inspect`, anziche' fallire solo in `read`. La visita
  severa condivisa conserva le differenze esplicite con GeoParquet.
- **Niente registri derivati:** per decisione di famiglia, inventari ricavati
  dal codice non sono piu' versionati e confrontati col codice. I gate
  leggono i sorgenti. Restano contratti adottati, pin, eccezioni motivate,
  digest delle fixture indipendenti, rinvii motivati e risultati di campagne.

### Funzioni

- **L-IO3 — inspect tollerante e proposte.** Shapefile senza PRJ e tabelle
  geometriche senza CRS restano ispezionabili come layer non leggibili.
  `proposals` espone candidati CRS, codifica DBF e colonne geometriche senza
  applicarli. `encoding` esplicito prevale su CPG/LDID, con decodifica esatta;
  DBF indecidibili espongono `DBF_ENCODING_REQUIRED`. CLI, Rust e SDK Python
  consegnano proposte e stime; `inspect --limit` limita l'ambito osservato.
- **L-IO8 — curve FileGDB.** Politiche `conserva|linearizza|rifiuta`, con
  `curve.passo_gradi` positivo finito (default 4). GDAL linearizza prima del
  WKB e dichiara `native_curve_linearized`; la tolleranza e' angolare,
  riguarda la lettura e non estende i tipi supportati dai consumatori.
- **L-IO9 — righe stimate.** GeoPackage usa il conteggio della tabella,
  GeoParquet il footer e FileGDB il conteggio GDAL senza forzare scansioni.
  La stima riguarda l'intero layer; resta assente dove ignota, sui layer
  rifiutati e per IPC. Shapefile distingue conteggio esatto e tetto da header.
- **L-IO2 — riconoscimento.** `registry::riconosci` riconosce firme e nomi;
  CLI `recognize` e SDK `Client.riconosci` espongono contenuto e nome.
  Sonda limitata ai primi 128 KiB, senza attestare la validita' del dataset;
  ZIP ambiguo resta ignoto, FileGDB e' dal nome, IPC stream senza firma.
- **L-IO1 — byte e ZIP.** Sorgenti in memoria e viste d'archivio con nome
  logico, permit, footprint e quote comuni. ZIP stored/deflate, rifiuto di
  cifratura e archivi annidati; CRC e lunghezza verificati alla lettura.
  `archive-list` espone dimensioni dichiarate. La profondita' fuzz archivio
  va misurata al congelamento, senza riusare evidenze storiche.
- **L-IO7 — FileGDB.** Alias, domini e sottotipi tipizzati in Arrow, inspect
  e SDK; scrittura GDAL di domini e alias. Sottotipi non scrivibili e
  metadati non trasportabili producono perdite esplicite. GDAL 3.4 non
  enumera domini non referenziati; da 3.5 il conteggio e' completo.

### Processo e semplificazione (passi 1–9)

- Stato Shapefile aperto e validato riusato fra inferenza, proposte e decoder;
  prove separate dai sorgenti di prodotto, senza eliminare casi.
- Contratti e invarianti nei sorgenti; prevalidazione Arrow, parser
  progressivi, quote e spool bounded conservano la consegna atomica.
- Dataset verificato e reader comune accentrano rifiuti, proiezione,
  cancellazione, batch, diagnostica e rilascio delle risorse; busta unica
  per successi, errori e panici, identita' degli errori tipizzata.
- Richiesta nominata e trasferimento comuni a CLI/runtime/write/convert;
  helper condivisi solo per algoritmi comuni, finalizzazione nei driver.
- Piano unico dei gate locali e CI, raccolta completa dei rossi e rinvii
  espliciti; rilascio dal tag con qualifica prima della pubblicazione.
  Tetto invariato a 67.000 righe, misurato da `scripts/code_size.py`.
- Il passo 10 completa la rimozione delle facciate e delle politiche API
  elencate sopra. Le evidenze della 10.0.0 restano storiche: misure fuzz,
  ASan, candidate e autorizzazione al rilascio 11.0.0 sono ancora necessarie.

## 10.0.0 - 2026-11-18

### Cambiamenti incompatibili

- Rimossi confronto historical-readers, ricostruzione del reader 7.0.3 e relativi job e registri.
- Rimossi diagnostica Rust v1, frasi congelate, accessori `detail_v1` e `ragioni_v1` e guardia dedicata. I costruttori redatti accettano solo dettaglio curato e posizione.
- Ritirati ICD CLI v1, script delta e promesse di selezione del vecchio protocollo. Resta il solo protocollo 2 con i contratti correnti.
- Rimossi benchmark contro il tag rc.3 e baseline di prerelease; la misura FileGDB corrente conserva l'oracolo di righe e checksum.
- Rimosse opzioni GeoParquet `accept_legacy_crs_id_only` e `bbox_legacy_by_name`: CRS conformi e covering dichiarato sono obbligatori per quelle interpretazioni. Le colonne `_bbox_*` senza covering restano dati utente.
- Rimossi archivio eseguibile delle release precedenti, ricevute non piu richieste e note obsolete; handoff ridotto al contratto corrente.
- Allineata la busta di panico al protocollo 2; `plenora-error-v1` resta il contratto comune corrente.

La raccolta 10.0.0 ? congelata; le correzioni successive non attestano una nuova qualifica o pubblicazione.

## 9.0.0 - 2026-11-15

### Superfici e comportamento

- Sicurezza temporale I1–I7: conversioni DXF checked (durate in giorni), rifiuto
  preventivo GeoParquet INT96, formatter record Parquet senza panic o orari
  avvolti, setter GDAL esatto o errore. Candidate da ricongelare dopo la
  correzione per decisione del titolare; rimisure e verifica nativa ancora richieste.

- Python minimo 3.14, deciso dal titolare; fonte `.python-version`, ABI cp314
  e controlli CI su Linux e Windows. Workspace, SDK e binding nativo sono 9.0.0.
- **B14-GPKG-FIELD-ID**: anche i GeoPackage privi dell'estensione di identita
  espongono `plenora.field_id` per geometria, attributi e chiave primaria,
  nell'ordine del reader. Gli ID dichiarati rimangono distinti da quelli derivati.
- **B-11/B-15, piano dichiarativo**: gestione condivisa nel core delle proprieta
  Arrow/geometriche e delle trasformazioni dichiarate. La proiezione GPKG
  delega al core; report di perdita puntuali per campo/chiave e relative
  strutture nella CLI e nell'SDK Python. I controlli CRS e la semantica delle
  operazioni seguono i contratti adottati, senza propagare conflitti proibiti.
- AsyncClient e stub derivano le operazioni dal client sincrono. I test delle
  nuove superfici SDK sono eseguiti sul wheel installato; nessun salto implicito.
- Il runtime usa il parser JSON rigoroso del model. Il censimento dei quartetti
  segue i siti effettivi: il controllo GPKG condiviso resta in
  `project_layer_contract`, senza duplicare il sito locale.

### Qualifica, dipendenze e distribuzione

- Validatore di sistema riallineato a GEO-005/REJ-001: separazione di ingressi
  leciti, rifiuti CRS proibiti ed esclusioni lecite decise dal validatore IO.
  Il codice `C-G02` e facoltativo nei casi previsti dal contratto.
- Qualifica esterna congiunta conclusa il 15/11/2026 secondo i referti owner
  al pin IO `a5a90ef`, data 5.0.0, database 11.0.0 e ICD `38d68b4`.
  Per decisione del titolare il bundle non viene incluso nel repository e
  non e richiesto per la release; resta la registrazione documentale senza
  promuovere lo stato dell'invariante cross-component.
- Allineamento delle dipendenze alla politica comune e snapshot del manifesto
  di famiglia 14-11b; aggiornamento dei lock e dell'impronta del fork Parquet.
- CI: contratti caricati al pin immutabile, fixture derivate dalla policy,
  inventari delle superfici rigenerati e dipendenze Rust acquisite dal lock
  prima dei self-test nativi.

### Politica della release e prove ancora distinte

La 9.0.0 non promette compatibilita con le release precedenti e non richiede
che rimangano pubblicate. Le note delle versioni precedenti sono cronaca,
non requisiti per questa release. L'ultima 8.0.0 verra rimossa dal titolare
dopo la pubblicazione della 9.0.0; nessuna rimozione viene eseguita qui.

Le nuove misure di profondita e ASan fornite dall'operatore sono riferite
a `a5a90ef` con `fuzz/Cargo.lock` riordinato dalla toolchain VM. Il lock della
9.0.0 conserva quella forma, senza cambi a pacchetti, versioni o checksum:
le cinque impronte coincidono con il perimetro corrente.
La distribuzione candidate, L2 e i due soak da 3600 s restano da eseguire;
nessun risultato della 8.0.0 viene attribuito alla 9.0.0.

- Semplificazione degli ingressi GPKG, GeoParquet, DXF e XLSX: connessione del catalogo riusata, cursori indipendenti su handle condiviso, footer Parquet validato una volta e archivio XLSX riusato nelle verifiche e negli stili. Prove delle aperture aggiunte; quartetti invariati.

# Changelog

## 10.1.0 - non rilasciata

### Processo: semplificazione 9

Regola di famiglia (decisione del titolare, passo 9): niente registri o inventari derivati dal codice e confrontati con il codice. I controlli leggono direttamente i sorgenti; le motivazioni dei fallback stanno accanto al ripiego. Restano i contratti adottati e i pin (compreso scripts/gdal-fork-lock.json), le eccezioni motivate alle dipendenze, i digest delle fixture indipendenti, i rinvii fuzz/ASan con ragione e impronta e i risultati delle campagne. Il tetto resta 67.000 righe: scripts/code_size.py misura il codice a ogni esecuzione, senza registrare la misura corrente.

File rimossi:

- `assurance/registries/quartetto-siti.json`
- `assurance/registries/passi-del-checkpoint.json`
- `assurance/registries/test-layout.json`
- `assurance/registries/fallback-register.json`
- `assurance/registries/ingressi-arrow-rust.json`
- `assurance/registries/ingressi-arrow-python.json`
- `assurance/registries/closure-driver-geoparquet.json`
- `assurance/registries/wkb-defaults.json`
- `assurance/registries/sonde-saltate-nella-sdist.json`
- `assurance/registries/censimento-verso-la-3.0.0.json`
- `release/system-qualification-audit.json`
- `docs/contracts/handoff-plenora-error.json`
- `scripts/fixtures/arrow_1010_review.json`
- `scripts/fixtures/arrow_semplificazione_4_review.json`
- `scripts/fixtures/arrow_semplificazione_8_review.json`
- `scripts/check_quartetto_sito.py`
- `scripts/test_check_quartetto_sito.py`
- `scripts/qualification_audit.py`
- `scripts/arrow_python_api.py`
- `scripts/test_arrow_python_inventory.py`

### Semplificazione 6: estrazioni comuni e visita WKB severa

- Selezione tabellare, opzioni, spool, inferenza, osservazioni, assemblaggio,
  limiti, accesso scalare, piani CRS e finalizzazione condividono le primitive
  comuni. Le politiche del formato restano nel descrittore; parser e codec
  nativi restano nei driver. Le nove riletture finali sono conservate.
- Per decisione del titolare, GeoPackage e GeoParquet adottano la visita WKB
  severa: byte in coda dopo la geometria rifiutati, profondità massima 32,
  tipo indeterminato trattato come errore. Su GeoPackage con blob sporchi
  l'errore passa da `read` a `inspect`, nella diagnostica del layer non
  leggibile; gli input prima tollerati possono quindi essere rifiutati
  durante l'ispezione. Restano invariati i codec
  nativi, le politiche CRS, i vincoli scalari e le strategie di pubblicazione.


### Identità degli errori Rust (10.1.0)

- `PlenoraIoError` aggiunge il campo pubblico `situazione: Option<Situation>`, non serializzato: `Situation::error/error_with` lo impostano, i costruttori espliciti e la deserializzazione lo lasciano a `None`. I consumatori Rust che costruiscono la struct con un letterale devono aggiungere il campo (normalmente `situazione: None`); chi usa i costruttori non cambia chiamata. Le buste serializzate e i codici interni restano invariati.
- La tabella degli errori classifica anche i costruttori redatti e proietta il codice di filo. Il riconoscimento di codifica DBF, quota, sorgente directory e varint Parquet usa l'identità della situazione, senza confrontare messaggi. La normalizzazione della quota di uscita di `io.write` viene scelta dal valore tipizzato prima di costruire la busta.
- Snapshot del quartetto rigenerato con `scripts/check_quartetto_sito.py --aggiorna`: i due siti `Quota::exceeded/exceeded_measured` delegano ora al costruttore in `error_table.rs`; nessun quartetto cambia. Le prove enumerano tutte le quote e le fasi ammesse e confrontano la serializzazione con la costruzione esplicita precedente.

### Semplificazione 4: verifica e output comuni

- Lo stato aperto dei dieci driver entra nel `DatasetVerificato` del core:
  contratto, nomi geometrici, CRS, rifiuti, selezione, proiezione e quote
  precedono l'apertura dei decoder. `VerifiedLayer` porta indici e contratto
  effettivo a `open_verified_reader`; `ReadConstraints` descrive i limiti nativi.
  Preflight e parser controllano ancora la struttura fisica necessaria a
  costruire lo stato aperto e a contenere le allocazioni prima della decodifica.
- `VerifiedReader` riunisce budget, cancellazione, slicing, diagnostica,
  rilascio del decoder e stato terminale. Restano le facciate pubbliche
  `with_read_budget`, `with_cancellation`, `with_batch_target` e
  `loss_table::with_native_report`; i driver non concatenano questi adapter.
- Deprecate `driver::prepare_layer` e `driver::prepare_projected_layer`:
  usare `OpenDatasetHandle::open_layer_reader` sul dataset verificato.
  Le implementazioni esterne del metodo storico restano compatibili.
- Successi, errori e panici passano dal costruttore `busta::uscita::costruisci`;
  i codici degli errori CLI/runtime sono regole della tabella comune.
  Gli assi degli errori esistenti e i messaggi curati restano conservati.
- Le facciate `cfg(test)` conservano gli ingressi e le verifiche strutturali
  della suite; nessuna asserzione e' stata rimossa o indebolita.
- Gli inventari dei siti d'errore e della superficie Arrow vengono rigenerati
  per gli spostamenti di funzione e i nuovi tipi verificati, senza cambiare
  il tetto delle righe o le esclusioni del prodotto.

### Semplificazione 3: contratti nei sorgenti

- La documentazione di prodotto descrive il comportamento corrente; esempi eseguibili e contratti di errore restano conservati.
- Arrow/Parquet: la conversione fallibile dello schema non valida tutti i layout e buffer; la prevalidazione precede le allocazioni e resta necessaria anche con la barriera di unwind, che il panic hook del fuzzer puo' interrompere.
- Le pagine Parquet usano meta' della capacita' di memoria effettiva, indipendente dalla quota input, per lasciare spazio a pagina compressa, decoder e array; proiezione e pruning condividono lo snapshot della lettura.
- WKT e GeoJSON addebitano coordinate e figli durante il parse: il solo limite sui byte non impediva allocazioni dell'intero AST; i residui WKT non-whitespace sono errori di sintassi.
- GeoPackage empty scende nei figli senza materializzare l'AST; la tolleranza iniziale per tipi estesi non dimensionabili è superata dalla visita severa della semplificazione 6. Componenti e precedenze delle quote restano conservati.
- Le radici native Windows richiedono config option GDAL e OSRSetPROJSearchPaths: l'ambiente Rust non aggiorna quello del runtime C; libxml2 resta limitata dall'assenza del percorso di build.
- Le quote input sono osservate insieme alla scoperta delle entry; footprint terminale, CAS sul tetto derivato e handoff delle lease senza rilascio intermedio impediscono stati parziali o memoria non contabilizzata.
- Spool e CLI mantengono consegna operation-atomic con memoria bounded; la quota di spill precede ogni scrittura fisica e viene restituita dopo la chiusura del file.
- CRS: lettura stretta della radice, preservazione del testo e rilettura per piano evitano identificatori dedotti da sottostringhe, metadati riscritti o derivazioni dichiarate senza prova.
- La diagnostica riserva anche il massimo spazio dei contatori e misura il JSON serializzato; il tetto del messaggio resta invece sui byte UTF-8 decodificati.
- Il gestore segnali fallito produce una busta tipizzata unica; la decisione atomica primo/secondo segnale e' separata dall'uscita di processo per prove deterministiche.

### Semplificazione 1: Shapefile aperto e validato

- Il preflight consegna al driver gli header e gli handle: una sola apertura
  per SHP, SHX, DBF, PRJ e CPG, al massimo cinque per inspect. Inferenza,
  proposte CRS/codifica e streaming riusano gli stessi handle. I cursori
  indipendenti consentono la lettura DBF nativa e dei numeri esatti senza
  riaprire il percorso o caricare il dataset intero in memoria.
- Catena geometrica e indice SHX sono verificati insieme; header e descrittori
  DBF sono conservati, e il conteggio del prefisso fisico condivide la scansione
  dei valori temporali. I valori raw decodificati sono riusati per la stessa
  riga. Le precedenze diagnostiche, i messaggi e il quartetto restano invariati.
  Una lettura che estende il prefisso ispezionato valida il nuovo ambito sugli
  stessi handle prima di costruire i decoder.
- `check_prevalidazione_decoder.py` passa, per Shapefile/DBF, dalla presenza
  di chiamate locali alla garanzia strutturale: solo i metodi del newtype
  `ShapefileAperto`, nel modulo privato `aperto`, costruiscono i decoder.
  Il gate rifiuta costruttori esterni, alias e stato pubblicamente costruibile;
  le sonde negative sono aggiornate. Le prove preesistenti del driver sono
  invariate, con adattatori compilati soltanto sotto `cfg(test)`. Il registro
  test-layout passa da 67 a 73 elementi condizionali per questi adattatori e
  per il contatore, con motivazione generata dallo script.
- Aggiunte due prove con contatore delle aperture; eliminati controlli ripetuti
  e commenti storici dal percorso di lettura. Nessuna modifica al registro del
  quartetto: i siti rimasti costruiscono gli stessi errori tipizzati. Il
  registro dei fallback e' rigenerato (Shapefile 17 -> 16): eliminati due
  ripieghi di conversione del limite SHX; il parsing diretto dei nomi conserva
  la regola del terminatore implicito a 11 byte.
- Il wrapper di test `spawn_parser` dichiara `cfg(test)` anche sul singolo
  elemento per gli inventari AST che scandiscono i file separatamente.
  Riallineata con `code_size.py --aggiorna` la misura globale a 67856 righe;
  il tetto di 67000 resta invariato e ancora superato.

### Processo: qualifica e rilascio snelli

- `scripts/qualifica.py --rigenera` e `--solo-verifica`: stessi gate locali e CI,
  raccolta completa, tabella e verbali JSON per corsa; rinvii Linux/VM espliciti.
  Registri, docset, handoff e manifesto CLI rigenerati dai produttori; nessun
  aumento automatico del tetto. Inventari Arrow da syn/AST con decisioni esplicite.
- CI su PR e push a `main`, con cancellazione delle corse superate per ramo;
  conservate matrici native, copertura, supply chain, fuzz e tutte le guardie.
- Un solo workflow dal tag: congelamento, gate di release, costruzione,
  attestazioni e pubblicazione in sequenza. Bozza e download pubblicati
  confrontati con gli asset qualificati; il gate deve terminare prima della
  pubblicazione. Tag e approvazione restano decisioni del titolare.
- Qualifica del lotto: allineati quartetto, fallback, lock GDAL, inventario
  Arrow e protocollo `inspect`/`recognize`; fixture CRS con `CRS_INVALID`,
  docset e README SDK. Cinque moduli di test spostati in file figli, senza
  eliminare prove. Corrette le guardie dei descrittori centralizzati.
- Le prove operative hanno rilevato due disallineamenti: il parser CLI ora
  ammette `inspect --limit`, e l'errore DBF indecidibile conserva
  `DBF_ENCODING_REQUIRED` sul wire; aggiunta una regressione specifica.
- Qualifica finale non attestata da questa voce: tetto 67.000 conservato,
  proposta 69.000; misure fuzz/ASan e registrazioni della candidate restano
  necessarie. Le evidenze storiche 10.0.0 non vengono promosse.

### L-IO7: alias, domini e sottotipi FileGDB

- L-IO7: FileGDB consegna alias e riferimenti ai domini nei campi Arrow, domini codificati e a intervallo tipizzati nel dataset, sottotipi e domini per sottotipo dalla definizione GDAL. SDK Python e inspect espongono gli stessi metadati. Ogni dominio porta anche descrizione, sottotipo del campo e politiche di divisione e unione; un dominio nativo che non si rappresenta per intero non viene trasportato ed e una perdita `native_domain_not_transported`, anche se nessun campo lo usa.
- Codec validati e chiavi qualificate nella tabella delle proprieta. Le perdite residue usano i codici enumerati `native_domain_not_transported`, `native_subtype_not_transported` e `native_alias_not_transported`; i metadati consegnati non sono perdite.
- Scrittura FileGDB dei domini e degli alias tramite GDAL; sottotipi non scrivibili tramite API GDAL e metadati non supportati dal writer GeoPackage dichiarati con i nuovi codici.
- Fixture GDAL indipendente con nomi non ASCII e prove Rust/SDK. Le misure fuzz FileGDB devono essere rifatte al congelamento della 10.1.0.
- Lettura dei domini su GDAL 3.4 (minimo del fork): i nomi vengono dalle definizioni dei campi dei layer, perche' l'enumerazione nativa dei domini esiste solo da GDAL 3.5. Limite dichiarato: su GDAL 3.4 un dominio che nessun campo usa non viene elencato ne' contato in `native_domain_not_transported`; da GDAL 3.5 il conteggio e' completo. La scrittura controlla l'esistenza di un dominio per nome su ogni versione.
- Registri allineati a L-IO7: snapshot del quartetto con due siti di costruzione nuovi (`driver.rs::domini`, `domains.rs::invalid`, entrambi `Schema/Validate/Schema/Never`: un dominio dichiarato ma non valido e' un errore di schema in validazione, nessun codice nuovo); manifesto della qualifica di sistema con le cinque proprieta' nuove (`field_alias`, `field_domain`, `domains`, `subtypes`, `layer_alias`) e blocco di RELEASE.md rigenerato; registro dei fallback +1 (alias dal nome alternativo GDAL quando la definizione del layer non lo porta); tabella delle perdite di PRODUCT.md rigenerata dal codice.

### L-IO1: sorgenti senza percorso e archivi (2026-11-21)

Minor: nessuna rottura dell'API Rust 10.0.0. `Source` resta l'enum con la sola
variante `Path`; `Richiesta.source` resta `Option<PathBuf>` e `sulla_sorgente`
accetta gli stessi tipi di prima.

### Sorgenti senza percorso

- Rust: `plenora_io_core::Sorgente` (`Percorso`, `Byte`, `Archivio`, non
  esaustivo) con `Sorgente::per_lettura`, che passa a qualunque driver il nome
  logico in `Source::Path` e affida i byte alle opzioni di lettura; un solo
  preflight comune li legge per tutti i driver. `Richiesta::con_byte_sorgente`,
  `con_voce_archivio`, `con_limiti_archivio`; `operazioni::elenca_archivio`,
  `LimitiArchivio`, `QuotaArchivio`.
- CLI: `--source-stdin` (i byte arrivano su stdin, entro `--max-input-bytes`;
  il posizionale ne e' il nome logico), `--archive-entry`, `--archive-max-entries`,
  `--archive-max-bytes`, `--archive-max-ratio`, comando locale `archive-list`
  (contratti `plenora-io-archive-list-input-v1` e `plenora-io-archive-list-v1`).
  `--source-base64` della bozza non esiste: i byte non passano mai in argv.
- SDK Python: `Bytes`, `Archivio`, `LimitiArchivio`, `Client.elenca_archivio`
  (modelli `ElencoArchivio`, `VoceArchivio`, `LimiteArchivio`), anche in
  `AsyncClient`; `inspect`, `layers`, `validate`, `read`, `read_table`, `write`
  e `convert` accettano `Bytes` e `Archivio`. Il processo riceve i byte su
  stdin, il modulo nativo in memoria. I tipi sbagliati sono
  `InvalidArgumentError` con chiave stabile (`sorgente.*`).
- `archive-list` non e' un'operazione del catalogo comune e non e' annunciata
  in `capabilities.operations` ne' nel binding runtime: e' scoperta locale,
  come `version`, con contratto nostro.

### Una regola per nomi, errori e limiti

- Nomi: componenti portabili (anche `CONIN$`, `CONOUT$`, `COM¹-³`, `LPT¹-³`,
  spazi prima dell'estensione), chiave per componente, prefissi confrontati per
  componente e mai per lunghezza in byte; ogni file della vista nasce con
  `create_new`, quindi un alias del filesystem e' un errore e mai una
  sovrascrittura. Nomi UTF-8 (bit 11), Info-ZIP 0x7075 con CRC, altrimenti
  CP437 come APPNOTE.
- Errori dalla tabella unica (`error_table`): archivio non valido
  `FORMAT_ERROR`, voce assente `SOURCE_NOT_FOUND`, nome scelto dal chiamante
  non portabile `CLI_USAGE`, archivio annidato e metodi diversi da stored e
  deflate `UNSUPPORTED`, nomi confusi dal filesystem `FORMAT_ERROR`, limite
  `LIMIT_EXCEEDED` con `details.quota` del limite vincolante.
- Limiti: `LimitiArchivio` si costruisce solo validato (zero e' `CLI_USAGE`);
  ogni limite e' stretto dalla quota della pipeline corrispondente
  (`max_input_entries`, `max_input_bytes`, `decompression_ratio`) e la
  riduzione e' dichiarata (`archive-list`.`limits[].bound_by`, `details.quota`).
  Il rapporto vale per voce e sull'archivio intero, anche per le voci non
  selezionate; le voci devono essere disgiunte.

### Driver

- Le voci d'archivio si leggono da una vista nella directory di spill
  (`PLENORA_SPILL_DIR`) con quota di spill, mai materializzate in RAM; i byte
  in memoria restano in memoria. Una vista resta dopo un `SIGKILL` come
  directory `plenora-source-*` (limite dichiarato).
- KMZ: il primo `.kml` alla radice in ordine di directory centrale; gli altri
  `.kml` sono la perdita dichiarata `kml.kmz_document_not_read`. `.kmz` e'
  riconosciuto dal suffisso; un KMZ dentro uno ZIP e' un archivio annidato.
- Shapefile in uno ZIP: companion nella cartella del principale, per chiave;
  `x.shp.d/` come sottoalbero.
- `write` misura il content type sui byte della sorgente (file, stdin o voce),
  non sul posizionale.
- Nuovo target `archive_reader` con i suoi semi. Nessuna misura storica di
  profondita' qualifica questo perimetro: il registro `profondita-fuzz-archivio`
  nascera' con la prima misura, al congelamento 10.1.0, insieme al bersaglio
  in `check_profondita_fuzz.py` (un registro senza consumatore eseguibile non
  e' ammesso). Perimetro da dichiarare allora: `Cargo.lock`,
  `crates/plenora-io-core/{Cargo.toml, src/archivio.rs, src/archivio,
  src/source_data.rs, src/dataset_files.rs, src/filegdb_names.rs}`,
  `fuzz/{Cargo.toml, Cargo.lock, fuzz_targets/archive_reader.rs,
  seeds/archive_reader}`. Campagna, replay, copertura e misura di
  profondita da eseguire al congelamento 10.1.0;
  le evidenze 10.0.0 non qualificano queste modifiche.

### Limiti dichiarati

- Metodi ZIP: solo stored (0) e deflate (8); cifratura rifiutata.
- Un nome scritto in CP850 senza bit 11 si legge con i glifi CP437: il
  codepage OEM non e' scritto nell'archivio.
- Dimensioni di `archive-list` dichiarate, non verificate (i campi si chiamano
  `declared_*`); CRC e lunghezza reale si verificano alla lettura.
- Dati anteposti a uno ZIP senza offset corretti (autoestraenti) sono rifiutati.

### L-IO3: `inspect` tollerante con proposte (2026-11-22)

Minor: nessuna rottura dell'API Rust 10.0.0 (due metodi con default sul trait
`OpenDatasetHandle`, una variante in piu' in `IoErrorCode`, due chiavi nuove
nel contratto `plenora-io-inspect-v1`). **Cambia un codice di filo**: gli
errori `crs` che non sono un CRS assente escono `CRS_INVALID` invece di
`CRS_REQUIRED` (sotto).

- Uno Shapefile senza `.prj`, un CSV o un XLSX con colonne geometriche e
  senza `--assume-crs` non fermano piu' `io.inspect`: il layer si descrive con
  lo schema inferito (nomi, tipi, geometria), il CRS e' `missing`,
  `status.readable` e' falso e `status.error.error.code` e' `CRS_REQUIRED`,
  codice stabile `IoErrorCode::CrsRequired` (categoria `crs`, fase `validate`).
  `io.read` sullo stesso file risponde `CRS_REQUIRED`, non piu'
  «scegliere --layer»: un oggetto unico si seleziona anche se rifiutato, e il
  rifiuto e' la risposta. Nell'adapter comune (`with_read_budget`) un
  rifiuto dichiarato dal driver e' sempre uno stato enumerato; solo i rifiuti
  dei controlli comuni restano errori d'apertura per i formati che non
  conservano gli oggetti illeggibili.
- `proposals` per layer nel contratto di `inspect` (sempre presente, tre
  elenchi): `crs` (`EPSG:4326` con ragione `geographic_extent` quando il
  riquadro dell'header dello `.shp` sta in longitudine e latitudine, finito e
  ordinato; nessuna proposta altrimenti), `dbf_encoding` (le codifiche della
  tabella `encoding` che decodificano esattamente i nomi dei campi e i valori
  Character dei primi 10 000 record, o fino a `--limit`; `declared` quella del
  `.cpg` o dell'LDID se sopravvive, `exact_decode` le altre; solo `ascii` se
  il testo e' tutto ASCII), `geometry` (opzioni `wkt_column` oppure
  `x_column`/`y_column` pronte da ripassare, da una tabella unica di nomi
  convenzionali in `driver-common` **e** dal tipo inferito, ragione
  `name_and_type`; un nome ripetuto nell'intestazione non si propone). Le
  proposte non sono mai applicate.
- `row_estimate` per layer (`null` se il formato non le dichiara): lo
  Shapefile da' il conteggio esatto della scansione d'apertura (`exact`) o,
  con `--limit`, il conteggio dell'header DBF (`header`, comprende i record
  cancellati). Le fonti `metadata` e `index` sono riservate a L-IO9 (GeoPackage,
  GeoParquet, FileGDB).
- Opzione di lettura `encoding` dello Shapefile (`utf-8`, `iso-8859-1`,
  `ascii`, `windows-1250`..`windows-1258`): la scelta di chi legge vince sul
  `.cpg` e sull'LDID -- a differenza di `--assume-crs`, perche' una codifica
  sbagliata e' visibile e la scelta nasce dall'averla vista. La decodifica
  resta esatta: un byte che la codifica scelta non decodifica e' ancora un
  errore. Un DBF con codepage ignota, `.cpg` non ammesso o testo non
  decodificabile non ferma `io.inspect`: layer con schema vuoto (i nomi sono
  cio' che non si decodifica), `status.error.error.code`
  `DBF_ENCODING_REQUIRED` (riga unica della tabella degli errori, codice
  `format`, categoria `data_mapping`), e le candidate in `proposals`.
- Codici di filo: `CRS_REQUIRED` e' ora **solo** il CRS assente che il
  chiamante puo' fornire. Fino alla 10.0.0 lo portava ogni errore `crs`: un
  `.prj` malformato, un `--assume-crs` in conflitto con l'autorita'
  dichiarata, una definizione che GEO-005 rifiuta -- casi in cui fornire un
  CRS non e' la risposta. Quelli escono `CRS_INVALID`. Chi filtrava su
  `CRS_REQUIRED` per chiedere il CRS all'utente ora riceve solo i casi in cui
  la domanda ha senso; chi lo usava come «errore CRS qualunque» deve guardare
  `category: crs`, che e' invariata.
- Rust: `plenora_io_model::proposte` (`Proposte`, `PropostaCrs`,
  `PropostaCodifica`, `PropostaGeometria`, `RigheStimate` e le ragioni come
  enum chiuse); `OpenDatasetHandle::proposte(layer)` e `righe_stimate(layer)`
  con default vuoto/`None`, inoltrati dall'adapter del budget;
  `driver_common::proposte_geometria`, `ClasseColonna`,
  `geometry_field_opzionale`. SDK Python: `Layer.proposals` (`Proposals`,
  `CrsProposal`, `DbfEncodingProposal`, `GeometryProposal`) e
  `Layer.row_estimate` (`RowEstimate`), assenti nelle buste piu' vecchie.
- Da fare nella passata di qualifica del lotto: registri (quartetto: siti
  nuovi `CrsRequired` in shp/csv/xls e `DbfEncodingUndecidable`; fallback;
  manifesto `cli-protocol-v2.json` con le chiavi `proposals` e `row_estimate`;
  fixture `qualification_i_cases.json` con `CRS_INVALID`), docset (PRODUCT.md,
  README dell'SDK), impronte, matrice di handoff rigenerata.

### L-IO8: curve FileGDB (conserva, linearizza, rifiuta)

- `ReadOptions::with_curve` seleziona la politica serializzabile `Curve`;
  `Conserva` mantiene il comportamento precedente. CLI e SDK ricevono le
  stesse politiche con `curve=conserva|linearizza|rifiuta` e
  `curve.passo_gradi` (reale finito positivo, default `4.0`). Le opzioni
  di formato esplicite prevalgono sulla politica tipizzata.
- Con il backend GDAL, `Linearizza` applica `OGR_G_GetLinearGeometry` prima
  del WKB e registra una perdita `native_curve_linearized` per geometria;
  `Rifiuta` produce un errore di formato curato, senza payload. Sono incluse
  le curve nelle geometrie composte e nelle collezioni.
- Limiti: sola lettura FileGDB; la linearizzazione e' un'approssimazione
  angolare, non una tolleranza metrica. La politica si applica alle geometrie
  lette (non alle colonne escluse dalla proiezione); `Conserva` non estende
  i tipi WKB supportati dai consumatori. Senza GDAL resta lo stub tipizzato.

### L-IO9: righe stimate dal formato

- `row_estimate` di `inspect`: GeoPackage conserva all'apertura il `COUNT(*)`
  della tabella del layer (`index`); i layer rifiutati non hanno stima.
  GeoParquet usa `num_rows` del footer gia' letto (`metadata`), FileGDB via
  GDAL usa `OGR_L_GetFeatureCount` con `bForce=0` (`metadata`), senza forzare
  scansioni: se il conteggio non e' disponibile, la stima resta assente.
- Le stime sono dell'intero layer, non del sottoinsieme richiesto; nessuna
  nuova scansione delle feature e nessuna lettura nel metodo `righe_stimate`.
- IPC resta senza stima: il footer dichiara i blocchi, non il totale delle
  righe; lo stream non ha footer. Non si leggono i batch per contarle.

### L-IO2: riconoscimento dal contenuto e registro pubblico

- `plenora_io_core::registry::riconosci` rende un descrittore statico dai
  primi byte: SQLite, PAR1, ARROW1, Shapefile, KML, GeoJSON, DXF e ZIP.
  Una tabella dichiarativa raccoglie firme, alternative ZIP e formati solo
  dal nome. XLSX si distingue dal primo nome nel local header; altrimenti
  il nome disambigua KMZ, XLSX e archivio Shapefile. CSV e' il solo ripiego.
- Scelta architetturale: registro concreto esportato dalla libreria
  `plenora-io-tools`, senza crate nuovo ne' dipendenze cicliche:
  `DriverRegistry::predefinito` e `DriverRegistry::driver_for_path`.
  Catalogo e CLI usano gli stessi costruttori e suffissi dei consumatori
  Rust. Selezione per estensione invariata, incluso il rifiuto BIFF `.xls`.
  I descrittori e le loro costanti passano al core, riusati dai driver.
- Comando locale `recognize <percorso>`: busta `plenora-io-recognize-v1`,
  descrittori `content` e `name` (null se sconosciuti). SDK Python:
  `Client.riconosci`, anche awaitable, e modello `Riconoscimento`.
  Nessuna operazione aggiunta al catalogo comune e nessuna modifica ai
  contratti esterni di plenora-contracts.
- Limiti: sonda dei primi 128 KiB nella CLI, non validazione del dataset;
  SQLite e PAR1 identificano il contenitore, non certificano GeoPackage o
  GeoParquet. ZIP senza nome discriminante o primo nome XLSX resta ignoto;
  FileGDB e' solo dal nome, IPC stream non ha una firma riconosciuta.
  CLI e metodo Python accettano un percorso di file locale.
- Prove: enumerazione delle firme, copertura di ogni driver del catalogo,
  suffissi pubblici, file convertiti da CSV e rinominati, errori locali e SDK.
  Completati tre match dei test di conformita' per `RealePositivo`, gia'
  presente nel modello, necessari al controllo clippy con tutti i target.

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

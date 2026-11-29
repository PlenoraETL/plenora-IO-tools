//! plenora-io — CLI (Fase 2A). Comandi: `catalog` (registro driver), `inspect`
//! (formato + layer + schema + CRS), `layers` (elenco layer), `read` (scan +
//! conteggio righe), `convert` (pipeline operation-atomic: valida la sorgente
//! fino a EOF prima di esporre batch al writer, poi trasferisce i `RecordBatch`
//! e pubblica atomicamente). Nessuna riproiezione: il CRS è
//! letto/scritto, mai trasformato (`PRODUCT.md § CRS`).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// Il gestore dei segnali sta in un file proprio perche' la sonda che prova
// l'uscita al secondo segnale lo compila a sua volta: vedi `segnali.rs`.
mod segnali;
use segnali::installa_gestore_dei_segnali;

// Le radici che l'artefatto porta con se': dove le librerie native trovano i
// propri dati quando il binario e' installato invece che compilato qui.
pub mod radici;

use serde_json::{json, Value};

use plenora_io_core::driver::{FormatDriver, ReadOptions, Sink, Source, WriteOptions};
use plenora_io_core::publish::PublishOutcome;
use plenora_io_core::request::{BatchTarget, ProjectionMode, ReadRequest, ReadScope};
use plenora_io_core::{Fidelity, FidelityAssessment, LossReport, WriteLayer, WritePlan};
use plenora_io_model::budget::PipelineBudget;
use plenora_io_model::contract::{DataContract, LayerContract};
use plenora_io_model::geometry::is_geometry_field;
use plenora_io_model::{
    CancellationToken, ErrorCategory, ErrorPhase, NumeroStrutturale, PlenoraIoError, PublicMessage,
};

/// Errore CLI: (exit code, documento JSON d'errore).
pub type CliResult = Result<Value, (i32, Value)>;

/// Gli identificatori di formato che --to accetta.
pub(crate) const FORMATI_AMMESSI: &str =
    "geoparquet, geojson, csv, gpkg, shp, kml, xls, dxf, filegdb, ipc";

pub(crate) const OPZIONI_AMMESSE: &str = "--source-stdin, --archive-entry, --archive-max-entries, --archive-max-bytes, --archive-max-ratio, --assume-crs, --deadline-ms, --durable, --in-opt, --layer, --limit, --max-columns, --max-geometry-components, --max-input-bytes, --max-input-entries, --max-output-bytes, --max-rows, --max-vertices, --max-wkb-cell-bytes, --format, --max-wkb-components, --max-wkb-depth, --memory-bytes, --spill-bytes, --output-expansion-ratio, --decompression-ratio, --opt, --out-opt, --output, --from, --to";

/// I tetti della diagnostica nella busta e il troncamento che li dichiara.
pub mod busta;
/// La superficie Rust pubblica: le sei operazioni del catalogo, per nome.
pub mod operazioni;
/// La superficie runtime: Runtime Binding 1.0 per le sei operazioni.
pub mod runtime;

/// Content type della serializzazione IPC effettivamente prodotta da `io.read`, ricavato dalla
/// stessa opzione del driver.
///
/// La prova `il_content_type_segue_la_serializzazione` lo confronta con
/// i byte consegnati.
fn content_type_consegnato(opzioni: &BTreeMap<String, String>) -> &'static str {
    if opzioni.get("serialization").map(String::as_str) == Some("stream") {
        driver_ipc::Serializzazione::Flusso.content_type()
    } else {
        driver_ipc::Serializzazione::File.content_type()
    }
}

/// Il content type del payload che `io.write` ha **letto**, dai suoi byte.
///
/// Il contenitore porta `ARROW1` in testa, il flusso no. Si guardano i byte e
/// non il nome per la stessa ragione per cui il driver fa lo stesso: un file
/// rinominato resta quello che e', e il descrittore deve dire che cosa e'
/// entrato, non che cosa il nome faceva sperare.
fn content_type_della_sorgente(
    sorgente: &plenora_io_core::Sorgente,
    limiti: &plenora_io_core::LimitiArchivio,
) -> &'static str {
    // Illeggibile qui vuol dire che non e' stato letto nemmeno prima, e
    // questa funzione non e' il posto in cui dirlo: il driver fallira' con il
    // proprio errore.
    match plenora_io_core::archivio::prefisso(sorgente, limiti, 6) {
        Ok(testa) if testa != b"ARROW1" => driver_ipc::Serializzazione::Flusso.content_type(),
        _ => driver_ipc::Serializzazione::File.content_type(),
    }
}

fn err_doc(code: &str, error: &PlenoraIoError) -> Value {
    busta::uscita::errore(code, error)
}

/// Un errore costruito qui, col codice d'uscita **derivato dalla categoria**.
///
/// # Perche' rende la coppia
///
/// Rendeva il solo documento, e ogni sito d'uso scriveva il proprio codice
/// d'uscita accanto: sei siti, sei numeri a mano, e tre di essi sbagliati
/// rispetto alla tabella del contratto -- `unsupported` usciva `4` dove il
/// contratto proietta `3`, e `not_found` usciva `1` dove proietta `5`.
///
/// Correggere i sei numeri avrebbe chiuso le istanze e lasciato la **classe**:
/// il settimo sito sarebbe nato con lo stesso difetto. Rendendo la coppia, il
/// codice non e' piu' una cosa che un sito puo' scrivere.
fn local_err_doc(
    situation: plenora_io_model::error_table::Situation,
    message: &PublicMessage,
) -> (i32, Value) {
    let error = situation.error_with(message);
    (
        uscita_della_categoria(error.category),
        err_doc(situation.rule().wire_code, &error),
    )
}

/// L'identificatore pubblico del componente.
///
/// La forma che `SURF-001` pretende e' `plenora-<domain>-tools`, tutta
/// minuscola. Il manifesto di protocollo scriveva `plenora-IO-tools`, che quella
/// forma non ammette, e nessuna busta lo esponeva affatto.
pub(crate) const COMPONENTE: &str = "plenora-io-tools";

/// Il `command` di una busta prodotta prima che un comando sia stato scelto.
///
/// Non e' un comando del binding, e non deve sembrarlo. Echeggiare cio' che il
/// chiamante ha scritto sarebbe peggio: metterebbe in un campo d'identita' un
/// valore che decide chi invoca.
pub const COMANDO_IGNOTO: &str = "unknown";

/// La busta comune di un esito riuscito, e l'unico posto che la costruisce.
///
/// I dati dell'operazione stanno **dentro** `result`. Prima uscivano al primo
/// livello accanto a `status` e `contract`, e un consumatore non poteva
/// distinguere un campo del protocollo da un campo del driver senza conoscerli
/// tutti e due.
#[must_use]
pub fn busta_di_successo(comando: &str, risultato: Value) -> Value {
    busta::uscita::costruisci(Some(comando), Ok(risultato))
}

/// I campi d'identita' su una busta d'errore gia' costruita.
///
/// Si aggiungono qui e non in `err_doc` perche' il comando si conosce piu'
/// tardi: `err_doc` e' chiamata anche da dentro le operazioni, che il proprio
/// nome non lo sanno.
#[must_use]
pub fn con_identita(mut documento: Value, comando: &str) -> Value {
    busta::uscita::identita(&mut documento, comando);
    busta::entro_il_tetto_dell_errore(documento, 0).0
}

/// Il codice d'uscita di una categoria, secondo CLI 2.0 §8.
///
/// # Il difetto che chiude
///
/// La proiezione era agganciata a `IoErrorCode` -- il codice **interno** -- e
/// non alla categoria, che e' l'asse che il contratto dichiara autoritativo.
/// Produceva `1` dove il contratto vuole `5`, `4` dove vuole `3`, e i valori `7`
/// e `8`, che nel contratto non esistono. L'unico ramo che coincideva era
/// `cancelled`, ed era l'unico gia' agganciato alla categoria.
///
/// Una categoria nuova senza mappatura esplicita proietta a `70` e mai a
/// successo: e' cio' che il contratto pretende, e il `match` esaustivo lo rende
/// una scelta invece che un caso.
#[must_use]
pub const fn uscita_della_categoria(categoria: ErrorCategory) -> i32 {
    match categoria {
        ErrorCategory::InvalidPlan | ErrorCategory::InvalidConfiguration => 2,
        ErrorCategory::Schema
        | ErrorCategory::DataMapping
        | ErrorCategory::Crs
        | ErrorCategory::Unsupported => 3,
        ErrorCategory::ResourceLimit => 4,
        ErrorCategory::Io
        | ErrorCategory::NotFound
        | ErrorCategory::Conflict
        | ErrorCategory::Protocol
        | ErrorCategory::Authentication
        | ErrorCategory::Authorization
        | ErrorCategory::Timeout
        | ErrorCategory::Transient => 5,
        ErrorCategory::Execution => 6,
        ErrorCategory::Internal => 70,
        ErrorCategory::Cancelled => 130,
    }
}

/// Un errore d'avvio come busta, con il codice d'uscita degli errori d'uso.
///
/// Non passa da `usage_err` perche' non e' un uso sbagliato: l'invocazione e'
/// corretta, ed e' l'ambiente a non permettere di onorarla. Il codice resta `2`
/// -- il comando non ha prodotto niente, e chi lo script-a lo tratta come gli
/// altri rifiuti che precedono il lavoro.
fn errore_di_avvio(errore: &PlenoraIoError) -> (i32, Value) {
    (
        uscita_della_categoria(errore.category),
        err_doc(
            plenora_io_model::error_table::Situation::BindingStartup
                .rule()
                .wire_code,
            errore,
        ),
    )
}

pub(crate) fn usage_err(message: &PublicMessage) -> (i32, Value) {
    local_err_doc(
        plenora_io_model::error_table::Situation::InvalidConfiguration,
        message,
    )
}

/// Mappa un `PlenoraIoError` a (exit, doc) con codici stabili.
// Usata come funzione in `map_err`/`unwrap_or_else`: la firma per valore è
// imposta dai punti di chiamata.
#[allow(clippy::needless_pass_by_value)]
fn map_err(e: plenora_io_model::PlenoraIoError) -> (i32, Value) {
    let code = plenora_io_model::error_table::wire_code(&e);
    let document = err_doc(code, &e);
    // La diagnostica interna non conforme e' sostituita da un errore
    // `internal`, e il suo codice d'uscita segue quella categoria come ogni
    // altro: prima usciva `1`, che non e' la proiezione di niente.
    let categoria = if document["error"]["code"] == "INVALID_ROW_DIAGNOSTICS" {
        ErrorCategory::Internal
    } else {
        e.category
    };
    (uscita_della_categoria(categoria), document)
}

fn combined_fidelity(read: &FidelityAssessment, write: &FidelityAssessment) -> FidelityAssessment {
    let level = match (read.level, write.level) {
        (Fidelity::Approximating, _) | (_, Fidelity::Approximating) => Fidelity::Approximating,
        (Fidelity::Conditional, _) | (_, Fidelity::Conditional) => Fidelity::Conditional,
        (Fidelity::Lossless, Fidelity::Lossless) => Fidelity::Lossless,
    };
    // `merge` e non `add_reason(code, detail)`: ricostruire ogni ragione dai due
    // campi perderebbe la posizione **e** la frase congelata del v1, quindi la
    // sezione di conversione cambierebbe byte in tutt'e due i protocolli. E le
    // due collezioni si fondono ciascuna con la propria regola: il v1 sulla
    // chiave vecchia, il v2 su quella canonica.
    let mut combined = FidelityAssessment::con_livello(level);
    combined.merge(read);
    combined.merge(write);
    combined
}

/// Il rapporto di perdita, nella forma del protocollo corrente.
///
/// Un `BudgetInsufficiente` non degrada a una busta senza diagnostica: e' un
/// errore, e la sola cosa peggiore di una diagnostica troncata e' una troncata
/// che tace.
fn loss_doc(fidelity: &FidelityAssessment, loss: &LossReport) -> Result<Value, (i32, Value)> {
    busta::documento_di_perdita(fidelity, loss).map_err(|_| budget_err())
}

/// La valutazione di fedelta', nella forma del protocollo corrente.
fn fidelity_doc(fidelity: &FidelityAssessment) -> Result<Value, (i32, Value)> {
    busta::documento_di_fedelta(fidelity).map_err(|_| budget_err())
}

/// Il budget della sezione non basta nemmeno alla dichiarazione.
fn budget_err() -> (i32, Value) {
    local_err_doc(
        plenora_io_model::error_table::Situation::BindingDiagnosticBudgetExhaustedValidate,
        &PublicMessage::Curated(
            "il budget della diagnostica non basta nemmeno alla dichiarazione di troncamento",
        ),
    )
}

// --- selezione driver per estensione --------------------------------------

/// Registro concreto condiviso dalla CLI e dai consumatori Rust.
pub mod registry;
pub use registry::DriverRegistry;

fn driver_for_path(path: &Path) -> Result<Box<dyn FormatDriver>, (i32, Value)> {
    if let Some(driver) = DriverRegistry::driver_for_path(path) {
        return Ok(driver);
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xls"))
    {
        return Err(local_err_doc(plenora_io_model::error_table::Situation::BindingXlsBinaryUnsupportedValidate,
                    &PublicMessage::Curated(
                        "capability drop esplicita: il contenitore binario BIFF .xls non e' supportato; usare .xlsx",
                    ),
                ),
            );
    }
    Err(local_err_doc(
        plenora_io_model::error_table::Situation::InvalidConfiguration,
        &PublicMessage::CuratedList(
            "estensione non riconosciuta; ammesse:",
            capability::driver_registry()
                .descriptors()
                .iter()
                .flat_map(|descriptor| descriptor.recognised_suffixes().iter().copied())
                .collect(),
        ),
    ))
}

pub(crate) mod cli;
pub use cli::{parse, Cli};

// --- rappresentazione JSON --------------------------------------------------

fn layer_json(l: &LayerContract) -> Value {
    let fields: Vec<Value> = l
        .contract
        .schema
        .fields()
        .iter()
        .map(|f| {
            json!({
                "name": f.name(),
                "type": format!("{:?}", f.data_type()),
                "nullable": f.is_nullable(),
                "metadata": f.metadata().iter().collect::<std::collections::BTreeMap<_, _>>(),
                "geometry": is_geometry_field(f),
            })
        })
        .collect();
    let geom = l.contract.geometry.as_ref().map(|g| {
        json!({
            "name": g.name,
            "crs": g.crs.id(),
            "crs_resolution": &g.crs,
            "kind": g
                .resolved_crs()
                .map_or_else(|| "Unresolved".to_owned(), |crs| format!("{:?}", crs.kind)),
        })
    });
    json!({
        "id": l.id.0,
        "name": l.name,
        "geometry": geom,
        "fields": fields,
        "metadata": l.contract.schema.metadata().iter().collect::<std::collections::BTreeMap<_, _>>(),
    })
}

/// Costruisce la pipeline di lettura dai flag della CLI.
///
/// # Errors
///
/// Un flag fuori intervallo, o limiti che non superano la validazione del
/// modello: in entrambi i casi si fallisce chiuso invece di degradare a un
/// default che l'utente non ha chiesto.
fn read_pipeline(cli: &operazioni::Richiesta) -> Result<ReadOptions, PlenoraIoError> {
    let bundle = PipelineBudget::builder()
        .limits(cli.limits)
        .cancellation(cli.cancellation.clone())
        .build()?;
    let mut opts = ReadOptions::from_read_parts(bundle.into_read_parts());
    opts.limiti_archivio = cli.archive_limits;
    Ok(opts)
}

/// Costruisce i rami convert con contesto condiviso e contatori cumulativi indipendenti. Rifiuta
/// flag fuori intervallo e limiti incoerenti.
///
/// # Errors
///
/// Un flag fuori intervallo, o limiti che non superano la validazione del
/// modello.
fn convert_pipeline(
    cli: &operazioni::Richiesta,
) -> Result<(ReadOptions, WriteOptions), PlenoraIoError> {
    let bundle = PipelineBudget::builder()
        .limits(cli.limits)
        .cancellation(cli.cancellation.clone())
        .build()?;
    let (read, write) = bundle.into_convert_parts().into_parts();
    Ok((
        {
            let mut opts = ReadOptions::from_read_parts(read);
            opts.limiti_archivio = cli.archive_limits;
            opts
        },
        WriteOptions::from_write_parts(write),
    ))
}

// Unisce due mappe di opzioni di formato preservando la precedenza
// direzionale: `direzionali` sovrascrive per chiave `comuni`, cosi' una
// stessa chiave passata come `--opt` puo' essere ridefinita da `--in-opt` o
// `--out-opt` senza dipendere dall'ordine sulla riga di comando.
fn opts_uniti(
    comuni: &BTreeMap<String, String>,
    direzionali: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut risultato = comuni.clone();
    for (chiave, valore) in direzionali {
        risultato.insert(chiave.clone(), valore.clone());
    }
    risultato
}

fn read_options(cli: &operazioni::Richiesta) -> Result<ReadOptions, PlenoraIoError> {
    // Finding #3: il budget deve riflettere i flag CLI. Fallire chiuso qui
    // preserva la semantica fail-closed dichiarata dal componente: un flag
    // fuori intervallo non deve degradare silenziosamente a un default.
    //
    // `--in-opt` entra qui, e prima non entrava. Il difetto e' emerso
    // scrivendo `plenora-io-read-input-v1`: il parser accettava `--in-opt`, il
    // testo d'uso la elencava fra le ammesse, e `read`, `inspect` e `layers` la
    // **scartavano** -- solo `convert` la univa a `--opt`. Una chiave sbagliata
    // passava in silenzio, che e' il caso peggiore: indistinguibile da una
    // applicata. Con `opts_uniti` il driver la vede, e se non la conosce
    // risponde `unsupported` come gia' fa per `--opt`.
    //
    // La precedenza e' quella dichiarata dal README e fissata da
    // `opts_uniti_preserva_precedenza_direzionale`: la direzionale sovrascrive
    // la comune, per chiave.
    let mut opzioni =
        read_pipeline(cli)?.with_format_options(opts_uniti(&cli.options, &cli.input_options));
    opzioni.assume_crs.clone_from(&cli.assume_crs);
    opzioni.row_limit = cli.limit.map(|limit| limit as u64);
    Ok(opzioni)
}

// --- comandi ----------------------------------------------------------------

pub(crate) mod capability;
pub use capability::capabilities_document;
pub(crate) use capability::{catalog_document_con, parse_capabilities, parse_catalog};

#[must_use]
pub fn cmd_catalog() -> Value {
    catalog_document_con(driver_filegdb::runtime_available())
}

fn open_source(
    cli: &operazioni::Richiesta,
) -> Result<(Box<dyn FormatDriver>, PathBuf), (i32, Value)> {
    let path = PathBuf::from(
        cli.source
            .as_ref()
            .ok_or_else(|| usage_err(&PublicMessage::Curated("manca il percorso del file")))?,
    );
    // Una voce ZIP dentro l'archivio e' un archivio annidato, prima della
    // scelta del driver: altrimenti risulterebbe un'estensione ignota.
    if cli.archive_entry.as_deref().is_some_and(|voce| {
        std::path::Path::new(voce)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    }) {
        return Err(map_err(
            plenora_io_model::error_table::Situation::NestedArchive.error(),
        ));
    }
    // Il driver lo sceglie il nome logico: la voce, se c'e', altrimenti il
    // posizionale -- anche quando i byte arrivano da stdin.
    let driver = driver_for_path(
        cli.archive_entry
            .as_deref()
            .map_or(path.as_path(), std::path::Path::new),
    )?;
    Ok((driver, path))
}

fn selected_layer_id(
    cli: &operazioni::Richiesta,
    dataset: &dyn plenora_io_core::driver::OpenDatasetHandle,
) -> Result<u32, (i32, Value)> {
    plenora_io_core::driver::select_layer(
        dataset,
        cli.layer.map(plenora_io_model::contract::LayerId),
    )
    .map(|id| id.0)
    .map_err(|error| {
        let selection_required = error.situazione
            == Some(plenora_io_model::error_table::Situation::BindingLayerSelectionRequiredPrepare);
        let mut error = map_err(error);
        if selection_required {
            error.1["error"]["details"] = json!({"objects": dataset.layers().iter().map(|layer|
                    json!({"index": layer.id.0, "status": layer_status(dataset, layer.id)})
                ).collect::<Vec<_>>()});
        }
        error
    })
}

fn layer_status(
    ds: &dyn plenora_io_core::driver::OpenDatasetHandle,
    id: plenora_io_model::contract::LayerId,
) -> Value {
    let mut status = ds.rifiuto_del_layer(id).map_or_else(
        || json!({"readable": true}),
        |error| json!({"readable": false, "error": map_err(error).1}),
    );
    if let Some(visibility) = ds
        .layers()
        .get(id.0 as usize)
        .and_then(|layer| layer.contract.schema.metadata().get("xlsx.visibility"))
    {
        status["visibility"] = json!(visibility);
    }
    status
}

/// `io.inspect`. La porta pubblica e' `operazioni::inspect`.
///
/// # Errors
///
/// La busta d'errore del contratto comune quando la sorgente non si apre, il
/// formato non si riconosce o le opzioni non sono ammesse.
pub fn cmd_inspect(cli: &Cli) -> CliResult {
    let richiesta = operazioni::Richiesta::da_cli(cli);
    esegui_inspect(&richiesta)
}

type DescrizioneAperta = (
    Box<dyn FormatDriver>,
    Box<dyn plenora_io_core::driver::OpenDatasetHandle>,
);

fn apri_descrizione(cli: &operazioni::Richiesta) -> Result<DescrizioneAperta, (i32, Value)> {
    let (driver, path) = open_source(cli)?;
    let mut ropts = read_options(cli).map_err(map_err)?;
    let ds = driver
        .open(cli_source(cli, path, &mut ropts)?, ropts)
        .map_err(map_err)?;
    Ok((driver, ds))
}

fn esegui_inspect(cli: &operazioni::Richiesta) -> CliResult {
    let (driver, ds) = apri_descrizione(cli)?;
    let fidelity = ds.fidelity_assessment();
    let layers: Vec<Value> = ds
        .layers()
        .iter()
        .map(|layer| {
            let mut value = layer_json(layer);
            value["status"] = layer_status(ds.as_ref(), layer.id);
            // L-IO3: cio' che il driver propone per un layer che non si legge
            // (CRS candidati, codifiche candidate) o che potrebbe dichiarare
            // una geometria (colonne candidate), e le righe che il formato
            // dichiara prima di leggerle. Sempre presenti: tre elenchi vuoti e
            // `null` dicono «niente da proporre, righe non dichiarate».
            value["proposals"] = json!(ds.proposte(layer.id));
            value["row_estimate"] = json!(ds.righe_stimate(layer.id));
            value
        })
        .collect();
    Ok(json!({

        // Motivo fallback: Serializzazione o diagnostica non disponibile: rappresenta esplicitamente l assenza.
        "format": serde_json::to_value(driver.descriptor()).unwrap_or(Value::Null),
        "fidelity": fidelity_doc(&fidelity)?,
        "layers": layers,
    }))
}

/// `io.layers`. La porta pubblica e' `operazioni::layers`.
///
/// # Errors
///
/// Come `cmd_inspect`: la sorgente e' lo stesso ingresso.
pub fn cmd_layers(cli: &Cli) -> CliResult {
    let richiesta = operazioni::Richiesta::da_cli(cli);
    esegui_layers(&richiesta)
}

fn esegui_layers(cli: &operazioni::Richiesta) -> CliResult {
    let (driver, ds) = apri_descrizione(cli)?;
    let fidelity = ds.fidelity_assessment();
    let layers: Vec<Value> = ds
        .layers()
        .iter()
        .map(|l| {
            json!({
                "id": l.id.0,
                "status": layer_status(ds.as_ref(), l.id),
                "name": l.name,
                "geometry_crs": l
                    .contract
                    .geometry
                    .as_ref()
                    .and_then(|g| g.crs.id().map(str::to_owned)),
                "field_count": l.contract.schema.fields().len(),
            })
        })
        .collect();
    Ok(json!({

        "format": driver.descriptor().id(),
        "fidelity": fidelity_doc(&fidelity)?,
        "layers": layers,
    }))
}

/// La richiesta di lettura, con **il** token del processo e non uno nuovo.
///
/// Il campo portava `CancellationToken::default()`, cioe' un token fresco per
/// ogni richiesta: sintatticamente valido e semanticamente inerte, perche'
/// nessuno poteva annullarlo. Il reader interrogava un canale che non aveva un
/// altro capo.
fn read_request(cli: &operazioni::Richiesta, layer_id: u32, scope: ReadScope) -> ReadRequest {
    ReadRequest {
        layer: plenora_io_model::contract::LayerId(layer_id),
        projected_fields: None,
        projection_mode: ProjectionMode::BestEffort,
        pruning_predicate: None,
        spatial_pruning_hint: None,
        scope,
        batch_target: BatchTarget::default(),
        cancellation: cli.cancellation.clone(),
    }
}

/// Il nome pubblico di un esito di pubblicazione.
///
/// Una funzione e non due `match`: erano due, uno in `convert` e uno in `read`,
/// e due `match` sullo stesso enum divergono al primo variante nuovo -- il
/// compilatore li obbliga entrambi a coprirlo, non a dargli lo stesso nome.
const fn esito_di_pubblicazione(esito: PublishOutcome) -> &'static str {
    match esito {
        PublishOutcome::Published => "published",
        PublishOutcome::PublishedButDurabilityUnconfirmed => "published_durability_unconfirmed",
    }
}

/// La forma di `io.read` che legge e **non** consegna.
///
/// Conserva il giudizio invece dei dati. Senza limite arriva a EOF; con
/// limite valida il prefisso richiesto senza esaminare la coda.
fn legge_senza_consegnare(
    cli: &operazioni::Richiesta,
    ds: &dyn plenora_io_core::driver::OpenDatasetHandle,
    driver: &dyn FormatDriver,
    contract: &LayerContract,
    layer_id: u32,
    scopo: ReadScope,
) -> CliResult {
    let mut reader = ds
        .open_layer_reader(&read_request(cli, layer_id, scopo))
        .map_err(map_err)?;
    let (mut rows, mut batches) = (0usize, 0usize);
    let mut truncated = false;
    while let Some(batch) = reader.next_batch().map_err(map_err)? {
        let remaining = cli
            .limit
            .map_or(usize::MAX, |limit| limit.saturating_sub(rows));
        if batch.num_rows() >= remaining {
            rows += remaining;
            batches += usize::from(remaining > 0);
            truncated = true;
            break;
        }
        rows += batch.num_rows();
        batches += 1;
    }
    let perdita = reader.loss_report();
    let fidelity_iniziale = ds.fidelity_assessment();
    Ok(json!({
        "format": driver.descriptor().id(),
        "fidelity": fidelity_doc(&fidelity_iniziale.clone().with_loss_report(&perdita))?,
        "loss": loss_doc(&fidelity_iniziale, &perdita)?,
        "layer": layer_json(contract),
        "rows_read": rows,
        "batches": batches,
        "truncated": truncated,
        "delivered": Value::Null,
    }))
}

/// Le combinazioni d'argomenti che `io.read` non accetta.
///
/// Estratta da `cmd_read` perche' quella funzione ha un tetto di righe, ma
/// anche perche' qui sta una cosa sola: la validazione dell'ingresso, che e'
/// esattamente cio' che `contracts/schemas/plenora-io-read-input-v1.schema.json`
/// dichiara. Le due devono rifiutare lo stesso insieme, e
/// `tests/schemi_io_read.rs` lo verifica invocando il binario sugli esempi
/// invalidi dello schema.
fn ingresso_ammissibile(cli: &operazioni::Richiesta) -> Result<(), (i32, Value)> {
    // Opzioni indirizzate a un sink che non esistera'.
    //
    // Senza `--output` non si crea nessun writer, quindi `--out-opt` e
    // `--durable` non hanno destinatario: venivano accettate e cadevano nel
    // vuoto. Con `--output` il driver le vede e rifiuta le chiavi che non
    // conosce -- il rifiuto c'era gia', mancava soltanto nel caso in cui non
    // c'e' nessuno a cui chiedere.
    //
    // E' lo stesso principio che governa `--in-opt`: un'opzione accettata e
    // senza effetto e' indistinguibile da una applicata, e chi la scrive
    // crede di aver cambiato qualcosa.
    if cli.destination.is_none() && (!cli.output_options.is_empty() || cli.durable) {
        return Err(local_err_doc(
            plenora_io_model::error_table::Situation::InvalidConfiguration,
            &PublicMessage::Curated(
                "--out-opt e --durable descrivono la destinazione, e senza \
                 --output non c'e' destinazione da descrivere. Con --output \
                 valgono, e il driver rifiuta le chiavi che non conosce.",
            ),
        ));
    }

    if cli.limit.is_some() && cli.destination.is_some() {
        return Err(local_err_doc(
            plenora_io_model::error_table::Situation::InvalidConfiguration,
            &PublicMessage::Curated(
                "--limit e --output insieme non sono ammessi: io.read non \
                 consegna dataset parziali, e le due semantiche possibili del \
                 totale sono incompatibili. La scelta e' scritta in \
                 plenora-io-read-input-v1. Senza --output il limite vale, e la \
                 lettura riporta quante righe ha visto.",
            ),
        ));
    }

    Ok(())
}

/// Risolve il formato esplicitamente nominato fra gli id del catalogo. Non deduce il formato
/// dall’estensione del percorso per le operazioni che richiedono un formato esplicito.
fn driver_per_formato(id: &str) -> Result<Box<dyn FormatDriver>, (i32, Value)> {
    let driver: Box<dyn FormatDriver> = match id {
        "geoparquet" => Box::new(driver_geoparquet::GeoParquetDriver),
        "geojson" => Box::new(driver_geojson::GeoJsonDriver),
        "csv" => Box::new(driver_csv::CsvDriver),
        "gpkg" => Box::new(driver_gpkg::GpkgDriver),
        "shp" => Box::new(driver_shp::ShpDriver),
        "kml" | "kmz" => Box::new(driver_kml::KmlDriver),
        "xls" => Box::new(driver_xls::XlsDriver),
        "dxf" => Box::new(driver_dxf::DxfDriver),
        "filegdb" => Box::new(driver_filegdb::FileGdbDriver),
        "ipc" => Box::new(driver_ipc::IpcDriver),
        // Legato a `_`: il nome arriva da argv e non entra nel messaggio, che
        // porta invece l'elenco chiuso di cio' che si puo' chiedere.
        _ => {
            return Err(local_err_doc(
                plenora_io_model::error_table::Situation::InvalidConfiguration,
                &PublicMessage::CuratedPair(
                    "formato non riconosciuto; gli identificatori sono quelli di \
                     io.catalog:",
                    FORMATI_AMMESSI,
                ),
            ))
        }
    };
    Ok(driver)
}

/// I layer dell'ingresso che vanno pubblicati.
///
/// `None` significa **tutti**, e non e' incoerente con `io.read`, dove
/// l'assenza di `--layer` significa «il solo»: li' si legge un layer e
/// sceglierne uno implicitamente sarebbe arbitrario, qui si pubblica un
/// dataset e pubblicarlo intero e' il caso normale.
fn strati_da_pubblicare(
    disponibili: &[LayerContract],
    scelto: Option<u32>,
) -> Result<Vec<LayerContract>, (i32, Value)> {
    let Some(id) = scelto else {
        return Ok(disponibili.to_vec());
    };
    disponibili
        .iter()
        .find(|l| l.id.0 == id)
        .cloned()
        .map(|l| vec![l])
        .ok_or_else(|| {
            local_err_doc(
                plenora_io_model::error_table::Situation::MissingLayer,
                &PublicMessage::Curated("il layer richiesto non esiste nell'ingresso"),
            )
        })
}

/// Il piano di scrittura: un layer del sink per ciascun layer selezionato,
/// nello stesso ordine, perche' e' l'ordine su cui `trasferisci_layer` indicizza.
///
/// Accanto al piano, per ogni layer, la conversione EWKB -> WKB ISO quando il
/// contratto dichiara `ewkb` e il sink non lo scrive
/// (`plenora_io_core::ewkb`): il layer si pianifica gia' WKB, e i batch si
/// convertono in `trasferisci_layer`. Un SRID che il CRS non rappresenta e'
/// un rifiuto qui, prima di creare la destinazione.
///
/// Propaga il contratto geometria (id CRS + WKT) ai writer che ne hanno
/// bisogno (gpkg srs, shp .prj); i writer che rilevano la geometria dallo
/// schema lo ignorano.
fn piano_di_scrittura(
    selezionati: &[LayerContract],
    sink: &plenora_io_core::FormatDescriptor,
    limiti: plenora_io_model::limits::WkbLimits,
) -> Result<plenora_io_core::ewkb::PreparedWrite, PlenoraIoError> {
    let original = WritePlan {
        layers: selezionati
            .iter()
            .map(|layer| WriteLayer {
                name: layer.name.clone(),
                contract: layer.contract.clone(),
            })
            .collect(),
    };
    plenora_io_core::ewkb::PreparedWrite::new(&original, sink, limiti)
}

fn map_write_err(
    cli: &operazioni::Richiesta,
    error: plenora_io_model::PlenoraIoError,
) -> (i32, Value) {
    let output_read = error.category == ErrorCategory::ResourceLimit
        && error.phase == plenora_io_model::ErrorPhase::Read
        && error.situazione
            == Some(plenora_io_model::error_table::Situation::QuotaExceeded(
                plenora_io_model::quota::Quota::OutputBytes,
            ));
    let (code, mut document) = crate::map_err(error);
    if output_read {
        let error = &mut document["error"];
        error["phase"] = json!("write");
        if error.get("details").is_none() {
            error["details"] = json!({});
        }
        error["details"]["quota"] = json!("max_output_bytes");
        error["details"]["limit"] = json!(cli.limits.max_output_bytes());
    }
    (code, document)
}

/// `io.write` pubblica un dataset Arrow nel formato nominato, con fedeltà di ingresso e scrittura
/// distinte e giudizio combinato.
///
/// Restituisce la busta d’errore comune per formato assente o fuori
/// catalogo e rifiuti del sink.
///
/// # Errors
///
/// La busta d'errore del contratto comune. Fra i casi propri: `CLI_USAGE`
/// per un `--to` fuori dal catalogo, l'errore d'uso senza `--to`, e i rifiuti
/// di capacita' del formato di destinazione.
pub fn cmd_write(cli: &Cli) -> CliResult {
    let mut richiesta = operazioni::Richiesta::da_cli(cli);
    richiesta.destination = cli.positionals.get(1).map(PathBuf::from);
    esegui_write(&richiesta)
}

fn esegui_write(cli: &operazioni::Richiesta) -> CliResult {
    let map_err = |error| map_write_err(cli, error);
    if cli.source.is_none() || cli.destination.is_none() {
        return Err(usage_err(&PublicMessage::Curated(
            "write richiede <ingresso.arrow> <destinazione> --to <formato>",
        )));
    }
    let Some(formato) = cli.target_format.as_deref() else {
        // Un default qui sarebbe la scelta implicita che il profilo vieta:
        // meglio un rifiuto che nomina la mancanza.
        return Err(usage_err(&PublicMessage::Curated(
            "write richiede --to <formato>: il formato del sink e' esplicito, \
             e non si deduce dall'estensione della destinazione",
        )));
    };

    let in_path = cli
        .source
        .clone()
        .ok_or_else(|| usage_err(&PublicMessage::Curated("manca il percorso del file")))?;
    // Letto **prima** che la sorgente vada al lettore: il content type del
    // payload si misura sui byte d'ingresso -- file, stdin o voce d'archivio,
    // mai il posizionale quando e' solo un nome logico.
    let content_type_ingresso =
        content_type_della_sorgente(&cli_sorgente(cli, in_path.clone())?, &cli.archive_limits);
    let sorgente = driver_ipc::IpcDriver;
    let sink = driver_per_formato(formato)?;

    let (mut ropts, wopts) = convert_pipeline(cli).map_err(map_err)?;
    ropts.assume_crs.clone_from(&cli.assume_crs);
    ropts.format_options = opts_uniti(&cli.options, &cli.input_options);
    let ds = sorgente
        .open(cli_source(cli, in_path, &mut ropts)?, ropts)
        .map_err(map_err)?;

    let selezionati =
        strati_da_pubblicare(ds.layers(), Some(selected_layer_id(cli, ds.as_ref())?))?;
    let (pubblicato, rapporti, righe_totali, perdita_in_ingresso) = pubblica_selezione(
        cli,
        ds.as_ref(),
        &selezionati,
        sink.as_ref(),
        wopts,
        LossReport::default(),
        (
            &map_err,
            || plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read),
            "numero di layer non rappresentabile",
        ),
    )?;
    let [ingresso, scrittura, complessiva, perdita_ingresso, perdita_scrittura] =
        diagnostiche_trasferimento(
            ds.as_ref(),
            &pubblicato,
            &perdita_in_ingresso,
            [
                "input_fidelity",
                "write_fidelity",
                "fidelity",
                "input_loss",
                "write_loss",
            ],
        )?;

    Ok(json!({
        "format": sink.descriptor().id(),
        "input": {
            "content_type": content_type_ingresso,
            "interchange_contract": "plenora-arrow-interchange-v1",
        },
        "layers": rapporti,
        "rows_written": righe_totali,
        "bytes_written": pubblicato.bytes,
        "publish_outcome": esito_di_pubblicazione(pubblicato.outcome),
        "fidelity": complessiva,
        "input_fidelity": ingresso,
        "write_fidelity": scrittura,
        "input_loss": perdita_ingresso,
        "write_loss": perdita_scrittura,
    }))
}

/// `io.read` legge, conta e riporta la fedeltà; con `--output` consegna anche il dataset Arrow e ne
/// descrive content type, byte e percorso in `delivered`.
///
/// Restituisce la busta comune, inclusi
/// `LIMIT_WITH_DELIVERY`, `SINK_OPTIONS_WITHOUT_SINK` e rifiuti del sink Arrow.
///
/// # Errors
///
/// La busta d'errore del contratto comune. Fra i casi propri di questa
/// operazione: `LIMIT_WITH_DELIVERY` quando il limite accompagna la consegna,
/// `SINK_OPTIONS_WITHOUT_SINK` quando le opzioni del sink arrivano senza
/// destinazione, e i rifiuti di capacita' del sink Arrow.
pub fn cmd_read(cli: &Cli) -> CliResult {
    let richiesta = operazioni::Richiesta::da_cli(cli);
    esegui_read(&richiesta)
}

fn esegui_read(cli: &operazioni::Richiesta) -> CliResult {
    let (driver, path) = open_source(cli)?;
    let mut ropts = read_options(cli).map_err(map_err)?;
    let ds = driver
        .open_selected(
            cli_source(cli, path, &mut ropts)?,
            ropts,
            cli.layer.map(plenora_io_model::contract::LayerId),
        )
        .map_err(map_err)?;
    let layer_id = selected_layer_id(cli, ds.as_ref())?;
    let contract = ds
        .layers()
        .iter()
        .find(|l| l.id.0 == layer_id)
        .ok_or_else(|| {
            local_err_doc(
                plenora_io_model::error_table::Situation::MissingLayer,
                &PublicMessage::CuratedWith(
                    "layer inesistente all'indice",
                    NumeroStrutturale::Indice(u64::from(layer_id)),
                ),
            )
        })?
        .clone();
    // Un layer rifiutato si rifiuta prima di preparare il sink: il rifiuto
    // che esce e' il suo, non quello di un writer che ne vede il contratto.
    if let Some(rifiuto) = ds.rifiuto_del_layer(contract.id) {
        return Err(map_err(rifiuto));
    }

    let scopo = cli.limit.map_or(ReadScope::Complete, |limit| {
        ReadScope::AcceptedRows(limit as u64)
    });

    // `--limit` con `--output`: rifiutato per **scelta scritta**, non per
    // obbligo del contratto e non per comodita' del writer.
    //
    // # Che cosa il contratto lasciava a noi
    //
    // Nessun requisito di `plenora-contracts@453c8d1` vieta una consegna
    // parziale. `SURF-014` vieta di **riportare** un esito parziale come
    // successo pieno -- e la busta lo riporta gia' con `truncated` --, mentre
    // `PUBLIC-SURFACES-1.0 §9` punto 5 delega «success, partial and failure
    // semantics» alla specifica dell'operazione. Quella specifica e' nostra:
    // `contracts/schemas/plenora-io-read-input-v1.schema.json`, dove la
    // decisione e' scritta per esteso.
    //
    // # La decisione, e perche' non e' il writer a dettarla
    //
    // `declare_input_total` vuole la cardinalita' esatta, ma un vincolo di
    // implementazione e' una ragione per progettare la semantica, non per
    // negarla. La ragione sta in **questo** contratto d'uscita, che ha un
    // totale solo. Con un totale solo le due letture si escludono:
    //
    // * «il totale e' quello della sorgente e ne consegno N» conserva il
    //   denominatore delle diagnostiche di riga, e consegna un dataset che non
    //   gli corrisponde: chi lo rilegge conta N righe mentre il documento ne
    //   dichiara di piu';
    // * «il totale e' N» rende coerente il file e cancella l'informazione su
    //   quanto e' rimasto indietro -- che e' precisamente cio' per cui il
    //   limite era stato chiesto.
    //
    // Non e' una proprieta' del problema: e' una proprieta' della forma che
    // abbiamo scelto. Un contratto che rappresentasse **separatamente** le
    // righe della sorgente e quelle consegnate direbbe entrambe le cose senza
    // che nessuna cancelli l'altra, e allora una consegna parziale sarebbe
    // esprimibile. Rifiutare adesso non chiude quella porta: la tiene, perche'
    // un rifiuto si toglie mentre una semantica gia' consegnata no.
    //
    // «Le prime N righe come dataset» resta intanto un'operazione legittima e
    // **diversa**: e' una proiezione, non una lettura limitata. Fino ad allora
    // `limit` governa quante righe si **leggono**, non quante se ne
    // consegnano.
    ingresso_ammissibile(cli)?;

    let Some(uscita) = cli.destination.clone() else {
        return legge_senza_consegnare(
            cli,
            ds.as_ref(),
            driver.as_ref(),
            &contract,
            layer_id,
            scopo,
        );
    };

    // La consegna. Il sink e' **sempre** Arrow IPC: `io.read` consegna un
    // dataset Arrow, e lasciare che l'estensione scegliesse il formato avrebbe
    // reso `read` un secondo `convert` con un nome diverso.
    let sink = driver_ipc::IpcDriver;
    let piano = WritePlan {
        layers: vec![WriteLayer {
            name: contract.name.clone(),
            contract: DataContract {
                schema: contract.contract.schema.clone(),
                geometry: contract.contract.geometry.clone(),
            },
        }],
    };
    // Le quote vengono dal budget unificato, come per `convert`: costruirne un
    // altro qui darebbe a `read` limiti diversi da quelli che il chiamante ha
    // chiesto.
    let (_, mut wopts) = convert_pipeline(cli).map_err(map_err)?;
    wopts.durable = cli.durable;
    wopts.format_options = opts_uniti(&cli.options, &cli.output_options);
    let mut writer = sink
        .create(Sink::Path(uscita.clone()), &piano, &wopts)
        .map_err(map_err)?;

    let mut reader = ds
        .open_layer_reader(&read_request(cli, layer_id, scopo))
        .map_err(map_err)?;
    // Il sink di `read` e' Arrow IPC, che scrive EWKB: niente da convertire.
    let (rows, batches) = trasferisci_layer(
        reader.as_mut(),
        writer.as_mut(),
        plenora_io_model::contract::LayerId(0),
        None,
    )
    .map_err(map_err)?;
    let perdita = reader.loss_report();
    let pubblicato = writer.finish().map_err(map_err)?;

    // La fedelta' della **lettura**, non della conversione.
    //
    // `io.read` legge: cio' che il sink IPC potrebbe perdere non e' una perdita
    // di questa operazione, ed e' anche il caso che non si presenta -- Arrow e'
    // la rappresentazione, non una traduzione. Riportare una fedelta' combinata
    // attribuirebbe alla lettura qualcosa che la lettura non ha fatto.
    let fidelity_iniziale = ds.fidelity_assessment();
    let fedelta = fidelity_iniziale.clone().with_loss_report(&perdita);
    // I byte del file consegnato. `map_or` e non `map().unwrap_or()`: la
    // seconda forma costruisce un `Result` intermedio per buttarlo via.
    let byte = std::fs::metadata(&uscita).map_or(0, |m| m.len());

    Ok(json!({
        "format": driver.descriptor().id(),
        "fidelity": fidelity_doc(&fedelta)?,
        "loss": loss_doc(&fidelity_iniziale, &perdita)?,
        "layer": layer_json(&contract),
        "rows_read": rows,
        "batches": batches,
        "truncated": false,
        "delivered": {
            "content_type": content_type_consegnato(&cli.output_options),
            "interchange_contract": "plenora-arrow-interchange-v1",
            "bytes_written": byte,
            "publish_outcome": esito_di_pubblicazione(pubblicato.outcome),
        },
    }))
}

// Preparazione e trasferimento comuni; i chiamanti conservano selezione e rifiuti.
type TrasferimentoPubblicato = (plenora_io_core::Published, Vec<Value>, usize, LossReport);

fn pubblica_selezione(
    cli: &operazioni::Richiesta,
    ds: &dyn plenora_io_core::driver::OpenDatasetHandle,
    selezionati: &[LayerContract],
    sink: &dyn FormatDriver,
    mut wopts: WriteOptions,
    mut perdita_in_ingresso: LossReport,
    failure: ErroriTrasferimento<'_>,
) -> Result<TrasferimentoPubblicato, (i32, Value)> {
    let map_err = failure.0;
    let out_path = cli
        .destination
        .clone()
        .ok_or_else(|| usage_err(&PublicMessage::Curated("manca la destinazione")))?;
    let plenora_io_core::ewkb::PreparedWrite {
        plan: piano,
        conversions: conversioni,
        properties,
    } = piano_di_scrittura(selezionati, sink.descriptor(), wopts.wkb_limits()).map_err(map_err)?;
    wopts = wopts.with_property_plans(properties);
    wopts.durable = cli.durable;
    wopts.format_options = opts_uniti(&cli.options, &cli.output_options);
    let mut writer = sink
        .create(Sink::Path(out_path), &piano, &wopts)
        .map_err(map_err)?;

    let mut righe_totali = 0usize;

    let mut rapporti = Vec::new();
    for (indice, strato) in selezionati.iter().enumerate() {
        let mut reader = ds
            .open_layer_reader(&read_request(cli, strato.id.0, ReadScope::Complete))
            .map_err(map_err)?;
        let sink_layer =
            plenora_io_model::contract::LayerId(u32::try_from(indice).map_err(|_| {
                map_err(PlenoraIoError::limite_redatto(&PublicMessage::Curated(
                    failure.2,
                )))
            })?);
        let (righe, batch) = trasferisci_layer(
            reader.as_mut(),
            writer.as_mut(),
            sink_layer,
            conversioni[indice].as_ref(),
        )
        .map_err(map_err)?;
        perdita_in_ingresso.merge(&reader.loss_report());
        righe_totali = righe_totali
            .checked_add(righe)
            .ok_or_else(|| map_err((failure.1)()))?;
        rapporti.push(json!({"name": strato.name, "rows": righe, "batches": batch}));
    }
    let pubblicato = writer.finish().map_err(map_err)?;
    Ok((pubblicato, rapporti, righe_totali, perdita_in_ingresso))
}

type ErroriTrasferimento<'a> = (
    &'a dyn Fn(PlenoraIoError) -> (i32, Value),
    fn() -> PlenoraIoError,
    &'static str,
);

fn diagnostiche_trasferimento(
    ds: &dyn plenora_io_core::driver::OpenDatasetHandle,
    pubblicato: &plenora_io_core::Published,
    perdita: &LossReport,
    nomi: [&str; 5],
) -> Result<[Value; 5], (i32, Value)> {
    let ingresso = ds.fidelity_assessment().with_loss_report(perdita);
    let combinata = combined_fidelity(&ingresso, &pubblicato.fidelity);
    let documenti = [
        fidelity_doc(&ingresso)?,
        fidelity_doc(&pubblicato.fidelity)?,
        fidelity_doc(&combinata)?,
        loss_doc(&ingresso, perdita)?,
        loss_doc(&pubblicato.fidelity, &pubblicato.loss)?,
    ];
    busta::diagnostica_entro_il_totale(&std::array::from_fn::<_, 5, _>(|i| {
        (nomi[i], &documenti[i])
    }))
    .map_err(|_| budget_err())?;
    Ok(documenti)
}

/// Trasferisce un layer custodendo un solo batch: il primo `next_batch` completa la verifica
/// operation-atomic, poi `accepted_total` alimenta `declare_input_total` prima di ogni write.
/// Rilascia il batch scritto prima della lettura successiva e fallisce per totale assente, overflow
/// o errore del reader/writer senza riaccumulare il layer.
///
/// # Errors
///
/// Se il reader non sa dichiarare il totale accettato, se un conteggio
/// trabocca, o se lettura e scrittura falliscono.
fn trasferisci_layer(
    reader: &mut dyn plenora_io_core::driver::LayerReader,
    writer: &mut dyn plenora_io_core::driver::FormatWriter,
    sink_layer: plenora_io_model::contract::LayerId,
    conversione: Option<&plenora_io_core::ewkb::DaEwkbAWkb>,
) -> Result<(usize, usize), PlenoraIoError> {
    let mut corrente = reader.next_batch()?;
    let input_total = reader.accepted_total().ok_or_else(|| {
        PlenoraIoError::contratto_redatto(&PublicMessage::Curated(
            "il reader non dichiara la cardinalita' accettata: conversione rifiutata",
        ))
    })?;
    writer.declare_input_total(sink_layer, input_total)?;
    let (mut rows, mut batches) = (0usize, 0usize);
    while let Some(batch) = corrente.take() {
        rows = rows.checked_add(batch.num_rows()).ok_or_else(|| {
            plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
        })?;
        batches = batches.checked_add(1).ok_or_else(|| {
            PlenoraIoError::limite_redatto(&PublicMessage::Curated(
                "overflow nel conteggio batch CLI",
            ))
        })?;
        match conversione {
            Some(conversione) => {
                writer.write_to_layer(sink_layer, &conversione.converti(&batch)?)?;
            }
            None => writer.write_to_layer(sink_layer, &batch)?,
        }
        // Rilascio esplicito prima della lettura successiva: senza di esso il
        // picco sarebbe di due batch, e la sonda dell'alternanza resterebbe
        // verde su un codice che occupa il doppio.
        drop(batch);
        corrente = reader.next_batch()?;
    }
    Ok((rows, batches))
}

// La pipeline di conversione è operation-atomic: apertura, validazione fino a
// EOF, trasferimento batch e pubblicazione devono restare in un'unica sequenza
// leggibile, con i fallimenti nell'ordine esatto in cui la CLI li espone.
/// # Errors
///
/// La busta d'errore del contratto comune. Fra i casi propri: l'errore d'uso
/// senza i due formati espliciti, `CLI_USAGE` per un identificatore fuori
/// dal catalogo, e i rifiuti di capacita' dei due formati.
pub fn cmd_convert(cli: &Cli) -> CliResult {
    let mut richiesta = operazioni::Richiesta::da_cli(cli);
    richiesta.destination = cli.positionals.get(1).map(PathBuf::from);
    esegui_convert(&richiesta)
}

#[allow(clippy::too_many_lines)] // Ordine dei rifiuti della pipeline atomica.
fn esegui_convert(cli: &operazioni::Richiesta) -> CliResult {
    if cli.source.is_none() || cli.destination.is_none() {
        return Err(usage_err(&PublicMessage::Curated(
            "convert richiede <ingresso> <uscita> --from <formato> --to <formato>",
        )));
    }
    // I due formati sono **nominati**, e dalla 4.0.0 non si deducono piu' dalle
    // estensioni.
    //
    // # Che cosa cambia per chi invocava `convert` prima
    //
    // Ogni invocazione esistente li omette, quindi ogni invocazione esistente
    // va aggiornata: e' una rottura, ed e' dichiarata in `docs/INSTALL.md`
    // insieme alla tabella di corrispondenza fra estensioni e identificatori.
    // Non c'e' un periodo di grazia in cui l'assenza continui a dedurre: un
    // default che sopravvive alla deprecazione e' la deprecazione che non
    // avviene.
    //
    // # Perche' si rompe invece di dedurre
    //
    // Il catalogo comune descrive `io.convert` come operazione «between
    // **explicit** formats», e il profilo io-tools vieta di scegliere il
    // comportamento specifico di un formato analizzando l'estensione quando
    // l'operazione richiede un formato esplicito. Dedurre era comodo e diceva
    // una cosa falsa: che `.json` significhi GeoJSON, che un percorso senza
    // estensione non abbia formato, e che il nome di un file sia un contratto.
    let (Some(nome_ingresso), Some(nome_uscita)) =
        (cli.source_format.as_deref(), cli.target_format.as_deref())
    else {
        return Err(usage_err(&PublicMessage::Curated(
            "convert richiede --from <formato> e --to <formato>: i due formati \
             sono espliciti e non si deducono dalle estensioni. Gli \
             identificatori sono quelli di io.catalog",
        )));
    };
    let in_path = cli
        .source
        .clone()
        .ok_or_else(|| usage_err(&PublicMessage::Curated("manca il percorso del file")))?;
    let src = driver_per_formato(nome_ingresso)?;
    let dst = driver_per_formato(nome_uscita)?;
    // Finding #3 (follow-up review 2026-08-15): reader e writer devono avere
    // budget INDIPENDENTI. Condividere lo stesso `ResourceBudget` fa
    // consumare la quota `Rows`/`OutputBytes`/`GeometryComponents` due
    // volte per la stessa riga, quindi una conversione di R righe
    // esaurirebbe un budget da R (una `--max-rows R` fallirebbe intorno a
    // R/2 righe effettive). Il helper e' esposto come punto unico cosi'
    // che il test lo eserciti direttamente: qualunque futura tentazione di
    // riusare un solo budget deve passare da qui.
    // I due rami escono dalle stesse parti, quindi condividono il context:
    // contatori indipendenti, memoria e spill contati una volta sola, e il
    // writer vede l'input osservato dal reader (INV-6).
    let (mut ropts, wopts) = convert_pipeline(cli).map_err(map_err)?;
    ropts.assume_crs.clone_from(&cli.assume_crs);
    // Finding #11 della review 2026-08-15: `--opt` era accettato dal parser
    // ma non consumato da `convert`. Ora `--opt` fa da base comune per
    // ingresso e uscita; `--in-opt` (e `--out-opt`) sovrascrivono per chiave
    // la stessa opzione, come dichiarato dal README.
    ropts.format_options = opts_uniti(&cli.options, &cli.input_options);
    let ds = src
        .open_selected(
            cli_source(cli, in_path, &mut ropts)?,
            ropts,
            cli.layer.map(plenora_io_model::contract::LayerId),
        )
        .map_err(map_err)?;

    let selected = if cli.layer.is_none()
        && ds.explicit_layer().is_none()
        && ds.default_layer().is_none()
        && dst.descriptor().multi_layer()
    {
        let layers: Vec<_> = ds
            .layers()
            .iter()
            .filter(|layer| ds.rifiuto_del_layer(layer.id).is_none())
            .cloned()
            .collect();
        if layers.is_empty() {
            selected_layer_id(cli, ds.as_ref())?;
        }
        layers
    } else {
        strati_da_pubblicare(ds.layers(), Some(selected_layer_id(cli, ds.as_ref())?))?
    };

    // Un layer rifiutato si rifiuta prima di preparare il sink, come in
    // `io.read`: il rifiuto che esce e' il suo.
    if let Some(rifiuto) = selected
        .iter()
        .find_map(|layer| ds.rifiuto_del_layer(layer.id))
    {
        return Err(map_err(rifiuto));
    }
    let mut read_loss = LossReport::default();
    if cli.layer.is_none()
        && ds.explicit_layer().is_none()
        && ds.default_layer().is_none()
        && dst.descriptor().multi_layer()
    {
        for layer in ds.layers() {
            if let Some(reason) = ds.rifiuto_del_layer(layer.id) {
                read_loss.record("source_object_not_readable", 1);
                read_loss.add_example(plenora_io_core::loss::LossExample {
                    category: "source_object_not_readable".to_owned(),
                    posizione: plenora_io_core::loss::Posizione {
                        layer_index: Some(u64::from(layer.id.0)),
                        field_index: None,
                        type_class: None,
                    },
                    context: format!("{:?}: {:?}", reason.code, reason.capability_reason),
                });
            }
        }
    }
    let (published, layer_reports, total_rows, read_loss) = pubblica_selezione(
        cli,
        ds.as_ref(),
        &selected,
        dst.as_ref(),
        wopts,
        read_loss,
        (
            &map_err,
            || {
                PlenoraIoError::limite_redatto(&PublicMessage::Curated(
                    "overflow nel conteggio totale righe CLI",
                ))
            },
            "numero di layer sorgente non rappresentabile",
        ),
    )?;
    let outcome = esito_di_pubblicazione(published.outcome);
    let [lettura, scrittura, conversione, perdita_in_lettura, perdita_in_scrittura] =
        diagnostiche_trasferimento(
            ds.as_ref(),
            &published,
            &read_loss,
            [
                "read_fidelity",
                "write_fidelity",
                "conversion_fidelity",
                "read_loss",
                "write_loss",
            ],
        )?;
    Ok(json!({

        "from": src.descriptor().id(),
        "to": dst.descriptor().id(),
        "layers": layer_reports,
        "total_rows": total_rows,
        "bytes_written": published.bytes,
        "publish_outcome": outcome,
        "read_fidelity": lettura,
        "write_fidelity": scrittura,
        "conversion_fidelity": conversione,
        "read_loss": perdita_in_lettura,
        "write_loss": perdita_in_scrittura,
    }))
}

/// `parse`, piu' il legame con il token del processo.
///
/// Sta separata da `parse` perche' `parse` e' la funzione che le sonde
/// esercitano, e non deve dipendere da uno stato di processo per essere
/// verificabile.
/// Come `parse`, ma lega il token di cancellazione agli argomenti.
///
/// # Errors
///
/// Gli stessi di `parse`: un argomento che manca, si ripete o non e' del tipo
/// atteso.
pub fn parse_legato(
    args: &[String],
    cancellazione: &CancellationToken,
) -> Result<Cli, (i32, Value)> {
    let mut cli = parse(args)?;
    cli.cancellazione = cancellazione.clone();
    Ok(cli)
}

/// Il selettore esplicito del modo macchina, e il suo unico valore.
///
/// CLI 2.0 vuole che il modo JSON si scelga, e che non lo scelga un
/// orchestratore per implicito. Accettarlo su ogni comando costa una riga e
/// toglie l'ambiguita': senza, un consumatore non puo' dichiarare che cosa si
/// aspetta.
pub(crate) const FLAG_FORMATO: &str = "--format";
pub(crate) const FORMATO_JSON: &str = "json";

/// L'esito di un comando: il nome canonico e il documento, o l'errore.
///
/// Il nome viaggia con l'esito perche' la busta lo richiede e chi costruisce il
/// corpo non lo sa: `cmd_inspect` produce il proprio `result`, non la propria
/// identita'.
pub type EsitoDelComando = (&'static str, CliResult);

/// Il testo di `--help`.
///
/// Descrive **soltanto** i comandi compilati in questo binario. `catalog` dice
/// che cosa c'e' davvero -- i driver e le capability della build -- e resta la
/// via per saperlo con precisione; qui si elencano i comandi, non le capacita'.
pub const AIUTO: &str = "\
plenora-io — lettura, scrittura e conversione di dataset esterni.

USO
    plenora-io <comando> [argomenti] [--format json]

COMANDI
    capabilities       le operazioni che questo binario espone, e quali no
    catalog            i formati e le capability di questo binario
    inspect SORGENTE   formato, layer, schemi e fedelta' dichiarati
    layers SORGENTE    i layer indirizzabili della sorgente
    read SORGENTE      legge un layer e riporta fedelta' e conteggi
    write IN OUT --to F  pubblica un dataset Arrow nel formato F
    convert IN OUT --from F --to G   converte fra due formati espliciti

SCOPERTA
    --help, -h         questo testo; anche <comando> --help
    recognize <percorso>  formato dai primi byte e dal nome
    --version, -V      la versione del componente, nella busta comune

Ogni comando emette un documento JSON su stdout e niente su stderr. Il codice
d'uscita e' la proiezione della categoria d'errore: 0 riuscito, 2 configurazione
non valida, 3 schema, mappatura, CRS o non supportato, 4 limite di risorse, 5
I/O e famiglia, 6 esecuzione, 70 interno, 130 annullato.
";

pub fn run() -> EsitoDelComando {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Il gestore si installa **prima** del dispatch, non dentro il comando: un
    // Ctrl+C battuto mentre la sorgente si apre deve trovare il token gia'
    // armato.
    //
    // Se non si installa, il comando non parte: la ragione sta su
    // `RIFIUTO_SEGNALI`, e in breve e' che un avviso testuale finirebbe davanti
    // alla busta e romperebbe il contratto di `stderr`.
    let cancellazione = match installa_gestore_dei_segnali() {
        Ok(token) => token,
        Err(errore) => return (COMANDO_IGNOTO, Err(errore_di_avvio(&errore))),
    };
    esegui_con_ingresso(&args, &cancellazione, Ingresso::Stdin)
}

/// Il dispatch della CLI su argomenti dati, con un token di cancellazione dato.
///
/// E' cio' che `run` fa dopo aver letto `argv` e installato il gestore dei
/// segnali: separato perche' lo SDK Python lo esegue **nel processo** -- il
/// modulo nativo della wheel -- dove `argv` non e' quello del processo e i
/// segnali li governa l'interprete. Le due vie chiamano questa funzione, e
/// rendono quindi lo stesso esito per gli stessi argomenti.
pub fn esegui(args: &[String], cancellazione: &CancellationToken) -> EsitoDelComando {
    esegui_con_ingresso(args, cancellazione, Ingresso::Nessuno)
}

/// Come [`esegui`], con l'ingresso di `--source-stdin`: lo stdin per il
/// binario, i byte in memoria per il modulo nativo dello SDK.
pub fn esegui_con_ingresso(
    args: &[String],
    cancellazione: &CancellationToken,
    ingresso: Ingresso,
) -> EsitoDelComando {
    if args.len() >= 2
        && matches!(
            args[0].as_str(),
            "catalog"
                | "capabilities"
                | "read"
                | "write"
                | "convert"
                | "inspect"
                | "layers"
                | "archive-list"
                | "recognize"
        )
        && args[1..]
            .iter()
            .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        return ("help", Ok(Value::Null));
    }
    if let Some(
        nome @ ("inspect" | "layers" | "read" | "write" | "convert" | "archive-list" | "recognize"),
    ) = args.first().map(String::as_str)
    {
        let mut cli = match parse_legato(&args[1..], cancellazione) {
            Ok(cli) => cli,
            Err(errore) => return (nome_canonico(nome), Err(errore)),
        };
        if let Err(error) =
            cli::validate_command(nome, &cli).and_then(|()| carica_ingresso(&mut cli, ingresso))
        {
            return (nome_canonico(nome), Err(error));
        }
        let esito = match nome {
            "archive-list" => cmd_archive_list(&cli),
            "recognize" => cmd_recognize(&cli),
            "inspect" => cmd_inspect(&cli),
            "layers" => cmd_layers(&cli),
            "read" => cmd_read(&cli),
            "write" => cmd_write(&cli),
            _ => cmd_convert(&cli),
        };
        return (nome_canonico(nome), esito);
    }

    if args.first().map(String::as_str) == Some("catalog") {
        return ("catalog", parse_catalog(&args[1..]).map(|()| cmd_catalog()));
    }

    if args.first().map(String::as_str) == Some("capabilities") {
        return (
            "capabilities",
            parse_capabilities(&args[1..]).map(|()| capabilities_document()),
        );
    }

    match args.first().map(String::as_str) {
        Some("--help" | "-h") if args.len() == 1 => ("help", Ok(Value::Null)),
        Some("--help" | "-h") => (
            "help",
            Err(usage_err(&PublicMessage::Curated(
                "--help non prende argomenti",
            ))),
        ),
        // `--version` accetta il selettore del modo macchina come gli altri, e
        // risponde nella busta comune. Fino alla 3.0.0 rendeva
        // `{"status":"ok","version":"…"}`, che busta non era: nessuna versione
        // di protocollo, nessuna identita', e la versione fuori da `result`.
        Some("--version" | "-V")
            if args.len() == 1
                || (args.len() == 3 && args[1] == FLAG_FORMATO && args[2] == FORMATO_JSON) =>
        {
            (
                "version",
                Ok(json!({
                    "component_version": env!("CARGO_PKG_VERSION"),
                    "cli_protocol_version": busta::PROTOCOLLO,
                })),
            )
        }
        Some("--version" | "-V") => (
            "version",
            Err(usage_err(&PublicMessage::Curated(
                "--version prende al piu' --format json",
            ))),
        ),
        _ => (
            COMANDO_IGNOTO,
            Err(usage_err(&PublicMessage::Curated(
                "uso: plenora-io <capabilities|catalog|inspect|layers|read|write|convert> [--format json] \
                 | --help | --version",
            ))),
        ),
    }
}

/// Il codice d'uscita e il testo di stdout di un esito, come li emette il binario.
///
/// La proiezione del processo, in un posto solo: `main.rs` la stampa e ne
/// esce, il modulo nativo dello SDK Python la rende a Python. Prima viveva
/// dentro `main`, e una seconda copia nello SDK avrebbe potuto divergere --
/// nel testo d'aiuto, nell'a capo finale, nell'identita' della busta d'errore.
#[must_use]
pub fn uscita_del_processo(esito: EsitoDelComando) -> (i32, String) {
    match esito {
        // `--help` e' l'unico esito che non e' una busta: e' testo per
        // persone, e CLI 2.0 non vincola il formato umano. Esce 0 su stdout
        // come ogni successo.
        ("help", Ok(Value::Null)) => (0, format!("{AIUTO}\nFLAG DEI COMANDI\n{OPZIONI_AMMESSE}\n")),
        (comando, Ok(corpo)) => (0, format!("{}\n", busta_di_successo(comando, corpo))),
        // La busta d'errore esce su **stdout**, e stderr resta vuoto.
        (comando, Err((uscita, documento))) => {
            (uscita, format!("{}\n", con_identita(documento, comando)))
        }
    }
}

/// Il codice d'uscita e la busta di un panico intercettato al confine.
///
/// Un panico e' un errore `internal`, e la sua proiezione e' `70`; il
/// messaggio resta redatto e porta la sola impronta.
#[must_use]
pub fn uscita_del_panico(payload: &(dyn std::any::Any + Send)) -> (i32, String) {
    (
        uscita_della_categoria(ErrorCategory::Internal),
        format!(
            "{}\n",
            con_identita(envelope_panico(payload), COMANDO_IGNOTO)
        ),
    )
}

/// Il nome canonico di un comando, come lo dichiara il binding.
///
/// Oggi coincide con cio' che il chiamante scrive, e la funzione esiste perche'
/// il campo `command` della busta e' un'**identita'** e non un'eco: il giorno in
/// cui un alias deprecato sara' ammesso, dovra' risolvere al nome canonico qui e
/// non finire nella busta come e' stato scritto.
const fn nome_canonico(invocato: &str) -> &'static str {
    match invocato.as_bytes() {
        b"archive-list" => "archive-list",
        b"recognize" => "recognize",
        b"inspect" => "inspect",
        b"layers" => "layers",
        b"read" => "read",
        b"write" => "write",
        b"convert" => "convert",
        _ => COMANDO_IGNOTO,
    }
}

// Impronta stabile e non invertibile del messaggio di un panico. Duplica per
// scelta l'FNV-1a a 64 bit di `plenora-io-core::driver::impronta_del_panico`
// invece di importarlo: l'implementazione core resta interna alla libreria
// (nota di perimetro in `driver.rs:277-281`) e l'algoritmo qui deve restare
// stabile fra versioni di Rust, quindi non usiamo `DefaultHasher`.
fn impronta_del_panico(messaggio: &str) -> String {
    let mut stato: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in messaggio.as_bytes() {
        stato ^= u64::from(*byte);
        stato = stato.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{stato:016x}")
}

// Estrae il messaggio da un payload di panico senza assumerne il tipo:
// `panic!` con formato produce `String`, quello letterale `&'static str`.
fn messaggio_del_panico(payload: &(dyn std::any::Any + Send)) -> String {
    payload.downcast_ref::<&'static str>().map_or_else(
        || {
            payload
                .downcast_ref::<String>()
                .cloned()
                // Motivo fallback: Payload non testuale: messaggio pubblico generico, senza esporre il payload.
                .unwrap_or_else(|| "panico senza messaggio".to_owned())
        },
        |testo| (*testo).to_owned(),
    )
}

// Hook silenzioso per il binario CLI.
//
// Storia (finding #13 review 2026-08-15 + follow-up):
// 1. Il default hook di Rust scriveva su stderr il messaggio completo del
//    panico, che nel nostro caso puo' contenere payload derivati dal file
//    letto (per esempio `arrow-buffer` riporta `slice offset=...`). La
//    CLI promette redazione dei valori derivati dall'input.
// 2. Il primo fix installava un hook che scriveva su stderr
//    `[panic] impronta=... location=...`. La redazione era rispettata, ma
//    la CLI promette anche "un solo documento JSON su stdout per errore".
//    Nel caso di panico caught dalla barriera `leggendo_arrow`, l'hook
//    stampava una riga E la CLI stampava l'envelope JSON: due uscite.
// 3. Questo fix silenzia il hook. Il wrapping `catch_unwind` in `main`
//    intercetta i panici che sfuggono al `run()` e li converte in un
//    unico envelope `plenora-error-v1` su stdout. La correlabilita' e'
//    preservata via l'impronta calcolata dentro l'envelope; il caso
//    "panico caught dentro la libreria" resta invisibile perche' la
//    libreria stessa produce gia' l'envelope corretto tramite
//    `PlenoraIoError`.
pub fn installa_hook_silenzioso() {
    std::panic::set_hook(Box::new(|_| {}));
}

pub fn envelope_panico(payload: &(dyn std::any::Any + Send)) -> Value {
    let messaggio = messaggio_del_panico(payload);
    let impronta = impronta_del_panico(&messaggio);
    let situation = plenora_io_model::error_table::Situation::UncaughtPanic;
    let mut error = situation.error();
    error.message = format!("panico non catturato (impronta {impronta})");
    err_doc(situation.rule().wire_code, &error)
}

/// Inventario corrente dei codici e dei limiti per i contratti di famiglia.
#[cfg(test)]
fn matrice_di_handoff() -> Value {
    use plenora_io_model::IoErrorCode;

    // I codici sono enumerati dal tipo, non ricopiati: un `IoErrorCode` nuovo
    // compare qui senza che nessuno se ne ricordi.
    let codici: Vec<String> = IoErrorCode::TUTTI
        .iter()
        .map(|codice| {
            serde_json::to_value(codice)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                // Motivo fallback: Solo rappresentazione diagnostica: nome Rust se la serializzazione non offre testo.
                .unwrap_or_else(|| format!("{codice:?}"))
        })
        .collect();

    json!({
        "contract": "plenora-error-v1",
        "protocol_version": busta::PROTOCOLLO,
        "generato_da": "plenora-io-tools, test la_matrice_di_handoff_e_aggiornata",
        "vincoli": {
            "message_max_bytes_valore_decodificato": plenora_io_model::MAX_MESSAGE_BYTES,
            "assi_stabili": ["category", "phase", "code", "retry"],
            "stdout_su_errore": "esattamente una busta JSON",
            "stderr_su_successo": "vuoto"
        },
        "vocabolari": { "code": codici }
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod conformance_tests;

/// La sorgente della riga di comando: il primo posizionale, con i byte di
/// `--source-stdin` e la voce di `--archive-entry`. Una sola costruzione per
/// tutti i comandi.
fn cli_sorgente(
    cli: &operazioni::Richiesta,
    path: PathBuf,
) -> Result<plenora_io_core::Sorgente, (i32, Value)> {
    let base = match &cli.source_bytes {
        Some(dati) => plenora_io_core::Sorgente::Byte {
            nome: path
                .to_str()
                .ok_or_else(|| {
                    map_err(plenora_io_model::error_table::Situation::NonPortableSourceName.error())
                })?
                .to_owned(),
            dati: std::sync::Arc::clone(dati),
        },
        None => plenora_io_core::Sorgente::Percorso(path),
    };
    Ok(match &cli.archive_entry {
        Some(voce) => base.voce(voce.clone()),
        None => base,
    })
}

/// La `Source` da passare al driver, con i byte affidati a `ropts`.
fn cli_source(
    cli: &operazioni::Richiesta,
    path: PathBuf,
    ropts: &mut ReadOptions,
) -> Result<Source, (i32, Value)> {
    Ok(cli_sorgente(cli, path)?.per_lettura(ropts))
}

fn cmd_archive_list(cli: &Cli) -> CliResult {
    let richiesta = operazioni::Richiesta::da_cli(cli);
    esegui_archive_list(&richiesta)
}

fn esegui_archive_list(cli: &operazioni::Richiesta) -> CliResult {
    let path = cli
        .source
        .as_ref()
        .ok_or_else(|| usage_err(&PublicMessage::Curated("manca l'archivio da elencare")))?;
    let sorgente = cli_sorgente(cli, path.into())?;
    let opts = read_options(cli).map_err(map_err)?;
    let entries = plenora_io_core::archivio::elenca_archivio_con_opzioni(
        &sorgente,
        &cli.archive_limits,
        &opts,
    )
    .map_err(map_err)?;
    // I limiti effettivi e chi li impone: la riduzione a una quota della
    // pipeline e' dichiarata nel risultato, non silenziosa.
    let limits: Vec<_> = plenora_io_core::archivio::REGOLE
        .iter()
        .map(|r| plenora_io_core::archivio::vincolo(r.quota, &cli.archive_limits, Some(&opts)))
        .collect();
    Ok(json!({ "entries": entries, "limits": limits }))
}

/// Da dove arrivano i byte di `--source-stdin`.
pub enum Ingresso {
    /// Nessun ingresso: `--source-stdin` e' un errore d'uso.
    Nessuno,
    /// Lo stdin del processo, letto solo se il comando lo chiede.
    Stdin,
    /// Byte gia' in memoria: il modulo nativo dello SDK.
    Byte(std::sync::Arc<[u8]>),
}

/// I byte di `--source-stdin`, entro `--max-input-bytes`. Un ingresso senza
/// flag, o un flag senza ingresso, e' un errore d'uso: niente si ignora.
fn carica_ingresso(cli: &mut Cli, ingresso: Ingresso) -> Result<(), (i32, Value)> {
    let richiesto = cli.flags.contains("--source-stdin");
    let limite = cli.limits.max_input_bytes();
    let dati: std::sync::Arc<[u8]> = match (richiesto, ingresso) {
        (false, Ingresso::Nessuno | Ingresso::Stdin) => return Ok(()),
        (false, Ingresso::Byte(_)) => {
            return Err(usage_err(&PublicMessage::Curated(
                "byte d'ingresso senza --source-stdin",
            )))
        }
        (true, Ingresso::Nessuno) => {
            return Err(usage_err(&PublicMessage::Curated(
                "--source-stdin senza un ingresso disponibile",
            )))
        }
        (true, Ingresso::Byte(dati)) => dati,
        (true, Ingresso::Stdin) => {
            let mut letti = Vec::new();
            std::io::Read::read_to_end(
                &mut std::io::Read::take(std::io::stdin().lock(), limite.saturating_add(1)),
                &mut letti,
            )
            .map_err(|e| map_err(e.into()))?;
            letti.into()
        }
    };
    let osservati = dati.len() as u64;
    if osservati > limite {
        return Err(map_err(
            plenora_io_model::quota::Quota::InputBytes.exceeded_measured(
                ErrorPhase::Read,
                osservati,
                limite,
            ),
        ));
    }
    cli.source_bytes = Some(dati);
    Ok(())
}

/// Sonda locale limitata a 128 KiB, senza aprire un driver.
fn cmd_recognize(cli: &Cli) -> CliResult {
    let path = cli
        .positionals
        .first()
        .ok_or_else(|| usage_err(&PublicMessage::Curated("manca il percorso da riconoscere")))?;
    let inizio = plenora_io_core::archivio::prefisso(
        &plenora_io_core::Sorgente::Percorso(path.into()),
        &cli.archive_limits,
        128 * 1024,
    )
    .map_err(map_err)?;
    let dal_nome = DriverRegistry::driver_for_path(Path::new(path));
    Ok(json!({
        "content": plenora_io_core::registry::riconosci(&inizio, Some(path)),
        "name": dal_nome.as_ref().map(|driver| driver.descriptor()),
    }))
}

#[cfg(test)]
use plenora_io_model::{RemoteEffect, RetryDisposition};

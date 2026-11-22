//! driver-xls — XLSX ↔ `RecordBatch`. Foglio tabellare: la
//! geometria è dichiarata via `format_options` (`x_column`+`y_column` XY o
//! `wkt_column` XY/XYZ/XYM/XYZM), il CRS via `assume_crs` (`PRODUCT.md § CRS`). Foglio scelto con
//! `format_options["sheet"]` o il primo worksheet visibile; tutti i fogli sono enumerati.
#![forbid(unsafe_code)]
use plenora_io_core::SourceData;

mod empty_strings;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, BufWriter, Read, Seek, Write as _};
use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::builder::BinaryBuilder;
use arrow_array::{Array, ArrayRef, BinaryArray, RecordBatch, RecordBatchOptions};
use arrow_schema::{Field, Schema, SchemaRef};
use calamine::{open_workbook_from_rs, Data, Reader, Xlsx, XlsxCellReader};
use rust_xlsxwriter::Workbook;
mod date_native;
use date_native::{NativeKind, NativeStyles};
use serde_json::Value as JsonValue;

use driver_common::wkt_lossless::{format_wkt, parse_wkt_bounded};
use driver_common::{
    classify_i64, geometry_index, ColType, InferredColumnBuilder,
    ObservedValueClass, TypeAccumulator, ValidatedArray,
};
use driver_common::{colonna_per_nome, ColonnaPerNome};
#[cfg(test)]
use driver_common::geometry_field;
use plenora_io_core::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use plenora_io_core::driver::{
    spawn_batch_reader, BatchEmitter, FormatDriver, FormatWriter, LayerReader, OpenDatasetHandle,
    Published, ReadOptions, Sink, Source, WriteOptions,
};
use plenora_io_core::loss::LossReport;
use plenora_io_core::loss_table::{self, NativeDriver, NativeElement, TransportDirection};

use plenora_io_core::publish::publish_file_atomic_limited;
use plenora_io_core::request::ReadRequest;
use plenora_io_core::{
    check_cancelled, check_cancelled_periodically, validate_write, with_write_validation,
    AttributeWriteSupport, CrsRepresentationCapabilities, CrsRepresentationState, CrsWriteSupport,
    FormatWriteCapabilities, NullabilitySupport, SingleReaderGate, SinkPathConstraint,
    TypeCoercionPolicy, WritePlan, UTF8_FIELD_NAMES, WKB_PASSTHROUGH_GEOMETRY,
};
use plenora_io_model::budget::{OperationBudget, SpillLease};
use plenora_io_model::contract::{
    CoordinateDimensions, DataContract, FieldId, GeometryColumnContract, GeometryType,
    LayerContract, LayerId,
};
use plenora_io_model::crs::{CrsResolution, ResolvedCrs};
use plenora_io_model::geometry::with_geometry_contract_metadata;
use plenora_io_model::proposte::Proposte;
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::wkb::{decode_wkb, WkbCoordinate, WkbFlavor, WkbGeometry, WkbValue};
use plenora_io_model::{
    CancellationToken, ErrorPhase, NumeroStrutturale, PlenoraIoError, PublicMessage, Result,
};

#[cfg(test)]
use plenora_io_model::wkb::encode_wkb;

const GEOMETRY: &str = "geometry";

fn err(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("xls", reason)
}

/// Esegue una chiamata a `calamine` convertendo un suo panico in errore
/// tipizzato (XLSX-HARDENING).
///
/// `calamine` converte il riferimento testuale di una cella (`A1`) in
/// coordinate accumulando senza controlli: `col = col * 26 + …` e
/// `row = row * 10 + …` su `u32` (0.36.1, `src/xlsx/mod.rs:2837-2853`). Un
/// riferimento con abbastanza lettere trabocca — sette bastano — e il
/// workspace tiene `overflow-checks = true` **anche in release**, per scelta
/// dichiarata in `Cargo.toml`: l'overflow e' quindi un panico anche nel
/// binario spedito, non solo sotto il profilo di fuzzing. Senza quella riga
/// sarebbe peggio, non meglio: la moltiplicazione avvolgerebbe in silenzio e
/// il foglio verrebbe letto a coordinate sbagliate.
///
/// Il driver legge file esterni non fidati per mestiere e promette una busta
/// d'errore a quattro assi: la barriera ripristina il contratto, non lo aggira.
/// Un aggiornamento di `calamine` che renda fallibile quella conversione
/// **non** la sostituisce — chiude questo difetto, non la classe.
///
/// # Perimetro
///
/// Avvolge le sole chiamate che toccano l'input non fidato — apertura del
/// workbook, nomi dei fogli, creazione del lettore di celle, dimensioni,
/// `next_cell` e l'estrazione di posizione e valore — e non la logica del
/// driver che ci sta attorno. Avvolgerla tutta trasformerebbe in "panico di
/// calamine" anche un difetto nostro, che invece deve restare visibile.
///
/// # Correttezza dell'unwind safety
///
/// `AssertUnwindSafe` dichiara che lo stato attraversato dal panico non viene
/// piu' osservato, e qui e' vero per costruzione, non per promessa: il
/// chiamante riceve `Err`, e ogni struttura `calamine` toccata dal panico
/// viene scartata prima che l'errore risalga — il lettore di celle da
/// [`LettoreCelleSorvegliato`], che si invalida da solo, e il workbook da
/// `open`, che lo lascia cadere prima di propagare. Nessuno stato parziale
/// resta raggiungibile, quindi non c'e' invariante rotta da osservare.
///
/// # Nota per chi legge un fuzz target rosso
///
/// `xlsx_reader` resta rosso **anche a barriera funzionante**: `libfuzzer-sys`
/// installa un hook che chiama `std::process::abort()` prima che l'unwinding
/// cominci (0.4.10, `src/lib.rs:92-95`), apposta perche' un `catch_unwind` nel
/// codice sotto test non possa nascondere difetti al fuzzer. La copertura di
/// questa barriera e' il test del driver sul seme versionato, non il fuzzing.
///
/// # Errors
///
/// Propaga l'errore dell'operazione, oppure `PlenoraIoError::format` — fase
/// `Read` — con un messaggio **statico**: mai il testo del panico, il percorso
/// del file o un valore di cella.
fn leggendo_calamine<T>(operazione: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operazione))
        .unwrap_or_else(|_| Err(err(&PublicMessage::Curated(MESSAGGIO_PANICO_CALAMINE))))
}

/// Messaggio pubblico del panico di `calamine`, statico e curato.
///
/// Non porta impronta del panico. Un'impronta derivata dal messaggio e' un
/// valore che nasce dall'input e finisce in un errore serializzato e
/// registrato: per un componente che promette di non far uscire nulla che
/// derivi dal payload e' una promessa in meno, in cambio di una correlazione
/// che i log del processo — dove l'hook di panico scrive comunque il testo
/// completo — gia' permettono.
const MESSAGGIO_PANICO_CALAMINE: &str =
    "la libreria XLSX e' andata in panico su un input non conforme";

const LETTORE_INVALIDATO: &str = "lettore XLSX invalidato da un errore precedente";

/// Lettore di celle `calamine` che non sopravvive a un proprio fallimento.
///
/// Il contratto «dopo un panico il lettore viene scartato» qui non e' una
/// convenzione da rispettare a ogni chiamata: e' il tipo a imporlo. Al primo
/// fallimento il lettore viene lasciato cadere e ogni chiamata successiva
/// trova `None`, quindi non esiste un modo di continuare a leggere celle da
/// uno stato che il panico ha attraversato — nemmeno per distrazione, in un
/// ciclo che oggi non c'e' e domani potrebbe esserci.
///
/// Vale per qualunque fallimento, non solo per i panici: dopo un errore di
/// `calamine` il flusso XML e' comunque a meta', e proseguire darebbe celle
/// non attribuibili a una posizione. Nessun percorso del driver ci prova —
/// tutti propagano — ma qui il "nessuno ci prova" e' verificato dal
/// compilatore invece che riletto.
struct LettoreCelleSorvegliato<'a, RS: Read + Seek> {
    lettore: Option<XlsxCellReader<'a, RS>>,
}

impl<'a, RS: Read + Seek> LettoreCelleSorvegliato<'a, RS> {
    /// Apre il lettore di celle del foglio, sorvegliando `calamine`.
    fn nuovo(workbook: &'a mut Xlsx<RS>, foglio: &str) -> Result<Self> {
        let lettore = leggendo_calamine(|| {
            workbook
                .worksheet_cells_reader(foglio)
                .map_err(|_| err(&PublicMessage::Curated("foglio XLSX non leggibile")))
        })?;
        Ok(Self {
            lettore: Some(lettore),
        })
    }

    /// Dimensioni dichiarate dal foglio.
    fn dimensioni(&mut self) -> Result<SheetBounds> {
        let Some(lettore) = self.lettore.as_mut() else {
            return Err(err(&PublicMessage::Curated(LETTORE_INVALIDATO)));
        };
        let esito = leggendo_calamine(|| {
            let dimensioni = lettore.dimensions();
            Ok(SheetBounds {
                start: dimensioni.start,
                end: dimensioni.end,
            })
        });
        if esito.is_err() {
            self.lettore = None;
        }
        esito
    }

    /// La cella successiva come dato **nostro**: posizione e valore lasciano
    /// la barriera gia' copiati, cosi' nessun tipo di `calamine` sopravvive
    /// alla chiamata e non c'e' un accessore che possa panicare piu' tardi,
    /// fuori dal `catch_unwind`.
    fn prossima_cella(&mut self) -> Result<Option<(u32, u32, Data)>> {
        let Some(lettore) = self.lettore.as_mut() else {
            return Err(err(&PublicMessage::Curated(LETTORE_INVALIDATO)));
        };
        let esito = leggendo_calamine(|| {
            let cella = lettore
                .next_cell()
                .map_err(|_| err(&PublicMessage::Curated("lettura delle celle XLSX fallita")))?;
            Ok(cella.map(|cella| {
                let (riga, colonna) = cella.get_position();
                let valore: Data = cella.get_value().clone().into();
                (riga, colonna, valore)
            }))
        });
        if esito.is_err() {
            self.lettore = None;
        }
        esito
    }
}

use plenora_io_model::format_options::{
    FaseOpzione, OpzioneFormato, SchemaOpzioniFormato, ValoreAmmesso,
};

/// Le `format_options` interpretate dal driver XLSX (L0.7, S6).
const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[
    OpzioneFormato {
        chiave: "geometry_encoding",
        fase: FaseOpzione::Scrittura,
        valore: ValoreAmmesso::Enumerato(&["wkt", "xy"]),
        predefinito: Some("wkt"),
        descrizione: "come scrivere la geometria: colonna WKT o colonne x/y",
    },
    OpzioneFormato {
        chiave: "sheet",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione:
            "nome esatto del foglio da leggere; in assenza valgono le regole comuni di selezione",
    },
    OpzioneFormato {
        chiave: "wkt_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna che contiene la geometria in WKT",
    },
    OpzioneFormato {
        chiave: "x_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna dell'ascissa, da usare insieme a y_column",
    },
    OpzioneFormato {
        chiave: "y_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna dell'ordinata, da usare insieme a x_column",
    },
]);

static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "xls",
    &plenora_io_core::dataset_files::FILE_SETS[7],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: `infer_layout` restituisce lo spool completo prima che `open` costruisca il dataset.
    plenora_io_core::NativeReadMode::Materialized,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    plenora_io_core::DeliverySemantics::OperationAtomic,
    plenora_io_core::BufferingStrategy::AdaptiveMemoryThenDisk,
    plenora_io_core::DeterminismLevel::Semantic,
    Some(WriteMode::Buffered),
    Some(plenora_io_core::DeterminismLevel::Semantic),
    false, // Il writer produce un solo foglio; il reader enumera l'intero workbook.
    false,
    ReaderConcurrency::SingleActiveReader,
    plenora_io_core::ProjectionSupport::None,
    plenora_io_core::PredicatePruningSupport::None,
    plenora_io_core::SpatialPruningSupport::None,
    CrsHandling::None,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: come CSV: le celle WKT passano dall'analisi progressiva (S12).
    true,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        field_names: UTF8_FIELD_NAMES,
        allowed_types: plenora_io_core::loss_table::XLS.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: plenora_io_core::GeometryWriteSupport {
            dimensions: plenora_io_core::loss_table::XLS.dimensions,
            ..WKB_PASSTHROUGH_GEOMETRY
        },
        crs: CrsWriteSupport::None,
        crs_representations: CrsRepresentationCapabilities::new(
            CrsRepresentationState::Absent,
            CrsRepresentationState::Absent,
            CrsRepresentationState::Absent,
        ),
        nullability: NullabilitySupport::FormatDefined,
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    SCHEMA_OPZIONI,
    &["xlsx"],
    1,
    5,
    10,
);

pub struct XlsDriver;

impl FormatDriver for XlsDriver {
    fn descriptor(&self) -> &FormatDescriptor {
        &DESCRIPTOR
    }

    #[allow(clippy::too_many_lines)] // Il workbook resta posseduto fino alla chiusura di tutti gli spool.
    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>> {
        let path = driver_common::structure::preflight_data(self.descriptor(), source, &mut opts)?;
        if !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("xlsx"))
        {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated(
                    "il driver supporta in lettura soltanto .xlsx; .xls non e instradato",
                ),
            ));
        }
        validate_archive_ratio(&path, opts.budget())?;
        // Calamine and metadata readers receive only the selected row prefix.
        // ZIP members are decompressed incrementally; the suffix is never parsed.
        let prefix = opts
            .row_limit
            .map(|limit| prefix_workbook(&path, limit, &opts))
            .transpose()?;
        let path = prefix.as_ref().map_or(path, |file| file.path().into());
        // FZ-0: il panico di calamine sui riferimenti di cella e' impedito
        // qui, prima che la libreria veda il foglio. La barriera resta sotto,
        // ma un panico catturato e' pur sempre un panico avvenuto.
        valida_riferimenti_selezionati(&path, opts.budget(), Some("xl/workbook.xml"))?;
        let mut wb: Xlsx<_> = leggendo_calamine(|| {
            open_workbook_from_rs(std::io::BufReader::new(path.open()?))
                .map_err(|_| err(&PublicMessage::Curated("apertura XLSX fallita")))
        })?;
        check_cancelled(opts.cancellation(), ErrorPhase::Read)?;
        let sheets = wb.sheets_metadata().to_vec();
        let selected = match opts.format_options.get("sheet") {
            Some(name) => Some(
                sheets
                    .iter()
                    .position(|sheet| &sheet.name == name)
                    .ok_or_else(|| {
                        PlenoraIoError::redatto(
                            plenora_io_model::IoErrorCode::Format,
                            plenora_io_model::ErrorCategory::InvalidConfiguration,
                            ErrorPhase::Validate,
                            plenora_io_model::RemoteEffect::None,
                            plenora_io_model::RetryDisposition::Never,
                            &PublicMessage::Curated(
                                "foglio XLSX inesistente; sheet distingue maiuscole e minuscole",
                            ),
                        )
                    })?,
            ),
            None => None,
        };
        let mut layers = Vec::new();
        let mut contents = Vec::new();
        let mut rifiuti = BTreeMap::new();
        let mut proposte: BTreeMap<u32, Proposte> = BTreeMap::new();
        for (index, sheet) in sheets.iter().enumerate() {
            opts.ensure_active()?;
            let id = LayerId(u32::try_from(index).map_err(|_| {
                plenora_io_model::quota::Quota::InputEntries
                    .exceeded(plenora_io_model::ErrorPhase::Read)
            })?);
            let result = (|| {
                if sheet.typ != calamine::SheetType::WorkSheet {
                    return Err(sheet_error(
                        plenora_io_model::CapabilityReason::ObjectChartSheet,
                    ));
                }
                let crs = opts.assume_crs.as_deref();
                let styles = NativeStyles::read(&path, &sheet.name, opts.budget())?;
                infer_layout(
                    &mut wb,
                    &sheet.name,
                    &opts.format_options,
                    crs,
                    opts.cancellation(),
                    XlsxQuote {
                        layer: u64::from(id.0),
                        ..XlsxQuote::from_read_options(&opts)
                    },
                    &styles,
                    opts.budget(),
                )
            })();
            let (mut contract, content) = match result {
                Ok((layout, contract, spool)) => {
                    // Il foglio si descrive; se la sua geometria e' senza CRS
                    // non si legge, e il rifiuto porta il codice stabile.
                    if let Some(rifiuto) = &layout.rifiuto {
                        rifiuti.insert(id.0, rifiuto.clone());
                    }
                    if !layout.proposte.vuote() {
                        proposte.insert(id.0, layout.proposte.clone());
                    }
                    (contract, Some((layout, spool)))
                }
                Err(error)
                    if matches!(
                        error.category,
                        plenora_io_model::ErrorCategory::ResourceLimit
                            | plenora_io_model::ErrorCategory::Cancelled
                            | plenora_io_model::ErrorCategory::Timeout
                    ) =>
                {
                    return Err(error)
                }
                Err(error) => {
                    rifiuti.insert(id.0, error);
                    (DataContract::new(Arc::new(Schema::empty()), None), None)
                }
            };
            let mut metadata = contract.schema.metadata().clone();
            metadata.insert(
                "xlsx.visibility".to_owned(),
                match sheet.visible {
                    calamine::SheetVisible::Visible => "visible",
                    calamine::SheetVisible::Hidden => "hidden",
                    calamine::SheetVisible::VeryHidden => "very_hidden",
                }
                .to_owned(),
            );
            contract.schema = Arc::new(Schema::new_with_metadata(
                contract.schema.fields().clone(),
                metadata,
            ));
            layers.push(LayerContract {
                id,
                name: sheet.name.clone(),
                contract,
            });
            contents.push(content);
        }
        let default_layer = selected
            .and_then(|index| layers.get(index))
            .map(|layer| layer.id);
        drop(wb);
        plenora_io_core::with_read_budget(
            Box::new(XlsDataset {
                layers,
                contents,
                rifiuti,
                proposte,
                default_layer,
                reader_gate: SingleReaderGate::new(DESCRIPTOR.id()),
            }),
            &opts,
            true,
        )
    }

    fn create(
        &self,
        sink: Sink,
        plan: &WritePlan,
        opts: &WriteOptions,
    ) -> Result<Box<dyn FormatWriter>> {
        validate_write(
            self.descriptor(),
            plan,
            opts.max_columns(),
            &opts.format_options,
        )?;
        let Sink::Path(path) = sink;
        self.descriptor().files().ensure_absent(&path)?;
        if path.exists() {
            return Err(PlenoraIoError::destinazione_esistente());
        }
        // Nessun controllo sul suffisso della destinazione: era una
        // convenzione, non un requisito del formato. Vedi la nota identica
        // negli altri sei driver, e `recognised_suffixes` per la meta' che
        // resta vera -- quella di chi rilegge senza dichiarare il formato.
        //
        // Il controllo in `open` invece **resta**, e non e' incoerenza: li'
        // l'estensione e' l'unico segnale disponibile, perche' una sorgente si
        // riconosce e non si dichiara. Scrivere e leggere non hanno lo stesso
        // problema.
        if plan.layers.len() != 1 {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated("XLSX: un solo foglio per file nella v1"),
            ));
        }
        // Prima: `matches!(..., Some("xy"))`, cioe' qualunque valore diverso
        // da "xy" — compreso "XY", "WKB" o un refuso — significava WKT senza
        // dirlo. Ora le due grafie ammesse sono trattate come due casi, e
        // l'assenza vale il default dichiarato nello schema.
        let xy = match opts
            .format_options
            .get("geometry_encoding")
            .map(String::as_str)
        {
            Some("xy") => true,
            None | Some("wkt") => false,
            // Il valore non esce: lo schema dichiara `geometry_encoding`
            // come `Enumerato`, quindi un valore diverso e' gia' stato respinto
            // da `valida_opzioni` con il suo token. Questo ramo e' difensivo.
            Some(_) => {
                return Err(PlenoraIoError::redatto(
                    plenora_io_model::IoErrorCode::Generic,
                    plenora_io_model::ErrorCategory::InvalidConfiguration,
                    plenora_io_model::ErrorPhase::Validate,
                    plenora_io_model::RemoteEffect::None,
                    plenora_io_model::RetryDisposition::Never,
                    &PublicMessage::Curated("xls: geometry_encoding non riconosciuto"),
                ))
            }
        };
        with_write_validation(
            Box::new(XlsWriterState {
                metadata_check: plenora_io_core::property_plan::NativeMetadataCheck::new(
                    plan, opts,
                ),
                loss: loss_table::native_write_report(NativeDriver::Xls, plan),
                path,
                durable: opts.durable,
                xy,
                batches: Vec::new(),
                wkb_limits: opts.wkb_limits(),
                max_output_bytes: opts.max_output_bytes(),
                contesto: opts.budget().context().clone(),
            }),
            self.descriptor(),
            plan,
            opts,
        )
    }
}

fn validate_archive_ratio(path: &SourceData, budget: &OperationBudget) -> Result<()> {
    let maximum_ratio = budget.context().limits().decompression_ratio();
    let file = path.open()?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| err(&PublicMessage::Curated("contenitore XLSX non valido")))?;
    let mut compressed = 0_u64;
    let mut expanded = 0_u64;
    for index in 0..archive.len() {
        budget.context().ensure_active()?;
        let entry = archive
            .by_index(index)
            .map_err(|_| err(&PublicMessage::Curated("voce XLSX non valida")))?;
        compressed = compressed
            .checked_add(entry.compressed_size())
            .ok_or_else(|| {
                plenora_io_model::quota::Quota::DecompressionRatio
                    .exceeded(plenora_io_model::ErrorPhase::Read)
            })?;
        expanded = expanded.checked_add(entry.size()).ok_or_else(|| {
            plenora_io_model::quota::Quota::DecompressionRatio
                .exceeded(plenora_io_model::ErrorPhase::Read)
        })?;
    }
    plenora_io_model::quota::Quota::DecompressionRatio.check_ratio(
        expanded,
        compressed,
        maximum_ratio,
        plenora_io_model::ErrorPhase::Read,
    )
}

/// Tetto sulla **lunghezza** di un token, ricavato dai massimi del formato
/// XLSX e non da noi: ECMA-376 fissa l'ultima colonna a `XFD` e l'ultima riga a
/// 1.048.576, cioe' tre lettere e sette cifre. Un token piu' lungo non puo'
/// essere un riferimento di cella conforme, ma questa sola osservazione non
/// rende il controllo sottostante un validatore completo del formato.
///
/// E' un tetto sulla lunghezza, **non** sul valore: `XFE1` ha tre lettere e
/// passa pur essendo oltre l'ultima colonna. Per l'overflow che questo controllo
/// esiste per impedire la lunghezza basta e avanza, e pretendere il valore
/// esatto vorrebbe il contesto dell'elemento -- vedi `valida_valore_riferimento`.
const MAX_LETTERE_RIFERIMENTO: usize = 3;
const MAX_CIFRE_RIFERIMENTO: usize = 7;

/// Tetto sui byte di XML ispezionati per singola parte. La prevalidazione deve
/// essere bounded quanto la lettura che protegge: un `.xlsx` ostile non deve
/// poter spendere memoria o tempo illimitati *nel controllo*.
const MAX_BYTE_PARTE_XML: u64 = 64 * 1024 * 1024;

/// Numero massimo di **membri dell'archivio**, non delle sole parti XML.
///
/// Il controllo guarda `archive.len()`, cioe' ogni voce del central directory:
/// un contenitore con migliaia di immagini viene fermato quanto uno con
/// migliaia di fogli. E' voluto -- il tetto difende dall'abuso del contenitore,
/// non dal numero di fogli -- e la costante si chiamava `MAX_PARTI_XML`, che
/// suggeriva l'altra cosa. Un workbook conforme ha una parte per foglio piu' il
/// manifesto e qualche risorsa; migliaia sono un abuso.
///
/// Il conteggio avviene **dopo** `ZipArchive::new`: limita cio' che si
/// ispeziona, non la memoria gia' spesa per caricare il central directory.
const MAX_MEMBRI_ARCHIVIO: usize = 4096;

/// Impedisce il panico di `calamine` **prima** che avvenga (FZ-0).
///
/// `calamine` 0.36.1 converte il riferimento testuale di una cella in
/// coordinate accumulando in `u32` senza controlli
/// (`src/xlsx/mod.rs:2837-2853`): `col = col * 26 + …` e `row = row * 10 + …`.
/// Sette lettere bastano a superare `u32::MAX`. Con `overflow-checks = true`,
/// che il workspace tiene anche in release, e' un panico; senza, sarebbe un
/// avvolgimento silenzioso e coordinate false.
///
/// La barriera `leggendo_calamine` resta come difesa in profondita', ma non
/// chiude il finding: un panico catturato e' pur sempre un panico avvenuto, e
/// sotto `libfuzzer-sys` diventa `abort()` prima dell'unwinding. Qui il panico
/// non avviene.
///
/// # Perche' non e' una reimplementazione di `calamine`
///
/// Il controllo non indovina la soglia alla quale la libreria trabocca: applica
/// le lunghezze massime che **il formato stesso** dichiara. `XFD` e 1.048.576
/// sono nell'ECMA-376, non nel codice di `calamine`, quindi il criterio non
/// cambia quando cambia la libreria. Un riferimento conforme non viene
/// rifiutato per questi due tetti di lunghezza; non e' una promessa sulla
/// conformita' completa di ogni attributo chiamato `r` o `ref`.
///
/// # Fail-closed
///
/// Un contenitore che non si apre, una parte che non si decomprime, un CRC che
/// non torna, un XML malformato o piu' parti/byte dei tetti sopra fermano la
/// lettura con un errore tipizzato. Non c'e' un ramo che, non riuscendo a
/// controllare, prosegua lo stesso.
#[cfg(test)]
fn valida_riferimenti_cella(path: &SourceData, budget: &OperationBudget) -> Result<()> {
    valida_riferimenti_selezionati(path, budget, None)
}

fn valida_riferimenti_selezionati(
    path: &SourceData,
    budget: &OperationBudget,
    selected: Option<&str>,
) -> Result<()> {
    let file = path.open()?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|_| err(&PublicMessage::Curated("contenitore XLSX non valido")))?;

    if archive.len() > MAX_MEMBRI_ARCHIVIO {
        return Err(PlenoraIoError::limite_redatto(
            &PublicMessage::CuratedBetween(
                "XLSX:",
                NumeroStrutturale::Conteggio(driver_common::saturating_u64(archive.len())),
                "parti nel contenitore superano il tetto di",
                NumeroStrutturale::Limite(driver_common::saturating_u64(MAX_MEMBRI_ARCHIVIO)),
            ),
        ));
    }

    // Perimetro del pre-filtro: fogli e workbook. Lo scanner sotto ispeziona
    // soltanto attributi non qualificati chiamati `r` o `ref`; non legge nodi
    // di testo e quindi non pretende di validare, per esempio, il contenuto
    // dei nomi definiti in `xl/workbook.xml`.
    //
    // **La selezione non apre niente.** `name_for_index` legge il nome dal
    // central directory, che e' gia' in memoria; l'apertura avviene dopo, solo
    // per le voci scelte, e il suo errore si propaga.
    //
    // Fino a questa revisione la selezione passava da
    // `archive.by_index(indice).ok()?` dentro un `filter_map`, e quel `?`
    // trasformava **qualunque** errore di apertura in «parte ignorata»: una
    // parte con central directory leggibile e header locale irraggiungibile
    // spariva dal perimetro, e la funzione restituiva `Ok`. Era fail-open in
    // una funzione il cui contratto dice che «non c'e' un ramo che, non
    // riuscendo a controllare, prosegua lo stesso», e il `by_name` che seguiva
    // non lo riparava, perche' cercava fra i nomi gia' filtrati.
    let mut indici_nel_perimetro = Vec::new();
    for indice in 0..archive.len() {
        // zip 9 decodifica il nome in modo fallibile: un errore non deve
        // escludere silenziosamente una parte dalla prevalidazione.
        let nome = archive
            .name_for_index(indice)
            .ok_or_else(|| err(&PublicMessage::Curated("voce XLSX non valida")))?
            .map_err(|_| err(&PublicMessage::Curated("nome della parte XLSX non valido")))?;
        let minuscolo = nome.to_ascii_lowercase();
        let e_foglio = minuscolo.starts_with("xl/worksheets/")
            && std::path::Path::new(&minuscolo)
                .extension()
                .is_some_and(|estensione| estensione.eq_ignore_ascii_case("xml"));
        if selected.map_or(e_foglio || minuscolo == "xl/workbook.xml", |part| {
            nome == part
        }) {
            indici_nel_perimetro.push(indice);
        }
    }

    for indice in indici_nel_perimetro {
        budget.context().ensure_active()?;
        let membro = archive
            .by_index(indice)
            .map_err(|_| err(&PublicMessage::Curated("parte XLSX non leggibile")))?;
        if membro.size() > MAX_BYTE_PARTE_XML {
            return Err(PlenoraIoError::limite_redatto(&PublicMessage::CuratedWith(
                "XLSX: una parte XML supera il tetto, byte",
                NumeroStrutturale::Limite(MAX_BYTE_PARTE_XML),
            )));
        }
        ispeziona_parte_xml(BufReader::new(membro), budget)?;
    }
    Ok(())
}

/// Scorre una parte XML e verifica ogni attributo che porta un riferimento.
fn ispeziona_parte_xml<R: std::io::BufRead>(sorgente: R, budget: &OperationBudget) -> Result<()> {
    // Come in `driver-kml`: la 0.42 pretende UTF-8 dal lettore, e la
    // transcodifica dalla codifica dichiarata passa da `DecodingReader`.
    let mut lettore =
        quick_xml::Reader::from_reader(quick_xml::encoding::DecodingReader::new(sorgente));
    let mut buffer = Vec::new();
    let mut eventi = 0usize;
    loop {
        buffer.clear();
        // Un CRC che non torna o un flusso troncato arrivano qui come errore di
        // lettura, e fermano la lettura invece di proseguire su dati parziali.
        let prossimo = lettore
            .read_event_into(&mut buffer)
            .map_err(|_| err(&PublicMessage::Curated("XML XLSX non valido")))?;
        let elemento = match prossimo {
            quick_xml::events::Event::Start(elemento)
            | quick_xml::events::Event::Empty(elemento) => elemento,
            quick_xml::events::Event::Eof => return Ok(()),
            _ => continue,
        };
        eventi = eventi.saturating_add(1);
        check_cancelled_periodically(budget.context().cancellation(), ErrorPhase::Read, eventi)?;

        for attributo in elemento.attributes().with_checks(true) {
            let attributo =
                attributo.map_err(|_| err(&PublicMessage::Curated("attributo XLSX non valido")))?;
            // Ogni attributo **non qualificato** chiamato `r` o `ref` nelle
            // parti ispezionate entra nello stesso pre-filtro lessicale. Il
            // nome dell'elemento non viene portato a valle, quindi qui non si
            // assegna all'attributo la grammatica di `row`, `c`, `dimension` o
            // di un altro elemento. Un `r:id` di relazione ha il prefisso e
            // non entra.
            if !matches!(attributo.key.as_ref(), "r" | "ref") {
                continue;
            }
            valida_valore_riferimento(attributo.value.as_ref().as_bytes())?;
        }
    }
}

/// **Pre-filtro contro l'overflow di `calamine`, non un validatore di
/// formato.**
///
/// La distinzione non e' pedanteria: decide che cosa questa funzione promette e
/// che cosa no, e la prima stesura della sua sonda l'ha sbagliata in entrambi i
/// versi -- prima pretendendo il rifiuto di `AA`, poi chiamandolo «riferimento
/// valido». Non e' ne' l'uno ne' l'altro: e' un token che **non puo' far
/// traboccare** l'accumulatore, e tanto basta a lasciarlo passare.
///
/// # Che cosa garantisce
///
/// Che nessun token oltre le lunghezze massime di un riferimento conforme
/// arrivi al parser. Il tetto e' preso dal formato -- `XFD` e 1.048.576, cioe'
/// tre lettere e sette cifre -- e non dalle lunghezze alle quali l'overflow di
/// `u32` diventa possibile in `calamine`, sette lettere o dieci cifre. I tetti
/// sono quindi sufficienti a impedire il finding noto e non rifiutano un
/// riferimento conforme **per la sola lunghezza**.
///
/// # Che cosa **non** garantisce, deliberatamente
///
/// Che il valore sia un riferimento conforme. Restano ammessi:
///
/// * i token di sole lettere o di sole cifre, che presi da soli non sono uno
///   `ST_CellRef` -- un riferimento di cella vuole colonna **e** riga;
/// * `XFE1` e `A1048577`, che stanno nei conteggi (tre lettere, sette cifre) ma
///   fuori dagli estremi reali del formato;
/// * la differenza fra gli elementi che portano il riferimento. `row@r` e' un
///   indice di riga, `c@r` un riferimento singolo, `dimension@ref` un singolo o
///   un intervallo, e questa funzione li riceve **tutti dallo stesso punto**,
///   senza il nome dell'elemento: non puo' quindi pretendere la grammatica
///   giusta per ciascuno.
///
/// Rendere il controllo conforme richiede di portare qui il contesto
/// dell'elemento e di verificare gli estremi numerici, non le lunghezze. Un
/// valore che oggi il pre-filtro inoltra potrebbe allora essere fermato prima
/// del parser: e' una modifica del confine del pre-filtro e va decisa, non
/// fatta passare per una correzione di questa sonda. Da cio' non segue che
/// l'intero driver accetti oggi quel valore: `calamine` puo' ancora rifiutarlo.
fn valida_valore_riferimento(valore: &[u8]) -> Result<()> {
    for token in valore
        .split(|byte| matches!(byte, b':' | b' ' | b',' | b'$'))
        .filter(|token| !token.is_empty())
    {
        let lettere = token
            .iter()
            .take_while(|byte| byte.is_ascii_alphabetic())
            .count();
        let resto = &token[lettere..];
        let cifre = resto
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if lettere + cifre != token.len() {
            return Err(err(&PublicMessage::Curated(
                "riferimento di cella XLSX non conforme: atteso stile A1",
            )));
        }
        if lettere > MAX_LETTERE_RIFERIMENTO || cifre > MAX_CIFRE_RIFERIMENTO {
            return Err(err(&PublicMessage::Curated(
                "riferimento di cella XLSX oltre i limiti del formato \
                 (ultima colonna XFD, ultima riga 1048576)",
            )));
        }
    }
    Ok(())
}

struct XlsDataset {
    layers: Vec<LayerContract>,
    contents: Vec<Option<(XlsxLayout, Arc<tempfile::NamedTempFile>)>>,
    rifiuti: BTreeMap<u32, PlenoraIoError>,
    proposte: BTreeMap<u32, Proposte>,
    default_layer: Option<LayerId>,
    reader_gate: SingleReaderGate,
}

fn sheet_error(reason: plenora_io_model::CapabilityReason) -> PlenoraIoError {
    let message = match reason {
        plenora_io_model::CapabilityReason::ObjectEmpty => {
            &PublicMessage::Curated("foglio vuoto; scegliere un altro oggetto con --layer o sheet")
        }
        _ => &PublicMessage::Curated(
            "foglio XLSX non leggibile; scegliere un altro oggetto con --layer o sheet",
        ),
    };
    PlenoraIoError::capability_redatta("xls", None, reason, message)
}

impl OpenDatasetHandle for XlsDataset {
    fn preserves_unreadable_objects(&self) -> bool {
        true
    }
    fn explicit_layer(&self) -> Option<LayerId> {
        self.default_layer
    }
    fn rifiuto_del_layer(&self, layer: LayerId) -> Option<PlenoraIoError> {
        self.rifiuti.get(&layer.0).cloned()
    }
    fn proposte(&self, layer: LayerId) -> Proposte {
        self.proposte.get(&layer.0).cloned().unwrap_or_default()
    }
    fn layers(&self) -> &[LayerContract] {
        &self.layers
    }
    fn fidelity_assessment(&self) -> plenora_io_core::FidelityAssessment {
        plenora_io_core::FidelityAssessment::for_format(
            DESCRIPTOR.id(),
            DESCRIPTOR.fidelity_class(),
        )
    }
    fn open_layer_reader(&self, request: &ReadRequest) -> Result<Box<dyn LayerReader>> {
        if !self.layers.iter().any(|layer| layer.id == request.layer) {
            return Err(plenora_io_model::error_table::Situation::MissingLayer.error());
        }

        plenora_io_core::validate_read_projection(&DESCRIPTOR, request)?;
        if let Some(error) = self.rifiuto_del_layer(request.layer) {
            return Err(error);
        }
        let index = self
            .layers
            .iter()
            .position(|layer| layer.id == request.layer)
            .ok_or_else(|| plenora_io_model::error_table::Situation::MissingLayer.error())?;
        let (layout, spool) = self.contents[index]
            .as_ref()
            .ok_or_else(|| sheet_error(plenora_io_model::CapabilityReason::ObjectEmpty))?;
        let loss = layout.loss.clone();
        let layout = layout.clone();
        let spool = Arc::clone(spool);
        let layer = self.layers[index].clone();
        let cancellation = request.cancellation.clone();
        let batch_sizer = plenora_io_core::AdaptiveBatchSizer::new(
            layer.contract.schema.as_ref(),
            request.batch_target,
        );
        let reader = self.reader_gate.open(request.layer, || {
            spawn_xlsx_reader(spool, layout, batch_sizer, layer, cancellation.clone())
        })?;
        Ok(plenora_io_core::with_cancellation(
            loss_table::with_native_report(reader, loss),
            request.cancellation.clone(),
        ))
    }
}

#[derive(Clone, Copy)]
enum XlsxGeomSpec {
    None,
    Wkt(u32),
    Xy(u32, u32),
}

#[derive(Clone)]
struct XlsxLayout {
    loss: LossReport,
    attrs: Vec<(u32, ColType)>,
    schema: SchemaRef,
    data_rows: usize,
    /// Geometria dichiarata senza CRS: il foglio si descrive e non si legge.
    rifiuto: Option<PlenoraIoError>,
    /// Le colonne che dichiarerebbero una geometria, quando non ne e'
    /// dichiarata una.
    proposte: Proposte,
}

#[derive(Clone, Copy)]
struct SheetBounds {
    start: (u32, u32),
    end: (u32, u32),
}

// --- scrittura -------------------------------------------------------------

struct XlsWriterState {
    metadata_check: plenora_io_core::property_plan::NativeMetadataCheck,
    loss: LossReport,
    path: PathBuf,
    durable: bool,
    xy: bool,
    batches: Vec<RecordBatch>,
    wkb_limits: WkbLimits,
    max_output_bytes: u64,
    /// Scadenza e cancellazione, per l'ultimo controllo prima del rename.
    contesto: plenora_io_model::budget::PipelineContext,
}

// Usata come funzione in `map_err`: la firma per valore è imposta dal punto di
// chiamata, prenderla per riferimento costringerebbe a chiusure inutili.
#[allow(clippy::needless_pass_by_value)]
fn xls_err(e: rust_xlsxwriter::XlsxError) -> PlenoraIoError {
    err(&PublicMessage::CuratedPair("XLSX:", classe_xlsx(&e)))
}

/// Classe statica di un errore `rust_xlsxwriter`, per i messaggi pubblici.
///
/// Dodici percorsi di scrittura passavano da `xls_err`, e tutti riportavano il
/// `Display` della dipendenza. Non e' un rischio teorico: sette varianti di
/// `XlsxError` **portano il nome del foglio come dato** — `SheetnameReused`,
/// `SheetnameLengthExceeded`, `UnknownWorksheetNameOrIndex` e le altre — e il
/// nome del foglio viene dal file letto o dal piano di scrittura.
///
/// Come `classe_sqlite` in `driver-gpkg`: un vocabolario nostro, chiuso, che
/// tiene distinte le cause senza far uscire nulla e che non cambia se la
/// dipendenza riscrive i propri testi.
const fn classe_xlsx(errore: &rust_xlsxwriter::XlsxError) -> &'static str {
    use rust_xlsxwriter::XlsxError as E;
    match errore {
        E::RowColumnLimitError => "riga o colonna oltre il limite del formato",
        E::SheetnameCannotBeBlank(_) => "nome del foglio vuoto",
        E::SheetnameLengthExceeded(_) => "nome del foglio troppo lungo",
        E::SheetnameReused(_) => "nome del foglio gia' usato",
        E::SheetnameContainsInvalidCharacter(_) => "nome del foglio con caratteri non ammessi",
        E::SheetnameStartsOrEndsWithApostrophe(_) => "nome del foglio delimitato da apostrofi",
        E::MaxStringLengthExceeded => "stringa oltre il limite del formato",
        E::UnknownWorksheetNameOrIndex(_) => "foglio inesistente",
        E::ParameterError(_) => "parametro non valido",
        E::IoError(_) => "errore di I/O",
        E::ZipError(_) => "errore del contenitore ZIP",
        _ => "altro",
    }
}

fn write_cell(
    sheet: &mut rust_xlsxwriter::Worksheet,
    r: u32,
    c: u16,
    array: &ValidatedArray,
    row: usize,
    empty_cells: &mut BTreeSet<String>,
) -> Result<()> {
    match array.json(row)? {
        JsonValue::Null => {}
        JsonValue::Bool(b) => {
            sheet.write_boolean(r, c, b).map_err(xls_err)?;
        }
        JsonValue::Number(n) => {
            let value = n
                .as_f64()
                // Il valore non esce: e' una cella del dataset in ingresso.
                .ok_or_else(|| {
                    err(&PublicMessage::Curated(
                        "numero non rappresentabile come f64 in XLSX",
                    ))
                })?;
            // Dominio intero sicuro di binary64. Anche fuori da esso alcuni
            // interi sono esatti, ma il renderer decimale del writer puo'
            // emettere un altro intero che si arrotonda allo stesso float.
            let integer = n
                .as_i64()
                .map(i128::from)
                .or_else(|| n.as_u64().map(i128::from));
            if integer.is_some_and(|original| original.abs() > (1_i128 << 53)) {
                return Err(err(&PublicMessage::Curated(
                    "intero fuori dal dominio esatto supportato da XLSX",
                ))
                .during(ErrorPhase::Finalize));
            }
            sheet.write_number(r, c, value).map_err(xls_err)?;
        }
        JsonValue::String(s) => {
            if s.is_empty() {
                empty_cells.insert(rust_xlsxwriter::utility::row_col_to_cell(r, c));
                sheet.write_string(r, c, " ").map_err(xls_err)?;
                return Ok(());
            }
            if s.contains(['\u{fffe}', '\u{ffff}']) {
                return Err(err(&PublicMessage::Curated(
                    "carattere XLSX non conservabile in rilettura",
                ))
                .during(ErrorPhase::Finalize));
            }
            sheet.write_string(r, c, &s).map_err(xls_err)?;
        }
        other => {
            sheet
                .write_string(r, c, other.to_string())
                .map_err(xls_err)?;
        }
    }
    Ok(())
}

impl FormatWriter for XlsWriterState {
    fn write(&mut self, batch: &RecordBatch) -> Result<()> {
        self.batches.push(batch.clone());
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // Serialization and verification precede the single publish point.
    fn finish(mut self: Box<Self>) -> Result<Published> {
        let mut wb = Workbook::new();
        let sheet = wb.add_worksheet();
        let limits = self.wkb_limits;
        let mut wrote_header = false;
        let mut r: u32 = 0;
        let mut empty_cells = BTreeSet::new();

        for batch in &self.batches {
            let cells = ValidatedArray::columns(batch.columns())?;
            let schema = batch.schema();
            let geom_idx = geometry_index(&schema);
            let geom_col = geom_idx
                .map(|index| {
                    batch
                        .column(index)
                        .as_any()
                        .downcast_ref::<BinaryArray>()
                        .ok_or_else(|| {
                            err(&PublicMessage::Curated("colonna geometria non binaria"))
                        })
                })
                .transpose()?;

            if !wrote_header {
                let mut col: u16 = 0;
                for (i, f) in schema.fields().iter().enumerate() {
                    if Some(i) != geom_idx {
                        sheet.write_string(0, col, f.name()).map_err(xls_err)?;
                        col += 1;
                    }
                }
                if geom_idx.is_none() {
                } else if self.xy {
                    sheet.write_string(0, col, "x").map_err(xls_err)?;
                    sheet.write_string(0, col + 1, "y").map_err(xls_err)?;
                } else {
                    sheet.write_string(0, col, "geometry").map_err(xls_err)?;
                }
                wrote_header = true;
                r = 1;
            }

            for row in 0..batch.num_rows() {
                let mut col: u16 = 0;
                for (i, _) in schema.fields().iter().enumerate() {
                    if Some(i) != geom_idx {
                        write_cell(sheet, r, col, &cells[i], row, &mut empty_cells)?;
                        col += 1;
                    }
                }
                // A null geometry still occupies a row. An omitted trailing
                // cell disappears from the workbook range on read; whitespace
                // is an explicit null WKT/XY token and keeps the row present.
                if geom_col.is_some_and(|column| column.is_null(row)) {
                    sheet.write_string(r, col, " ").map_err(xls_err)?;
                }
                if let Some(geom_col) = geom_col.filter(|column| !column.is_null(row)) {
                    // `Finalize` e non `Write`: il writer XLSX accumula i batch e
                    // materializza il foglio in `finish`, che e' dove siamo. E'
                    // la stessa fase che `scrittura_limitata` dichiara li'.
                    let g = decode_wkb(geom_col.value(row), &limits)
                        .map_err(|errore| errore.during(plenora_io_model::ErrorPhase::Finalize))?;
                    if self.xy {
                        match &g.value {
                            WkbValue::Point(point) if g.dimensions == CoordinateDimensions::Xy => {
                                sheet.write_number(r, col, point.x).map_err(xls_err)?;
                                sheet.write_number(r, col + 1, point.y).map_err(xls_err)?;
                            }
                            _ => {
                                return Err(err(&PublicMessage::Curated(
                                    "encoding xy richiede geometrie Point strettamente XY",
                                )))
                            }
                        }
                    } else {
                        sheet
                            .write_string(
                                r,
                                col,
                                format_wkt(&g).map_err(|errore| {
                                    errore.during(plenora_io_model::ErrorPhase::Finalize)
                                })?,
                            )
                            .map_err(xls_err)?;
                    }
                }
                r += 1;
            }
        }

        let buf = empty_strings::encode(wb.save_to_buffer().map_err(xls_err)?, &empty_cells)?;
        let mut temp = tempfile::Builder::new().suffix(".xlsx").tempfile_in(
            self.path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new(".")),
        )?;
        temp.as_file_mut().write_all(&buf)?;
        temp.as_file_mut().flush()?;
        self.loss.merge(&self.metadata_check.compare(
            &XlsDriver,
            plenora_io_core::loss_table::NativeDriver::Xls,
            temp.path(),
        )?);
        let (bytes, outcome) = publish_file_atomic_limited(
            temp,
            &self.path,
            self.durable,
            self.max_output_bytes,
            &self.contesto,
        )?;
        Ok(Published {
            bytes,
            loss: self.loss,
            fidelity: plenora_io_core::FidelityAssessment::lossless(),
            outcome,
        })
    }
}

fn data_to_string(d: &Data) -> String {
    match d {
        Data::String(s) => s.clone(),
        Data::Empty => String::new(),
        other => other.to_string(),
    }
}

fn classify_data(data: &Data) -> Result<ObservedValueClass> {
    Ok(match data {
        Data::Int(value) => classify_i64(*value),
        Data::Float(value) if value.is_finite() => ObservedValueClass::Number,
        Data::String(_) | Data::DateTimeIso(_) | Data::DurationIso(_) => ObservedValueClass::Text,
        Data::Bool(_) => ObservedValueClass::Boolean,
        Data::Empty => ObservedValueClass::Null,
        Data::DateTime(_) => {
            return Err(err(&PublicMessage::Curated(
                "data seriale XLSX richiede epoca e stile del workbook",
            )))
        }
        Data::Error(_) => {
            return Err(err(&PublicMessage::Curated(
                "cella errore XLSX non supportata",
            )))
        }
        Data::Float(_) => return Err(err(&PublicMessage::Curated("numero XLSX non finito"))),
    })
}

/// Il foglio **non** dichiara le proprie dimensioni.
///
/// `<dimension>` e' opzionale in ECMA-376, e `calamine` non distingue fra
/// «assente» e «presente e pari a `A1:A1`»: in entrambi i casi restituisce la
/// cornice di una cella sola. La distinzione richiederebbe di portare il nome
/// dell'elemento attraverso il pre-filtro XML, il cui confine e' dichiarato
/// come una decisione e non come una correzione.
///
/// Non la si paga: nel caso ambiguo -- un foglio che dichiara `A1:A1` e scrive
/// altrove -- ricavare i limiti dalle celle e' cio' che la specifica prescrive
/// comunque, perche' l'elemento e' un suggerimento. La severita' resta dove
/// serve: una cornice dichiarata **non degenere** e contraddetta dalle celle
/// e' un file che si contraddice, e viene rifiutata come prima.
const fn cornice_non_dichiarata(bounds: SheetBounds) -> bool {
    bounds.start.0 == bounds.end.0
        && bounds.start.1 == bounds.end.1
        && bounds.start.0 == 0
        && bounds.start.1 == 0
}

/// I limiti **ricavati dalle celle**, sotto le quote di lettura.
///
/// La scansione e' O(celle) in tempo e O(1) in memoria, e le quote si applicano
/// mentre scorre e non dopo: un foglio che omette `<dimension>` non ha un
/// numero di colonne da leggere prima di aprirlo, e senza questo tetto
/// omettere l'elemento sarebbe il modo di farsi allocare una riga larga a
/// piacere.
fn limiti_osservati<RS>(
    reader: &mut LettoreCelleSorvegliato<'_, RS>,
    quote: XlsxQuote,
    cancellation: &CancellationToken,
) -> Result<SheetBounds>
where
    RS: Read + Seek,
{
    let mut estremi: Option<SheetBounds> = None;
    let mut celle = 0usize;
    while let Some((riga, colonna, _)) = reader.prossima_cella()? {
        celle = celle.saturating_add(1);
        check_cancelled_periodically(cancellation, ErrorPhase::Read, celle)?;
        let cornice = estremi.get_or_insert(SheetBounds {
            start: (riga, colonna),
            end: (riga, colonna),
        });
        cornice.start.0 = cornice.start.0.min(riga);
        cornice.start.1 = cornice.start.1.min(colonna);
        cornice.end.0 = cornice.end.0.max(riga);
        cornice.end.1 = cornice.end.1.max(colonna);
        let larghezza = data_row_width(*cornice)?;
        if larghezza > quote.colonne {
            return Err(plenora_io_model::quota::Quota::Columns
                .exceeded(plenora_io_model::ErrorPhase::Read));
        }
        let righe = data_row_count(*cornice)?;
        if righe > quote.righe {
            return Err(
                plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
            );
        }
    }
    // Nessuna cella: si restituisce la cornice degenere, e a dire che il foglio
    // e' vuoto resta il conteggio delle celle di `infer_layout`. Deciderlo qui
    // vorrebbe dire due punti che pronunciano lo stesso rifiuto.
    Ok(estremi.unwrap_or(SheetBounds {
        start: (0, 0),
        end: (0, 0),
    }))
}

fn data_row_width(bounds: SheetBounds) -> Result<usize> {
    bounds
        .end
        .1
        .checked_sub(bounds.start.1)
        .and_then(|width| width.checked_add(1))
        .and_then(|width| usize::try_from(width).ok())
        .ok_or_else(|| err(&PublicMessage::Curated("dimensioni XLSX non valide")))
}

fn data_row_count(bounds: SheetBounds) -> Result<usize> {
    bounds
        .end
        .0
        .checked_sub(bounds.start.0)
        .and_then(|rows| usize::try_from(rows).ok())
        .ok_or_else(|| err(&PublicMessage::Curated("dimensioni XLSX non valide")))
}

fn for_each_dense_row<RS, F>(
    reader: &mut LettoreCelleSorvegliato<'_, RS>,
    bounds: SheetBounds,
    cancellation: &CancellationToken,
    mut visit: F,
) -> Result<usize>
where
    RS: Read + Seek,
    F: FnMut(u32, &[Data]) -> Result<bool>,
{
    let width = data_row_width(bounds)?;
    let mut pending: Option<(u32, u32, Data)> = None;
    let mut observed_cells = 0usize;

    for (row_index, row) in (bounds.start.0..=bounds.end.0).enumerate() {
        check_cancelled_periodically(cancellation, ErrorPhase::Read, row_index)?;
        let mut values = vec![Data::Empty; width];
        loop {
            let next = if let Some(cell) = pending.take() {
                Some(cell)
            } else {
                let cell = reader.prossima_cella()?;
                if cell.is_some() {
                    observed_cells += 1;
                }
                cell
            };
            let Some((cell_row, cell_column, value)) = next else {
                break;
            };
            if cell_row > row {
                pending = Some((cell_row, cell_column, value));
                break;
            }
            if cell_row < row {
                return Err(err(&PublicMessage::Curated(
                    "ordine delle celle XLSX non monotono",
                )));
            }
            if cell_column < bounds.start.1 || cell_column > bounds.end.1 {
                return Err(err(&PublicMessage::Curated(
                    "cella XLSX fuori dalle dimensioni dichiarate",
                )));
            }
            let offset = usize::try_from(cell_column - bounds.start.1).map_err(|_| {
                err(&PublicMessage::Curated(
                    "indice colonna XLSX non rappresentabile",
                ))
            })?;
            values[offset] = value;
        }
        if !visit(row, &values)? {
            break;
        }
    }
    Ok(observed_cells)
}

fn resolve_geometry(
    headers: &[String],
    start_column: u32,
    opts: &BTreeMap<String, String>,
) -> Result<(XlsxGeomSpec, BTreeSet<u32>)> {
    // Un nome che l'intestazione ripete e' ambiguo: prendere la prima
    // occorrenza sceglieva in silenzio da quale colonna leggere la geometria.
    let index = |name: &str, assente: &'static str, ambigua: &'static str| -> Result<u32> {
        match colonna_per_nome(headers, name) {
            ColonnaPerNome::Unica(offset) => u32::try_from(offset)
                .ok()
                .and_then(|offset| start_column.checked_add(offset))
                .ok_or_else(|| {
                    err(&PublicMessage::Curated(
                        "indice colonna XLSX non rappresentabile",
                    ))
                }),
            ColonnaPerNome::Assente => Err(
                plenora_io_model::error_table::Situation::MissingOptionColumn
                    .error_with(&PublicMessage::Curated(assente)),
            ),
            ColonnaPerNome::Ambigua => Err(
                plenora_io_model::error_table::Situation::InvalidConfiguration
                    .error_with(&PublicMessage::Curated(ambigua)),
            ),
        }
    };
    // Due dichiarazioni di geometria per lo stesso layer: vinceva `wkt_column`
    // e le colonne x/y uscivano come attributi, una scelta fatta al posto di
    // chi legge. La richiesta si contraddice, e si corregge la richiesta.
    if opts.contains_key("wkt_column")
        && (opts.contains_key("x_column") || opts.contains_key("y_column"))
    {
        return Err(PlenoraIoError::redatto(
            plenora_io_model::IoErrorCode::Generic,
            plenora_io_model::ErrorCategory::InvalidConfiguration,
            plenora_io_model::ErrorPhase::Validate,
            plenora_io_model::RemoteEffect::None,
            plenora_io_model::RetryDisposition::Never,
            &PublicMessage::Curated(
                "xlsx: wkt_column esclude x_column e y_column; dichiarare una sola geometria",
            ),
        ));
    }
    if let Some(wkt_name) = opts.get("wkt_column") {
        // I nomi delle colonne non escono: sono valori d'opzione, e l'unico
        // testo runtime ammesso e' il token del validatore centrale, che qui
        // non c'e' — `wkt_column` e' `Testo`, quindi lo schema lo accetta e il
        // rifiuto nasce dal confronto con l'intestazione di questo foglio.
        let column = index(
            wkt_name,
            "colonna WKT assente dall'intestazione",
            "colonna WKT ambigua: il nome compare piu' volte nell'intestazione",
        )?;
        return Ok((XlsxGeomSpec::Wkt(column), BTreeSet::from([column])));
    }
    if let (Some(x_name), Some(y_name)) = (opts.get("x_column"), opts.get("y_column")) {
        let x_column = index(
            x_name,
            "colonna X assente dall'intestazione",
            "colonna X ambigua: il nome compare piu' volte nell'intestazione",
        )?;
        let y_column = index(
            y_name,
            "colonna Y assente dall'intestazione",
            "colonna Y ambigua: il nome compare piu' volte nell'intestazione",
        )?;
        return Ok((
            XlsxGeomSpec::Xy(x_column, y_column),
            BTreeSet::from([x_column, y_column]),
        ));
    }
    if !opts.contains_key("x_column") && !opts.contains_key("y_column") {
        return Ok((XlsxGeomSpec::None, BTreeSet::new()));
    }
    Err(
        plenora_io_model::error_table::Situation::InvalidConfiguration.error_with(
            &PublicMessage::Curated("specificare entrambe le opzioni x_column e y_column"),
        ),
    )
}

fn cell_at(row: &[Data], bounds: SheetBounds, column: u32) -> Result<&Data> {
    let offset = column
        .checked_sub(bounds.start.1)
        .and_then(|offset| usize::try_from(offset).ok())
        .ok_or_else(|| err(&PublicMessage::Curated("indice colonna XLSX non valido")))?;
    row.get(offset).ok_or_else(|| {
        err(&PublicMessage::Curated(
            "riga XLSX fuori dalle dimensioni dichiarate",
        ))
    })
}

fn encode_geometry_cell(
    row: &[Data],
    bounds: SheetBounds,
    geom: XlsxGeomSpec,
    cella_wkt: WkbLimits,
    detected_dimensions: &mut BTreeSet<CoordinateDimensions>,
    detected_types: &mut BTreeSet<GeometryType>,
    wkb_buffer: &mut Vec<u8>,
) -> Result<bool> {
    match geom {
        XlsxGeomSpec::None => return Ok(false),
        XlsxGeomSpec::Wkt(column) => {
            let text = data_to_string(cell_at(row, bounds, column)?);
            if text.trim().is_empty() {
                return Ok(false);
            }
            // Cap sulla lunghezza della cella WKT prima di costruire l'AST.
            // Da S5 e' la quota **configurata** dal chiamante: chi stringe
            // `--max-wkb-cell-bytes` vede il rifiuto qui, dove l'AST verrebbe
            // allocato, invece che dopo.
            // `infer_layout` gira dentro `open`, come l'inferenza del CSV.
            let geometry = parse_wkt_bounded(text.trim(), &cella_wkt)
                .map_err(|errore| errore.during(plenora_io_model::ErrorPhase::Read))?;
            detected_dimensions.insert(geometry.dimensions);
            detected_types.insert(geometry.geometry_type());
            wkb_buffer.clear();
            plenora_io_model::wkb::encode_wkb_into_bounded(
                &geometry,
                WkbFlavor::Iso,
                wkb_buffer,
                cella_wkt.max_cell_bytes,
            )?;
        }
        XlsxGeomSpec::Xy(x_column, y_column) => {
            let x = coordinate_cell(Some(cell_at(row, bounds, x_column)?), "X")?;
            let y = coordinate_cell(Some(cell_at(row, bounds, y_column)?), "Y")?;
            match (x, y) {
                (Some(x), Some(y)) => {
                    let geometry = WkbGeometry {
                        value: WkbValue::Point(WkbCoordinate {
                            x,
                            y,
                            z: None,
                            m: None,
                        }),
                        dimensions: CoordinateDimensions::Xy,
                        srid: None,
                    };
                    wkb_buffer.clear();
                    plenora_io_model::wkb::encode_wkb_into_bounded(
                        &geometry,
                        WkbFlavor::Iso,
                        wkb_buffer,
                        cella_wkt.max_cell_bytes,
                    )?;
                }
                (None, None) => return Ok(false),
                _ => {
                    return Err(err(&PublicMessage::Curated(
                        "geometria XY incompleta: X e Y devono essere entrambi presenti",
                    )))
                }
            }
        }
    }
    Ok(true)
}

const SPOOL_NULL_GEOMETRY: u32 = u32::MAX;
const SPOOL_NULL: u8 = 0;
const SPOOL_INTEGER: u8 = 1;
const SPOOL_NUMBER: u8 = 2;
const SPOOL_BOOLEAN: u8 = 3;
const SPOOL_TEXT: u8 = 4;

/// La lunghezza di un payload dello spool, nei quattro byte che il formato le
/// riserva.
///
/// Estratta dai due chiamanti -- `geometry` e `data` -- perche' dove stava non
/// era provabile: la applicano alla lunghezza di una **fetta vera**, e una
/// fetta oltre i quattro gibibyte non e' costruibile in una sonda senza
/// allocarla. Qui la lunghezza e' un argomento, e il rifiuto si prova con un
/// numero.
///
/// Il messaggio arriva dal chiamante e non e' un dettaglio: chi legge deve
/// sapere se a non entrare sia una geometria o un testo, perche' le due cose si
/// riducono in modi diversi.
///
/// # Errors
///
/// [`PlenoraIoError`] con categoria `ResourceLimit` se la lunghezza non entra
/// in `u32`.
fn lunghezza_dello_spool(byte: usize, oltre_il_tetto: &'static str) -> Result<u32> {
    u32::try_from(byte)
        .map_err(|_| PlenoraIoError::limite_redatto(&PublicMessage::Curated(oltre_il_tetto)))
}

struct BoundedSpoolWriter<'a> {
    writer: BufWriter<&'a std::fs::File>,
    bytes: u64,
    limit: u64,
    budget: OperationBudget,
    /// Le prenotazioni di spill restano vive quanto il file temporaneo.
    ///
    /// Nel modello legacy si faceva `commit`, cioe' consumo definitivo: la
    /// quota non tornava mai, nemmeno dopo che il file era stato rimosso. Nel
    /// modello unificato lo spill e' occupazione trattenuta e la `SpillLease`
    /// la restituisce al drop, insieme allo spool che l'ha creata.
    leases: Vec<SpillLease>,
}

impl<'a> BoundedSpoolWriter<'a> {
    fn new(file: &'a std::fs::File, limit: u64, budget: OperationBudget) -> Self {
        Self {
            writer: BufWriter::new(file),
            bytes: 0,
            limit,
            budget,
            leases: Vec::new(),
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        // Una fetta vuota non occupa spool e non prenota niente.
        //
        // Senza questo ritorno la scrittura chiedeva `lease_spill(0)`, che nel
        // modello di budget e' un errore -- «una lease deve essere maggiore di
        // zero» -- e un `.xlsx` conforme con una cella di testo esplicitamente
        // vuota veniva rifiutato come se avesse superato una quota. Il ramo
        // non e' una scorciatoia: zero byte scritti sono zero byte contati, e
        // `write_all(&[])` era gia' un'operazione senza effetto.
        if bytes.is_empty() {
            return Ok(());
        }
        let length = u64::try_from(bytes.len())
            .map_err(|_| err(&PublicMessage::Curated("spool XLSX non rappresentabile")))?;
        let next = self.bytes.checked_add(length).ok_or_else(|| {
            err(&PublicMessage::Curated(
                "dimensione spool XLSX fuori intervallo",
            ))
        })?;
        if next > self.limit {
            return Err(plenora_io_model::quota::Quota::InputBytes
                .exceeded(plenora_io_model::ErrorPhase::Read));
        }
        let lease = self.budget.context().lease_spill(length)?;
        self.writer.write_all(bytes)?;
        self.leases.push(lease);
        self.bytes = next;
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }

    fn geometry(&mut self, value: Option<&[u8]>) -> Result<()> {
        let length = match value {
            None => SPOOL_NULL_GEOMETRY,
            Some(bytes) => {
                lunghezza_dello_spool(bytes.len(), "geometria XLSX troppo grande per lo spool")?
            }
        };
        self.write(&length.to_le_bytes())?;
        if let Some(bytes) = value {
            self.write(bytes)?;
        }
        Ok(())
    }

    fn data(&mut self, value: &Data) -> Result<()> {
        classify_data(value)?;
        match value {
            Data::Int(value) => {
                self.write(&[SPOOL_INTEGER])?;
                self.write(&value.to_le_bytes())
            }
            Data::Float(value) if value.is_finite() => {
                self.write(&[SPOOL_NUMBER])?;
                self.write(&value.to_le_bytes())
            }
            Data::Bool(value) => self.write(&[SPOOL_BOOLEAN, u8::from(*value)]),
            Data::String(value) | Data::DateTimeIso(value) | Data::DurationIso(value) => {
                let bytes = value.as_bytes();
                let length =
                    lunghezza_dello_spool(bytes.len(), "testo XLSX troppo grande per lo spool")?;
                self.write(&[SPOOL_TEXT])?;
                self.write(&length.to_le_bytes())?;
                self.write(bytes)
            }
            Data::Empty => self.write(&[SPOOL_NULL]),
            Data::DateTime(_) | Data::Error(_) | Data::Float(_) => Err(err(
                &PublicMessage::Curated("cella XLSX non rappresentabile nello spool"),
            )),
        }
    }
}

// Inferenza di layout e contratto in una sola passata sul foglio: le fasi
// (intestazioni, accumulatori di tipo, spool) condividono lo stato riga per riga
// e separarle non ridurrebbe la complessità, solo la leggibilità.
/// Le tre quote che l'inferenza del layout consulta.
///
/// Un config privato tipizzato invece di un `Limits` intero: sono i soli
/// valori usati, e nel modello unificato quel tipo non esiste. Tenerli
/// insieme evita anche di allungare la lista dei parametri oltre il tetto.
#[derive(Clone, Copy)]
struct XlsxQuote {
    layer: u64,
    colonne: usize,
    righe: usize,
    byte_ingresso: u64,
    /// Tetto sui byte di una cella WKT, applicato **prima** di costruire
    /// l'AST. Fino a S5 il percorso di produzione usava qui il default del
    /// contratto, quindi `--max-wkb-cell-bytes` non arrivava all'inferenza.
    cella_wkt: WkbLimits,
}

impl XlsxQuote {
    fn from_read_options(opts: &ReadOptions) -> Self {
        Self {
            layer: 0,
            colonne: opts.max_columns(),
            righe: opts.max_rows(),
            byte_ingresso: opts.max_input_bytes(),
            cella_wkt: opts.wkb_limits(),
        }
    }
}

/// Crea l'inode dello spool nella directory che l'operatore ha scelto.
///
/// # Il difetto che questa estrazione corregge
///
/// `infer_layout` creava il file con `NamedTempFile::new()`, che usa la
/// directory temporanea di sistema e **ignora** `PLENORA_SPILL_DIR`. La
/// documentazione dichiara che quella variabile sceglie dove vive lo spill; chi
/// la impostava per mettere lo spill su un volume capiente vedeva lo spool
/// XLSX finire altrove lo stesso, e se ne accorgeva a disco pieno.
///
/// # Perche' e' una funzione e non due righe
///
/// Il fallimento della creazione e' un errore d'ambiente, e dentro
/// `infer_layout` non era raggiungibile da nessuna prova: la directory la
/// sceglieva la libreria. Qui la directory e' un argomento, e una che non
/// esiste si passa senza toccare l'ambiente del processo -- che gli altri test
/// condividono.
///
/// # Errors
///
/// [`PlenoraIoError`] se la directory non ospita un file temporaneo nuovo.
fn crea_lo_spool(directory: &std::path::Path) -> Result<Arc<tempfile::NamedTempFile>> {
    tempfile::NamedTempFile::new_in(directory)
        .map(Arc::new)
        .map_err(|_| err(&PublicMessage::Curated("spool XLSX non creabile")))
}

// La passata condivide quote, metadati temporali e budget senza stato globale.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn infer_layout<RS>(
    workbook: &mut Xlsx<RS>,
    sheet: &str,
    opts: &BTreeMap<String, String>,
    crs: Option<&str>,
    cancellation: &CancellationToken,
    quote: XlsxQuote,
    styles: &NativeStyles,
    budget: &OperationBudget,
) -> Result<(XlsxLayout, DataContract, Arc<tempfile::NamedTempFile>)>
where
    RS: Read + Seek,
{
    check_cancelled(cancellation, ErrorPhase::Read)?;
    // Tre aperture del lettore di celle, e non una: la cornice dichiarata, la
    // scansione che la ricava quando non c'e', e la passata vera. Il costo e'
    // una rilettura delle celle **solo** nel foglio che omette `<dimension>`;
    // quello che la dichiara apre due volte e scorre una volta sola.
    let dichiarate = {
        let mut sonda = LettoreCelleSorvegliato::nuovo(workbook, sheet)?;
        sonda.dimensioni()?
    };
    let bounds = if cornice_non_dichiarata(dichiarate) {
        let mut scansione = LettoreCelleSorvegliato::nuovo(workbook, sheet)?;
        limiti_osservati(&mut scansione, quote, cancellation)?
    } else {
        dichiarate
    };
    let epoch = styles.epoch;
    let mut reader = LettoreCelleSorvegliato::nuovo(workbook, sheet)?;
    let width = data_row_width(bounds)?;
    let row_count = data_row_count(bounds)?;
    if width > quote.colonne {
        return Err(
            plenora_io_model::quota::Quota::Columns.exceeded(plenora_io_model::ErrorPhase::Read)
        );
    }
    if row_count > quote.righe {
        return Err(
            plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
        );
    }

    let mut native_loss = LossReport::default();
    for (element, count) in [
        (NativeElement::Formula, styles.formulas),
        (NativeElement::NumericFormat, styles.numeric_formats),
        (NativeElement::NumberPrecision, styles.changed_numbers),
    ] {
        loss_table::observe_native(
            &mut native_loss,
            (NativeDriver::Xls, TransportDirection::Read),
            element,
            count,
            quote.layer,
            None,
        );
    }
    let mut headers: Option<Vec<String>> = None;
    let mut geom = None;
    let mut geom_columns = BTreeSet::new();
    let mut accumulators: Vec<TypeAccumulator> = Vec::new();
    let mut non_text_cells: Vec<u64> = Vec::new();
    let mut temporal = vec![None; width];
    let mut ordinary = vec![false; width];
    let mut detected_dimensions = BTreeSet::new();
    let mut detected_types = BTreeSet::new();
    let spool = crea_lo_spool(&plenora_io_core::driver::spool::spill_directory()?)?;
    let mut spool_writer =
        BoundedSpoolWriter::new(spool.as_file(), quote.byte_ingresso, budget.clone());
    let mut wkb_buffer = Vec::new();
    let observed_cells =
        for_each_dense_row(&mut reader, bounds, cancellation, |row_index, row| {
            budget.context().ensure_active()?;
            if row_index == bounds.start.0 {
                if row.iter().all(|cell| matches!(cell, Data::Empty)) {
                    return Err(sheet_error(plenora_io_model::CapabilityReason::ObjectEmpty));
                }
                let row_headers: Vec<String> = row.iter().map(data_to_string).collect();
                let (resolved_geom, resolved_columns) =
                    resolve_geometry(&row_headers, bounds.start.1, opts)?;
                accumulators = vec![TypeAccumulator::default(); width - resolved_columns.len()];
                non_text_cells = vec![0; accumulators.len()];
                geom = Some(resolved_geom);
                geom_columns = resolved_columns;
                headers = Some(row_headers);
                return Ok(true);
            }
            let resolved_geom =
                geom.ok_or_else(|| err(&PublicMessage::Curated("intestazione XLSX assente")))?;
            if matches!(resolved_geom, XlsxGeomSpec::Xy(_, _)) {
                for &column in &geom_columns {
                    if let Data::String(text) = &row[(column - bounds.start.1) as usize] {
                        loss_table::observe_native(
                            &mut native_loss,
                            (NativeDriver::Xls, TransportDirection::Read),
                            NativeElement::CoordinatePrecision,
                            u64::from(driver_common::decimal_value_changes(text)),
                            quote.layer,
                            Some(u64::from(column)),
                        );
                    }
                }
            }
            let has_geometry = encode_geometry_cell(
                row,
                bounds,
                resolved_geom,
                quote.cella_wkt,
                &mut detected_dimensions,
                &mut detected_types,
                &mut wkb_buffer,
            )?;
            spool_writer.geometry(has_geometry.then_some(wkb_buffer.as_slice()))?;
            let mut attribute_index = 0usize;
            for (offset, data) in row.iter().enumerate() {
                let column = bounds
                    .start
                    .1
                    .checked_add(
                        u32::try_from(offset)
                            .map_err(|_| err(&PublicMessage::Curated("troppe colonne XLSX")))?,
                    )
                    .ok_or_else(|| {
                        err(&PublicMessage::Curated(
                            "indice colonna XLSX fuori intervallo",
                        ))
                    })?;
                if geom_columns.contains(&column) {
                    continue;
                }
                if let Some(value) = styles.temporal(data, row_index, column) {
                    let (kind, ticks) = date_native::convert(
                        value,
                        epoch,
                        styles.date_only(row_index, column),
                        styles.time_only(row_index, column),
                    )?;
                    if ordinary[attribute_index]
                        || temporal[attribute_index].is_some_and(|old| old != kind)
                    {
                        return Err(err(&PublicMessage::Curated(
                            "colonna XLSX con tipi temporali misti non supportata",
                        )));
                    }
                    temporal[attribute_index] = Some(kind);
                    accumulators[attribute_index].observe(ObservedValueClass::Integer);
                    spool_writer.data(&Data::Int(ticks))?;
                } else {
                    if !matches!(data, Data::Empty) {
                        ordinary[attribute_index] = true;
                        if temporal[attribute_index].is_some() {
                            return Err(err(&PublicMessage::Curated(
                                "colonna XLSX con tipi temporali misti non supportata",
                            )));
                        }
                    }
                    let class = classify_data(data)?;
                    if !matches!(class, ObservedValueClass::Null | ObservedValueClass::Text) {
                        non_text_cells[attribute_index] += 1;
                    }
                    accumulators[attribute_index].observe(class);
                    spool_writer.data(data)?;
                }
                attribute_index += 1;
            }
            Ok(true)
        })?;
    spool_writer.finish()?;
    if observed_cells == 0 {
        return Err(sheet_error(plenora_io_model::CapabilityReason::ObjectEmpty));
    }
    let headers =
        headers.ok_or_else(|| err(&PublicMessage::Curated("intestazione XLSX assente")))?;
    let geom =
        geom.ok_or_else(|| err(&PublicMessage::Curated("geometria XLSX non configurata")))?;

    let columns: Vec<_> = geom_columns
        .iter()
        .map(|column| (column - bounds.start.1) as usize)
        .collect();
    native_loss.merge(&loss_table::tabular_geometry_report(
        NativeDriver::Xls,
        &headers,
        &columns,
        matches!(geom, XlsxGeomSpec::Xy(_, _)),
        quote.layer,
    ));
    if matches!(geom, XlsxGeomSpec::Xy(_, _)) {
        detected_dimensions.insert(CoordinateDimensions::Xy);
        detected_types.insert(GeometryType::Point);
    }
    let dimensions = if detected_dimensions.len() == 1 {
        detected_dimensions
            .iter()
            .next()
            .copied()
            .unwrap_or(CoordinateDimensions::Unknown)
    } else {
        CoordinateDimensions::Unknown
    };
    // Il genere con la regola comune dei driver: prima un elenco proprio, che
    // distingueva le maiuscole (`epsg:4326` era ignoto) e non conosceva
    // `EPSG:3857`.
    let mut rifiuto = None;
    let geometry_contract = if matches!(geom, XlsxGeomSpec::None) {
        None
    } else {
        let crs_dichiarato = match crs {
            Some(crs) => {
                let kind = plenora_io_model::crs::crs_kind_for(Some(crs), None, "xls")?;
                // Come il CSV: con le colonne di coordinate la x e' l'est; una
                // colonna WKT non fissa l'ordine e la richiesta non lo dice
                // (GEO-002).
                let crs_dichiarato = ResolvedCrs::new(Some(crs.to_owned()), kind, None);
                CrsResolution::from(match geom {
                    XlsxGeomSpec::Xy(_, _) => crs_dichiarato.stored_east_first(),
                    XlsxGeomSpec::Wkt(_) | XlsxGeomSpec::None => crs_dichiarato,
                })
            }
            // Geometria senza CRS: il foglio si descrive, non si legge, e il
            // codice dice che cosa manca.
            None => {
                let mut errore = plenora_io_model::error_table::Situation::CrsRequired.error();
                errore.driver = Some("xls".to_owned());
                rifiuto = Some(errore);
                CrsResolution::Missing
            }
        };
        let mut geometry_contract =
            GeometryColumnContract::wkb_xy(FieldId(0), GEOMETRY, crs_dichiarato, true);
        geometry_contract.dimensions = dimensions;
        geometry_contract.set_exact_geometry_types(detected_types.into_iter().collect());
        geometry_contract.native_metadata.insert(
            "xlsx.geometry_encoding".to_owned(),
            if matches!(geom, XlsxGeomSpec::Wkt(_)) {
                "wkt"
            } else {
                "xy_columns"
            }
            .to_owned(),
        );
        Some(geometry_contract)
    };
    let mut fields = Vec::new();
    if let Some(geometry) = &geometry_contract {
        fields.push(with_geometry_contract_metadata(
            &driver_common::geometry_field_opzionale(GEOMETRY, geometry.crs.id()),
            geometry,
        ));
    }
    let mut attrs = Vec::with_capacity(accumulators.len());
    let mut attribute_index = 0usize;
    for (offset, name) in headers.iter().enumerate() {
        let column = bounds
            .start
            .1
            .checked_add(
                u32::try_from(offset)
                    .map_err(|_| err(&PublicMessage::Curated("troppe colonne XLSX")))?,
            )
            .ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "indice colonna XLSX fuori intervallo",
                ))
            })?;
        if geom_columns.contains(&column) {
            continue;
        }
        let column_type = accumulators[attribute_index].column_type();
        if column_type == ColType::Text && temporal[attribute_index].is_none() {
            // The final column type, not the presence of inference, determines
            // whether native numbers/booleans actually become strings.
            loss_table::observe_native(
                &mut native_loss,
                (NativeDriver::Xls, TransportDirection::Read),
                NativeElement::Inference,
                non_text_cells[attribute_index],
                quote.layer,
                Some(u64::from(column)),
            );
        }
        fields.push(Field::new(
            name,
            temporal[attribute_index]
                .map_or_else(|| column_type.arrow_data_type(), NativeKind::data_type),
            true,
        ));
        attrs.push((column, column_type));
        attribute_index += 1;
    }

    // Senza geometria dichiarata, le colonne che potrebbero dichiararla: dal
    // nome e dal tipo inferito, con la tabella comune di `driver-common`.
    let proposte = if geometry_contract.is_none() {
        Proposte {
            geometry: driver_common::proposte_geometria(
                &fields
                    .iter()
                    .map(|field| {
                        (
                            field.name().as_str(),
                            driver_common::ClasseColonna::di(field.data_type()),
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            ..Proposte::default()
        }
    } else {
        Proposte::default()
    };
    let schema: SchemaRef = Arc::new(Schema::new(fields));
    let contract = if let Some(geometry) = geometry_contract {
        DataContract::new(
            plenora_io_model::geometry::schema_from_native_fields(&schema, &geometry),
            Some(geometry),
        )
    } else {
        DataContract::new(schema, None)
    };
    let schema = contract.schema.clone();
    Ok((
        XlsxLayout {
            loss: native_loss,
            attrs,
            schema,
            data_rows: row_count,
            rifiuto,
            proposte,
        },
        contract,
        spool,
    ))
}

fn finish_read_batch(
    schema: &SchemaRef,
    geometry: &mut BinaryBuilder,
    attributes: &mut [InferredColumnBuilder],
    row_count: usize,
) -> Result<RecordBatch> {
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(1 + attributes.len());
    if schema.fields().len() > attributes.len() {
        arrays.push(Arc::new(geometry.finish()));
    } else {
        let _ = geometry.finish();
    }
    for builder in attributes {
        let array = builder.finish();
        arrays.push(date_native::restore(
            array,
            schema.field(arrays.len()).data_type(),
        )?);
    }
    let options = RecordBatchOptions::new().with_row_count(Some(row_count));
    RecordBatch::try_new_with_options(schema.clone(), arrays, &options)
        .map_err(|_| err(&PublicMessage::Curated("batch XLSX non costruibile")))
}

fn read_spool_exact(reader: &mut impl Read, bytes: &mut [u8]) -> Result<()> {
    reader
        .read_exact(bytes)
        .map_err(|_| err(&PublicMessage::Curated("spool XLSX troncato o illeggibile")))
}

fn read_spool_geometry(
    reader: &mut impl Read,
    builder: &mut BinaryBuilder,
    buffer: &mut Vec<u8>,
) -> Result<()> {
    let mut length_bytes = [0u8; 4];
    read_spool_exact(reader, &mut length_bytes)?;
    let length = u32::from_le_bytes(length_bytes);
    if length == SPOOL_NULL_GEOMETRY {
        builder.append_null();
        return Ok(());
    }
    let length = usize::try_from(length).map_err(|_| {
        err(&PublicMessage::Curated(
            "lunghezza geometria spool non valida",
        ))
    })?;
    buffer.resize(length, 0);
    read_spool_exact(reader, buffer)?;
    builder.append_value(buffer.as_slice());
    Ok(())
}

fn read_spool_data(
    reader: &mut impl Read,
    builder: &mut InferredColumnBuilder,
    buffer: &mut Vec<u8>,
) -> Result<()> {
    let mut tag = [0u8; 1];
    read_spool_exact(reader, &mut tag)?;
    match tag[0] {
        SPOOL_NULL => {
            builder.append_null();
            Ok(())
        }
        SPOOL_INTEGER => {
            let mut bytes = [0u8; 8];
            read_spool_exact(reader, &mut bytes)?;
            builder.append_i64(i64::from_le_bytes(bytes))
        }
        SPOOL_NUMBER => {
            let mut bytes = [0u8; 8];
            read_spool_exact(reader, &mut bytes)?;
            builder.append_f64(f64::from_le_bytes(bytes))
        }
        SPOOL_BOOLEAN => {
            let mut value = [0u8; 1];
            read_spool_exact(reader, &mut value)?;
            match value[0] {
                0 => builder.append_bool(false),
                1 => builder.append_bool(true),
                _ => Err(err(&PublicMessage::Curated(
                    "booleano spool XLSX non valido",
                ))),
            }
        }
        SPOOL_TEXT => {
            let mut length = [0u8; 4];
            read_spool_exact(reader, &mut length)?;
            let length = usize::try_from(u32::from_le_bytes(length))
                .map_err(|_| err(&PublicMessage::Curated("lunghezza testo spool non valida")))?;
            buffer.resize(length, 0);
            read_spool_exact(reader, buffer)?;
            let text = std::str::from_utf8(buffer)
                .map_err(|_| err(&PublicMessage::Curated("testo spool XLSX non UTF-8")))?;
            builder.append_str(text)
        }
        _ => Err(err(&PublicMessage::Curated("tag spool XLSX non valido"))),
    }
}

fn spawn_xlsx_reader(
    spool: Arc<tempfile::NamedTempFile>,
    layout: XlsxLayout,
    mut batch_sizer: plenora_io_core::AdaptiveBatchSizer,
    layer: LayerContract,
    cancellation: CancellationToken,
) -> Result<Box<dyn LayerReader>> {
    spawn_batch_reader(DESCRIPTOR.id(), layer, 2, move |emitter: BatchEmitter| {
        let file = spool.reopen()?;
        let mut reader = BufReader::new(file);
        let mut geometry = BinaryBuilder::new();
        let mut attributes: Vec<InferredColumnBuilder> = layout
            .attrs
            .iter()
            .map(|(_, column_type)| InferredColumnBuilder::new(*column_type))
            .collect();
        let mut geometry_buffer = Vec::new();
        let mut text_buffer = Vec::new();
        let mut rows_in_batch = 0usize;
        for row_index in 0..layout.data_rows {
            check_cancelled_periodically(&cancellation, ErrorPhase::Read, row_index)?;
            read_spool_geometry(&mut reader, &mut geometry, &mut geometry_buffer)?;
            for builder in &mut attributes {
                read_spool_data(&mut reader, builder, &mut text_buffer)?;
            }
            rows_in_batch += 1;
            if rows_in_batch >= batch_sizer.rows() {
                let batch = finish_read_batch(
                    &layout.schema,
                    &mut geometry,
                    &mut attributes,
                    rows_in_batch,
                )?;
                plenora_io_core::driver::validate_external_batch(
                    &batch,
                    plenora_io_model::ErrorPhase::Read,
                )?;
                batch_sizer.observe(&batch);
                rows_in_batch = 0;
                if !emitter.send(batch) {
                    return Ok(());
                }
            }
        }
        if rows_in_batch > 0 {
            let batch = finish_read_batch(
                &layout.schema,
                &mut geometry,
                &mut attributes,
                rows_in_batch,
            )?;
            if !emitter.send(batch) {
                return Ok(());
            }
        }
        Ok(())
    })
}

fn coordinate_cell(cell: Option<&Data>, axis: &'static str) -> Result<Option<f64>> {
    const MAX_EXACT_F64_INTEGER: i64 = 1_i64 << 53;

    let value = match cell {
        None | Some(Data::Empty) => return Ok(None),
        Some(Data::Float(value)) if value.is_finite() => *value,
        Some(Data::Int(value))
            if *value >= -MAX_EXACT_F64_INTEGER && *value <= MAX_EXACT_F64_INTEGER =>
        {
            // La guardia limita |value| a 2^53: la conversione a f64 è esatta,
            // nessuna perdita di precisione possibile.
            #[allow(clippy::cast_precision_loss)]
            {
                *value as f64
            }
        }
        Some(Data::String(value)) if value.trim().is_empty() => return Ok(None),
        Some(Data::String(value)) => value
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| {
                err(&PublicMessage::CuratedPair(
                    "coordinata non numerica o non finita sull'asse",
                    axis,
                ))
            })?,
        Some(_) => {
            return Err(err(&PublicMessage::CuratedPair(
                "coordinata non numerica, non finita o non rappresentabile senza perdita \
                 sull'asse",
                axis,
            )))
        }
    };
    Ok(Some(value))
}

#[cfg(test)]
mod tests;

/// Materialize a bounded XML prefix before handing a worksheet to Calamine.
#[allow(clippy::case_sensitive_file_extension_comparisons)] // OPC part names are case sensitive.
fn prefix_workbook(
    path: &SourceData,
    limit: u64,
    opts: &ReadOptions,
) -> Result<tempfile::NamedTempFile> {
    use quick_xml::events::Event;
    let mut source = zip::ZipArchive::new(path.open()?)
        .map_err(|_| err(&PublicMessage::Curated("contenitore XLSX non valido")))?;
    let temporary = tempfile::Builder::new()
        .suffix(".xlsx")
        .tempfile_in(plenora_io_core::driver::spool::spill_directory()?)?;
    let mut output = zip::ZipWriter::new(temporary.reopen()?);
    for index in 0..source.len() {
        opts.ensure_active()?;
        let member = source
            .by_index(index)
            .map_err(|_| err(&PublicMessage::Curated("membro XLSX non leggibile")))?;
        let name = member
            .name()
            .map_err(|_| err(&PublicMessage::Curated("nome membro XLSX non valido")))?
            .into_owned();
        if !name.starts_with("xl/worksheets/") || !name.ends_with(".xml") {
            output
                .raw_copy_file(member)
                .map_err(|_| err(&PublicMessage::Curated("copia metadati XLSX fallita")))?;
            continue;
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .map_err(|_| err(&PublicMessage::Curated("spool XLSX non creabile")))?;
        let mut reader = quick_xml::Reader::from_reader(quick_xml::encoding::DecodingReader::new(
            BufReader::new(member),
        ));
        let mut writer = quick_xml::Writer::new(&mut output);
        let mut buffer = Vec::new();
        let mut stack: Vec<String> = Vec::new();
        let mut rows = 0_u64;
        let mut first_row = None;
        let mut current_row = 0_u64;
        let mut first_column = None;
        loop {
            opts.ensure_active()?;
            let event = reader
                .read_event_into(&mut buffer)
                .map_err(|_| err(&PublicMessage::Curated("XML XLSX non valido nel prefisso")))?;
            if matches!(event, Event::Eof) {
                break;
            }
            // The original dimension includes the unobserved suffix. Let the
            // existing layout scanner infer dimensions from the bounded copy.
            if matches!(&event, Event::Empty(e) if e.local_name().as_ref() == "dimension") {
                buffer.clear();
                continue;
            }
            if let Event::Start(element) | Event::Empty(element) = &event {
                if first_column.is_none() && element.local_name().as_ref() == "c" {
                    first_column = prefix_cell_column(element)?;
                }
                if element.local_name().as_ref() == "row" {
                    current_row = prefix_row_number(element, current_row.saturating_add(1))?;
                    let first = *first_row.get_or_insert(current_row);
                    if current_row > first.saturating_add(limit) {
                        // Sparse worksheets contain implicit empty rows. Materialize
                        // the final empty cell so dimension inference retains them.
                        complete_sparse_prefix(
                            &mut writer,
                            first.saturating_add(limit),
                            first_column.as_deref().unwrap_or("A"),
                            &stack,
                        )?;
                        break;
                    }
                    rows = current_row.saturating_sub(first);
                }
            }
            let row_end = match &event {
                Event::Start(e) => {
                    stack.push(e.name().as_ref().to_owned());
                    false
                }
                Event::End(e) => {
                    stack.pop();
                    e.local_name().as_ref() == "row"
                }
                Event::Empty(e) => e.local_name().as_ref() == "row",
                _ => false,
            };
            writer
                .write_event(event)
                .map_err(|_| err(&PublicMessage::Curated("scrittura prefisso XLSX fallita")))?;
            if row_end {
                rows += 1;
            }
            if rows >= limit.saturating_add(1) {
                close_xml_prefix(&mut writer, &stack)?;
                break;
            }
            buffer.clear();
        }
    }
    let file = output
        .finish()
        .map_err(|_| err(&PublicMessage::Curated("chiusura spool XLSX fallita")))?;
    if file.metadata()?.len() > opts.max_input_bytes() {
        return Err(plenora_io_model::quota::Quota::InputBytes.exceeded(ErrorPhase::Read));
    }
    Ok(temporary)
}

fn prefix_row_number(element: &quick_xml::events::BytesStart<'_>, implicit: u64) -> Result<u64> {
    for attribute in element.attributes() {
        let attribute =
            attribute.map_err(|_| err(&PublicMessage::Curated("attributo XML XLSX non valido")))?;
        if attribute.key.as_ref() == "r" {
            return attribute
                .value
                .parse::<u64>()
                .map_err(|_| err(&PublicMessage::Curated("indice riga XLSX non valido")));
        }
    }
    Ok(implicit)
}

fn complete_sparse_prefix<W: std::io::Write>(
    writer: &mut quick_xml::Writer<W>,
    last: u64,
    column: &str,
    stack: &[String],
) -> Result<()> {
    use quick_xml::events::{BytesEnd, BytesStart, Event};
    let last = last.to_string();
    let mut row = BytesStart::new("row");
    row.push_attribute(("r", last.as_str()));
    writer.write_event(Event::Start(row))?;
    let reference = format!("{column}{last}");
    let mut cell = BytesStart::new("c");
    cell.push_attribute(("r", reference.as_str()));
    writer.write_event(Event::Empty(cell))?;
    writer.write_event(Event::End(BytesEnd::new("row")))?;
    for name in stack.iter().rev() {
        writer.write_event(Event::End(BytesEnd::new(name)))?;
    }
    Ok(())
}

fn prefix_cell_column(element: &quick_xml::events::BytesStart<'_>) -> Result<Option<String>> {
    for attribute in element.attributes() {
        let attribute =
            attribute.map_err(|_| err(&PublicMessage::Curated("attributo XML XLSX non valido")))?;
        if attribute.key.as_ref() == "r" {
            return Ok(Some(
                attribute
                    .value
                    .chars()
                    .take_while(char::is_ascii_alphabetic)
                    .collect(),
            ));
        }
    }
    Ok(None)
}

fn close_xml_prefix<W: std::io::Write>(
    writer: &mut quick_xml::Writer<W>,
    stack: &[String],
) -> Result<()> {
    for name in stack.iter().rev() {
        writer
            .write_event(quick_xml::events::Event::End(
                quick_xml::events::BytesEnd::new(name),
            ))
            .map_err(|_| err(&PublicMessage::Curated("chiusura prefisso XLSX fallita")))?;
    }
    Ok(())
}

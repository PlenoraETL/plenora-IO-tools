//! driver-shp — Shapefile ⇄ `RecordBatch`. Le shape XY/M/Z diventano WKB
//! `geoarrow.wkb` XY/XYM/XYZ/XYZM senza passare da `geo-types`; il dbf fornisce
//! gli attributi e il `.prj` (o `assume_crs`) il CRS.
//!
//! Scrittura (Fase 2B): capability-check fail-closed (`ENGINEERING.md § Pipeline di scrittura (capability-check`)) — nomi campo dbf
//! ≤10 char (imposto da `FieldName`), tipo geometria unico per file (imposto da
//! shapefile). Il publish **multi-file** espone entrambe le modalità di `ENGINEERING.md § Pipeline di scrittura:`
//! `*.shp.d` è uno `ShapefileDirectoryDataset` pubblicato con un unico rename
//! atomico; `*.shp` è un `LooseShapefileSet` compatibile, pubblicato con rename
//! ordinati e `.shp` per ultimo. `.prj` è scritto se c'è una definizione WKT o
//! per WGS84; nessuna riproiezione (`PRODUCT.md § CRS`).
#![forbid(unsafe_code)]

use plenora_io_core::crs_output::{self, CrsOutput};

use plenora_io_core::crs_evidence;

use driver_common::inferred_columns::InferredColumns;

use plenora_io_core::options::FormatOptions;
use serde_json::Value as JsonValue;

use plenora_io_model::diagnostics::DiagnosticCause;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arrow_array::builder::BinaryBuilder;
use arrow_array::{Array, BinaryArray, RecordBatch};
#[cfg(test)]
use arrow_schema::DataType;
use arrow_schema::{Field, Schema, SchemaRef};
use shapefile::dbase::{FieldValue, Record, TableWriterBuilder};
use shapefile::{
    Multipoint, MultipointM, MultipointZ, Point, PointM, PointZ, Polygon, PolygonM, PolygonRing,
    PolygonZ, Polyline, PolylineM, PolylineZ, Shape, ShapeReader, ShapeType, Writer, NO_DATA,
};

#[cfg(test)]
use driver_common::geometry_field;
use driver_common::{
    classify_i64, geometry_index, ColType, InferredColumnBuilder, ObservedValueClass,
    ValidatedArray,
};
use plenora_io_core::descriptor::FormatDescriptor;
use plenora_io_core::driver::{
    spawn_batch_reader, BatchEmitter, FormatDriver, FormatWriter, LayerReader, OpenDatasetHandle,
    Published, ReadOptions, Sink, Source, WriteOptions,
};
use plenora_io_core::loss::LossReport;
use plenora_io_core::loss_table::{
    native_write_report, observe_native, NativeDriver, NativeElement, TransportDirection,
};

use plenora_io_core::publish::{
    create_staged_dir, publish_dir_atomic, publish_files_ordered_limited,
};
use plenora_io_core::request::{BatchTarget, ProjectionMode, ReadRequest, ReadScope};
use plenora_io_core::{with_write_validation, write_row_rejection, WritePlan};
use plenora_io_model::contract::{
    CoordinateDimensions, DataContract, FieldId, GeometryColumnContract, GeometryType,
    LayerContract, LayerId,
};
use plenora_io_model::crs::{CrsResolution, RawCrs, ResolvedCrs};
use plenora_io_model::geometry::{with_geometry_contract_metadata, GEO_CRS_KEY};
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::proposte::{FonteRighe, PropostaCrs, Proposte, RagioneCrs, RigheStimate};
use plenora_io_model::wkb::{
    decode_wkb, encode_wkb, WkbCoordinate, WkbFlavor, WkbGeometry, WkbValue,
};
use plenora_io_model::{
    NumeroStrutturale, PlenoraIoError, PublicMessage, Result, RowDiagnosticExample,
    RowDiagnosticKey, RowDiagnosticKeyState, RowDiagnosticScope, RowDiagnostics,
    RowDiagnosticsCompleteness, ROW_DIAGNOSTICS_CONTRACT, ROW_DIAGNOSTICS_INDEX_BASIS,
};

mod aperto;
mod dbf_fidelity;
use aperto::{FileAperto, ShapefileAperto, Sorgenti};

const GEOMETRY: &str = "geometry";
const DIRECTORY_DATASET_SUFFIX: &str = ".shp.d";
use plenora_io_core::registry::descrittori::shp::DIRECTORY_DATASET_MODE;
use plenora_io_core::registry::descrittori::shp::LOOSE_SET_MODE;
const DBF_HEADER_SIZE: usize = 32;
const DBF_FIELD_DESCRIPTOR_SIZE: usize = 32;
const DBF_HEADER_TERMINATOR_SIZE: usize = 1;
/// Il byte di flag di cancellazione che apre ogni record.
const DBF_DELETION_FLAG_SIZE: usize = 1;
/// Il valore di quel byte quando la riga e' cancellata.
const DBF_RECORD_CANCELLATO: u8 = b'*';
/// Terminatore obbligatorio dei descrittori DBF.
const DBF_HEADER_TERMINATOR: u8 = 0x0d;
/// L'intestazione DBF come posizione di ricerca: i descrittori cominciano li'.
const SHP_HEADER_SIZE_DBF: u64 = 32;
#[cfg(test)]
const DBF_FIELD_NAME_SIZE: usize = 11;
const DBF_VISUAL_FOXPRO_VERSION: u8 = 0x30;
/// I byte di versione che **`dbase`** tratta come Visual `FoxPro`.
///
/// Sono tre valori e non un intervallo: e' la tabella di `Version::from(u8)`
/// della crate esterna, e derivarla da una regola significherebbe indovinare
/// che cosa un'altra libreria fara' di un byte. `DBF_VISUAL_FOXPRO_VERSION`
/// resta il solo `0x30` perche' descrive il file che **noi** scriviamo.
const DBF_VERSIONI_VISUAL_FOXPRO: [u8; 3] = [0x30, 0x31, 0x32];
const SHP_HEADER_SIZE: usize = 100;
/// Le stesse misure in `i64`, perche' l'aritmetica di validazione ci lavora
/// dentro: convertirle a ogni uso aggiungerebbe conversioni fallibili a valori
/// che sono costanti di formato.
const SHP_HEADER_BYTE: i64 = 100;
const SHP_HEADER_PAROLE: i64 = 50;
const SHP_RECORD_HEADER_BYTE: i64 = 8;
const SHX_RECORD_BYTE: i64 = 8;
/// Massimo numero di parole raddoppiabile in i32 dal decoder.
const SHP_MAX_PAROLE: i64 = (i32::MAX as i64) / 2;
/// Il contenuto minimo di un record: il solo tag di tipo, quattro byte.
const SHP_MIN_PAROLE_DI_RECORD: i64 = 2;
/// I byte piu' pochi che un elemento dichiarato puo' occupare nel record:
/// quattro per un indice di parte, sedici per un punto XY. Servono a limitare
/// **cio' che viene prenotato** a cio' che il record puo' contenere.
const SHP_BYTE_PER_PARTE: i64 = 4;
const SHP_BYTE_PER_PUNTO: i64 = 16;
const DBF_VISUAL_FOXPRO_BACKLINK_SIZE: usize = 263;
#[cfg(test)]
const DEFAULT_ROW_DIAGNOSTICS_EXAMPLES_LIMIT: u64 = 64;
use plenora_io_core::registry::descrittori::shp::MAX_ROW_DIAGNOSTICS_EXAMPLES_LIMIT;
const INNER_RING_WITHOUT_OUTER_CAUSE: DiagnosticCause =
    DiagnosticCause::ShapefileInnerRingWithoutOuter;
const POLYGON_WITHOUT_OUTER_CAUSE: DiagnosticCause = DiagnosticCause::ShapefilePolygonWithoutOuter;
const UNCLOSED_RING_CAUSE: DiagnosticCause = DiagnosticCause::ShapefileUnclosedRing;
const DEGENERATE_RING_CAUSE: DiagnosticCause = DiagnosticCause::ShapefileDegenerateRing;
const ATTRIBUTE_NUMERIC_INVALID_CAUSE: DiagnosticCause =
    DiagnosticCause::ShapefileAttributeNumericInvalid;

/// Gli identificatori per cui il writer **sintetizza** una definizione, e
/// quindi scrive il `.prj` anche senza WKT in ingresso.
///
/// La lista e' una sola, e la usano due posti: `wkt_for_id`, che scrive, e la
/// capability `crs_id`, che dichiara. Tenerne due copie vorrebbe dire che il
/// giorno in cui una cresce l'altra mente, e mentirebbe proprio sulla domanda
/// «l'identificatore e' ricavabile dal file?».
pub use plenora_io_core::registry::descrittori::shp::CRS_CON_DEFINIZIONE_SINTETIZZATA;

/// WKT standard per WGS84 (accettato da GDAL), usato per il `.prj` quando la
/// sorgente dà solo il codice autorità e non una definizione WKT.
pub use plenora_io_core::registry::descrittori::shp::WGS84_WKT;

fn err(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("shp", reason)
}

#[derive(Clone, Copy)]
enum DiagnosticKeyPolicy {
    /// Espone il valore lessicale DBF soltanto quando `key_field` e' stato
    /// configurato esplicitamente e il valore e' attestabile.
    Emit,
    /// Espone esclusivamente nome campo e stato `redacted`, mai il valore DBF.
    Redact,
}

#[derive(Clone)]
struct DiagnosticKeyConfig {
    field: String,
    policy: DiagnosticKeyPolicy,
    raw_numeric_field_index: Option<usize>,
}

#[derive(Clone)]
struct ShpRowDiagnosticsConfig {
    examples_limit: u64,
    /// `None` significa che gli esempi non contengono alcun oggetto `key`;
    /// non esiste una policy implicita.
    key: Option<DiagnosticKeyConfig>,
}

impl ShpRowDiagnosticsConfig {
    fn from_options(
        options: &BTreeMap<String, String>,
        columns: &[ShpColumn],
        dbf_layout: &DbfLayout,
    ) -> Result<Self> {
        let examples_limit = FormatOptions::new(&DESCRIPTOR, options).parsed::<u64>(
            "row_diagnostics.examples_limit",
            || {
                plenora_io_model::error_table::Situation::InvalidConfiguration.error_with(
                    &PublicMessage::Curated("row_diagnostics.examples_limit deve essere un intero"),
                )
            },
        )?;
        if !(1..=MAX_ROW_DIAGNOSTICS_EXAMPLES_LIMIT).contains(&examples_limit) {
            return Err(PlenoraIoError::redatto(
                plenora_io_model::IoErrorCode::Generic,
                plenora_io_model::ErrorCategory::InvalidConfiguration,
                plenora_io_model::ErrorPhase::Validate,
                plenora_io_model::RemoteEffect::None,
                plenora_io_model::RetryDisposition::Never,
                &PublicMessage::CuratedWith(
                    "row_diagnostics.examples_limit deve essere compreso fra 1 e",
                    NumeroStrutturale::Limite(MAX_ROW_DIAGNOSTICS_EXAMPLES_LIMIT),
                ),
            ));
        }

        let key = match options.get("row_diagnostics.key_field") {
            None => {
                if options.contains_key("row_diagnostics.key_policy") {
                    return Err(PlenoraIoError::redatto(
                        plenora_io_model::IoErrorCode::Generic,
                        plenora_io_model::ErrorCategory::InvalidConfiguration,
                        plenora_io_model::ErrorPhase::Validate,
                        plenora_io_model::RemoteEffect::None,
                        plenora_io_model::RetryDisposition::Never,
                        &PublicMessage::Curated(
                            "row_diagnostics.key_policy richiede row_diagnostics.key_field",
                        ),
                    ));
                }
                None
            }
            Some(field) => {
                let _column = columns
                    .iter()
                    .find(|column| column.name == *field)
                    .ok_or_else(|| {
                        PlenoraIoError::redatto(
                            plenora_io_model::IoErrorCode::Generic,
                            plenora_io_model::ErrorCategory::InvalidConfiguration,
                            plenora_io_model::ErrorPhase::Validate,
                            plenora_io_model::RemoteEffect::None,
                            plenora_io_model::RetryDisposition::Never,
                            &PublicMessage::Curated(
                                "row_diagnostics.key_field non esiste nello schema DBF",
                            ),
                        )
                    })?;
                let policy = match options
                    .get("row_diagnostics.key_policy")
                    .map(String::as_str)
                {
                    Some("emit") => DiagnosticKeyPolicy::Emit,
                    Some("redact") => DiagnosticKeyPolicy::Redact,
                    _ => {
                        return Err(PlenoraIoError::redatto(
                            plenora_io_model::IoErrorCode::Generic,
                            plenora_io_model::ErrorCategory::InvalidConfiguration,
                            plenora_io_model::ErrorPhase::Validate,
                            plenora_io_model::RemoteEffect::None,
                            plenora_io_model::RetryDisposition::Never,
                            &PublicMessage::Curated(
                                "row_diagnostics.key_policy deve essere 'emit' o 'redact'",
                            ),
                        ))
                    }
                };
                Some(DiagnosticKeyConfig {
                    field: field.clone(),
                    policy,
                    raw_numeric_field_index: dbf_layout.fields.iter().position(|layout| {
                        layout.name == *field && matches!(layout.field_type, b'N' | b'F')
                    }),
                })
            }
        };
        Ok(Self {
            examples_limit,
            key,
        })
    }
}

struct ShpRowDiagnostics {
    config: ShpRowDiagnosticsConfig,
    counts: BTreeMap<String, u64>,
    observed_total: u64,
    examples: Vec<RowDiagnosticExample>,
}

impl ShpRowDiagnostics {
    const fn new(config: ShpRowDiagnosticsConfig) -> Self {
        Self {
            config,
            counts: BTreeMap::new(),
            observed_total: 0,
            examples: Vec::new(),
        }
    }

    const fn is_empty(&self) -> bool {
        self.observed_total == 0
    }

    fn record(
        &mut self,
        source_index: u64,
        cause: DiagnosticCause,
        _record: Option<&Record>,
        _raw_numeric_key: Option<&str>,
    ) {
        self.observed_total += 1;
        *self.counts.entry(cause.as_str().to_owned()).or_default() += 1;
        if self.examples.len() as u64 >= self.config.examples_limit {
            return;
        }
        let key = self.config.key.as_ref().map(|config| RowDiagnosticKey {
            field: config.field.clone().into(),
            state: match config.policy {
                DiagnosticKeyPolicy::Emit | DiagnosticKeyPolicy::Redact => {
                    RowDiagnosticKeyState::Redacted
                }
            },
            value: None,
        });
        self.examples.push(RowDiagnosticExample {
            source_index,
            cause,
            column: None,
            key,
            write_state: None,
        });
    }

    fn into_report(self) -> RowDiagnostics {
        let total = self.observed_total;
        self.into_report_with(RowDiagnosticsCompleteness::Complete, None, Some(total))
    }

    fn into_partial_report(self, knowledge_limit: &str) -> RowDiagnostics {
        self.into_report_with(
            RowDiagnosticsCompleteness::Partial,
            Some(vec![knowledge_limit.to_owned()]),
            None,
        )
    }

    fn into_partial_error(self, error: PlenoraIoError, knowledge_limit: &str) -> PlenoraIoError {
        if self.is_empty() {
            error
        } else {
            error.with_row_diagnostics(self.into_partial_report(knowledge_limit))
        }
    }

    fn into_report_with(
        self,
        completeness: RowDiagnosticsCompleteness,
        knowledge_limits: Option<Vec<String>>,
        total: Option<u64>,
    ) -> RowDiagnostics {
        let examples_truncated = self.observed_total > self.examples.len() as u64;
        RowDiagnostics {
            contract: ROW_DIAGNOSTICS_CONTRACT.to_owned(),
            scope: RowDiagnosticScope::Read,
            index_basis: ROW_DIAGNOSTICS_INDEX_BASIS.to_owned(),
            completeness,
            knowledge_limits,
            observed_total: self.observed_total,
            total,
            input_total: None,
            counts: self.counts,
            examples_limit: self.config.examples_limit,
            examples_truncated,
            examples: self.examples,
            diagnostic_state_counts: None,
            write_outcome: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShapefilePublishMode {
    DirectoryDataset,
    LooseSet,
}

fn is_directory_dataset_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.to_ascii_lowercase()
                .ends_with(DIRECTORY_DATASET_SUFFIX)
        })
}

/// Seleziona directory atomica o set sciolto; quest'ultimo richiede opt-in esplicito.
fn publish_mode(path: &Path, opts: &WriteOptions) -> Result<ShapefilePublishMode> {
    let inferred = if is_directory_dataset_path(path) {
        Some(ShapefilePublishMode::DirectoryDataset)
    } else if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("shp"))
    {
        // Nessuna deduzione: la scelta della forma debole appartiene a chi
        // scrive, non all'estensione che ha battuto.
        None
    } else {
        return Err(PlenoraIoError::non_supportato_redatto(&PublicMessage::Curated("l'output Shapefile deve terminare con .shp (loose set) o .shp.d (directory dataset)")));
    };
    let requested =
        match FormatOptions::new(&DESCRIPTOR, &opts.format_options).explicit("publish_mode") {
            None => None,
            Some(DIRECTORY_DATASET_MODE) => Some(ShapefilePublishMode::DirectoryDataset),
            Some(LOOSE_SET_MODE) => Some(ShapefilePublishMode::LooseSet),
            Some(_) => {
                // Il valore non esce: lo schema dichiara `publish_mode` come
                // `Enumerato`, quindi un valore diverso e' gia' stato respinto da
                // `valida_opzioni` con il suo token. Questo ramo e' difensivo.
                return Err(PlenoraIoError::non_supportato_redatto(
                    &PublicMessage::Curated(
                        "publish_mode Shapefile non valido; usare directory-dataset o loose-set",
                    ),
                ));
            }
        };
    match (inferred, requested) {
        (Some(dedotto), None) => Ok(dedotto),
        (Some(dedotto), Some(chiesto)) if chiesto == dedotto => Ok(dedotto),
        (None, Some(ShapefilePublishMode::LooseSet)) => Ok(ShapefilePublishMode::LooseSet),
        (_, Some(chiesto)) => Err(PlenoraIoError::non_supportato_redatto(
            // Entrambi sono `&'static str` del nostro enum, non testo runtime.
            &PublicMessage::CuratedPair(
                "publish_mode richiede una destinazione con suffisso",
                chiesto.destination_suffix(),
            ),
        )),
        (None, None) => Err(opt_in_loose_mancante()),
    }
}

/// Il rifiuto che chiede il consenso, e dice che cosa si stava per accettare.
///
/// La categoria e' `InvalidConfiguration` e non `Unsupported`, per la regola
/// dichiarata in [`plenora_io_model::ErrorCategory`]: il prodotto **sa** fare
/// questa scrittura, e' la richiesta a essere incompleta. Davanti a
/// `Unsupported` chi automatizza cambia driver o formato, che qui sarebbe la
/// reazione sbagliata: cio' che serve e' una riga in piu' nella richiesta.
///
/// Stesso codice e stessa fase dello scarto di `valida_opzioni`, perche' e' la
/// stessa specie di rifiuto: un'opzione di scrittura che manca.
fn opt_in_loose_mancante() -> PlenoraIoError {
    PlenoraIoError::redatto(
        plenora_io_model::IoErrorCode::Unsupported,
        plenora_io_model::ErrorCategory::InvalidConfiguration,
        plenora_io_model::ErrorPhase::Validate,
        plenora_io_model::RemoteEffect::None,
        plenora_io_model::RetryDisposition::Never,
        &PublicMessage::Curated(
            "una destinazione .shp pubblica un set di file non crash-atomic: \
             va accettata con publish_mode=loose_shapefile_set, oppure sostituita \
             da una destinazione .shp.d, che pubblica con un solo rename atomico",
        ),
    )
}

impl ShapefilePublishMode {
    const fn destination_suffix(self) -> &'static str {
        match self {
            Self::DirectoryDataset => "*.shp.d",
            Self::LooseSet => "*.shp",
        }
    }
}

fn shapefile_source_path(path: PathBuf) -> Result<PathBuf> {
    if !path.is_dir() {
        return Ok(path);
    }
    if !is_directory_dataset_path(&path) {
        return Err(PlenoraIoError::non_supportato_redatto(
            &PublicMessage::Curated("directory Shapefile non riconosciuta (atteso *.shp.d)"),
        ));
    }
    let source = plenora_io_core::dataset_files::resolve(&path.join("data.shp"))?
        // Motivo fallback: Nessun membro risolto: il controllo successivo segnala data.shp assente.
        .unwrap_or_else(|| path.join("data.shp"));
    if !source.is_file() {
        return Err(err(&PublicMessage::Curated(
            "directory dataset senza data.shp",
        )));
    }
    Ok(source)
}

use plenora_io_core::registry::descrittori::shp::DESCRIPTOR;

pub struct ShpDriver;

impl FormatDriver for ShpDriver {
    fn descriptor(&self) -> &FormatDescriptor {
        &DESCRIPTOR
    }

    #[expect(
        clippy::too_many_lines,
        reason = "apertura con inferenza, rifiuto e proposte nello stesso flusso"
    )]
    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>> {
        // Il nome logico, anche per byte e voci d'archivio (`x.shp.d` in uno ZIP).
        let source_name = source
            .nome()
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| n.to_ascii_lowercase().ends_with(".shp.d"))
            .map(|n| n[..n.len() - 6].to_owned());
        let sorgenti = std::cell::RefCell::new(None);
        let path = shapefile_source_path(
            plenora_io_core::driver::preflight_source_validated(
                self.descriptor(),
                source,
                &mut opts,
                &|path, options| {
                    let path = driver_common::structure::shapefile_main(path)?;
                    *sorgenti.borrow_mut() = Some(Sorgenti::apri(&path, options)?);
                    Ok(())
                },
            )
            .map_err(|error| driver_common::structure::con_formato_atteso("shp", error))?,
        )?;
        let sorgenti = sorgenti
            .into_inner()
            .ok_or_else(|| err(&PublicMessage::Curated("shapefile non valido")))?;
        // Motivo fallback: Nome non fornito: ricava lo stem della sorgente per identificare il layer.
        let name = source_name.unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                // Motivo fallback: Nome diagnostico stabile quando la sorgente non offre un nome UTF-8.
                .unwrap_or("layer")
                .to_owned()
        });
        let aperto = sorgenti.valida(opts.row_limit);
        let inferenza = aperto
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|aperto| infer_schema_aperto(aperto, opts.row_limit));
        let ShpInference {
            cols,
            dbf_layout,
            geometry_info,
            active_row_count,
            loss,
        } = match inferenza {
            Ok(inferenza) => inferenza,
            Err(errore) if dbf_fidelity::e_errore_di_codifica(&errore) => {
                let dbf_encoding = sorgenti.candidati(opts.row_limit)?;
                return plenora_io_core::with_read_budget(
                    Box::new(ShpDataset::rifiutato(
                        name,
                        errore,
                        Proposte {
                            dbf_encoding,
                            ..Proposte::default()
                        },
                    )),
                    &opts,
                    false,
                );
            }
            Err(errore) => return Err(errore),
        };
        let row_diagnostics =
            ShpRowDiagnosticsConfig::from_options(&opts.format_options, &cols, &dbf_layout)?;
        let crs = risolvi_crs(sorgenti.prj.clone()?, &opts)?;
        // Senza `.prj` e senza opzione la geometria e' senza CRS: il layer si
        // descrive e non si legge, con il codice stabile che dice che cosa
        // manca, e il riquadro dell'header dice se `EPSG:4326` e' un candidato.
        let (rifiuto, proposte) = if matches!(crs, CrsResolution::Missing) {
            let mut errore = plenora_io_model::error_table::Situation::CrsRequired.error();
            errore.driver = Some("shp".to_owned());
            (
                Some(errore),
                Proposte {
                    crs: proposta_crs_dal_riquadro(&sorgenti.header_shp),
                    ..Proposte::default()
                },
            )
        } else {
            (None, Proposte::default())
        };
        let righe = Some(if opts.row_limit.is_none() {
            RigheStimate {
                rows: active_row_count,
                source: FonteRighe::Exact,
            }
        } else {
            RigheStimate {
                rows: u64::from(dbf_layout.record_count),
                source: FonteRighe::Header,
            }
        });
        let mut geometry_contract =
            GeometryColumnContract::wkb_xy(FieldId(0), GEOMETRY, crs.clone(), true);
        geometry_contract.dimensions = geometry_info.dimensions;
        geometry_contract.set_exact_geometry_types(geometry_info.geometry_types);
        if let Some(shape_type) = geometry_info.shape_type {
            geometry_contract
                .native_metadata
                .insert("shp.shape_type".to_owned(), shape_type.to_owned());
        }
        if matches!(
            geometry_contract.dimensions,
            CoordinateDimensions::Xym | CoordinateDimensions::Xyzm
        ) {
            geometry_contract
                .native_metadata
                .insert("shp.measure_no_data".to_owned(), NO_DATA.to_string());
        }
        // Un CRS risolto porta un identificatore, o e' un errore: vietato
        // inventare un'etichetta Arrow. Un CRS assente non ne porta, e il
        // campo lo dice non portando la chiave.
        let crs_id = match &crs {
            CrsResolution::Resolved(risolto) => Some(resolved_crs_id(risolto)?),
            CrsResolution::DeclaredButUnresolved(_) | CrsResolution::Missing => None,
        };
        let geometry_field = with_geometry_contract_metadata(
            &driver_common::geometry_field_opzionale(GEOMETRY, crs_id),
            &geometry_contract,
        );
        let mut fields = vec![geometry_field];
        for column in &cols {
            fields.push(Field::new(
                &column.name,
                column.column_type.arrow_data_type(),
                true,
            ));
        }
        let schema: SchemaRef = Arc::new(Schema::new(fields));
        let contract =
            driver_common::schema_assembly::contract(schema, Some(geometry_contract.clone()));
        plenora_io_core::with_read_budget(
            Box::new(ShpDataset {
                layers: vec![LayerContract {
                    id: LayerId(0),
                    name,
                    contract,
                }],
                rifiuto,
                proposte,
                righe,
                contenuto: Some(ShpContenuto {
                    aperto: aperto?,
                    cols,
                    dbf_layout,
                    dimensions: geometry_contract.dimensions,
                    shape_type: geometry_info.shape_type,
                    active_row_count,
                    loss,
                    row_diagnostics,
                }),
            }),
            &opts,
            false,
        )
    }

    fn create(
        &self,
        sink: Sink,
        plan: &WritePlan,
        opts: &WriteOptions,
    ) -> Result<Box<dyn FormatWriter>> {
        self.validate_plan(plan, opts)?;
        let dest = self.prepare_sink(sink)?;
        let publish_mode = publish_mode(&dest, opts)?;
        if plan.layers.len() != 1 {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated("Shapefile: un solo layer per file"),
            ));
        }

        let layer = &plan.layers[0];
        let schema = &layer.contract.schema;
        let geom_idx = geometry_index(schema).ok_or_else(|| {
            err(&PublicMessage::Curated(
                "il contratto non ha una colonna geometria geoarrow.wkb",
            ))
        })?;

        // Capability-check (`ENGINEERING.md § Pipeline di scrittura (capability-check`)): costruisce il dbf, fail-closed sui nomi.
        // La lunghezza dei Character e' in byte della codepage del file.
        let mut table = TableWriterBuilder::with_encoding(shapefile::dbase::encoding::Unicode);
        let mut attrs: Vec<(usize, String, DbfKind)> = Vec::new();
        for (i, f) in schema.fields().iter().enumerate() {
            if i == geom_idx {
                continue;
            }
            let fname = shapefile::dbase::FieldName::try_from(f.name().as_str()).map_err(|_| {
                // Il nome viene dal piano, e chi legge l'errore ha il piano.
                PlenoraIoError::non_supportato_redatto(&PublicMessage::CuratedWith(
                    "nome campo non valido per dbf (max 10 caratteri ASCII), indice",
                    NumeroStrutturale::Indice(driver_common::saturating_u64(i)),
                ))
            })?;
            let kind = DbfKind::from(f.data_type());
            table = match kind {
                DbfKind::Char => table.add_character_field(fname, 254),
                DbfKind::Int => table.add_numeric_field(fname, 18, 0),
                DbfKind::Float => table.add_numeric_field(fname, 20, 8),
                DbfKind::Logical => table.add_logical_field(fname),
            };
            attrs.push((i, f.name().clone(), kind));
        }

        let staging = create_staged_dir(&dest)?;
        let shp_path = staging.path().join("data.shp");
        let writer = Writer::from_path(&shp_path, table)
            .map_err(|_| err(&PublicMessage::Curated("creazione dello shapefile fallita")))?;

        with_write_validation(
            Box::new(ShpWriter {
                metadata_check: plenora_io_core::property_plan::NativeMetadataCheck::new(
                    plan, opts,
                ),
                loss: native_write_report(NativeDriver::Shp, plan),
                staging: Some(staging),
                writer: Some(writer),
                dest,
                durable: opts.durable,
                publish_mode,
                attrs,
                geom_idx,
                prj: resolve_prj(layer, schema, geom_idx)?,
                shape_type: None,
                rows: 0,
                input_total: None,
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

// --- lettura streaming -----------------------------------------------------

/// Il dataset aperto: un solo layer, leggibile o rifiutato.
///
/// Un layer rifiutato (DBF che non si decodifica, geometria senza CRS) ha
/// `rifiuto` e non ha `contenuto`, o ha un contenuto che `open_layer_reader`
/// non raggiunge: `io.inspect` lo descrive con le `proposte`, `io.read` riceve
/// il rifiuto. Un rifiuto dichiarato dal driver e' uno stato enumerato per
/// l'adapter comune (`with_read_budget`), e l'apertura riesce con il layer in
/// quello stato.
struct ShpDataset {
    layers: Vec<LayerContract>,
    rifiuto: Option<PlenoraIoError>,
    proposte: Proposte,
    righe: Option<RigheStimate>,
    contenuto: Option<ShpContenuto>,
}

/// Cio' che serve a leggere: c'e' solo quando l'inferenza e' riuscita.
struct ShpContenuto {
    aperto: ShapefileAperto,
    cols: Vec<ShpColumn>,
    dbf_layout: DbfLayout,
    dimensions: CoordinateDimensions,
    shape_type: Option<&'static str>,
    active_row_count: u64,
    loss: LossReport,
    row_diagnostics: ShpRowDiagnosticsConfig,
}

impl ShpDataset {
    /// Il dataset di un DBF che non si decodifica: schema vuoto, rifiuto e
    /// proposte. Lo schema e' vuoto perche' i nomi dei campi sono proprio
    /// cio' che non si e' saputo decodificare.
    fn rifiutato(name: String, rifiuto: PlenoraIoError, proposte: Proposte) -> Self {
        Self {
            layers: vec![LayerContract {
                id: LayerId(0),
                name,
                contract: DataContract::new(Arc::new(Schema::empty()), None),
            }],
            rifiuto: Some(rifiuto),
            proposte,
            righe: None,
            contenuto: None,
        }
    }
}

/// Propone EPSG:4326 quando il riquadro gia' letto contiene coordinate geografiche finite.
fn proposta_crs_dal_riquadro(intestazione: &[u8; SHP_HEADER_SIZE]) -> Vec<PropostaCrs> {
    let coordinata = |inizio: usize| {
        let mut byte = [0_u8; 8];
        byte.copy_from_slice(&intestazione[inizio..inizio + 8]);
        f64::from_le_bytes(byte)
    };
    let (xmin, ymin, xmax, ymax) = (
        coordinata(36),
        coordinata(44),
        coordinata(52),
        coordinata(60),
    );
    let geografico = [xmin, xmax]
        .iter()
        .all(|x| x.is_finite() && (-180.0..=180.0).contains(x))
        && [ymin, ymax]
            .iter()
            .all(|y| y.is_finite() && (-90.0..=90.0).contains(y))
        && xmin <= xmax
        && ymin <= ymax;
    if geografico {
        vec![PropostaCrs {
            id: "EPSG:4326".to_owned(),
            reason: RagioneCrs::GeographicExtent,
        }]
    } else {
        Vec::new()
    }
}

impl OpenDatasetHandle for ShpDataset {
    fn layer_state(&self, layer: LayerId) -> plenora_io_core::driver::LayerReadState<'_> {
        plenora_io_core::driver::LayerReadState::single(
            &self.layers,
            layer,
            plenora_io_core::driver::LayerReadState {
                refusal: self.rifiuto.as_ref(),
                proposals: Some(&self.proposte),
                estimated_rows: self.righe,
            },
        )
    }

    fn layers(&self) -> &[LayerContract] {
        &self.layers
    }
    fn fidelity_assessment(&self) -> plenora_io_core::FidelityAssessment {
        let vuoto = LossReport::default();
        let loss = self
            .contenuto
            .as_ref()
            .map_or(&vuoto, |contenuto| &contenuto.loss);
        let mut assessment = DESCRIPTOR.fidelity_assessment().with_loss_report(loss);
        assessment.add_reason(
            plenora_io_core::loss::FidelityReasonCode::FormatConstraint,
            "DBF in fase read: la codepage dichiarata e' applicata; l'appartenenza del companion CPG al dataset non e' attestabile dai byte",
        );
        assessment
    }
    fn read_descriptor(&self) -> Option<&plenora_io_core::FormatDescriptor> {
        Some(&DESCRIPTOR)
    }
    fn open_verified_reader(
        &self,
        request: &ReadRequest,
        verified: &plenora_io_core::driver::VerifiedLayer,
    ) -> Result<Box<dyn LayerReader>> {
        let Some(contenuto) = self.contenuto.as_ref() else {
            return Err(plenora_io_model::error_table::Situation::MissingLayer.error());
        };

        let (indices, layer) = verified.projection();
        let include_geometry = indices.binary_search(&0).is_ok();
        let cols = indices
            .iter()
            .filter_map(|&index| {
                index
                    .checked_sub(1)
                    .and_then(|column_index| contenuto.cols.get(column_index))
                    .cloned()
            })
            .collect();
        let batch_sizer = request.batch_sizer(layer.contract.schema.as_ref());
        let reader = spawn_parser_aperto(ParserAperto {
            aperto: contenuto.aperto.per_scope(request.scope)?,
            schema: layer.contract.schema.clone(),
            cols,
            dbf_layout: contenuto.dbf_layout.clone(),
            dimensions: contenuto.dimensions,
            expected_shape_type: contenuto.shape_type,
            expected_active_rows: contenuto.active_row_count,
            include_geometry,
            batch_sizer,
            layer,
            loss: contenuto.loss.clone(),
            row_diagnostics: contenuto.row_diagnostics.clone(),
            scope: request.scope,
            cancellation: request.cancellation.clone(),
        })?;
        Ok(reader)
    }
}

// --- scrittura -------------------------------------------------------------

#[derive(Clone, Copy)]
enum DbfKind {
    Char,
    Int,
    Float,
    Logical,
}

impl DbfKind {
    const fn from(dt: &arrow_schema::DataType) -> Self {
        use plenora_io_core::ArrowTypeClass as C;
        match plenora_io_core::capabilities::arrow_type_class(dt) {
            C::SignedInteger | C::UnsignedInteger => Self::Int,
            C::Floating => Self::Float,
            C::Boolean => Self::Logical,
            _ => Self::Char,
        }
    }
}

struct ShpWriter {
    metadata_check: plenora_io_core::property_plan::NativeMetadataCheck,
    loss: LossReport,
    staging: Option<tempfile::TempDir>,
    writer: Option<Writer<BufWriter<File>>>,
    dest: PathBuf,
    durable: bool,
    publish_mode: ShapefilePublishMode,
    attrs: Vec<(usize, String, DbfKind)>,
    geom_idx: usize,
    prj: Option<String>,
    shape_type: Option<&'static str>,
    rows: u64,
    input_total: Option<u64>,
    wkb_limits: WkbLimits,
    max_output_bytes: u64,
    /// Scadenza e cancellazione, per l'ultimo controllo prima del rename.
    contesto: plenora_io_model::budget::PipelineContext,
}

impl FormatWriter for ShpWriter {
    fn declare_input_total(&mut self, layer: LayerId, total: u64) -> Result<()> {
        if layer.0 != 0 {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated("Shapefile supporta un solo layer"),
            ));
        }
        self.input_total = Some(total);
        Ok(())
    }

    fn write(&mut self, batch: &RecordBatch) -> Result<()> {
        use DiagnosticCause::{
            ShapefileCellNotRepresentable, ShapefileGeometryNotRepresentable,
            ShapefileGeometryTypeUnsupported, ShapefileInvalidGeometry, ShapefileMixedGeometryType,
        };
        let cells = ValidatedArray::columns(batch.columns())?;
        let geom_col = batch
            .column(self.geom_idx)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or_else(|| err(&PublicMessage::Curated("colonna geometria non binaria")))?;
        let limits = self.wkb_limits;
        let mut st = self.shape_type;
        let mut prepared = Vec::with_capacity(batch.num_rows());
        let mut rejections = Vec::new();
        for row in 0..batch.num_rows() {
            // La geometria assente **si conserva**. La specifica ESRI ammette un
            // record con shape type 0 dentro un file che ne dichiara un altro:
            // e' cosi' che si scrive una feature senza geometria, ed e' cio'
            // che ogni altra implementazione fa -- la nostra fixture canonica
            // ne contiene una, scritta da OGR, e il nostro reader la legge.
            // Rifiutarla rendeva impossibile riscrivere un file che sapevamo
            // leggere; scartare la riga avrebbe disallineato `.shp` e `.dbf`.
            if geom_col.is_null(row) {
                let mut rec = Record::default();
                let mut valid_record = true;
                for (col, name, kind) in &self.attrs {
                    let Ok(value) = cell_to_field(&cells[*col], row, *kind) else {
                        rejections.push((row, ShapefileCellNotRepresentable, name.as_str()));
                        valid_record = false;
                        break;
                    };
                    rec.insert(name.clone(), value);
                }
                if valid_record {
                    // `NullShape` non decide il tipo del file: `shape_tag` gli
                    // assegna la stringa vuota apposta, e un file di sole
                    // geometrie nulle resta senza un tipo da dichiarare.
                    prepared.push((Shape::NullShape, rec));
                }
                continue;
            }
            let Ok(geometry) = decode_wkb(geom_col.value(row), &limits) else {
                rejections.push((row, ShapefileInvalidGeometry, GEOMETRY));
                continue;
            };
            plenora_io_core::loss_table::observe_geometry_write(
                &mut self.loss,
                NativeDriver::Shp,
                &geometry,
                0,
                self.geom_idx as u64,
            );
            let Ok(shape) = shape_from_wkb(geometry) else {
                rejections.push((row, ShapefileGeometryNotRepresentable, GEOMETRY));
                continue;
            };
            // Capability-check (`ENGINEERING.md § Pipeline di scrittura (capability-check`)): un unico tipo di geometria per file.
            let tag = shape_tag(&shape);
            if tag == "unsupported" {
                rejections.push((row, ShapefileGeometryTypeUnsupported, GEOMETRY));
                continue;
            }
            if !tag.is_empty() && st.is_some_and(|existing| existing != tag) {
                rejections.push((row, ShapefileMixedGeometryType, GEOMETRY));
                continue;
            }
            let mut rec = Record::default();
            let mut valid_record = true;
            for (col, name, kind) in &self.attrs {
                let Ok(value) = cell_to_field(&cells[*col], row, *kind) else {
                    rejections.push((row, ShapefileCellNotRepresentable, name.as_str()));
                    valid_record = false;
                    break;
                };
                rec.insert(name.clone(), value);
            }
            if valid_record {
                if !tag.is_empty() && st.is_none() {
                    st = Some(tag);
                }
                prepared.push((shape, rec));
            }
        }
        if !rejections.is_empty() {
            return Err(write_row_rejection(
                "shp",
                self.rows,
                batch.num_rows(),
                &rejections,
                self.input_total,
            ));
        }
        // Il conteggio **prima** della scrittura: un lotto che farebbe
        // traboccare il contatore viene rifiutato con il writer ancora intatto,
        // invece di essere constatato dopo che le shape sono gia' sul disco.
        let righe = righe_dopo_il_lotto(self.rows, batch.num_rows())?;
        let w = self
            .writer
            .as_mut()
            .ok_or_else(|| err(&PublicMessage::Curated("writer chiuso")))?;
        for (shape, rec) in prepared {
            write_shape(w, shape, &rec)?;
        }
        self.shape_type = st;
        self.rows = righe;
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<Published> {
        // Finalizza .shp/.shx/.dbf (header + bounding box) rilasciando il writer.
        let w = self
            .writer
            .take()
            .ok_or_else(|| err(&PublicMessage::Curated("writer già chiuso")))?;
        drop(w);
        let staging = self
            .staging
            .take()
            .ok_or_else(|| err(&PublicMessage::Curated("staging mancante")))?;

        if let Some(wkt) = &self.prj {
            std::fs::write(staging.path().join("data.prj"), wkt)?;
        }

        std::fs::write(staging.path().join("data.cpg"), b"UTF-8")?;

        let dimensioni = ["dbf", "shx", "prj", "cpg", "shp"]
            .into_iter()
            .map(|ext| staging.path().join(format!("data.{ext}")))
            .filter(|path| path.exists())
            .map(|path| std::fs::metadata(path).map(|dati| dati.len()))
            .collect::<std::io::Result<Vec<_>>>()?;
        let staged_bytes = byte_dello_staging(dimensioni)?;
        if staged_bytes > self.max_output_bytes {
            // Misurata dopo la chiusura dei file: una scadenza passata li'
            // viene prima della quota.
            return Err(plenora_io_core::driver::limite_o_scadenza(
                &self.contesto,
                self.contesto
                    .output_quota(self.max_output_bytes)
                    .exceeded_measured(
                        plenora_io_model::ErrorPhase::Finalize,
                        staged_bytes,
                        self.max_output_bytes,
                    ),
                plenora_io_model::ErrorPhase::Finalize,
            ));
        }

        self.loss.merge(&self.metadata_check.compare(
            &ShpDriver,
            plenora_io_core::loss_table::NativeDriver::Shp,
            &staging.path().join("data.shp"),
        )?);
        let (bytes, outcome) = match self.publish_mode {
            ShapefilePublishMode::DirectoryDataset => {
                let outcome =
                    publish_dir_atomic(staging.path(), &self.dest, self.durable, &self.contesto)?;
                (staged_bytes, outcome)
            }
            ShapefilePublishMode::LooseSet => {
                // Companion prima, .shp marker per ultimo.
                DESCRIPTOR.files().ensure_absent(&self.dest)?;
                let files = DESCRIPTOR
                    .files()
                    .members
                    .iter()
                    .filter(|member| member.written)
                    .filter_map(|member| match member.naming {
                        plenora_io_core::dataset_files::Naming::Extension(extension) => {
                            Some(extension)
                        }
                        plenora_io_core::dataset_files::Naming::Suffix(_) => None,
                    })
                    .chain(std::iter::once("shp"))
                    .map(|extension| {
                        (
                            staging.path().join(format!("data.{extension}")),
                            plenora_io_core::dataset_files::output_companion(&self.dest, extension),
                        )
                    })
                    .filter(|(source, _)| source.exists())
                    .collect::<Vec<_>>();
                publish_files_ordered_limited(
                    &files,
                    self.durable,
                    self.max_output_bytes,
                    &self.contesto,
                )?
            }
        };
        Ok(Published {
            bytes,
            loss: self.loss.clone(),
            fidelity: plenora_io_core::FidelityAssessment::lossless(),
            outcome,
        })
    }
}

enum ShpTopology {
    Point(WkbCoordinate),
    Multipoint(Vec<WkbCoordinate>),
    Polyline(Vec<Vec<WkbCoordinate>>),
    /// `true` marks an exterior ring, `false` an interior ring.
    Polygon(Vec<(bool, Vec<WkbCoordinate>)>),
}

fn take_child(
    child: WkbGeometry,
    parent_dimensions: CoordinateDimensions,
    expected: GeometryType,
) -> Result<WkbValue> {
    if child.srid.is_some()
        || child.dimensions != parent_dimensions
        || child.geometry_type() != expected
    {
        return Err(err(&PublicMessage::Curated(
            "geometria WKB annidata incoerente per Shapefile",
        )));
    }
    Ok(child.value)
}

fn polygon_rings(
    rings: Vec<Vec<WkbCoordinate>>,
    destination: &mut Vec<(bool, Vec<WkbCoordinate>)>,
) -> Result<()> {
    if rings.is_empty() {
        return Err(err(&PublicMessage::Curated(
            "poligono vuoto non rappresentabile in Shapefile",
        )));
    }
    for (index, ring) in rings.into_iter().enumerate() {
        if ring.len() < 4 || ring.first() != ring.last() {
            return Err(err(&PublicMessage::Curated(
                "anello WKB non chiuso o con meno di quattro coordinate",
            )));
        }
        destination.push((index == 0, ring));
    }
    Ok(())
}

fn topology_from_wkb(geometry: WkbGeometry) -> Result<ShpTopology> {
    if geometry.srid.is_some() {
        return Err(err(&PublicMessage::Curated(
            "SRID embedded non rappresentabile nel payload Shapefile; usare il CRS del layer",
        )));
    }
    let dimensions = geometry.dimensions;
    match geometry.value {
        WkbValue::Point(coordinate) => Ok(ShpTopology::Point(coordinate)),
        WkbValue::MultiPoint(children) => {
            if children.is_empty() {
                return Err(err(&PublicMessage::Curated(
                    "MultiPoint vuoto non rappresentabile in Shapefile",
                )));
            }
            let mut coordinates = Vec::with_capacity(children.len());
            for child in children {
                match take_child(child, dimensions, GeometryType::Point)? {
                    WkbValue::Point(coordinate) => coordinates.push(coordinate),
                    _ => {
                        return Err(err(&PublicMessage::Curated(
                            "MultiPoint con membro non-Point",
                        )))
                    }
                }
            }
            Ok(ShpTopology::Multipoint(coordinates))
        }
        WkbValue::LineString(coordinates) => {
            if coordinates.len() < 2 {
                return Err(err(&PublicMessage::Curated(
                    "LineString con meno di due coordinate non rappresentabile in Shapefile",
                )));
            }
            Ok(ShpTopology::Polyline(vec![coordinates]))
        }
        WkbValue::MultiLineString(children) => {
            if children.is_empty() {
                return Err(err(&PublicMessage::Curated(
                    "MultiLineString vuoto non rappresentabile in Shapefile",
                )));
            }
            let mut parts = Vec::with_capacity(children.len());
            for child in children {
                match take_child(child, dimensions, GeometryType::LineString)? {
                    WkbValue::LineString(coordinates) if coordinates.len() >= 2 => {
                        parts.push(coordinates);
                    }
                    WkbValue::LineString(_) => {
                        return Err(err(&PublicMessage::Curated(
                            "parte LineString con meno di due coordinate in Shapefile",
                        )))
                    }
                    _ => {
                        return Err(err(&PublicMessage::Curated(
                            "MultiLineString con membro non-LineString",
                        )))
                    }
                }
            }
            Ok(ShpTopology::Polyline(parts))
        }
        WkbValue::Polygon(rings) => {
            let mut destination = Vec::with_capacity(rings.len());
            polygon_rings(rings, &mut destination)?;
            Ok(ShpTopology::Polygon(destination))
        }
        WkbValue::MultiPolygon(children) => {
            if children.is_empty() {
                return Err(err(&PublicMessage::Curated(
                    "MultiPolygon vuoto non rappresentabile in Shapefile",
                )));
            }
            let mut destination = Vec::new();
            for child in children {
                match take_child(child, dimensions, GeometryType::Polygon)? {
                    WkbValue::Polygon(rings) => polygon_rings(rings, &mut destination)?,
                    _ => {
                        return Err(err(&PublicMessage::Curated(
                            "MultiPolygon con membro non-Polygon",
                        )))
                    }
                }
            }
            Ok(ShpTopology::Polygon(destination))
        }
        WkbValue::GeometryCollection(_) => Err(err(&PublicMessage::Curated(
            "GeometryCollection non rappresentabile in Shapefile",
        ))),
        WkbValue::CircularString(_)
        | WkbValue::CompoundCurve(_)
        | WkbValue::CurvePolygon(_)
        | WkbValue::MultiCurve(_)
        | WkbValue::MultiSurface(_)
        | WkbValue::PolyhedralSurface(_)
        | WkbValue::Tin(_)
        | WkbValue::Triangle(_) => Err(err(&PublicMessage::Curated(
            "tipo WKB esteso non rappresentabile in Shapefile senza normalizzazione",
        ))),
    }
}

fn point_m(coordinate: WkbCoordinate) -> Result<PointM> {
    let measure = coordinate
        .m
        .ok_or_else(|| err(&PublicMessage::Curated("coordinata XYM senza ordinata M")))?;
    Ok(PointM::new(coordinate.x, coordinate.y, measure))
}

fn point_z(coordinate: WkbCoordinate, require_measure: bool) -> Result<PointZ> {
    let z = coordinate
        .z
        .ok_or_else(|| err(&PublicMessage::Curated("coordinata XYZ senza ordinata Z")))?;
    let measure = if require_measure {
        coordinate
            .m
            .ok_or_else(|| err(&PublicMessage::Curated("coordinata XYZM senza ordinata M")))?
    } else {
        NO_DATA
    };
    Ok(PointZ::new(coordinate.x, coordinate.y, z, measure))
}

fn convert_parts<T, F>(parts: Vec<Vec<WkbCoordinate>>, convert: F) -> Result<Vec<Vec<T>>>
where
    F: Fn(WkbCoordinate) -> Result<T> + Copy,
{
    parts
        .into_iter()
        .map(|part| part.into_iter().map(convert).collect())
        .collect()
}

fn convert_rings<T, F>(
    rings: Vec<(bool, Vec<WkbCoordinate>)>,
    convert: F,
) -> Result<Vec<PolygonRing<T>>>
where
    F: Fn(WkbCoordinate) -> Result<T> + Copy,
{
    rings
        .into_iter()
        .map(|(outer, ring)| {
            let points = ring.into_iter().map(convert).collect::<Result<Vec<_>>>()?;
            Ok(if outer {
                PolygonRing::Outer(points)
            } else {
                PolygonRing::Inner(points)
            })
        })
        .collect()
}

fn shape_from_wkb(geometry: WkbGeometry) -> Result<Shape> {
    let dimensions = geometry.dimensions;
    let topology = topology_from_wkb(geometry)?;
    match (dimensions, topology) {
        (CoordinateDimensions::Xy, ShpTopology::Point(c)) => Ok(Shape::Point(Point::new(c.x, c.y))),
        (CoordinateDimensions::Xym, ShpTopology::Point(c)) => Ok(Shape::PointM(point_m(c)?)),
        (CoordinateDimensions::Xyz, ShpTopology::Point(c)) => Ok(Shape::PointZ(point_z(c, false)?)),
        (CoordinateDimensions::Xyzm, ShpTopology::Point(c)) => Ok(Shape::PointZ(point_z(c, true)?)),
        (CoordinateDimensions::Xy, ShpTopology::Multipoint(coordinates)) => {
            Ok(Shape::Multipoint(Multipoint::new(
                coordinates
                    .into_iter()
                    .map(|c| Point::new(c.x, c.y))
                    .collect(),
            )))
        }
        (CoordinateDimensions::Xym, ShpTopology::Multipoint(coordinates)) => {
            let points = coordinates
                .into_iter()
                .map(point_m)
                .collect::<Result<Vec<_>>>()?;
            Ok(Shape::MultipointM(MultipointM::new(points)))
        }
        (CoordinateDimensions::Xyz, ShpTopology::Multipoint(coordinates)) => {
            let points = coordinates
                .into_iter()
                .map(|coordinate| point_z(coordinate, false))
                .collect::<Result<Vec<_>>>()?;
            Ok(Shape::MultipointZ(MultipointZ::new(points)))
        }
        (CoordinateDimensions::Xyzm, ShpTopology::Multipoint(coordinates)) => {
            let points = coordinates
                .into_iter()
                .map(|coordinate| point_z(coordinate, true))
                .collect::<Result<Vec<_>>>()?;
            Ok(Shape::MultipointZ(MultipointZ::new(points)))
        }
        (CoordinateDimensions::Xy, ShpTopology::Polyline(parts)) => {
            Ok(Shape::Polyline(Polyline::with_parts(
                parts
                    .into_iter()
                    .map(|part| part.into_iter().map(|c| Point::new(c.x, c.y)).collect())
                    .collect(),
            )))
        }
        (CoordinateDimensions::Xym, ShpTopology::Polyline(parts)) => Ok(Shape::PolylineM(
            PolylineM::with_parts(convert_parts(parts, point_m)?),
        )),
        (CoordinateDimensions::Xyz, ShpTopology::Polyline(parts)) => Ok(Shape::PolylineZ(
            PolylineZ::with_parts(convert_parts(parts, |coordinate| {
                point_z(coordinate, false)
            })?),
        )),
        (CoordinateDimensions::Xyzm, ShpTopology::Polyline(parts)) => Ok(Shape::PolylineZ(
            PolylineZ::with_parts(convert_parts(parts, |coordinate| {
                point_z(coordinate, true)
            })?),
        )),
        (CoordinateDimensions::Xy, ShpTopology::Polygon(rings)) => {
            Ok(Shape::Polygon(Polygon::with_rings(
                rings
                    .into_iter()
                    .map(|(outer, ring)| {
                        let points = ring.into_iter().map(|c| Point::new(c.x, c.y)).collect();
                        if outer {
                            PolygonRing::Outer(points)
                        } else {
                            PolygonRing::Inner(points)
                        }
                    })
                    .collect(),
            )))
        }
        (CoordinateDimensions::Xym, ShpTopology::Polygon(rings)) => Ok(Shape::PolygonM(
            PolygonM::with_rings(convert_rings(rings, point_m)?),
        )),
        (CoordinateDimensions::Xyz, ShpTopology::Polygon(rings)) => Ok(Shape::PolygonZ(
            PolygonZ::with_rings(convert_rings(rings, |coordinate| {
                point_z(coordinate, false)
            })?),
        )),
        (CoordinateDimensions::Xyzm, ShpTopology::Polygon(rings)) => Ok(Shape::PolygonZ(
            PolygonZ::with_rings(convert_rings(rings, |coordinate| {
                point_z(coordinate, true)
            })?),
        )),
        (CoordinateDimensions::Unknown, _) => Err(err(&PublicMessage::Curated(
            "dimensionalità WKB ignota non scrivibile in Shapefile",
        ))),
    }
}

const fn shape_tag(s: &Shape) -> &'static str {
    match s {
        Shape::Point(_) => "point-xy",
        Shape::PointM(_) => "point-m",
        Shape::PointZ(_) => "point-z",
        Shape::Polyline(_) => "polyline-xy",
        Shape::PolylineM(_) => "polyline-m",
        Shape::PolylineZ(_) => "polyline-z",
        Shape::Polygon(_) => "polygon-xy",
        Shape::PolygonM(_) => "polygon-m",
        Shape::PolygonZ(_) => "polygon-z",
        Shape::Multipoint(_) => "multipoint-xy",
        Shape::MultipointM(_) => "multipoint-m",
        Shape::MultipointZ(_) => "multipoint-z",
        Shape::NullShape => "",
        Shape::Multipatch(_) => "unsupported",
    }
}

/// Somma le righe scritte rifiutando il superamento del conteggio rappresentabile.
fn righe_dopo_il_lotto(gia_scritte: u64, nel_lotto: usize) -> Result<u64> {
    let troppe =
        || plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read);
    let nel_lotto = u64::try_from(nel_lotto).map_err(|_| troppe())?;
    gia_scritte.checked_add(nel_lotto).ok_or_else(troppe)
}

/// I byte dello staging, sommati senza traboccare.
///
/// Estratta da `ShpWriter::finish` per la stessa ragione: dove stava, la somma
/// prendeva le dimensioni dal filesystem, e provarne l'overflow avrebbe
/// richiesto uno staging da piu' di `u64::MAX` byte. Qui le dimensioni sono
/// l'argomento, e l'aritmetica si prova con dei numeri.
///
/// # Errors
///
/// [`PlenoraIoError`] con categoria `ResourceLimit` se la somma trabocca.
fn byte_dello_staging(dimensioni: impl IntoIterator<Item = u64>) -> Result<u64> {
    dimensioni.into_iter().try_fold(0_u64, |totale, byte| {
        totale.checked_add(byte).ok_or_else(|| {
            plenora_io_model::quota::Quota::OutputBytes
                .exceeded(plenora_io_model::ErrorPhase::Finalize)
        })
    })
}

/// Scrive la shape come tipo ESRI concreto (l'enum `Shape` non è `EsriShape`).
fn write_shape(w: &mut Writer<BufWriter<File>>, shape: Shape, rec: &Record) -> Result<()> {
    let me = |_| {
        err(&PublicMessage::Curated(
            "scrittura di un record shapefile fallita",
        ))
    };
    match shape {
        Shape::Point(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PointM(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PointZ(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::Polyline(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PolylineM(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PolylineZ(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::Polygon(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PolygonM(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::PolygonZ(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::Multipoint(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::MultipointM(s) => w.write_shape_and_record(&s, rec).map_err(me),
        Shape::MultipointZ(s) => w.write_shape_and_record(&s, rec).map_err(me),
        // Il record nullo passa dal proprio metodo del fork governato: il
        // `Shape::NullShape` di upstream non porta un valore e non implementa
        // `EsriShape`, quindi non c'e' niente da consegnare a
        // `write_shape_and_record`.
        Shape::NullShape => w.write_null_shape_and_record(rec).map_err(me),
        Shape::Multipatch(_) => Err(err(&PublicMessage::Curated(
            "Multipatch non supportato in scrittura Shapefile",
        ))),
    }
}

fn cell_to_field(array: &ValidatedArray, row: usize, kind: DbfKind) -> Result<FieldValue> {
    // Date64 ammette solo giorni interi: il renderer comune divide per il
    // giorno e non deve nascondere una frazione presente nell'input.
    if !array.is_null(row)
        && array
            .as_any()
            .downcast_ref::<arrow_array::Date64Array>()
            .is_some_and(|dates| dates.value(row) % 86_400_000 != 0)
    {
        return Err(err(&PublicMessage::Curated(
            "data DBF non rappresentabile esattamente",
        )));
    }
    let v = array.json(row)?;
    Ok(match kind {
        DbfKind::Char => FieldValue::Character(match v {
            JsonValue::Null => None,
            other => {
                let text = match other {
                    JsonValue::String(s) => s,
                    other => other.to_string(),
                };
                // UTF-8 esplicito nel builder: len misura i byte codificati,
                // non i caratteri. Mai lasciare il taglio a dbase.
                if text.len() > 254
                    || text.is_empty()
                    || text.starts_with(' ')
                    || text.ends_with(' ')
                    || text.contains('\0')
                {
                    return Err(err(&PublicMessage::Curated(
                        "testo DBF non rappresentabile esattamente",
                    )));
                }
                Some(text)
            }
        }),
        DbfKind::Int | DbfKind::Float if v.is_null() => FieldValue::Numeric(None),
        DbfKind::Int | DbfKind::Float => {
            let number = v
                .as_f64()
                .ok_or_else(|| err(&PublicMessage::Curated("numero DBF non rappresentabile")))?;
            let (width, scale) = match kind {
                DbfKind::Int => (18, 0),
                _ => (20, 8),
            };
            // Stessa formattazione di WritableAsDbaseField, prima che il
            // writer tronchi. Per gli interi confrontare il testo originale
            // evita anche le conversioni float->int saturanti ai limiti.
            let rendered = format!("{number:.scale$}");
            let exact = match kind {
                DbfKind::Int => {
                    let original = v.to_string();
                    rendered == original
                }
                _ => rendered
                    .parse::<f64>()
                    .is_ok_and(|back| back.to_bits() == number.to_bits()),
            };
            if !number.is_finite() || rendered.len() > width || !exact {
                return Err(err(&PublicMessage::Curated(
                    "numero oltre la precisione o larghezza DBF",
                )));
            }
            FieldValue::Numeric(Some(number))
        }
        DbfKind::Logical => FieldValue::Logical(v.as_bool()),
    })
}

fn wkt_for_id(id: Option<&str>) -> Option<String> {
    id.filter(|id| {
        crs_output::plan_wkt(
            Some(id),
            None,
            None,
            true,
            plenora_io_core::registry::descrittori::shp::GRAMMATICHE_DEL_PRJ,
            plenora_io_core::registry::descrittori::shp::CRS_CON_DEFINIZIONE_SINTETIZZATA,
        ) == CrsOutput::Synthesize
    })
    .map(|_| WGS84_WKT.to_owned())
}

/// Risolve la definizione CRS Shapefile nelle grammatiche supportate.
fn resolve_prj(
    layer: &plenora_io_core::WriteLayer,
    schema: &Schema,
    geom_idx: usize,
) -> Result<Option<String>> {
    if let Some(g) = &layer.contract.geometry {
        if let Some(def) = g.crs.definition() {
            let grammatica = g.resolved_crs().and_then(|crs| crs.definition_format);
            if matches!(
                crs_output::plan_wkt(
                    g.crs.id(),
                    Some(def),
                    grammatica,
                    true,
                    plenora_io_core::registry::descrittori::shp::GRAMMATICHE_DEL_PRJ,
                    plenora_io_core::registry::descrittori::shp::CRS_CON_DEFINIZIONE_SINTETIZZATA
                ),
                CrsOutput::Verbatim(_)
            ) {
                return Ok(Some(def.to_owned()));
            }
            return wkt_for_id(g.crs.id()).map(Some).ok_or_else(|| {
                PlenoraIoError::non_supportato_redatto(&PublicMessage::Curated(
                    "Shapefile: il .prj porta un WKT, e la definizione del CRS e' in un'altra \
                     grammatica che il writer non sa convertire",
                ))
            });
        }
        if let Some(wkt) = wkt_for_id(g.crs.id()) {
            return Ok(Some(wkt));
        }
    }
    let id = schema
        .field(geom_idx)
        .metadata()
        .get(GEO_CRS_KEY)
        .map(String::as_str);
    Ok(wkt_for_id(id))
}

// --- lettura: helpers ------------------------------------------------------

/// Risolve il testo PRJ gia' letto, oppure l'opzione `assume_crs`; senza entrambi restituisce Missing.
fn risolvi_crs(prj: Option<String>, opts: &ReadOptions) -> Result<CrsResolution> {
    if let Some(wkt) = prj {
        let assunta = opts.assume_crs.as_deref();

        if wkt.trim().eq_ignore_ascii_case("OGC:CRS84") {
            if assunta.is_some_and(|assunta| {
                !plenora_io_model::crs::stesso_identificatore(assunta, "OGC:CRS84")
            }) {
                return Err(contraddice_il_prj());
            }
            return Ok(ResolvedCrs::wgs84().into());
        }

        let id = plenora_io_model::crs_definizione::identificatore_wkt(&wkt, assunta)
            .map_err(|rifiuto| rifiuto.errore("shp"))?;
        let Some(id) = id else {
            let raw = RawCrs::new(wkt, None);
            return Err(PlenoraIoError::crs_non_risolto_redatto("shp", &raw));
        };

        return Ok(crs_evidence::resolve(Some(id), Some(wkt), None, DESCRIPTOR.id(), true)?.into());
    }
    let Some(id) = opts.assume_crs.as_deref() else {
        return Ok(CrsResolution::Missing);
    };

    Ok(crs_evidence::resolve(Some(id.to_owned()), None, None, DESCRIPTOR.id(), true)?.into())
}

/// Legge il PRJ come UTF-8 entro `MAX_BYTE_DEFINIZIONE_CRS`; solo `NotFound` vale assenza.
fn leggi_prj(prj: &Path) -> Result<Option<String>> {
    use plenora_io_model::crs_definizione::MAX_BYTE_DEFINIZIONE_CRS;
    let non_si_legge = || {
        PlenoraIoError::crs_redatto(&PublicMessage::Curated(
            "Shapefile: il .prj esiste ma non si legge",
        ))
    };
    let file = match aperto::apri_file(prj) {
        Ok(file) => file,
        Err(errore) if errore.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(non_si_legge()),
    };
    let mut byte = Vec::new();
    file.take(driver_common::saturating_u64(MAX_BYTE_DEFINIZIONE_CRS) + 1)
        .read_to_end(&mut byte)
        .map_err(|_| non_si_legge())?;
    if byte.len() > MAX_BYTE_DEFINIZIONE_CRS {
        let mut errore = PlenoraIoError::limite_redatto(&PublicMessage::CuratedWith(
            "Shapefile: il .prj supera il tetto, byte",
            NumeroStrutturale::Limite(driver_common::saturating_u64(MAX_BYTE_DEFINIZIONE_CRS)),
        ));
        errore.driver = Some("shp".to_owned());
        return Err(errore);
    }
    let testo = String::from_utf8(byte).map_err(|_| {
        PlenoraIoError::crs_redatto(&PublicMessage::Curated(
            "Shapefile: il .prj non e' testo UTF-8",
        ))
    })?;
    let testo = plenora_io_model::crs_definizione::senza_bom(testo);
    if testo.trim().is_empty() {
        return Err(PlenoraIoError::crs_redatto(&PublicMessage::Curated("Shapefile: .prj vuoto; ripristinare il CRS oppure rimuovere il file vuoto e fornire --assume-crs")));
    }
    Ok(Some(testo))
}

/// Forma stretta per le prove: un CRS assente e' un errore.
#[cfg(test)]
fn resolve_crs(path: &Path, opts: &ReadOptions) -> Result<ResolvedCrs> {
    match risolvi_crs(
        leggi_prj(&plenora_io_core::dataset_files::companion(path, "prj")?)?,
        opts,
    )? {
        CrsResolution::Resolved(crs) => Ok(crs),
        CrsResolution::Missing | CrsResolution::DeclaredButUnresolved(_) => {
            Err(PlenoraIoError::crs_redatto(&PublicMessage::Curated(
                "Shapefile senza .prj: fornire --assume-crs",
            )))
        }
    }
}

fn resolved_crs_id(crs: &ResolvedCrs) -> Result<&str> {
    crs.id.as_deref().ok_or_else(|| {
        PlenoraIoError::crs_redatto(&PublicMessage::Curated(
            "Shapefile: CRS risolto senza identificatore; vietato inventare un'etichetta Arrow",
        ))
    })
}

fn contraddice_il_prj() -> PlenoraIoError {
    plenora_io_model::error_table::Situation::ContradictedCrs.error()
}

/// Classe dbf per l'inferenza (Numeric/Double/Float=numero, Integer=int).
const fn classify(v: &FieldValue) -> ObservedValueClass {
    match v {
        FieldValue::Integer(_) => ObservedValueClass::Integer,
        FieldValue::Numeric(Some(_)) | FieldValue::Double(_) | FieldValue::Float(Some(_)) => {
            ObservedValueClass::Number
        }
        FieldValue::Logical(Some(_)) => ObservedValueClass::Boolean,
        FieldValue::Character(Some(_)) | FieldValue::Date(Some(_)) => ObservedValueClass::Text,
        _ => ObservedValueClass::Null,
    }
}

#[derive(Clone, Debug)]
struct DbfFieldLayout {
    name: String,
    source_name: String,
    field_type: u8,
    offset: usize,
    width: usize,
    exact_integer_slot: Option<usize>,
}

#[derive(Clone, Debug)]
struct DbfLayout {
    encoding: dbf_fidelity::TextEncoding,
    header_length: usize,
    record_length: usize,
    record_count: u32,
    fields: Vec<DbfFieldLayout>,
    exact_integer_count: usize,
}

fn leggi_descrittori_dbf(
    reader: &mut impl Read,
    decoded_names: Vec<String>,
    field_count: usize,
) -> Result<(Vec<DbfFieldLayout>, usize, usize)> {
    let mut fields = Vec::with_capacity(field_count);
    let mut seen = BTreeSet::new();
    let mut offset = 1_usize; // deletion flag
    let mut exact_integer_count = 0_usize;
    for (index, decoded_name) in decoded_names.into_iter().enumerate() {
        let mut descriptor = [0_u8; DBF_FIELD_DESCRIPTOR_SIZE];
        reader.read_exact(&mut descriptor).map_err(|_| {
            err(&PublicMessage::Curated(
                "descrittore di campo DBF incompleto",
            ))
        })?;
        let name = decoded_name.clone();
        if name.is_empty() {
            return Err(err(&PublicMessage::CuratedWith(
                "nome campo DBF vuoto, indice",
                NumeroStrutturale::Indice(driver_common::saturating_u64(index)),
            )));
        }
        let normalized = name.to_ascii_uppercase();
        if !seen.insert(normalized) {
            return Err(err(&PublicMessage::CuratedWith(
                "nomi campo DBF duplicati; il file e' rifiutato per non perdere una colonna, \
                 secondo indice",
                NumeroStrutturale::Indice(driver_common::saturating_u64(index)),
            )));
        }
        let width = usize::from(descriptor[16]);
        if width == 0 {
            return Err(err(&PublicMessage::CuratedWith(
                "campo DBF con larghezza zero, indice",
                NumeroStrutturale::Indice(driver_common::saturating_u64(index)),
            )));
        }
        let exact_integer_slot = (descriptor[11] == b'N' && descriptor[17] == 0 && width >= 10)
            .then(|| {
                let slot = exact_integer_count;
                exact_integer_count += 1;
                slot
            });
        fields.push(DbfFieldLayout {
            name,
            source_name: decoded_name,
            field_type: descriptor[11],
            offset,
            width,
            exact_integer_slot,
        });
        offset = offset.checked_add(width).ok_or_else(|| {
            err(&PublicMessage::Curated(
                "overflow nella lunghezza record DBF",
            ))
        })?;
    }
    Ok((fields, offset, exact_integer_count))
}

enum ConteggiDelRecord {
    Nessuno,
    SoloPunti,
    PartiEPunti,
}

const SHP_SCOSTAMENTO_CONTEGGI: usize = 4 + 8 * 4;

const SHP_TESTA_DEL_CONTENUTO: usize = SHP_SCOSTAMENTO_CONTEGGI + 8;
const SHP_TESTA_DEL_CONTENUTO_BYTE: i64 = 44;
const SHP_SCOSTAMENTO_CONTEGGI_BYTE: i64 = 36;

const fn conteggi_attesi(tag: i32) -> ConteggiDelRecord {
    match tag {
        8 | 18 | 28 => ConteggiDelRecord::SoloPunti,

        3 | 5 | 13 | 15 | 23 | 25 | 31 => ConteggiDelRecord::PartiEPunti,

        _ => ConteggiDelRecord::Nessuno,
    }
}

fn conteggi_del_record(contenuto: &[u8], byte_del_record: i64) -> Result<Option<(i64, i64)>> {
    let Some(tag) = contenuto.get(..4) else {
        return Ok(None);
    };
    let tag = i32::from_le_bytes([tag[0], tag[1], tag[2], tag[3]]);

    let leggi = |scostamento: usize| -> Option<i64> {
        let campo = contenuto.get(scostamento..scostamento + 4)?;
        Some(i64::from(i32::from_le_bytes([
            campo[0], campo[1], campo[2], campo[3],
        ])))
    };

    let (testa, parti, punti) = match conteggi_attesi(tag) {
        ConteggiDelRecord::Nessuno => return Ok(None),
        ConteggiDelRecord::SoloPunti => (
            SHP_SCOSTAMENTO_CONTEGGI_BYTE + 4,
            Some(0),
            leggi(SHP_SCOSTAMENTO_CONTEGGI),
        ),
        ConteggiDelRecord::PartiEPunti => (
            SHP_SCOSTAMENTO_CONTEGGI_BYTE + 8,
            leggi(SHP_SCOSTAMENTO_CONTEGGI),
            leggi(SHP_SCOSTAMENTO_CONTEGGI + 4),
        ),
    };

    let (Some(parti), Some(punti)) = (parti, punti) else {
        return Err(err(&PublicMessage::Curated(
            "record Shapefile troppo corto per il tipo che dichiara",
        )));
    };

    if parti < 0 || punti < 0 {
        return Err(err(&PublicMessage::Curated(
            "conteggio negativo dichiarato in un record Shapefile",
        )));
    }
    let richiesti = punti
        .checked_mul(SHP_BYTE_PER_PUNTO)
        .and_then(|byte| byte.checked_add(parti.checked_mul(SHP_BYTE_PER_PARTE)?))
        .and_then(|byte| byte.checked_add(testa));
    match richiesti {
        Some(byte) if byte <= byte_del_record => Ok(Some((parti, punti))),
        _ => Err(err(&PublicMessage::Curated(
            "record Shapefile che dichiara piu' elementi di quanti ne contenga",
        ))),
    }
}

fn valida_indice_delle_parti(parti: &[u8], punti: i64) -> Result<()> {
    let mut precedente = 0_i64;

    for voce in parti.as_chunks::<4>().0 {
        let inizio = i64::from(i32::from_le_bytes(*voce));
        if inizio < precedente || inizio > punti {
            return Err(err(&PublicMessage::Curated(
                "indice delle parti Shapefile che esce dai punti dichiarati",
            )));
        }
        precedente = inizio;
    }
    Ok(())
}

fn valida_contenuto_del_record(
    lettore: &mut BufReader<FileAperto>,
    byte_del_record: i64,
) -> Result<i64> {
    let da_leggere = byte_del_record.min(SHP_TESTA_DEL_CONTENUTO_BYTE);

    let quanti = usize::try_from(da_leggere).map_or(SHP_TESTA_DEL_CONTENUTO, |byte| {
        byte.min(SHP_TESTA_DEL_CONTENUTO)
    });
    let mut testa = [0_u8; SHP_TESTA_DEL_CONTENUTO];
    lettore.read_exact(&mut testa[..quanti]).map_err(|_| {
        err(&PublicMessage::Curated(
            "record Shapefile troncato dentro il proprio contenuto",
        ))
    })?;

    let Some((parti, punti)) = conteggi_del_record(&testa[..quanti], byte_del_record)? else {
        return Ok(da_leggere);
    };
    if parti == 0 {
        return Ok(da_leggere);
    }

    let byte_delle_parti = parti * SHP_BYTE_PER_PARTE;
    let Ok(dimensione_indice) = usize::try_from(byte_delle_parti) else {
        return Err(err(&PublicMessage::Curated(
            "record Shapefile che dichiara piu' elementi di quanti ne contenga",
        )));
    };
    let mut indice = vec![0_u8; dimensione_indice];
    lettore.read_exact(&mut indice).map_err(|_| {
        err(&PublicMessage::Curated(
            "record Shapefile troncato dentro il proprio contenuto",
        ))
    })?;
    valida_indice_delle_parti(&indice, punti)?;
    Ok(da_leggere + byte_delle_parti)
}

fn byte_utili_dichiarati(intestazione: &[u8; SHP_HEADER_SIZE], dimensione: u64) -> Result<i64> {
    let dichiarate = i64::from(i32::from_be_bytes([
        intestazione[24],
        intestazione[25],
        intestazione[26],
        intestazione[27],
    ]));
    if !(SHP_HEADER_PAROLE..=SHP_MAX_PAROLE).contains(&dichiarate) {
        return Err(err(&PublicMessage::Curated(
            "lunghezza dichiarata nell'header Shapefile fuori intervallo",
        )));
    }
    let byte = dichiarate * 2;
    if u64::try_from(byte).is_ok_and(|byte| byte < dimensione) {
        return Err(err(&PublicMessage::Curated(
            "byte Shapefile oltre la lunghezza dichiarata nell'header",
        )));
    }
    if let Ok(reale) = i64::try_from(dimensione) {
        if byte > reale {
            return Err(err(&PublicMessage::Curated(
                "header Shapefile che dichiara piu' byte di quanti il file ne abbia",
            )));
        }
    }
    Ok(byte)
}

fn valida_record_indicizzato(
    lettore: &mut BufReader<FileAperto>,
    scostamento: i64,
    parole_dichiarate: i64,
) -> Result<()> {
    let Ok(posizione) = u64::try_from(scostamento * 2) else {
        return Err(err(&PublicMessage::Curated(
            "voce dell'indice Shapefile fuori intervallo",
        )));
    };
    lettore
        .seek(SeekFrom::Start(posizione))
        .map_err(|_| err(&PublicMessage::Curated("shapefile non valido")))?;

    let mut testa = [0_u8; 8];
    lettore.read_exact(&mut testa).map_err(|_| {
        err(&PublicMessage::Curated(
            "record Shapefile troncato prima della propria testa",
        ))
    })?;
    let parole = i64::from(i32::from_be_bytes([testa[4], testa[5], testa[6], testa[7]]));
    if parole != parole_dichiarate {
        return Err(err(&PublicMessage::Curated(
            "lunghezza del record diversa da quella dichiarata nell'indice", // profondita: indice dentro un record
        )));
    }

    valida_contenuto_del_record(lettore, parole * 2).map(|_| ())
}

#[expect(
    clippy::too_many_lines,
    reason = "unico passaggio sui record SHP e sulle voci SHX"
)]
fn valida_struttura_aperta(
    shp: FileAperto,
    shx: Option<(FileAperto, [u8; SHP_HEADER_SIZE])>,
    intestazione: &[u8; SHP_HEADER_SIZE],
    header: &[u8; DBF_HEADER_SIZE],
    row_limit: Option<u64>,
) -> Result<()> {
    let byte_utili = byte_utili_dichiarati(
        intestazione,
        shp.metadata()
            .map_err(|_| err(&PublicMessage::Curated("shapefile non valido")))?
            .len(),
    )?;
    let mut lettore = BufReader::new(shp);
    lettore.seek(SeekFrom::Start(SHP_HEADER_SIZE as u64))?;
    let mut indice = shx
        .map(|(file, header)| {
            let dimensione = file
                .metadata()
                .map_err(|_| err(&PublicMessage::Curated("indice Shapefile non valido")))?
                .len();
            let byte = byte_utili_dichiarati(&header, dimensione)?;
            if (byte - SHP_HEADER_BYTE) % SHX_RECORD_BYTE != 0 {
                return Err(err(&PublicMessage::Curated(
                    "indice Shapefile di lunghezza non multipla di una voce",
                )));
            }
            let mut reader = BufReader::new(file);
            reader.seek(SeekFrom::Start(SHP_HEADER_SIZE as u64))?;
            Ok((reader, (byte - SHP_HEADER_BYTE) / SHX_RECORD_BYTE))
        })
        .transpose()?;
    let mut count = 0_u32;
    let mut posizione = SHP_HEADER_BYTE;
    while posizione < byte_utili && row_limit.is_none_or(|n| u64::from(count) < n) {
        let mut testa_del_record = [0_u8; 8];
        lettore.read_exact(&mut testa_del_record).map_err(|_| {
            err(&PublicMessage::Curated(
                "record Shapefile troncato prima della propria testa",
            ))
        })?;
        let parole = i64::from(i32::from_be_bytes([
            testa_del_record[4],
            testa_del_record[5],
            testa_del_record[6],
            testa_del_record[7],
        ]));
        if !(SHP_MIN_PAROLE_DI_RECORD..=SHP_MAX_PAROLE).contains(&parole) {
            return Err(err(&PublicMessage::Curated(
                "lunghezza di un record Shapefile fuori intervallo",
            )));
        }
        let byte_del_record = parole * 2;
        if posizione + SHP_RECORD_HEADER_BYTE + byte_del_record > byte_utili {
            return Err(err(&PublicMessage::Curated(
                "record Shapefile che esce dai byte dichiarati nell'header",
            )));
        }

        let letti = valida_contenuto_del_record(&mut lettore, byte_del_record)?;
        let saltati = byte_del_record - letti;
        if saltati > 0 {
            lettore
                .seek_relative(saltati)
                .map_err(|_| err(&PublicMessage::Curated("shapefile non valido")))?;
        }
        if let Some((indice, _)) = &mut indice {
            let mut grezza = [0_u8; 8];
            indice
                .read_exact(&mut grezza)
                .map_err(|_| err(&PublicMessage::Curated("voce dell'indice troncata")))?;
            let scostamento = i64::from(i32::from_be_bytes([
                grezza[0], grezza[1], grezza[2], grezza[3],
            ]));
            let dichiarate = i64::from(i32::from_be_bytes([
                grezza[4], grezza[5], grezza[6], grezza[7],
            ]));
            if !(SHP_HEADER_PAROLE..=SHP_MAX_PAROLE).contains(&scostamento)
                || !(SHP_MIN_PAROLE_DI_RECORD..=SHP_MAX_PAROLE).contains(&dichiarate)
            {
                return Err(err(&PublicMessage::Curated(
                    "voce dell'indice Shapefile fuori intervallo",
                )));
            }
            if (scostamento + 4 + dichiarate) * 2 > byte_utili {
                return Err(err(&PublicMessage::Curated(
                    "voce dell'indice Shapefile che punta fuori dal .shp",
                )));
            }
            if scostamento * 2 != posizione {
                valida_record_indicizzato(&mut lettore, scostamento, dichiarate)?;
                return Err(err(&PublicMessage::Curated(
                    "indice Shapefile incoerente: offset non consecutivi o duplicati",
                )));
            }
            if dichiarate != parole {
                return Err(err(&PublicMessage::Curated(
                    "lunghezza del record diversa da quella dichiarata nell'indice",
                )));
            }
        }
        count += 1;
        posizione += SHP_RECORD_HEADER_BYTE + byte_del_record;
    }
    let dichiarati = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if row_limit.is_none_or(|n| u64::from(count) < n) && count != dichiarati {
        return Err(err(&PublicMessage::Curated(
            "numero di geometrie diverso dal numero di record DBF", // profondita: conteggi strutturali
        )));
    }
    if let Some((_, quanti)) = indice {
        if row_limit.is_none_or(|n| u64::from(count) < n) && i64::from(count) != quanti {
            return Err(err(&PublicMessage::Curated(
                "numero di record .shp diverso dall indice .shx",
            )));
        }
        if quanti != i64::from(dichiarati) {
            return Err(err(&PublicMessage::Curated(
                "numero di geometrie diverso dal numero di record DBF",
            )));
        }
    }
    Ok(())
}

const fn lunghezza_minima_del_campo(tipo: u8) -> Option<usize> {
    match tipo {
        b'L' => Some(1),
        b'I' => Some(4),

        b'D' | b'Y' | b'B' | b'T' => Some(8),
        _ => None,
    }
}

fn parte_utile_del_campo(byte: &[u8]) -> &[u8] {
    // Motivo fallback: Senza terminatore si considera tutto il campo disponibile.
    let fino_al_nul = byte.iter().position(|b| *b == 0).unwrap_or(byte.len());
    let dati = &byte[..fino_al_nul];
    // Motivo fallback: Un campo composto da spazi ha contenuto utile vuoto.
    let inizio = dati.iter().position(|b| *b != b' ').unwrap_or(dati.len());
    let fine = dati
        .iter()
        .rposition(|b| *b != b' ')
        .map_or(inizio, |i| i + 1);
    &dati[inizio..fine]
}

fn data_non_interpretabile(byte: &[u8]) -> bool {
    let utile = parte_utile_del_campo(byte);
    if utile.is_empty() {
        return false;
    }
    utile.len() != 8 || !utile.iter().all(u8::is_ascii_digit)
}

const DBF_MASSIMO_GIORNO_GIULIANO: i32 = 5_373_484;
const DBF_MILLISECONDI_DEL_GIORNO: i32 = 86_400_000;

fn data_e_ora_non_convertibili(byte: &[u8]) -> bool {
    let Some(grezzo) = byte.get(..8) else {
        return false;
    };
    let giorno = i32::from_le_bytes([grezzo[0], grezzo[1], grezzo[2], grezzo[3]]);
    let ora = i32::from_le_bytes([grezzo[4], grezzo[5], grezzo[6], grezzo[7]]);
    !(0..=DBF_MASSIMO_GIORNO_GIULIANO).contains(&giorno)
        || !(0..DBF_MILLISECONDI_DEL_GIORNO).contains(&ora)
}

fn valida_intestazione_aperta(
    mut file: FileAperto,
    intestazione: &[u8; DBF_HEADER_SIZE],
    row_limit: Option<u64>,
) -> Result<(Vec<[u8; DBF_FIELD_DESCRIPTOR_SIZE]>, usize, Option<u64>)> {
    let dichiarato = usize::from(u16::from_le_bytes([intestazione[8], intestazione[9]]));
    let utile = if DBF_VERSIONI_VISUAL_FOXPRO.contains(&intestazione[0]) {
        dichiarato
            .checked_sub(DBF_VISUAL_FOXPRO_BACKLINK_SIZE)
            .ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "header Visual FoxPro piu' corto del backlink",
                ))
            })?
    } else {
        dichiarato
    };
    if utile < DBF_HEADER_SIZE + DBF_HEADER_TERMINATOR_SIZE {
        return Err(err(&PublicMessage::Curated(
            "offset del primo record DBF piu' corto dell'intestazione",
        )));
    }

    let descrittori =
        (utile - DBF_HEADER_SIZE - DBF_HEADER_TERMINATOR_SIZE) / DBF_FIELD_DESCRIPTOR_SIZE;
    let posizione = DBF_HEADER_SIZE + descrittori * DBF_FIELD_DESCRIPTOR_SIZE;
    file.seek(SeekFrom::Start(driver_common::saturating_u64(posizione)))
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    let mut terminatore = [0_u8; DBF_HEADER_TERMINATOR_SIZE];
    file.read_exact(&mut terminatore)
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    if terminatore[0] != DBF_HEADER_TERMINATOR {
        return Err(err(&PublicMessage::Curated(
            "terminatore header DBF non valido",
        )));
    }

    let descrittori =
        (utile - DBF_HEADER_SIZE - DBF_HEADER_TERMINATOR_SIZE) / DBF_FIELD_DESCRIPTOR_SIZE;
    let (campi, grezzi) = leggi_campi_da_validare(&mut file, descrittori)?;

    let record = DBF_DELETION_FLAG_SIZE + campi.iter().map(|campo| campo.lunghezza).sum::<usize>();

    valida_fine_del_dbf(&mut file, intestazione, utile, record)?;

    // I valori dei campi data e data-e-ora si verificano dove il record si
    // legge (`DbfExactIntegerRows::next_physical`), in inferenza e in lettura:
    // qui resta solo, con un limite di righe, il conteggio dei record fisici
    // che contengono le prime `row_limit` righe vive, letto un marcatore per
    // record.
    let physical_limit = row_limit
        .map(|limite| conta_record_fisici(&mut file, intestazione, record, limite))
        .transpose()?;
    Ok((grezzi, utile, physical_limit))
}

const DBF_FINE_FILE: u8 = 0x1A;

fn valida_fine_del_dbf(
    file: &mut FileAperto,
    intestazione: &[u8; DBF_HEADER_SIZE],
    primo_record: usize,
    passo: usize,
) -> Result<()> {
    let dichiarati = u64::from(u32::from_le_bytes([
        intestazione[4],
        intestazione[5],
        intestazione[6],
        intestazione[7],
    ]));

    let ultimo_byte = u64::try_from(passo)
        .ok()
        .and_then(|passo| dichiarati.checked_mul(passo))
        .and_then(|corpo| corpo.checked_add(driver_common::saturating_u64(primo_record)))
        .ok_or_else(|| {
            err(&PublicMessage::Curated(
                "dimensione dichiarata del DBF fuori intervallo",
            ))
        })?;

    let dimensione = file
        .metadata()
        .map_err(|_| err(&PublicMessage::Curated("apertura del DBF fallita")))?
        .len();

    if dimensione <= ultimo_byte {
        return Ok(());
    }
    let avanzo = dimensione - ultimo_byte;
    if avanzo > 1 {
        return Err(err(&PublicMessage::Curated(
            "byte DBF oltre i record dichiarati dall'header",
        )));
    }

    let mut coda = [0_u8; 1];
    let lettore = file;
    lettore
        .seek(SeekFrom::Start(ultimo_byte))
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    lettore
        .read_exact(&mut coda)
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    if coda[0] != DBF_FINE_FILE {
        return Err(err(&PublicMessage::Curated(
            "byte DBF oltre i record dichiarati dall'header",
        )));
    }
    Ok(())
}

struct CampoDaValidare {
    lunghezza: usize,
}

fn leggi_campi_da_validare(
    file: &mut FileAperto,
    quanti: usize,
) -> Result<(Vec<CampoDaValidare>, Vec<[u8; DBF_FIELD_DESCRIPTOR_SIZE]>)> {
    let mut descrittori = Vec::with_capacity(quanti);
    file.seek(SeekFrom::Start(SHP_HEADER_SIZE_DBF))
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;

    let mut campi = Vec::with_capacity(quanti);
    for _ in 0..quanti {
        let mut grezzo = [0_u8; DBF_FIELD_DESCRIPTOR_SIZE];
        file.read_exact(&mut grezzo)
            .map_err(|_| err(&PublicMessage::Curated("descrittori DBF incompleti")))?;
        descrittori.push(grezzo);
        let tipo = grezzo[11];
        let lunghezza = usize::from(grezzo[16]);
        if let Some(minima) = lunghezza_minima_del_campo(tipo) {
            if lunghezza < minima {
                return Err(err(&PublicMessage::Curated(
                    "campo DBF piu' corto di quanto il suo tipo pretenda",
                )));
            }
        }
        campi.push(CampoDaValidare { lunghezza });
    }
    Ok((campi, descrittori))
}

/// Quanti record fisici (vivi e cancellati) contengono le prime `limite`
/// righe vive: e' il prefisso che la struttura `.shp` deve coprire quando la
/// lettura e' limitata. Si legge un byte per record, il marcatore.
fn conta_record_fisici(
    file: &mut FileAperto,
    intestazione: &[u8; DBF_HEADER_SIZE],
    lunghezza_record: usize,
    limite: u64,
) -> Result<u64> {
    let primo = u64::from(u16::from_le_bytes([intestazione[8], intestazione[9]]));
    let quanti = u32::from_le_bytes([
        intestazione[4],
        intestazione[5],
        intestazione[6],
        intestazione[7],
    ]);
    if lunghezza_record == 0 {
        return Ok(0);
    }
    let passo = driver_common::saturating_u64(lunghezza_record);
    let mut marcatore = [0_u8; 1];
    let mut vive = 0_u64;
    let mut count = 0_u64;
    for indice in 0..u64::from(quanti) {
        if vive >= limite {
            break;
        }
        let posizione = primo
            .checked_add(indice.saturating_mul(passo))
            .ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "dimensione dichiarata del DBF fuori intervallo",
                ))
            })?;
        if file.seek(SeekFrom::Start(posizione)).is_err()
            || file.read_exact(&mut marcatore).is_err()
        {
            return Ok(count);
        }
        count += 1;
        if marcatore[0] != b'*' {
            vive += 1;
        }
    }
    Ok(count)
}

fn read_dbf_layout_aperto(
    file: FileAperto,
    header: &[u8; DBF_HEADER_SIZE],
    encoding: Result<dbf_fidelity::TextEncoding>,
    row_limit: Option<u64>,
) -> Result<(DbfLayout, Option<u64>)> {
    let (descrittori, descriptor_end, physical_limit) =
        valida_intestazione_aperta(file, header, row_limit)?;
    let encoding = encoding?;
    let decoded_names = descrittori
        .iter()
        .map(|d| {
            // Motivo fallback: Senza terminatore NUL il nome occupa tutti gli undici byte DBF.
            let end = d[..11].iter().position(|b| *b == 0).unwrap_or(11);
            String::from_utf8_lossy(&d[..end]).into_owned()
        })
        .collect::<Vec<_>>();
    let mut reader = std::io::Cursor::new(descrittori.as_flattened());
    let record_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let header_length = usize::from(u16::from_le_bytes([header[8], header[9]]));
    let declared_record_length = usize::from(u16::from_le_bytes([header[10], header[11]]));
    let descriptor_end = if header[0] == DBF_VISUAL_FOXPRO_VERSION {
        descriptor_end
    } else {
        header_length
    };
    let descriptor_bytes = descriptor_end - DBF_HEADER_SIZE - DBF_HEADER_TERMINATOR_SIZE;
    if !descriptor_bytes.is_multiple_of(DBF_FIELD_DESCRIPTOR_SIZE) {
        return Err(err(&PublicMessage::Curated(
            "lunghezza descrittori DBF non valida",
        )));
    }
    let field_count = descriptor_bytes / DBF_FIELD_DESCRIPTOR_SIZE;
    let (mut fields, offset, exact_integer_count) =
        leggi_descrittori_dbf(&mut reader, decoded_names, field_count)?;
    dbf_fidelity::restore_names(&descrittori, &mut fields, encoding)?;
    if declared_record_length != offset && declared_record_length.checked_add(1) != Some(offset) {
        return Err(err(&PublicMessage::CuratedWith(
            "lunghezza di record DBF dichiarata incoerente con i campi, byte richiesti",
            NumeroStrutturale::Conteggio(driver_common::saturating_u64(offset)),
        )));
    }
    Ok((
        DbfLayout {
            encoding,
            header_length,

            record_length: offset,
            record_count,
            fields,
            exact_integer_count,
        },
        physical_limit,
    ))
}

/// I campi data (`D`) e data-e-ora (`T`) di un record, sui byte grezzi, prima
/// che `dbase` li affetti: un valore che il decoder non sa interpretare e' un
/// rifiuto tipizzato, non un panico. Vale anche per i record cancellati, che
/// portano gli stessi byte.
fn valida_i_campi_temporali_del_record(record: &[u8], campi: &[DbfFieldLayout]) -> Result<()> {
    for campo in campi
        .iter()
        .filter(|campo| matches!(campo.field_type, b'D' | b'T'))
    {
        let Some(byte) = campo
            .offset
            .checked_add(campo.width)
            .and_then(|fine| record.get(campo.offset..fine))
        else {
            continue;
        };
        if campo.field_type == b'D' && data_non_interpretabile(byte) {
            return Err(err(&PublicMessage::Curated(
                "campo data DBF che il lettore non puo' interpretare",
            )));
        }
        if campo.field_type == b'T' && data_e_ora_non_convertibili(byte) {
            return Err(err(&PublicMessage::Curated(
                "campo data-e-ora DBF fuori dall'intervallo convertibile",
            )));
        }
    }
    Ok(())
}

struct DbfExactIntegerRows {
    reader: BufReader<FileAperto>,
    layout: DbfLayout,
    records_read: u32,
    buffer: Vec<u8>,
    raw_values: Vec<Option<FieldValue>>,
}

enum DbfPhysicalRow {
    Deleted,
    Active {
        exact_values: Vec<Option<i64>>,
        raw_numeric_key: Option<String>,
        rejection_cause: Option<DiagnosticCause>,
    },
}

impl DbfExactIntegerRows {
    fn from_file(file: FileAperto, layout: &DbfLayout) -> Result<Self> {
        let mut reader = BufReader::new(file);
        reader
            .seek(SeekFrom::Start(layout.header_length as u64))
            .map_err(|_| {
                err(&PublicMessage::Curated(
                    "posizionamento sui record DBF fallito",
                ))
            })?;
        Ok(Self {
            reader,
            layout: layout.clone(),
            records_read: 0,
            buffer: vec![0_u8; layout.record_length],
            raw_values: Vec::new(),
        })
    }

    fn next_physical(
        &mut self,
        raw_numeric_field_index: Option<usize>,
    ) -> Result<Option<DbfPhysicalRow>> {
        if self.records_read >= self.layout.record_count {
            return Ok(None);
        }
        self.reader
            .read_exact(&mut self.buffer)
            .map_err(|_| err(&PublicMessage::Curated("record DBF incompleto")))?;
        self.records_read += 1;
        valida_i_campi_temporali_del_record(&self.buffer, &self.layout.fields)?;
        match self.buffer[0] {
            DBF_RECORD_CANCELLATO => return Ok(Some(DbfPhysicalRow::Deleted)),
            b' ' => {}
            _ => {
                return Err(err(&PublicMessage::Curated(
                    "marcatore di record DBF non valido",
                )));
            }
        }
        self.validate_raw_fields()?;
        let mut values = vec![None; self.layout.exact_integer_count];
        let mut rejection_cause = None;
        for field in &self.layout.fields {
            let Some(slot) = field.exact_integer_slot else {
                continue;
            };
            let end = field.offset.checked_add(field.width).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "overflow nell'offset del campo DBF",
                ))
            })?;
            let raw = self
                .buffer
                .get(field.offset..end)
                .ok_or_else(|| err(&PublicMessage::Curated("campo DBF fuori dal record")))?;
            let Ok(text) = std::str::from_utf8(raw) else {
                rejection_cause = Some(ATTRIBUTE_NUMERIC_INVALID_CAUSE);
                continue;
            };
            let text = text.trim();
            if !text.is_empty() {
                match text.parse::<i64>() {
                    Ok(value) => values[slot] = Some(value),
                    Err(_) => rejection_cause = Some(ATTRIBUTE_NUMERIC_INVALID_CAUSE),
                }
            }
        }
        let raw_numeric_key = if let Some(index) = raw_numeric_field_index {
            let field = self.layout.fields.get(index).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "indice campo chiave DBF fuori schema",
                ))
            })?;
            let end = field.offset.checked_add(field.width).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "overflow nell'offset della chiave DBF",
                ))
            })?;
            let raw = self
                .buffer
                .get(field.offset..end)
                .ok_or_else(|| err(&PublicMessage::Curated("chiave DBF fuori record")))?;
            std::str::from_utf8(raw).map_or_else(
                |_| {
                    rejection_cause = Some(ATTRIBUTE_NUMERIC_INVALID_CAUSE);
                    None
                },
                |text| {
                    let text = text.trim();
                    (!text.is_empty()).then(|| text.to_owned())
                },
            )
        } else {
            None
        };
        Ok(Some(DbfPhysicalRow::Active {
            exact_values: values,
            raw_numeric_key,
            rejection_cause,
        }))
    }
}

#[derive(Clone)]
struct ShpColumn {
    name: String,
    column_type: ColType,
    exact_integer_slot: Option<usize>,
}

struct ShpGeometryInfo {
    dimensions: CoordinateDimensions,
    geometry_types: Vec<GeometryType>,
    shape_type: Option<&'static str>,
}

struct ShpInference {
    cols: Vec<ShpColumn>,
    dbf_layout: DbfLayout,
    geometry_info: ShpGeometryInfo,
    active_row_count: u64,
    loss: LossReport,
}

trait NativePoint {
    fn x(&self) -> f64;
    fn y(&self) -> f64;
    fn z(&self) -> Option<f64>;
    fn m(&self) -> Option<f64>;
}

impl NativePoint for Point {
    fn x(&self) -> f64 {
        self.x
    }
    fn y(&self) -> f64 {
        self.y
    }
    fn z(&self) -> Option<f64> {
        None
    }
    fn m(&self) -> Option<f64> {
        None
    }
}

impl NativePoint for PointM {
    fn x(&self) -> f64 {
        self.x
    }
    fn y(&self) -> f64 {
        self.y
    }
    fn z(&self) -> Option<f64> {
        None
    }
    fn m(&self) -> Option<f64> {
        Some(self.m)
    }
}

impl NativePoint for PointZ {
    fn x(&self) -> f64 {
        self.x
    }
    fn y(&self) -> f64 {
        self.y
    }
    fn z(&self) -> Option<f64> {
        Some(self.z)
    }
    fn m(&self) -> Option<f64> {
        Some(self.m)
    }
}

fn native_coordinate<P: NativePoint>(
    point: &P,
    dimensions: CoordinateDimensions,
) -> Result<WkbCoordinate> {
    let (z, m) =
        match dimensions {
            CoordinateDimensions::Xy if point.z().is_none() && point.m().is_none() => (None, None),
            CoordinateDimensions::Xym if point.z().is_none() => (
                None,
                Some(point.m().ok_or_else(|| {
                    err(&PublicMessage::Curated("coordinata ShapeM senza misura"))
                })?),
            ),
            CoordinateDimensions::Xyz => {
                let z = point
                    .z()
                    .ok_or_else(|| err(&PublicMessage::Curated("coordinata ShapeZ senza quota")))?;
                if point.m().is_some_and(|measure| {
                    !matches!(
                        measure.partial_cmp(&NO_DATA),
                        Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                    )
                }) {
                    return Err(err(&PublicMessage::Curated(
                        "misura valida trovata in un dataset ShapeZ dichiarato XYZ",
                    )));
                }
                (Some(z), None)
            }
            CoordinateDimensions::Xyzm => (
                Some(point.z().ok_or_else(|| {
                    err(&PublicMessage::Curated("coordinata ShapeZ senza quota"))
                })?),
                Some(point.m().ok_or_else(|| {
                    err(&PublicMessage::Curated(
                        "coordinata ShapeZ senza misura nativa",
                    ))
                })?),
            ),
            CoordinateDimensions::Unknown => {
                return Err(err(&PublicMessage::Curated(
                    "dimensionalità Shapefile non determinata",
                )))
            }
            _ => {
                return Err(err(&PublicMessage::Curated(
                    "variante Shape incoerente con la dimensionalità del layer",
                )))
            }
        };
    Ok(WkbCoordinate {
        x: point.x(),
        y: point.y(),
        z,
        m,
    })
}

fn native_coordinates<P: NativePoint>(
    points: &[P],
    dimensions: CoordinateDimensions,
) -> Result<Vec<WkbCoordinate>> {
    points
        .iter()
        .map(|point| native_coordinate(point, dimensions))
        .collect()
}

fn polyline_wkb<P: NativePoint>(
    parts: &[Vec<P>],
    dimensions: CoordinateDimensions,
) -> Result<WkbGeometry> {
    let children = parts
        .iter()
        .map(|part| {
            Ok(WkbGeometry {
                value: WkbValue::LineString(native_coordinates(part, dimensions)?),
                dimensions,
                srid: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(WkbGeometry {
        value: WkbValue::MultiLineString(children),
        dimensions,
        srid: None,
    })
}

fn polygon_wkb<P: NativePoint>(
    rings: &[PolygonRing<P>],
    dimensions: CoordinateDimensions,
) -> Result<WkbGeometry> {
    let mut polygons = Vec::<WkbGeometry>::new();
    let mut current = None::<Vec<Vec<WkbCoordinate>>>;
    for ring in rings {
        match ring {
            PolygonRing::Outer(points) => {
                if let Some(rings) = current.take() {
                    polygons.push(WkbGeometry {
                        value: WkbValue::Polygon(rings),
                        dimensions,
                        srid: None,
                    });
                }
                current = Some(vec![native_coordinates(points, dimensions)?]);
            }
            PolygonRing::Inner(points) => {
                let current = current.as_mut().ok_or_else(|| {
                    err(&PublicMessage::Curated(
                        "anello interno Shapefile senza anello esterno",
                    ))
                })?;
                current.push(native_coordinates(points, dimensions)?);
            }
        }
    }
    if let Some(rings) = current {
        polygons.push(WkbGeometry {
            value: WkbValue::Polygon(rings),
            dimensions,
            srid: None,
        });
    }
    if polygons.is_empty() {
        return Err(err(&PublicMessage::Curated(
            "Polygon Shapefile senza anelli esterni",
        )));
    }
    Ok(WkbGeometry {
        value: WkbValue::MultiPolygon(polygons),
        dimensions,
        srid: None,
    })
}

// Un anello Shapefile e' chiuso se e solo se primo e ultimo vertice coincidono
// bit a bit: il confronto esatto e' la definizione del formato, una tolleranza
// accetterebbe come chiusi anelli che GDAL e il corpus reale considerano aperti.
#[allow(clippy::float_cmp)]
fn polygon_rejection_cause<P: NativePoint>(rings: &[PolygonRing<P>]) -> Option<DiagnosticCause> {
    if rings.is_empty() {
        return Some(POLYGON_WITHOUT_OUTER_CAUSE);
    }
    if rings.iter().any(|ring| {
        let points = ring.points();
        !matches!(
            (points.first(), points.last()),
            (Some(first), Some(last)) if first.x() == last.x() && first.y() == last.y()
        )
    }) {
        return Some(UNCLOSED_RING_CAUSE);
    }
    if rings.iter().any(|ring| {
        let points = ring.points();
        if points.len() < 4 {
            return true;
        }
        // Niente mul_add/FMA: la fusione cambia l'arrotondamento IEEE e
        // romperebbe il determinismo bit-esatto della somma dell'area doppia.
        #[allow(clippy::suboptimal_flops)]
        let twice_area = points.windows(2).fold(0.0, |area, edge| {
            area + edge[0].x() * edge[1].y() - edge[1].x() * edge[0].y()
        });
        !twice_area.is_finite() || twice_area == 0.0
    }) {
        return Some(DEGENERATE_RING_CAUSE);
    }
    let mut has_outer = false;
    for ring in rings {
        match ring {
            PolygonRing::Outer(_) => has_outer = true,
            PolygonRing::Inner(_) if !has_outer => return Some(INNER_RING_WITHOUT_OUTER_CAUSE),
            PolygonRing::Inner(_) => {}
        }
    }
    if !has_outer {
        return Some(POLYGON_WITHOUT_OUTER_CAUSE);
    }
    None
}

fn shape_rejection_cause(shape: &Shape) -> Option<DiagnosticCause> {
    match shape {
        Shape::Polygon(polygon) => polygon_rejection_cause(polygon.rings()),
        Shape::PolygonM(polygon) => polygon_rejection_cause(polygon.rings()),
        Shape::PolygonZ(polygon) => polygon_rejection_cause(polygon.rings()),
        _ => None,
    }
}

fn multipoint_wkb<P: NativePoint>(
    points: &[P],
    dimensions: CoordinateDimensions,
) -> Result<WkbGeometry> {
    let children = points
        .iter()
        .map(|point| {
            Ok(WkbGeometry {
                value: WkbValue::Point(native_coordinate(point, dimensions)?),
                dimensions,
                srid: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(WkbGeometry {
        value: WkbValue::MultiPoint(children),
        dimensions,
        srid: None,
    })
}

fn shape_to_wkb(shape: &Shape, dimensions: CoordinateDimensions) -> Result<Option<WkbGeometry>> {
    let geometry = match shape {
        Shape::NullShape => return Ok(None),
        Shape::Point(point) => WkbGeometry {
            value: WkbValue::Point(native_coordinate(point, dimensions)?),
            dimensions,
            srid: None,
        },
        Shape::PointM(point) => WkbGeometry {
            value: WkbValue::Point(native_coordinate(point, dimensions)?),
            dimensions,
            srid: None,
        },
        Shape::PointZ(point) => WkbGeometry {
            value: WkbValue::Point(native_coordinate(point, dimensions)?),
            dimensions,
            srid: None,
        },
        Shape::Polyline(polyline) => polyline_wkb(polyline.parts(), dimensions)?,
        Shape::PolylineM(polyline) => polyline_wkb(polyline.parts(), dimensions)?,
        Shape::PolylineZ(polyline) => polyline_wkb(polyline.parts(), dimensions)?,
        Shape::Polygon(polygon) => polygon_wkb(polygon.rings(), dimensions)?,
        Shape::PolygonM(polygon) => polygon_wkb(polygon.rings(), dimensions)?,
        Shape::PolygonZ(polygon) => polygon_wkb(polygon.rings(), dimensions)?,
        Shape::Multipoint(multipoint) => multipoint_wkb(multipoint.points(), dimensions)?,
        Shape::MultipointM(multipoint) => multipoint_wkb(multipoint.points(), dimensions)?,
        Shape::MultipointZ(multipoint) => multipoint_wkb(multipoint.points(), dimensions)?,
        Shape::Multipatch(_) => {
            return Err(err(&PublicMessage::Curated(
                "Multipatch non ha una conversione WKB univoca ed è rifiutato",
            )))
        }
    };
    Ok(Some(geometry))
}

fn shape_has_valid_measure(shape: &Shape) -> bool {
    let valid = |measure: f64| {
        !matches!(
            measure.partial_cmp(&NO_DATA),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        )
    };
    match shape {
        Shape::PointZ(point) => valid(point.m),
        Shape::PolylineZ(polyline) => polyline
            .parts()
            .iter()
            .flatten()
            .any(|point| valid(point.m)),
        Shape::PolygonZ(polygon) => polygon
            .rings()
            .iter()
            .flat_map(PolygonRing::points)
            .any(|point| valid(point.m)),
        Shape::MultipointZ(multipoint) => multipoint.points().iter().any(|point| valid(point.m)),
        _ => false,
    }
}

fn dimensions_for_shape_tag(shape_type: Option<&str>, z_has_measure: bool) -> CoordinateDimensions {
    match shape_type {
        Some(tag) if tag.ends_with("-xy") => CoordinateDimensions::Xy,
        Some(tag) if tag.ends_with("-m") => CoordinateDimensions::Xym,
        Some(tag) if tag.ends_with("-z") && z_has_measure => CoordinateDimensions::Xyzm,
        Some(tag) if tag.ends_with("-z") => CoordinateDimensions::Xyz,
        _ => CoordinateDimensions::Unknown,
    }
}

fn header_geometry(shape_type: ShapeType) -> Result<(Option<&'static str>, Vec<GeometryType>)> {
    let value = match shape_type {
        ShapeType::NullShape => (None, Vec::new()),
        ShapeType::Point => (Some("point-xy"), vec![GeometryType::Point]),
        ShapeType::PointM => (Some("point-m"), vec![GeometryType::Point]),
        ShapeType::PointZ => (Some("point-z"), vec![GeometryType::Point]),
        ShapeType::Polyline => (Some("polyline-xy"), vec![GeometryType::MultiLineString]),
        ShapeType::PolylineM => (Some("polyline-m"), vec![GeometryType::MultiLineString]),
        ShapeType::PolylineZ => (Some("polyline-z"), vec![GeometryType::MultiLineString]),
        ShapeType::Polygon => (Some("polygon-xy"), vec![GeometryType::MultiPolygon]),
        ShapeType::PolygonM => (Some("polygon-m"), vec![GeometryType::MultiPolygon]),
        ShapeType::PolygonZ => (Some("polygon-z"), vec![GeometryType::MultiPolygon]),
        ShapeType::Multipoint => (Some("multipoint-xy"), vec![GeometryType::MultiPoint]),
        ShapeType::MultipointM => (Some("multipoint-m"), vec![GeometryType::MultiPoint]),
        ShapeType::MultipointZ => (Some("multipoint-z"), vec![GeometryType::MultiPoint]),
        ShapeType::Multipatch => {
            return Err(err(&PublicMessage::Curated(
                "Multipatch Shapefile non supportato",
            )))
        }
    };
    Ok(value)
}

fn shape_type_label(shape_type: Option<&str>) -> &str {
    // Motivo fallback: Tipo shape assente: etichetta esplicita della geometria nulla.
    shape_type.unwrap_or("null")
}

/// Il tipo geometrico e' una proprieta' dell'header Shapefile. Per i tipi Z
/// soltanto, M e' opzionale record per record e richiede una scansione; i
/// comuni percorsi XY/M non devono decodificare tutte le geometrie durante
/// l'apertura per poi decodificarle di nuovo durante la lettura.
fn infer_geometria_aperta(
    aperto: &ShapefileAperto,
    row_limit: Option<u64>,
) -> Result<ShpGeometryInfo> {
    let mut reader = aperto.shapes()?;
    let native_type = reader.header().shape_type;
    let (shape_type, geometry_types) = header_geometry(native_type)?;
    let mut z_has_measure = false;
    if native_type.has_z() {
        for shape in reader
            .iter_shapes()
            // Motivo fallback: Satura alla capacita della piattaforma quando il limite non e rappresentabile.
            .take(row_limit.map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX)))
        {
            let shape = shape.map_err(|_| {
                err(&PublicMessage::Curated(
                    "record geometrico Shapefile non leggibile",
                ))
            })?;
            let tag = shape_tag(&shape);
            if !tag.is_empty() && Some(tag) != shape_type {
                // Il tag del record viene dal file. L'etichetta dell'header
                // e' un nostro `&'static str`, e resta.
                return Err(err(&PublicMessage::CuratedPair(
                    "tipo Shape del record incoerente con quello dell'header:",
                    shape_type_label(shape_type),
                )));
            }
            z_has_measure |= shape_has_valid_measure(&shape);
        }
    }
    Ok(ShpGeometryInfo {
        dimensions: dimensions_for_shape_tag(shape_type, z_has_measure),
        geometry_types,
        shape_type,
    })
}

/// Inferisce nomi, tipi e contratto geometrico dai file gia' validati, a RAM O(ncol).
#[allow(clippy::too_many_lines)]
fn infer_schema_aperto(aperto: &ShapefileAperto, row_limit: Option<u64>) -> Result<ShpInference> {
    let dbf_layout = aperto.layout().clone();
    let mut exact_rows = aperto.exact_rows()?;
    let geometry_info = infer_geometria_aperta(aperto, aperto.physical_limit())?;
    let mut reader = aperto.records()?;
    let mut accs = InferredColumns::seeded(dbf_layout.fields.iter().map(|field| {
        let initial = if field.exact_integer_slot.is_some() {
            ObservedValueClass::Integer
        } else {
            match field.field_type {
                b'N' | b'F' | b'B' => ObservedValueClass::Number,
                b'L' => ObservedValueClass::Boolean,
                _ => ObservedValueClass::Text,
            }
        };
        (field.name.clone(), initial)
    }));
    let mut loss = LossReport::default();
    for (index, field) in dbf_layout.fields.iter().enumerate() {
        observe_native(
            &mut loss,
            (NativeDriver::Shp, TransportDirection::Read),
            NativeElement::DbfDate,
            u64::from(field.field_type == b'D'),
            0,
            Some(index as u64 + 1),
        );
    }
    let mut active_row_count = 0_u64;
    let mut records = reader.iter_records();
    while row_limit.is_none_or(|n| active_row_count < n) {
        let Some(physical_row) = exact_rows.next_physical(None)? else {
            break;
        };
        let exact_values = match physical_row {
            DbfPhysicalRow::Deleted => continue,
            DbfPhysicalRow::Active { exact_values, .. } => exact_values,
        };
        active_row_count = active_row_count.checked_add(1).ok_or_else(|| {
            err(&PublicMessage::Curated(
                "numero di record DBF fuori intervallo u64",
            ))
        })?;
        let mut record = match records.next() {
            Some(Ok(record)) => record,
            Some(Err(_)) => continue,
            None => {
                return Err(err(&PublicMessage::Curated(
                    "numero di record DBF incoerente con l'header",
                )))
            }
        };
        exact_rows.restore_fields(&mut record)?;
        for field in &dbf_layout.fields {
            let accumulator = accs.get_mut(&field.name).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "schema DBF senza accumulatore per un campo dichiarato",
                ))
            })?;
            if let Some(slot) = field.exact_integer_slot {
                accumulator
                    .observe(exact_values[slot].map_or(ObservedValueClass::Null, classify_i64));
                continue;
            }
            let value = record.get(&field.name);
            accumulator.observe(value.map_or(ObservedValueClass::Null, classify));
        }
    }
    if row_limit.is_none_or(|n| active_row_count < n) && records.next().is_some() {
        return Err(err(&PublicMessage::Curated(
            "numero di record DBF incoerente con l'header",
        )));
    }
    let columns = dbf_layout
        .fields
        .iter()
        .map(|field| field.name.clone())
        .map(|name| {
            let column_type = accs
                .get(&name)
                .ok_or_else(|| {
                    err(&PublicMessage::Curated(
                        "schema DBF senza accumulatore per un campo dichiarato",
                    ))
                })?
                .column_type();
            let exact_integer_slot = dbf_layout
                .fields
                .iter()
                .find(|field| field.name == name)
                .and_then(|field| field.exact_integer_slot);
            Ok(ShpColumn {
                name,
                column_type,
                exact_integer_slot,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ShpInference {
        cols: columns,
        dbf_layout,
        geometry_info,
        active_row_count,
        loss,
    })
}

struct ParserAperto {
    aperto: ShapefileAperto,
    schema: SchemaRef,
    cols: Vec<ShpColumn>,
    dbf_layout: DbfLayout,
    dimensions: CoordinateDimensions,
    expected_shape_type: Option<&'static str>,
    expected_active_rows: u64,
    include_geometry: bool,
    batch_sizer: plenora_io_core::AdaptiveBatchSizer,
    layer: LayerContract,
    loss: LossReport,
    row_diagnostics: ShpRowDiagnosticsConfig,
    scope: ReadScope,
    cancellation: plenora_io_model::CancellationToken,
}

/// Produce batch in un thread usando i file gia' aperti e validati.
#[allow(clippy::too_many_lines)]
fn spawn_parser_aperto(input: ParserAperto) -> Result<Box<dyn LayerReader>> {
    let ParserAperto {
        aperto,
        schema,
        cols,
        dbf_layout,
        dimensions,
        expected_shape_type,
        expected_active_rows,
        include_geometry,
        mut batch_sizer,
        layer,
        loss,
        row_diagnostics,
        scope,
        cancellation,
    } = input;
    let reader = spawn_batch_reader(DESCRIPTOR.id(), layer, 2, move |emitter: BatchEmitter| {
        if scope == ReadScope::AcceptedRows(0) {
            return Ok(());
        }
        let mut shape_reader = aperto
            .shapes()
            .map_err(|_| err(&PublicMessage::Curated("shapefile non valido")))?;
        let mut dbf_reader = aperto.records()?;
        let mut shapes = shape_reader.iter_shapes();
        let mut records = dbf_reader.iter_records();
        let mut exact_rows = aperto.exact_rows()?;
        let mut geom = include_geometry.then(BinaryBuilder::new);
        let mut builders: Vec<InferredColumnBuilder> = cols
            .iter()
            .map(|column| InferredColumnBuilder::new(column.column_type))
            .collect();
        let mut n = 0usize;
        let mut source_rows_seen = 0_u64;
        let mut active_rows_seen = 0_u64;
        let raw_numeric_field_index = row_diagnostics
            .key
            .as_ref()
            .and_then(|key| key.raw_numeric_field_index);
        let mut diagnostics = ShpRowDiagnostics::new(row_diagnostics);
        loop {
            if !diagnostics.is_empty()
                && matches!(scope, ReadScope::AcceptedRows(limit) if active_rows_seen >= limit)
            {
                return Err(diagnostics.into_partial_error(
                    err(&PublicMessage::Curated(
                        "limite di righe richiesto raggiunto durante la diagnostica Shapefile",
                    )),
                    "read_scope_row_limit_reached",
                ));
            }
            if matches!(scope, ReadScope::AcceptedRows(limit) if active_rows_seen >= limit) {
                break;
            }
            if !diagnostics.is_empty()
                && source_rows_seen.is_multiple_of(1_024)
                && !emitter.is_receiver_alive()
            {
                return Ok(());
            }
            if let Err(error) =
                plenora_io_core::check_cancelled(&cancellation, plenora_io_model::ErrorPhase::Read)
            {
                return Err(diagnostics.into_partial_error(error, "shapefile.scan_cancelled"));
            }
            let physical_row = match exact_rows.next_physical(raw_numeric_field_index) {
                Ok(Some(row)) => row,
                Ok(None) => break,
                Err(error) => {
                    return Err(diagnostics
                        .into_partial_error(error, "shapefile.dbf_exact_scan_interrupted"));
                }
            };
            let source_index = source_rows_seen;
            source_rows_seen = source_rows_seen.checked_add(1).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "numero di record Shapefile fuori intervallo u64",
                ))
            })?;
            let shape = match shapes.next() {
                Some(Ok(shape)) => shape,
                Some(Err(_)) => {
                    return Err(diagnostics.into_partial_error(
                        err(&PublicMessage::Curated("record shapefile non valido")),
                        "shapefile.scan_interrupted",
                    ));
                }
                None => {
                    return Err(diagnostics.into_partial_error(
                        err(&PublicMessage::Curated(
                            "numero di geometrie incoerente con i record DBF",
                        )),
                        "shapefile.scan_interrupted",
                    ));
                }
            };
            let (exact_values, raw_numeric_key, physical_rejection) = match physical_row {
                DbfPhysicalRow::Deleted => continue,
                DbfPhysicalRow::Active {
                    exact_values,
                    raw_numeric_key,
                    rejection_cause,
                } => (exact_values, raw_numeric_key, rejection_cause),
            };
            active_rows_seen = active_rows_seen.checked_add(1).ok_or_else(|| {
                err(&PublicMessage::Curated(
                    "numero di record DBF attivi fuori intervallo u64",
                ))
            })?;
            let mut record = match records.next() {
                Some(Ok(record)) => record,
                Some(Err(_)) => {
                    let cause = physical_rejection
                        // Motivo fallback: Senza rifiuto fisico specifico resta la causa di decodifica attributi fallita.
                        .unwrap_or(DiagnosticCause::ShapefileAttributeDecodeFailed);
                    diagnostics.record(source_index, cause, None, raw_numeric_key.as_deref());
                    continue;
                }
                None => {
                    return Err(diagnostics.into_partial_error(
                        err(&PublicMessage::Curated(
                            "numero di record DBF attivi incoerente con le geometrie",
                        )),
                        "shapefile.scan_interrupted",
                    ));
                }
            };
            exact_rows.restore_fields(&mut record)?;
            if let Some(cause) = physical_rejection {
                diagnostics.record(
                    source_index,
                    cause,
                    Some(&record),
                    raw_numeric_key.as_deref(),
                );
                continue;
            }
            let tag = shape_tag(&shape);
            if !tag.is_empty() && Some(tag) != expected_shape_type {
                diagnostics.record(
                    source_index,
                    DiagnosticCause::ShapefileShapeTypeMismatch,
                    Some(&record),
                    raw_numeric_key.as_deref(),
                );
                continue;
            }
            if let Some(cause) = shape_rejection_cause(&shape) {
                diagnostics.record(
                    source_index,
                    cause,
                    Some(&record),
                    raw_numeric_key.as_deref(),
                );
                continue;
            }
            let Ok(converted_geometry) = shape_to_wkb(&shape, dimensions) else {
                diagnostics.record(
                    source_index,
                    DiagnosticCause::ShapefileGeometryConversionFailed,
                    Some(&record),
                    raw_numeric_key.as_deref(),
                );
                continue;
            };
            let encoded_geometry = match converted_geometry {
                Some(geometry) if include_geometry => {
                    let Ok(bytes) = encode_wkb(&geometry, WkbFlavor::Iso) else {
                        diagnostics.record(
                            source_index,
                            DiagnosticCause::ShapefileGeometryEncodingFailed,
                            Some(&record),
                            raw_numeric_key.as_deref(),
                        );
                        continue;
                    };
                    Some(bytes)
                }
                _ => None,
            };
            if !diagnostics.is_empty() {
                // Dopo il primo rifiuto la scansione continua soltanto per
                // completare conteggi/esempi; nessun altro batch viene emesso.
                continue;
            }
            if let Some(builder) = &mut geom {
                match encoded_geometry {
                    Some(bytes) => builder.append_value(bytes),
                    None => builder.append_null(),
                }
            }
            // Lookup per nome (l'ordine di iterazione del Record non è garantito).
            for (k, column) in cols.iter().enumerate() {
                if let Some(slot) = column.exact_integer_slot {
                    match exact_values[slot] {
                        Some(value) => {
                            if let Err(error) = builders[k].append_i64(value) {
                                diagnostics.record(
                                    source_index,
                                    DiagnosticCause::ShapefileAttributeConversionFailed,
                                    Some(&record),
                                    raw_numeric_key.as_deref(),
                                );
                                return Err(diagnostics.into_partial_error(
                                    error,
                                    "shapefile.attribute_scan_interrupted",
                                ));
                            }
                        }
                        None => builders[k].append_null(),
                    }
                    continue;
                }
                let value = record
                    .get(&column.name)
                    .filter(|value| classify(value) != ObservedValueClass::Null);
                if let Err(error) =
                    builders[k].append_converted(value, fv_i64, fv_f64, fv_bool, |value| {
                        fv_string(value).map(Cow::Owned)
                    })
                {
                    diagnostics.record(
                        source_index,
                        DiagnosticCause::ShapefileAttributeConversionFailed,
                        Some(&record),
                        raw_numeric_key.as_deref(),
                    );
                    return Err(diagnostics
                        .into_partial_error(error, "shapefile.attribute_scan_interrupted"));
                }
            }
            n += 1;
            if n >= batch_sizer.rows() {
                let batch = driver_common::finish_geometry_batch(
                    err,
                    &schema,
                    &mut geom,
                    &mut builders.iter_mut().map(InferredColumnBuilder::finish),
                    n,
                )?;
                batch_sizer.observe(&batch);
                if !emitter.send_cancellable(
                    batch,
                    &cancellation,
                    plenora_io_model::ErrorPhase::Read,
                )? {
                    return Ok(());
                }
                n = 0;
            }
        }
        if !matches!(scope, ReadScope::AcceptedRows(limit) if active_rows_seen >= limit)
            && (source_rows_seen != u64::from(dbf_layout.record_count)
                || active_rows_seen != expected_active_rows
                || shapes.next().is_some()
                || records.next().is_some())
        {
            return Err(diagnostics.into_partial_error(
                err(&PublicMessage::Curated(
                    "cardinalita' Shapefile cambiata durante la lettura",
                )),
                "shapefile.scan_interrupted",
            ));
        }
        if !diagnostics.is_empty() {
            let rejected = diagnostics.observed_total;
            return Err(err(&PublicMessage::CuratedWith(
                "righe Shapefile non valide; consultare row_diagnostics, conteggio",
                NumeroStrutturale::Conteggio(rejected),
            ))
            .with_row_diagnostics(diagnostics.into_report()));
        }
        if n > 0 {
            let batch = driver_common::finish_geometry_batch(
                err,
                &schema,
                &mut geom,
                &mut builders.iter_mut().map(InferredColumnBuilder::finish),
                n,
            )?;
            if !emitter.send_cancellable(
                batch,
                &cancellation,
                plenora_io_model::ErrorPhase::Read,
            )? {
                return Ok(());
            }
        }
        Ok(())
    })?;
    Ok(Box::new(ShpLossReader {
        inner: reader,
        loss,
    }))
}

struct ShpLossReader {
    inner: Box<dyn LayerReader>,
    loss: LossReport,
}

impl LayerReader for ShpLossReader {
    fn contract(&self) -> &LayerContract {
        self.inner.contract()
    }

    fn next_batch(&mut self) -> Result<Option<RecordBatch>> {
        self.inner.next_batch()
    }

    fn loss_report(&self) -> LossReport {
        let mut loss = self.inner.loss_report();
        loss.merge(&self.loss);
        loss
    }
}

fn fv_i64(v: &FieldValue) -> Option<i64> {
    match v {
        FieldValue::Integer(i) => Some(i64::from(*i)),
        // I campi DBF Numeric/Double/Float sono decodificati come virgola
        // mobile dal parser dbase: la conversione a intero tronca verso zero e
        // satura, esattamente come prima. Il caso davvero esatto (N con
        // width>=10 e decimals=0) non passa da qui ma dallo slot
        // `exact_integer_slot`, che legge i byte ASCII del record.
        #[allow(clippy::cast_possible_truncation)]
        FieldValue::Numeric(Some(n)) => Some(*n as i64),
        #[allow(clippy::cast_possible_truncation)]
        FieldValue::Double(d) => Some(*d as i64),
        #[allow(clippy::cast_possible_truncation)]
        FieldValue::Float(Some(f)) => Some(*f as i64),
        _ => None,
    }
}

fn fv_f64(v: &FieldValue) -> Option<f64> {
    match v {
        FieldValue::Numeric(Some(n)) => Some(*n),
        FieldValue::Double(d) => Some(*d),
        FieldValue::Float(Some(f)) => Some(f64::from(*f)),
        FieldValue::Integer(i) => Some(f64::from(*i)),
        _ => None,
    }
}

const fn fv_bool(v: &FieldValue) -> Option<bool> {
    match v {
        FieldValue::Logical(Some(b)) => Some(*b),
        _ => None,
    }
}

fn fv_string(v: &FieldValue) -> Option<String> {
    match v {
        FieldValue::Character(Some(s)) => Some(s.clone()),
        FieldValue::Date(Some(d)) => {
            Some(format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day()))
        }
        FieldValue::Integer(i) => Some(i.to_string()),
        FieldValue::Numeric(Some(n)) => Some(n.to_string()),
        FieldValue::Double(d) => Some(d.to_string()),
        FieldValue::Float(Some(f)) => Some(f.to_string()),
        FieldValue::Logical(Some(b)) => Some(b.to_string()),
        _ => None,
    }
}

/// Entry point non stabile per libFuzzer: decodifica WKB dimensionale,
/// conversione nella shape ESRI concreta e ritorno a WKB.
#[doc(hidden)]
pub fn __fuzz_wkb_roundtrip(bytes: &[u8]) -> Result<usize> {
    // Motivo default WKB: Ingresso del fuzzer con input gia limitato dall harness; nessun dataset o quota utente.
    let geometry = decode_wkb(bytes, &WkbLimits::default())?;
    let dimensions = geometry.dimensions;
    let shape = shape_from_wkb(geometry)?;
    let round_trip = shape_to_wkb(&shape, dimensions)?.ok_or_else(|| {
        err(&PublicMessage::Curated(
            "la conversione di una geometria ha prodotto NullShape",
        ))
    })?;
    Ok(encode_wkb(&round_trip, WkbFlavor::Iso)?.len())
}

/// Le quattro parti di un bundle, con un nome ciascuna.
///
/// Quattro fette dello stesso tipo in una tupla si scambiano senza che il
/// compilatore se ne accorga, e uno scambio fra `.shx` e `.dbf` produrrebbe un
/// target che sembra funzionare e copre l'errore invece del formato.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartiDelBundle<'a> {
    pub shp: &'a [u8],
    pub shx: &'a [u8],
    pub dbf: &'a [u8],
    pub prj: &'a [u8],
}

/// Entry point non stabile per libFuzzer: la divisione di un bundle Shapefile.
///
/// Uno Shapefile non e' un file. Il driver riceve il percorso del `.shp` e
/// risale ai fratelli cambiando estensione, quindi un target che materializzi
/// il solo `.shp` rimbalza sull'apertura del `.dbf` senza mai raggiungere il
/// parsing. Il fuzzer consegna pero' **un** blob, e qualcuno deve dividerlo.
///
/// ```text
/// byte 0..2   lunghezza del .shp, big-endian
/// byte 2..4   lunghezza del .shx, big-endian
/// byte 4..6   lunghezza del .dbf, big-endian
/// byte 6..    .shp | .shx | .dbf | .prj   (il resto e' il .prj, anche vuoto)
/// ```
///
/// Il `.shx` e' nel bundle perche' senza di esso `shape_count()` non risponde,
/// e il confronto anticipato fra numero di forme e numero di record DBF non
/// viene mai eseguito: un ramo del reader resterebbe irraggiungibile da questo
/// target, e la copertura direbbe che il formato e' esercitato mentre una delle
/// sue difese non lo e'.
///
/// Le lunghezze dichiarate si **saturano** su cio' che resta invece di far
/// scartare l'input: un mutante che allunga un campo di lunghezza non smette di
/// essere un caso di prova, e rifiutarlo toglierebbe al fuzzer proprio le
/// mutazioni sull'intestazione.
///
/// La divisione e' fail-closed per costruzione: `usize::from(u16)` non puo'
/// traboccare, `min` con la lunghezza residua non puo' superarla, e nessuna
/// allocazione deriva dai valori dichiarati — si restituiscono sottofette di
/// cio' che il chiamante gia' possiede. Una lunghezza di 65 535 su un corpo di
/// dieci byte produce dieci byte, non un tentativo di riservarne 65 535.
///
/// `None` = input piu' corto dell'intestazione, cioe' non un bundle.
#[doc(hidden)]
#[must_use]
pub fn __fuzz_dividi_bundle(dati: &[u8]) -> Option<PartiDelBundle<'_>> {
    const INTESTAZIONE: usize = 6;
    if dati.len() < INTESTAZIONE {
        return None;
    }
    let dichiarate = [
        usize::from(u16::from_be_bytes([dati[0], dati[1]])),
        usize::from(u16::from_be_bytes([dati[2], dati[3]])),
        usize::from(u16::from_be_bytes([dati[4], dati[5]])),
    ];
    let resto = &dati[INTESTAZIONE..];

    let (shp, resto) = resto.split_at(dichiarate[0].min(resto.len()));
    let (shx, resto) = resto.split_at(dichiarate[1].min(resto.len()));
    let (dbf, prj) = resto.split_at(dichiarate[2].min(resto.len()));
    Some(PartiDelBundle { shp, shx, dbf, prj })
}

/// Un errore dell'ambiente non e' un difetto del file letto.
///
/// Un filesystem pieno, una directory non creabile o una scrittura fallita
/// diventano un errore tipizzato e non un panico: un panico dell'harness
/// verrebbe archiviato dal fuzzer come finding del reader, e la campagna
/// misurerebbe il proprio scaffolding.
fn errore_di_ambiente(_: std::io::Error) -> PlenoraIoError {
    err(&PublicMessage::Curated(
        "materializzazione del bundle fallita: e' l'ambiente, non il file letto",
    ))
}

/// Scrive le parti del bundle dentro una directory **gia' esistente**.
///
/// Separata da `__fuzz_leggi_bundle` per una ragione sola: cosi' una sonda puo'
/// passarle una radice inesistente e osservare l'errore. Forzare il fallimento
/// mutando `TMPDIR` renderebbe il difetto visibile agli altri test in
/// parallelo, e il fallimento sarebbe intermittente invece che riproducibile.
///
/// I nomi sono **letterali**: nessun percorso deriva dal payload.
fn materializza_bundle(radice: &Path, parti: &PartiDelBundle<'_>) -> Result<PathBuf> {
    let PartiDelBundle { shp, shx, dbf, prj } = *parti;
    let principale = radice.join("input.shp");
    std::fs::write(&principale, shp).map_err(errore_di_ambiente)?;
    std::fs::write(radice.join("input.dbf"), dbf).map_err(errore_di_ambiente)?;
    if !shx.is_empty() {
        // La catena SHP viene contata anche senza indice; quando presente,
        // lo SHX deve essere materializzato per verificarne anche la coerenza.
        std::fs::write(radice.join("input.shx"), shx).map_err(errore_di_ambiente)?;
    }
    if !prj.is_empty() {
        // Il `.prj` si scrive solo se c'e': la sua assenza e' un percorso del
        // driver — `resolve_crs` ripiega su `assume_crs` — e va esercitata
        // quanto la sua presenza.
        std::fs::write(radice.join("input.prj"), prj).map_err(errore_di_ambiente)?;
    }
    Ok(principale)
}

#[doc(hidden)]
pub fn __fuzz_leggi_bundle(dati: &[u8], opts: ReadOptions) -> Result<usize> {
    let Some(parti) = __fuzz_dividi_bundle(dati) else {
        return Err(err(&PublicMessage::Curated(
            "bundle piu' corto della propria intestazione",
        )));
    };

    let directory = tempfile::Builder::new()
        .prefix("plenora-fuzz-shp-")
        .tempdir()
        .map_err(errore_di_ambiente)?;
    let principale = materializza_bundle(directory.path(), &parti)?;

    let dataset = ShpDriver.open(Source::Path(principale), opts)?;
    let layers: Vec<LayerId> = dataset.layers().iter().map(|layer| layer.id).collect();
    let mut righe = 0_usize;
    for layer in layers {
        let mut reader = dataset.open_layer_reader(&ReadRequest {
            layer,
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::Complete,
            batch_target: BatchTarget::default(),
            cancellation: plenora_io_model::CancellationToken::default(),
        })?;
        while let Some(batch) = reader.next_batch()? {
            righe = righe.saturating_add(batch.num_rows());
        }
        let _ = reader.loss_report();
    }
    Ok(righe)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod adattatori_test;
#[cfg(test)]
use adattatori_test::*;

#[cfg(test)]
fn finish_batch(
    schema: &SchemaRef,
    geom: &mut Option<BinaryBuilder>,
    builders: &mut [InferredColumnBuilder],
    row_count: usize,
) -> Result<RecordBatch> {
    driver_common::finish_geometry_batch(
        err,
        schema,
        geom,
        &mut builders.iter_mut().map(InferredColumnBuilder::finish),
        row_count,
    )
}
